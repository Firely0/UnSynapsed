//! Route one synchronized play or stop across dedicated and discovered zones.
use super::*;
use crate::catalog::{Control, onboard::Request as Memory, units::Unit};
impl Job {
    pub fn writes_lighting(&self) -> bool {
        match self {
            Self::GlobalBrightness(_)
            | Self::DockLight(_, Some(_))
            | Self::Backlight(_)
            | Self::Scene(..)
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
        #[cfg(windows)]
        match job {
            Job::Backlight(r) => self.require_app_lighting(r.pid)?,
            Job::LightingRule(r) if r.target.is_some() => self.require_app_lighting(r.pid)?,
            Job::Emote(Some(_)) => self.require_app_lighting(crate::catalog::emote::PID)?,
            Job::Switchblade(unit, _) => self.require_app_lighting(unit.pid)?,
            Job::QuickLighting(plan) => self.require_app_lighting(plan.pid)?,
            Job::Change(c) if c.control == Control::CoolingLights => {
                self.require_app_lighting(c.pid)?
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
    pub(super) fn scan_lighting_owners(&mut self, usb: &[u16], retained: &[u16]) -> Vec<u16> {
        // If a temporarily busy device was handed off, leave it alone until
        // it confirms a change of ownership or disconnects.
        self.owners
            .retain(|pid, o| *o == Owner::Windows && usb.contains(pid));
        self.owners.extend(dynamic_lighting::scan(usb));
        retained
            .iter()
            .copied()
            .filter(|pid| self.owners.get(pid) != Some(&Owner::Windows))
            .collect()
    }
    pub(super) fn require_app_lighting(&self, pid: u16) -> Result<()> {
        anyhow::ensure!(
            self.owners.get(&pid) != Some(&Owner::Windows),
            "Windows Dynamic Lighting is selected. Switch to UnSynapsed in Settings → UnSynapsed → Device lighting."
        );
        Ok(())
    }
    pub(super) fn switch_lighting_owner(&mut self, pid: u16, expected: Owner) -> Result<Owner> {
        anyhow::ensure!(
            self.usb.contains(&pid) && self.owners.get(&pid) == Some(&expected),
            "Refresh the device before switching lighting control."
        );
        let owner = dynamic_lighting::switch(pid, expected, || {
            self.yield_game_pid(pid)?;
            self.extra.stop_power(pid)?;
            self.adaptive.stop(Some(pid), &mut self.panels)?;
            self.panels.stop(None, None, Some(pid))
        })?;
        self.owners.insert(pid, owner);
        Ok(owner)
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
        for (pid, slot) in request.targets.products {
            let result = (|| {
                ensure!(scenes::adaptive::candidate(pid), "No live lighting channel");
                ensure!(
                    self.usb.contains(&pid) || self.radios.contains_key(&pid),
                    "Device disconnected"
                );
                ensure!(
                    !managed.contains_key(&pid),
                    "The power source rule controls brightness."
                );
                #[cfg(windows)]
                self.require_app_lighting(pid)?;
                self.yield_game_pid(pid)?;
                self.adaptive.brightness(
                    &mut self.panels,
                    &self.radios,
                    &mut self.global,
                    Scope { pid, slot, turns },
                )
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
