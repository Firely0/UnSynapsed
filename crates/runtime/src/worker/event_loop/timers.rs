//! A wake can service local input without starting a device batch. Keep the
//! frame deadlines chosen before the wait, even if an intervening game update
//! changes the players. The next wait will reconsider their quiet times.
use super::*;

pub(super) struct Timers {
    pub(super) tick: Instant,
    pub(super) sdk_poll: Instant,
    pub(super) focus_check: Instant,
    frame_floor: Instant,
    colors_floor: Instant,
}

impl Timers {
    pub(super) fn new() -> Self {
        Self {
            tick: Instant::now() + TICK,
            frame_floor: Instant::now(),
            colors_floor: Instant::now(),
            sdk_poll: Instant::now(),
            focus_check: Instant::now(),
        }
    }
}

pub(super) struct Plan {
    pub(super) wake_at: Instant,
    pub(super) batch_at: Instant,
    pub(super) colors: Instant,
    frame: Instant,
    pub(super) watching: bool,
    pub(super) lighting_revoked: Arc<AtomicBool>,
}

impl EventLoop<'_> {
    pub(super) fn prepare_wait(&mut self) -> Plan {
        let state = &mut self.state;
        let pairing = &self.pairing;
        let send = |r| self.replies.send(r);
        if scenes::device_lighting_pending().is_some() {
            state.reconcile_device_lighting();
        }
        state.tick_controllers(pairing.is_some(), &send);
        if self.reviewed.as_ref().is_some_and(|(r, _)| r.expired()) {
            self.reviewed = None;
        }
        let button_wake = self.updates.refresh(state, pairing.is_some(), &send);
        if state.held_map.as_ref().is_some_and(|m| !m.pressed()) {
            state.end_keymap(&send);
        }
        if self.clutch.as_ref().is_some_and(|held| !held.pressed())
            && let Some(held) = self.clutch.take()
        {
            send(mouse_input::release_clutch(held));
        }
        // A player may change between ticks. Reconsider the capture
        // deadline without shortening the last transfer's quiet time.
        let (frame, colors) = state.live.frame_deadlines(
            self.timers.frame_floor,
            &state.panels,
            self.timers.colors_floor,
        );
        let animate_mouse = pairing.is_none() && !state.retrying_mouse() && state.live.animated();
        let animate_panels = pairing.is_none() && state.panels.animated();
        if pairing.is_none()
            && state.extra.turns_pending()
            && Instant::now() >= self.timers.focus_check
        {
            state.extra.focus_turns(&state.radios, &send);
            self.timers.focus_check = Instant::now() + Duration::from_millis(180);
        }
        let focus =
            (pairing.is_none() && state.extra.turns_pending()).then_some(self.timers.focus_check);
        let input = if self.clutch.is_some() || state.held_map.is_some() {
            Some(Instant::now() + Duration::from_millis(10))
        } else if self.side_keys.is_some() {
            Some(Instant::now() + Duration::from_millis(60))
        } else {
            None
        };
        let batch_at = if let Some(active) = pairing {
            active.poll
        } else {
            schedule::earliest(
                self.timers.tick,
                [
                    animate_mouse.then_some(frame),
                    animate_panels.then_some(colors),
                    state.emote.deadline(),
                    state.shows.deadline(),
                ],
            )
        };
        let lighting_revoked = state.lighting_revoked.clone();
        let keys = if pairing.is_none() && !lighting_revoked.load(Ordering::Acquire) {
            state.panels.sample_keys()
        } else {
            None
        };
        let haptics = state.freyja.deadline();
        let pulse = state.controller_pulse.deadline();
        // Merely enabling the listener doesn't start any USB polling.
        let watching = pairing.is_none()
            && !state.lighting_disabled
            && self.events.get().is_some_and(|s| {
                s.listening() || state.games.active() || state.games.reactive.is_some()
            });
        let wake_at = schedule::earliest(
            batch_at,
            [
                focus,
                input,
                button_wake,
                keys,
                haptics,
                pulse,
                watching.then_some(self.timers.sdk_poll),
                state.blade.as_ref().map(|watch| watch.next),
            ],
        );
        Plan {
            wake_at,
            batch_at,
            frame,
            colors,
            watching,
            lighting_revoked,
        }
    }

    pub(super) fn poll_game(&mut self, plan: &Plan) {
        let state = &mut self.state;
        let send = |r| self.replies.send(r);
        if plan.watching
            && !state.lighting_disabled
            && Instant::now() >= self.timers.sdk_poll
            && let Some(feed) = self.events.get()
        {
            if let Some(Err(e)) =
                state.managed_lighting(|s| s.game_lights(feed, &plan.lighting_revoked))
            {
                send(Reply::Error(format!("Could not resume lighting. {e:#}")));
            }
            self.timers.sdk_poll =
                Instant::now() + Duration::from_millis(if state.games.active() { 80 } else { 250 });
        }
    }

    pub(super) fn run_batch(&mut self, plan: &Plan) {
        let state = &mut self.state;
        let send = |r| self.replies.send(r);
        if let Some(active) = self.pairing.as_mut() {
            let was_reviewing = active.session.found().is_some();
            let mut status = None;
            let result = match active.session.poll_before_bind(|slots| {
                state.release_receiver(
                    active.arrival,
                    slots,
                    None,
                    &self.input_modes,
                    &plan.lighting_revoked,
                    &send,
                )
            }) {
                Ok(None) => {
                    if !was_reviewing && let Some(ids) = active.session.found() {
                        send(Reply::Found(active.id, ids.to_vec()));
                    }
                    active.poll = Instant::now() + PAIR_POLL;
                    return;
                }
                Ok(Some(pid)) => Ok(pid),
                Err(e) => Err(device_error(e, &mut status)),
            };
            self.replies
                .deliver(Some(active.id), Reply::Paired(result), status, None);
            self.pairing = None;
            return;
        }
        let now = Instant::now();
        state
            .shows
            .tick(now, &state.arrivals, |e| send(Reply::Error(e)));
        if state.emote.deadline().is_some_and(|due| now >= due)
            && let Some(Err(e)) = state.managed_lighting(|s| s.emote.tick(now))
        {
            send(Reply::Emote(Err(format!(
                "Microphone display stopped. {e:#}"
            ))));
        }
        if now >= self.timers.tick
            && let Some(Err(e)) = state.managed_lighting(|s| s.adaptive.tick(&mut s.panels))
        {
            send(Reply::Error(format!("{e:#}")));
        }
        let mut batch = scenes::AmbientBatch::default();
        if now >= plan.colors || !state.panels.animated() {
            self.timers.colors_floor = state.tick_panel_frame(&mut batch, &send);
        }
        if !state.retrying_mouse() && (now >= plan.frame || !state.live.animated()) {
            self.timers.frame_floor =
                state.tick_mouse_frame(&mut batch, now, &mut self.timers.tick, &send);
        }
        if Instant::now() < self.timers.tick {
            return;
        }
        self.input_modes.tick();
        if let Some(scan) = state.background_scan(|| self.inbox.waiting(), &send) {
            send(Reply::Products(scan.map_err(|e| e.to_string()), false));
        }
        self.input_modes
            .forget_replaced_hybrid(|pid| state.arrival(pid));
        if self.inbox.has_queued() {
            self.timers.tick = Instant::now() + TICK;
            return;
        }
        state.tick_power(&send);
        state.extra.tick(
            &hybrid_automatic_scope(&state.arrivals, &state.radios, &self.input_modes),
            &send,
        );
        state.refresh_gaming(self.power.blocked, &self.watched_gaming, &send);
        self.replies.publish_hybrid(&state.extra);
        state.poll_mouse(&self.monitor_dpi, &send);
        state.managed_lighting(|s| {
            dedicated_lighting(
                &mut s.lighting,
                s.link.as_mut(),
                &mut s.live,
                &mut s.games,
                None,
                &send,
            );
        });
        #[cfg(target_os = "linux")]
        crate::activity::release_unused();
        // Device I/O may have taken longer than a tick.
        // Never launch another timer batch to catch up.
        self.timers.tick = Instant::now() + TICK;
    }
}
