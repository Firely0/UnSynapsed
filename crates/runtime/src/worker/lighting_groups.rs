//! Route one synchronized play or stop across dedicated and discovered zones.
use super::*;
use crate::catalog::{Control, onboard::Request as Memory, units::Unit};
impl Job {
    // A game or replacement test can start after the UI queues playback.
    // Recheck both here, before the next game tick or any live writes.
    pub(super) fn check_startup(
        &self,
        replacing: impl Fn(u16) -> bool,
        hybrid_protected: impl Fn(Unit) -> bool,
        feed: Option<&crate::chroma::Feed>,
    ) -> Result<()> {
        let Self::StartupScene(group, checks, _) = self else {
            return Ok(());
        };
        anyhow::ensure!(
            !checks
                .iter()
                .any(|(&pid, u)| replacing(pid) || replacing(u.pid)),
            "Stop local replacement to refresh hardware settings."
        );
        // A failed Hybrid restore drops the active lease but keeps the
        // exact arrival locked. Preflight already verified these units.
        anyhow::ensure!(
            !checks.values().copied().any(hybrid_protected),
            "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
        );
        if let Some(feed) = feed {
            let frames = feed.snapshot();
            anyhow::ensure!(
                !group.targets.keys().any(|out| out.game_pending(&frames)),
                "Another lighting session is active"
            );
        }
        Ok(())
    }
    pub fn writes_lighting(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::LightingOwner(..) => true,
            Self::GlobalBrightness(_)
            | Self::DockLight(_, Some(_))
            | Self::Backlight(_)
            | Self::Scene(..)
            | Self::StartupScene(..)
            | Self::QuickLighting(_)
            | Self::Emote(Some(_))
            | Self::Switchblade(..)
            | Self::ReviewOnboard(_)
            | Self::StoreOnboard(_)
            | Self::Edit(_, _, Area::Lights | Area::All, ..)
            | Self::Apply(Area::Lights | Area::All, ..) => true,
            Self::Change(c) => c.control.device_lighting(),
            Self::LightingRule(r) => r.target.is_some(),
            Self::PowerLight(r) => r.action != crate::catalog::system::follow::Action::Stop,
            Self::Memory(Memory::Store(review)) => review.settings.has_lighting(),
            _ => false,
        }
    }
}
impl Session {
    /// Drop stale frames and dimming rules without writing a restoration
    /// over a new controller. Preserve every unrelated device.
    pub(super) fn retain_lighting(&mut self, ids: &[u16]) {
        if !ids.contains(&crate::catalog::emote::PID) {
            self.emote = Default::default();
        }
        self.backlight.retain(ids);
        self.global.retain(ids);
        self.panels.retain(ids);
        self.games.retain(ids);
        self.headset_lights.retain(ids);
        self.adaptive.retain(ids);
        self.extra.retain_power_lighting(ids);
    }
    pub(super) fn manage_lighting(&mut self, enabled: bool) {
        if !enabled && !self.lighting_disabled {
            // Drop ownership without using stop/restore. Another app may
            // already have written different colors or brightness.
            self.extra.forget_power_lighting();
            self.lighting = Default::default();
            self.live = Default::default();
            self.panels.relinquish();
            self.games = Default::default();
            self.headset_lights.relinquish();
            self.adaptive.relinquish();
            self.global = Default::default();
            self.backlight = Default::default();
            self.emote = Default::default();
            crate::activity::stop();
        }
        self.lighting_disabled = !enabled;
    }
    pub(super) fn scene_tokens(&self) -> BTreeMap<Output, u64> {
        self.live
            .tokens()
            .into_iter()
            .filter_map(|(t, id)| {
                Some((
                    match t {
                        Target::Mouse => Output::Mouse,
                        Target::Dock => Output::Dock,
                        Target::V2 => return None,
                    },
                    id,
                ))
            })
            .chain(self.panels.tokens())
            .collect()
    }
    // Games and brightness gestures can open a new transport after
    // discovery. Bind it to the attachment that authorized lighting.
    pub(super) fn catalog_lighting_scope(
        &self,
        pid: u16,
        expected: Option<Unit>,
    ) -> Result<crate::catalog::units::Scope> {
        use crate::catalog::units::Scope;
        let receiver = self.radios.get(&pid).copied();
        let master = receiver.unwrap_or(pid);
        anyhow::ensure!(
            !self.lighting_disabled
                && self.usb.contains(&master)
                && (receiver.is_none()
                    || (!self.usb.contains(&pid) && crate::pairing::supports(master, pid))),
            "Lighting connection changed"
        );
        #[cfg(windows)]
        self.require_app_lighting(pid)?;
        let arrival = self.arrivals.get(&master).copied();
        #[cfg(target_os = "linux")]
        let arrival = if master == crate::catalog::display::FAST {
            // The Linux Raptor editor selects a stand independently of DRM.
            self.raptors.selected_arrival()
        } else {
            arrival
        };
        let unit = arrival
            .filter(|u| u.pid == master && !u.bluetooth && expected.is_none_or(|e| e == *u))
            .context("Refresh the lighting device.")?;
        Ok(Scope::Device(unit))
    }

    pub(super) fn scene_arrivals_match(
        &self,
        group: &Group,
        arrivals: &BTreeMap<u16, Unit>,
    ) -> bool {
        let current = |pid| {
            self.arrival(pid)
                .is_some_and(|unit| arrivals.get(&pid) == Some(&unit))
        };
        group.panels.values().all(|panel| current(panel.pid))
            && group.targets.keys().all(|target| match target {
                Output::Product(model) => group.panels.contains_key(model),
                Output::Mouse | Output::Dock => ROUTES
                    .iter()
                    .find(|r| r.id == group.pid)
                    .is_some_and(|r| current(r.pid)),
            })
    }
    /// Startup is never a takeover. Leave existing players, power settings
    /// and dimmers untouched, including when a queued grant has gone stale.
    pub(super) fn play_startup(
        &mut self,
        mut group: Group,
        arrivals: &BTreeMap<u16, Unit>,
        slot: Option<Slot>,
    ) -> Result<()> {
        use anyhow::ensure;
        ensure!(
            !self.lighting_disabled
                && group.token != 0
                && group.targets.len() == 1
                && arrivals.len() == 1
                && group.replacing.is_empty()
                && self.scene_arrivals_match(&group, arrivals),
            "Refresh the device before starting a scene."
        );
        let (&out, program) = group.targets.first_key_value().unwrap();
        ensure!(
            program.startup_safe(out),
            "The selected scene is unavailable on this device."
        );
        ensure!(
            !self.games.owns(out)
                && self.panels.game_owner(out).is_none()
                && !self.scene_tokens().contains_key(&out),
            "Another lighting session is active"
        );
        group.route()?;
        if let Output::Product(model) = out {
            let panel = &group.panels[&model];
            let pid = panel.pid;
            ensure!(
                group.panels.len() == 1
                    && slot.is_none()
                    && crate::catalog::PRODUCTS
                        .get(&pid)
                        .is_some_and(|p| p.model == model)
                    && scenes::candidate(pid)
                    && panel.supports(&group.targets[&out])
                    && (!crate::catalog::restore::multi_slot(pid) || panel.slot().is_some()),
                "Refresh the device before starting a scene."
            );
            self.catalog_lighting_scope(pid, arrivals.get(&pid).copied())?;
            ensure!(
                !self.adaptive.status().contains_key(&pid)
                    && !self.extra.power_status().contains_key(&pid),
                "Another lighting session is active"
            );
            // Bank::start pins the arrival, takes a fresh panel (including
            // the full slot identity) and compares it before the first SET.
            return self.panels.start(&group, &self.radios, arrivals);
        }
        let target = out.dedicated().context("The lighting target changed.")?;
        let key = slot.context("Refresh the device before starting a scene.")?;
        let route = route(group.pid);
        ensure!(
            group.panels.is_empty()
                && key.id == group.slot
                && self.observed_slot == Some(key.id)
                && self.usb.contains(&route.pid)
                && !self.radios.contains_key(&route.pid)
                && self
                    .arrival(route.pid)
                    .is_some_and(|unit| unit.pid == route.pid && !unit.bluetooth),
            "The profile changed. Choose the scene again."
        );
        #[cfg(windows)]
        self.require_app_lighting(route.pid)?;
        ensure!(
            !self.lighting.options().contains_key(&target)
                && self.live.game_owner(target).is_none(),
            "Another lighting session is active"
        );
        let link = self.link.as_mut().context("Mouse disconnected")?;
        let request = group.dedicated().context("The lighting target changed.")?;
        self.live.preview_on(link, request, self.power.0, Some(key))
    }
    pub(super) fn play_group(
        &mut self,
        mut group: Group,
        arrivals: &BTreeMap<u16, Unit>,
    ) -> Result<()> {
        group.route()?;
        let request = group.dedicated();
        if let Some(r) = &request {
            anyhow::ensure!(
                self.link.as_ref().is_some_and(|l| l.pid == r.pid)
                    && self.observed_slot == Some(r.slot),
                "Refresh the device before starting a scene."
            );
            anyhow::ensure!(
                !r.targets.keys().any(|&t| self.lighting.overriding(t)),
                "A lighting rule is dimming the device. Wake it first."
            );
        }
        #[cfg(windows)]
        for panel in group.panels.values() {
            self.require_app_lighting(panel.pid)?;
        }
        for panel in group.panels.values() {
            self.extra.stop_power(panel.pid)?;
            self.adaptive.release(panel.pid, &mut self.panels)?;
        }
        self.panels.start(&group, &self.radios, arrivals)?;
        if let Some(r) = request {
            let result = self
                .link
                .as_mut()
                .context("Connect the device first.")
                .and_then(|l| self.live.preview(l, r, self.power.0));
            if let Err(e) = result {
                if let Err(failure) = self.panels.stop(Some(group.token), None, None) {
                    return Err(e).context(format!("Could not restore all lights. {failure:#}"));
                }
                return Err(e);
            }
        }
        Ok(())
    }
    pub(super) fn stop_group(&mut self, token: u64, only: Option<Output>) -> Result<()> {
        self.adaptive
            .before_scene_stop(&mut self.panels, token, only)?;
        let extra = self.panels.stop(Some(token), only, None);
        if !matches!(only, Some(Output::Product(_)))
            && let Some(l) = self.link.as_mut()
        {
            self.live
                .stop_targets(l, Some(token), only.and_then(Output::dedicated))?;
        }
        extra
    }
    pub(super) fn before_lighting_change(&mut self, job: &Job) -> Result<()> {
        if let Job::Edit(_, _, Area::Lights, p, fields) = job
            && fields.restoring
        {
            anyhow::ensure!(
                !self.games.owns_target(p.target)
                    && !self.live.tokens().contains_key(&p.target)
                    && self.live.game_owner(p.target).is_none(),
                "Another lighting session is active"
            );
        }
        anyhow::ensure!(
            !self.lighting_disabled || !job.writes_lighting(),
            "This operation includes lighting. Enable Manage device lighting in Settings → UnSynapsed first."
        );
        if matches!(job, Job::StartupScene(..)) {
            // The worker checks ownership in play_startup without yielding
            // a game or releasing a dimmer on the way there.
            return Ok(());
        }
        #[cfg(windows)]
        match job {
            Job::Backlight(r) => self.require_app_lighting(r.pid)?,
            Job::LightingRule(r) if r.target.is_some() => self.require_app_lighting(r.pid)?,
            Job::Emote(Some(_)) => self.require_app_lighting(crate::catalog::emote::PID)?,
            Job::Switchblade(unit, _) => self.require_app_lighting(unit.pid)?,
            Job::QuickLighting(plan) => self.require_app_lighting(plan.pid)?,
            Job::Change(c) if c.control.device_lighting() => self.require_app_lighting(c.pid)?,
            Job::Memory(Memory::Store(review)) if review.settings.has_lighting() => {
                self.require_app_lighting(review.source.pid)?
            }
            Job::PowerLight(r) if r.action != crate::catalog::system::follow::Action::Stop => {
                self.require_app_lighting(r.pid)?
            }
            Job::Change(c)
                if matches!(
                    c.control,
                    Control::Zone { .. }
                        | Control::Effect { .. }
                        | Control::Brightness { .. }
                        | Control::SmartDimming
                        | Control::Ports
                ) =>
            {
                self.require_app_lighting(c.pid)?
            }
            _ => {}
        }
        if let Job::Change(c) = job
            && c.control == Control::SmartDimming
        {
            // A profile's motion preference has no ownership of live
            // brightness or effects. Leave unrelated scenes and rules alone.
            return self.adaptive.check_native_dimming(c.pid);
        }
        if let Job::StopScene(token, only) = job {
            self.panels.interrupt_ambient(*token, *only);
        }
        self.yield_game_lights(job)?;
        let pid = match job {
            Job::PowerLight(r) if r.action != crate::catalog::system::follow::Action::Stop => {
                self.adaptive.stop(Some(r.pid), &mut self.panels)?;
                return self.panels.stop(None, None, Some(r.pid));
            }
            Job::Backlight(r) => {
                self.global.forget(r.pid);
                self.extra.stop_power(r.pid)?;
                return self.adaptive.release(r.pid, &mut self.panels);
            }
            Job::Change(c) if c.control == Control::CoolingLights => {
                self.global.forget(c.pid);
                return self.adaptive.release(c.pid, &mut self.panels);
            }
            Job::Change(c)
                if matches!(
                    c.control,
                    Control::Zone { .. }
                        | Control::Effect { .. }
                        | Control::Brightness { .. }
                        | Control::Ports
                ) =>
            {
                c.pid
            }
            Job::Switch(t) if !t.mouse && !t.resume_only => t.pid,
            Job::Memory(req) if matches!(req, Memory::Store(_) | Memory::Activate(..)) => req.pid(),
            Job::QuickLighting(plan) => plan.pid,
            _ => return Ok(()),
        };
        self.extra.stop_power(pid)?;
        self.global.forget(pid);
        if matches!(job, Job::Switch(_) | Job::Memory(_)) {
            self.adaptive.stop(Some(pid), &mut self.panels)?;
        } else {
            self.adaptive.release(pid, &mut self.panels)?;
        }
        self.panels.stop(None, None, Some(pid))
    }
    pub(super) fn read_base_controls(&mut self, pid: u16) -> Result<crate::catalog::Readings> {
        let editor = self.extra.get(pid);
        let mut rows = editor.read_via(pid, &self.radios)?;
        self.adaptive.overlay(pid, editor, &mut rows);
        self.panels.overlay(pid, editor, &mut rows);
        self.headset_lights.overlay(pid, editor, &mut rows);
        self.extra.overlay_audio(pid, &mut rows);
        Ok(rows)
    }
}

#[cfg(windows)]
use crate::catalog::dynamic_lighting::{self, Owner};
#[cfg(windows)]
impl Session {
    pub(super) fn has_lighting_restorations(&self) -> bool {
        !self.lighting_disabled
            && (self.adaptive.has_sessions()
                || self.panels.tokens().next().is_some()
                || self.games.active()
                || !self.extra.power_status().is_empty())
    }

    // Do not restore a dark level or send a Studio frame on the strength
    // of a pre-suspend LampArray reading. A full controller scan follows
    // on the normal worker path, including publication of new owners.
    pub(super) fn revalidate_lighting_owners_on_wake(&mut self) {
        self.last_scan = None;
        if self.lighting_disabled || self.usb.is_empty() || unsynapsed_engine::TEST_SUPPORT {
            return;
        }
        let fresh = crate::catalog::units::discover().unwrap_or_default();
        let safe = self.recheck_lighting(&fresh, dynamic_lighting::scan);
        self.retain_lighting(&safe);
    }

    fn recheck_lighting(
        &mut self,
        fresh: &crate::catalog::units::Discovery,
        scan: impl FnOnce(&[u16], &BTreeMap<u16, Unit>) -> dynamic_lighting::Owners,
    ) -> Vec<u16> {
        let stable = |&pid: &u16| {
            let master = self.radios.get(&pid).copied().unwrap_or(pid);
            fresh.usb.contains(&master)
                && self
                    .arrivals
                    .get(&master)
                    .is_some_and(|old| !old.bluetooth && fresh.arrivals.get(&master) == Some(old))
        };
        let mut retained = self.usb.iter().copied().filter(stable).collect::<Vec<_>>();
        let observed = scan(&retained, &self.arrivals);
        retained.extend(self.radios.keys().copied().filter(stable));
        // Forget active lighting on every missing arrival. Keep previously
        // detected LampArrays blocked until inventory confirms ownership.
        // A failed scan must not turn a legacy device into a LampArray.
        let prior: Vec<_> = self.usb.iter().chain(self.radios.keys()).copied().collect();
        let allowed = self.update_owners(&prior, observed);
        retained.retain(|pid| allowed.contains(pid));
        retained
    }

    pub(super) fn scan_lighting_owners(&mut self, usb: &[u16], retained: &[u16]) -> Vec<u16> {
        self.update_owners(retained, dynamic_lighting::scan(usb, &self.arrivals))
    }
    fn update_owners(&mut self, retained: &[u16], observed: dynamic_lighting::Owners) -> Vec<u16> {
        // Missing readings must not turn into implicit permission. Only
        // remember a verified route for the same physical arrival.
        self.owners.retain(|pid, owner| {
            *owner = Owner::Unverified;
            retained.contains(pid)
        });
        self.owners.extend(observed);
        retained
            .iter()
            .copied()
            .filter(|&pid| dynamic_lighting::blocked(&self.owners, pid).is_none())
            .collect()
    }
    pub(super) fn require_app_lighting(&self, pid: u16) -> Result<()> {
        if let Some(message) = dynamic_lighting::blocked(&self.owners, pid) {
            anyhow::bail!(message);
        }
        Ok(())
    }
    pub(super) fn switch_lighting_owner(&mut self, pid: u16, expected: Owner) -> Result<Owner> {
        anyhow::ensure!(
            !self.lighting_disabled
                && expected != Owner::Unverified
                && self.usb.contains(&pid)
                && self.owners.get(&pid) == Some(&expected),
            "Refresh the device before switching lighting control."
        );
        let result = dynamic_lighting::switch(pid, expected, || {
            self.yield_game_pid(pid)?;
            self.extra.stop_power(pid)?;
            self.adaptive.stop(Some(pid), &mut self.panels)?;
            self.panels.stop(None, None, Some(pid))
        });
        self.record_handoff(pid, &result);
        result
    }
    fn record_handoff(&mut self, pid: u16, result: &Result<Owner>) {
        let owner = result.as_ref().copied().unwrap_or(Owner::Unverified);
        self.owners.insert(pid, owner);
        if owner != Owner::App {
            let others: Vec<_> = self
                .usb
                .iter()
                .chain(self.radios.keys())
                .copied()
                .filter(|&id| id != pid)
                .collect();
            self.retain_lighting(&others);
        }
    }
}

impl Session {
    pub(super) fn global_brightness(
        &mut self,
        request: crate::brightness::Request,
    ) -> crate::brightness::Report {
        use crate::brightness::{Report, Scope};
        use crate::catalog::PRODUCTS;
        use anyhow::ensure;
        let mut report = Report::default();
        let turns = &request.turns;
        if let Some((pid, expected)) = request.targets.dedicated {
            let Some(connection) = ROUTES.iter().find(|r| r.id == pid) else {
                report.errors.push("Unknown lighting connection".to_owned());
                return report;
            };
            for target in [Target::Mouse, Target::Dock] {
                if target == Target::Dock && connection.paired().is_none() {
                    continue;
                }
                let result = (|| {
                    #[cfg(windows)]
                    self.require_app_lighting(connection.pid)?;
                    let l = self.link.as_mut().context("Mouse disconnected")?;
                    ensure!(l.pid == pid, "Active mouse changed");
                    l.verify()?;
                    let slot = l.slot()?;
                    ensure!(slot == expected, "Active mouse profile changed");
                    self.games.stop_target(target);
                    self.live.stop_game(l, target)?;
                    let scope = Scope {
                        pid: connection.pid,
                        slot: Some(slot),
                        turns,
                    };
                    if let Some(n) =
                        self.live
                            .brightness(l, target, self.power.0, scope, &mut self.global)?
                    {
                        return Ok(n);
                    }
                    self.lighting.brightness(l, target, scope, &mut self.global)
                })();
                report.record(
                    if target == Target::Mouse {
                        connection.model.name
                    } else {
                        "Dock"
                    },
                    result,
                );
            }
        }
        let managed = self.extra.power_status();
        for (pid, (unit, slot)) in request.targets.products {
            let result = (|| {
                ensure!(scenes::adaptive::candidate(pid), "No live lighting channel");
                let scope = self.catalog_lighting_scope(pid, Some(unit))?;
                ensure!(
                    !managed.contains_key(&pid),
                    "The power source rule controls brightness."
                );
                self.yield_game_pid(pid)?;
                scope.run(|| {
                    self.adaptive.brightness(
                        &mut self.panels,
                        &self.radios,
                        &mut self.global,
                        Scope { pid, slot, turns },
                    )
                })
            })();
            if result.is_ok() {
                report.refresh.push(pid);
            }
            report.record(PRODUCTS.get(&pid).map_or("Device", |p| p.name), result);
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brightness::{Request, Targets, Turns};
    #[test]
    fn starting_and_stopping_rules_never_acquires_a_later_arrival() {
        let pid = 0x025d;
        let unit = Unit::new(pid, b"keyboard", 1);
        let mut session = Session::default();
        session.usb.push(pid);
        let settings = scenes::adaptive::Settings {
            profile: "Work".into(),
            slot: None,
            options: scenes::adaptive::Options {
                display: true,
                ..Default::default()
            },
        };
        for target in [None, Some(settings)] {
            let mut request = super::super::Request {
                id: RequestId(1),
                job: Job::LightingRule(scenes::adaptive::Request { pid, target }),
                arrival: None,
            };
            session.arrivals.insert(pid, unit);
            assert!(!session.current_request(&request));
            request.arrival = Some(unit);
            assert!(session.current_request(&request));
            session.arrivals.insert(pid, Unit::new(pid, b"keyboard", 2));
            assert!(!session.current_request(&request));
            session.arrivals.clear();
            assert!(!session.current_request(&request));
        }
    }

    #[cfg(windows)]
    #[test]
    fn wake_rechecks_controller_ownership_and_attachment_before_restoring_levels() {
        let ids = [0x025d, 0x028d, 0x0295, 0x026b, 0x011a];
        let mut session = Session::default();
        session.usb.extend(ids);
        for pid in ids {
            session.arrivals.insert(pid, Unit::new(pid, b"keyboard", 1));
            if pid != 0x011a {
                session.owners.insert(pid, Owner::App);
            }
        }
        let mut fresh = crate::catalog::units::Discovery {
            usb: ids.to_vec(),
            arrivals: session.arrivals.clone(),
            ..Default::default()
        };
        fresh
            .arrivals
            .insert(0x026b, Unit::new(0x026b, b"keyboard", 2));
        let safe = session.recheck_lighting(&fresh, |stable, _| {
            assert!(!stable.contains(&0x026b));
            [(0x025d, Owner::Windows), (0x0295, Owner::App)].into()
        });
        assert_eq!(safe, [0x0295, 0x011a]);
        assert_eq!(session.owners[&0x025d], Owner::Windows);
        assert_eq!(session.owners[&0x028d], Owner::Unverified);
        assert_eq!(session.owners[&0x026b], Owner::Unverified);
        assert!(
            session
                .recheck_lighting(&Default::default(), |_, _| Default::default())
                .is_empty()
        );
        assert!(
            ids[..4]
                .iter()
                .all(|&id| session.require_app_lighting(id).is_err())
        );
        assert!(session.require_app_lighting(0x011a).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn handoff_requires_the_same_direct_usb_device_and_global_lighting_permission() {
        let pid = 0x025a;
        let unit = Unit::new(pid, b"keyboard", 1);
        let mut session = Session::default();
        session.usb.push(pid);
        session.arrivals.insert(pid, unit);
        session.owners.insert(pid, Owner::App);
        let mut request = super::super::Request {
            id: RequestId(1),
            job: Job::LightingOwner(pid, Owner::App),
            arrival: None,
        };
        assert_eq!(request.job.profile_pid(), Some(pid));
        assert!(!session.current_request(&request));
        request.arrival = Some(unit);
        assert!(session.current_request(&request));
        session.manage_lighting(false);
        assert!(session.before_lighting_change(&request.job).is_err());
        session.arrivals.insert(pid, Unit::new(pid, b"keyboard", 2));
        assert!(!session.current_request(&request));
        let receiver = Unit::new(0x025c, b"adapter", 3);
        session.arrivals.insert(receiver.pid, receiver);
        session.radios.insert(pid, receiver.pid);
        request.arrival = Some(receiver);
        assert!(!session.current_request(&request));
        session.radios.clear();
        let bt = Unit::paired(pid, b"keyboard");
        session.arrivals.insert(pid, bt);
        request.arrival = Some(bt);
        assert!(!session.current_request(&request));
    }
    #[cfg(windows)]
    #[test]
    fn failed_handoff_or_owner_read_pauses_only_verified_dynamic_lighting_devices() {
        use crate::catalog::{Change, Value, timers};
        let mut session = Session::default();
        let (keyboard, mouse, legacy) = (0x025a, 0x0075, 0x011a);
        let devices = [keyboard, mouse, legacy];
        session.usb.extend(devices);
        let observed = [(keyboard, Owner::App), (mouse, Owner::Windows)];
        assert_eq!(
            session.update_owners(&devices, observed.into()),
            [keyboard, legacy]
        );
        session.record_handoff(keyboard, &Err(anyhow::anyhow!("Unavailable")));
        assert_eq!(session.owners[&keyboard], Owner::Unverified);
        assert_eq!(session.owners[&mouse], Owner::Windows);
        assert_eq!(
            session.update_owners(&devices, Default::default()),
            [legacy]
        );
        assert!(session.require_app_lighting(legacy).is_ok());
        for pid in [keyboard, mouse] {
            for (control, blocked) in [
                (Control::Zone { tx: 31, zone: 5 }, true),
                (Control::Timer(timers::Field::Dim, 31), true),
                (Control::Timer(timers::Field::Automatic, 31), false),
                (Control::Timer(timers::Field::GlobalDim, 31), true),
            ] {
                let job = Job::Change(Change {
                    pid,
                    control,
                    previous: Value::Brightness(0),
                    next: Value::Brightness(1),
                });
                assert_eq!(
                    session.before_lighting_change(&job).is_err(),
                    blocked,
                    "{control:?}"
                );
            }
        }
        session.update_owners(&devices, observed.into());
        assert!(session.require_app_lighting(keyboard).is_ok());
        session.update_owners(&devices, Default::default());
        assert_eq!(session.owners[&keyboard], Owner::Unverified);
        // A new arrival inherits neither an old handoff nor a failed check.
        session.update_owners(&[legacy], Default::default());
        assert!(session.owners.is_empty());
    }
    #[test]
    fn a_replugged_receiver_invalidates_the_entire_queued_scene() {
        let unit = Unit::new(DOCK, b"receiver", 1);
        let group = Group {
            pid: DOCK,
            slot: 1,
            token: 1,
            targets: [Output::Mouse, Output::Dock]
                .map(|t| (t, crate::studio::Program::Preset(Light::default())))
                .into(),
            replacing: Default::default(),
            panels: Default::default(),
            start: Instant::now(),
        };
        let mut session = Session::default();
        session.arrivals.insert(DOCK, unit);
        assert!(!session.scene_arrivals_match(&group, &BTreeMap::new()));
        let checks = [(DOCK, unit)].into();
        assert!(session.scene_arrivals_match(&group, &checks));
        session
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"receiver", 2));
        assert!(!session.scene_arrivals_match(&group, &checks));
    }
    #[test]
    fn global_opt_out_covers_catalog_lights_and_preserves_unrelated_controls() {
        use crate::catalog::{Change, Value, system, timers};
        let mut session = Session::default();
        session.manage_lighting(false);
        for (control, blocked) in [
            (Control::Zone { tx: 31, zone: 5 }, true),
            (Control::Ports, true),
            (Control::SmartDimming, true),
            (Control::HeadsetIndicator(1), true),
            (Control::System(system::Field::Lid), true),
            (Control::System(system::Field::Charge), false),
            (Control::Timer(timers::Field::Dim, 31), true),
            (Control::Timer(timers::Field::Automatic, 31), false),
            (Control::Fan(1), false),
            (Control::PlaybackEq, false),
        ] {
            let job = Job::Change(Change {
                pid: 1,
                control,
                previous: Value::Brightness(0),
                next: Value::Brightness(1),
            });
            assert_eq!(
                session.before_lighting_change(&job).is_err(),
                blocked,
                "{control:?}"
            );
        }
    }
    #[test]
    fn global_dial_checks_the_link_and_slot_and_leaves_stored_profiles_alone() -> Result<()> {
        let mut l = crate::simulation::mock(false);
        let pid = l.pid;
        let slot = l.slot()?;
        let zones = route(pid)
            .model
            .zones
            .iter()
            .map(|p| p.0)
            .chain([DOCK_ZONE])
            .collect::<Vec<_>>();
        let levels = |l: &mut Link| {
            zones
                .iter()
                .flat_map(|&id| [(id, 0), (id, slot)])
                .map(|(id, slot)| l.read_light_raw(id, slot))
                .collect::<Result<Vec<_>>>()
        };
        let original = levels(&mut l)?;
        let mut session = Session {
            link: Some(l),
            ..Default::default()
        };
        let req = |n| {
            let mut turns = Turns::default();
            assert!(turns.push(backlight::Action::Toggle));
            Request {
                targets: Targets {
                    dedicated: Some((pid, n)),
                    ..Default::default()
                },
                turns,
            }
        };
        assert!(session.global_brightness(req(slot + 1)).applied.is_empty());
        assert_eq!(levels(session.link.as_mut().unwrap())?, original);
        let ok = session.global_brightness(req(slot));
        assert_eq!(ok.applied.len(), 2, "{}", ok.message());
        let changed = levels(session.link.as_mut().unwrap())?;
        for (i, (old, new)) in original.iter().zip(&changed).enumerate() {
            if i % 2 == 0 {
                assert_ne!(old.1, new.1);
                assert!(old.0.matches_effect(&new.0))
            } else {
                assert_eq!(old, new)
            }
        }
        assert!(session.global_brightness(req(slot)).errors.is_empty());
        assert_eq!(levels(session.link.as_mut().unwrap())?, original);
        session.link = None;
        assert!(session.global_brightness(req(slot)).applied.is_empty());
        Ok(())
    }
}
