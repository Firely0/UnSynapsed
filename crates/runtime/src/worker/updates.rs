//! Publish changes in background sessions without waking the UI on every frame.
//! These are unsolicited updates. Replies to explicit requests always go through
//! the worker's completion path, even when the values have not changed.
use super::{GamingWatch, Output, Reply, Session, sample_gaming};
use crate::catalog::{scenes, system, units::Unit, vent};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

impl Session {
    pub(super) fn tick_controllers(&mut self, pairing: bool, send: &impl Fn(Reply)) {
        // This observer reads USB inventory only. Keep processing
        // other requests while the controller leaves its PC route.
        if let Some(watch) = &mut self.xbox_return
            && let Some(result) = watch.tick()
        {
            send(Reply::XboxReturn(watch.unit(), Ok(result)));
            self.xbox_return = None;
        }
        if let Some(reply) = self.tick_controller_pulse(pairing) {
            send(reply);
        }
        let game_haptics = self.freyja.playing_game();
        if let Err(e) = self.freyja.tick(&self.usb, &self.arrivals, pairing) {
            let reason = if game_haptics {
                format!("Game haptics stopped. {e:#}")
            } else {
                format!("Audio pulses stopped. {e:#}")
            };
            send(Reply::Freyja(Err(reason)));
        }
    }

    pub(super) fn refresh_gaming(
        &mut self,
        power_blocked: bool,
        watched: &GamingWatch,
        send: &impl Fn(Reply),
    ) {
        self.extra.tick_snap_tap(&self.arrivals, &self.radios, send);
        if !power_blocked {
            sample_gaming(self, watched);
        }
    }

    // Publish related state before the worker completes the original
    // request. Only that completion carries the request ID and write status.
    pub(super) fn editor_updates(
        &mut self,
        reply: &Reply,
        inspecting: bool,
        send: &impl Fn(Reply),
    ) {
        match reply {
            Reply::Controls(pid, rows) => {
                // The OS enumerates panel modes independently of access
                // to the keyboard's or monitor stand's USB controls.
                if inspecting && system::screen::supported(*pid) && self.usb.contains(pid) {
                    let status = self.extra.screens.entry(*pid).or_default().inspect(*pid);
                    send(Reply::ScreenStatus(*pid, status.map(Box::new)));
                }
                if rows.is_ok() {
                    // A verified change can also return a complete, fresh panel.
                    self.extra.inspected(*pid, inspecting, send);
                }
            }
            Reply::SettingsRestored(unit, ..) => send(self.extra.reply(unit.pid, String::new())),
            _ => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Updates {
    next_fans: Option<Instant>,
    fans: vent::session::Active,
    cooling: system::cooling::session::Active,
    screens: Vec<u16>,
    power: system::follow::Active,
    adaptive: scenes::adaptive::Status,
    reset: BTreeSet<(u16, Unit)>,
    classic: BTreeMap<Unit, scenes::classic::Ready>,
    tokens: BTreeMap<Output, u64>,
}

fn changed<T: Clone + PartialEq>(
    previous: &mut T,
    current: T,
    reply: fn(T) -> Reply,
    send: &impl Fn(Reply),
) {
    if *previous != current {
        previous.clone_from(&current);
        send(reply(current));
    }
}

impl Updates {
    pub(super) fn refresh(
        &mut self,
        state: &mut Session,
        pairing: bool,
        send: &impl Fn(Reply),
    ) -> Option<Instant> {
        // Throttle this work during animations without starting an idle timer.
        if self.next_fans.is_none_or(|next| Instant::now() >= next) {
            changed(
                &mut self.fans,
                state.extra.tick_fans(send),
                Reply::Fans,
                send,
            );
            changed(
                &mut self.cooling,
                state.tick_cooling(send),
                Reply::Cooling,
                send,
            );
            self.next_fans = Some(Instant::now() + Duration::from_millis(200));
        }
        changed(
            &mut self.screens,
            state.shows.status(),
            Reply::OledStatus,
            send,
        );
        changed(
            &mut self.power,
            state.extra.power_status(),
            Reply::PowerRules,
            send,
        );
        self.lighting_rules(state, send);

        // Sampling a button can replace a player. Publish its new token in
        // this same pass so the editor never observes the previous owner.
        let wake = if state.buttons.is_empty() {
            None
        } else {
            state
                .managed_lighting(|s| s.sample_buttons(!pairing, send))
                .flatten()
        };
        changed(
            &mut self.tokens,
            state.scene_tokens(),
            Reply::SceneTokens,
            send,
        );
        wake
    }

    fn lighting_rules(&mut self, state: &Session, send: &impl Fn(Reply)) {
        let adaptive = state.adaptive.status();
        if self.adaptive != adaptive
            || self.reset != state.reset_lighting
            || self.classic != state.games.classic
        {
            self.adaptive.clone_from(&adaptive);
            self.reset.clone_from(&state.reset_lighting);
            self.classic.clone_from(&state.games.classic);
            send(Reply::LightingRules {
                adaptive,
                reset: self.reset.clone(),
                classic: self.classic.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn repeated_samples_stay_quiet_and_removing_the_last_display_is_visible() {
        let published = RefCell::new(Vec::new());
        let send = |reply| match reply {
            Reply::OledStatus(screens) => published.borrow_mut().push(screens),
            _ => panic!("Unexpected background reply"),
        };
        let mut previous = Vec::new();
        for screens in [vec![], vec![1], vec![1], vec![1, 2], vec![], vec![]] {
            changed(&mut previous, screens, Reply::OledStatus, &send);
        }
        assert_eq!(published.into_inner(), [vec![1], vec![1, 2], vec![]]);
    }
}
