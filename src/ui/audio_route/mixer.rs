//! Windows remembers app output choices independently of the temporary
//! playback session. Make that scope visible and require an explicit save.
use super::*;
use system::apps::{self, Change, Destination, Mixer, Row};

// A failed refresh after a confirmed write must not be reported as a
// failed write. The endpoint may have changed between the two operations.
enum Reply {
    Refresh(anyhow::Result<Mixer>),
    WriteFailed(anyhow::Error),
}

#[derive(Default)]
pub(super) struct Editor {
    snapshot: Option<Mixer>,
    request: Option<Receiver<Reply>>,
    staged: Option<(Key, Destination)>,
    writing: bool,
    error: Option<String>,
    saved: bool,
}

impl Editor {
    fn submit(&mut self, change: Option<(Row, Change)>) {
        if self.request.is_some() {
            return;
        }
        self.staged = None;
        self.error = None;
        self.writing = change.is_some();
        self.saved = matches!(change, Some((_, Change::Route(_))));
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = tx.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("app-audio".into())
            .spawn(move || {
                let reply = match change.map_or(Ok(()), |(row, value)| apps::edit(&row, value)) {
                    Ok(()) => Reply::Refresh(apps::snapshot()),
                    Err(e) => Reply::WriteFailed(e),
                };
                let _ = worker.send(reply);
            })
        {
            let _ = tx.send(Reply::WriteFailed(e.into()));
        }
        self.request = Some(rx);
    }
    pub(super) fn writing(&self) -> bool {
        self.writing
    }
    pub(super) fn saving_output(&self) -> bool {
        self.writing && self.saved
    }
    /// Return true once for an unconfirmed persistent app output.
    pub(super) fn poll(&mut self, ctx: &Context) -> bool {
        let Some(rx) = &self.request else {
            return false;
        };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                return false;
            }
            Err(TryRecvError::Disconnected) => Reply::WriteFailed(anyhow::anyhow!(
                "Could not change this playback stream. Refresh and try again."
            )),
        };
        self.request = None;
        self.writing = false;
        self.snapshot = None;
        ctx.request_repaint();
        match reply {
            Reply::Refresh(Ok(list)) => self.snapshot = Some(list),
            Reply::Refresh(Err(e)) => self.error = Some(e.to_string()),
            Reply::WriteFailed(e) => {
                self.error = Some(e.to_string());
                return std::mem::take(&mut self.saved) && !e.is::<apps::OutputReserved>();
            }
        }
        false
    }
    pub(super) fn show(&mut self, ui: &mut Ui, source: Option<Key>) {
        heading(ui, tr("App audio"));
        caption(
            ui,
            tr(
                "Refresh while an app is playing. Windows remembers volume, mute and saved outputs after Stop. Choose System default to clear an app’s output.",
            ),
        );
        if let Some(e) = &self.error {
            ui.label(notice(e));
        }
        if self.request.is_some() {
            caption(ui, tr("Loading…"));
            ui.ctx().request_repaint_after(Duration::from_millis(80));
            return;
        }
        if self.saved {
            caption(
                ui,
                tr("Output saved. Reopen the player if the sound has not moved."),
            );
        }
        let pane = crate::launcher::properties::Pane::Mixer;
        if ui.link(tr(pane.label())).clicked()
            && let Err(e) = pane.open()
        {
            self.error = Some(format!("Could not open the volume mixer. {e}"));
        }
        if command(ui, tr("Refresh apps")).clicked() {
            self.submit(None);
            return;
        }
        let Some(list) = &self.snapshot else { return };
        if list.rows.is_empty() {
            caption(ui, tr("No active app audio found."));
        }
        let mut change = None;
        for row in &list.rows {
            ui.push_id(row.key(), |ui| {
                ui.separator();
                ui.add(Label::new(RichText::new(&row.label).strong()).wrap());
                caption(ui, list.devices.label(row.output));
                if source == Some(row.output) {
                    caption(ui, tr("Playback source"));
                }
                if let Some(action) = controls::levels(ui, row.volume, row.muted) {
                    change = Some((
                        row.clone(),
                        match action {
                            controls::Edit::Volume(value) => Change::Volume(value),
                            controls::Edit::Mute(muted) => Change::Mute(muted),
                        },
                    ));
                }
                let Some(current) = row.destination else {
                    caption(ui, tr("For output changes, use Windows Volume Mixer."));
                    return;
                };
                let name = |choice| match choice {
                    Destination::Default => tr("System default"),
                    Destination::Output(key) => list.devices.label(key),
                };
                let mut choice = self
                    .staged
                    .filter(|s| s.0 == row.key())
                    .map_or(current, |s| s.1);
                let before = choice;
                ui.label(tr("App output"));
                ComboBox::from_id_salt("output")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(name(choice))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut choice,
                            Destination::Default,
                            tr("System default"),
                        );
                        for device in &list.devices.available {
                            let target = Destination::Output(device.key);
                            if let Some(reason) = target.blocked() {
                                ui.add_enabled(
                                    false,
                                    Button::selectable(choice == target, &device.label),
                                )
                                .on_disabled_hover_text(tr(reason));
                            } else {
                                ui.selectable_value(&mut choice, target, &device.label);
                            }
                        }
                    })
                    .response
                    .on_hover_text(name(choice));
                // Stage only. Keep the usual Save / Cancel and backend
                // revalidation even when the setup guide supplied the key.
                if let Some(target) = source_choice(&list.devices, source, row.output, choice)
                    && command(ui, tr("Use playback source")).clicked()
                {
                    choice = target;
                }
                if choice != before {
                    self.staged = (choice != current).then_some((row.key(), choice));
                }
                if choice != current {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(reason) = choice.blocked() {
                            caption(ui, tr(reason));
                        } else if command(ui, tr("Save app output")).clicked() {
                            change = Some((row.clone(), Change::Route(choice)));
                        }
                        if command(ui, tr("Cancel")).clicked() {
                            self.staged = None;
                        }
                    });
                }
            });
        }
        if change.is_some() {
            self.submit(change);
        }
    }
}

fn source_choice(
    list: &List,
    source: Option<Key>,
    output: Key,
    choice: Destination,
) -> Option<Destination> {
    let key = source?;
    (key != output
        && choice != Destination::Output(key)
        && Destination::Output(key).blocked().is_none()
        && list.available.iter().filter(|d| d.key == key).count() == 1)
        .then_some(Destination::Output(key))
}

#[cfg(test)]
impl State {
    pub(in crate::ui) fn simulate_pending_app_output(&mut self) -> impl FnOnce() + use<> {
        let (tx, rx) = mpsc::channel();
        self.apps = Editor {
            request: Some(rx),
            writing: true,
            saved: true,
            ..Default::default()
        };
        move || {
            tx.send(Reply::WriteFailed(anyhow::anyhow!(APP_OUTPUT_MESSAGE)))
                .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_only_offers_a_unique_source_on_a_different_endpoint() {
        use crate::catalog::levels::outputs::Output;
        let entry = |key| Output {
            key,
            label: "Device".into(),
            pid: None,
            blade: None,
        };
        let key = [3; 32];
        let mut list = List {
            available: vec![entry([2; 32])],
            active: [2; 32],
        };
        let choice = Destination::Default;
        assert_eq!(source_choice(&list, Some(key), list.active, choice), None);
        list.available.push(entry(key));
        assert_eq!(
            source_choice(&list, Some(key), list.active, choice),
            Some(Destination::Output(key))
        );
        assert_eq!(source_choice(&list, None, list.active, choice), None);
        assert_eq!(source_choice(&list, Some(key), key, choice), None);
        assert_eq!(
            source_choice(&list, Some(key), list.active, Destination::Output(key)),
            None
        );
        list.available.push(entry(key));
        assert_eq!(source_choice(&list, Some(key), list.active, choice), None);
    }
    #[test]
    fn a_mic_conflict_before_writing_never_triggers_output_recovery() {
        let ctx = Context::default();
        let (tx, rx) = mpsc::channel();
        let mut state = State {
            apps: Editor {
                request: Some(rx),
                writing: true,
                saved: true,
                ..Default::default()
            },
            ..Default::default()
        };
        tx.send(Reply::WriteFailed(apps::OutputReserved.into()))
            .unwrap();
        state.poll(&ctx, false);
        assert_eq!(
            state.apps.error.as_deref(),
            Some("Stop app mic before switching playback to its cable.")
        );
        assert!(!state.apps.saved && !state.writing());
        assert!(state.take_recovery_notice(true).is_none());
        assert_eq!(state.stop_for_exit(&ctx), Some(true));
    }

    #[test]
    fn a_failed_refresh_is_not_a_failed_output_write() {
        let ctx = Context::default();
        for saved in [false, true] {
            let (tx, rx) = mpsc::channel();
            let mut state = State {
                apps: Editor {
                    request: Some(rx),
                    writing: saved,
                    saved,
                    ..Default::default()
                },
                ..Default::default()
            };
            tx.send(Reply::Refresh(Err(anyhow::anyhow!(
                "Audio devices changed."
            ))))
            .unwrap();
            assert_eq!(state.stop_for_exit(&ctx), Some(true));
            assert!(state.apps.error.is_some());
            assert_eq!(state.apps.saved, saved);
            assert!(state.take_recovery_notice(true).is_none());
        }
    }

    #[test]
    fn an_interrupted_save_survives_background_polling_until_acknowledged() {
        let ctx = Context::default();
        let mut state = State::default();
        drop(state.simulate_pending_app_output());
        state.poll(&ctx, false);
        assert_eq!(state.take_recovery_notice(true), Some(APP_OUTPUT_MESSAGE));
        assert!(state.take_recovery_notice(true).is_none());
        assert!(!state.apps.saved && !state.writing());
        assert_eq!(state.stop_for_exit(&ctx), Some(false));
        state.cancel_exit();
        assert_eq!(state.exit_messages().next(), Some(APP_OUTPUT_MESSAGE));
        let escape = Event::Key {
            key: eframe::egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for events in [vec![], vec![], vec![escape]] {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    state.recovery_dialog(ui.ctx());
                },
            );
        }
        assert_eq!(state.stop_for_exit(&ctx), Some(true));
    }

    #[test]
    fn an_output_save_failure_never_masks_an_unrestored_system_default() {
        let ctx = Context::default();
        let mut state = State::default();
        let fail = state.simulate_pending_app_output();
        fail();
        state.finish(Err(system::RestoreError::OUTPUT.into()));
        assert_eq!(state.stop_for_exit(&ctx), Some(false));
        assert_eq!(
            state.exit_messages().collect::<Vec<_>>(),
            [RECOVERY_MESSAGE, APP_OUTPUT_MESSAGE]
        );
    }
}
