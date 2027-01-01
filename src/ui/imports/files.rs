//! Read and review are separate from committing to the local library.
use super::*;
use crate::catalog::PRODUCTS;
use crate::profile_file::{File, backup::catalog_pid, editor_pid};
use crate::ui::{
    file_browser::{Browser, Kind},
    profiles::editor_name,
};
use std::collections::BTreeMap;
mod contents;

// Portable profiles reference local macros by name. An explicit onboard ID
// is a different choice, even when a local macro happens to have its label.
type Confirmations = BTreeMap<String, BTreeMap<String, bool>>;

fn local_copies(lib: &Library, model: u16, mut verified: BTreeMap<u16, Sequence>) -> Confirmations {
    let mut checks = Confirmations::new();
    if model != WIRED {
        return checks;
    }
    let local: BTreeMap<_, _> = lib.macros.iter().map(|m| (&m.name, m)).collect();
    verified.retain(|_, seq| {
        local.get(&seq.name).is_some_and(|m| {
            m.resolved(&lib.macros)
                .is_ok_and(|resolved| resolved.as_ref() == seq)
        })
    });
    for p in lib.profiles.iter().filter(|p| p.target == Target::Mouse) {
        for (key, name) in &p.macro_names {
            if let Some(b) = p.maps.get(key)
                && b.kind.is_macro()
                && b.value != 0
                && local.contains_key(name)
                && verified.get(&b.value).is_none_or(|seq| &seq.name != name)
            {
                checks
                    .entry(p.name.clone())
                    .or_default()
                    .insert(name.clone(), false);
            }
        }
    }
    checks
}

fn confirmed(file: &File, checks: &Confirmations) -> bool {
    file.options.rows.iter().filter(|p| p.enabled).all(|p| {
        checks.get(&p.name).is_none_or(|row| {
            p.assignments
                .iter()
                .filter(|m| m.enabled)
                .all(|m| row.get(&m.name) != Some(&false))
        })
    })
}

#[derive(Default)]
pub(super) struct Picker {
    expected: Option<u16>,
    file: Option<File>,
    // Setup chooses its destination before opening the package. Do not
    // substitute a newly selected library between the two review screens.
    setup: Option<(Destination, &'static Model)>,
    exporting: bool,
    confirmations: Confirmations,
    path: String,
    browser: Browser,
    contents: contents::Review,
}

fn open(path: PathBuf, expected: Option<u16>) -> Dialog {
    start(Phase::Reading, move || {
        Picker::open(&path, expected, None).map(Transfer::File)
    })
}

impl Picker {
    pub(super) fn open(
        path: &std::path::Path,
        expected: Option<u16>,
        setup: Option<(Destination, &'static Model)>,
    ) -> Result<Box<Self>> {
        anyhow::ensure!(file_browser::local(path), "Choose a file on a local drive");
        Ok(Box::new(Self {
            expected,
            file: Some(File::open(path, expected)?),
            setup,
            ..Self::default()
        }))
    }

    fn import(expected: Option<u16>) -> Dialog {
        Dialog::Profiles(Box::new(Self {
            expected,
            ..Self::default()
        }))
    }

    fn create(
        before: Library,
        model: u16,
        warnings: Vec<String>,
        selected: Option<String>,
        verified: BTreeMap<u16, Sequence>,
    ) -> Dialog {
        start(Phase::Reading, move || {
            let mut file = File::library(&before, model)?;
            if let Some(name) = &selected {
                for row in &mut file.options.rows {
                    row.select(row.name == *name);
                }
                anyhow::ensure!(
                    file.options.rows.iter().filter(|row| row.enabled).count() == 1,
                    "{STALE_PROFILE}"
                );
            }
            file.options.warnings.extend(warnings);
            Ok(Transfer::File(Box::new(Self {
                expected: selected.map(|_| model),
                file: Some(file),
                exporting: true,
                confirmations: local_copies(&before, model, verified),
                path: crate::storage::exports()?.display().to_string(),
                ..Self::default()
            })))
        })
    }
    fn options(ui: &mut Ui, file: &mut File, checks: &mut Confirmations) {
        let vendor = file.vendor();
        let o = &mut file.options;
        ui.horizontal_wrapped(|ui| {
            if small(ui, tr("Select all")).clicked() {
                for p in &mut o.rows {
                    p.select(true);
                }
            }
            if small(ui, tr("Deselect all")).clicked() {
                for p in &mut o.rows {
                    p.select(false);
                }
            }
            let count = o.rows.iter().filter(|c| c.enabled).count();
            caption(ui, trf!("{0} of {1} profiles", count, o.rows.len()));
            if !vendor && count > crate::profile_file::MAX_PROFILES {
                ui.colored_label(ui.visuals().warn_fg_color, tr("Choose one to 512 profiles"));
            }
        });
        ui.separator();
        let mut include = None;
        for (index, p) in o.rows.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                if ui
                    .checkbox(&mut p.enabled, RichText::new(&p.name).strong())
                    .changed()
                {
                    p.select(p.enabled);
                }
                if p.enabled && (p.member.is_some() || !p.switches.is_empty()) {
                    ui.indent("keymap-switches", |ui| {
                        if let Some(member) = &p.member {
                            ui.horizontal_wrapped(|ui| {
                                caption(ui, trf!("Keymap {0} · {1}", member.id, member.bank));
                                if small(ui, tr("Include entire bank")).clicked() {
                                    include = Some(member.bank.clone());
                                }
                            });
                        }
                        for switch in &mut p.switches {
                            let input = PRODUCTS.get(&o.model)
                                .and_then(|product| product.layout().buttons.iter().find(|b| b.id == switch.input))
                                .map_or(switch.input.as_str(), |key| key.label.as_str());
                            ui.checkbox(&mut switch.enabled, format!(
                                "{} · {}", input_caption(input), notice(switch.action.label())
                            ));
                        }
                    });
                }
                if p.enabled && !p.assignments.is_empty() {
                    ui.indent("macro-assignments", |ui| {
                        for m in &mut p.assignments {
                            ui.checkbox(&mut m.enabled, &m.name);
                            if m.enabled
                                && let Some(allow) = checks.get_mut(&p.name).and_then(|row| row.get_mut(&m.name))
                            {
                                caption(ui, tr("The onboard macro may differ. To read it directly, use Export slot."));
                                ui.checkbox(allow, trf!("Use the local copy of “{0}”", m.name));
                            }
                        }
                    });
                }
            });
        }
        if let Some(bank) = include {
            o.include_bank(&bank);
        }
        if o.rows.iter().any(|p| !p.assignments.is_empty()) {
            caption(
                ui,
                tr(
                    "Unchecked macros leave out their button assignments. Selected macros include any macros they call.",
                ),
            );
        }
        if o.rows.iter().any(|p| p.enabled && !p.turn_paths.is_empty()) {
            ui.separator();
            ui.checkbox(
                &mut o.include_turn_paths,
                tr("Include Perfect 180 game paths"),
            );
            caption(
                ui,
                tr("Paths can reveal personal folder names. Device approval always stays local."),
            );
            if o.include_turn_paths {
                for path in o
                    .rows
                    .iter()
                    .filter(|p| p.enabled)
                    .flat_map(|p| &p.turn_paths)
                {
                    ui.add(Label::new(path.display().to_string()).wrap());
                }
            }
        } else {
            o.include_turn_paths = false;
        }
        if vendor
            && o.rows
                .iter()
                .any(|p| p.enabled && p.assignments.iter().any(|a| a.enabled))
        {
            ui.separator();
            macro_files::options(ui, o);
        }
        for message in &o.warnings {
            ui.colored_label(Color32::LIGHT_RED, notice(message));
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui) -> Action {
        let title = if self.exporting {
            tr("Export profiles")
        } else {
            tr("Import profiles")
        };
        heading(ui, title);
        if let Some(model) = self.file.as_ref().map(File::editor).or(self.expected) {
            ui.add(Label::new(editor_name(model)).wrap());
        }
        let mut ok = false;
        let limit = (ui.ctx().content_rect().height() - 194.).clamp(122., 540.);
        ScrollArea::vertical()
            .id_salt(("file-transfer", self.file.is_some()))
            .max_height(limit)
            .show(ui, |ui| {
                if self.exporting {
                    caption(
                        ui,
                        tr("Save as an .unsynapsed file. The file excludes slot ownership, linked games and desktop permissions."),
                    );
                    caption(ui, tr("Synapse 4 packages are import-only."));
                    self.browser.path_row(ui, &mut self.path, Kind::Folder, tr("Destination folder"));
                } else if self.file.is_none() {
                    caption(ui, tr("Choose a .synapse4 or .unsynapsed file, or drop one onto the main window."));
                    self.browser.path_row(ui, &mut self.path, Kind::Profiles, tr("Profile file path"));
                }
                if let Some(file) = self.file.as_mut() {
                    Self::options(ui, file, &mut self.confirmations);
                    if let Err(error) = file.check_keymaps() {
                        ui.colored_label(ui.visuals().warn_fg_color, notice(error.to_string()));
                        return;
                    }
                    if !self.contents.show(ui, file) {
                        return;
                    }
                    let o = &file.options;
                    let selected = o.rows.iter().filter(|p| p.enabled).count();
                    ok = selected > 0
                        && (!self.exporting || selected <= crate::profile_file::MAX_PROFILES)
                        && o.valid_geometry()
                        && (!self.exporting || !self.path.trim().is_empty())
                        && confirmed(file, &self.confirmations);
                }
            });
        let picking = matches!(self.browser, Browser::Native(..));
        ui.separator();
        ui.horizontal(|ui| {
            if command(ui, tr("Cancel")).clicked() {
                Action::Close
            } else if self.file.is_none() {
                if primary(ui, tr("Open"), !picking && !self.path.trim().is_empty()) {
                    Action::OpenFile(file_browser::input_path(&self.path).to_owned())
                } else {
                    Action::Wait
                }
            } else if primary(
                ui,
                if self.exporting {
                    tr("Export")
                } else {
                    tr("Review")
                },
                ok && !picking,
            ) {
                Action::CheckFile
            } else {
                Action::Wait
            }
        })
        .inner
    }
    pub(super) fn next(
        mut self: Box<Self>,
        action: Action,
        app: &App,
        model: &'static Model,
    ) -> Dialog {
        match action {
            Action::OpenFile(path) => open(path, self.expected),
            Action::CheckFile
                if self
                    .file
                    .as_ref()
                    .is_some_and(|file| confirmed(file, &self.confirmations)) =>
            {
                let file = self.file.take().unwrap();
                if self.exporting {
                    if let Some(model) = self.expected
                        && file.options.rows.iter().any(|row| {
                            row.enabled
                                && saved_profile(&app.library, model, &row.name) != Some(model)
                        })
                    {
                        return Dialog::Message(STALE_PROFILE.into());
                    }
                    let dir = file_browser::input_path(&self.path).to_owned();
                    start(Phase::Writing, move || {
                        anyhow::ensure!(
                            file_browser::local(&dir)
                                && (dir.is_dir() || dir == crate::storage::exports()?),
                            "Choose an existing local folder"
                        );
                        file.export(&dir).map(Transfer::Written)
                    })
                } else {
                    let (before, model) = self
                        .setup
                        .take()
                        .unwrap_or_else(|| (app.import_destination(), model));
                    start(Phase::Reading, move || {
                        Change::read(before, model, Data::Profiles(Box::new(file)), None)
                            .map(Box::new)
                            .map(Transfer::Checked)
                    })
                }
            }
            _ => Dialog::Profiles(self),
        }
    }
}

const STALE_PROFILE: &str = "This profile is missing or its name is ambiguous. Reopen the profile menu and choose a saved profile.";

// Resolve only an existing local entry. In particular, a device page can show
// “Default” before this model has ever saved a profile.
fn saved_profile(lib: &Library, pid: u16, name: &str) -> Option<u16> {
    let editor = editor_pid(pid)?;
    if name.trim().is_empty() {
        return None;
    }
    let target = match editor {
        WIRED => Target::Mouse,
        DOCK => Target::Dock,
        _ => {
            return lib
                .products
                .get(&PRODUCTS.get(&editor)?.model)?
                .entries
                .contains_key(name)
                .then_some(editor);
        }
    };
    if Profile::reserved_name(name) {
        return None;
    }
    let mut matches = lib
        .profiles
        .iter()
        .filter(|p| p.target == target && p.name == name);
    matches.next()?;
    matches.next().is_none().then_some(editor)
}

fn saved_models(lib: &Library) -> Vec<(String, u16)> {
    let mut devices = lib
        .products
        .iter()
        .filter(|(_, p)| !p.entries.is_empty())
        .filter_map(|(&model, _)| {
            let pid = catalog_pid(model);
            PRODUCTS
                .get(&pid)
                .filter(|p| !p.dedicated() && p.model == model)
                .map(|_| pid)
        })
        .chain(lib.profiles.iter().filter_map(|p| match p.target {
            Target::Mouse => Some(WIRED),
            Target::Dock => Some(DOCK),
            Target::V2 => None,
        }))
        .map(|m| (editor_name(m), m))
        .collect::<Vec<_>>();
    devices.sort();
    devices.dedup();
    devices
}

impl App {
    fn library_export(&self, model: u16, selected: Option<String>) -> Dialog {
        let verified = if model == WIRED {
            self.verified_macro_snapshot()
        } else {
            BTreeMap::new()
        };
        Picker::create(self.library.clone(), model, vec![], selected, verified)
    }

    pub(in crate::ui) fn import_profile_file(&mut self, pid: u16) {
        if self.load_error.is_none()
            && !self.import_modal()
            && let Some(editor) = editor_pid(pid)
        {
            self.imports.dialog = Some(Picker::import(Some(editor)));
            self.desk.more = false;
        }
    }

    pub(in crate::ui) fn can_export_profile(&self, pid: u16, name: &str) -> bool {
        self.load_error.is_none()
            && !self.import_modal()
            && saved_profile(&self.library, pid, name).is_some()
    }

    pub(in crate::ui) fn export_profile_file(&mut self, pid: u16, name: &str) {
        if self.load_error.is_some() || self.import_modal() {
            return;
        }
        self.imports.dialog = Some(match saved_profile(&self.library, pid, name) {
            Some(model) => self.library_export(model, Some(name.to_owned())),
            None => Dialog::Message(STALE_PROFILE.into()),
        });
        self.desk.more = false;
    }

    pub(in crate::ui) fn export_snapshot(
        &mut self,
        lib: Library,
        model: u16,
        warnings: Vec<String>,
    ) {
        if !self.import_modal() {
            self.imports.dialog = Some(Picker::create(lib, model, warnings, None, BTreeMap::new()));
        }
    }

    pub(in crate::ui) fn profile_file_buttons(&mut self, ui: &mut Ui, pid: Option<u16>) -> bool {
        let model = match pid {
            Some(pid) => {
                let Some(editor) = editor_pid(pid) else {
                    return false;
                };
                Some(editor)
            }
            None => None,
        };
        if self.load_error.is_some() {
            return false;
        }
        let choices = saved_models(&self.library);
        let mut export = None;
        let import = command(ui, tr("Import file…")).clicked();
        if let Some(m) = model {
            if choices.iter().any(|(_, id)| *id == m) && command(ui, tr("Export…")).clicked() {
                export = Some(m);
            }
        } else if !choices.is_empty() {
            ui.menu_button(tr("Export…"), |ui| {
                ScrollArea::vertical().max_height(276.).show(ui, |ui| {
                    for (name, m) in choices {
                        if ui.selectable_label(false, name).clicked() {
                            export = Some(m);
                            ui.close();
                        }
                    }
                });
            });
        }
        if self.import_modal() {
            return false;
        }
        self.imports.dialog = Some(if import {
            Picker::import(model)
        } else if let Some(m) = export {
            self.library_export(m, None)
        } else {
            return false;
        });
        self.desk.more = false;
        true
    }

    pub(in crate::ui) fn drop_profiles(&mut self, files: &[PathBuf]) {
        if self.load_error.is_some() {
            self.imports.deferred = false;
            return;
        }
        if self.import_modal() {
            return;
        }
        self.imports.dialog = Some(if let [path] = files {
            open(path.clone(), None)
        } else {
            Dialog::Message("Drop one profile file at a time.".into())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(dialog: Dialog) -> Result<Box<Picker>> {
        let Dialog::Working(task, Phase::Reading) = dialog else {
            panic!("expected export preparation")
        };
        let Transfer::File(picker) = task.0.recv_timeout(Duration::from_secs(5))?? else {
            panic!("expected profile picker")
        };
        Ok(picker)
    }

    fn with_onboard_assignment(ctx: &Context) -> App {
        let mut app = App::workspace(ctx);
        app.online = true;
        app.snap.ids = vec![17, 18];
        app.snap.names = [(17, "Intro".into()), (18, "Intro".into())].into();
        for (name, id) in [("Desk", 17), ("Local", 0)] {
            let mut p = Profile {
                name: name.into(),
                ..Default::default()
            };
            let mut binding = Binding::new(ActionKind::MacroRepeat);
            binding.value = id;
            p.maps.insert(2, binding);
            p.macro_names.insert(2, "Intro".into());
            app.library.profiles.push(p);
        }
        app.library.macros = vec![
            Sequence {
                name: "Intro".into(),
                steps: vec![Step::Macro("Tap".into())],
            },
            Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            },
        ];
        app
    }

    #[test]
    fn profile_review_hides_geometry_and_wheel_when_their_assignment_is_omitted() -> Result<()> {
        use serde_json::json;
        use synapse::profiles::fixtures::envelope;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pointer.synapse4");
        let bytes = serde_json::to_vec(&json!({"productId":719,
            "profiles":[envelope("Office",json!({"guid":"p","mappings":[
                {"inputID":"KEY_D","outputType":"macroGroup","macroGroup":{"guid":"a"}},
                {"inputID":"KEY_F","outputType":"macroGroup","macroGroup":{"guid":"b"}}
            ]}))?],
            "macros":[
                envelope("Pointer",json!({"guid":"a","macroEvents":[
                    {"Type":3,"MouseEvent":{"Buffer":[{"x":10,"y":10,"time":2}]}},
                    {"Type":2,"MouseEvent":{"MouseButton":6}}
                ]}))?,
                envelope("Pause",json!({"guid":"b","macroEvents":[{"Type":0,"Number":0.02}]}))?
            ]
        }))?;
        std::fs::write(&path, &bytes)?;
        let mut file = File::open(&path, None)?;
        file.options.target_screen = None;
        file.options.screen = [0, 0];
        let ctx = Context::default();
        for selected in [true, false, true] {
            file.options.rows[0].assignments[0].enabled = selected;
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 900.))),
                    ..Default::default()
                },
                |ui| Picker::options(ui, &mut file, &mut Confirmations::new()),
            );
            let visible = |key| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr(key)))
            };
            assert!(visible("Include Synapse playback delays"));
            assert_eq!(visible("Use older wheel codes (6 up, 7 down)"), selected);
            assert_eq!(visible("Source screen origin"), selected);
            assert_eq!(
                visible("Check the source screen size and scaling"),
                selected
            );
            assert_eq!(file.options.valid_geometry(), !selected);
        }
        assert_eq!(std::fs::read(path)?, bytes);
        Ok(())
    }

    #[test]
    fn profile_picker_offers_the_complete_bank_without_selecting_an_unrelated_map() -> Result<()> {
        use crate::{
            bindings::keymaps::Action as Switch,
            product::{
                Assignment,
                keymaps::{self, Member},
            },
        };
        let pid = 0x022b;
        let mut lib = Library::default();
        let set = lib.products.entry(pid).or_default();
        for (name, bank, id) in [
            ("Default", "Work", 1),
            ("Alt", "Work", 3),
            ("Unrelated", "Game", 3),
        ] {
            set.entries.entry(name.into()).or_default();
            keymaps::attach(
                set,
                name,
                Some(Member {
                    bank: bank.into(),
                    id,
                }),
            )?;
        }
        set.entries.get_mut("Default").unwrap()[0].insert(
            "KEY_1".into(),
            Assignment {
                binding: Switch::Hold(3).binding(),
                name: None,
            },
        );
        let mut file = File::library(&lib, pid)?;
        for row in &mut file.options.rows {
            row.select(row.name == "Default");
        }
        assert!(file.check_keymaps().is_err());
        let ctx = Context::default();
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 760.))),
                    ..Default::default()
                },
                |ui| Picker::options(ui, &mut file, &mut Confirmations::new()),
            )
        };
        let point = frame(vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == tr("Include entire bank") => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        frame(vec![Event::PointerMoved(point)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos: point,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
        file.check_keymaps()?;
        for row in &file.options.rows {
            assert_eq!(row.enabled, row.name != "Unrelated");
        }
        Ok(())
    }

    #[test]
    fn menu_export_never_silently_substitutes_a_same_named_local_macro() -> Result<()> {
        let ctx = Context::default();
        let mut app = with_onboard_assignment(&ctx);
        let before = app.library.clone();
        let dir = tempfile::tempdir()?;
        app.export_profile_file(WIRED, "Desk");
        let mut dialog = picker(app.imports.dialog.take().unwrap())?;
        dialog.path = dir.path().display().to_string();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(dialog.show(ui) == Action::Wait);
        });
        let Dialog::Profiles(mut dialog) = dialog.next(Action::CheckFile, &app, route(WIRED).model)
        else {
            panic!("a shared name is not evidence of identical macro actions");
        };
        assert_eq!(dir.path().read_dir()?.count(), 0);
        let file = dialog.file.as_mut().unwrap();
        file.options.rows[0].assignments[0].enabled = false;
        assert!(confirmed(file, &dialog.confirmations));
        for p in &mut file.options.rows {
            p.select(true);
        }
        assert!(!confirmed(file, &dialog.confirmations));
        file.options.rows[0].select(false);
        assert!(confirmed(file, &dialog.confirmations));
        file.options.rows[0].select(true);
        file.options.rows[1].select(false);
        *dialog
            .confirmations
            .get_mut("Desk")
            .unwrap()
            .get_mut("Intro")
            .unwrap() = true;
        let Dialog::Working(task, Phase::Writing) =
            dialog.next(Action::CheckFile, &app, route(WIRED).model)
        else {
            panic!("explicit approval should export the chosen local copy");
        };
        let Transfer::Written(path) = task.0.recv_timeout(Duration::from_secs(5))?? else {
            panic!("expected an exported profile");
        };
        let (copy, _) =
            File::open(&path, Some(WIRED))?.merge(&Library::default(), route(WIRED).model)?;
        assert_eq!(copy.profiles.len(), 1);
        assert_eq!(copy.profiles[0].maps[&2].value, 0);
        assert_eq!(copy.macros.len(), 2);
        assert_eq!(app.library, before);
        Ok(())
    }

    #[test]
    fn verified_export_checks_the_current_id_and_nested_actions() -> Result<()> {
        let mut app = with_onboard_assignment(&Context::default());
        let slot = Sequence {
            name: "Intro".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        };
        let export_ready = |app: &App| -> Result<bool> {
            let picker = picker(app.library_export(WIRED, None))?;
            Ok(confirmed(
                picker.file.as_ref().unwrap(),
                &picker.confirmations,
            ))
        };
        for id in [18, 17] {
            app.refresh_settings(
                app.snap.clone(),
                crate::worker::KeyRead::Scanned([(id, slot.clone())].into()),
            );
            assert_eq!(export_ready(&app)?, id == 17);
        }
        app.online = false;
        assert!(!export_ready(&app)?);
        app.online = true;
        app.library.macros[1].steps.insert(1, Step::Delay(20));
        assert!(!export_ready(&app)?);
        app.refresh_settings(
            app.snap.clone(),
            crate::worker::KeyRead::Scanned([(17, slot)].into()),
        );
        assert!(!export_ready(&app)?);
        Ok(())
    }

    #[test]
    fn menu_export_preselects_only_the_named_profile_and_its_dependencies() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for (name, action) in [("Other", "Private"), ("Desk", "Intro")] {
            let mut p = Profile {
                name: name.into(),
                ..Default::default()
            };
            let mut local = Binding::new(ActionKind::MacroRepeat);
            local.value = 0;
            p.maps.insert(2, local);
            p.macro_names.insert(2, action.into());
            app.library.profiles.push(p);
        }
        app.library.profiles.push(Profile {
            name: "Desk".into(),
            target: Target::Dock,
            ..Default::default()
        });
        app.library.macros = vec![
            Sequence {
                name: "Intro".into(),
                steps: vec![Step::Macro("Tap".into())],
            },
            Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            },
            Sequence {
                name: "Private".into(),
                steps: vec![Step::Text("Not shared".into())],
            },
        ];
        let before = app.library.clone();
        assert!(app.can_export_profile(DONGLE, "Desk"));
        app.export_profile_file(DONGLE, "Desk");
        let mut dialog = picker(app.imports.dialog.take().unwrap())?;
        assert!(dialog.confirmations.is_empty());
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(dialog.show(ui) == Action::Wait);
        });
        let file = dialog.file.take().unwrap();
        assert_eq!(file.options.model, WIRED);
        assert_eq!(file.options.rows.len(), 2);
        assert!(!file.options.rows[0].enabled);
        assert!(file.options.rows[1].enabled);
        let dir = tempfile::tempdir()?;
        let path = file.export(dir.path())?;
        let (copy, _) =
            File::open(&path, Some(DONGLE))?.merge(&Library::default(), route(WIRED).model)?;
        assert_eq!(copy.profiles.len(), 1);
        assert_eq!(copy.profiles[0].name, "Desk");
        assert_eq!(copy.macros.len(), 2);
        assert!(copy.macros.iter().all(|m| m.name != "Private"));
        assert!(File::open(&path, Some(DOCK)).is_err());
        let bulk = picker(app.library_export(WIRED, None))?.file.unwrap();
        assert!(bulk.options.rows.iter().all(|row| row.enabled));
        assert_eq!(app.library, before);
        Ok(())
    }

    #[test]
    fn exporting_a_bluetooth_profile_never_falls_back_to_the_dedicated_mouse() -> Result<()> {
        use crate::ui::switching::NAGA_BLE;
        let mut app = App::workspace(&Context::default());
        app.library.profiles.push(Profile {
            name: "Work".into(),
            ..Default::default()
        });
        assert!(!app.can_export_profile(NAGA_BLE, "Work"));
        app.library
            .products
            .entry(WIRED)
            .or_default()
            .entries
            .insert("Work".into(), Default::default());
        let editors = saved_models(&app.library);
        assert!(editors.contains(&(editor_name(WIRED), WIRED)));
        assert!(editors.contains(&(editor_name(NAGA_BLE), NAGA_BLE)));
        assert_ne!(editor_name(WIRED), editor_name(NAGA_BLE));
        assert!(app.can_export_profile(NAGA_BLE, "Work"));
        app.export_profile_file(NAGA_BLE, "Work");
        let selected = picker(app.imports.dialog.take().unwrap())?;
        assert_eq!(selected.file.as_ref().unwrap().editor(), NAGA_BLE);
        app.library.products.remove(&WIRED);
        assert!(matches!(
            selected.next(Action::CheckFile, &app, route(WIRED).model),
            Dialog::Message(_)
        ));
        assert!(app.can_export_profile(DONGLE, "Work"));
        Ok(())
    }

    #[test]
    fn profile_file_actions_stay_within_the_model_and_recheck_names() -> Result<()> {
        let mut app = App::workspace(&Context::default());
        let alias = 0x00a8;
        assert!(!app.can_export_profile(alias, "Default"));
        app.library.products.entry(NAGA_V2).or_default();
        for device in PRODUCTS.values() {
            assert_eq!(
                app.can_export_profile(device.pid, "Default"),
                device.model == NAGA_V2
            );
            app.import_profile_file(device.pid);
            assert!(matches!(
                app.imports.dialog.take(),
                Some(Dialog::Profiles(p)) if p.expected == Some(if device.pid == crate::ui::switching::NAGA_BLE {
                    device.pid
                } else { device.model })
            ));
        }
        assert!(!app.can_export_profile(0xffff, "Default"));
        app.import_profile_file(0xffff);
        assert!(app.imports.dialog.is_none());
        app.export_profile_file(alias, "Default");
        let selected = picker(app.imports.dialog.take().unwrap())?;
        app.library
            .products
            .get_mut(&NAGA_V2)
            .unwrap()
            .copy_active("Renamed".into(), true);
        assert!(!app.can_export_profile(alias, "Default"));
        assert!(matches!(
            selected.next(Action::CheckFile, &app, route(WIRED).model),
            Dialog::Message(_)
        ));
        let p = Profile {
            name: "Twin".into(),
            ..Default::default()
        };
        app.library.profiles.extend([p.clone(), p]);
        assert!(!app.can_export_profile(WIRED, "Twin"));
        app.export_profile_file(WIRED, "Twin");
        assert!(matches!(app.imports.dialog, Some(Dialog::Message(_))));
        Ok(())
    }
}
