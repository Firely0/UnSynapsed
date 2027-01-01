//! Database and export parsing never runs on the UI or device worker.
//! Read cancellation is cooperative. A read can never save on its own.
use super::*;
mod files;
mod libraries;
mod macro_files;
mod review;
mod selection;
use crate::{model::recovery::Recovery, synapse};
use anyhow::{Context as _, Result, anyhow};
pub(super) use libraries::Libraries;
pub(super) use review::{Change, Data, Fields};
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
    #[cfg(test)]
    pub(super) fn completed(result: Result<T>) -> Self {
        let (task, tx) = Self::channel();
        tx.send(result).unwrap();
        task
    }

    #[cfg(test)]
    pub(super) fn channel() -> (Self, mpsc::Sender<Result<T>>) {
        let (tx, rx) = mpsc::channel();
        (Self(rx, Arc::default()), tx)
    }

    pub(super) fn spawn(run: impl FnOnce() -> Result<T> + Send + 'static) -> Result<Self> {
        Self::spawn_cancellable(move |_| run())
    }

    pub(super) fn spawn_cancellable(
        run: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name("local-import".into())
            .spawn(crate::catalog::units::scoped(move || {
                if !flag.load(Ordering::Relaxed) {
                    let _ = tx.send(run(&flag));
                }
            }))?;
        Ok(Self(rx, cancel))
    }
    // Keep ownership with the caller until the worker has started.
    pub(super) fn spawn_with_input<I: Send + 'static>(
        input: I,
        run: impl FnOnce(I) -> Result<T> + Send + 'static,
    ) -> std::result::Result<Self, (I, anyhow::Error)> {
        let (input_tx, input_rx) = mpsc::channel();
        let task = match Self::spawn(move || {
            run(input_rx.recv().context("The import stopped. Try again.")?)
        }) {
            Ok(task) => task,
            Err(error) => return Err((input, error)),
        };
        input_tx
            .send(input)
            .map_err(|error| (error.0, anyhow!("The import stopped. Try again.")))?;
        Ok(task)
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

/// Capture the desktop targets alongside the library. Every preview and
/// reuse decision must resolve against the same destination.
pub(super) struct Destination {
    library: Library,
    links: std::collections::BTreeSet<String>,
}

#[cfg(test)]
impl From<Library> for Destination {
    fn from(library: Library) -> Self {
        Self {
            library,
            links: Default::default(),
        }
    }
}

impl Source {
    fn resolve(self, detect: impl FnOnce() -> Option<PathBuf>) -> Result<Input, Option<u16>> {
        let product = match self {
            Self::Macros(paths) => return Ok(Input::Macros(paths)),
            Self::Profiles => None,
            Self::Product(pid) => Some(pid),
        };
        detect()
            .filter(|dir| database_folder(dir))
            .map(|dir| Input::Database(dir, product))
            .ok_or(product)
    }
}

impl Input {
    fn start(self, before: Destination, model: &'static Model) -> Dialog {
        reading(move |cancel| self.read_cancellable(before, model, cancel))
    }

    #[cfg(test)]
    fn read(self, before: Library, model: &'static Model) -> Result<Change> {
        let cancel = AtomicBool::new(false);
        match self.read_cancellable(before.into(), model, &cancel)? {
            Transfer::Checked(change) => Ok(*change),
            Transfer::MacroOptions(files) => files.read(&cancel),
            _ => unreachable!(),
        }
    }

    fn read_cancellable(
        self,
        before: Destination,
        model: &'static Model,
        cancel: &AtomicBool,
    ) -> Result<Transfer> {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Import cancelled");
        let change = match self {
            Self::Macros(paths) => {
                let mut files = Box::new(macro_files::Picker::open(&paths, before, model, cancel)?);
                if files.needs_review() {
                    return Ok(Transfer::MacroOptions(files));
                }
                files.read(cancel)?
            }
            Self::Database(dir, product) => {
                anyhow::ensure!(
                    database_folder(&dir),
                    "Use the full path to the folder that contains CURRENT."
                );
                Change::database(before, model, &dir, product, true, false)?
            }
        };
        Ok(Transfer::Checked(Box::new(change)))
    }
}

enum Transfer {
    Folder(Option<u16>, Option<PathBuf>),
    File(Box<files::Picker>),
    MacroOptions(Box<macro_files::Picker>),
    Checked(Box<Change>),
    Written(PathBuf),
    Accepted(Box<Change>),
    Saved(Box<Change>),
    Preview(Recovery),
    Restored(Library, PathBuf),
    Workspace(Box<desktop::WorkspaceSave>),
    ReviewWorkspace(Box<desktop::WorkspaceRepair>),
    RepairedWorkspace(PathBuf),
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Reading,
    Writing,
}

enum Dialog {
    Profiles(Box<files::Picker>),
    MacroOptions(Box<macro_files::Picker>),
    Confirm(Box<Change>),
    Written(PathBuf),
    Folder {
        product: Option<u16>,
        detected: Option<PathBuf>,
        path: String,
        selected: Option<PathBuf>,
        browser: file_browser::Browser,
    },
    Working(Pending<Transfer>, Phase),
    Review(Box<Recovery>, String),
    RepairWorkspace(Box<desktop::WorkspaceRepair>),
    ConfirmWorkspace(Box<desktop::WorkspaceSave>),
    Message(String),
}

// A setup read can produce a final preview directly, or need one of the
// ordinary file pickers first. Keep the source step alive under that picker
// so Cancel restores the path and selection without rereading anything.
pub(super) enum SetupRead {
    Preview(Box<Change>),
    Options(SetupOptions),
}

pub(super) struct SetupOptions(Dialog);

impl SetupRead {
    pub(super) fn preview(change: Change) -> Self {
        Self::Preview(Box::new(change))
    }

    pub(super) fn profiles(
        path: &std::path::Path,
        before: Destination,
        model: &'static Model,
    ) -> Result<Self> {
        let picker = files::Picker::open(path, None, Some((before, model)))?;
        Ok(Self::Options(SetupOptions(Dialog::Profiles(picker))))
    }

    pub(super) fn macros(
        paths: &[PathBuf],
        before: Destination,
        model: &'static Model,
        missing_profiles: bool,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let mut picker = Box::new(macro_files::Picker::open(paths, before, model, cancel)?);
        picker.missing_profiles = missing_profiles;
        if picker.needs_review() {
            Ok(Self::Options(SetupOptions(Dialog::MacroOptions(picker))))
        } else {
            picker.read(cancel).map(Self::preview)
        }
    }
}

impl SetupOptions {
    pub(super) fn open(self, app: &mut App) {
        app.imports.dialog = Some(self.0);
    }
}

fn reading(run: impl FnOnce(&AtomicBool) -> Result<Transfer> + Send + 'static) -> Dialog {
    match Pending::spawn_cancellable(run) {
        Ok(task) => Dialog::Working(task, Phase::Reading),
        Err(e) => Dialog::Message(format!("Could not start import. {e:#}")),
    }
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
            Dialog::ConfirmWorkspace(plan) => {
                plan.show_review(ui);
                return ui
                    .horizontal_wrapped(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            Action::Close
                        } else if primary(ui, plan.review_action(), true) {
                            Action::SaveFile
                        } else {
                            Action::Wait
                        }
                    })
                    .inner;
            }
            Dialog::RepairWorkspace(plan) => {
                plan.show(ui);
                return ui
                    .horizontal_wrapped(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            Action::Close
                        } else if primary(ui, tr("Repair profile links"), true) {
                            Action::Restore
                        } else {
                            Action::Wait
                        }
                    })
                    .inner;
            }
            Dialog::Profiles(p) => return p.show(ui),
            Dialog::MacroOptions(p) => return p.show(ui),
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
                detected,
                path,
                selected,
                browser,
            } => {
                heading(ui, tr("Import Razer profiles"));
                let name = product
                    .and_then(|id| crate::catalog::PRODUCTS.get(&id))
                    .map_or(tr("all supported devices"), |p| p.name);
                ui.label(trf!("Import profiles and their referenced macros for {0} into your local library. Your device settings stay unchanged.", name));
                if let Some(dir) = detected {
                    ui.separator();
                    ui.strong(synapse::app_engine_label(dir));
                    if command(ui, tr("Use detected database")).clicked() {
                        return Action::Import(dir.clone());
                    }
                    ui.separator();
                    ui.strong(tr("Use a backup"));
                }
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
                    // Validate the marker only on the worker after Import.
                    // A pasted path can be a slow or unavailable network share.
                    let dir = file_browser::input_path(path);
                    *selected = dir.is_absolute().then(|| dir.to_owned());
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

fn database_folder(dir: &std::path::Path) -> bool {
    dir.is_absolute() && synapse::sources::database_folder(dir)
}

#[derive(Default)]
pub(super) struct Imports {
    dialog: Option<Dialog>,
    deferred: bool,
}

impl App {
    pub(super) fn review_interrupted_workspace(&mut self, desktop: PathBuf) {
        if !self.import_modal() {
            self.imports.dialog = Some(start(Phase::Reading, move || {
                desktop::WorkspaceRepair::read(&desktop)
                    .map(Box::new)
                    .map(Transfer::ReviewWorkspace)
            }));
        }
    }
    pub(super) fn save_workspace(&mut self, save: desktop::WorkspaceSave) -> Result<()> {
        anyhow::ensure!(
            !self.import_modal(),
            "Wait for the current changes to finish, then try again."
        );
        if save.needs_review() {
            save.verify_review(self)?;
            self.imports.dialog = Some(Dialog::ConfirmWorkspace(Box::new(save)));
            return Ok(());
        }
        self.commit_workspace_save(save)
    }
    fn commit_workspace_save(&mut self, mut save: desktop::WorkspaceSave) -> Result<()> {
        save.verify_review(self)?;
        let task = Pending::spawn(move || {
            save.write()?;
            Ok(Transfer::Workspace(Box::new(save)))
        })?;
        self.imports.dialog = Some(Dialog::Working(task, Phase::Writing));
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn confirm_workspace_review(&mut self, accept: bool) -> Result<()> {
        let Some(Dialog::ConfirmWorkspace(save)) = self.imports.dialog.take() else {
            anyhow::bail!("Missing workspace review");
        };
        if accept {
            self.commit_workspace_save(*save)?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn complete_workspace_save(&mut self) -> Result<Option<String>> {
        let Some(Dialog::Working(task, Phase::Writing)) = self.imports.dialog.take() else {
            anyhow::bail!("Missing workspace save");
        };
        let Transfer::Workspace(save) = task.0.recv_timeout(Duration::from_secs(10))?? else {
            anyhow::bail!("Unexpected transfer");
        };
        save.finish(self)
    }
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

    pub(super) fn import_destination(&self) -> Destination {
        Destination {
            library: self.library.clone(),
            links: self.import_macro_links(),
        }
    }

    pub(super) fn import_source(&mut self, source: Source) {
        if self.load_error.is_some() {
            self.imports.deferred = false;
        } else if !self.import_modal() {
            let before = self.import_destination();
            let model = route(self.pid).model;
            self.imports.dialog = Some(reading(move |cancel| {
                match source.resolve(|| synapse::default_store().ok()) {
                    Ok(Input::Database(dir, product)) => Ok(Transfer::Folder(product, Some(dir))),
                    Ok(input) => input.read_cancellable(before, model, cancel),
                    Err(product) => Ok(Transfer::Folder(product, None)),
                }
            }));
        }
    }

    // Use the same checked save and close protection as a later import.
    pub(super) fn save_setup_import(&mut self, review: Change) {
        self.imports.dialog = self.accept_step(Transfer::Accepted(Box::new(review)));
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
            Transfer::ReviewWorkspace(plan) => Some(Dialog::RepairWorkspace(plan)),
            Transfer::RepairedWorkspace(path) => {
                self.workspace_repaired();
                Some(Dialog::Message(format!(
                    "Profile links repaired. Reopen UnSynapsed to continue. Original files · {}",
                    path.display()
                )))
            }
            Transfer::Workspace(save) => match save.finish(self) {
                Ok(message) => message.map(Dialog::Message),
                Err(error) => Some(Dialog::Message(format!(
                    "Could not complete the operation. {error:#}"
                ))),
            },
            Transfer::Folder(product, detected) => Some(Dialog::Folder {
                product,
                detected,
                path: String::new(),
                selected: None,
                browser: Default::default(),
            }),
            Transfer::File(picker) => Some(Dialog::Profiles(picker)),
            Transfer::MacroOptions(files) => Some(Dialog::MacroOptions(files)),
            Transfer::Written(path) => Some(Dialog::Written(path)),
            Transfer::Checked(change) => {
                if let Some(setup) = &mut self.welcome {
                    setup.review = Some(*change);
                    None
                } else {
                    Some(Dialog::Confirm(change))
                }
            }
            Transfer::Preview(recovery) => {
                let report = recovery.report();
                Some(Dialog::Review(Box::new(recovery), report))
            }
            Transfer::Restored(lib, backup) => {
                self.set_library(Ok(lib));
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
                    || !change.can_save()
                {
                    return Some(Dialog::Message(
                        "The library changed while reading. Try again.".into(),
                    ));
                }
                let links = (!self.devices.desktop_unavailable).then(|| self.import_macro_links());
                let target = ImportTarget::current();
                Some(start(Phase::Writing, move || {
                    change.prepare_save(links.as_ref())?;
                    target?.save(change.model, &change.before, &change.after)?;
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
                self.set_library(Ok(change.after));
                self.review_changed_links();
                if self.welcome.is_some() {
                    self.restore_imported_profiles(&change.before);
                    if first == 0 && !self.library.macros.is_empty() && !self.dirty() {
                        self.first_macro();
                    }
                    self.complete_setup_import();
                    return None;
                }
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

    // Only a gesture on the backdrop may operate the disabled title bar.
    // A small window can place a modal control or popup over that same strip.
    pub(super) fn import_window_controls(&mut self, backdrop: &Response, writing: bool) -> bool {
        let ctx = &backdrop.ctx;
        let drag = backdrop.drag_started_by(PointerButton::Primary);
        if Popup::is_any_open(ctx) || !(drag || backdrop.clicked()) {
            return false;
        }
        let Some(pos) = backdrop.interact_pointer_pos() else {
            return false;
        };
        let r = ctx.content_rect();
        let title = r.with_max_y(r.top() + 40.);
        let origin = ctx.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        if !title.contains(origin) {
            return false;
        }
        let right = r.right() - origin.x;
        if drag {
            if right > 144. {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        } else if right <= 48. {
            if !writing {
                self.close_window(ctx);
            }
        } else if right <= 96. || (right > 144. && backdrop.double_clicked()) {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        } else if right <= 144. {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        true
    }

    pub(super) fn import_screen(&mut self, ctx: &Context) {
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
                self.import_window_controls(&ask.backdrop_response, false);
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
        let title = self.import_window_controls(&modal.backdrop_response, writing);
        let restore = modal.inner == Action::Restore;
        let close = modal.inner == Action::Close;
        if restore && let Dialog::RepairWorkspace(plan) = dialog {
            self.imports.dialog = Some(start(Phase::Writing, move || {
                plan.commit().map(Transfer::RepairedWorkspace)
            }));
        } else if restore && let Dialog::Review(plan, _) = dialog {
            self.imports.dialog = Some(start(Phase::Writing, move || {
                let (library, backup) = plan.restore(model)?;
                Ok(Transfer::Restored(library, backup))
            }));
        } else if !writing && (close || (!title && modal.should_close())) {
            // Process Cancel before a concurrently completed read can start saving.
            ctx.request_repaint();
        } else if modal.inner == Action::CheckFile
            && let Dialog::MacroOptions(picker) = dialog
        {
            self.imports.dialog = Some(reading(move |cancel| {
                picker.read(cancel).map(Box::new).map(Transfer::Checked)
            }));
            ctx.request_repaint();
        } else if let Dialog::Profiles(picker) = dialog {
            if modal.inner != Action::Wait {
                ctx.request_repaint();
            }
            self.imports.dialog = Some(picker.next(modal.inner, self, model));
        } else if let Action::Refresh = modal.inner
            && let Dialog::Confirm(change) = dialog
        {
            self.imports.dialog = Some(start(Phase::Reading, move || {
                change.refresh_dialog().map(Box::new).map(Transfer::Checked)
            }));
            ctx.request_repaint();
        } else if let Action::SaveFile = modal.inner
            && let Dialog::ConfirmWorkspace(save) = dialog
        {
            if let Err(error) = self.commit_workspace_save(*save) {
                self.imports.dialog = Some(Dialog::Message(format!("{error:#}")));
            }
            ctx.request_repaint();
        } else if let Action::SaveFile = modal.inner
            && let Dialog::Confirm(change) = dialog
        {
            self.imports.dialog = self.accept_step(Transfer::Accepted(change));
            ctx.request_repaint();
        } else if let Action::Import(dir) = modal.inner
            && let Dialog::Folder { product, .. } = &dialog
        {
            self.imports.dialog =
                Some(Input::Database(dir, *product).start(self.import_destination(), model));
            ctx.request_repaint();
        } else if let Dialog::Working(task, _) = &dialog
            && let Some(result) = task.poll(ctx)
        {
            self.imports.dialog = match result {
                Ok(step) => self.accept_step(step),
                Err(e) => {
                    self.check_workspace_error(&e);
                    Some(Dialog::Message(format!(
                        "Could not complete the operation. {e:#}"
                    )))
                }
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
    fn ordinary_import_keeps_missing_shortcut_targets_absent() -> Result<()> {
        use crate::catalog::onboard::local::desktop;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("macros.json");
        let approved = Sequence {
            name: "Tap".into(),
            steps: vec![Event::Down(4), Event::Up(4)],
        };
        let revision = desktop::revision("Tap", std::slice::from_ref(&approved))?;
        for changed in [false, true] {
            let (mut app, _script) = App::scripted(&Context::default());
            let desktop_dir = tempfile::tempdir()?;
            app.test_desktop(&desktop_dir);
            let links = ["Tap", "Tap (2)"]
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    serde_json::from_value(serde_json::json!({
                        "chord": {"usage": 65 + i, "mods": 0}, "enabled": i == 0,
                        "action": {"Macro": {"name": name, "revision": revision}}
                    }))
                })
                .collect::<serde_json::Result<Vec<_>>>()?;
            assert!(app.save_global_links(links));
            let mut tap = approved.clone();
            if changed {
                tap.steps.insert(1, Event::Delay(50));
            }
            let caller = Sequence {
                name: "Caller".into(),
                steps: vec![Event::Macro("Tap".into())],
            };
            std::fs::write(&path, serde_json::to_vec(&[tap, caller])?)?;
            for repeat in [false, true] {
                app.import_source(Source::Macros(vec![path.clone()]));
                let Some(Dialog::Working(task, Phase::Reading)) = app.imports.dialog.take() else {
                    panic!("expected an import preview");
                };
                let Transfer::Checked(mut change) =
                    task.0.recv_timeout(Duration::from_secs(5))??
                else {
                    panic!("expected the staged macros");
                };
                assert_eq!(app.library, change.before);
                assert!(change.can_save());
                change.prepare_save(Some(&app.import_macro_links()))?;
                let macros = &change.after.macros;
                assert_eq!(macros.len(), 2);
                assert_eq!(macros[0].name, "Tap (3)");
                assert_eq!(macros[1].steps, [Event::Macro("Tap (3)".into())]);
                assert_eq!(desktop::revision("Tap (3)", macros)? == revision, !changed);
                assert!(desktop::revision("Tap", macros).is_err());
                assert_eq!(change.before == change.after, repeat);
                app.set_library(Ok(change.after));
            }
        }
        Ok(())
    }

    #[test]
    fn import_rechecks_shortcuts_saved_by_another_window_before_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let desktop = dir.path().join("desktop.json");
        let source = dir.path().join("sample.json");
        let seqs = [Sequence {
            name: "Tap".into(),
            steps: vec![Event::Down(4), Event::Up(4)],
        }];
        let revision = crate::catalog::onboard::local::desktop::revision("Tap", &seqs)?;
        let reserved = serde_json::to_vec(&serde_json::json!({
            "global": [{"enabled":true, "chord":{"usage":65,"mods":0},
                        "action":{"Macro":{"name":"Tap","revision":revision}}}]
        }))?;
        std::fs::write(&source, serde_json::to_vec(&seqs)?)?;
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, _script) = App::scripted(&Context::default());
            app.test_desktop(&dir);
            let model = route(app.pid).model;
            let library = Library::path(model)?;
            let edit = || Input::Macros(vec![source.clone()]).read(Library::default(), model);
            let write = |app: &mut App, change: Change| -> Result<()> {
                let Some(Dialog::Working(task, Phase::Writing)) =
                    app.accept_step(Transfer::Accepted(Box::new(change)))
                else {
                    anyhow::bail!("expected the save task");
                };
                let Transfer::Saved(_) = task.0.recv_timeout(Duration::from_secs(5))?? else {
                    anyhow::bail!("expected a saved import");
                };
                Ok(())
            };
            let change = edit()?;
            assert!(app.import_macro_links().is_empty());
            std::fs::write(&desktop, &reserved)?;
            let error = write(&mut app, change).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("library or desktop settings changed"),
                "{error}"
            );
            assert_eq!(std::fs::read(&desktop)?, reserved);
            assert!(!library.exists());

            std::fs::write(&desktop, b"{}")?;
            let lock = crate::storage::lock(&desktop)?;
            assert!(write(&mut app, edit()?).is_err());
            assert!(!library.exists());
            drop(lock);
            write(&mut app, edit()?)?;
            assert_eq!(Library::load(model)?.macros, seqs);
            assert_eq!(std::fs::read(desktop)?, b"{}");
            Ok(())
        })
    }

    #[test]
    fn minimizing_during_import_does_not_cancel_the_dialog() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.imports.dialog = Some(Dialog::Message("Import complete".into()));
        let pos = pos2(720., 20.);
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 840., 560.)),
                    events,
                    ..Default::default()
                },
                |ui| app.import_screen(ui.ctx()),
            )
        };
        for _ in 0..4 {
            frame(vec![eframe::egui::Event::PointerMoved(pos)]);
        }
        let button = |pressed| eframe::egui::Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let minimized = |out: FullOutput| {
            out.viewport_output
                .get(&ViewportId::ROOT)
                .is_some_and(|cmd| cmd.commands.contains(&ViewportCommand::Minimized(true)))
        };
        assert!(!minimized(frame(vec![button(true)])));
        assert!(minimized(frame(vec![button(false)])));
        assert!(matches!(app.imports.dialog, Some(Dialog::Message(_))));
    }

    #[test]
    fn import_workers_keep_the_editor_scope_even_after_the_user_returns() -> Result<()> {
        use crate::catalog::units::{self, Scope, Unit};
        let unit = Unit::new(0x022b, b"test keypad", 7);
        let (read, refresh) = Scope::Device(unit).run(|| {
            let read = Pending::spawn(|| Ok(units::selected()));
            let refresh = Pending::spawn_with_input(42, |id| Ok((id, units::selected())));
            (read, refresh)
        });
        assert_eq!(read?.0.recv_timeout(Duration::from_secs(5))??, Some(unit));
        let refresh = refresh.map_err(|(_, error)| error)?;
        assert_eq!(
            refresh.0.recv_timeout(Duration::from_secs(5))??,
            (42, Some(unit))
        );
        assert!(units::selected().is_none());
        Ok(())
    }

    #[test]
    fn window_close_without_a_tray_waits_for_an_accepted_import() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        assert!(app.tray.is_none());
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        app.imports.dialog = Some(Dialog::Working(Pending(rx, cancel.clone()), Phase::Writing));
        let mut close = RawInput::default();
        close
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        let output = ctx.run_logic(&close, |ctx| app.poll_tray(ctx));
        assert!(
            output.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::CancelClose)
        );
        assert!(app.exit_after_io && !app.closing && app.writing_import());
        assert!(!cancel.load(Ordering::Acquire));

        tx.send(Ok(Transfer::Written(PathBuf::from("local.backup"))))
            .unwrap();
        let _ =
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| app.import_screen(ui.ctx()));
        assert!(!app.writing_import());
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        assert!(app.closing && !app.exit_after_io);
    }

    #[test]
    fn completed_setup_import_updates_the_editor_and_exits_once() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let dir = tempfile::tempdir()?;
        app.test_desktop(&dir);
        app.welcome = Some(welcome::Welcome::new());
        app.page = Screen::Settings;
        let path = dir.path().join("macro.json");
        let seq = Sequence {
            name: "Demo".into(),
            steps: vec![Event::Down(4), Event::Up(4)],
        };
        let bytes = serde_json::to_vec(&[&seq])?;
        std::fs::write(&path, &bytes)?;
        let change =
            Input::Macros(vec![path.clone()]).read(app.library.clone(), route(app.pid).model)?;
        // Simulate the completion only. No trial writes a real library.
        assert!(app.accept_step(Transfer::Saved(Box::new(change))).is_none());
        assert!(app.welcome.is_none() && app.page == Screen::Dashboard);
        assert_eq!(app.library.macros, vec![seq]);
        assert_eq!(std::fs::read(path)?, bytes);
        assert!(app.start_desktop() && app.welcome.is_none());
        Ok(())
    }

    #[test]
    fn a_detected_store_and_a_backup_remain_separate_until_the_user_chooses() {
        use eframe::egui::Event;
        let detected = PathBuf::from("private-home/https_apps-mac.razer.com_0.indexeddb.leveldb");
        let copy = PathBuf::from("Copy");
        for (button, expected) in [("Use detected database", &detected), ("Import", &copy)] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let mut dialog = app
                .accept_step(Transfer::Folder(Some(0xa7), Some(detected.clone())))
                .unwrap();
            let Dialog::Folder {
                product: Some(0xa7),
                path,
                selected,
                ..
            } = &mut dialog
            else {
                panic!("wrong product or source choice skipped");
            };
            *path = copy.display().to_string();
            *selected = Some(copy.clone());
            let mut frame = |events| {
                let mut action = Action::Wait;
                let out = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 520., 640.)),
                        events,
                        ..Default::default()
                    },
                    |ui| action = dialog.body(ui),
                );
                (out, action)
            };
            let (_, first) = frame(vec![]);
            assert!(first == Action::Wait);
            let (out, waiting) = frame(vec![]);
            assert!(waiting == Action::Wait);
            assert!(out.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == "Synapse 4 · macOS")));
            assert!(!out.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text().contains("private-home"))));
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == button => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            frame(vec![Event::PointerMoved(pos)]);
            let press = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            assert!(frame(vec![press(true)]).1 == Action::Wait);
            assert!(frame(vec![press(false)]).1 == Action::Import(expected.clone()));
        }
    }

    #[test]
    fn profile_import_preserves_the_requested_model_with_a_copied_database() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("Synapse copy");
        std::fs::create_dir(&folder)?;
        let pasted = format!("  \"{}\"  ", folder.display());
        assert!(!database_folder(file_browser::input_path(&pasted)));
        assert!(matches!(Source::Profiles.resolve(|| None), Err(None)));
        assert!(matches!(
            Source::Product(0xa7).resolve(|| Some(folder.clone())),
            Err(Some(0xa7))
        ));
        std::fs::write(folder.join("CURRENT"), "MANIFEST-000001\n")?;
        assert!(database_folder(file_browser::input_path(&pasted)));
        assert!(!database_folder(&folder.join("CURRENT")));
        for (source, expected) in [
            (Source::Profiles, None),
            (Source::Product(0xa7), Some(0xa7)),
        ] {
            let input = source
                .resolve(|| Some(file_browser::input_path(&pasted).to_owned()))
                .unwrap();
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
