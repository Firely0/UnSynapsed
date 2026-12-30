//! The transfer format can contain a profile, its assignments and named
//! dependencies only. It cannot carry a slot claim or desktop shortcut.
pub mod backup;
pub(super) mod keymaps;
pub(super) mod sharing;
use super::*;
use crate::bindings::{Sequence, Step};
use crate::catalog::Value;
use crate::model::{DOCK, Profile, Target, WIRED, folders::Folders};
use crate::product::{Layers, Preference, Preferences, Profiles, StageOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Controls {
    name: String,
    buttons: Layers,
    settings: BTreeMap<u16, BTreeMap<String, Value>>,
    preferences: Preferences,
    stages: BTreeMap<u16, StageOptions>,
}
impl Controls {
    fn turn_path(value: &Preference) -> Option<&Path> {
        if let Preference::Turn(game) = value
            && let crate::catalog::turn::Program::File(path) = &game.program
        {
            Some(path)
        } else {
            None
        }
    }

    fn clear_approvals(&mut self) {
        self.preferences.remove(crate::product::stand::BINDING);
        for value in self.preferences.values_mut() {
            value.clear_hardware_approval();
        }
    }

    fn matches(&self, set: &Profiles) -> bool {
        // Compare only exchanged content. A missing path must not revoke an
        // independently approved local game or make a numbered copy of it.
        let mut local = Self::from(set, &self.name);
        local.preferences.retain(|key, value| {
            Self::turn_path(value).is_none() || self.preferences.contains_key(key)
        });
        self == &local
    }

    fn check_assignment(
        p: &crate::catalog::Product,
        profile: &str,
        shift: bool,
        key: &str,
        b: &crate::product::Assignment,
    ) -> Result<()> {
        ensure!(
            crate::product::defaults::allows_extra(p, key, shift, &b.binding),
            "Invalid output on {key}"
        );
        ensure!(
            p.layout()
                .buttons
                .iter()
                .any(|input| input.id == key && input.editable(p)),
            "Unknown or protected input in “{profile}”"
        );
        if b.binding.kind.is_macro() {
            ensure!(
                b.binding.value == 0 && b.binding.count > 0 && b.name.is_some(),
                "Missing local macro"
            );
        } else {
            ensure!(
                b.name.is_none() && b.binding.encode().is_ok(),
                "Invalid input assignment"
            );
        }
        Ok(())
    }

    fn from(set: &Profiles, name: &str) -> Self {
        let mut c = Self {
            name: name.into(),
            buttons: set.entries[name].clone(),
            settings: set.settings.get(name).cloned().unwrap_or_default(),
            preferences: set.preferences.get(name).cloned().unwrap_or_default(),
            stages: set.stage_options.get(name).cloned().unwrap_or_default(),
        };
        c.clear_approvals();
        c
    }
    fn insert(mut self, set: &mut Profiles, reserved: &BTreeSet<String>) -> Result<String> {
        self.clear_approvals();
        let original = self.name.clone();
        let mut n = 2;
        while reserved.contains(&self.name) || set.entries.contains_key(&self.name) {
            if !reserved.contains(&self.name) && self.matches(set) {
                return Ok(self.name);
            }
            self.name = keymaps::numbered(&original, n);
            n += 1;
        }
        let name = self.insert_fresh(set);
        ensure!(
            set.validate(),
            "Invalid device assignment in profile “{name}”"
        );
        Ok(name)
    }
    fn insert_fresh(mut self, set: &mut Profiles) -> String {
        // Backup restoration also inserts directly, bypassing the picker.
        self.clear_approvals();
        let name = self.name;
        if !self.settings.is_empty() {
            set.settings.insert(name.clone(), self.settings);
        }
        if !self.preferences.is_empty() {
            set.preferences.insert(name.clone(), self.preferences);
        }
        if !self.stages.is_empty() {
            set.stage_options.insert(name.clone(), self.stages);
        }
        set.entries.insert(name.clone(), self.buttons);
        name
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
enum Item {
    Device(Box<Profile>),
    Controls(Box<Controls>),
}
impl Item {
    fn name(&self) -> &str {
        match self {
            Self::Device(p) => &p.name,
            Self::Controls(p) => &p.name,
        }
    }
    fn references(&self) -> BTreeSet<&str> {
        match self {
            Self::Device(p) => p.macro_names.values().map(String::as_str).collect(),
            Self::Controls(p) => p
                .buttons
                .iter()
                .flat_map(|layer| layer.values().filter_map(|a| a.name.as_deref()))
                .collect(),
        }
    }
    fn check(&self, model: u16) -> Result<()> {
        self.check_on(
            model,
            PRODUCTS.get(&backup::catalog_pid(model)),
            Controls::check_assignment,
        )
    }
    fn check_on(
        &self,
        model: u16,
        product: Option<&crate::catalog::Product>,
        check_assignment: impl Fn(
            &crate::catalog::Product,
            &str,
            bool,
            &str,
            &crate::product::Assignment,
        ) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            !self.name().trim().is_empty()
                && self.name().len() <= 512
                && !self.name().contains('\0'),
            "Invalid profile name"
        );
        match self {
            Self::Device(p) => {
                ensure!(
                    target(model) == Some(p.target),
                    "Wrong device for “{}”",
                    p.name
                );
                ensure!(
                    p.target != Target::Dock || p.maps.is_empty(),
                    "A dock cannot import button assignments"
                );
                ensure!(
                    p.maps.iter().all(|(key, a)| if a.kind.is_macro() {
                        a.value == 0 && p.macro_names.contains_key(key)
                    } else {
                        !p.macro_names.contains_key(key)
                    }) && p.macro_names.keys().all(|key| p.maps.contains_key(key)),
                    "“{}” has a hardware-only macro. Assign its local copy before exporting.",
                    p.name
                );
                ensure!(
                    crate::model::ROUTES.iter().any(|r| p.validate(r).is_ok()),
                    "Invalid device profile “{}”",
                    p.name
                );
            }
            Self::Controls(c) => {
                let p = product
                    .filter(|p| !p.dedicated() && p.model == model)
                    .context("Unknown profile model")?;
                let switchblade = crate::catalog::switchblade::supported(p.model);
                ensure!(
                    !switchblade || c.buttons[1].is_empty(),
                    "Switchblade keys only support the standard layer"
                );
                for (shift, key, b) in c
                    .buttons
                    .iter()
                    .enumerate()
                    .flat_map(|(i, layer)| layer.iter().map(move |(key, b)| (i == 1, key, b)))
                {
                    check_assignment(p, &c.name, shift, key, b)?;
                }
                for &pid in c.settings.keys().chain(c.stages.keys()) {
                    ensure!(
                        PRODUCTS
                            .get(&pid)
                            .is_some_and(|d| !d.dedicated() && d.model == model),
                        "Settings belong to a different model"
                    );
                }
                for (&pid, stage) in &c.stages {
                    let limit = PRODUCTS[&pid]
                        .controls
                        .iter()
                        .find_map(|c| match c {
                            crate::catalog::Control::Dpi { max, .. }
                                if crate::catalog::local_stages(pid) =>
                            {
                                Some(*max)
                            }
                            crate::catalog::Control::Stages { max, .. } => Some(*max),
                            _ => None,
                        })
                        .context("This device has no sensitivity stages")?;
                    ensure!(
                        stage.disabled.len() <= 5
                            && stage.split.len() <= 5
                            && (stage.local.is_empty()
                                || stage.disabled.is_empty()
                                    && crate::catalog::local_stages(pid)
                                    && stage.local.len() <= 5
                                    && stage
                                        .local
                                        .iter()
                                        .all(|xy| crate::catalog::valid_stage(pid, *xy)))
                            && stage.active < stage.disabled.len().max(stage.local.len()).max(1)
                            && stage
                                .disabled
                                .iter()
                                .flatten()
                                .all(|n| (100..=limit).contains(n)),
                        "Invalid sensitivity stage"
                    );
                }
                for (&pid, settings) in &c.settings {
                    for (key, &value) in settings {
                        ensure!(
                            crate::catalog::saved::accepts(pid, key, value),
                            "Invalid or unavailable setting “{key}” in “{}”",
                            c.name
                        );
                    }
                }
                for (key, value) in &c.preferences {
                    if let crate::product::Preference::StandReview(review) = value {
                        ensure!(
                            p.model == crate::catalog::onboard::local::StandInput::PID
                                && key == crate::product::stand::FIELD
                                && review.valid(),
                            "Invalid imported button profile"
                        );
                    }
                    if let crate::product::Preference::Actuation(s) = value {
                        s.validate(p)?;
                    }
                    if let crate::product::Preference::AudioMixer(config) = value {
                        ensure!(config.valid(p.model), "Invalid Audio Mixer configuration");
                    }
                    if let crate::product::Preference::Parametric(bank) = value {
                        ensure!(bank.validate(p.model), "Invalid microphone EQ presets");
                    }
                    if let crate::product::Preference::Emote(animation) = value {
                        animation.validate(p.model)?;
                    }
                    let screens = matches!(value, crate::product::Preference::Switchblade(_));
                    ensure!(
                        screens == (key == crate::catalog::switchblade::KEY)
                            && (!screens || switchblade),
                        "Invalid Switchblade image preference for this device"
                    );
                    if let crate::product::Preference::CameraViews(bank) = value {
                        ensure!(bank.validate(p.model), "Invalid camera presets");
                    }
                    if let crate::product::Preference::Surfaces(bank) = value {
                        bank.validate(p.model)?;
                    }
                    if let crate::product::Preference::Wiring(layout) = value {
                        layout.validate(p.model)?;
                    }
                    let board = match value {
                        crate::product::Preference::BoardLayout(layout) => {
                            key == crate::catalog::board_ports::KEY && layout.valid(p.model)
                        }
                        _ => key != crate::catalog::board_ports::KEY,
                    };
                    ensure!(board, "Check the ARGB layout");
                    if let crate::product::Preference::Fans(plan) = value {
                        plan.validate_saved(p.model)?;
                    }
                    if let crate::product::Preference::Cooling(plan) = value {
                        plan.validate(p.model)?;
                    }
                    if let crate::product::Preference::SystemLighting(banks) = value {
                        banks.validate(p.model)?;
                    }
                    if let crate::product::Preference::LocalSwitches(settings) = value {
                        settings.validate(p)?;
                    }
                    if let crate::product::Preference::LocalInterrupt(rule) = value {
                        ensure!(
                            key == crate::game_keys::interrupt::FIELD,
                            "Invalid interruption preference"
                        );
                        crate::game_keys::interrupt::validate(p, rule)?;
                    }
                    if let crate::product::Preference::Strokes(map) = value {
                        map.validate(p)?;
                    }
                    if let crate::product::Preference::KeyPairs(pairs) = value {
                        pairs.validate()?;
                    }
                    if let crate::product::Preference::Wheel(w) = value {
                        ensure!(w.valid(), "Invalid scroll wheel options");
                    }
                }
            }
        }
        Ok(())
    }
    fn omit(&mut self, skip: &BTreeSet<&str>) {
        match self {
            Self::Device(p) => p.macro_names.retain(|key, n| {
                if !skip.contains(n.as_str()) {
                    return true;
                }
                p.maps.remove(key);
                false
            }),
            Self::Controls(c) => {
                for layer in &mut c.buttons {
                    layer.retain(|_, a| a.name.as_deref().is_none_or(|n| !skip.contains(n)));
                }
            }
        }
    }
    fn relink(&mut self, names: &BTreeMap<&str, String>) -> Result<()> {
        let relink = |s: &mut String| -> Result<()> {
            *s = names
                .get(s.as_str())
                .context("Missing macro dependency")?
                .clone();
            Ok(())
        };
        match self {
            Self::Device(p) => {
                for n in p.macro_names.values_mut() {
                    relink(n)?;
                }
            }
            Self::Controls(c) => {
                for s in c
                    .buttons
                    .iter_mut()
                    .flat_map(|l| l.values_mut())
                    .filter_map(|a| a.name.as_mut())
                {
                    relink(s)?;
                }
            }
        }
        Ok(())
    }
    fn merge(self, lib: &mut Library, model: u16, reserved: &BTreeSet<String>) -> Result<String> {
        match self {
            Self::Device(mut p) => {
                p.disambiguate_import();
                let base = p.name.clone();
                let mut n = 2;
                loop {
                    if !reserved.contains(&p.name) {
                        let Some(old) = lib
                            .profiles
                            .iter()
                            .find(|x| x.target == p.target && x.name == p.name)
                        else {
                            break;
                        };
                        if old == p.as_ref() {
                            return Ok(p.name);
                        }
                    }
                    p.name = keymaps::numbered(&base, n);
                    n += 1;
                }
                let name = p.name.clone();
                lib.profiles.push(*p);
                Ok(name)
            }
            Self::Controls(c) => c.insert(lib.products.entry(model).or_default(), reserved),
        }
    }
}

fn target(model: u16) -> Option<Target> {
    match model {
        WIRED => Some(Target::Mouse),
        DOCK => Some(Target::Dock),
        _ => None,
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Portable {
    version: u8,
    model: u16,
    profiles: Vec<Item>,
    macros: Vec<Sequence>,
    #[serde(default, skip_serializing_if = "Folders::is_empty")]
    folders: Folders,
}
impl Portable {
    // The original format already distinguishes Device and Controls.
    // Keep storing the canonical model, even when the editors differ.
    pub(super) fn editor(&self) -> u16 {
        match self.profiles.first() {
            Some(Item::Controls(_)) => backup::catalog_pid(self.model),
            _ => self.model,
        }
    }
    fn choices(&self, options: &mut Options) -> Result<()> {
        ensure!(self.version == 1, "Unsupported profile file version");
        // The picker may view a larger library. Enforce the transfer limit
        // on the actual selection and on the full contents of incoming files.
        ensure!(!self.profiles.is_empty(), "Choose one to 512 profiles");
        let controls = matches!(self.profiles[0], Item::Controls(_));
        ensure!(
            self.profiles
                .iter()
                .all(|p| matches!(p, Item::Controls(_)) == controls),
            "Unknown profile model"
        );
        options.model = self.model;
        for p in &self.profiles {
            let mut row = Choice::new(p.name());
            if let Item::Controls(c) = p {
                c.keymap_options(&mut row);
                row.turn_paths = c
                    .preferences
                    .values()
                    .filter_map(Controls::turn_path)
                    .map(Path::to_owned)
                    .collect();
            }
            for name in p.references() {
                row.add(name, name);
            }
            options.rows.push(row);
        }
        if self.dependencies().is_ok_and(|rows| rows.iter().flat_map(|m| &m.steps).any(|step| {
            let Step::Switch(action) = step else { return false };
            use crate::bindings::switch::Action;
            matches!(action.as_ref(), Action::Local(_))
                || matches!(action.as_ref(), Action::Choose { source, .. } if source.get("localProfile").is_some())
        })) {
            options.warnings.push(crate::bindings::switch::REVIEW_LOCAL.into());
        }
        Ok(())
    }
    pub(super) fn library(lib: &Library, editor: u16, options: &mut Options) -> Result<Self> {
        let model = PRODUCTS
            .get(&editor)
            .context("Unknown device in profile file")?
            .model;
        let profiles = if let Some(t) = target(editor) {
            lib.profiles
                .iter()
                .filter(|p| p.target == t)
                .map(|p| {
                    let mut profile = p.clone();
                    for (k, b) in &mut profile.maps {
                        if b.kind.is_macro() && profile.macro_names.contains_key(k) {
                            b.value = 0;
                        }
                    }
                    Item::Device(Box::new(profile))
                })
                .collect()
        } else {
            let set = lib
                .products
                .get(&model)
                .context("Save a local profile first")?;
            set.entries
                .keys()
                .map(|n| Item::Controls(Box::new(Controls::from(set, n))))
                .collect()
        };
        let this = Self {
            version: 1,
            model,
            profiles,
            macros: lib.macros.clone(),
            folders: lib.folders.clone(),
        };
        this.choices(options)?;
        if lib
            .pending_switches
            .iter()
            .any(|hint| hint.source.model == editor)
        {
            options
                .warnings
                .push("Pending profile switches stay in this workspace.".into());
        }
        Ok(this)
    }
    pub(super) fn open(data: &[u8], options: &mut Options) -> Result<Self> {
        use serde::de::IgnoredAny;
        // Count entries without constructing profiles, editor actions or
        // arbitrary JSON switch selectors. IgnoredAny takes no space per row.
        #[derive(Deserialize)]
        struct Inventory {
            profiles: Vec<IgnoredAny>,
            macros: Vec<Steps>,
        }
        #[derive(Deserialize)]
        struct Steps {
            steps: Vec<IgnoredAny>,
        }
        crate::synapse::json::Budget::default().check(data)?;
        let counts: Inventory = serde_json::from_slice(data)?;
        ensure!(
            counts.profiles.len() <= MAX_PROFILES,
            "Choose one to 512 profiles"
        );
        ensure!(counts.macros.len() <= 4096, "Too many macros");
        ensure!(
            counts.macros.iter().all(|m| m.steps.len() <= 100_000),
            "Too many rows in this draft"
        );
        let this: Self = serde_json::from_slice(data)?;
        this.choices(options)?;
        this.check()?;
        Ok(this)
    }
    fn check(&self) -> Result<()> {
        ensure!(self.macros.len() <= 4096, "Too many macros");
        self.folders.validate(&self.macros)?;
        for seq in &self.macros {
            seq.validate_structure()?;
            ensure!(
                !seq.name.trim().is_empty() && seq.name.len() <= 99 && !seq.name.contains('\0'),
                "Invalid macro name"
            );
            ensure!(
                !seq.steps.iter().any(|s| matches!(s, Step::LegacyMacro(_))),
                "Review unresolved nested macros before exporting."
            );
        }
        let mut seen = BTreeSet::new();
        for p in &self.profiles {
            ensure!(seen.insert(p.name()), "Duplicate profile in file");
            p.check_portable(self.model)?;
        }
        ensure!(
            self.dependencies()?.len() == self.macros.len(),
            "Unreferenced or duplicated macros in this file"
        );
        Ok(())
    }
    fn dependencies(&self) -> Result<Vec<&Sequence>> {
        self.resolve(self.profiles.iter().flat_map(Item::references))
    }
    fn resolve<'a>(
        &'a self,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<&'a Sequence>> {
        let mut index = BTreeMap::new();
        for m in &self.macros {
            ensure!(
                index.insert(m.name.as_str(), m).is_none(),
                "Ambiguous macro name"
            );
        }
        let mut roots = Vec::new();
        for name in names {
            roots.push(
                *index
                    .get(name)
                    .with_context(|| format!("Missing local macro “{name}”"))?,
            );
        }
        Sequence::dependency_order(roots, &self.macros)
    }
    pub(super) fn select(mut self, options: &Options) -> Result<Self> {
        self.check_links(options)?;
        self.profiles = self
            .profiles
            .into_iter()
            .zip(&options.rows)
            .filter_map(|(mut item, c)| {
                if !c.enabled {
                    return None;
                }
                item.omit(&c.omissions());
                item.apply_sharing(&options.sharing);
                if let Item::Controls(controls) = &mut item {
                    controls.omit_switches(c);
                    // Older exports can contain the source PID. Remove it
                    // before duplicate detection, never just on insertion.
                    controls.clear_approvals();
                    if !options.include_turn_paths {
                        // Never widen an exact path into a filename match.
                        controls
                            .preferences
                            .retain(|_, value| Controls::turn_path(value).is_none());
                    }
                }
                Some(item)
            })
            .collect();
        ensure!(!self.profiles.is_empty(), "Select at least one profile");
        ensure!(
            self.profiles.len() <= MAX_PROFILES,
            "Choose one to 512 profiles"
        );
        self.macros = self.dependencies()?.into_iter().cloned().collect();
        crate::bindings::switch::clear_local_approvals(&mut self.macros);
        self.folders = self.folders.subset(&self.macros);
        self.check()?;
        Ok(self)
    }
    pub(super) fn merge(
        mut self,
        lib: &Library,
        choices: &crate::model::reuse::Choices,
    ) -> Result<(Library, String)> {
        let mut out = lib.clone();
        let names = out.merge_group(&self.macros, choices)?;
        let mut messages = Vec::new();
        for (old, new) in &names {
            if old != new {
                messages.push(format!("Macro · {old} → {new}"));
            }
        }
        out.folders
            .import(&self.folders, &out.macros[lib.macros.len()..], Some(&names));
        let mut original = Vec::with_capacity(self.profiles.len());
        for item in &mut self.profiles {
            original.push(item.name().to_owned());
            item.relink(&names)?;
        }
        // A shared file never carries pending profile switches. An otherwise
        // identical profile awaiting a decision is a different draft. Protect
        // only its own editor, including when resolving a whole keypad bank.
        let editor = self.editor();
        let pending = lib
            .pending_switches
            .iter()
            .filter(|h| h.source.model == editor)
            .map(|h| h.source.name.clone())
            .collect::<BTreeSet<_>>();
        // Reserve the other originals even if two profiles currently have
        // identical settings. Each one can be edited independently later.
        let mut reserved = pending.clone();
        reserved.extend(original.iter().cloned());
        self.resolve_banks_with(
            lib,
            |from, name| !pending.contains(name) && (name == from || !reserved.contains(name)),
            |base, bank| messages.push(format!("Keymaps · {base} → {bank}")),
        )?;
        for (item, before) in self.profiles.into_iter().zip(original) {
            if !pending.contains(&before) {
                reserved.remove(&before);
            }
            let name = item.merge(&mut out, self.model, &reserved)?;
            reserved.insert(name.clone());
            if name != before {
                messages.push(format!("Profile · {before} → {name}"));
            }
        }
        Ok((out, messages.join("\n")))
    }
    pub(super) fn write(self, dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        let out = dir.join(format!("profiles-{:04X}-{now}.unsynapsed", self.editor()));
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        unsynapsed_base::storage::write_pretty_json(&mut temp, &self)?;
        temp.as_file().sync_all()?;
        ensure!(
            temp.as_file().metadata()?.len() <= LIMIT,
            "Export exceeds 32 MiB. Choose fewer profiles."
        );
        let verified = Self::open(&fs::read(temp.path())?, &mut Options::default())?;
        ensure!(verified == self, "Profile file failed verification");
        temp.persist_noclobber(&out)?;
        Ok(out)
    }
}

#[cfg(test)]
#[test]
fn board_transfer_requires_the_correct_model_and_only_unambiguous_lengths() {
    use crate::{
        catalog::board_ports::{KEY, Layout, PID},
        product::Preference,
    };
    let check = |model, key: &str, value| {
        let mut exported = Controls::from(&Profiles::default(), "Default");
        exported.preferences.insert(key.into(), value);
        Item::Controls(Box::new(exported)).check(model)
    };
    let board = |n| {
        let mut layout = Layout::default();
        layout.0[0].lengths = vec![n];
        Preference::BoardLayout(Box::new(layout))
    };
    assert!(check(PID, KEY, board(80)).is_ok());
    assert!(check(PID, KEY, board(30)).is_err());
    assert!(check(PID, KEY, Preference::Toggle(true)).is_err());
    assert!(check(PID, "other", board(24)).is_err());
    assert!(check(crate::catalog::strips::USB, KEY, board(24)).is_err());
}

#[cfg(test)]
#[test]
fn stand_transfer_preserves_drafts_without_activating_a_local_rule_book() -> Result<()> {
    use crate::product::{
        Preference,
        stand::{BINDING, FIELD, Hint, Kind, Review},
    };

    let mut local = Profiles::default();
    let review = Review([(Kind::Macro, [Some(Hint::Select), None])].into());
    let fields = local.preferences.entry("Default".into()).or_default();
    let reference = Preference::Choice("a".repeat(64));
    fields.insert(BINDING.into(), reference.clone());
    fields.insert(FIELD.into(), Preference::StandReview(review.clone()));
    let mut exported = Controls::from(&local, "Default");
    assert!(!exported.preferences.contains_key(BINDING));
    assert_eq!(exported.preferences[FIELD], Preference::StandReview(review));
    // Older files and hand-edited inputs can contain the local key.
    exported
        .preferences
        .insert(BINDING.into(), reference.clone());
    exported.name = "Transferred".into();
    let pending = BTreeSet::new();
    assert_eq!(
        exported.clone().insert(&mut local, &pending)?,
        "Transferred"
    );
    assert_eq!(
        exported.clone().insert(&mut local, &pending)?,
        "Transferred"
    );
    assert!(!local.preferences["Transferred"].contains_key(BINDING));
    assert_eq!(local.preferences["Default"][BINDING], reference);
    exported.name = "Restored".into();
    exported.insert_fresh(&mut local);
    assert!(!local.preferences["Restored"].contains_key(BINDING));
    Ok(())
}
