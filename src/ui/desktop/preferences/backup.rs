//! Verify portable data in a separate workspace before offering a restore.
//! The original files and devices do not participate in the preview.
use super::*;
use crate::{
    profile_file::backup::{self, Export, Kind, Names, Report, Restore, Status},
    ui::{
        file_browser::{self, Browser, Kind as Picker},
        games::device_name,
        imports::Pending,
    },
};
use std::path::PathBuf;

#[cfg(test)]
mod tests;

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Preparing(Pending<Export>),
    Export(Export),
    Choose,
    Reading(Pending<Box<Restore>>),
    Preview(Box<Restore>),
    Folder(Box<Restore>),
    Merging(Pending<Box<workspace::Merge>>),
    Merge(Box<workspace::Merge>),
    Writing(Pending<PathBuf>),
    Creating(Pending<PathBuf>),
    Created(PathBuf),
    Written(PathBuf),
    Error(&'static str),
}

const PREPARE_ERROR: &str = "Could not prepare the backup. Check your saved items.";
const READ_ERROR: &str =
    "Could not verify this backup. Choose an intact local .unsynapsed-backup file.";
const WRITE_ERROR: &str = "Could not save the backup. Choose a writable local folder.";
const MERGE_ERROR: &str =
    "Could not merge this backup. Check the current workspace and review the file again.";

enum Request {
    Review(Box<Restore>),
    Add(Box<workspace::Merge>),
}

fn failure(error: anyhow::Error, fallback: &'static str) -> Phase {
    use backup::Problem::*;
    Phase::Error(match backup::problem(&error) {
        Inventory => "This backup exceeds the limit for profiles, macros or lighting scenes.",
        Version => "This version of UnSynapsed cannot read that backup format.",
        TooLarge => "This backup exceeds the 16 MiB limit.",
        Malformed => fallback,
    })
}

#[derive(Default)]
pub(super) struct Panel {
    phase: Phase,
    browser: Browser,
    path: String,
    page: usize,
    request: Option<Request>,
}

impl App {
    pub(in crate::ui) fn backup_writing(&self) -> bool {
        matches!(
            self.desk.prefs.backup.phase,
            Phase::Writing(_) | Phase::Creating(_)
        )
    }

    // A confirmed write must finish even when Settings is no longer visible.
    pub(in crate::ui) fn poll_backup_write(&mut self, ctx: &Context) -> Option<&'static str> {
        if !self.backup_writing() {
            return None;
        }
        let prefs = &mut self.desk.prefs;
        prefs.backup.poll(ctx, &prefs.data);
        match prefs.backup.phase {
            Phase::Error(message) => Some(message),
            _ => None,
        }
    }

    pub(super) fn backup_settings(&mut self, ui: &mut Ui) {
        let ready = self.pending.is_none()
            && !self.edits_pending()
            && !self.assignment_pending()
            && self.recorder.is_none()
            && !self.dirty()
            && !self.import_modal();
        card(ui, |ui| {
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                let prefs = &mut self.desk.prefs;
                prefs.backup.show(
                    ui,
                    &self.library,
                    &prefs.data,
                    self.load_error.is_none() && !self.devices.desktop_unavailable,
                    ready,
                );
            });
        });
        if let Some(request) = self.desk.prefs.backup.request.take() {
            self.desk.prefs.backup = Panel::default();
            self.desk.prefs.backup.phase = match request {
                Request::Review(review) => self
                    .review_merge(review)
                    .map_or(Phase::Error(MERGE_ERROR), Phase::Merging),
                Request::Add(plan) => match plan.save {
                    Some(save) if ready => self
                        .save_workspace(save)
                        .map_or(Phase::Error(MERGE_ERROR), |_| Phase::Idle),
                    _ => Phase::Error(MERGE_ERROR),
                },
            };
        }
    }
}

impl Panel {
    fn poll(&mut self, ctx: &Context, prefs: &Preferences) {
        let next = match &self.phase {
            Phase::Preparing(task) => task
                .poll(ctx)
                .map(|result| result.map_or_else(|e| failure(e, PREPARE_ERROR), Phase::Export)),
            Phase::Reading(task) => task
                .poll(ctx)
                .map(|result| result.map_or_else(|e| failure(e, READ_ERROR), Phase::Preview)),
            Phase::Merging(task) => task
                .poll(ctx)
                .map(|result| result.map_or_else(|e| failure(e, MERGE_ERROR), Phase::Merge)),
            Phase::Writing(task) => task
                .poll(ctx)
                .map(|result| result.map_or(Phase::Error(WRITE_ERROR), Phase::Written)),
            Phase::Creating(task) => task
                .poll(ctx)
                .map(|result| result.map_or(Phase::Error(WRITE_ERROR), Phase::Created)),
            _ => None,
        };
        if let Some(mut phase) = next {
            if let Phase::Preview(review) = &mut phase {
                // A scene removed elsewhere may still be named by a game,
                // startup choice or shortcut. Never offer it as a free name.
                for row in &mut review.report.rows {
                    if row.kind == Kind::Scene
                        && row.status == Status::Included
                        && prefs.scene_linked(&row.name)
                    {
                        row.status = Status::NameTaken;
                    }
                }
            }
            self.phase = phase;
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        prefs: &Preferences,
        available: bool,
        ready: bool,
    ) {
        if !matches!(self.phase, Phase::Writing(_) | Phase::Creating(_)) {
            self.poll(ui.ctx(), prefs);
        }
        heading_with_status(ui, tr("Portable backup"), tr("BETA"));
        caption(
            ui,
            tr(
                "Export and restore saved profiles, macros and lighting. Keep your original workspace.",
            ),
        );
        if !available {
            ui.colored_label(
                Color32::LIGHT_RED,
                tr("Could not load this workspace. Export and name comparisons are unavailable."),
            );
        }
        match &self.phase {
            Phase::Idle => {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(available, Button::new(tr("Review export")))
                        .clicked()
                    {
                        let library = backup::snapshot(library);
                        let scenes = prefs.scenes.clone();
                        let studio = prefs.timelines.clone();
                        self.phase = Pending::spawn_cancellable(move |flag| {
                            backup::prepare_cancellable(library, scenes, studio, || {
                                flag.load(std::sync::atomic::Ordering::Relaxed)
                            })
                        })
                        .map_or(Phase::Error(PREPARE_ERROR), Phase::Preparing);
                    }
                    if command(ui, tr("Preview restore")).clicked() {
                        self.phase = Phase::Choose;
                    }
                });
                return;
            }
            Phase::Preparing(_) | Phase::Reading(_) | Phase::Merging(_) => {
                ui.spinner();
                if command(ui, tr("Cancel")).clicked() {
                    *self = Self::default();
                }
                return;
            }
            Phase::Writing(_) | Phase::Creating(_) => {
                ui.spinner();
                caption(ui, tr("Saving…"));
                return;
            }
            Phase::Export(export) => {
                caption(
                    ui,
                    tr(
                        "App settings, permissions, game links and onboard slots stay here. Macros that type text, launch apps, open links, run commands or switch profiles or lighting are skipped.",
                    ),
                );
                ui.label(tr(
                    "Keep this file private. It is unencrypted and can contain keystrokes.",
                ));
                summary(ui, &export.report, &mut self.page);
                if export.report.included.empty() {
                    caption(ui, tr("No portable items to export."));
                }
                if available && !export.report.included.empty() {
                    self.choose(ui, Picker::Folder, library, prefs, available);
                    return;
                }
            }
            Phase::Choose => {
                caption(
                    ui,
                    tr("Choose a local .unsynapsed-backup file up to 16 MiB."),
                );
                self.choose(ui, Picker::Backup, library, prefs, available);
                return;
            }
            Phase::Preview(review) => {
                ui.label(tr("Previewed in a temporary workspace. Your files, settings and devices are unchanged."));
                summary(ui, &review.report, &mut self.page);
                let included = !review.report.included.empty();
                if included
                    && command(ui, tr("Restore to a new folder")).clicked()
                    && let Phase::Preview(review) = std::mem::take(&mut self.phase)
                {
                    self.phase = Phase::Folder(review);
                    self.path.clear();
                    return;
                }
                if available
                    && included
                    && command(ui, tr("Review merge")).clicked()
                    && let Phase::Preview(review) = std::mem::take(&mut self.phase)
                {
                    self.request = Some(Request::Review(review));
                    self.page = 0;
                    return;
                }
            }
            Phase::Merge(plan) => {
                if plan.save.is_some() {
                    caption(
                        ui,
                        tr(
                            "Add missing items without replacing any saved settings. A private local copy of the current files is saved first.",
                        ),
                    );
                } else {
                    ui.strong(tr("No new changes"));
                }
                summary(ui, &plan.report, &mut self.page);
                if !plan.banks.is_empty() {
                    ScrollArea::vertical().max_height(110.).show(ui, |ui| {
                        for (model, from, to) in &plan.banks {
                            let detail = trf!("Keymaps · {0} → {1}", from, to);
                            ui.add(
                                Label::new(format!("{} · {detail}", device_name(*model))).wrap(),
                            );
                        }
                    });
                }
                if plan.save.is_some() && available {
                    if !ready {
                        caption(
                            ui,
                            tr("Finish the current edit or device operation before restoring."),
                        );
                    }
                    if primary(ui, tr("Add to this workspace"), ready)
                        && let Phase::Merge(plan) = std::mem::take(&mut self.phase)
                    {
                        self.request = Some(Request::Add(plan));
                        return;
                    }
                }
            }
            Phase::Folder(review) => {
                ui.label(tr("Create a new folder here. Files are unencrypted and may include keystrokes. Your current workspace stays unchanged."));
                summary(ui, &review.report, &mut self.page);
                self.choose(ui, Picker::Folder, library, prefs, available);
                return;
            }
            Phase::Created(dir) => {
                ui.add(Label::new(trf!("Restored to {0}", dir.display())).wrap());
                if command(ui, tr("Copy folder path")).clicked() {
                    ui.ctx().copy_text(dir.display().to_string());
                }
            }
            Phase::Written(path) => {
                ui.label(trf!("Exported to {0}", path.display()));
                if let Some(folder) = path.parent()
                    && command(ui, tr("Copy folder path")).clicked()
                {
                    ui.ctx().copy_text(folder.display().to_string());
                }
                if command(ui, tr("Preview restore")).clicked() {
                    self.path = path.display().to_string();
                    self.phase = Phase::Choose;
                    self.page = 0;
                    return;
                }
            }
            Phase::Error(message) => {
                ui.colored_label(Color32::LIGHT_RED, tr(message));
            }
        }
        if command(ui, tr("Close")).clicked() {
            *self = Self::default();
        }
    }

    fn choose(
        &mut self,
        ui: &mut Ui,
        mode: Picker,
        library: &Library,
        prefs: &Preferences,
        available: bool,
    ) {
        let hint = if mode == Picker::Folder {
            tr("Destination folder")
        } else {
            ".unsynapsed-backup"
        };
        ui.separator();
        if file_browser::path_field(ui, &mut self.path, hint, ui.available_width()).changed() {
            self.browser.close();
        }
        if let Some(path) = self.browser.show(ui) {
            self.path = path.display().to_string();
        }
        ui.horizontal_wrapped(|ui| {
            let picking = matches!(self.browser, Browser::Native(..));
            if ui
                .add_enabled(!picking, Button::new(tr("Browse…")))
                .clicked()
            {
                self.browser.close();
                self.browser
                    .toggle(mode, Some(file_browser::input_path(&self.path)));
            }
            if command(ui, tr("Cancel")).clicked() {
                *self = Self::default();
                return;
            }
            let ready = !picking && !self.path.trim().is_empty();
            let label = match self.phase {
                Phase::Export(_) => tr("Export"),
                Phase::Folder(_) => tr("Restore"),
                _ => tr("Preview"),
            };
            if !primary(ui, label, ready) {
                return;
            }
            let path = file_browser::input_path(&self.path).to_owned();
            self.browser.close();
            self.phase = match std::mem::take(&mut self.phase) {
                Phase::Export(checked) => Pending::spawn(move || checked.write(&path))
                    .map_or(Phase::Error(WRITE_ERROR), Phase::Writing),
                Phase::Folder(review) => {
                    Pending::spawn(move || workspace::restore_folder(&path, *review))
                        .map_or(Phase::Error(WRITE_ERROR), Phase::Creating)
                }
                _ => {
                    let names = if available {
                        Names::new(library, &prefs.scenes, &prefs.timelines)
                    } else {
                        Names::default()
                    };
                    Pending::spawn_cancellable(move |flag| {
                        backup::review_cancellable(&path, &names, || {
                            flag.load(std::sync::atomic::Ordering::Relaxed)
                        })
                        .map(Box::new)
                    })
                    .map_or(Phase::Error(READ_ERROR), Phase::Reading)
                }
            };
        });
    }
}

pub(super) fn summary(ui: &mut Ui, report: &Report, page: &mut usize) {
    let included = report.included;
    ui.separator();
    let groups = |counts: backup::Counts| {
        [
            (tr("Profiles"), counts.profiles),
            (tr("Macros"), counts.macros),
            (tr("Lighting scenes"), counts.scenes),
        ]
    };
    ui.horizontal_wrapped(|ui| {
        for (label, count) in groups(included) {
            ui.strong(format!("{label} ({count})"));
        }
    });
    let skipped = report.omitted;
    let amber = Color32::from_rgb(243, 185, 101);
    if skipped != backup::Omissions::default() {
        ui.colored_label(amber, RichText::new(tr("Skipped")).strong());
        ui.indent("backup-omissions", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, count) in groups(skipped.entries).into_iter().chain([
                    (tr("Button assignments"), skipped.assignments),
                    (tr("Profile options"), skipped.settings),
                ]) {
                    if count != 0 {
                        ui.colored_label(amber, format!("{label} ({count})"));
                    }
                }
            });
            if skipped.settings > 0 {
                caption(ui, tr("Skipped profile options can include app links, artwork, audio routes and unsupported settings."));
            }
            if skipped.assignments > 0 {
                caption(ui, tr("Skipped assignments use an unsupported control, an onboard macro or a macro missing from this backup."));
            }
            for pid in report.unknown_routes.iter().take(8) {
                ui.colored_label(amber, format!("{} · {pid:04X}", tr("Unknown device route")));
            }
            for id in &report.conflicting_keymaps {
                ui.colored_label(amber, trf!("Two profiles use keymap {0}. Choose another number.", id));
            }
        });
        ui.separator();
    }
    if report.rows.is_empty() {
        return;
    }
    const PAGE: usize = 6;
    let pages = report.rows.len().div_ceil(PAGE);
    if pages > 1 {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(*page > 0, Button::new(tr("Previous")))
                .clicked()
            {
                *page -= 1;
            }
            caption(ui, trf!("{0} of {1}", *page + 1, pages));
            if ui
                .add_enabled(*page + 1 < pages, Button::new(tr("Next")))
                .clicked()
            {
                *page += 1;
            }
        });
    }
    for row in report.rows.iter().skip(*page * PAGE).take(PAGE) {
        let kind = match row.kind {
            Kind::Profile(pid) if PRODUCTS.get(&pid).is_some_and(|p| p.variant == "BLE") => {
                format!("{} · {}", device_name(pid), tr("Bluetooth Low Energy"))
            }
            Kind::Profile(model) => device_name(model),
            Kind::Macro => tr("Macro").to_owned(),
            Kind::Scene => tr("Lighting").to_owned(),
        };
        ui.add(Label::new(format!("{kind} · {}", row.name)).wrap());
        let detail = match &row.status {
            Status::Included => continue,
            Status::NameTaken => tr("Name already used in this workspace").to_owned(),
            Status::AddAs(name) => trf!("Add as {0}", name),
            Status::Reuse(name) => trf!("Already saved as {0}", name),
            Status::Duplicate => tr("Skipped duplicate name").to_owned(),
            Status::Unsupported(id) => format!("{} · {id:04X}", tr("Unknown device")),
            Status::Missing(name) => trf!("Missing local macro “{0}”", name),
            Status::Cycle(name) => trf!("Circular macro reference to “{0}”", name),
            Status::Excluded => tr("Skipped").to_owned(),
        };
        ui.colored_label(amber, detail);
    }
}
