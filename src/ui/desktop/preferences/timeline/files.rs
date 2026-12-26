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
    Reading(Pending<Vec<Entry>>),
    Writing(Pending<PathBuf>),
    Review(Vec<Entry>),
    Done(String),
}
pub(super) struct Transfer {
    path: String,
    browser: Browser,
    error: Option<String>,
    exports: Option<BTreeSet<String>>,
    phase: Phase,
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
            if !p.timelines.contains_key(&name) && !p.scenes.contains_key(&name) {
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
            exports: export,
            phase: Phase::Choose,
        })
    }
    fn read(&mut self, path: PathBuf) {
        self.path = path.display().to_string();
        self.error = None;
        self.browser.close();
        match Pending::spawn(move || exchange::open(&path)) {
            Ok(p) => self.phase = Phase::Reading(p),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn choose(&mut self, ui: &mut Ui, p: &Preferences) {
        let mode = if self.exports.is_some() {
            Kind::Folder
        } else {
            Kind::Lighting
        };
        if let Some(picks) = &mut self.exports {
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
        }
        let hint = if mode == Kind::Folder {
            tr("Destination folder")
        } else {
            tr("Lighting file")
        };
        self.browser.path_row(ui, &mut self.path, mode, hint);
        if let Some(error) = &self.error {
            ui.colored_label(Color32::LIGHT_RED, notice(error));
        }
    }
    fn poll(&mut self, ctx: &Context) {
        let result = match &self.phase {
            Phase::Reading(job) => job.poll(ctx).map(|r| r.map(Phase::Review)),
            Phase::Writing(job) => job.poll(ctx).map(|r| {
                r.map(|path| {
                    Phase::Done(format!("Saved the lighting backup in {}", path.display()))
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
        if self.studio_writing() {
            return;
        }
        self.go(Screen::GamerRoom);
        let mut transfer = Transfer::picker(None);
        if let [path] = files {
            transfer.read(path.clone());
        } else {
            transfer.error = Some("Drop one lighting file at a time.".into());
        }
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
            ui.set_width(520.);
            heading(ui, if exporting { tr("Export lighting") } else { tr("Import lighting") });
            match &mut x.phase {
                Phase::Choose => {
                    x.choose(ui, p);
                    ui.horizontal(|ui| {
                        let valid = !x.path.trim().is_empty() && x.exports.as_ref().is_none_or(|s| !s.is_empty());
                        if primary(ui, if exporting { tr("Export") } else { tr("Review") }, valid) {
                            let path = file_browser::input_path(&x.path).to_owned();
                            if let Some(names) = &x.exports {
                                let data = names.iter().filter_map(|n| p.timelines.get(n).map(|t| (n.clone(), t.clone()))).collect();
                                x.error = None;
                                match Pending::spawn(move || exchange::export(&path, data)) {
                                    Ok(job) => x.phase = Phase::Writing(job),
                                    Err(e) => x.error = Some(e.to_string()),
                                }
                            } else {
                                x.read(path);
                            }
                        }
                        close = command(ui, tr("Cancel")).clicked();
                    });
                }
                Phase::Reading(_) => {
                    ui.spinner();
                    ui.label(tr("Reading lighting file…"));
                    close = command(ui, tr("Cancel")).clicked();
                }
                Phase::Writing(_) => {
                    ui.spinner();
                    ui.label(tr("Saving lighting backup…"));
                }
                Phase::Done(text) => {
                    ui.label(notice(text));
                    close = command(ui, tr("Close")).clicked();
                }
                Phase::Review(entries) => {
                    ui.label(tr("Import into Studio. Identical copies are skipped. Different effects with the same name get a new name."));
                    caption(ui, tr("This saves locally. It won't start playback or change the devices."));
                    ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 270.).clamp(110., 420.))
                        .show(ui, |ui| {
                            for (i, e) in entries.iter_mut().enumerate() {
                                ui.push_id(i, |ui| {
                                    ui.separator();
                                    let title = title_of(&e.title);
                                    ui.add_enabled(e.data.is_some(), Checkbox::new(&mut e.selected, title));
                                    if let Some(t) = &e.data {
                                        caption(ui, trf!("{0} layers · {1} s", t.layers.len(), format_args!("{:.2}", t.length as f32 / 1000.)));
                                    }
                                    for note in e.notes.iter().take(8) {
                                        ui.colored_label(Color32::from_rgb(243, 185, 101), note);
                                    }
                                    if e.notes.len() > 8 {
                                        ui.label(trf!("And {0} more issues", e.notes.len() - 8));
                                    }
                                });
                            }
                        });
                    ui.horizontal(|ui| {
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
                let p = &mut self.desk.prefs;
                if clean && let Some(t) = p.data.timelines.get(&names[0]) {
                    p.studio.load(&names[0], t.clone());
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
    fn mixed_import_retries_keep_custom_names_without_new_suffixes() {
        let mut prefs = Preferences::default();
        let base = Timeline::default();
        prefs.timelines.insert("Color (1)".into(), base.clone());
        prefs.startup_lighting.insert(
            Output::Mouse,
            Startup {
                name: "Color (1)".into(),
                endpoint: "test".into(),
                profile: None,
                local: false,
                slot: Some(Slot::named(1, "Default")),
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
