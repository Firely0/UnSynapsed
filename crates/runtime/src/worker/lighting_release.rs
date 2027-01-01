//! Explicit local lighting release is different from an external ownership
//! handoff: stop our senders, restore only their verified native state, then
//! revoke permission. All operations run on the owning worker.
use super::*;
use crate::catalog::units::{self, Scope, Unit};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub enum LightingRelease {
    All,
    Device(Unit),
    Reset(u16, Unit),
}

#[derive(Default)]
struct Verified {
    safe: Vec<u16>,
    failures: Vec<String>,
}

fn check_time(deadline: Instant) -> Result<()> {
    anyhow::ensure!(Instant::now() < deadline, "Lighting recovery timed out");
    Ok(())
}

impl LightingRelease {
    pub(super) fn unit(&self) -> Option<Unit> {
        match self {
            Self::All => None,
            Self::Device(unit) | Self::Reset(_, unit) => Some(*unit),
        }
    }

    pub(super) fn affects_endpoint(&self, pid: u16, unit: Unit) -> bool {
        match self {
            Self::All => true,
            Self::Device(target) => *target == unit,
            Self::Reset(target, arrival) => *target == pid && *arrival == unit,
        }
    }

    pub(super) fn cancel_submission(&self, job: &Job, arrival: Option<Unit>) -> bool {
        if !job.writes_lighting() {
            return false;
        }
        let Some(unit) = self.unit() else { return true };
        if let Job::Scene(_, arrivals) | Job::StartupScene(_, arrivals, _) = job {
            return match self {
                Self::Reset(pid, _) => arrivals.get(pid) == Some(&unit),
                _ => arrivals.values().any(|&u| u == unit),
            };
        }
        if let Self::Reset(pid, _) = self
            && job.lighting_pid(None).is_some_and(|p| p != *pid)
        {
            return false;
        }
        arrival == Some(unit) || (arrival.is_none() && job.lighting_pid(None).is_none())
    }

    pub(super) fn cancel_request(&self, request: &Request, state: &Session) -> bool {
        if !request.job.writes_lighting() {
            return false;
        }
        let Some(unit) = self.unit() else { return true };
        if let Job::Scene(..) | Job::StartupScene(..) = &request.job {
            return self.cancel_submission(&request.job, request.arrival);
        }
        if let Self::Reset(pid, _) = self
            && request
                .job
                .lighting_pid(state.link.as_ref().map(|l| l.pid))
                .is_some_and(|p| p != *pid)
        {
            return false;
        }
        request.arrival == Some(unit)
            || request
                .job
                .lighting_pid(state.link.as_ref().map(|l| l.pid))
                .and_then(|pid| state.lighting_unit(pid))
                == Some(unit)
    }
}

impl Session {
    // Discovery includes sleeping children and devices that have never played
    // an effect. Only require a fresh identity for a real restoration or reset.
    fn has_local_lighting(&self, pid: u16) -> bool {
        self.map_owns(pid)
            || self.games.owns_pid(pid)
            || self.panels.active_pids().any(|p| p == pid)
            || self.adaptive.has_session(pid)
            || self.extra.has_power_rule(pid)
            || (pid == crate::catalog::emote::PID && self.emote.deadline().is_some())
            || (self.link.as_ref().is_some_and(|l| route(l.pid).pid == pid)
                && (self.live.has_sessions() || self.lighting.has_sessions()))
    }

    pub(super) fn replace_lighting_permission(&mut self, next: Arc<AtomicBool>) {
        // A pending enable cannot revive a worker after WM_ENDSESSION.
        #[cfg(windows)]
        if self.session_ended {
            next.store(true, Ordering::Release);
        }
        self.lighting_revoked = next;
        let enabled = !self.lighting_revoked.load(Ordering::Acquire);
        if enabled && self.lighting_disabled {
            self.reset_lighting.clear();
        }
        self.manage_lighting(enabled);
    }

    fn release_connections(&self) -> Vec<u16> {
        self.usb
            .iter()
            .chain(self.radios.keys())
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn verify_release(
        &mut self,
        action: &LightingRelease,
        deadline: Instant,
        hardware_blocked: bool,
    ) -> Result<Verified> {
        #[cfg(windows)]
        let hardware_blocked = hardware_blocked || self.session_ended;
        let expected = action.unit();
        if self.lighting_disabled && !matches!(action, LightingRelease::Reset(..)) {
            return Ok(Verified::default());
        }
        let ids = self.release_connections();
        if let Some(unit) = expected {
            anyhow::ensure!(
                !unit.bluetooth && ids.iter().any(|&pid| self.arrival(pid) == Some(unit)),
                "The device reconnected. Read the settings again."
            );
        }
        let targets: Vec<_> = ids
            .iter()
            .copied()
            // An explicit native reset remains USB-only. A global release
            // may return an active, pinned headset to Spectrum Cycling.
            .filter(|&pid| {
                self.arrival(pid).is_none_or(|unit| {
                    !unit.bluetooth
                        || (matches!(action, LightingRelease::All)
                            && self.panels.headset_playing(unit))
                })
            })
            .filter(|&pid| expected.is_none_or(|u| self.arrival(pid) == Some(u)))
            .filter(|&pid| !matches!(action, LightingRelease::Reset(target, _) if *target != pid))
            .filter(|&pid| {
                matches!(action, LightingRelease::Reset(..))
                    || (self.device_lighting_allowed(pid) && self.has_local_lighting(pid))
            })
            .collect();
        if targets.is_empty() {
            anyhow::ensure!(
                !matches!(action, LightingRelease::Reset(..)),
                "The device reconnected. Read the settings again."
            );
            return Ok(Verified::default());
        }
        // A pairing or suspend in progress forbids USB work. An idle worker
        // has nothing to restore and must not block exit on another device.
        anyhow::ensure!(
            !hardware_blocked,
            "Lighting recovery unavailable during pairing or suspend"
        );
        // An expired request must never start a late native reset, even if it
        // was queued behind a device read that outlived the confirmation dialog.
        check_time(deadline)?;
        // A cached PID is not permission to reopen a newly arrived device.
        let fresh = if unsynapsed_engine::TEST_SUPPORT {
            units::Discovery {
                bluetooth_unavailable: self.bluetooth_unavailable,
                usb: self.usb.clone(),
                arrivals: self.arrivals.clone(),
                units: self.units.clone(),
            }
        } else {
            units::discover()?
        };
        let mut failures = Vec::new();
        let mut safe = Vec::new();
        #[cfg(windows)]
        let allowed = self.scan_lighting_owners(&fresh.usb, &ids);
        for pid in targets.iter().copied() {
            check_time(deadline)?;
            let Some(unit) = self.arrival(pid) else {
                // Unverified endpoints never grant a restoration write.
                failures.push("Refresh the lighting device.".to_owned());
                continue;
            };
            if fresh.arrivals.get(&unit.pid) != Some(&unit)
                || (unit.bluetooth
                    && (!self.paired_headset(unit)
                        || !fresh.usb.contains(&pid)
                        || !self.panels.headset_playing(unit)))
            {
                failures.push("The device reconnected. Read the settings again.".to_owned());
                continue;
            }
            if !self.release_radio_current(pid, unit) {
                failures.push("Receiver pairings changed. Check the receiver again.".to_owned());
                continue;
            }
            #[cfg(windows)]
            if !allowed.contains(&pid) || !allowed.contains(&unit.pid) {
                if matches!(action, LightingRelease::Reset(..)) {
                    failures.push("Another lighting controller is active".to_owned());
                }
                // External ownership is not a failed opt-out; just drop our
                // stale receipt without writing over the current controller.
                continue;
            }
            safe.push(pid);
        }
        // Drop only unsafe affected players first. Never stop unrelated
        // ports/devices or restore a receipt from a disconnected arrival.
        let keep = ids
            .iter()
            .copied()
            .filter(|pid| !targets.contains(pid) || safe.contains(pid))
            .collect::<Vec<_>>();
        self.retain_lighting(&keep);
        Ok(Verified { safe, failures })
    }

    pub(super) fn apply_lighting_release(
        &mut self,
        action: &LightingRelease,
        deadline: Instant,
        hardware_blocked: bool,
        policy: &scenes::DeviceLighting,
    ) -> Result<()> {
        let result = scenes::with_recovery_deadline(deadline, || {
            self.release_local_lighting(action, deadline, hardware_blocked)
        });
        // Revoke only AFTER the old senders have been joined.
        // On an unsuccessful release fail closed as well.
        match action {
            LightingRelease::All => {
                self.lighting_revoked.store(true, Ordering::Release);
                self.manage_lighting(false);
            }
            LightingRelease::Device(unit) => {
                policy.revoke_after_release(*unit, deadline);
                self.reconcile_device_lighting();
            }
            LightingRelease::Reset(pid, unit) => {
                if result.is_err() {
                    self.discard_failed_reset(*pid, *unit);
                }
            }
        }
        result
    }

    pub(super) fn finish_device_lighting(&mut self, generation: u64) {
        let blocked_resets = self
            .reset_lighting
            .iter()
            .copied()
            .filter(|&(_, unit)| !scenes::device_lighting_allowed(unit))
            .collect::<Vec<_>>();
        scenes::finish_device_lighting(generation);
        for scope in blocked_resets {
            if scenes::device_lighting_allowed(scope.1) {
                self.reset_lighting.remove(&scope);
            }
        }
    }

    pub(super) fn release_local_lighting(
        &mut self,
        action: &LightingRelease,
        deadline: Instant,
        hardware_blocked: bool,
    ) -> Result<()> {
        let Verified { safe, mut failures } =
            self.verify_release(action, deadline, hardware_blocked)?;
        if !self.lighting_disabled {
            for pid in safe.iter().copied() {
                check_time(deadline)?;
                if !self.device_lighting_allowed(pid) {
                    continue;
                }
                let Some(unit) = self.arrival(pid) else {
                    continue;
                };
                let result = Scope::Device(unit).run(|| {
                    scenes::with_device_target(pid, || {
                        self.lighting_request(|s| s.release_pid(pid))
                    })
                });
                if let Err(e) = result {
                    failures.push(format!("{e:#}"));
                }
            }
        }
        if let LightingRelease::Reset(pid, unit) = action {
            let (pid, unit) = (*pid, *unit);
            self.reset_lighting.insert((pid, unit));
            anyhow::ensure!(
                safe.contains(&pid) && self.arrival(pid) == Some(unit),
                "Refresh the lighting device."
            );
            anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
            // This is an explicit, confirmed user action, not an automatic
            // effect grant. The temporary permission exists only inside this
            // exact scoped native write. No background sender uses it.
            anyhow::ensure!(
                scenes::reset_candidate(pid) && !unit.bluetooth,
                "No verified native lighting reset"
            );
            anyhow::ensure!(
                !unsynapsed_engine::TEST_SUPPORT,
                "Use a simulated lighting reset transport"
            );
            check_time(deadline)?;
            let fresh = units::discover()?;
            anyhow::ensure!(
                fresh.arrivals.get(&unit.pid) == Some(&unit),
                "The device reconnected. Read the settings again."
            );
            anyhow::ensure!(
                self.release_radio_current(pid, unit),
                "Receiver pairings changed. Check the receiver again."
            );
            #[cfg(windows)]
            {
                let ids = self.release_connections();
                let allowed = self.scan_lighting_owners(&fresh.usb, &ids);
                anyhow::ensure!(
                    allowed.contains(&pid) && allowed.contains(&unit.pid),
                    "Another lighting controller is active"
                );
            }
            check_time(deadline)?;
            Scope::Device(unit).run(|| {
                scenes::with_device_lighting(Default::default(), || {
                    scenes::with_device_target(pid, || scenes::reset_static(pid, &self.radios))
                })
            })?;
        }
        anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }

    /// WM_ENDSESSION can be the final opportunity to release a Studio
    /// stream. Use the existing exit checks but preserve opt-in shutdown
    /// darkness. Neither a new controller nor a stale receipt grants a
    /// native reset. Do not resume queued effects after the handoff.
    #[cfg(windows)]
    pub(super) fn end_session_lighting(
        &mut self,
        deadline: Instant,
        hardware_blocked: bool,
        send: &impl Fn(Reply),
    ) -> Result<()> {
        let result = scenes::with_recovery_deadline(deadline, || {
            let Verified { safe, mut failures } =
                self.verify_release(&LightingRelease::All, deadline, hardware_blocked)?;
            self.retain_lighting(&safe);
            if !safe.is_empty() {
                check_time(deadline)?;
                self.lighting_request(|s| {
                    let mut observe = |result: Result<()>| {
                        if let Err(e) = result {
                            failures.push(format!("{e:#}"));
                        }
                    };
                    // Keep the shutdown rule active until its dimmed player
                    // has returned to its native effect at zero brightness.
                    observe(s.adaptive.stop_on_shutdown(&mut s.panels));
                    for &pid in &safe {
                        check_time(deadline)?;
                        if s.device_lighting_allowed(pid)
                            && let Some(unit) = s.arrival(pid)
                        {
                            observe(Scope::Device(unit).run(|| {
                                scenes::with_device_target(pid, || {
                                    s.panels.stop(None, None, Some(pid))
                                })
                            }));
                        }
                    }
                    if let Some(pid) = s.link.as_ref().map(|l| l.pid)
                        && safe.contains(&route(pid).pid)
                        && s.dedicated_lighting_source(pid, None).is_ok()
                    {
                        check_time(deadline)?;
                        if s.lighting.needs_sleep() {
                            let dock = s.arrival(DOCK);
                            dedicated_lighting(
                                &mut s.lighting,
                                s.link.as_mut(),
                                &mut s.live,
                                &mut s.games,
                                Some((PowerEvent::Sleep, dock)),
                                send,
                            );
                        }
                        observe(s.restore_live_lighting());
                    }
                    Ok(())
                })?;
            }
            anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
            Ok(())
        });
        self.session_ended = true;
        self.lighting_revoked.store(true, Ordering::Release);
        self.manage_lighting(false);
        result
    }

    fn release_radio_current(&self, pid: u16, unit: Unit) -> bool {
        let Some(&receiver) = self.radios.get(&pid) else {
            return true;
        };
        if receiver != unit.pid {
            return false;
        }
        let Some(previous) = self.receiver_slots.get(&receiver) else {
            return false;
        };
        if unsynapsed_engine::TEST_SUPPORT {
            return false;
        }
        let (routes, slots) =
            Scope::Device(unit).run(|| crate::pairing::radio::discover_slots(&[receiver]));
        routes.get(&pid) == Some(&receiver)
            && slots
                .get(&receiver)
                .is_some_and(|current| previous.same_awake_child(current, pid))
    }

    fn discard_failed_reset(&mut self, pid: u16, unit: Unit) {
        self.reset_lighting.insert((pid, unit));
        if self.arrival(pid) == Some(unit) {
            let keep = self
                .usb
                .iter()
                .chain(self.radios.keys())
                .copied()
                .filter(|&other| other != pid)
                .collect::<Vec<_>>();
            self.retain_lighting(&keep);
        }
    }

    fn release_pid(&mut self, pid: u16) -> Result<()> {
        if self.arrival(pid).is_some_and(|u| u.bluetooth) {
            return self.panels.stop(None, None, Some(pid));
        }
        let mut failures = Vec::new();
        let mut observe = |result: Result<()>| {
            if let Err(e) = result {
                failures.push(format!("{e:#}"));
            }
        };
        // Stop automatic dimming and game overlays before the base player.
        // Each owned restoration checks current values and the original slot.
        observe(self.yield_game_pid(pid));
        observe(self.release_map(pid));
        observe(self.extra.stop_power(pid));
        observe(self.adaptive.stop(Some(pid), &mut self.panels));
        observe(self.panels.stop(None, None, Some(pid)));
        if self.link.as_ref().is_some_and(|l| route(l.pid).pid == pid) {
            self.live.interrupt_ambient(None, None);
            if let Some(l) = self.link.as_mut() {
                for target in [Target::Mouse, Target::Dock] {
                    observe(self.lighting.stop(l, target));
                    observe(self.live.stop(l, target));
                }
            }
            self.live = Default::default();
            self.lighting = Default::default();
            self.games.forget_dedicated();
            if let Some(local) = &mut self.local_profile {
                local.lighting = None;
            }
        }
        self.global.forget(pid);
        if pid == crate::catalog::emote::PID {
            observe(self.emote.stop());
        }
        anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_release_skips_bluetooth_but_reset_rejects_it() {
        let unit = Unit::paired(0x00e9, b"ble");
        let mut state = Session {
            usb: vec![unit.pid],
            arrivals: [(unit.pid, unit)].into(),
            ..Default::default()
        };
        assert!(
            state
                .release_local_lighting(&LightingRelease::All, Instant::now(), false)
                .is_ok()
        );
        let reset = LightingRelease::Reset(unit.pid, unit);
        assert!(
            state
                .release_local_lighting(&reset, Instant::now(), false)
                .is_err()
        );
    }

    #[test]
    fn idle_children_need_no_receiver_check_but_active_claims_still_do() {
        let unit = Unit::new(DOCK, b"shared", 1);
        let mut state = Session {
            usb: vec![DOCK],
            arrivals: [(DOCK, unit)].into(),
            radios: [(0x02d5, DOCK)].into(),
            ..Default::default()
        };
        let original = crate::pairing::Inventory::read(&mut crate::simulation::dock([
            2, 1, 0, 0xe8, 1, 2, 0xd5,
        ]))
        .unwrap();
        state.receiver_slots.insert(DOCK, original);
        // Test transports have no current child identity. Neither an idle
        // opt-out nor exit should try to wake the receiver.
        let deadline = Instant::now() + Duration::from_secs(10);
        state
            .release_local_lighting(&LightingRelease::All, deadline, false)
            .unwrap();
        state
            .release_local_lighting(&LightingRelease::Device(unit), deadline, false)
            .unwrap();
        let stale = Unit::new(DOCK, b"shared", 2);
        assert!(
            state
                .release_local_lighting(&LightingRelease::Device(stale), deadline, false)
                .is_err()
        );

        assert!(state.games.begin(Output::Product(0x02d5), 0x02d5, 7));
        let error = state
            .release_local_lighting(&LightingRelease::All, deadline, false)
            .unwrap_err();
        assert!(error.to_string().contains("Receiver pairings changed"));
        assert!(!state.games.owns_pid(0x02d5));

        #[cfg(windows)]
        {
            assert!(state.games.begin(Output::Product(0x02d5), 0x02d5, 8));
            let error = state
                .end_session_lighting(deadline, false, &|_| ())
                .unwrap_err();
            assert!(error.to_string().contains("Receiver pairings changed"));
            assert!(!state.games.active() && state.lighting_disabled);
        }
    }

    #[test]
    fn blocked_worker_only_acknowledges_idle_releases() {
        let unit = Unit::new(0x0f1f, b"argb", 1);
        let mut state = Session {
            usb: vec![unit.pid],
            arrivals: [(unit.pid, unit)].into(),
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        let release = LightingRelease::All;
        state
            .release_local_lighting(&release, deadline, true)
            .unwrap();
        let reset = LightingRelease::Reset(unit.pid, unit);
        assert!(
            state
                .release_local_lighting(&reset, deadline, true)
                .is_err()
        );
        assert!(state.reset_lighting.is_empty());
        assert!(state.games.begin(Output::Product(unit.pid), unit.pid, 7));
        let error = state
            .release_local_lighting(&release, deadline, true)
            .unwrap_err();
        assert!(error.to_string().contains("pairing or suspend"));
    }

    #[test]
    fn an_expired_reset_cannot_start_after_an_unrelated_slow_read() {
        let unit = Unit::new(0x0f1f, b"argb", 1);
        let mut state = Session {
            usb: vec![unit.pid],
            arrivals: [(unit.pid, unit)].into(),
            ..Default::default()
        };
        let reset = LightingRelease::Reset(unit.pid, unit);
        let error = state
            .release_local_lighting(&reset, Instant::now(), false)
            .unwrap_err();
        assert!(error.to_string().contains("timed out"));
        assert!(state.reset_lighting.is_empty());
    }

    #[test]
    fn failed_resets_wait_for_the_matching_device_handoff_to_complete() {
        let unit = Unit::new(0x0f1f, b"argb", 1);
        let peer = Unit::new(0x028d, b"keyboard", 1);
        let policy = scenes::DeviceLighting::default();
        let _guard = scenes::install_device_lighting(policy.clone());
        let mut state = Session {
            usb: vec![unit.pid, peer.pid],
            arrivals: [(unit.pid, unit), (peer.pid, peer)].into(),
            ..Default::default()
        };
        for target in [unit, peer] {
            let reset = LightingRelease::Reset(target.pid, target);
            let error = state
                .apply_lighting_release(&reset, Instant::now(), false, &policy)
                .unwrap_err();
            assert!(error.to_string().contains("timed out"));
        }
        let disabled = policy.update(&[unit.folder()].into()).unwrap();
        let enabled = policy.update(&BTreeSet::new()).unwrap();
        state.finish_device_lighting(disabled);
        assert!(state.reset_lighting.contains(&(unit.pid, unit)));
        state.finish_device_lighting(enabled);
        assert!(!state.reset_lighting.contains(&(unit.pid, unit)));
        assert!(state.reset_lighting.contains(&(peer.pid, peer)));
    }

    #[test]
    fn release_barrier_rejects_only_lighting_for_the_selected_arrival() {
        use crate::catalog::{Change, Control, Value};
        let a = Unit::new(0x00cc, b"mouse", 1);
        let b = Unit::new(0x0f1f, b"argb", 1);
        let state = Session {
            arrivals: [(a.pid, a), (b.pid, b)].into(),
            ..Default::default()
        };
        let request = |unit: Unit, control| Request {
            id: RequestId(1),
            arrival: Some(unit),
            job: Job::Change(Change {
                pid: unit.pid,
                control,
                previous: Value::Brightness(10),
                next: Value::Brightness(20),
            }),
        };
        let release = LightingRelease::Device(a);
        let light = Control::Zone { tx: 63, zone: 1 };
        assert!(release.cancel_request(&request(a, light), &state));
        assert!(!release.cancel_request(&request(b, light), &state));
        assert!(LightingRelease::All.cancel_request(&request(b, light), &state));
        let reset = LightingRelease::Reset(a.pid, a);
        assert!(reset.affects_endpoint(a.pid, a));
        assert!(!reset.affects_endpoint(b.pid, a));
        assert!(!reset.affects_endpoint(a.pid, Unit::new(a.pid, b"mouse", 2)));
        assert!(reset.cancel_submission(&request(a, light).job, Some(a)));
        assert!(!reset.cancel_submission(&request(b, light).job, Some(a)));
        let mut replaced = request(Unit::new(a.pid, b"mouse", 2), light);
        replaced.job = Job::Discover;
        assert!(!release.cancel_request(&replaced, &state));
    }
}
