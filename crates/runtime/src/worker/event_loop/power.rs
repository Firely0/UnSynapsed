//! Drain the desktop listener before acting on a wake. A suspend and resume
//! can both arrive during one request, so a generation change matters even
//! when the desktop is already awake again.
use super::*;

#[cfg_attr(not(any(windows, target_os = "macos")), derive(Default))]
pub(super) struct Power {
    #[cfg(windows)]
    shutdown: Arc<unsynapsed_base::power_events::windows::Participant>,
    #[cfg(any(windows, target_os = "macos"))]
    listener: power_events::Listener,
    #[cfg(any(windows, target_os = "macos"))]
    capabilities: unsynapsed_base::power_events::Capabilities,
    #[cfg(any(windows, target_os = "macos"))]
    lighting: (bool, u64),
    // Linux uses the lighting inhibitor for sleep. It does not advance
    // the desktop generation used for sensitivity and camera requests.
    pub(super) desktop: (bool, u64),
    pub(super) blocked: bool,
}

impl Power {
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn listen(tx: Sender<Message>, replies: &Replies) -> Self {
        let listener = power_events::Listener::start(Wake::new(move || {
            let _ = tx.send(Message::Wake);
        }));
        #[cfg(windows)]
        let shutdown = listener.shutdown_worker();
        let capabilities = listener.capabilities();
        replies.send(Reply::DesktopPowerCapabilities(capabilities));
        Self {
            #[cfg(windows)]
            shutdown,
            listener,
            capabilities,
            lighting: (false, 0),
            desktop: (false, 0),
            blocked: false,
        }
    }

    pub(super) fn latest(&self) -> (bool, u64) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let p = self.listener.drain();
            (p.sleeping || p.shutting_down, p.generation)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            (self.blocked, 0)
        }
    }

    /// Device reads can legitimately exceed the press deadline. Revoke only
    /// when sleep or shutdown interrupted the operation after preflight.
    pub(super) fn shortcut_guard(&self, _job: &Job) -> impl Fn(ShortcutPress) -> bool + use<> {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let listener = self.listener.clone();
            // A dial admitted during preparation can still adjust independent
            // outputs. Only continue in the state checked at preflight.
            let dial = matches!(_job, Job::GlobalBrightness(..));
            let accepted = self.desktop;
            move |press: ShortcutPress| {
                let now = listener.drain();
                !now.shutting_down
                    && (now.sleeping, now.generation)
                        == if dial {
                            accepted
                        } else {
                            (false, press.generation)
                        }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let dial = matches!(_job, Job::GlobalBrightness(..)).then(PressTime::now);
            move |press: ShortcutPress| {
                let now = PressTime::now();
                match dial {
                    Some(start) => !press.at.burst_interrupted(start, now),
                    None => !press.at.interrupted(now),
                }
            }
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            |_| true
        }
    }
}

impl EventLoop<'_> {
    #[cfg(any(windows, target_os = "macos"))]
    fn desktop_power(&mut self) -> bool {
        let state = &mut self.state;
        let send = |r| self.replies.send(r);
        let pending = self.power.listener.drain();
        let power_events::Pending {
            sleeping,
            shutting_down,
            generation,
            capabilities: caps,
            ..
        } = pending;
        let blocked = sleeping || shutting_down;
        let power = (blocked, generation);
        if power != self.power.desktop {
            if !lighting_power::keeps_reading(self.power.desktop, power) {
                send(Reply::DockSleep(None));
            }
            self.power.desktop = power;
            state.live.invalidate();
            state.extra.pause_snap_tap(blocked, &send);
            // A pre-suspend read cannot authorize a post-resume lease.
            let mut watch = self
                .watched_gaming
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for (_, sample) in watch.values_mut() {
                *sample = None;
            }
            drop(watch);
            #[cfg(windows)]
            self.input_modes
                .set_hybrid_power_blocked(blocked, generation);
            send(Reply::InputPower {
                blocked,
                generation,
            });
        }
        if caps != self.power.capabilities {
            self.power.capabilities = caps;
            send(Reply::DesktopPowerCapabilities(caps));
        }
        #[cfg(windows)]
        if shutting_down && !state.session_ended {
            let claim = self.power.shutdown.take();
            let result = state.end_session_lighting(
                claim.as_ref().map_or_else(Instant::now, |c| c.deadline),
                sleeping || self.pairing.is_some(),
                &send,
            );
            drop(claim);
            if let Err(e) = result {
                send(Reply::Error(format!("{e:#}")));
            }
        }
        if self.pairing.is_none() && !(cfg!(windows) && shutting_down) {
            let transition = power != self.power.lighting;
            self.power.lighting = power;
            state.apply_desktop_lighting(pending, transition, &send);
        }
        blocked
    }

    pub(super) fn after_wait(
        &mut self,
        received: &Result<Message, RecvTimeoutError>,
        blocked: &AtomicBool,
    ) {
        self.state.manage_lighting(!blocked.load(Ordering::Acquire));
        if scenes::device_lighting_pending().is_some() {
            self.state.reconcile_device_lighting();
        }
        #[cfg(any(windows, target_os = "macos"))]
        let power_blocked = self.desktop_power();
        let state = &mut self.state;
        let send = |r| self.replies.send(r);
        #[cfg(target_os = "linux")]
        if let Some(Err(e)) = state
            .managed_lighting(|s| s.linux_power(self.pairing.is_some(), PowerCheck::Running, &send))
        {
            send(Reply::Error(format!("{e:#}")));
        }
        #[cfg(target_os = "linux")]
        let power_blocked = state.adaptive.power_preparing();
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        let power_blocked = false;
        self.power.blocked = power_blocked;
        state.panels.fire_power(
            power_blocked || self.pairing.is_some(),
            self.power.desktop.1,
        );
        if power_blocked || self.pairing.is_some() {
            state.games.reactive = None;
        }
        // A sleep/wake pair ends the manual headset session even
        // when both events arrived during the same worker request.
        if (self.pairing.is_none() || power_blocked)
            && state.panels.has_headset()
            && let Some(Err(e)) = state
                .managed_lighting(|s| s.panels.headset_power(power_blocked, self.power.desktop.1))
        {
            send(Reply::Error(format!("{e:#}")));
        }
        // Never poll ahead of a queued stop. A sleep/wake pair
        // invalidates the old arrival's approval even if the final
        // desktop state is already awake.
        if state.blade.is_some() {
            if self.pairing.is_some() || power_blocked {
                state.stop_indicators(&send);
            } else if matches!(received, Err(RecvTimeoutError::Timeout) | Ok(Message::Wake)) {
                state.poll_indicators(&|| self.power.latest(), &send);
            }
        }
        #[cfg(windows)]
        self.inbox
            .cancel_on_stop(received, power_blocked, &|id, reply| {
                self.replies.finish(id, reply)
            });
        if !state.map_lights.is_empty()
            && self.pairing.is_none()
            && !power_blocked
            && matches!(received, Ok(Message::Wake) | Err(RecvTimeoutError::Timeout))
        {
            state.update_maps(false, &send);
        }
    }
}
