//! Database and export parsing never runs on the UI or device worker.
//! Read cancellation is cooperative. A read can never save on its own.
use super::*;
mod files;
mod libraries;
mod review;
mod selection;
use crate::{model::recovery::Recovery, synapse};
use anyhow::{Context as _, Result, anyhow};
pub(super) use libraries::Libraries;
pub(super) use review::{Change, Data};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

pub(super) struct Pending<T>(Receiver<Result<T>>, Arc<AtomicBool>);

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Relaxed);
    }
}

impl<T: Send + 'static> Pending<T> {
    pub(super) fn spawn(run: impl FnOnce() -> Result<T> + Send + 'static) -> Result<Self> {
        Self::spawn_cancellable(move |_| run())
    }

    fn spawn_cancellable(
        run: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("local-import".into())
            .spawn(move || {
                if !flag.load(Ordering::Relaxed) {
                    let _ = tx.send(run(&flag));
                }
            })?;
        Ok(Self(rx, cancel))
    }
    // Keep ownership with the caller until the worker has started.
    pub(super) fn spawn_with_input<I: Send + 'static>(
        input: I,
        run: impl FnOnce(I) -> Result<T> + Send + 'static,
    ) -> std::result::Result<Self, (I, anyhow::Error)> {
        let (input_tx, input_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("local-import".into())
            .spawn(move || {
                if let Ok(input) = input_rx.recv() {
                    let _ = tx.send(run(input));
                }
            })
        {
            return Err((input, error.into()));
        }
        input_tx
            .send(input)
            .map_err(|error| (error.0, anyhow!("The import stopped. Try again.")))?;
        Ok(Self(rx, Arc::new(AtomicBool::new(false))))
    }
    pub(super) fn poll(&self, ctx: &Context) -> Option<Result<T>> {
        match self.0.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => Some(Err(anyhow!("The import stopped. Try again."))),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                None
            }
        }
    }
}

pub(super) enum Source {
    Macros(Vec<PathBuf>),
    Profiles,
    Product(u16),
}

enum Input {
    Macros(Vec<PathBuf>),
    Database(PathBuf, Option<u16>),
}

impl Source {
    fn resolve(self, detect: impl FnOnce() -> Option<PathBuf>) -> Result<Input, Option<u16>> {
        let product = match self {
            Self::Macros(paths) => return Ok(Input::Macros(paths)),
            Self::Profiles => None,
            Self::Product(pid) => Some(pid),
        };
        detect()
            .filter(|dir| dir.join("CURRENT").is_file())
            .map(|dir| Input::Database(dir, product))
            .ok_or(product)
    }
}

impl Input {
    fn start(self, library: &Library, model: &'static Model) -> Dialog {
        let before = library.clone();
        match Pending::spawn_cancellable(move |cancel| {
            self.read_cancellable(before, model, cancel)
                .map(Box::new)
                .map(Transfer::Checked)
        }) {
            Ok(task) => Dialog::Working(task, Phase::Reading),
            Err(e) => Dialog::Message(format!("Could not start import. {e:#}")),
        }
    }

    #[cfg(test)]
    fn read(self, before: Library, model: &'static Model) -> Result<Change> {
        self.read_cancellable(before, model, &AtomicBool::new(false))
    }

    fn read_cancellable(
        self,
        before: Library,
        model: &'static Model,
        cancel: &AtomicBool,
    ) -> Result<Change> {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Import cancelled");
        match self {
            Self::Macros(paths) => Change::read(
                before,
                model,
                Data::Macros(synapse::read_group_cancellable(&paths, || {
                    cancel.load(Ordering::Relaxed)
                })?),
                None,
            ),
            Self::Database(dir, product) => {
                Change::database(before, model, &dir, product, true, false)
            }
        }
    }
}

enum Transfer {
    File(Box<files::Picker>),
    Checked(Box<Change>),
    Written(PathBuf),
    Accepted(Box<Change>),
    Saved(Box<Change>),
    Preview(Recovery),
    Restored(Library, PathBuf),
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Reading,
    Writing,
}

enum Dialog {
    Profiles(Box<files::Picker>),
    Confirm(Box<Change>),
    Written(PathBuf),
    Folder {
        product: Option<u16>,
        path: String,
        selected: Option<PathBuf>,
        browser: file_browser::Browser,
    },
    Working(Pending<Transfer>, Phase),
    Review(Box<Recovery>, String),
    Message(String),
}

fn start(phase: Phase, run: impl FnOnce() -> Result<Transfer> + Send + 'static) -> Dialog {
    match Pending::spawn(run) {
        Ok(task) => Dialog::Working(task, phase),
        Err(e) => Dialog::Message(format!("Could not start import. {e:#}")),
    }
}

#[derive(PartialEq)]
enum Action {
    Wait,
    Close,
    Restore,
    CheckFile,
    Refresh,
    SaveFile,
    OpenFile(PathBuf),
    Import(PathBuf),
}

impl Dialog {
    fn body(&mut self, ui: &mut Ui) -> Action {
        ui.set_width((ui.ctx().content_rect().width() - 64.).clamp(270., 492.));
        match self {
            Dialog::Profiles(p) => return p.show(ui),
            Dialog::Confirm(change) => {
                let unchanged = !change.pending() && change.before == change.after;
                if unchanged {
                    heading(ui, tr("No new changes"));
                    caption(
                        ui,
                        tr("Your local library is unchanged. Check the details for skipped items."),
                    );
                } else {
                    heading(ui, tr("Review import"));
                    caption(
                        ui,
                        tr(
                            "Only your local library will change. Your devices and source files will stay as they are.",
                        ),
                    );
                }
                ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.48)
                    .show(ui, |ui| change.show(ui));
                ui.separator();
                return ui
                    .horizontal(|ui| {
                        if command(ui, if unchanged { tr("Done") } else { tr("Cancel") }).clicked()
                        {
                            Action::Close
                        } else if change.pending() {
                            if primary(ui, tr("Update preview"), change.can_refresh()) {
                                Action::Refresh
                            } else {
                                Action::Wait
                            }
                        } else if !unchanged && primary(ui, tr("Import"), change.can_save()) {
                            Action::SaveFile
                        } else {
                            Action::Wait
                        }
                    })
                    .inner;
            }
            Dialog::Written(path) => {
                heading(ui, tr("Profiles exported"));
                let shown = path.display().to_string();
                ui.add(Label::new(&shown).wrap());
                return ui
                    .horizontal(|ui| {
                        if command(ui, tr("Copy path")).clicked() {
                            ui.ctx().copy_text(shown);
                        }
                        if command(ui, tr("Close")).clicked() {
                            Action::Close
                        } else {
                            Action::Wait
                        }
                    })
                    .inner;
            }
            Dialog::Folder {
                product,
                path,
                selected,
                browser,
            } => {
                heading(ui, tr("Import Razer profiles"));
                let name = product
                    .and_then(|id| crate::catalog::PRODUCTS.get(&id))
                    .map_or(tr("all supported devices"), |p| p.name);
                ui.label(trf!("Import profiles and their referenced macros for {0} into your local library. Your device settings stay unchanged.", name));
                caption(
                    ui,
                    tr(
                        "Drop the copied Synapse 4 database folder containing CURRENT, or paste its path.",
                    ),
                );
                let dropped = ui.ctx().input(|i| match i.raw.dropped_files.as_slice() {
                    [one] => Some(one.path().to_string_lossy().into_owned()),
                    _ => None,
                });
                let changed = dropped.is_some();
                if let Some(folder) = dropped {
                    browser.close();
                    *path = folder;
                }
                if browser.path_row(ui, path, file_browser::Kind::Folder, tr("Database folder"))
                    || changed
                {
                    *selected = database_folder(path);
                }
                if !path.is_empty() && selected.is_none() {
                    caption(
                        ui,
                        tr("Use the full path to the folder that contains CURRENT."),
                    );
                }
                return ui
                    .horizontal(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            Action::Close
                        } else if primary(ui, tr("Import"), selected.is_some())
                            && let Some(dir) = selected
                        {
                            Action::Import(dir.clone())
                        } else {
                            Action::Wait
                        }
                    })
                    .inner;
            }
            Dialog::Working(_, phase) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match phase {
                        Phase::Writing => tr("Saving…"),
                        Phase::Reading => tr("Checking profiles and macros…"),
                    });
                });
                if *phase == Phase::Reading && command(ui, tr("Cancel")).clicked() {
                    return Action::Close;
                }
                ui.ctx().request_repaint_after(Duration::from_millis(80));
            }
            Dialog::Review(_, report) => {
                heading(ui, tr("Review library recovery"));
                ui.label(tr("Restore will back up the complete original file beside your library, then replace the library with the readable entries. Your devices will stay unchanged."));
                ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.45)
                    .show(ui, |ui| ui.label(notice(report)));
                ui.separator();
                return ui
                    .horizontal(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            Action::Close
                        } else if primary(ui, tr("Back up and restore"), true) {
                            Action::Restore
                        } else {
                            Action::Wait
                        }
                    })
                    .inner;
            }
            Dialog::Message(message) => {
                heading(ui, crate::APP_NAME);
                ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.5)
                    .show(ui, |ui| ui.label(notice(message)));
                if command(ui, tr("Close")).clicked() {
                    return Action::Close;
                }
            }
        }
        Action::Wait
    }
}

fn database_folder(path: &str) -> Option<PathBuf> {
    let dir = file_browser::input_path(path);
    (dir.is_absolute() && dir.join("CURRENT").is_file()).then(|| dir.to_owned())
}

#[derive(Default)]
pub(super) struct Imports {
    dialog: Option<Dialog>,
    deferred: bool,
}

impl App {
    pub(super) fn writing_import(&self) -> bool {
        matches!(
            self.imports.dialog,
            Some(Dialog::Working(_, Phase::Writing))
        )
    }
    pub(super) fn import_modal(&self) -> bool {
        self.welcome.is_some()
            || self.imports.dialog.is_some()
            || (self.load_error.is_some() && !self.imports.deferred)
    }

    pub(super) fn import_source(&mut self, source: Source) {
        if self.load_error.is_some() {
            self.imports.deferred = false;
        } else if !self.import_modal() {
            self.imports.dialog = Some(match source.resolve(|| synapse::default_store().ok()) {
                Ok(input) => input.start(&self.library, route(self.pid).model),
                Err(product) => Dialog::Folder {
                    product,
                    path: String::new(),
                    selected: None,
                    browser: Default::default(),
                },
            });
        }
    }

    pub(super) fn review_recovery(&mut self) {
        let model = route(self.pid).model;
        self.imports.deferred = true;
        self.imports.dialog = Some(start(Phase::Reading, move || {
            Recovery::preview(model).map(Transfer::Preview)
        }));
    }

    fn accept_step(&mut self, step: Transfer) -> Option<Dialog> {
        match step {
            Transfer::File(picker) => Some(Dialog::Profiles(picker)),
            Transfer::Written(path) => Some(Dialog::Written(path)),
            Transfer::Checked(change) => Some(Dialog::Confirm(change)),
            Transfer::Preview(recovery) => {
                let report = recovery.report();
                Some(Dialog::Review(Box::new(recovery), report))
            }
            Transfer::Restored(lib, backup) => {
                self.macro_library_changed();
                self.library = lib;
                self.load_error = None;
                self.imports.deferred = false;
                self.restore_profiles();
                if !self.dirty() {
                    self.first_macro();
                }
                Some(Dialog::Message(format!(
                    "Library restored. Original file saved to\n{}",
                    backup.display()
                )))
            }
            Transfer::Accepted(mut change) => {
                if self.load_error.is_some()
                    || self.library != change.before
                    || route(self.pid).model.key != change.model.key
                    || change.pending()
                {
                    return Some(Dialog::Message(
                        "The library changed while reading. Try again.".into(),
                    ));
                }
                Some(start(Phase::Writing, move || {
                    change.apply_selection()?;
                    change
                        .after
                        .folders
                        .record_new(&change.before, &change.after.macros);
                    change.after.save(change.model, &change.before)?;
                    Ok(Transfer::Saved(change))
                }))
            }
            Transfer::Saved(change) => {
                if self.load_error.is_some()
                    || route(self.pid).model.key != change.model.key
                    || (self.library != change.before && self.library != change.after)
                {
                    return Some(Dialog::Message(
                        "The library changed. Reopen the app to check the saved entries.".into(),
                    ));
                }
                let first = change.before.macros.len();
                self.macro_library_changed();
                self.library = change.after;
                if change.macros_only {
                    self.macro_imported(first, change.report);
                    None
                } else {
                    self.restore_imported_profiles(&change.before);
                    Some(Dialog::Message(change.report))
                }
            }
        }
    }

    // Modal content blocks the ordinary header. Preserve only native window
    // operations in the title strip, never navigation or device actions.
    fn import_window_controls(&mut self, ctx: &Context) {
        let Some(pos) = ctx.input(|i| {
            i.pointer
                .primary_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        }) else {
            return;
        };
        let r = ctx.content_rect();
        if pos.y < r.top() || pos.y >= r.top() + 40. || !r.contains(pos) {
            return;
        }
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let right = r.right() - pos.x;
        if right <= 48. {
            if !self.writing_import() {
                self.close_window(ctx);
            }
        } else if right <= 96. {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        } else if right <= 144. {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
    }

    pub(super) fn import_screen(&mut self, ctx: &Context) {
        self.import_window_controls(ctx);
        let Some(mut dialog) = self.imports.dialog.take() else {
            if let Some(error) = &self.load_error
                && !self.imports.deferred
            {
                let ask = Modal::new(Id::new("library-error")).show(ctx, |ui| {
                    ui.set_width(468.);
                    heading(ui, tr("Local library unavailable"));
                    ui.label(notice(error));
                    caption(ui, tr("Review recoverable profiles and macros before making changes. You can return here from Profiles."));
                    ui.horizontal(|ui| {
                        if command(ui, tr("Keep library read-only")).clicked() {
                            self.imports.deferred = true;
                        }
                        primary(ui, tr("Review recovery"), true)
                    })
                    .inner
                });
                if ask.inner {
                    self.review_recovery();
                }
            } else if self.welcome.is_some() {
                self.welcome_screen(ctx);
            }
            return;
        };
        let model = route(self.pid).model;
        let writing = matches!(dialog, Dialog::Working(_, Phase::Writing));
        if writing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        let modal = Modal::new(Id::new("library-transfer")).show(ctx, |ui| dialog.body(ui));
        let restore = modal.inner == Action::Restore;
        let close = modal.inner == Action::Close;
        if restore && let Dialog::Review(plan, _) = dialog {
            self.imports.dialog = Some(start(Phase::Writing, move || {
                let (library, backup) = plan.restore(model)?;
                Ok(Transfer::Restored(library, backup))
            }));
        } else if !writing && (close || modal.should_close()) {
            // Process Cancel before a concurrently completed read can start saving.
            ctx.request_repaint();
        } else if let Dialog::Profiles(picker) = dialog {
            if modal.inner != Action::Wait {
                ctx.request_repaint();
            }
            self.imports.dialog = Some(picker.next(modal.inner, &self.library, model));
        } else if let Action::Refresh = modal.inner
            && let Dialog::Confirm(change) = dialog
        {
            self.imports.dialog = Some(start(Phase::Reading, move || {
                change.refresh().map(Box::new).map(Transfer::Checked)
            }));
            ctx.request_repaint();
        } else if let Action::SaveFile = modal.inner
            && let Dialog::Confirm(change) = dialog
        {
            self.imports.dialog = self.accept_step(Transfer::Accepted(change));
            ctx.request_repaint();
        } else if let Action::Import(dir) = modal.inner
            && let Dialog::Folder { product, .. } = &dialog
        {
            self.imports.dialog = Some(Input::Database(dir, *product).start(&self.library, model));
            ctx.request_repaint();
        } else if let Dialog::Working(task, _) = &dialog
            && let Some(result) = task.poll(ctx)
        {
            self.imports.dialog = match result {
                Ok(step) => self.accept_step(step),
                Err(e) => Some(Dialog::Message(format!(
                    "Could not complete the operation. {e:#}"
                ))),
            };
            ctx.request_repaint();
        } else {
            self.imports.dialog = Some(dialog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::Step as Event;

    #[test]
    fn profile_import_preserves_the_requested_model_with_a_copied_database() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("Synapse copy");
        std::fs::create_dir(&folder)?;
        let pasted = format!("  \"{}\"  ", folder.display());
        assert!(database_folder(&pasted).is_none());
        assert!(matches!(Source::Profiles.resolve(|| None), Err(None)));
        assert!(matches!(
            Source::Product(0xa7).resolve(|| Some(folder.clone())),
            Err(Some(0xa7))
        ));
        std::fs::write(folder.join("CURRENT"), "MANIFEST-000001\n")?;
        assert_eq!(database_folder(&pasted), Some(folder.clone()));
        assert!(database_folder(&folder.join("CURRENT").to_string_lossy()).is_none());
        for (source, expected) in [
            (Source::Profiles, None),
            (Source::Product(0xa7), Some(0xa7)),
        ] {
            let input = source.resolve(|| database_folder(&pasted)).unwrap();
            assert!(
                matches!(input, Input::Database(ref path, selection) if path == &folder && selection == expected)
            );
            // A folder marker alone must never produce a successful or empty import.
            assert!(input.read(Library::default(), ROUTES[0].model).is_err());
        }
        Ok(())
    }

    #[test]
    fn macro_read_worker_stages_drafts_and_resolves_duplicates_without_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("macro.json");
        let seq = Sequence {
            name: "Draft é".into(),
            steps: vec![Event::Down(4)],
        };
        let draft = serde_json::to_vec(&[&seq])?;
        std::fs::write(&path, &draft)?;
        let old = Library {
            macros: vec![Sequence {
                name: seq.name.clone(),
                steps: vec![],
            }],
            ..Library::default()
        };
        let source = Source::Macros(vec![path.clone()])
            .resolve(|| panic!("Unexpected database lookup"))
            .unwrap();
        let task = Pending::spawn(move || source.read(old, ROUTES[0].model))?;
        let result = task.0.recv_timeout(Duration::from_secs(5))??;
        assert_eq!(result.before.macros.len(), 1);
        assert_eq!(result.after.macros.len(), 2);
        assert_eq!(result.after.macros[1].name, "Draft é (2)");
        assert_eq!(result.after.macros[1].steps, seq.steps);
        assert_eq!(std::fs::read(path)?, draft);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
