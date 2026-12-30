mod animation;
mod targets;
use super::*;
use crate::{
    studio::exchange::{self, Entry},
    ui::{
        file_browser::{Browser, Kind},
        imports::Pending,
    },
};
use std::{collections::BTreeSet, path::PathBuf};

enum Phase {
    Choose,
    Opening(Pending<crate::chroma::animation::Animation>),
    Reading(Pending<exchange::Review>),
    Rendering(Pending<animation::Rendered>),
    LargeClip(animation::Rendered),
    Writing(Pending<PathBuf>),
    Review(exchange::Review),
    Saved(PathBuf),
    Done(String),
}
pub(super) struct Transfer {
    path: String,
    browser: Browser,
    error: Option<String>,
    exports: Option<BTreeSet<String>>,
    animation: animation::Picker,
    phase: Phase,
    issues: Option<Vec<Vec<targets::Issue>>>,
}

fn title_of(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        "Timeline".into()
    } else {
        s.chars().take(48).collect()
    }
}

fn merge(source: &Preferences, entries: &[Entry]) -> (Preferences, Vec<String>) {
    let mut p = source.clone();
    let mut added = Vec::new();
    for entry in entries.iter().filter(|e| e.selected) {
        let Some(t) = &entry.data else { continue };
        let base = title_of(&entry.title);
        let mut name = base.clone();
        for n in 2.. {
            if p.timelines.get(&name) == Some(t) {
                break;
            }
            if !p.scene_name_taken(&name) {
                p.timelines.insert(name.clone(), t.clone());
                added.push(name);
                break;
            }
            let stem = base
                .rsplit_once(" (")
                .filter(|(_, n)| {
                    n.strip_suffix(')')
                        .is_some_and(|v| v.parse::<usize>().is_ok())
                })
                .map_or(base.as_str(), |v| v.0);
            name = format!("{} ({n})", stem.chars().take(39).collect::<String>());
        }
    }
    (p, added)
}

fn review_layers(ui: &mut Ui, timeline: &Timeline) {
    let mut folder = None;
    for (i, layer) in timeline.layers.iter().enumerate() {
        if folder != layer.folder.as_ref() {
            folder = layer.folder.as_ref();
            if let Some(group) = folder {
                let label = format!("{} · {}", tr("Folder"), group.name);
                if group.visible {
                    ui.strong(label);
                } else {
                    ui.strong(format!("{label} · {}", tr("Disabled")));
                }
            }
        }
        let details = |ui: &mut Ui| {
            let label = effect_label(layer.kind);
            let name = if layer.name == label {
                label.to_owned()
            } else {
                format!("{} · {label}", layer.name)
            };
            if layer.enabled() {
                ui.label(name);
            } else {
                caption(ui, format!("{name} · {}", tr("Disabled")));
            }
            let device = layer.target.map_or(tr("All devices"), output_name);
            let region = if layer.selection_cleared() {
                tr("None").to_owned()
            } else if let Some(pixels) = &layer.pixels {
                trf!("{0} LEDs", pixels.cells.len())
            } else if layer.mask.is_empty() {
                tr("All zones").to_owned()
            } else {
                let ids = layer
                    .mask
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{} · {ids}", tr("Lighting zones"))
            };
            let mut detail = format!("{device} · {region}");
            if layer.opacity != 100 {
                detail.push_str(&format!(" · {} {}%", tr("Opacity"), layer.opacity));
            }
            caption(ui, detail);
        };
        if folder.is_some() {
            ui.indent(i, details);
        } else {
            details(ui);
        }
    }
}

fn pack_selection(ui: &mut Ui, entries: &mut [Entry]) {
    let available = entries.iter().filter(|e| e.data.is_some()).count();
    if available < 2 {
        return;
    }
    let mut selected = entries
        .iter()
        .filter(|e| e.selected && e.data.is_some())
        .count();
    ui.horizontal_wrapped(|ui| {
        let all = selected == available;
        let label = if all {
            tr("Deselect all")
        } else {
            tr("Select all")
        };
        if small(ui, label).clicked() {
            for entry in entries {
                entry.selected = !all && entry.data.is_some();
            }
            selected = if all { 0 } else { available };
        }
        caption(ui, trf!("{0} selected", selected));
    });
}

fn review_entry(ui: &mut Ui, e: &mut Entry, issues: &[targets::Issue]) {
    ui.separator();
    ui.add_enabled(
        e.data.is_some(),
        Checkbox::new(&mut e.selected, title_of(&e.title)),
    );
    if let Some(t) = &e.data {
        let seconds = format!("{:.2}", t.length as f32 / 1000.);
        let summary = if t.layers.len() == 1 {
            trf!("1 layer · {0} s", seconds)
        } else {
            trf!("{0} layers · {1} s", t.layers.len(), seconds)
        };
        CollapsingHeader::new(summary)
            .id_salt("lighting-layers")
            .show(ui, |ui| review_layers(ui, t));
    }
    let mut notes = e
        .review_notes()
        .map(notice)
        .chain(issues.iter().map(targets::Issue::label));
    let warning = Color32::from_rgb(243, 185, 101);
    for note in notes.by_ref().take(2) {
        ui.colored_label(warning, note);
    }
    let count = e.notes.len() + issues.len();
    if count > 2 {
        CollapsingHeader::new(trf!("And {0} more issues", count - 2))
            .id_salt("lighting-notes")
            .show(ui, |ui| {
                for note in notes {
                    ui.colored_label(warning, note);
                }
            });
    }
}

fn transfer_done(ui: &mut Ui, text: &str) -> bool {
    // A large pack can produce up to 256 saved names. Keep Close in view.
    ScrollArea::vertical()
        .id_salt("lighting-result")
        .max_height((ui.ctx().content_rect().height() - 180.).clamp(100., 420.))
        .show(ui, |ui| ui.label(text));
    command(ui, tr("Close")).clicked()
}

impl Transfer {
    fn picker(export: Option<BTreeSet<String>>) -> Box<Self> {
        let path = if export.is_some() {
            crate::storage::exports()
                .map(|d| d.display().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        Box::new(Self {
            path,
            browser: Browser::default(),
            error: None,
            animation: animation::Picker::new(export.as_ref().and_then(|s| s.first().cloned())),
            exports: export,
            phase: Phase::Choose,
            issues: None,
        })
    }
    fn read(&mut self, paths: Vec<PathBuf>) {
        self.issues = None;
        self.animation = animation::Picker::default();
        self.path = match paths.as_slice() {
            [path] => path.display().to_string(),
            _ => String::new(),
        };
        self.error = None;
        self.browser.close();
        match Pending::spawn(move || exchange::review(&paths)) {
            Ok(p) => self.phase = Phase::Reading(p),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn choose(&mut self, ui: &mut Ui, p: &Preferences) {
        if ui
            .checkbox(
                &mut self.animation.enabled,
                tr("Chroma animation (.chroma)"),
            )
            .changed()
        {
            self.error = None;
            self.browser.close();
            self.animation.reset();
            if self.exports.is_none() {
                self.path.clear();
            }
        }
        let mode = if self.exports.is_some() {
            Kind::Folder
        } else if self.animation.enabled {
            Kind::Animation
        } else {
            Kind::Lighting
        };
        if self.animation.enabled {
            self.animation.show(
                ui,
                p,
                file_browser::input_path(&self.path),
                self.exports.is_some(),
            );
        } else if let Some(picks) = &mut self.exports {
            ui.label(tr(
                "Choose the saved timelines to include in the local lighting backup.",
            ));
            ScrollArea::vertical().max_height(140.).show(ui, |ui| {
                for name in p.timelines.keys() {
                    let mut on = picks.contains(name);
                    if ui.checkbox(&mut on, name).changed() {
                        if on {
                            picks.insert(name.clone());
                        } else {
                            picks.remove(name);
                        }
                    }
                }
            });
        } else {
            ui.label(tr(
                "Choose a .ChromaEffects file or .unsynapsed-lighting backup.",
            ));
            caption(ui, tr(exchange::BATCH_LIMIT));
        }
        let hint = if mode == Kind::Folder {
            tr("Destination folder")
        } else {
            tr("Lighting file")
        };
        if self.animation.clip.is_none() {
            self.browser.path_row(ui, &mut self.path, mode, hint);
        }
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, notice(error));
        }
    }
    fn actions(&mut self, ui: &mut Ui, p: &Preferences) -> bool {
        let exporting = self.exports.is_some();
        let valid = !self.path.trim().is_empty()
            && if self.animation.enabled {
                self.animation.ready(p, exporting)
            } else {
                self.exports.as_ref().is_none_or(|s| !s.is_empty())
            };
        let label = if exporting {
            tr("Export")
        } else if self.animation.enabled && self.animation.clip.is_none() {
            tr("Next")
        } else {
            tr("Review")
        };
        if primary(ui, label, valid) {
            let path = file_browser::input_path(&self.path).to_owned();
            self.error = None;
            self.browser.close();
            if self.animation.enabled {
                match self.animation.start(p, path, exporting) {
                    Ok(phase) => self.phase = phase,
                    Err(e) => self.error = Some(e.to_string()),
                }
            } else if let Some(names) = &self.exports {
                let data = names
                    .iter()
                    .filter_map(|n| p.timelines.get(n).map(|t| (n.clone(), t.clone())))
                    .collect();
                match Pending::spawn(move || exchange::export(&path, data)) {
                    Ok(job) => self.phase = Phase::Writing(job),
                    Err(e) => self.error = Some(e.to_string()),
                }
            } else {
                self.read(vec![path]);
            }
        }
        if self.animation.clip.is_some() && command(ui, tr("Back")).clicked() {
            self.animation.reset();
            self.error = None;
        }
        command(ui, tr("Cancel")).clicked()
    }
    fn poll(&mut self, ctx: &Context) {
        let result = match &self.phase {
            Phase::Opening(job) => job.poll(ctx).map(|r| {
                r.map(|clip| {
                    self.animation.clip = Some(clip);
                    Phase::Choose
                })
            }),
            Phase::Reading(job) => job.poll(ctx).map(|r| r.map(Phase::Review)),
            Phase::Rendering(job) => job
                .poll(ctx)
                .map(|r| r.and_then(animation::Rendered::checked)),
            Phase::Writing(job) => job.poll(ctx).map(|r| {
                r.map(|path| {
                    if self.animation.enabled {
                        Phase::Saved(path)
                    } else {
                        Phase::Done(format!("Saved the lighting backup in {}", path.display()))
                    }
                })
            }),
            _ => None,
        };
        if let Some(r) = result {
            self.phase = r.unwrap_or_else(|e| {
                self.error = Some(format!("{e:#}"));
                Phase::Choose
            });
        }
    }
}
impl Editor {
    pub(super) fn transfer_buttons(&mut self, ui: &mut Ui, p: &Preferences) {
        if small(ui, tr("Import")).clicked() {
            self.files = Some(Transfer::picker(None));
        }
        if ui
            .add_enabled(!p.timelines.is_empty(), Button::new(tr("Export")))
            .on_hover_text(tr("Export saved timelines"))
            .clicked()
        {
            let selected = self.loaded.clone().into_iter().collect();
            self.files = Some(Transfer::picker(Some(selected)));
        }
    }
}

impl App {
    pub(in crate::ui) fn drop_lighting(&mut self, files: &[PathBuf]) {
        let studio = &mut self.desk.prefs.studio;
        if studio.pending.is_some() {
            return;
        }
        // Don't start work until an open button assignment is resolved.
        // Keep the over-limit case bounded even when deferring a large drop.
        let paths = files[..files.len().min(exchange::MAX_FILES + 1)].to_vec();
        if let Some(transfer) = &mut studio.files {
            if transfer.exports.is_none() && matches!(transfer.phase, Phase::Choose) {
                transfer.read(paths);
            }
            return;
        }
        if self.defer_assignment(assignment::Leave::LightingFiles(paths.clone())) {
            return;
        }
        self.go(Screen::GamerRoom);
        self.desk.prefs.room_tab = super::super::RoomTab::Studio;
        let mut transfer = Transfer::picker(None);
        transfer.read(paths);
        self.desk.prefs.studio.files = Some(transfer);
    }
    pub(in crate::ui) fn studio_writing(&self) -> bool {
        self.desk
            .prefs
            .studio
            .files
            .as_ref()
            .is_some_and(|s| matches!(s.phase, Phase::Writing(_)))
    }
    pub(super) fn lighting_files(&mut self, ctx: &Context) {
        let Some(mut x) = self.desk.prefs.studio.files.take() else {
            return;
        };
        x.poll(ctx);
        let p = &self.desk.prefs.data;
        let mut close = false;
        let mut apply = None;
        let exporting = x.exports.is_some();
        let m = Modal::new(Id::new("studio-transfer")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(220., 520.));
            heading(ui, if exporting { tr("Export lighting") } else { tr("Import lighting") });
            match &mut x.phase {
                Phase::Choose => {
                    ScrollArea::vertical().id_salt("lighting-options")
                        .max_height((ctx.content_rect().height()-180.).clamp(80.,440.))
                        .show(ui,|ui|x.choose(ui,p));
                    close=ui.horizontal_wrapped(|ui|x.actions(ui,p)).inner;
                }
                Phase::Opening(_) | Phase::Reading(_) => {
                    ui.spinner();
                    ui.label(tr("Reading lighting file…"));
                    close = command(ui, tr("Cancel")).clicked();
                }
                Phase::Rendering(_) => {
                    ui.spinner();
                    ui.label(tr("Saving…"));
                    close = command(ui, tr("Cancel")).clicked();
                }
                Phase::LargeClip(rendered) => {
                    ui.colored_label(
                        Color32::from_rgb(243, 185, 101),
                        crate::ui::game_lighting::native_limit(&rendered.clip),
                    );
                    if primary(ui, tr("Export"), true) {
                        x.phase = rendered.write().unwrap_or_else(|e| {
                            x.error = Some(format!("{e:#}"));
                            Phase::Choose
                        });
                    } else {
                        close = command(ui, tr("Cancel")).clicked();
                    }
                }
                Phase::Writing(_) => {
                    ui.spinner();
                    ui.label(if x.animation.enabled {tr("Saving…")} else {tr("Saving lighting backup…")});
                }
                Phase::Saved(path) => {
                    ui.label(tr("Saved"));
                    close=transfer_done(ui,&path.display().to_string());
                }
                Phase::Done(text) => close = transfer_done(ui, &notice(text)),
                Phase::Review(exchange::Review { entries, sources }) => {
                    ui.label(tr("Import into Studio. Identical copies are skipped. Different effects with the same name get a new name."));
                    if x.animation.enabled {
                        ui.label(tr("Imported animations start at 35% brightness."));
                    } else {
                        ui.label(tr("Synapse effects start at 35% brightness. Adjust the level in Studio after importing."));
                    }
                    caption(ui, tr("This saves locally. It won't start playback or change the devices."));
                    // Snapshot the current editor once. Never undo a deliberate
                    // offline selection on a later repaint or inventory change.
                    let issues = x.issues.get_or_insert_with(|| targets::review(entries, |t, out| self.import_target(t, out)));
                    pack_selection(ui, entries);
                    let remaining = ctx.content_rect().height() - ui.min_rect().height();
                    ScrollArea::vertical()
                        .max_height((remaining - 125.).clamp(76., 420.))
                        .show(ui, |ui| {
                            for (i, e) in entries.iter_mut().enumerate() {
                                if let Some(file) = sources.get(&i) {
                                    ui.add_space(6.);
                                    ui.add(Label::new(RichText::new(file.as_str()).strong()).wrap());
                                }
                                ui.push_id(i, |ui| review_entry(ui, e, &issues[i]));
                            }
                        });
                    ui.horizontal_wrapped(|ui| {
                        if primary(ui, tr("Import selected"), entries.iter().any(|e| e.selected && e.data.is_some())) {
                            apply = Some(merge(p, entries));
                        }
                        close = command(ui, tr("Cancel")).clicked();
                    });
                }
            }
        });
        if let Some((next, names)) = apply {
            let clean = !self.studio_dirty();
            if names.is_empty() {
                x.phase = Phase::Done("The selected timelines are already in Studio.".into());
            } else if self.store_preferences(next) {
                if clean {
                    self.studio_request(controls::Intent::Load(names[0].clone()));
                }
                x.phase = Phase::Done(format!(
                    "Imported {} timeline(s). Saved as {}",
                    names.len(),
                    names.join(", ")
                ));
            } else {
                x.phase = Phase::Done(
                    "Could not verify the imported timelines. Reopen the library before trying again.".into(),
                );
            }
        }
        if matches!(x.phase, Phase::Writing(_)) || !close && !m.should_close() {
            self.desk.prefs.studio.files = Some(x);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_the_pack_excludes_failed_entries_and_needs_explicit_import() {
        let ctx = Context::default();
        let mut rows = [true, false, true].map(|ok| Entry {
            title: "Glow".into(),
            data: ok.then(Timeline::default),
            notes: BTreeSet::new(),
            selected: false,
        });
        let mut draw = |events: Vec<Event>| {
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 120.))),
                    ..Default::default()
                },
                |ui| pack_selection(ui, &mut rows),
            );
            let pos = frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t)
                        if [tr("Select all"), tr("Deselect all")].contains(&t.galley.text()) =>
                    {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            (pos, rows.each_ref().map(|e| e.selected))
        };
        let mut click = |from, to| {
            let (pos, selected) = draw(vec![]);
            assert_eq!(selected, from);
            for pressed in [true, false] {
                let (_, after) = draw(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
                assert_eq!(after, if pressed { from } else { to });
            }
        };
        click([false; 3], [true, false, true]);
        click([true, false, true], [false; 3]);
    }

    #[test]
    fn a_large_pack_scrolls_without_hiding_close() {
        let names = (1..=256)
            .map(|i| format!("Lighting timeline {i}"))
            .collect::<Vec<_>>();
        let receipt = format!("Imported 256 timeline(s). Saved as {}", names.join(", "));
        let ctx = Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(340., 440.));
        let input = RawInput {
            screen_rect: Some(rect),
            ..Default::default()
        };
        let frame = crate::ui::offscreen_frame(&ctx, input, |ui| {
            heading(ui, tr("Import lighting"));
            assert!(!transfer_done(ui, &receipt));
        });
        assert!(
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t)
            if t.galley.text().contains("Lighting timeline 256")
                && t.visual_bounding_rect().height() > s.clip_rect.height()))
        );
        assert!(
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, Shape::Text(t)
            if t.galley.text() == tr("Close") && rect.contains_rect(t.visual_bounding_rect())))
        );
    }

    #[test]
    fn import_review_translates_warnings_and_effects_but_preserves_names() {
        use crate::{i18n::Language, studio::Folder};
        let mut layer = Layer::new(crate::studio::Kind::Static, 500);
        layer.name = "Save".to_owned();
        layer.opacity = 40;
        layer.folder = Some(Folder {
            name: "Settings".into(),
            visible: false,
        });
        layer.target = Some(Output::Product(0x0086));
        let mut entry = Entry {
            title: "Cancel".into(),
            data: Some(Timeline {
                layers: vec![layer],
                ..Default::default()
            }),
            notes: BTreeSet::from([
                "Skipped lighting · Studio cannot map a lighting region on Basilisk Ultimate."
                    .into(),
                "Skipped a layer. Unsupported Studio effect “Save”.".into(),
            ]),
            selected: false,
        };
        let mut tidal = Entry {
            title: "Tide".into(),
            data: None,
            notes: BTreeSet::from([
                "Skipped a layer. Studio cannot import Tidal from Synapse 3 XML. Add the layer manually.".into(),
                "Tidal uses speed 10 for values outside 0–50.".into(),
            ]),
            selected: false,
        };
        let ctx = Context::default();
        for &language in Language::ALL {
            language.activate();
            crate::ui::configure_fonts(&ctx);
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 740.))),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(1.5);
            let frame = crate::ui::offscreen_frame(&ctx, input, |ui| {
                review_entry(ui, &mut entry, &[]);
                review_layers(ui, entry.data.as_ref().unwrap());
                review_entry(ui, &mut tidal, &[]);
            });
            let visible = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => {
                        assert!(
                            s.clip_rect
                                .expand(2.)
                                .contains_rect(t.visual_bounding_rect()),
                            "{language:?} {}",
                            t.galley.text()
                        );
                        Some(t.galley.text())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            for expected in [
                "Cancel".to_owned(),
                trf!(
                    "Skipped lighting · {0}",
                    trf!(
                        "Studio cannot map a lighting region on {0}.",
                        "Basilisk Ultimate"
                    )
                ),
                trf!(
                    "Skipped a layer. {0}",
                    trf!("Unsupported Studio effect “{0}”.", "Save")
                ),
                trf!(
                    "Skipped a layer. {0}",
                    tr("Studio cannot import Tidal from Synapse 3 XML. Add the layer manually.")
                ),
                tr("Tidal uses speed 10 for values outside 0–50.").to_owned(),
                format!("{} · Settings · {}", tr("Folder"), tr("Disabled")),
                format!(
                    "Basilisk Ultimate · {} · {} 40%",
                    tr("All zones"),
                    tr("Opacity")
                ),
                format!("Save · {} · {}", tr("Static"), tr("Disabled")),
            ] {
                assert!(
                    visible.contains(&expected.as_str()),
                    "{language:?} {expected} {visible:?}"
                );
            }
            assert!(!entry.selected && !tidal.selected);
        }
        Language::English.activate();
    }

    #[test]
    fn audio_import_only_saves_the_timeline_and_opens_a_paused_draft() {
        let prefs = Preferences::default();
        let mut timeline = Timeline::default();
        timeline.layers = vec![Layer::new(crate::studio::Kind::Audio, timeline.length)];
        let mut entries = [Entry {
            title: "Meter".into(),
            data: Some(timeline.clone()),
            notes: BTreeSet::new(),
            selected: false,
        }];
        let (unchanged, names) = merge(&prefs, &entries);
        assert!(unchanged == prefs && names.is_empty());
        entries[0].selected = true;
        let (mut saved, names) = merge(&prefs, &entries);
        assert_eq!(names, ["Meter"]);
        let mut editor = Editor {
            animation: Some((Instant::now(), 500)),
            ..Default::default()
        };
        editor.load(&names[0], saved.timelines.remove(&names[0]).unwrap());
        assert!(saved == prefs);
        assert_eq!(editor.draft, timeline);
        assert_eq!(editor.position, 0);
        assert!(editor.animation.is_none() && editor.pending.is_none());
        assert_eq!(editor.canvas.retry_lighting, None);
    }

    #[test]
    fn importing_an_effect_cannot_arm_an_orphaned_linked_game() {
        let mut prefs = Preferences::default();
        let mut game = crate::games::Game::new_link();
        game.scenes.insert(Output::Mouse, "Night".into());
        game.profile_lighting
            .insert(Output::Dock, "Night (2)".into());
        prefs.games.insert("game.exe".into(), game);
        let data = serde_json::to_vec(&prefs).unwrap();
        let prefs = Preferences::decode(Some(&data)).unwrap();
        let rows = [Entry {
            title: "Night".into(),
            data: Some(Timeline::default()),
            notes: BTreeSet::new(),
            selected: true,
        }];
        let (after, names) = merge(&prefs, &rows);
        assert_eq!(names, ["Night (2)"]);
        assert!(!after.timelines.contains_key("Night"));
        assert!(after.games == prefs.games);
        assert!(merge(&after, &rows).1.is_empty());
    }
    #[test]
    fn mixed_import_retries_keep_custom_names_without_new_suffixes() {
        let mut prefs = Preferences::default();
        let base = Timeline::default();
        prefs.timelines.insert("Color (1)".into(), base.clone());
        prefs.startup_lighting.insert(
            Output::Mouse,
            Startup {
                name: "Color (1)".into(),
                scope: crate::ui::studio::StartupScope {
                    endpoint: "test".into(),
                    profile: None,
                    local: false,
                    slot: Some(Slot::named(1, "Default")),
                },
                content: Startup::fingerprint(Output::Mouse, &Program::Layers(base.clone()))
                    .unwrap(),
            },
        );
        let mut edited = base.clone();
        edited.level = 13;
        let entries = vec![
            Entry {
                title: "Color (1)".into(),
                data: Some(edited),
                notes: BTreeSet::new(),
                selected: true,
            },
            Entry {
                title: "Unavailable".into(),
                data: None,
                notes: BTreeSet::new(),
                selected: false,
            },
        ];
        let (after, names) = merge(&prefs, &entries);
        assert_eq!(names, ["Color (2)"]);
        assert_eq!(after.timelines["Color (1)"], base);
        assert_eq!(after.startup_lighting, prefs.startup_lighting);
        let (last, names) = merge(&after, &entries);
        assert!(names.is_empty() && after == last);
    }
}
