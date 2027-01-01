//! Rebuild the preview from the same parsed input after a reuse decision.
//! Normal collision handling then sees the final names, even on reimport.
use super::*;
use crate::model::reuse::{self, Choices, Match};
use anyhow::ensure;
use std::collections::{BTreeMap, BTreeSet};
mod fields;
pub(in crate::ui) use fields::Panel as Fields;
mod installed;
mod stick;

pub(in crate::ui) enum Data {
    Macros(synapse::Group),
    Database {
        snapshot: synapse::profiles::Snapshot,
        product: Option<u16>,
        profiles: bool,
        macros: bool,
    },
    Profiles(Box<crate::profile_file::File>),
}

impl Data {
    fn stage(
        &mut self,
        dir: Option<&std::path::Path>,
        model: &Model,
        before: &Library,
        choices: &Choices,
        fields: &mut synapse::profiles::FieldReview,
    ) -> Result<(Library, String)> {
        match self {
            Self::Macros(group) => synapse::merge_selected(before, group, choices),
            Self::Database {
                snapshot,
                product,
                profiles,
                macros,
            } => {
                let change =
                    snapshot.preview(dir, before, *product, *profiles, *macros, choices)?;
                *fields = std::mem::take(&mut snapshot.fields);
                Ok(change)
            }
            Self::Profiles(file) => file.merge_reviewed(before, model, choices, Some(fields)),
        }
    }
}

struct Original {
    data: Data,
    folders: crate::model::folders::Folders,
    calls: BTreeMap<String, Vec<String>>,
}

impl Original {
    fn children(seq: &Sequence) -> impl Iterator<Item = &String> {
        seq.steps.iter().filter_map(|step| match step {
            crate::bindings::Step::Macro(name) => Some(name),
            _ => None,
        })
    }

    fn new(data: Data, after: &Library) -> Self {
        let mut original = Self {
            data,
            folders: Default::default(),
            calls: BTreeMap::new(),
        };
        original.reset_matching(after);
        original
    }

    fn reset_matching(&mut self, after: &Library) {
        self.calls = after
            .macros
            .iter()
            .filter_map(|m| {
                let children: Vec<_> = Self::children(m).cloned().collect();
                (!children.is_empty()).then(|| (m.name.clone(), children))
            })
            .collect();
        self.folders.clone_from(&after.folders);
    }

    // A same-name caller can now resolve to its previously saved copy.
    // Use that name when checking its parents, but keep explicit choices
    // tied to their source so undoing one still invalidates dependent rows.
    fn update_calls(&mut self, added: &[Sequence], choices: &Choices) {
        for seq in added {
            if let Some(calls) = self.calls.get_mut(&seq.name) {
                for (child, current) in calls.iter_mut().zip(Self::children(seq)) {
                    if !choices.aliases.contains_key(child) {
                        child.clone_from(current);
                    }
                }
            }
        }
    }

    // Reusing a child can make a caller match too. If a later change undoes
    // that match, reject it here before a tolerant database importer can
    // treat a bad assignment as just another skipped source row.
    fn check(&self, choices: &Choices) -> Result<()> {
        let calls = |name: &str| {
            self.calls
                .get(name)
                .into_iter()
                .flatten()
                .map(|n| choices.aliases.get(n).unwrap_or(n))
        };
        for (source, target) in &choices.aliases {
            ensure!(
                !choices.aliases.contains_key(target) && calls(source).eq(calls(target)),
                "The targets of “{source}” and “{target}” no longer match. Keep the caller's name or restore the previous child selection."
            );
        }
        Ok(())
    }
}

/// Both portable files and Synapse databases can contain a valid action
/// that is too wide for an older analog slot. Keep it editable locally.
struct OversizedKey {
    device: &'static crate::catalog::Product,
    profile: String,
    shift: bool,
    key: &'static crate::product::Input,
}

// Include only new or changed dual steps. Leaving this out of the summary
// would make a pair of local outputs look like one onboard assignment.
fn dual_steps(before: &Library, after: &Library) -> Vec<String> {
    use crate::game_keys::depth::{Mappings, stages};
    let mut rows = Vec::new();
    for (&model, set) in &after.products {
        let Some(p) = crate::catalog::PRODUCTS.get(&model) else {
            continue;
        };
        for (name, prefs) in &set.preferences {
            let Some(current) = Mappings::get(prefs) else {
                continue;
            };
            let previous = before
                .products
                .get(&model)
                .and_then(|s| s.preferences.get(name))
                .and_then(Mappings::get);
            for (key, rule) in &current.0 {
                let Some(pair) = rule.stages() else { continue };
                if previous.and_then(|m| m.0.get(key)) == Some(rule) {
                    continue;
                }
                let Some(input) = p.layout().buttons.iter().find(|b| b.id == *key) else {
                    continue;
                };
                let points = pair.stages.map(|s| {
                    format!(
                        "{}  ↓{:.1}  ↑{:.1} mm",
                        notice(s.output.summary()),
                        f32::from(stages::tenths(model, s.press)) / 10.,
                        f32::from(stages::tenths(model, s.release)) / 10.
                    )
                });
                rows.push(format!(
                    "{} · {name} · {} · {}",
                    p.name,
                    input_location(p, input),
                    points.join("  →  ")
                ));
            }
        }
    }
    rows
}

fn oversized_keys(before: &Library, after: &Library) -> Vec<OversizedKey> {
    let mut issues = Vec::new();
    for (&model, set) in &after.products {
        let Some(p) = crate::catalog::PRODUCTS.get(&model) else {
            continue;
        };
        for (profile, layers) in &set.entries {
            let old = before
                .products
                .get(&model)
                .and_then(|s| s.entries.get(profile));
            for (i, layer) in layers.iter().enumerate() {
                for (id, a) in layer {
                    if a.binding.kind == ActionKind::TurboKey
                        && old.and_then(|layers| layers[i].get(id)) != Some(a)
                        && let Some(key) = p.layout().buttons.iter().find(|b| b.id == *id)
                        && crate::catalog::buttons::exceeds_payload(p, key, &a.binding)
                    {
                        issues.push(OversizedKey {
                            device: p,
                            profile: profile.clone(),
                            shift: i == 1,
                            key,
                        });
                    }
                }
            }
        }
    }
    issues
}

pub(in crate::ui) struct Change {
    pub model: &'static Model,
    pub before: Library,
    pub after: Library,
    pub report: String,
    pub macros_only: bool,
    oversized: Vec<OversizedKey>,
    dual: Vec<String>,
    sticks: Vec<stick::Review>,
    selection: selection::Selection,
    picker: installed::Picker,
    fields: fields::Panel,
    switches: profiles::pending::Review,
    original: Option<Box<Original>>,
    rows: Vec<Match>,
    match_page: usize,
    choices: Choices,
    applied: Choices,
    invalid: Option<String>,
}

impl Change {
    pub(in crate::ui) fn database(
        before: Destination,
        model: &'static Model,
        dir: &std::path::Path,
        product: Option<u16>,
        profiles: bool,
        macros: bool,
    ) -> Result<Self> {
        Self::read(
            before,
            model,
            Data::Database {
                snapshot: Default::default(),
                product,
                profiles,
                macros,
            },
            Some(dir),
        )
    }

    pub(in crate::ui) fn read(
        before: Destination,
        model: &'static Model,
        mut data: Data,
        dir: Option<&std::path::Path>,
    ) -> Result<Self> {
        let Destination {
            library: before,
            links,
        } = before;
        let mut choices = Choices::protecting(links);
        choices.begin_review();
        let mut fields = fields::Panel::default();
        let (after, report) = data.stage(dir, model, &before, &choices, &mut fields.review)?;
        let mut rows = reuse::matches(&before, &after);
        if !rows.is_empty() {
            references(&before, &after, &mut rows);
        }
        let macros_only = matches!(
            data,
            Data::Macros(_)
                | Data::Database {
                    product: None,
                    profiles: false,
                    macros: true,
                    ..
                }
        );
        let picker = installed::Picker::new(&data, dir);
        let original =
            (!rows.is_empty() || picker.available).then(|| Box::new(Original::new(data, &after)));
        Ok(Self {
            oversized: oversized_keys(&before, &after),
            dual: dual_steps(&before, &after),
            sticks: stick::reviews(&before, &after),
            model,
            before,
            after,
            report,
            macros_only,
            selection: Default::default(),
            picker,
            fields,
            switches: Default::default(),
            original,
            rows,
            match_page: 0,
            applied: choices.clone(),
            choices,
            invalid: None,
        })
    }

    pub(in crate::ui) fn pending(&self) -> bool {
        self.picker.pending || self.choices != self.applied
    }

    pub(in crate::ui) fn can_refresh(&self) -> bool {
        self.invalid.is_none() && self.picker.ready()
    }
    pub(in crate::ui) fn can_save(&self) -> bool {
        !self.pending() && self.can_refresh() && self.selection.ready()
    }

    pub(super) fn prepare_save(&mut self, links: Option<&BTreeSet<String>>) -> Result<()> {
        self.apply_selection()?;
        ensure!(
            self.after.preserves_macro_links(&self.before, links),
            "The library or desktop settings changed. Reopen UnSynapsed before saving."
        );
        self.after
            .folders
            .record_new(&self.before, &self.after.macros);
        Ok(())
    }

    pub(in crate::ui) fn apply_selection(&mut self) -> Result<()> {
        ensure!(
            self.can_save(),
            "Review the selected macros before importing."
        );
        if self.macros_only {
            self.selection
                .apply(&self.before, &mut self.after, &mut self.report)?;
        }
        for review in &self.sticks {
            review.apply(&mut self.after)?;
        }

        self.switches
            .apply(&mut self.after, self.before.pending_switches.len())?;
        Ok(())
    }

    pub(in crate::ui) fn refresh(mut self) -> Result<Self> {
        self.refresh_in_place()?;
        Ok(self)
    }

    pub(super) fn refresh_dialog(self) -> Result<Self> {
        if !self.picker.pending {
            return self.refresh();
        }
        let (mut change, error) = self.refresh_recoverable();
        change.invalid = error;
        Ok(change)
    }

    // Keep the last preview and the user's choices on a recoverable error.
    pub(in crate::ui) fn refresh_recoverable(mut self) -> (Self, Option<String>) {
        let error = self.refresh_in_place().err().map(|e| format!("{e:#}"));
        (self, error)
    }

    fn refresh_in_place(&mut self) -> Result<()> {
        ensure!(self.picker.ready(), "Select at least one profile");
        let original = self.original.as_mut().context("No import to review")?;
        original.check(&self.choices)?;
        let mut fields = Default::default();
        let (mut after, mut report) =
            original
                .data
                .stage(None, self.model, &self.before, &self.choices, &mut fields)?;
        for (source, target) in &self.choices.aliases {
            ensure!(
                !after.macros.iter().any(|m| &m.name == source)
                    && after.macros.iter().filter(|m| &m.name == target).count() == 1,
                "Unable to reuse “{target}” for “{source}”. Review the imported names again."
            );
            report.push_str(&format!("\nReuse · {source} → {target}"));
        }
        let added = &after.macros[self.before.macros.len()..];
        if self.picker.pending {
            // Selecting fewer profiles can change which GUID gets a
            // particular local name. Forget the previous collision graph.
            original.reset_matching(&after);
            self.picker.pending = false;
        }
        self.selection.redirect(&self.choices.aliases);
        self.selection.refresh(added);
        original.update_calls(added, &self.choices);
        if !self.choices.aliases.is_empty() {
            // Two source entries can now point to one new target. Keep that
            // target's own delay mode, folder and date, never the alias's.
            after.folders.clone_from(&self.before.folders);
            after
                .folders
                .import(&original.folders.subset(added), added, None);
        }
        let mut available = reuse::matches(&self.before, &after);
        if !available.is_empty() {
            references(&self.before, &after, &mut available);
        }
        self.rows
            .retain(|row| self.choices.aliases.contains_key(&row.incoming));
        self.rows.extend(available);
        // Names can be reassigned across account roots or by a different
        // macro reuse choice. Never redirect an earlier manual destination.
        if after.pending_switches != self.after.pending_switches
            || after.products != self.after.products
            || after.profiles != self.after.profiles
        {
            self.switches = Default::default();
        }
        self.fields.review = fields;
        self.report = report;
        self.oversized = oversized_keys(&self.before, &after);
        self.dual = dual_steps(&self.before, &after);
        self.sticks = stick::reviews(&self.before, &after);
        self.after = after;
        self.applied = self.choices.clone();
        Ok(())
    }

    pub(in crate::ui) fn show(&mut self, ui: &mut Ui) {
        if let Some(source) = self.picker.source {
            caption(ui, source);
        }
        if let Some(original) = &mut self.original
            && self.picker.show(ui, &mut original.data)
        {
            self.choices.begin_review();
            self.applied.aliases.clear();
            self.rows.clear();
            self.match_page = 0;
            self.invalid = None;
        }
        if self.macros_only && !self.pending() {
            self.selection
                .show(ui, &self.after.macros[self.before.macros.len()..]);
        }
        let rows = self
            .rows
            .iter()
            .filter(|row| {
                self.selection.includes(&row.incoming)
                    || self.applied.aliases.contains_key(&row.incoming)
            })
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            let mut changed = false;
            ui.strong(tr("Macros with matching actions"));
            caption(
                ui,
                tr(
                    "Keep each name or reuse a matching macro. Only imported calls and assignments follow your choice.",
                ),
            );
            // A library can include thousands of matching keyboard shortcuts.
            // Lay out just the current page of variable-height match rows.
            const PER_PAGE: usize = 8;
            let pages = rows.len().div_ceil(PER_PAGE);
            self.match_page = self.match_page.min(pages - 1);
            if pages > 1 {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(self.match_page > 0, Button::new(tr("Previous")))
                        .clicked()
                    {
                        self.match_page -= 1;
                    }
                    ui.label(trf!("{0} of {1}", self.match_page + 1, pages));
                    if ui
                        .add_enabled(self.match_page + 1 < pages, Button::new(tr("Next")))
                        .clicked()
                    {
                        self.match_page += 1;
                    }
                });
            }
            for row in rows
                .into_iter()
                .skip(self.match_page * PER_PAGE)
                .take(PER_PAGE)
            {
                ui.separator();
                ui.push_id(&row.incoming, |ui| {
                    let chosen = self.choices.aliases.get(&row.incoming).cloned();
                    if ui
                        .radio(chosen.is_none(), trf!("Keep “{0}”", row.incoming))
                        .clicked()
                    {
                        changed |= self.choices.aliases.remove(&row.incoming).is_some();
                    }
                    let mut candidates = |ui: &mut Ui| {
                        for candidate in row.candidates.iter() {
                            if ui
                                .radio(
                                    chosen.as_ref() == Some(candidate),
                                    trf!("Reuse “{0}”", candidate),
                                )
                                .clicked()
                            {
                                self.choices
                                    .aliases
                                    .insert(row.incoming.clone(), candidate.clone());
                                changed = true;
                            }
                        }
                    };
                    if row.candidates.len() > 3 {
                        ComboBox::from_id_salt("reuse")
                            .selected_text(chosen.as_ref().map_or_else(
                                || trf!("Reuse a matching macro ({0})", row.candidates.len()),
                                |n| trf!("Reuse “{0}”", n),
                            ))
                            .show_ui(ui, candidates);
                    } else {
                        candidates(ui);
                    }
                    if row.references.is_empty() {
                        caption(ui, tr("No imported assignments or calls."));
                    } else {
                        for label in &row.references {
                            caption(ui, label);
                        }
                    }
                });
            }
            if changed {
                self.invalid = self
                    .original
                    .as_ref()
                    .and_then(|src| src.check(&self.choices).err().map(|e| e.to_string()));
            }
            ui.separator();
        }
        if !self.picker.ready() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr("Select at least one profile"),
            );
        } else if let Some(error) = &self.invalid {
            ui.colored_label(Color32::LIGHT_RED, notice(error));
        } else if self.pending() {
            ui.label(tr(
                "Update the preview to check the final names and assignments before saving.",
            ));
        } else {
            if !self.oversized.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, assignment::turbo_key_limit());
                for issue in &self.oversized {
                    let layer = if issue.shift {
                        "Hypershift"
                    } else {
                        tr("Standard")
                    };
                    caption(
                        ui,
                        format!(
                            "{} · {} · {layer} · {}",
                            issue.device.name,
                            issue.profile,
                            input_location(issue.device, issue.key)
                        ),
                    );
                }
            }
            if !self.dual.is_empty() {
                ui.strong(tr("Dual-step actuation"));
                caption(
                    ui,
                    tr(
                        "Local profile only. Choose a game and test the switches in Customize → Local key playback. The keyboard keeps its normal action when playback is off.",
                    ),
                );
                for row in &self.dual {
                    ui.add(Label::new(row).wrap());
                }
                ui.separator();
            }
            let expanded = self.sticks.len() <= 2;
            for review in &mut self.sticks {
                review.show(ui, &self.after, expanded);
            }

            self.switches
                .show(ui, &self.after, self.before.pending_switches.len(), true);
            self.fields.show(ui);
            let details = self.selection.details(&self.report);
            if !details.is_empty() {
                ui.add(Label::new(notice(details)).wrap());
            }
        }
    }
}

fn references(before: &Library, after: &Library, rows: &mut [Match]) {
    let mut callers = BTreeMap::<&str, Vec<(&str, usize)>>::new();
    let mut bindings = BTreeMap::<&str, Vec<String>>::new();
    let layer = |shift: bool| if shift { "Hypershift" } else { tr("Standard") };
    for m in &after.macros[before.macros.len()..] {
        for (i, step) in m.steps.iter().enumerate() {
            if let crate::bindings::Step::Macro(name) = step {
                callers.entry(name).or_default().push((&m.name, i + 1));
            }
        }
    }
    for p in &after.profiles[before.profiles.len()..] {
        let device = match p.target {
            Target::Mouse => WIRED,
            Target::Dock => DOCK,
            Target::V2 => crate::model::NAGA_V2,
        };
        for (key, name) in p.local_assignments() {
            let button = ROUTES.iter().find(|r| r.id == device).map_or_else(
                || trf!("Button {0}", key & 255),
                |r| macros::button_label(r.model, key),
            );
            bindings.entry(name).or_default().push(format!(
                "{} · {} · {} · {button}",
                games::device_name(device),
                p.name,
                layer(key >= 256),
            ));
        }
    }
    for (&id, profiles) in &after.products {
        for (profile, layers) in &profiles.entries {
            if before
                .products
                .get(&id)
                .is_some_and(|set| set.entries.contains_key(profile))
            {
                continue;
            }
            for (i, buttons) in layers.iter().enumerate() {
                for (key, a) in buttons {
                    if let Some(name) = a.name.as_deref() {
                        let label = crate::catalog::PRODUCTS
                            .get(&id)
                            .and_then(|p| {
                                p.layout()
                                    .buttons
                                    .iter()
                                    .find(|b| &b.id == key)
                                    .map(|b| input_location(p, b))
                            })
                            .unwrap_or_else(|| key.to_owned());
                        bindings.entry(name).or_default().push(format!(
                            "{} · {profile} · {} · {label}",
                            games::device_name(id),
                            layer(i == 1)
                        ));
                    }
                }
            }
        }
    }
    for row in rows {
        let mut seen = BTreeSet::new();
        let mut todo = vec![row.incoming.as_str()];
        while let Some(name) = todo.pop() {
            if !seen.insert(name) {
                continue;
            }
            if let Some(labels) = bindings.get(name) {
                for label in labels {
                    row.references.push(if name == row.incoming {
                        label.clone()
                    } else {
                        trf!("{0} · via “{1}”", label, name)
                    });
                }
            }
            for &(parent, index) in callers.get(name).into_iter().flatten() {
                if name == row.incoming {
                    row.references
                        .push(trf!("Called by “{0}” · row {1}", parent, index));
                }
                todo.push(parent);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::{ActionKind, Binding, Step::*};
    use crate::product::Assignment;
    use crate::profile_file::File;

    fn seq(name: &str, steps: Vec<crate::bindings::Step>) -> Sequence {
        Sequence {
            name: name.into(),
            steps,
        }
    }

    #[test]
    fn portable_review_identifies_only_new_oversized_keys_and_keeps_the_action() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut source = Library::default();
        let mut layers = crate::product::Layers::default();
        for (layer, kind) in layers
            .iter_mut()
            .zip([ActionKind::TurboMouse, ActionKind::TurboKey])
        {
            layer.insert(
                "KEY_A".into(),
                Assignment {
                    name: None,
                    binding: Binding::new(kind),
                },
            );
        }
        let pid = 0x0266;
        source
            .products
            .entry(pid)
            .or_default()
            .entries
            .insert("Scene".into(), layers.clone());
        let path = File::library(&source, pid)?.export(dir.path())?;
        let change = Change::read(
            Library::default().into(),
            route(WIRED).model,
            Data::Profiles(Box::new(File::open(&path, None)?)),
            None,
        )?;
        assert_eq!(change.oversized.len(), 1);
        let issue = &change.oversized[0];
        assert_eq!(
            (issue.profile.as_str(), issue.key.id.as_str(), issue.shift),
            ("Scene", "KEY_A", true)
        );
        assert_eq!(change.after.products[&pid].entries["Scene"], layers);
        assert!(change.can_save());
        assert!(oversized_keys(&change.after, &change.after).is_empty());
        Ok(())
    }

    #[test]
    fn portable_reuse_lists_each_layer_and_caller_and_keeps_existing_profiles_and_metadata()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let action = Binding {
            value: 0,
            ..Binding::new(ActionKind::MacroRepeat)
        };
        let model = route(WIRED).model;
        let mut source = Library {
            macros: vec![
                seq("Copy", vec![Delay(19)]),
                seq("Parent", vec![Macro("Copy".into()), Delay(31)]),
            ],
            profiles: vec![Profile {
                name: "Game".into(),
                maps: [(65, action.clone()), (321, action.clone())].into(),
                macro_names: [(65, "Copy".into()), (321, "Parent".into())].into(),
                ..Profile::default()
            }],
            ..Default::default()
        };
        let map = source.products.entry(599).or_default();
        let mut layers = crate::product::Layers::default();
        for (i, name) in ["Copy", "Parent"].into_iter().enumerate() {
            layers[i].insert(
                "KEY_A".into(),
                Assignment {
                    name: Some(name.into()),
                    binding: action.clone(),
                },
            );
        }
        map.entries.insert("Game".into(), layers);
        source.folders.set_delay_mode("Copy", 3);
        source.folders.created.insert("Copy".into(), 200);
        let mut before = Library {
            macros: vec![seq("Saved", vec![Delay(19)])],
            ..Default::default()
        };
        before.folders.set_delay_mode("Saved", 1);
        before.folders.created.insert("Saved".into(), 100);
        before.folders.attach("Saved", &["Local".into()]);
        for pid in [WIRED, 599] {
            let path = File::library(&source, pid)?.export(dir.path())?;
            let preview = |lib: &Library| {
                Change::read(
                    lib.clone().into(),
                    model,
                    Data::Profiles(Box::new(File::open(&path, None)?)),
                    None,
                )
            };
            let mut change = preview(&before)?;
            assert_eq!(change.rows.len(), 1);
            let row = &change.rows[0];
            assert_eq!(row.incoming, "Copy");
            let refs = row.references.join("\n");
            assert!(
                refs.contains("Game · Standard") && refs.contains("Game · Hypershift"),
                "{refs}"
            );
            assert!(
                refs.contains("Called by “Parent” · row 1") && refs.contains("via “Parent”"),
                "{refs}"
            );
            assert_eq!(change.after.macros.len(), 3);
            change.choices.aliases.insert("Copy".into(), "Saved".into());
            let updated = change.refresh()?;
            let after = updated.after;
            assert_eq!(after.macros.len(), 2);
            assert_eq!(after.macros[1].steps, [Macro("Saved".into()), Delay(31)]);
            assert_eq!(after.folders, before.folders);
            if pid == WIRED {
                assert_eq!(after.profiles[0].macro_names[&65], "Saved");
                assert_eq!(after.profiles[0].macro_names[&321], "Parent");
                assert_eq!(after.profiles[0].maps, source.profiles[0].maps);
            } else {
                let layers = &after.products[&pid].entries["Game"];
                assert_eq!(layers[0]["KEY_A"].name.as_deref(), Some("Saved"));
                assert_eq!(layers[1]["KEY_A"].name.as_deref(), Some("Parent"));
            }
            let mut repeated = preview(&after)?;
            repeated
                .choices
                .aliases
                .insert("Copy".into(), "Saved".into());
            assert_eq!(repeated.refresh()?.after, after);
        }
        Ok(())
    }

    #[test]
    fn nested_matches_require_the_same_selected_child_and_do_not_follow_a_stale_choice()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("calls.json");
        let incoming = [
            seq("Caller", vec![Macro("Copy".into()), Delay(4)]),
            seq("Copy", vec![Delay(2)]),
        ];
        std::fs::write(&path, serde_json::to_vec(&incoming)?)?;
        let before = Library {
            macros: vec![
                seq("Leaf", vec![Delay(2)]),
                seq("Existing", vec![Macro("Leaf".into()), Delay(4)]),
            ],
            ..Default::default()
        };
        let mut change = Input::Macros(vec![path]).read(before.clone(), route(WIRED).model)?;
        assert_eq!(change.rows.len(), 1);
        assert_eq!(change.rows[0].incoming, "Copy");
        change.choices.aliases.insert("Copy".into(), "Leaf".into());
        let mut change = change.refresh()?;
        let row = change.rows.iter().find(|r| r.incoming == "Caller").unwrap();
        assert_eq!(row.candidates.as_slice(), ["Existing"]);
        change
            .choices
            .aliases
            .insert("Caller".into(), "Existing".into());
        let mut change = change.refresh()?;
        assert_eq!(change.after, before);
        change.choices.aliases.remove("Copy");
        let (mut change, error) = change.refresh_recoverable();
        assert!(error.is_some());
        assert_eq!(change.after, before);
        assert!(change.pending() && !change.can_save());
        change.choices.aliases.remove("Caller");
        let (change, error) = change.refresh_recoverable();
        assert!(error.is_none());
        assert!(!change.pending());
        assert!(change.after.macros.iter().any(|m| m.name == "Copy"));
        Ok(())
    }

    #[test]
    fn collapsed_caller_preserves_choices_and_metadata_for_a_literal_numbered_name() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("numbered.json");
        let before = Library {
            macros: vec![
                seq("Leaf", vec![Delay(7)]),
                seq("Parent", vec![Macro("Leaf".into())]),
                seq("Saved", vec![Delay(9)]),
            ],
            ..Default::default()
        };
        let mut incoming = Library {
            macros: vec![
                seq("Child", vec![Delay(7)]),
                seq("Parent", vec![Macro("Child".into())]),
                seq("Parent (2)", vec![Delay(9)]),
                seq("Other caller", vec![Macro("Parent (2)".into())]),
            ],
            ..Default::default()
        };
        for (name, folder, mode) in [("Parent", "Caller", 1), ("Parent (2)", "Literal", 3)] {
            incoming.folders.attach(name, &[folder.to_owned()]);
            incoming.folders.set_delay_mode(name, mode);
            incoming
                .folders
                .created
                .insert(name.into(), u64::from(mode));
        }
        std::fs::write(&path, serde_json::to_vec(&incoming)?)?;
        let read =
            |lib: &Library| Input::Macros(vec![path.clone()]).read(lib.clone(), route(WIRED).model);
        let literal = "Parent (2) (2)";
        let mut change = read(&before)?;
        let initial = change.after.clone();
        assert_eq!(initial.folders.entries["Parent (2)"], ["Caller"]);
        assert_eq!(initial.folders.entries[literal], ["Literal"]);
        assert!(change.rows.iter().any(|r| r.incoming == literal));
        change.choices.aliases.insert("Child".into(), "Leaf".into());
        let mut change = change.refresh()?;
        assert_eq!(change.after.macros[3], seq(literal, vec![Delay(9)]));
        assert_eq!(change.after.macros[4].steps, [Macro(literal.into())]);
        assert_eq!(change.after.folders.entries[literal], ["Literal"]);
        assert_eq!(change.after.folders.delay_mode(literal), 3);
        assert_eq!(change.after.folders.created[literal], 3);
        assert_eq!(change.after.folders.paths.len(), 1);
        change
            .choices
            .aliases
            .insert(literal.into(), "Saved".into());
        let mut change = change.refresh()?;
        assert_eq!(change.after.macros.len(), 4);
        assert_eq!(change.after.macros[3].steps, [Macro("Saved".into())]);
        assert_eq!(change.after.folders, before.folders);
        let mut repeated = read(&change.after)?;
        repeated.choices = change.choices.clone();
        assert_eq!(repeated.refresh()?.after, change.after);
        change.choices.aliases.clear();
        assert_eq!(change.refresh()?.after, initial);
        Ok(())
    }

    #[test]
    fn reusing_a_child_never_takes_a_selected_literal_name_or_its_folder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("calls.json");
        let literal = "Caller (2) (2)";
        let before = Library {
            macros: vec![
                seq("Saved", vec![Delay(2)]),
                seq("Caller (2)", vec![Macro("Saved".into())]),
            ],
            ..Default::default()
        };
        let mut source = Library {
            macros: vec![
                seq("Child", vec![Delay(2)]),
                seq("Caller", vec![Macro("Child".into())]),
                seq("Saved", vec![Delay(2)]),
                seq("Caller (2)", vec![Macro("Saved".into())]),
                seq(literal, vec![Delay(3)]),
                seq("Parent", vec![Macro(literal.into())]),
            ],
            ..Default::default()
        };
        source.folders.attach(literal, &["Literal".into()]);
        source.folders.set_delay_mode(literal, 3);
        source.folders.attach("Caller", &["Original".into()]);
        std::fs::write(&path, serde_json::to_vec(&source)?)?;
        let links = BTreeSet::from(["Caller".to_owned()]);
        let mut change = Change::read(
            Destination {
                library: before.clone(),
                links: links.clone(),
            },
            route(WIRED).model,
            Data::Macros(synapse::read_group(&[path])?),
            None,
        )?;
        let added = &change.after.macros[before.macros.len()..];
        change.selection.select(added, "Caller (3)", false);
        change
            .choices
            .aliases
            .insert("Child".into(), "Saved".into());
        let mut change = change.refresh()?;
        assert!(reuse::linkable(&change.after.macros).contains("Parent"));
        assert_eq!(change.after.folders.entries["Caller (3)"], ["Original"]);
        change.prepare_save(Some(&links))?;
        assert_eq!(
            &change.after.macros[before.macros.len()..],
            &source.macros[4..]
        );
        assert_eq!(change.after.folders.entries[literal], ["Literal"]);
        assert_eq!(change.after.folders.delay_mode(literal), 3);
        Ok(())
    }

    #[test]
    fn a_grandparent_can_reuse_a_match_after_a_same_name_caller_collapses() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("nested.json");
        let before = Library {
            macros: vec![
                seq("Leaf", vec![Delay(7)]),
                seq("Parent", vec![Macro("Leaf".into())]),
                seq("Saved", vec![Macro("Parent".into())]),
            ],
            ..Default::default()
        };
        let incoming = [
            seq("Child", vec![Delay(7)]),
            seq("Parent", vec![Macro("Child".into())]),
            seq("Caller", vec![Macro("Parent".into())]),
        ];
        std::fs::write(&path, serde_json::to_vec(&incoming)?)?;
        let mut change = Input::Macros(vec![path]).read(before.clone(), route(WIRED).model)?;
        let initial = change.after.clone();
        assert_eq!(initial.macros[5].steps, [Macro("Parent (2)".into())]);
        change.choices.aliases.insert("Child".into(), "Leaf".into());
        let mut change = change.refresh()?;
        assert_eq!(change.after.macros[3].steps, [Macro("Parent".into())]);
        assert!(
            change
                .rows
                .iter()
                .any(|r| r.incoming == "Caller" && r.candidates.as_slice() == ["Saved"])
        );
        change
            .choices
            .aliases
            .insert("Caller".into(), "Saved".into());
        let mut change = change.refresh()?;
        assert_eq!(change.after, before);
        change.choices.aliases.clear();
        assert_eq!(change.refresh()?.after, initial);
        Ok(())
    }

    #[test]
    fn reusing_another_incoming_macro_never_inherits_the_alias_folder_or_delay_mode() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("folders.json");
        let mut incoming = Library {
            macros: vec![seq("Zed", vec![Delay(2)]), seq("Alias", vec![Delay(2)])],
            ..Default::default()
        };
        for (name, mode) in [("Zed", 1), ("Alias", 3)] {
            incoming.folders.attach(name, &[name.to_string()]);
            incoming.folders.set_delay_mode(name, mode);
            incoming
                .folders
                .created
                .insert(name.to_string(), u64::from(mode));
        }
        std::fs::write(&path, serde_json::to_vec(&incoming)?)?;
        let mut change = Input::Macros(vec![path]).read(Library::default(), route(WIRED).model)?;
        assert_eq!(change.after, incoming);
        change.choices.aliases.insert("Alias".into(), "Zed".into());
        let mut change = change.refresh()?;
        assert_eq!(
            change.after.folders,
            incoming.folders.subset(&incoming.macros[..1])
        );
        change.choices.aliases.clear();
        assert_eq!(change.refresh()?.after, incoming);
        Ok(())
    }

    #[test]
    fn save_rechecks_only_the_selected_macros_against_current_shortcuts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.json");
        let drafts = [seq("Tap", vec![Delay(10)]), seq("Keep", vec![Delay(20)])];
        std::fs::write(&path, serde_json::to_vec(&drafts)?)?;
        let preview =
            || Input::Macros(vec![path.clone()]).read(Library::default(), route(WIRED).model);
        let links = BTreeSet::from(["Tap".to_owned()]);
        for current in [None, Some(&links)] {
            let error = preview()?.prepare_save(current).unwrap_err();
            assert!(error.to_string().contains("desktop settings changed"));
        }

        let mut change = preview()?;
        change.selection.select(&change.after.macros, "Tap", false);
        change.prepare_save(Some(&links))?;
        assert_eq!(change.after.macros, drafts[1..]);
        Ok(())
    }

    #[test]
    fn reusing_an_unchecked_new_target_keeps_it_in_a_partial_preview() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&[
                seq("One", vec![Delay(10)]),
                seq("Two", vec![Delay(10)]),
                seq("Other", vec![Delay(11)]),
            ])?,
        )?;
        let mut change = Input::Macros(vec![path]).read(Library::default(), route(WIRED).model)?;
        change.selection.select(&change.after.macros, "One", false);
        change
            .selection
            .select(&change.after.macros, "Other", false);
        change.choices.aliases.insert("Two".into(), "One".into());
        let mut change = change.refresh()?;
        assert!(change.selection.includes("One") && !change.selection.includes("Other"));
        change.choices.aliases.clear();
        let mut change = change.refresh()?;
        assert!(change.selection.includes("Two") && !change.selection.includes("One"));
        change.choices.aliases.insert("Two".into(), "One".into());
        let mut change = change.refresh()?;
        assert!(change.can_save());
        change.apply_selection()?;
        assert_eq!(change.after.macros.len(), 1);
        assert_eq!(change.after.macros[0].name, "One");
        Ok(())
    }

    #[test]
    fn offscreen_review_requires_confirmation_and_can_reverse_each_choice_without_rereading()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&[
                seq("Copy", vec![HorizontalWheel(true)]),
                seq("Keep me", vec![HorizontalWheel(true)]),
            ])?,
        )?;
        let before = Library {
            macros: vec![seq("Saved", vec![HorizontalWheel(true)])],
            ..Default::default()
        };
        let Dialog::Working(read, Phase::Reading) =
            Input::Macros(vec![path.clone()]).start(before.clone().into(), route(WIRED).model)
        else {
            panic!("expected an import worker")
        };
        let Transfer::Checked(change) = read.0.recv_timeout(Duration::from_secs(5))?? else {
            panic!("the worker must stop for confirmation")
        };
        std::fs::write(&path, b"source edited")?;
        let mut dialog = Dialog::Confirm(change);
        let ctx = Context::default();
        let frame = |dialog: &mut Dialog, events| {
            let mut action = Action::Wait;
            let output = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 920., 630.)),
                    events,
                    ..Default::default()
                },
                |ui| action = dialog.body(ui),
            );
            (action, output)
        };
        let click = |dialog: &mut Dialog, text: &str| {
            frame(dialog, vec![]);
            let (_, output) = frame(dialog, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == text => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {text}"));
            frame(dialog, vec![Event::PointerMoved(pos)]);
            let press = |dialog: &mut Dialog, pressed| {
                frame(
                    dialog,
                    vec![Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    }],
                )
                .0
            };
            press(dialog, true);
            press(dialog, false)
        };
        assert!(matches!(click(&mut dialog, "Import"), Action::SaveFile));
        click(&mut dialog, "Reuse “Saved”");
        assert!(matches!(
            click(&mut dialog, "Update preview"),
            Action::Refresh
        ));
        let Dialog::Confirm(change) = dialog else {
            unreachable!()
        };
        assert!(change.pending());
        assert_eq!(change.after.macros.len(), 3);
        let change = change.refresh()?;
        assert_eq!(change.before, before);
        assert_eq!(change.after.macros[1].name, "Keep me");
        assert_eq!(change.after.macros.len(), 2);
        let mut dialog = Dialog::Confirm(Box::new(change));
        click(&mut dialog, "Keep “Copy”");
        let Dialog::Confirm(change) = dialog else {
            unreachable!()
        };
        let original = change.refresh()?;
        assert_eq!(original.after.macros.len(), 3);
        assert_eq!(std::fs::read(&path)?, b"source edited");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
