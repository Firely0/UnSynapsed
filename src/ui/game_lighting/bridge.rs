//! One temporary pairing dialog owned by the visible desktop. Neither
//! game titles nor saved preferences can grant a companion access.
use super::*;
use crate::chroma::partner::{End, Offer, Session, Stage, Status};
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
mod tests;

const TITLE: &str = "Local lighting bridge";
const TRUST: &str =
    "Pair a trusted app on this computer. Local apps and approved websites can supply colors.";
const OWNER: &str = "Use one RGB controller per light. Hiding this window stops sharing.";
const CODE: &str = "Enter the eight digits shown in your lighting app.";
const CONTROL: &str = "The app reports exclusive control and support for restoring the lights.";
const MAP: &str = "Choose a Chroma Link channel for each zone you want to share.";
const SHARE: &str = "Share for 2 hours";
const APPROVAL: &str = "Confirm the same channels in your lighting app.";
const WAIT: &str = "Waiting for Chroma Link colors.";
const STOP: &str = "Stop lighting bridge";
const OK: &str = "The app confirmed restoration.";
const REJECT: &str = "Check the app and its support for restoring the lights.";
const WRONG: &str = "Pairing code did not match. Start again.";
const EXPIRED: &str = "Session expired. Pair again.";
const CONFLICT: &str = "The app reported a lighting conflict. Check the lights.";
const UNKNOWN: &str = "Restoration unconfirmed. Check the lights in your app.";

#[derive(Default)]
pub(super) struct Panel {
    session: Option<Session>,
    draft: Draft,
    ended: Option<(End, bool)>,
}

struct Draft {
    code: Zeroizing<String>,
    channels: [u8; 5],
}

enum Action {
    Stop,
    Verify,
    Approve,
    Pause,
    Resume,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            // Leave room for an invalid ninth digit, including pastes.
            code: Zeroizing::new(String::with_capacity(9 * 4)),
            channels: [0; 5],
        }
    }
}

impl App {
    pub(in crate::ui) fn bridge_busy(&self) -> bool {
        // Keep Exit pending until we have consumed the final receipt.
        self.game_lights.bridge.session.is_some()
    }

    pub(in crate::ui) fn stop_bridge(&mut self) {
        let bridge = &mut self.game_lights.bridge;
        bridge.draft.code.zeroize();
        if let Some(s) = &bridge.session {
            s.stop();
        }
    }

    pub(super) fn bridge_streaming(&self) -> bool {
        self.game_lights.bridge.session.as_ref().is_some_and(|s| {
            self.room_feed().is_some_and(|feed| s.follows(feed)) && s.status().stage.enabled()
        })
    }

    fn bridge_visible(&self, ctx: &Context) -> bool {
        !self.stopped
            && !self.closing
            && !self.exit_after_io
            && !matches!(self.devices.lighting_request, Some((_, false)))
            && ctx.input(|i| {
                i.viewport().visible() != Some(false)
                    && i.viewport().minimized != Some(true)
                    && !i.viewport().close_requested()
            })
    }

    /// True once if the desktop needs to report a recovery problem.
    pub(in crate::ui) fn poll_bridge(&mut self, ctx: &Context, enabled: bool) -> bool {
        let Some(session) = &self.game_lights.bridge.session else {
            return false;
        };
        let active = enabled
            && self.bridge_visible(ctx)
            && self.room_feed().is_some_and(|feed| session.follows(feed));
        let status = session.update(active);
        if let Stage::Ended(reason) = status.stage {
            self.game_lights.bridge = Panel {
                ended: Some((reason, status.restored)),
                ..Default::default()
            };
            if self.desk.message.is_none() {
                match reason {
                    End::Unconfirmed => self.info(UNKNOWN),
                    End::Conflict => self.info(CONFLICT),
                    _ => {}
                }
            }
            return matches!(reason, End::Unconfirmed | End::Conflict);
        }
        ctx.request_repaint_after(Duration::from_millis(120));
        false
    }

    pub(in crate::ui) fn bridge_card(&mut self, ui: &mut Ui) {
        self.bridge_options(ui, Session::start);
    }

    fn bridge_options(&mut self, ui: &mut Ui, start: impl FnOnce(&Feed) -> Option<Session>) {
        let feed = self.room_feed().cloned();
        let ready = self.page == Screen::LightingSettings
            && self.bridge_visible(ui.ctx())
            && self.devices.lighting_request.is_none()
            && self.pending.is_none()
            && !self.writes.in_progress()
            && ui.input(|i| i.focused && i.viewport().focused != Some(false));
        let panel = &mut self.game_lights.bridge;
        if feed.is_none() && panel.session.is_none() && panel.ended.is_none() {
            return;
        }
        compact_card(ui, |ui| {
            heading(ui, tr(TITLE));
            FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show(ui);
            if let Some(s) = &panel.session {
                let status = s.status();
                match panel.draft.show(ui, &status, ready) {
                    Some(Action::Stop) => {
                        panel.draft.code.zeroize();
                        s.stop();
                    }
                    Some(Action::Verify) => {
                        s.verify(&panel.draft.code);
                        panel.draft.code.zeroize();
                    }
                    Some(Action::Approve) => {
                        if let Some(offer) = &status.offer {
                            s.approve(&panel.draft.channels[..offer.zones.len()]);
                        }
                    }
                    Some(Action::Pause) => s.pause(),
                    Some(Action::Resume) => s.resume(),
                    None => {}
                }
                return;
            }
            if let Some((reason, restored)) = panel.ended {
                show_end(ui, reason, restored);
                if command(ui, tr("Close")).clicked() {
                    panel.ended = None;
                }
                return;
            }
            caption(ui, tr(TRUST));
            caption(ui, tr(OWNER));
            if let Some(feed) = &feed
                && primary(ui, tr("Pair"), ready && feed.listening())
            {
                panel.session = start(feed);
                if panel.session.is_none() {
                    panel.ended = Some((End::Unavailable, false));
                }
            }
        });
    }
}

fn show_end(ui: &mut Ui, reason: End, restored: bool) {
    match reason {
        End::Stopped => caption(ui, trf!("{0} stopped.", tr(TITLE))),
        End::Desktop => caption(ui, tr("Could not verify an unlocked desktop session.")),
        End::Unavailable => caption(ui, trf!("{0} is unavailable", tr(TITLE))),
        End::Rejected => caption(ui, tr(REJECT)),
        End::Code => caption(ui, tr(WRONG)),
        End::Expired => caption(ui, tr(EXPIRED)),
        End::Disconnected => caption(ui, tr("Disconnected")),
        End::Conflict => caption(ui, tr(CONFLICT)),
        End::Unconfirmed => caption(ui, tr(UNKNOWN)),
    }
    if restored && !matches!(reason, End::Conflict | End::Unconfirmed) {
        caption(ui, tr(OK));
    }
}

impl Draft {
    fn entry(&mut self, ui: &mut Ui) -> Id {
        let mut text = TextEdit::singleline(&mut *self.code)
            .id_salt("lighting-bridge-code")
            .password(true)
            .char_limit(9)
            .desired_width(135.)
            .show(ui);
        text.state.clear_undoer();
        text.state.store(ui.ctx(), text.response.id);
        text.response.id
    }

    fn mapping(&mut self, ui: &mut Ui, offer: &Offer, editable: bool) {
        for (i, zone) in offer.zones.iter().enumerate() {
            ui.push_id(("bridge-zone", i), |ui| {
                ui.add(Label::new(zone).wrap());
                ui.add_enabled_ui(editable, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.channels[i], 0, tr("Off"));
                        for channel in 1..=5 {
                            ui.selectable_value(
                                &mut self.channels[i],
                                channel,
                                channel.to_string(),
                            );
                        }
                    });
                });
            });
        }
    }

    fn show(&mut self, ui: &mut Ui, status: &Status, ready: bool) -> Option<Action> {
        use Stage::*;
        let stage = status.stage;
        if let Ended(why) = stage {
            show_end(ui, why, status.restored);
            return None;
        }
        if stage == Stopping {
            caption(ui, tr("Stopping…"));
            return None;
        }
        let mut choice = None;
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr(STOP)).clicked() {
                choice = Some(Action::Stop);
            }
            caption(
                ui,
                trf!("Time remaining · {0} s", status.remaining.as_secs()),
            );
        });
        if status.restored {
            caption(ui, tr(OK));
        }
        if let Some(offer) = &status.offer {
            ui.add(Label::new(RichText::new(&offer.bridge).strong()).wrap());
            caption(ui, trf!("Up to {0} fps", offer.rate));
            caption(ui, tr(CONTROL));
        }
        match stage {
            Opening => caption(ui, tr("Connecting…")),
            Connecting(port) => {
                caption(ui, trf!("Enter port {0} in your lighting app.", port));
                caption(ui, tr(TRUST));
            }
            Code => {
                caption(ui, tr(CODE));
                self.entry(ui);
                let valid = self.code.len() == 8 && self.code.bytes().all(|b| b.is_ascii_digit());
                if primary(ui, tr("Confirm"), ready && valid) {
                    choice = Some(Action::Verify);
                }
            }
            Review => {
                if let Some(offer) = &status.offer {
                    caption(ui, tr(OWNER));
                    caption(ui, tr(MAP));
                    self.mapping(ui, offer, ready);
                    let map = &self.channels[..offer.zones.len()];
                    if primary(ui, tr(SHARE), ready && offer.accepts(map)) {
                        choice = Some(Action::Approve);
                    }
                }
            }
            Approval => caption(ui, tr(APPROVAL)),
            Ready | Active => {
                caption(
                    ui,
                    if stage == Ready {
                        tr(WAIT)
                    } else {
                        tr("Running")
                    },
                );
                if command(ui, tr("Pause")).clicked() {
                    choice = Some(Action::Pause);
                }
            }
            Paused => {
                caption(ui, tr("Paused"));
                if primary(ui, tr("Continue"), ready) {
                    choice = Some(Action::Resume);
                }
            }
            Pausing | Restoring => caption(ui, tr("Stopping lighting…")),
            Stopping | Ended(_) => {}
        }
        if !matches!(stage, Code | Review)
            && let Some(offer) = &status.offer
        {
            self.mapping(ui, offer, false);
        }
        choice
    }
}
