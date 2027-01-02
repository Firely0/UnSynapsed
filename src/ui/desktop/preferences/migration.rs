//! One explicit Synapse 2 or 3 source, one immutable snapshot and a separate
//! workspace review. Nothing here runs commands or starts a game watcher.
use super::*;
use crate::{
    synapse::profiles::migration::Source,
    ui::{
        file_browser::{self, Browser, Kind},
        games::device_name,
        imports::Pending,
    },
};
use workspace::Migration;
mod select;
#[cfg(test)]
mod tests;

#[derive(Default)]
enum Phase {
    #[default]
    Choose,
    Reading(Pending<Box<Source>>),
    Select(Box<Source>),
    Staging(Pending<Box<Migration>>),
    Review(Box<Migration>),
    Failed(String),
}

impl Phase {
    fn error(error: anyhow::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

#[derive(Default)]
pub(super) struct Panel {
    phase: Phase,
    path: String,
    files: Browser,
    list: select::List,
    page: usize,
    warning_page: usize,
    games: usize,
    program: Option<usize>,
    error: String,
}

#[derive(Default)]
enum Step {
    #[default]
    Wait,
    Close,
    Back,
    Review,
    Save,
}

impl App {
    pub(super) fn migration_settings(&mut self, ui: &mut Ui) {
        let ready = self.pending.is_none()
            && !self.edits_pending()
            && !self.assignment_pending()
            && self.recorder.is_none()
            && !self.dirty()
            && !self.import_modal()
            && self.load_error.is_none()
            && !self.devices.desktop_unavailable
            && !self.backup_writing();
        let mut step = Step::Wait;
        card(ui, |ui| {
            ui.push_id("legacy_profiles", |ui| {
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    step = self.desk.prefs.migration.show(ui, ready);
                });
            });
        });
        if matches!(step, Step::Wait) {
            return;
        }
        let mut panel = std::mem::take(&mut self.desk.prefs.migration);
        panel.files.close();
        panel.program = None;
        panel.error.clear();
        panel.page = 0;
        panel.warning_page = 0;
        panel.games = 0;
        panel.phase = match (step, panel.phase) {
            (Step::Review, Phase::Select(source)) if ready => self
                .review_legacy_profiles(source)
                .map_or_else(Phase::error, Phase::Staging),
            (Step::Back, Phase::Review(review)) => Phase::Select(review.source),
            (Step::Save, Phase::Review(review)) if ready => {
                match review.finish().and_then(|save| self.save_workspace(save)) {
                    Ok(()) => return,
                    Err(e) => Phase::error(e),
                }
            }
            _ => return,
        };
        self.desk.prefs.migration = panel;
    }
}

fn warnings(ui: &mut Ui, notes: &[String], index: &mut usize) {
    if notes.is_empty() {
        return;
    }
    ui.collapsing(trf!("Import warnings ({0})", notes.len()), |ui| {
        let range = select::page(ui, notes.len(), index);
        ScrollArea::vertical().max_height(130.).show(ui, |ui| {
            for note in &notes[range] {
                ui.add(Label::new(notice(note)).wrap());
            }
        });
    });
}

impl Panel {
    fn poll(&mut self, ctx: &Context) {
        let result = match &self.phase {
            Phase::Reading(task) => task.poll(ctx).map(|r| r.map(Phase::Select)),
            Phase::Staging(task) => task.poll(ctx).map(|r| r.map(Phase::Review)),
            _ => None,
        };
        if let Some(result) = result {
            self.phase = result.unwrap_or_else(Phase::error);
        }
    }
    fn choose(&mut self, ui: &mut Ui) {
        caption(
            ui,
            tr(
                "Choose a .RazerSynapse or .synapse3 archive, a Synapse 2 profile XML file or a single account folder. The source stays unchanged.",
            ),
        );
        if file_browser::path_field(
            ui,
            &mut self.path,
            ".RazerSynapse / .synapse3 / .xml",
            ui.available_width(),
        )
        .changed()
        {
            self.files.close();
        }
        if let Some(path) = self.files.show(ui) {
            self.path = path.display().to_string();
        }
        ui.horizontal_wrapped(|ui| {
            let busy = matches!(self.files, Browser::Native(..));
            for (kind, title) in [
                (Kind::LegacyProfiles, tr("Open a profile")),
                (Kind::Folder, tr("Choose a folder")),
            ] {
                if ui.add_enabled(!busy, Button::new(title)).clicked() {
                    self.files.close();
                    self.files
                        .toggle(kind, Some(file_browser::input_path(&self.path)));
                }
            }
            if primary(ui, tr("Preview"), !busy && !self.path.trim().is_empty()) {
                let path = file_browser::input_path(&self.path).to_owned();
                self.files.close();
                self.phase = Pending::spawn_cancellable(move |flag| {
                    Source::read(&path, || flag.load(std::sync::atomic::Ordering::Relaxed))
                        .map(Box::new)
                })
                .map_or_else(Phase::error, Phase::Reading);
            }
        });
    }

    fn show(&mut self, ui: &mut Ui, ready: bool) -> Step {
        self.poll(ui.ctx());
        heading(ui, tr("Migrate Synapse 2 or 3"));
        if matches!(self.phase, Phase::Choose) {
            self.choose(ui);
            return Step::Wait;
        }
        ui.add(Label::new(&self.path).wrap());
        let mut step = Step::Wait;
        match &mut self.phase {
            Phase::Choose => {}
            Phase::Reading(_) | Phase::Staging(_) => {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    caption(ui, tr("Preparing preview…"));
                });
            }
            Phase::Failed(error) => {
                ui.colored_label(ui.visuals().warn_fg_color, notice(error.as_str()));
            }
            Phase::Select(source) => {
                caption(
                    ui,
                    if source.synapse2 {
                        tr(
                            "Import supported assignments from the active Synapse 2 keymap and their macros. Set up program launches and links again in UnSynapsed.",
                        )
                    } else {
                        tr(
                            "Select profiles, macros and scenes. Required macros are included with their assignments.",
                        )
                    },
                );
                self.list.show(ui, source);
                warnings(ui, &source.warnings, &mut self.warning_page);
                if !ready {
                    caption(
                        ui,
                        tr("Finish the current edit or device operation before restoring."),
                    );
                }
                if primary(ui, tr("Review import"), ready && select::chosen(source)) {
                    step = Step::Review;
                }
            }
            Phase::Review(plan) => {
                caption(
                    ui,
                    tr(
                        "Add missing items without replacing any saved settings. A private local copy of the current files is saved first.",
                    ),
                );
                backup::summary(ui, &plan.report, &mut self.page);
                for (id, from, to) in &plan.banks {
                    let text = trf!("Keymaps · {0} → {1}", from, to);
                    ui.add(Label::new(format!("{} · {text}", device_name(*id))).wrap());
                }
                plan.fields.show(ui);
                warnings(ui, &plan.warnings, &mut self.warning_page);
                if let Some(path) = self.files.show(ui)
                    && let Some(i) = self.program.take()
                {
                    self.error = plan
                        .choose(i, &path)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                }
                let busy = matches!(self.files, Browser::Native(..));
                if let Some(i) = programs(ui, plan, &mut self.games, busy) {
                    self.program = Some(i);
                    self.error.clear();
                    self.files.close();
                    self.files.toggle(Kind::Program, None);
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().warn_fg_color, notice(&self.error));
                }
                if !ready {
                    caption(
                        ui,
                        tr("Finish the current edit or device operation before restoring."),
                    );
                }
                ui.horizontal_wrapped(|ui| {
                    if command(ui, tr("Change selection")).clicked() {
                        step = Step::Back;
                    }
                    if !plan.changed() {
                        ui.strong(tr("No new changes"));
                    } else if primary(ui, tr("Add to this workspace"), ready && !busy) {
                        step = Step::Save;
                    }
                });
            }
        }
        if command(ui, tr("Cancel")).clicked() {
            step = Step::Close;
        }
        step
    }
}

fn programs(ui: &mut Ui, plan: &mut Migration, page: &mut usize, busy: bool) -> Option<usize> {
    if plan.games.is_empty() {
        return None;
    }
    ui.separator();
    ui.strong(tr("Linked Games"));
    caption(
        ui,
        tr(
            "Choose each local program by file name. Suggestions stay off until you save a link in Linked Games.",
        ),
    );
    let mut pick = None;
    for index in select::page(ui, plan.games.len(), page) {
        let suggestion = &plan.games[index];
        ui.push_id(index, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(
                    suggestion
                        .filename
                        .as_deref()
                        .unwrap_or_else(|| tr("Unknown")),
                );
                if let Some(link) = plan.picks.get(&index) {
                    ui.add(Label::new(link.program.display().to_string()).wrap());
                    if command(ui, tr("Clear")).clicked() {
                        plan.picks.remove(&index);
                    }
                } else if suggestion.filename.is_some()
                    && (!suggestion.profiles.is_empty() || !suggestion.scenes.is_empty())
                    && ui
                        .add_enabled(!busy, Button::new(tr("Choose an application")))
                        .clicked()
                {
                    pick = Some(index);
                }
            });
            for p in &suggestion.profiles {
                ui.add(Label::new(format!("{} · {}", device_name(p.model), p.name)).wrap());
            }
            for name in &suggestion.scenes {
                ui.label(trf!("Scene · {0}", name));
            }
            select::skipped(ui, suggestion.skipped);
            ui.separator();
        });
    }
    pick
}
