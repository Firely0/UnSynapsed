//! Route one synchronized play or stop across dedicated and discovered zones.
use super::*;
use crate::catalog::{Control, onboard::Request as Memory, scenes::AmbientBatch, units::Unit};
impl Job {
    pub(super) fn headset_unit(&self) -> Option<Unit> {
        match self {
            Self::ReviewHeadsetLighting(unit, _) => Some(*unit),
            Self::TestHeadsetColors(review) => Some(review.unit()),
            Self::PlayHeadset { sample, .. } => Some(sample.unit()),
            _ => None,
        }
    }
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
    /// Single-device lighting operations must use the same route at
    /// review, dispatch and on every subsequent transfer. Group operations
    /// carry their own per-output arrival checks.
    pub fn lighting_pid(&self, active: Option<u16>) -> Option<u16> {
        match self {
            Self::Switchblade(unit, _) => Some(unit.pid),
            Self::Apply(..) | Self::ReviewOnboard(_) | Self::StoreOnboard(_) => active,
            _ => self.arrival_pid(),
        }
    }

    pub fn writes_lighting(&self) -> bool {
        match self {
            #[cfg(windows)]
            Self::LightingOwner(..) => true,
            Self::GlobalBrightness(..)
            | Self::DockLight(_, Some(_))
            | Self::Backlight(..)
            | Self::Scene(..)
            | Self::TestHeadsetColors(..)
            | Self::PlayHeadset { .. }
            | Self::PlayFire(..)
            | Self::StartupScene(..)
            | Self::QuickLighting(_)
            | Self::Emote(Some(_))
            | Self::Switchblade(..)
            | Self::ReviewOnboard(_)
            | Self::StoreOnboard(_)
            | Self::Edit(_, _, Area::Lights | Area::All, ..)
            | Self::Apply(Area::Lights | Area::All, ..) => true,
            Self::ControllerLed(request) => request.writing(),
            Self::Indicators(command) => command.lights(),
            Self::Change(c) => c.control.device_lighting(),
            Self::LightingRule(r) => r.target.is_some(),
            Self::PowerLight(r) => r.action != crate::catalog::system::follow::Action::Stop,
            Self::Memory(Memory::Store(review)) => review.settings.has_lighting(),
            _ => false,
        }
    }
}
fn while_managed<T>(blocked: &Arc<AtomicBool>, action: impl FnOnce() -> T) -> Option<T> {
    if blocked.load(Ordering::Acquire) {
        return None;
    }
    let result = scenes::with_management(blocked, action);
    (!blocked.load(Ordering::Acquire)).then_some(result)
}

/// Mixed jobs can start or release a temporary effect. After a handoff
/// skip only that work and let the rest of the job finish.
pub(super) fn temporary_lighting(
    blocked: &Arc<AtomicBool>,
    action: impl FnOnce() -> Result<()>,
) -> Result<()> {
    while_managed(blocked, action).unwrap_or(Ok(()))
}

pub(super) fn temporary_device_lighting(
    pid: u16,
    blocked: &Arc<AtomicBool>,
    action: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !scenes::device_pid_allowed(pid) {
        return Ok(());
    }
    let result = temporary_lighting(blocked, || scenes::with_device_target(pid, action));
    if scenes::device_pid_allowed(pid) {
        result
    } else {
        Ok(())
    }
}

impl Session {
    pub(super) fn paired_headset(&self, unit: Unit) -> bool {
        unit.bluetooth
            && headset_lighting::supported(unit.pid)
            && self.arrivals.get(&unit.pid) == Some(&unit)
            && !self.radios.contains_key(&unit.pid)
            && self.usb.iter().filter(|&&pid| pid == unit.pid).count() == 1
    }

    pub(super) fn release_unverified_headset(&mut self) -> Result<()> {
        if !self.panels.has_headset() {
            return Ok(());
        }
        anyhow::ensure!(
            self.arrivals
                .values()
                .any(|&unit| self.paired_headset(unit) && self.panels.headset_playing(unit)),
            "Check headset lighting again."
        );
        // Player::stop rechecks the original live subscription, identity,
        // stream mode and baseline. The previous arrival alone is insufficient.
        self.lighting_request(|s| s.panels.stop_headset())
    }

    pub(super) fn check_headset(&self, unit: Unit) -> Result<()> {
        anyhow::ensure!(
            self.paired_headset(unit) && self.device_lighting_allowed(unit.pid),
            "Lighting connection changed"
        );
        #[cfg(windows)]
        self.require_app_lighting(unit.pid)?;
        anyhow::ensure!(
            !self.panels.has_headset(),
            "Another lighting session is active"
        );
        Ok(())
    }
    pub(super) fn lighting_unit(&self, pid: u16) -> Option<Unit> {
        let pid = ROUTES.iter().find(|r| r.id == pid).map_or(pid, |r| r.pid);
        self.arrival(pid)
    }

    pub(super) fn device_lighting_allowed(&self, pid: u16) -> bool {
        self.lighting_unit(pid).map_or_else(
            || scenes::device_pid_allowed(pid),
            scenes::device_lighting_allowed,
        )
    }

    pub(super) fn reconcile_device_lighting(&mut self) {
        let ids: Vec<_> = self.usb.iter().chain(self.radios.keys()).copied().collect();
        let mut routes = self.arrivals.clone();
        for &pid in &ids {
            if let Some(unit) = self.lighting_unit(pid) {
                routes.insert(pid, unit);
            }
        }
        for r in ROUTES {
            if let Some(unit) = self.lighting_unit(r.id) {
                routes.insert(r.id, unit);
            }
        }
        scenes::device_lighting_routes(routes);
        let keep: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&pid| self.device_lighting_allowed(pid))
            .collect();
        self.legacy_headsets.retain(&keep);
        if keep.len() != ids.len() {
            // The dedicated editor shares one physical transport for mouse
            // and dock. Drop only its lighting players, not polling/input.
            if self
                .link
                .as_ref()
                .is_some_and(|l| !self.device_lighting_allowed(l.pid))
            {
                self.live = Default::default();
                self.lighting = Default::default();
                self.games.forget_dedicated();
                if let Some(local) = &mut self.local_profile {
                    local.lighting = None;
                }
            }
            if !keep.contains(&crate::catalog::emote::PID) {
                self.emote = Default::default();
            }
            self.retain_lighting(&keep);
        }
    }

    /// Drop stale frames and dimming rules without writing a restoration
    /// over a new controller. Preserve every unrelated device.
    pub(super) fn retain_lighting(&mut self, ids: &[u16]) {
        self.map_lights.retain(|pid, _| ids.contains(pid));
        // A paused native brightness rule and a non-ambient live effect can
        // both own restoration writes even without a game or Studio overlay.
        let dedicated = self.lighting.has_sessions()
            || self.live.has_sessions()
            || [Target::Mouse, Target::Dock]
                .into_iter()
                .any(|t| self.games.owns_target(t));
        if dedicated
            && !self.link.as_ref().is_some_and(|l| {
                ids.contains(&route(l.pid).pid)
                    && self.dedicated_lighting_source(l.pid, None).is_ok()
            })
        {
            // Both endpoints use the same transport. A lost controller or
            // receiver invalidates the whole stack, including any paused
            // overlays. Never restore it over the new owner.
            self.live = Default::default();
            self.games.forget_dedicated();
            self.lighting = Default::default();
            if let Some(local) = &mut self.local_profile {
                local.lighting = None;
            }
        }
        if !ids.contains(&crate::catalog::emote::PID) {
            self.emote = Default::default();
        }
        self.backlight.retain(ids);
        self.global.retain(ids);
        self.panels.retain(ids);
        self.games.retain(ids);
        self.headset_lights.retain(ids);
        self.legacy_headsets.retain(ids);
        self.adaptive.retain(ids);
        self.extra.retain_power_lighting(ids);
    }
    pub(super) fn manage_lighting(&mut self, enabled: bool) {
        if !enabled && !self.lighting_disabled {
            self.map_lights.clear();
            // Drop ownership without using stop/restore. Another app may
            // already have written different colors or brightness.
            self.extra.forget_power_lighting();
            self.lighting = Default::default();
            self.live = Default::default();
            self.buttons.clear();
            self.panels.relinquish();
            self.games = Default::default();
            self.headset_lights.relinquish();
            self.legacy_headsets.relinquish();
            self.adaptive.relinquish();
            self.global = Default::default();
            self.backlight = Default::default();
            self.emote = Default::default();
            crate::activity::stop();
        }
        self.lighting_disabled = !enabled;
    }
    /// The foreground editor can relinquish every worker during a slow
    /// lighting operation. Discard that result and its players before the
    /// next job. A new permission cannot revive the old operation.
    pub(super) fn managed_lighting<T>(&mut self, action: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if self.lighting_disabled {
            return None;
        }
        let result = while_managed(&self.lighting_revoked.clone(), || action(self));
        if result.is_none() {
            self.manage_lighting(false);
        }
        result
    }
    // Unlike a timer tick, a request must always complete its pending reply.
    pub(super) fn lighting_request<T>(
        &mut self,
        action: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.managed_lighting(action)
            .context(scenes::MANAGEMENT_DISABLED)?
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
                && self.device_lighting_allowed(pid)
                && self.usb.contains(&master)
                && (receiver.is_none()
                    || (!self.usb.contains(&pid) && crate::pairing::carries(master, pid))),
            "Lighting connection changed"
        );
        #[cfg(windows)]
        self.require_lighting_route(pid, None)?;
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
    pub(super) fn dedicated_lighting_source(&self, pid: u16, expected: Option<Unit>) -> Result<()> {
        let connection = ROUTES
            .iter()
            .find(|r| r.id == pid)
            .context("Unknown lighting connection")?;
        let link = self
            .link
            .as_ref()
            .filter(|l| l.pid == pid)
            .context("Lighting connection changed")?;
        let receiver = link.io.paired_receiver().map(|r| r.0);
        anyhow::ensure!(
            receiver == self.radios.get(&connection.pid).copied(),
            "Lighting connection changed"
        );
        // The route may be a USB mouse, an adapter's radio child, or a
        // dedicated dock. The latter verifies its exact awake mouse in
        // Link::verify and deliberately has no entry in the radio map.
        self.catalog_lighting_scope(connection.pid, expected)?;
        #[cfg(windows)]
        if let Some(owner) = connection.paired() {
            self.require_app_lighting(owner)?;
        }
        Ok(())
    }

    /// Startup never takes over a running session, dimmer or power rule.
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
            program.startup_safe(out)
                || program.argb_startup_safe(out)
                || program.frame_quick_startup_safe(out),
            "The selected scene is unavailable on this device."
        );
        let owners = self.scene_tokens();
        ensure!(
            !self.games.owns(out)
                && self.panels.game_owner(out).is_none()
                && !owners.contains_key(&out)
                && !owners.values().any(|&id| id == group.token),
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
            self.pause_stripe(pid)?;
            return self.panels.start(&group, &self.radios, arrivals);
        }
        let target = out.dedicated().context("The lighting target changed.")?;
        let key = slot.context("Refresh the device before starting a scene.")?;
        let route = route(group.pid);
        ensure!(
            group.panels.is_empty() && key.id == group.slot && self.observed_slot == Some(key.id),
            "The profile changed. Choose the scene again."
        );
        self.dedicated_lighting_source(group.pid, arrivals.get(&route.pid).copied())?;
        ensure!(
            !self.lighting.options().contains_key(&target)
                && self.live.game_owner(target).is_none(),
            "Another lighting session is active"
        );
        let link = self.link.as_mut().context("Mouse disconnected")?;
        let request = group.dedicated().context("The lighting target changed.")?;
        self.live.preview_on(link, request, self.power.0, Some(key))
    }
    pub(super) fn button_source(&self, unit: Unit) -> bool {
        #[cfg(windows)]
        if self.require_lighting_route(unit.pid, None).is_err() {
            return false;
        }
        !unit.bluetooth
            && !self.lighting_disabled
            && !self.lighting_revoked.load(Ordering::Acquire)
            && !self.radios.contains_key(&unit.pid)
            && self.usb.contains(&unit.pid)
            && self.arrival(unit.pid) == Some(unit)
            && self.device_lighting_allowed(unit.pid)
    }

    /// Keep grants on the playback thread. A trigger group can only run
    /// while its original scene tokens, connections and focus are valid.
    pub(super) fn sample_buttons(&mut self, allow: bool, send: &impl Fn(Reply)) -> Option<Instant> {
        let owners = self.scene_tokens();
        let mut monitors = std::mem::take(&mut self.buttons);
        monitors.retain_mut(|monitor| {
            let token = monitor.token();
            if !monitor
                .outputs()
                .any(|out| owners.get(&out) == Some(&token))
            {
                return false;
            }
            let available = monitor.outputs().all(|out| {
                owners.get(&out) == Some(&token)
                    && !self.games.owns(out)
                    && self.panels.game_owner(out).is_none()
                    && out
                        .dedicated()
                        .is_none_or(|t| self.live.game_owner(t).is_none())
            });
            if allow && available && monitor.sample(|unit| self.button_source(unit)).is_ok() {
                return true;
            }
            monitor.cancel();
            // Use the original token's existing restore checks. A new owner
            // or substitute device must never receive an old group's colors.
            if let Err(error) = self.stop_group(token, None) {
                send(Reply::Error(format!("{error:#}")));
            } else {
                send(Reply::Error(crate::studio::trigger::STOPPED.into()));
            }
            false
        });
        self.buttons = monitors;
        (!self.buttons.is_empty()).then(|| Instant::now() + Duration::from_millis(16))
    }

    fn check_screen_group(&self, group: &Group, arrivals: &BTreeMap<u16, Unit>) -> Result<()> {
        group.check_buttons(|unit| self.button_source(unit))?;
        if !group.targets.values().any(|program| {
            program.screen()
                || matches!(program, crate::studio::Program::Layers(t) if t.button_triggered())
        }) {
            return Ok(());
        }
        // Recheck the entire group before yielding a game overlay or releasing
        // a brightness rule. An unchanged USB arrival can have a new owner.
        let mut owners = self.scene_tokens();
        let fresh = group.token != 0 && !owners.values().any(|&id| id == group.token);
        owners.retain(|out, _| group.targets.contains_key(out));
        anyhow::ensure!(
            fresh && owners == group.replacing,
            "The playing scene changed. Choose the scene again."
        );
        anyhow::ensure!(
            self.scene_arrivals_match(group, arrivals),
            "Refresh the device before starting a scene."
        );
        for (&model, panel) in &group.panels {
            let out = Output::Product(model);
            anyhow::ensure!(
                crate::catalog::PRODUCTS
                    .get(&panel.pid)
                    .is_some_and(|p| p.model == model)
                    && group
                        .targets
                        .get(&out)
                        .is_some_and(|p| panel.supports(&p.for_output(out))),
                "The lighting target changed."
            );
            self.catalog_lighting_scope(panel.pid, arrivals.get(&panel.pid).copied())?;
        }
        if group.targets.keys().any(|out| out.dedicated().is_some()) {
            let route = ROUTES
                .iter()
                .find(|r| r.id == group.pid)
                .context("Unknown lighting connection")?;
            let unit = *arrivals
                .get(&route.pid)
                .context("Refresh the lighting device.")?;
            anyhow::ensure!(
                group.slot != 0
                    && self.observed_slot == Some(group.slot)
                    && group.targets.iter().all(|(&out, p)| {
                        out.dedicated().is_none_or(|t| {
                            !self.lighting.overriding(t)
                                && p.for_output(out).supports(out == Output::Dock)
                        })
                    }),
                "Refresh the device before starting a scene."
            );
            self.dedicated_lighting_source(group.pid, Some(unit))?;
        }
        Ok(())
    }
    pub(super) fn play_group(
        &mut self,
        group: Group,
        arrivals: &BTreeMap<u16, Unit>,
    ) -> Result<()> {
        self.play_group_in(group, arrivals, &mut AmbientBatch::default())
    }
    fn play_group_in(
        &mut self,
        mut group: Group,
        arrivals: &BTreeMap<u16, Unit>,
        batch: &mut AmbientBatch,
    ) -> Result<()> {
        group.route()?;
        self.check_screen_group(&group, arrivals)?;
        let buttons = group.arm_buttons(|unit| self.button_source(unit))?;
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
            self.live
                .check_preview(self.link.as_ref().context("Connect the device first.")?, r)?;
        }
        #[cfg(windows)]
        for panel in group.panels.values() {
            self.require_app_lighting(panel.pid)?;
        }
        for panel in group.panels.values() {
            self.pause_stripe(panel.pid)?;
            self.extra.stop_power(panel.pid)?;
            self.adaptive.release(panel.pid, &mut self.panels)?;
        }
        self.panels
            .start_in(&group, &self.radios, arrivals, batch)?;
        if let Some(r) = request {
            let result = self
                .link
                .as_mut()
                .context("Connect the device first.")
                .and_then(|l| self.live.preview_in(l, r, self.power.0, batch));
            if let Err(e) = result {
                self.panels.interrupt_ambient(group.token, None);
                if let Err(failure) = self.panels.stop(Some(group.token), None, None) {
                    return Err(e).context(format!("Could not restore all lights. {failure:#}"));
                }
                return Err(e);
            }
        }
        self.buttons.extend(buttons);
        Ok(())
    }
    fn interrupt_group(&mut self, token: u64, only: Option<Output>) {
        self.panels.interrupt_ambient(token, only);
        if !matches!(only, Some(Output::Product(_))) {
            self.live
                .interrupt_ambient(Some(token), only.and_then(Output::dedicated));
        }
    }
    pub(super) fn stop_group(&mut self, token: u64, only: Option<Output>) -> Result<()> {
        self.interrupt_group(token, only);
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
            scenes::MANAGEMENT_DISABLED
        );
        if job.writes_lighting() {
            let target = job.lighting_pid(self.link.as_ref().map(|l| l.pid));
            if let Some(pid) = target {
                anyhow::ensure!(
                    self.device_lighting_allowed(pid),
                    scenes::MANAGEMENT_DISABLED
                );
            }
            if let Job::Scene(_, arrivals) | Job::StartupScene(_, arrivals, _) = job {
                anyhow::ensure!(
                    arrivals
                        .values()
                        .copied()
                        .all(scenes::device_lighting_allowed),
                    scenes::MANAGEMENT_DISABLED
                );
            }
        }
        if let Job::StartupScene(_, arrivals, _) = job {
            anyhow::ensure!(
                !arrivals
                    .iter()
                    .any(|(&pid, &u)| self.reset_lighting.contains(&(pid, u))),
                "Lighting operation cancelled"
            );
        }
        if matches!(job, Job::StartupScene(..)) {
            // The worker checks ownership in play_startup without yielding
            // a game or releasing a dimmer on the way there.
            return Ok(());
        }
        #[cfg(windows)]
        match job {
            Job::Backlight(r, _) => self.require_lighting_route(r.pid, None)?,
            Job::LightingRule(r) if r.target.is_some() => self.require_app_lighting(r.pid)?,
            Job::Emote(Some(_)) => self.require_app_lighting(crate::catalog::emote::PID)?,
            Job::Switchblade(unit, _) => self.require_app_lighting(unit.pid)?,
            Job::PlayFire(review, _) => self.require_app_lighting(review.unit().pid)?,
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
            self.interrupt_group(*token, *only);
        }
        if let Job::Scene(group, arrivals) = job {
            self.check_screen_group(group, arrivals)?;
        }
        if let Some(pid) = job.arrival_pid()
            && !self.device_lighting_allowed(pid)
            && !job.writes_lighting()
        {
            return Ok(());
        }
        if let Job::Scene(_, arrivals) = job {
            for (&pid, &unit) in arrivals {
                self.reset_lighting.remove(&(pid, unit));
            }
        } else if matches!(
            job,
            Job::QuickLighting(_)
                | Job::PlayFire(..)
                | Job::Change(_)
                | Job::LightingRule(_)
                | Job::Backlight(..)
        ) && job.writes_lighting()
            && let Some(pid) = job.lighting_pid(self.link.as_ref().map(|l| l.pid))
            && let Some(unit) = self.lighting_unit(pid)
        {
            self.reset_lighting.remove(&(pid, unit));
        }
        self.yield_game_lights(job)?;
        match job {
            Job::Change(c)
                if matches!(
                    (c.pid, c.control),
                    (0x022b, Control::ProfileLed { .. })
                        | (
                            0x0244,
                            Control::Zone { zone: 11, .. } | Control::Effect { zone: 11, .. }
                        )
                ) =>
            {
                self.release_map(c.pid)?
            }
            Job::PowerLight(r) if r.action != crate::catalog::system::follow::Action::Stop => {
                self.pause_stripe(r.pid)?
            }
            Job::QuickLighting(plan) if plan.pid == 0x0244 => self.release_map(plan.pid)?,
            _ => {}
        }
        let live_argb = match job {
            Job::Change(c) => self.panels.argb_live_levels(std::slice::from_ref(c)),
            Job::QuickLighting(plan) => self.panels.argb_live_levels(plan.live_edits()),
            _ => false,
        };
        if live_argb {
            return Ok(());
        }
        let pid = match job {
            Job::PowerLight(r) if r.action != crate::catalog::system::follow::Action::Stop => {
                self.adaptive.stop(Some(r.pid), &mut self.panels)?;
                return self.panels.stop(None, None, Some(r.pid));
            }
            Job::Backlight(r, _) => {
                self.global.forget(r.pid);
                // A following Blade verifies the key on its retained
                // editor. Do not disarm the lid and idle rules here.
                return self.adaptive.release(r.pid, &mut self.panels);
            }
            Job::Change(c) if c.control == Control::CoolingLights => {
                self.global.forget(c.pid);
                return self.adaptive.release(c.pid, &mut self.panels);
            }
            Job::Change(c)
                if c.control == Control::BluetoothLight && headset_lighting::supported(c.pid) =>
            {
                return self.panels.stop(None, None, Some(c.pid));
            }
            Job::Change(c)
                if scenes::adaptive::headset_effect(c.pid) && c.control.device_lighting() =>
            {
                return self.adaptive.stop(Some(c.pid), &mut self.panels);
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
            Job::PlayFire(review, _) => review.unit().pid,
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
        if scenes::frame_debug(pid)
            && let Some(p) = crate::catalog::PRODUCTS.get(&pid)
            && self
                .panels
                .tokens()
                .any(|(target, _)| target == Output::Product(p.model))
        {
            let reason = match job {
                Job::QuickLighting(_) => "QuickLighting",
                Job::Change(_) => "Change",
                Job::Switch(_) => "Switch",
                Job::Memory(_) => "Memory",
                _ => "other lighting job",
            };
            eprintln!("[FRAME {pid:04X}] worker stopped playback before {reason}");
        }
        self.panels.stop(None, None, Some(pid))
    }
    pub(super) fn read_base_controls(&mut self, pid: u16) -> Result<crate::catalog::Readings> {
        self.inspect_controls(pid, &mut None)
    }
    pub(super) fn inspect_controls(
        &mut self,
        pid: u16,
        status: &mut Option<DeviceStatus>,
    ) -> Result<crate::catalog::Readings> {
        self.legacy_headsets.settle(pid)?;
        self.adaptive.settle_headset(pid)?;
        let editor = self.extra.get(pid);
        let mut failure = crate::catalog::ReadFailure::default();
        let mut rows = editor.read_via_observed(pid, &self.radios, &mut failure)?;
        self.adaptive.overlay(pid, editor, &mut rows);
        self.panels.overlay(pid, editor, &mut rows);
        self.headset_lights.overlay(pid, editor, &mut rows);
        self.legacy_headsets.overlay(pid, editor, &mut rows);
        self.extra.overlay_audio(pid, &mut rows);
        *status = failure.status(&rows);
        Ok(rows)
    }
}

#[cfg(windows)]
use crate::catalog::dynamic_lighting::{self, Owner};
#[cfg(windows)]
impl Session {
    pub(super) fn has_lighting_restorations(&self) -> bool {
        // A local effect or a delayed wake can leave a dedicated restore
        // without a Studio token. An armed rule alone needs no USB scan.
        let dedicated = self.link.is_some()
            && (self.live.has_sessions()
                || [Target::Mouse, Target::Dock]
                    .into_iter()
                    .any(|t| !self.lighting.sleeping(t) && self.lighting.overriding(t)));
        !self.lighting_disabled
            && (dedicated
                || self.adaptive.has_sessions()
                || self.map_lights.keys().any(|&pid| self.map_owns(pid))
                || self.emote.showing_game()
                || self.panels.tokens().next().is_some()
                || self.panels.has_headset()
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
        // GATT subscriptions have independent lifetime checks. Never pass
        // them to a USB owner probe or revive one from an identical PID.
        retained.extend(self.arrivals.values().filter_map(|&unit| {
            (unit.bluetooth
                && self.panels.headset_playing(unit)
                && self.paired_headset(unit)
                && fresh.usb.contains(&unit.pid)
                && fresh.arrivals.get(&unit.pid) == Some(&unit))
            .then_some(unit.pid)
        }));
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
        // A dedicated dock can carry an endpoint absent from the USB
        // inventory. Losing that endpoint's ownership reading must not
        // authorize a final write on the still-connected dock.
        let paired = self.link.as_ref().and_then(|l| {
            let connection = route(l.pid);
            retained
                .contains(&connection.pid)
                .then(|| connection.paired())
                .flatten()
        });
        self.owners.retain(|pid, owner| {
            *owner = Owner::Unverified;
            retained.contains(pid) || paired == Some(*pid)
        });
        self.owners.extend(observed);
        retained
            .iter()
            .copied()
            .filter(|&pid| self.require_lighting_route(pid, None).is_ok())
            .collect()
    }
    // A shared transport needs both its controller and the endpoint being
    // addressed. A dedicated dock also verifies the paired mouse. A
    // separate child of an ordinary radio receiver is not part of this route.
    pub(super) fn require_lighting_route(&self, pid: u16, paired: Option<u16>) -> Result<()> {
        self.require_app_lighting(pid)?;
        if let Some(&master) = self.radios.get(&pid) {
            self.require_app_lighting(master)?;
        }
        if let Some(mouse) = paired {
            self.require_app_lighting(mouse)?;
        }
        Ok(())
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
            self.release_map(pid)?;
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
                .filter(|&id| id != pid && self.require_lighting_route(id, None).is_ok())
                .collect();
            self.retain_lighting(&others);
        }
    }
}

impl Session {
    #[cfg(test)]
    pub(super) fn global_brightness(
        &mut self,
        request: crate::brightness::Request,
    ) -> crate::brightness::Report {
        self.global_brightness_if(request, || true)
    }

    pub(super) fn global_brightness_if(
        &mut self,
        request: crate::brightness::Request,
        current: impl Fn() -> bool + 'static,
    ) -> crate::brightness::Report {
        use crate::brightness::Report;
        use crate::catalog::PRODUCTS;
        use anyhow::ensure;
        let current = std::rc::Rc::new(current);
        // Each output has its own first transfer. Never spend the check on
        // restoring a game, or repeat it during readback and recovery.
        let guard = || {
            let current = current.clone();
            move || {
                ensure!(current(), "The request expired. Confirm again.");
                Ok(())
            }
        };
        let mut report = Report::default();
        if let Some((pid, expected, unit)) = request.targets.dedicated {
            let Some(connection) = ROUTES.iter().find(|r| r.id == pid) else {
                report.errors.push("Unknown lighting connection".to_owned());
                return report;
            };
            for target in [Target::Mouse, Target::Dock] {
                if !self.device_lighting_allowed(connection.pid) {
                    continue;
                }
                if target == Target::Dock && connection.paired().is_none() {
                    continue;
                }
                let result = (|| {
                    ensure!(current(), "The request expired. Confirm again.");
                    self.dedicated_lighting_source(pid, Some(unit))?;
                    ensure!(!self.lighting.sleeping(target), lighting_power::PAUSED);
                    let l = self.link.as_mut().context("Mouse disconnected")?;
                    let mut scope = request.scope(connection.pid, unit, Some(expected));
                    self.live.brightness_slot(l, &mut scope)?;
                    ensure!(current(), "The request expired. Confirm again.");
                    self.games.stop_target(target);
                    self.live.stop_game(l, target)?;
                    crate::link::with_shortcut_write(pid, guard(), || {
                        if let Some(n) = self.live.brightness(
                            l,
                            target,
                            self.power.0,
                            scope,
                            &mut self.global,
                        )? {
                            return Ok(n);
                        }
                        self.lighting.brightness(l, target, scope, &mut self.global)
                    })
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
        for (&pid, &(unit, slot)) in &request.targets.products {
            if !self.device_lighting_allowed(pid) {
                continue;
            }
            let result = (|| {
                ensure!(current(), "The request expired. Confirm again.");
                ensure!(scenes::adaptive::candidate(pid), "No live lighting channel");
                let scope = self.catalog_lighting_scope(pid, Some(unit))?;
                ensure!(
                    !self.adaptive.power_preparing() || self.adaptive.sleep_rule(pid).is_none(),
                    lighting_power::PAUSED
                );
                ensure!(
                    !managed.contains_key(&pid),
                    "The power source rule controls brightness."
                );
                self.yield_game_pid(pid)?;
                scope.run(|| {
                    crate::link::with_shortcut_write(pid, guard(), || {
                        self.adaptive.brightness(
                            &mut self.panels,
                            &self.radios,
                            &mut self.global,
                            request.scope(pid, unit, slot),
                        )
                    })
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
    mod buttons;
    mod dial;
    mod games;
    mod headsets;
    mod power;
    #[test]
    fn device_lighting_reconciliation_preserves_other_arrivals() {
        let a = Unit::new(0x025d, b"keyboard", 1);
        let b = Unit::new(0x0f1f, b"accessory", 2);
        let policy = scenes::DeviceLighting::default();
        scenes::with_device_lighting(policy.clone(), || {
            let mut session = Session {
                usb: vec![a.pid, b.pid],
                arrivals: [(a.pid, a), (b.pid, b)].into(),
                ..Default::default()
            };
            session.reconcile_device_lighting();
            policy.update(&[a.folder()].into()).unwrap();
            session.reconcile_device_lighting();
            assert!(!session.device_lighting_allowed(a.pid));
            assert!(session.device_lighting_allowed(b.pid));
            let blocked = Arc::default();
            temporary_device_lighting(a.pid, &blocked, || panic!("paused device restoration"))
                .unwrap();
            temporary_device_lighting(b.pid, &blocked, || Ok(())).unwrap();
            let next = Unit::new(a.pid, b"keyboard", 3);
            session.arrivals.insert(a.pid, next);
            session.reconcile_device_lighting();
            assert!(!session.device_lighting_allowed(a.pid));
            let replacement = Unit::new(a.pid, b"different keyboard", 4);
            session.arrivals.insert(a.pid, replacement);
            session.reconcile_device_lighting();
            assert!(session.device_lighting_allowed(a.pid));
        });
    }

    #[test]
    fn starting_and_stopping_rules_never_acquires_a_later_arrival() {
        for pid in [0x025d, 0x0527, 0x0560, 0x052c, 0x052d] {
            let unit = Unit::new(pid, b"lighting device", 1);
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
                    job: Job::LightingRule(scenes::adaptive::Request {
                        pid,
                        target,
                        scene: None,
                    }),
                    arrival: None,
                };
                session.arrivals.insert(pid, unit);
                assert!(!session.current_request(&request));
                request.arrival = Some(unit);
                assert!(session.current_request(&request));
                if crate::catalog::nxp::known(pid) {
                    session.usb.push(pid ^ 1);
                    assert!(!session.current_request(&request));
                    session.usb.pop();
                }
                session
                    .arrivals
                    .insert(pid, Unit::new(pid, b"lighting device", 2));
                assert!(!session.current_request(&request));
                session.arrivals.clear();
                assert!(!session.current_request(&request));
            }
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

    use crate::studio::quick::Area as ScreenArea;

    const SCREEN: ScreenArea = ScreenArea([0, 0, 100, 100]);
    fn ambient_pair() -> Result<(Session, Group)> {
        let mut link = crate::live_effects::LiveEffects::lit_mock()?;
        let slot = link.slot()?;
        let targets = scenes::ambient_layers(
            &Default::default(),
            SCREEN,
            &scenes::AmbientOptions {
                dedicated: [(Output::Mouse, [-500, 0]), (Output::Dock, [500, 0])].into(),
                ..Default::default()
            },
        )?;
        let group = Group {
            pid: DOCK,
            slot,
            token: 17,
            targets,
            replacing: Default::default(),
            panels: Default::default(),
            start: Instant::now(),
        };
        let mut session = Session {
            link: Some(link),
            observed_slot: Some(slot),
            ..Default::default()
        };
        session.usb.push(DOCK);
        session.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 1));
        Ok((session, group))
    }

    #[test]
    fn ambient_requires_the_same_live_dedicated_arrival_and_all_lighting_owners() -> Result<()> {
        let (mut session, group) = ambient_pair()?;
        let arrivals = session.arrivals.clone();
        session.check_screen_group(&group, &arrivals)?;
        session.usb.clear();
        assert!(session.check_screen_group(&group, &arrivals).is_err());
        session.usb.push(DOCK);
        for stale in [
            Unit::new(DOCK, b"dock", 2),
            Unit::paired(DOCK, b"dock"),
            Unit::new(WIRED, b"mouse", 1),
        ] {
            session.arrivals.insert(DOCK, stale);
            assert!(session.check_screen_group(&group, &arrivals).is_err());
            if stale.pid != DOCK || stale.bluetooth {
                assert!(
                    session
                        .check_screen_group(&group, &session.arrivals)
                        .is_err()
                );
            }
        }
        session.arrivals.clone_from(&arrivals);
        session.observed_slot = None;
        assert!(session.check_screen_group(&group, &arrivals).is_err());
        session.observed_slot = Some(group.slot);
        #[cfg(windows)]
        for owner in [DOCK, DONGLE] {
            session.owners.insert(owner, Owner::Windows);
            assert!(session.check_screen_group(&group, &arrivals).is_err());
            session.owners.insert(owner, Owner::Unverified);
            assert!(session.check_screen_group(&group, &arrivals).is_err());
            session.owners.insert(owner, Owner::App);
        }
        session.check_screen_group(&group, &arrivals)?;
        session.manage_lighting(false);
        assert!(session.check_screen_group(&group, &arrivals).is_err());
        Ok(())
    }

    #[test]
    fn only_a_fresh_replacement_can_take_over_a_screen_group() -> Result<()> {
        let (mut session, group) = ambient_pair()?;
        let arrivals = session.arrivals.clone();
        let mut batch = AmbientBatch::solid(group.token, SCREEN, [73; 3]);
        session.play_group_in(group.clone(), &arrivals, &mut batch)?;
        let mut next = group;
        next.replacing = session.scene_tokens();
        let start = |s: &mut Session, g| s.before_lighting_change(&Job::Scene(g, arrivals.clone()));
        assert!(start(&mut session, next.clone()).is_err());
        next.token += 1;
        let mut stale = next.clone();
        stale.replacing.remove(&Output::Dock);
        assert!(start(&mut session, stale).is_err());
        assert_eq!(session.scene_tokens(), next.replacing);

        start(&mut session, next.clone())?;
        let mut batch = AmbientBatch::solid(next.token, SCREEN, [107; 3]);
        session.play_group_in(next.clone(), &arrivals, &mut batch)?;
        assert_eq!(
            session.scene_tokens(),
            [(Output::Mouse, next.token), (Output::Dock, next.token)].into()
        );
        let link = session.link.as_mut().unwrap();
        for id in [1, DOCK_ZONE] {
            assert_eq!(link.read_light_raw(id, 0)?.0.rgb, [107; 3]);
        }
        Ok(())
    }

    #[test]
    fn stale_dial_route_or_profile_cannot_interrupt_a_new_mouse_and_dock_capture() -> Result<()> {
        let (mut session, group) = ambient_pair()?;
        let arrivals = session.arrivals.clone();
        let mut batch = AmbientBatch::solid(group.token, SCREEN, [73; 3]);
        session.play_group_in(group.clone(), &arrivals, &mut batch)?;
        for (pid, slot) in [(WIRED, group.slot), (group.pid, group.slot + 1)] {
            let mut turns = Turns::default();
            turns.push(backlight::Action::Toggle);
            let report = session.global_brightness(Request {
                targets: Targets {
                    dedicated: Some((pid, slot, arrivals[&DOCK])),
                    ..Default::default()
                },
                turns,
            });
            assert!(report.applied.is_empty());
            assert!(!report.errors.is_empty());
        }
        let mut next = AmbientBatch::solid(group.token, SCREEN, [107; 3]);
        next.advance(std::time::Duration::from_secs(1));
        let link = session.link.as_mut().unwrap();
        session
            .live
            .tick_in(link, None, &Default::default(), &mut next)?;
        for id in [1, DOCK_ZONE] {
            assert_eq!(link.read_light_raw(id, 0)?.0.rgb, [107; 3]);
        }
        Ok(())
    }

    #[test]
    fn stop_only_reaches_the_requested_output_and_detach_never_restores_it() -> Result<()> {
        let (mut session, group) = ambient_pair()?;
        let arrivals = session.arrivals.clone();
        let mut batch = AmbientBatch::solid(group.token, SCREEN, [73; 3]);
        session.play_group_in(group.clone(), &arrivals, &mut batch)?;
        assert_eq!(session.scene_tokens().len(), 2);
        assert!(
            session
                .play_group_in(group.clone(), &arrivals, &mut batch)
                .is_err()
        );
        session.stop_group(group.token + 1, None)?;
        session.stop_group(group.token, Some(Output::Product(0x26c)))?;
        assert_eq!(session.scene_tokens().len(), 2);
        session.stop_group(group.token, Some(Output::Dock))?;
        assert_eq!(
            session.scene_tokens(),
            [(Output::Mouse, group.token)].into()
        );
        let link = session.link.as_mut().unwrap();
        assert_eq!(link.read_light_raw(DOCK_ZONE, 0)?.0.rgb, [4, 5, 6]);
        assert_eq!(link.read_light_raw(1, 0)?.0.rgb, [73; 3]);
        session.retain_lighting(&[]);
        assert!(session.scene_tokens().is_empty());
        assert_eq!(
            session.link.as_mut().unwrap().read_light_raw(1, 0)?.0.rgb,
            [73; 3]
        );
        Ok(())
    }

    #[test]
    fn reconnect_lighting_yields_to_ambient_then_honors_an_opt_out() -> Result<()> {
        let (mut session, group) = ambient_pair()?;
        let arrivals = session.arrivals.clone();
        let mut batch = AmbientBatch::solid(group.token, SCREEN, [73; 3]);
        session.play_group_in(group.clone(), &arrivals, &mut batch)?;
        let playing = session.scene_tokens();
        for target in [Target::Mouse, Target::Dock] {
            let job = Job::Edit(
                DOCK,
                if target == Target::Dock {
                    EditTarget::Dock(group.slot)
                } else {
                    EditTarget::Live(Slot::named(group.slot, "Default"))
                },
                Area::Lights,
                Box::new(Profile {
                    target,
                    ..Default::default()
                }),
                Fields {
                    restoring: true,
                    ..Default::default()
                },
            );
            assert!(session.before_lighting_change(&job).is_err());
            assert_eq!(session.scene_tokens(), playing);
        }
        session.manage_lighting(false);
        assert!(session.scene_tokens().is_empty());
        session.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
        let request = Job::StartupScene(group, session.arrivals.clone(), None);
        assert!(session.before_lighting_change(&request).is_err());
        session.restore()?;
        for id in [1, DOCK_ZONE] {
            let light = session.link.as_mut().unwrap().read_light_raw(id, 0)?;
            assert_eq!(light.0.rgb, [73; 3]);
        }
        Ok(())
    }

    #[test]
    fn opt_out_during_dedicated_scene_stop_does_not_restore_either_live_zone() -> Result<()> {
        use crate::link::Transport;
        struct RevokeOnRead(Box<dyn Transport>, Arc<AtomicBool>);
        impl Transport for RevokeOnRead {
            fn send(&mut self, report: &[u8; 90]) -> Result<()> {
                assert!(report[7] >= 128, "write after opt-out");
                self.0.send(report)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.1.store(true, Ordering::Release);
                self.0.recv()
            }
        }
        let (mut session, group) = ambient_pair()?;
        let arrivals = session.arrivals.clone();
        let mut batch = AmbientBatch::solid(group.token, SCREEN, [73; 3]);
        session.play_group_in(group.clone(), &arrivals, &mut batch)?;
        let mut link = session.link.take().unwrap();
        link.io = Box::new(RevokeOnRead(link.io, session.lighting_revoked.clone()));
        session.link = Some(link);
        let Reply::Scene(Err(reason)) = session.dispatch(Job::StopScene(group.token, None))? else {
            panic!("expected interrupted scene");
        };
        assert_eq!(reason, scenes::MANAGEMENT_DISABLED);
        assert!(session.lighting_disabled && session.scene_tokens().is_empty());
        session.restore()?;
        for id in [1, DOCK_ZONE] {
            assert_eq!(
                session.link.as_mut().unwrap().read_light_raw(id, 0)?.0.rgb,
                [73; 3]
            );
        }
        Ok(())
    }

    #[test]
    fn ambient_rejects_a_different_receiver_behind_the_same_logical_mouse() -> Result<()> {
        use crate::link::Transport;
        struct Radio(u16);
        impl Transport for Radio {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                Some((self.0, false))
            }
            fn send(&mut self, _: &[u8; 90]) -> Result<()> {
                panic!("unexpected live report")
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                panic!("unexpected reply")
            }
        }
        let (mut session, mut group) = ambient_pair()?;
        group.targets.remove(&Output::Dock);
        group.pid = DONGLE;
        let receiver = crate::pairing::HYPERPOLLING;
        let unit = Unit::new(receiver, b"adapter", 1);
        session.link = Some(Link {
            pid: DONGLE,
            io: Box::new(Radio(receiver)),
        });
        session.usb = vec![receiver];
        session.radios.insert(DONGLE, receiver);
        session.arrivals = [(receiver, unit)].into();
        let checked = [(DONGLE, unit)].into();
        session.check_screen_group(&group, &checked)?;
        #[cfg(windows)]
        {
            session.owners.insert(receiver, Owner::Windows);
            assert!(session.check_screen_group(&group, &checked).is_err());
            session.owners.insert(receiver, Owner::App);
        }
        session.link.as_mut().unwrap().io = Box::new(Radio(crate::pairing::DOCK_PRO));
        assert!(session.check_screen_group(&group, &checked).is_err());
        Ok(())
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
    fn opt_out_during_cleanup_keeps_the_non_lighting_part_of_a_job() -> Result<()> {
        let mut link = crate::simulation::mock(false);
        let blocked = Arc::new(AtomicBool::new(false));
        let before = link.read_light_raw(1, 0)?;
        temporary_lighting(&blocked, || {
            blocked.store(true, Ordering::Release);
            link.set(15, 4, 3, &[0, 1, 29])
        })?;
        assert_eq!(link.read_light_raw(1, 0)?, before);
        temporary_lighting(&blocked, || panic!("late restoration"))?;
        link.set(7, 1, 1, &[21])?;
        assert_eq!(link.get(7, 1, 1, &[])?, [21]);
        Ok(())
    }

    #[test]
    fn opt_out_during_a_frame_drops_the_result_and_keeps_unrelated_jobs_available() -> Result<()> {
        let mut session = Session {
            link: Some(crate::simulation::mock(false)),
            ..Default::default()
        };
        let blocked = session.lighting_revoked.clone();
        let result = session.managed_lighting(|s| {
            let link = s.link.as_mut().unwrap();
            link.set(15, 4, 3, &[0, 1, 20]).unwrap();
            blocked.store(true, Ordering::Release);
            assert!(link.set(15, 4, 3, &[0, 1, 99]).is_err());
            assert_eq!(link.get(15, 4, 3, &[0, 1]).unwrap(), [0, 1, 20]);
        });
        assert!(result.is_none() && session.lighting_disabled);
        let link = session.link.as_mut().unwrap();
        link.set(7, 1, 1, &[21])?;
        assert_eq!(link.get(7, 1, 1, &[])?, [21]);
        session.lighting_revoked = Arc::default();
        session.manage_lighting(true);
        session
            .managed_lighting(|s| s.link.as_mut().unwrap().set(15, 4, 3, &[0, 1, 29]))
            .unwrap()?;
        assert_eq!(
            session.link.as_mut().unwrap().get(15, 4, 3, &[0, 1])?,
            [0, 1, 29]
        );
        Ok(())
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
    fn dedicated_brightness_checks_both_windows_owners_and_receiver_arrival() -> Result<()> {
        let (mut session, group) = ambient_pair()?;
        let unit = session.arrivals[&DOCK];
        let req = || {
            let mut turns = Turns::default();
            turns.push(backlight::Action::Toggle);
            Request {
                targets: Targets {
                    dedicated: Some((group.pid, group.slot, unit)),
                    ..Default::default()
                },
                turns,
            }
        };
        let levels = |session: &mut Session| {
            let link = session.link.as_mut().unwrap();
            [1, DOCK_ZONE].map(|id| link.read_light_raw(id, 0).unwrap())
        };
        let original = levels(&mut session);
        #[cfg(windows)]
        for owner in [DONGLE, DOCK] {
            for state in [Owner::Windows, Owner::Unverified] {
                session.owners.insert(owner, state);
                let report = session.global_brightness(req());
                assert!(report.applied.is_empty(), "{owner:04x} {state:?}");
                assert_eq!(levels(&mut session), original);
            }
            session.owners.insert(owner, Owner::App);
        }
        session.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
        assert!(session.global_brightness(req()).applied.is_empty());
        assert_eq!(levels(&mut session), original);
        session.arrivals.insert(DOCK, unit);
        assert_eq!(session.global_brightness(req()).applied.len(), 2);
        assert_ne!(levels(&mut session), original);
        Ok(())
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
        let unit = Unit::new(route(pid).pid, b"source", 1);
        let mut session = Session {
            link: Some(l),
            usb: vec![unit.pid],
            arrivals: [(unit.pid, unit)].into(),
            ..Default::default()
        };
        let req = |n| {
            let mut turns = Turns::default();
            assert!(turns.push(backlight::Action::Toggle));
            Request {
                targets: Targets {
                    dedicated: Some((pid, n, unit)),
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
