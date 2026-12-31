//! The open device's own pattern editor. Reading and saving patterns cannot
//! start playback. Session checkboxes are never loaded from a file.
mod editor;
#[cfg(test)]
mod tests;
use super::*;
use crate::{
    catalog::{
        freyja::{Playback, Request, Zone},
        units::Unit,
    },
    chroma::{
        AppInfo, Feed,
        haptics::{Activity, Cue, Library, MAX_CUES, valid_cues},
    },
};
use editor::Draft;
use std::{
    collections::BTreeSet,
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Default)]
pub(in crate::ui) struct Panel {
    unit: Option<Unit>,
    library: Option<Library>,
    pending: Option<Receiver<anyhow::Result<Library>>>,
    saving: bool,
    feedback: Option<String>,
    draft: Option<Draft>,
    remove: Option<usize>,
    selected: BTreeSet<u64>,
    allow_unknown_focus: bool,
}

impl Panel {
    pub(in crate::ui) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(in crate::ui) fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::dirty)
    }

    fn task(
        &mut self,
        saving: bool,
        work: impl FnOnce() -> anyhow::Result<Library> + Send + 'static,
    ) {
        if self.pending() {
            return;
        }
        self.saving = saving;
        self.feedback = None;
        self.selected.clear();
        self.allow_unknown_focus = false;
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("game-haptic-patterns".into())
            .spawn(move || {
                let _ = tx.send(work());
            }) {
            Ok(_) => self.pending = Some(rx),
            Err(e) => self.feedback = Some(e.to_string()),
        }
    }

    fn load(&mut self, unit: Unit) {
        self.unit = Some(unit);
        self.library = None;
        self.draft = None;
        self.remove = None;
        self.task(false, Library::reader(unit));
    }

    fn save(&mut self, cues: Vec<Cue>) {
        let Some(mut library) = self.library.clone() else {
            return;
        };
        self.task(true, move || {
            library.save(cues)?;
            Ok(library)
        });
    }

    pub(in crate::ui) fn poll(&mut self, ctx: &Context) {
        let Some(rx) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(60));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.feedback = Some("Haptic request cancelled.".into())
            }
            Ok(Err(e)) => self.feedback = Some(e.to_string()),
            Ok(Ok(library)) => {
                self.draft = None;
                self.remove = None;
                self.feedback = self
                    .saving
                    .then(|| "Saved locally. Device unchanged.".into());
                self.library = Some(library);
            }
        }
        self.pending = None;
        ctx.request_repaint();
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        unit: Unit,
        feed: Option<&Feed>,
        ready: bool,
        playback: &mut Playback,
    ) -> Option<Request> {
        self.poll(ui.ctx());
        if self.unit != Some(unit) && !self.pending() {
            if self.dirty() {
                caption(ui, tr("Device changed"));
                ui.label(tr("Discard changes to this game event?"));
                if command(ui, tr("Discard")).clicked() {
                    self.load(unit);
                }
                return None;
            }
            self.load(unit);
        }
        if self.pending() {
            caption(
                ui,
                if self.saving {
                    tr("Saving…")
                } else {
                    tr("Loading…")
                },
            );
            return None;
        }
        if let Some(text) = &self.feedback {
            caption(ui, notice(text));
        }
        let Some(library) = &self.library else {
            if command(ui, tr("Reload")).clicked() {
                self.load(unit);
            }
            return None;
        };
        let cues = library.cues();
        if let Some(i) = self.remove {
            let cue = cues.get(i)?;
            caption(ui, format!("{} · {}", cue.title, cue.event));
            ui.label(tr("Remove this game event?"));
            if command(ui, tr("Cancel")).clicked() {
                self.remove = None;
            } else if command(ui, tr("Remove")).clicked() {
                let mut next = cues.to_vec();
                next.remove(i);
                self.save(next);
            }
            return None;
        }
        if let Some(draft) = &mut self.draft {
            match draft.show(ui, cues) {
                editor::Outcome::Keep => {}
                editor::Outcome::Cancel => self.draft = None,
                editor::Outcome::Save(next) => self.save(next),
            }
            return None;
        }
        if ui
            .horizontal_wrapped(|ui| {
                if cues.len() < MAX_CUES && command(ui, tr("New")).clicked() {
                    self.draft = Some(Draft::new(None, Cue::default()));
                    self.feedback = None;
                }
                command(ui, tr("Reload")).clicked()
            })
            .inner
        {
            self.load(unit);
            return None;
        }
        ScrollArea::vertical()
            .id_salt("seat-cues")
            .max_height(215.)
            .show(ui, |ui| {
                for (i, cue) in cues.iter().enumerate() {
                    ui.push_id(i, |ui| {
                        ui.separator();
                        editor::summary(ui, cue);
                        ui.horizontal_wrapped(|ui| {
                            if command(ui, tr("Edit")).clicked() {
                                self.draft = Some(Draft::new(Some(i), cue.clone()));
                                self.feedback = None;
                            }
                            if command(ui, tr("Remove")).clicked() {
                                self.remove = Some(i);
                                self.feedback = None;
                            }
                        });
                    });
                }
            });
        if self.draft.is_some() || self.remove.is_some() {
            return None;
        }
        let apps = feed
            .filter(|f| f.listening())
            .map(Feed::applications)
            .unwrap_or_default();
        if cues.len() < MAX_CUES {
            let names = recent(&apps, cues);
            if !names.is_empty() {
                caption(ui, tr("Recent events"));
                for (title, event) in names {
                    if ui
                        .add(Button::new(format!("{title} · {event}")).wrap())
                        .clicked()
                    {
                        self.draft = Some(Draft::new(
                            None,
                            Cue {
                                title,
                                event,
                                ..Cue::default()
                            },
                        ));
                        self.feedback = None;
                        return None;
                    }
                }
            }
        }
        if !select_sessions(
            ui,
            &apps,
            cues,
            &mut self.selected,
            &mut self.allow_unknown_focus,
            ready && playback.ready(),
        ) {
            return None;
        }
        let selected = std::mem::take(&mut self.selected);
        let allow = std::mem::take(&mut self.allow_unknown_focus);
        match playback.game_request(feed?, library, selected, allow) {
            Ok(request) => {
                self.feedback = None;
                Some(request)
            }
            Err(e) => {
                self.feedback = Some(e.to_string());
                None
            }
        }
    }

    pub(super) fn live(&self, ui: &mut Ui, feed: Option<&Feed>) -> bool {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        ui.label(tr("Game haptics"));
        if let Some(unit) = self.unit
            && let Some(status) = feed.and_then(|f| f.haptic_status(unit))
        {
            caption(
                ui,
                trf!("Time remaining · {0} s", status.remaining.as_secs()),
            );
            if !status.event.is_empty() {
                caption(ui, format!("{} · {}", status.title, status.event));
            }
            caption(ui, activity(status.activity));
        }
        command(ui, tr("Stop game haptics")).clicked()
    }
}

fn recent(apps: &[AppInfo], cues: &[Cue]) -> BTreeSet<(String, String)> {
    apps.iter()
        .filter(|app| app.haptic_source)
        .filter_map(|app| {
            let event = &app.last_event.as_ref()?.event;
            let cue = Cue {
                title: app.title.clone(),
                event: event.clone(),
                ..Cue::default()
            };
            if !valid_cues(std::slice::from_ref(&cue))
                || cues
                    .iter()
                    .any(|saved| saved.title == cue.title && saved.event == cue.event)
            {
                return None;
            }
            Some((cue.title, cue.event))
        })
        .collect()
}

fn select_sessions(
    ui: &mut Ui,
    apps: &[AppInfo],
    cues: &[Cue],
    selected: &mut BTreeSet<u64>,
    allow_unknown_focus: &mut bool,
    ready: bool,
) -> bool {
    ui.separator();
    ui.ctx().request_repaint_after(Duration::from_millis(500));
    let candidates = apps
        .iter()
        .filter(|app| app.haptic_source)
        .collect::<Vec<_>>();
    let mapped = |app: &AppInfo| {
        cues.iter()
            .any(|c| c.title == app.title && !c.zones.is_empty())
    };
    selected.retain(|id| {
        candidates
            .iter()
            .any(|app| app.session == *id && mapped(app))
    });
    if candidates.is_empty() {
        *allow_unknown_focus = false;
        caption(
            ui,
            tr("Turn on game lighting and connect a compatible game."),
        );
        return false;
    }
    caption(
        ui,
        tr("Select a connected game with a saved haptic pattern."),
    );
    for app in candidates {
        ui.push_id(app.session, |ui| {
            let mut enabled = selected.contains(&app.session);
            let label = format!("{} · {}", app.title, trf!("Session {0}", app.session));
            if ui
                .add_enabled(mapped(app), Checkbox::new(&mut enabled, label))
                .changed()
            {
                if enabled {
                    selected.insert(app.session);
                } else {
                    selected.remove(&app.session);
                }
            }
            caption(
                ui,
                if app.haptic_focus_expired {
                    tr("Game focus required")
                } else if app.foreground {
                    tr("In focus")
                } else if app.focus_reported {
                    tr("In the background")
                } else {
                    tr("Focus not reported")
                },
            );
        });
    }
    if apps
        .iter()
        .any(|a| selected.contains(&a.session) && !a.focus_reported)
    {
        ui.checkbox(allow_unknown_focus, tr("Allow games without focus reports"));
    } else {
        *allow_unknown_focus = false;
    }
    caption(
        ui,
        tr(
            "Only select trusted games. The seat can pulse up to four times in 10 seconds. Hiding the window stops playback.",
        ),
    );
    ui.add_enabled(
        ready && !selected.is_empty(),
        Button::new(tr("Enable for 15 minutes")).wrap(),
    )
    .clicked()
}

fn activity(state: Activity) -> &'static str {
    match state {
        Activity::Ready => tr("Waiting for an event"),
        Activity::Playing => tr("Active"),
        Activity::Sent => tr("Pulse sent"),
        Activity::Stopped => tr("Waiting for an event"),
        Activity::Focus => tr("Game focus required"),
        Activity::Priority => tr("Another event takes priority"),
        Activity::Duplicate => tr("Duplicate event ignored"),
        Activity::Late => tr("Event expired"),
        Activity::TooFast => tr("Pulse limit reached"),
        Activity::Muted => tr("Muted"),
        Activity::AboveLimit => tr("Haptic intensity above limit"),
    }
}
