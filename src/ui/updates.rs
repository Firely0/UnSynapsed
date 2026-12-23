use super::*;
use crate::update::{self, Offer, Staged};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

enum Event {
    Checked(Option<Offer>),
    Progress(u64),
    Ready(Staged),
    Failed(String),
}

#[derive(Default)]
pub(super) struct State {
    pub(super) install: Option<Sender<Staged>>,
    incoming: Option<Receiver<Event>>,
    offer: Option<Offer>,
    received: u64,
    status: String,
}

impl State {
    pub(super) fn modal(&self) -> bool {
        self.offer.is_some()
    }

    fn run(
        &mut self,
        ctx: &Context,
        task: impl FnOnce(&Sender<Event>) -> anyhow::Result<Event> + Send + 'static,
    ) {
        self.status.clear();
        self.received = 0;
        let (send, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let worker = std::thread::Builder::new()
            .name("release".into())
            .spawn(move || {
                let event = task(&send).unwrap_or_else(|e| Event::Failed(e.to_string()));
                let _ = send.send(event);
                ctx.request_repaint();
            });
        if worker.is_ok() {
            self.incoming = Some(rx);
        } else {
            self.cancel();
            self.status = "Could not start the update task.".into();
        }
    }

    pub(super) fn cancel(&mut self) {
        self.incoming = None;
        self.offer = None;
        self.status.clear();
    }

    fn poll(&mut self) -> Option<Staged> {
        let rx = self.incoming.as_ref()?;
        let event = loop {
            match rx.try_recv() {
                Ok(Event::Progress(done)) => self.received = done,
                Ok(event) => break event,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    break Event::Failed("Update interrupted.".into());
                }
            }
        };
        self.cancel();
        match event {
            Event::Checked(Some(offer)) => self.offer = Some(offer),
            Event::Checked(None) => self.status = "UnSynapsed is up to date.".into(),
            Event::Ready(staged) => return Some(staged),
            Event::Failed(reason) => self.status = reason,
            Event::Progress(_) => unreachable!(),
        }
        None
    }

    pub(super) fn card(&mut self, left: &mut Ui) -> Option<&'static str> {
        let mut open = None;
        card(left, |ui| {
            heading(ui, tr("Updates"));
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("UnSynapsed {}", update::CURRENT));
                ui.add_space(8.);
                let busy = self.incoming.is_some();
                if primary(ui, tr("Check for updates"), update::enabled() && !busy) {
                    self.run(ui.ctx(), |_| update::check().map(Event::Checked));
                }
                if let Some(url) = update::repository_url()
                    && command(ui, tr("View repository"))
                        .on_hover_text(url)
                        .clicked()
                {
                    open = Some(url);
                }
                if busy && !self.modal() {
                    ui.spinner();
                    caption(ui, tr("Checking GitHub…"));
                }
            });
            if !self.status.is_empty() {
                caption(ui, notice(&self.status));
            }
        });
        open
    }
}

impl App {
    fn restart_blocker(&self) -> Option<&'static str> {
        if self.dirty() || self.recorder.is_some() {
            Some("Save or discard your macro changes before installing.")
        } else if self.studio_dirty() {
            Some("Save or discard your lighting changes before installing.")
        } else if self.wifi.controlling_room() {
            Some("Stop Wi-Fi light overrides before installing.")
        } else if self.wifi.hue.streaming() {
            Some("Stop Hue Entertainment before installing.")
        } else if self.editor.loading
            || self.import_modal()
            || self.confirmation.is_some()
            || self.pending.is_some()
            || self.edits_pending()
            || self.studio_writing()
            || self.pair.busy()
            || self.wifi.busy()
            || self.closing
        {
            Some("Wait for the current operation to finish before installing.")
        } else {
            None
        }
    }

    pub(super) fn poll_update(&mut self, ctx: &Context) {
        if self.page != Screen::Settings || self.closing {
            if self.updates.incoming.is_some() || self.updates.modal() {
                self.updates.cancel();
            }
            return;
        }
        if let Some(staged) = self.updates.poll() {
            if let Some(reason) = self.restart_blocker() {
                self.updates.status = reason.into();
            } else if self
                .updates
                .install
                .as_ref()
                .is_some_and(|tx| tx.send(staged).is_ok())
            {
                self.request_exit(ctx);
            } else {
                self.updates.status = "Could not schedule a restart.".into();
            }
        }
    }

    pub(super) fn update_dialog(&mut self, ctx: &Context) {
        let Some(offer) = &self.updates.offer else {
            return;
        };
        let downloading = self.updates.incoming.is_some();
        let blocker = self.restart_blocker();
        let mut yes = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("install-release")).show(ctx, |ui| {
            ui.set_width(410.);
            if downloading {
                heading(ui, tr("Downloading update"));
                let fraction = self.updates.received as f32 / offer.size as f32;
                ui.add(ProgressBar::new(fraction).show_percentage().fill(GREEN));
                caption(
                    ui,
                    tr("UnSynapsed will restart after verifying the download."),
                );
                cancel = command(ui, tr("Cancel")).clicked();
                ctx.request_repaint_after(Duration::from_millis(100));
            } else {
                heading(ui, tr("Update available"));
                ui.label(trf!(
                    "Download and install UnSynapsed {0} now?",
                    offer.version
                ));
                caption(
                    ui,
                    trf!(
                        "Installed version {0}  ·  {1} MB download",
                        update::CURRENT,
                        format_args!("{:.1}", offer.size as f64 / 1_000_000.)
                    ),
                );
                ui.add_space(6.);
                ui.label(tr(
                    "UnSynapsed will restart. Unsaved device edits will be lost.",
                ));
                if let Some(reason) = blocker {
                    caption(ui, notice(reason));
                }
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    cancel = command(ui, tr("Not now")).clicked();
                    yes = primary(ui, tr("Yes, install and restart"), blocker.is_none());
                });
            }
        });
        if cancel || modal.should_close() {
            self.updates.cancel();
        } else if yes {
            let offer = offer.clone();
            self.updates.run(ctx, move |send| {
                offer
                    .download(|n| {
                        send.send(Event::Progress(n))
                            .map_err(|_| anyhow::anyhow!("Canceled"))
                    })
                    .map(Event::Ready)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn restart_waits_for_pairing_and_queued_device_edits() {
        let mut app = App::workspace(&Context::default());
        assert!(app.restart_blocker().is_none());
        app.pair.open_for_connected(&[]);
        assert!(app.restart_blocker().is_some());
        app.pair = Default::default();
        assert!(app.restart_blocker().is_none());

        app.online = true;
        app.snap.slot = 1;
        app.show_device_settings();
        let before = app.p.clone();
        app.p.options.dim = !before.options.dim;
        app.queue_edit(Section::Lights, before);
        assert!(app.pending.is_none() && app.writes.in_progress());
        assert!(app.restart_blocker().is_some());
    }

    #[test]
    fn repository_click_targets_the_project_even_while_checking_for_updates() {
        for (width, busy) in [(395., false), (395., true), (690., false), (690., true)] {
            let ctx = Context::default();
            let (_tx, rx) = mpsc::channel();
            let mut updates = State {
                incoming: busy.then_some(rx),
                ..Default::default()
            };
            let mut opened = vec![];
            let mut frame = |events| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 260.)),
                        events,
                        ..Default::default()
                    },
                    |ui| opened.extend(updates.card(ui)),
                )
            };
            let pos = frame(vec![])
                .shapes
                .into_iter()
                .find_map(|shape| match shape.shape {
                    Shape::Text(t) if t.galley.text() == "View repository" => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .expect("Clickable repository link");
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }]);
            }
            assert_eq!(
                opened,
                ["https://github.com/remesis/UnSynapsed"],
                "width={width} busy={busy} pos={pos:?}"
            );
            assert_eq!(updates.incoming.is_some(), busy);
        }
    }
}
