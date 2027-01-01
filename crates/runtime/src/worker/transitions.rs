//! Opening a mouse, changing a receiver and leaving the worker all interrupt
//! ambient capture and temporary keymaps. Shutdown restores the remaining sessions.
use super::*;

impl Session {
    // Called only after validating the request and releasing held mouse
    // input. Pairing can suspend the frame loop, so release capture before
    // any potentially slow hardware cleanup.
    pub(super) fn interrupt_for(
        &mut self,
        received: &Result<Request, RecvTimeoutError>,
        power_blocked: bool,
        send: &impl Fn(Reply),
    ) {
        let job = received.as_ref().map(|request| &request.job);
        let quitting = matches!(job, Err(RecvTimeoutError::Disconnected) | Ok(Job::Quit));
        let pairing = matches!(job, Ok(Job::Pair(..) | Job::Unpair(..)));
        if !quitting && !pairing && !matches!(job, Ok(Job::Open(_))) {
            return;
        }
        self.live.interrupt_ambient(None, None);
        if quitting || pairing {
            self.panels.interrupt_all_ambient();
            if !power_blocked
                && pairing
                && let Some(Err(e)) = self.managed_lighting(|s| s.panels.stop_headset())
            {
                send(Reply::Error(format!("{e:#}")));
            }
        }
        self.end_keymap(send);
        if quitting {
            if !power_blocked {
                self.update_maps(true, send);
            }
            if let Some(Err(e)) = self.managed_lighting(Session::pause_games) {
                send(Reply::Error(format!("Could not resume lighting. {e:#}")));
            }
        }
    }

    // One failure must not strand later restorations. The original
    // connections and platform power listeners are still alive here.
    pub(super) fn shutdown(
        &mut self,
        #[cfg(target_os = "linux")] was_pairing: bool,
        input_modes: &input_mode::Modes,
        send: &impl Fn(Reply),
    ) {
        if let Some(monitor) = self.browser.take()
            && let Err(e) = monitor.stop()
        {
            eprintln!("Browser detection stopped. Check scroll settings. {e:#}");
        }
        #[cfg(windows)]
        if self.has_lighting_restorations() {
            self.revalidate_lighting_owners_on_wake();
        }
        if let Some(Err(e)) = self.managed_lighting(|s| {
            #[cfg(target_os = "linux")]
            {
                s.linux_power(was_pairing, PowerCheck::Exit, send)
            }
            #[cfg(not(target_os = "linux"))]
            {
                s.adaptive.stop(None, &mut s.panels)
            }
        }) {
            eprintln!("{e:#}");
        }
        crate::activity::stop();
        if let Some(Err(e)) = self.managed_lighting(|s| s.emote.stop()) {
            eprintln!("{e:#}");
        }
        if let Some(Err(e)) = self.managed_lighting(|s| s.panels.stop(None, None, None)) {
            eprintln!("{e:#}");
        }
        if let Err(e) = self.extra.stop_all(
            None,
            &self.lighting_revoked,
            &protected_hybrid(&self.arrivals, &self.radios, input_modes),
            send,
        ) {
            eprintln!("{e:#}");
        }
        if let Err(e) = self.restore() {
            eprintln!("{e:#}");
        }
    }
}
