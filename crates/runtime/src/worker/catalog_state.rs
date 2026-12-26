//! Each multi-profile HID device keeps its verified connection. Reading
//! another product must not transfer an authorization or end a polling rule.
//! Other backends (for example cameras) keep their single editor lifetime.
use super::*;
use crate::catalog::listening::{Field as Audio, Guarded as Latency};
use crate::catalog::system::{self, banks::Supply, follow};
use crate::catalog::{PRODUCTS, Session as Editor, onboard, polling::Guarded, units};

#[derive(Default)]
pub(super) struct Devices {
    other: Editor,
    pub screens: BTreeMap<u16, system::screen::Service>,
    linked: BTreeMap<u16, Editor>,
    pub(super) local: BTreeMap<u16, side_buttons::Applied>,
    policies: BTreeMap<(u16, u8), Guarded>,
    turns: Vec<crate::catalog::turn::Switch>,
    latency: BTreeMap<u16, Latency>,
    gaming: BTreeMap<u16, crate::catalog::gaming::Rule>,
    inputs: GamingInputs,
    power: BTreeMap<u16, follow::Rule>,
    cooling: BTreeMap<u16, system::cooling::session::Rule>,
    fans: BTreeMap<u16, crate::catalog::vent::session::Rule>,
    game: bool,
    presets: crate::catalog::game_audio::Bank,
}

// Input listeners may temporarily own the same HID endpoint as Gaming Mode.
// Pin the arrival at acquisition, never a queued write or past foreground state.
#[derive(Default)]
struct GamingInputs(BTreeMap<u16, Option<units::Unit>>);
impl GamingInputs {
    fn update(
        &mut self,
        held: impl Iterator<Item = u16>,
        arrival: impl Fn(u16) -> Option<units::Unit>,
    ) -> BTreeMap<u16, Option<units::Unit>> {
        let mut released = std::mem::take(&mut self.0);
        for pid in held {
            let initial = released.remove(&pid).unwrap_or_else(|| arrival(pid));
            self.0.insert(pid, initial);
        }
        released
    }
    fn held(&self, pid: u16) -> bool {
        self.0.contains_key(&pid)
    }
    fn target(&self, pid: u16, fullscreen: bool, game: bool, full: Option<bool>) -> Option<bool> {
        if self.held(pid) {
            None
        } else if fullscreen {
            full
        } else {
            Some(game)
        }
    }
    fn can_resume(
        initial: Option<units::Unit>,
        current: Option<units::Unit>,
        present: impl FnOnce(units::Unit) -> bool,
    ) -> bool {
        initial == current && initial.is_some_and(present)
    }
}

// Stop one device or drain all devices in key order. Take ownership before
// restoring settings so a failed restore cannot leave a stale active rule.
fn take_rule<T>(rules: &mut BTreeMap<u16, T>, only: Option<u16>) -> Option<(u16, T)> {
    match only {
        Some(pid) => rules.remove_entry(&pid),
        None => rules.pop_first(),
    }
}

impl Devices {
    pub(super) fn forget_power_lighting(&mut self) {
        self.power.clear();
    }
    pub fn get(&mut self, pid: u16) -> &mut Editor {
        if pid == crate::catalog::hanbo::PID
            || system::dual_power(pid)
            || Audio::Latency.supported(pid)
            || PRODUCTS
                .get(&pid)
                .and_then(crate::catalog::gaming::control)
                .is_some()
            || crate::catalog::turn::capable(pid)
            || onboard::spec(pid).is_some_and(|s| s.slots > 1)
            || PRODUCTS.get(&pid).is_some_and(|p| p.switching())
        {
            self.linked.entry(pid).or_default()
        } else {
            &mut self.other
        }
    }
    pub fn game_presets(
        &mut self,
        request: crate::catalog::game_audio::Request,
        routes: &crate::pairing::radio::Routes,
    ) -> Vec<crate::catalog::game_audio::Report> {
        let list = self.presets.select(request, routes);
        for report in &list {
            report.refresh(self.get(report.pid));
        }
        list
    }
    pub fn restore_settings(
        &mut self,
        mut request: crate::catalog::restore::Request,
        master: crate::catalog::units::Unit,
        radios: &crate::pairing::radio::Routes,
        lighting: bool,
        activated: &mut Option<Status>,
    ) -> Result<usize> {
        use crate::catalog::{Change, Control};
        let pid = request.unit.pid;
        if !lighting || self.power.contains_key(&pid) {
            request.skip_lighting();
        }
        let rules = request.rules.clone();
        let unit = request.unit;
        if rules.activate_polling {
            *activated = self.activate_profile_rate(unit, master, radios, &rules)?;
            return Ok(0);
        }
        // A switching rule owns both the temporary rate and any separately
        // confirmed desktop selector. Never restore the same fields twice.
        if rules.polling.is_some() {
            request.skip_polling();
        }
        let count = request.restore(master, radios, |control| {
            self.presets.requested(pid, control)
                || !control.rates_for(pid).is_empty() && self.policies.keys().any(|k| k.0 == pid)
                || matches!(control, Control::GameMode { .. } | Control::BladeGame)
                    && self.gaming.contains_key(&pid)
                || control == Control::Listening(Audio::Latency) && self.latency.contains_key(&pid)
                || matches!(control, Control::Dpi { .. } | Control::Stages { .. })
                    && self.local.contains_key(&pid)
        })?;
        let polling = rules.polling.filter(|_| {
            let slot = rules.slot.as_ref().map_or(0, |s| s.id);
            !self.policies.contains_key(&(pid, slot))
        });
        let game = rules.game.filter(|(c, _)| {
            !self.presets.requested(pid, *c)
                && !self.gaming.contains_key(&pid)
                && !self.latency.contains_key(&pid)
        });
        if polling.is_some() {
            *activated = self.activate_profile_rate(unit, master, radios, &rules)?;
        }
        if game.is_none() {
            return Ok(count);
        }
        // The temporary rule must own the editor that ticks it. Never
        // resume it from an old UI reading or an unrelated profile.
        let editor = self.get(pid);
        let rows = editor.read_via(pid, radios)?;
        if let Some(slot) = rules.slot.as_ref() {
            anyhow::ensure!(
                editor.observed_key().as_ref() == Some(slot),
                "Profile changed before resuming rules"
            );
        }
        if let Some((control, next)) = game {
            let previous = rows
                .iter()
                .find(|(c, _)| *c == control)
                .and_then(|(_, v)| v.as_ref().ok())
                .copied()
                .context("Read the current game setting before resuming")?;
            if previous != next {
                self.select_audio(Change {
                    pid,
                    control,
                    previous,
                    next,
                })?;
            }
        }
        Ok(count)
    }
    fn activate_profile_rate(
        &mut self,
        unit: crate::catalog::units::Unit,
        master: crate::catalog::units::Unit,
        radios: &crate::pairing::radio::Routes,
        rules: &crate::catalog::restore::Rules,
    ) -> Result<Option<Status>> {
        let pid = unit.pid;
        anyhow::ensure!(
            master.endpoint(pid) == unit && radios.get(&pid).copied().unwrap_or(pid) == master.pid,
            "Device connection changed"
        );
        let key = (pid, rules.slot.as_ref().map_or(0, |s| s.id));
        let desired = rules.polling.or_else(|| {
            rules.desktop_polling.map(|hz| Rule {
                pid,
                desktop: hz,
                fullscreen: hz,
            })
        });
        if desired.is_none() && !self.policies.contains_key(&key) {
            return Ok(None);
        }
        // Capture the foreground before choosing a rate. No focus debounce
        // or intermediate desktop restore on an approved profile switch.
        let full = if rules.polling.is_some() {
            foreground::polling_active()
                .context("Full-screen detection unavailable")?
                .0
        } else {
            false
        };
        // Revalidate using a fresh editor. read_via clears its target first;
        // a transient open/read error must not destroy the running editor.
        let mut fresh = Editor::default();
        crate::catalog::units::Scope::Device(master).run(|| fresh.read_via(pid, radios))?;
        *self.get(pid) = fresh;
        let previous = self.policies.remove(&key);
        let policy =
            crate::catalog::units::Scope::Device(master).run(|| -> Result<Option<Guarded>> {
                let editor = self.get(pid);
                // Guarded verifies the full profile identity before any write.
                // A stop without a replacement must verify the same target.
                if desired.is_none() {
                    anyhow::ensure!(
                        editor.observed_key() == rules.slot,
                        "The active slot no longer matches this profile"
                    );
                }
                if let Some(old) = &previous {
                    old.verify_handover(editor)?;
                }
                if let Some(rule) = desired {
                    let policy = Guarded::activate(
                        editor,
                        rule,
                        full,
                        rules.desktop_polling == Some(rule.desktop),
                        rules.slot.as_ref(),
                    );
                    match policy {
                        Ok(policy) => Ok(rules.polling.map(|_| policy)),
                        Err(error) => {
                            // Never retry the write. Recover the old rule
                            // only if a fresh read still proves ownership.
                            if let Some(old) = previous
                                && old.verify_handover(editor).is_ok()
                            {
                                self.policies.insert(key, old);
                            }
                            Err(error)
                        }
                    }
                } else {
                    // No approved incoming rate: safely retire the old rule
                    // without granting writes to an unconfirmed local draft.
                    if let Some(old) = previous {
                        old.finish(editor)?;
                    }
                    Ok(None)
                }
            })?;
        Ok(policy.map(|policy| {
            let status = policy.status();
            self.policies.insert(key, policy);
            status
        }))
    }

    pub fn select_audio(&mut self, change: crate::catalog::Change) -> Result<()> {
        if matches!(
            change.control,
            crate::catalog::Control::GameMode { .. } | crate::catalog::Control::BladeGame
        ) {
            let pid = change.pid;
            let game = if change.next == crate::catalog::Value::FullscreenOnly {
                // Do not replace an existing rule or write a guessed state
                // when the foreground query fails.
                foreground::polling_active()
                    .map(|(full, _)| full)
                    .context("Could not read fullscreen state. Try again.")?
            } else {
                self.game
            };
            let prior = self.gaming.remove(&pid);
            match crate::catalog::gaming::Rule::select(self.get(pid), prior, change, game) {
                Ok(rule) => {
                    if let Some(rule) = rule {
                        self.gaming.insert(pid, rule);
                    }
                    return Ok(());
                }
                Err(error) => {
                    if let Some(rule) = prior
                        && rule.verify_current(self.get(pid)).is_ok()
                    {
                        self.gaming.insert(pid, rule);
                    }
                    return Err(error);
                }
            }
        }
        if change.control != crate::catalog::Control::Listening(Audio::Latency) {
            self.get(change.pid).apply(change)?;
            self.presets.manual(change.pid, change.control);
            return Ok(());
        }
        let pid = change.pid;
        let prior = self.latency.remove(&pid);
        let game = self.game;
        match Latency::select(self.get(pid), prior, change, game) {
            Ok(rule) => {
                if let Some(rule) = rule {
                    self.latency.insert(pid, rule);
                }
                Ok(())
            }
            Err(error) => {
                if let Some(rule) = prior
                    && rule.verify_current(self.get(pid)).is_ok()
                {
                    self.latency.insert(pid, rule);
                }
                Err(error)
            }
        }
    }
    pub fn overlay_audio(&mut self, pid: u16, rows: &mut crate::catalog::Readings) {
        if let Some(rule) = self.gaming.get(&pid).copied()
            && !rule.overlay(self.get(pid), rows)
        {
            self.gaming.remove(&pid);
        }
        if self.latency.get(&pid).is_some_and(|r| !r.overlay(rows)) {
            self.latency.remove(&pid);
        }
    }
    pub fn input_leases(
        &mut self,
        held: impl Iterator<Item = u16>,
        arrivals: &BTreeMap<u16, units::Unit>,
        routes: &crate::pairing::radio::Routes,
        send: &impl Fn(Reply),
    ) {
        let arrival = |pid| arrivals.get(routes.get(&pid).unwrap_or(&pid)).copied();
        for (pid, initial) in self.inputs.update(held, arrival) {
            if !self.gaming.contains_key(&pid) {
                continue;
            }
            // A release can precede the next inventory tick. Verify the exact
            // USB arrival again without selecting a new device by product ID.
            if !GamingInputs::can_resume(initial, arrival(pid), |unit| {
                units::Scope::Device(unit)
                    .run(units::discover)
                    .is_ok_and(|found| found.arrivals.get(&unit.pid) == Some(&unit))
            }) {
                self.gaming.remove(&pid);
                Self::gaming_stopped(pid, "Device connection changed", send);
            }
        }
    }
    fn gaming_stopped(pid: u16, e: impl std::fmt::Display, send: &impl Fn(Reply)) {
        let message = format!("Gaming Mode stopped. Read controls again. {e:#}");
        send(Reply::Controls(pid, Err(message.clone())));
        send(Reply::Error(message));
    }
    fn transition_gaming(&mut self, full: Option<bool>, send: &impl Fn(Reply)) {
        self.gaming.retain(|&pid, rule| {
            let Some(active) = self.inputs.target(pid, rule.fullscreen(), self.game, full) else {
                return true;
            };
            if !rule.needs_transition(active) {
                return true;
            }
            // Use only the existing editor. Rule::transition still verifies
            // the active slot and previous indicator before each write.
            let result = self
                .linked
                .get_mut(&pid)
                .context("Read Gaming Mode again")
                .and_then(|session| rule.transition(session, active));
            if let Err(e) = result {
                Self::gaming_stopped(pid, e, send);
                return false;
            }
            true
        });
    }
    pub fn audio_games(&mut self, game: bool, send: &impl Fn(Reply)) {
        if self.game == game {
            return;
        }
        self.game = game;
        self.transition_gaming(None, send);
        for (pid, mut rule) in std::mem::take(&mut self.latency) {
            match rule.transition(self.get(pid), game) {
                Ok(()) => {
                    self.latency.insert(pid, rule);
                }
                Err(e) => {
                    let reason = format!(
                        "Smart Switcher stopped. Refresh headset {pid:04X} to continue. {e:#}"
                    );
                    send(Reply::Controls(pid, Err(reason.clone())));
                    send(Reply::Error(reason));
                }
            }
        }
    }
    pub fn battery(
        &mut self,
        pid: u16,
        routes: &crate::pairing::radio::Routes,
    ) -> Result<(u8, bool)> {
        self.linked
            .get_mut(&pid)
            .unwrap_or(&mut self.other)
            .battery(pid, routes)
    }
    pub fn forget_removed(&mut self, connected: &[u16]) {
        self.presets.retain(connected);
        self.local.retain(|pid, _| connected.contains(pid));
        self.linked.retain(|pid, _| connected.contains(pid));
        self.gaming.retain(|pid, _| connected.contains(pid));
        self.latency.retain(|pid, _| connected.contains(pid));
        self.power.retain(|pid, _| connected.contains(pid));
        self.cooling.retain(|pid, _| connected.contains(pid));
        self.fans.retain(|pid, _| connected.contains(pid));
        self.policies.retain(|(pid, _), _| connected.contains(pid));
        self.turns
            .retain(|s| connected.contains(&s.rule.target.pid));
        self.screens.retain(|pid, service| {
            service.forget(connected);
            connected.contains(pid) || service.running().is_some()
        });
        self.other.forget_removed(connected);
    }
    fn status(&self, pid: u16) -> Vec<Status> {
        self.policies
            .range((pid, 0)..=(pid, 255))
            .map(|(_, p)| p.status())
            .collect()
    }
    pub fn reply(&self, pid: u16, message: String) -> Reply {
        Reply::Polling(pid, self.status(pid), message)
    }
    pub fn inspected(&mut self, pid: u16, explicit: bool, send: &impl Fn(Reply)) {
        let editor = if explicit {
            self.get(pid)
        } else if let Some(session) = self.linked.get_mut(&pid) {
            session
        } else {
            return;
        };
        let observed = editor.observed();
        let key = if explicit && let Some((device, slot)) = observed {
            let key = editor.observed_key();
            send(Reply::CatalogSlot(device, slot, key.clone()));
            key
        } else {
            None
        };
        let bank = (pid, observed.map_or(0, |(_, slot)| slot));
        let (Some(policy), Some(session)) = (self.policies.get(&bank), self.linked.get(&pid))
        else {
            return;
        };
        let checked = if explicit {
            policy.check_inspection(session, key.as_ref())
        } else {
            policy.check_readings(session)
        };
        if let Err(error) = checked {
            self.policies.remove(&bank);
            // Publish the removal before Controls replaces the editor rows.
            // A polling error status would invalidate them and request a reread.
            send(self.reply(pid, String::new()));
            send(Reply::Error(format!("Smart Polling stopped. {error:#}")));
        }
    }
    pub fn start(&mut self, rule: Rule, slot: Option<&Slot>) -> Result<()> {
        let reviewed = (rule.pid, slot.map_or(0, |key| key.id));
        anyhow::ensure!(
            !self.policies.contains_key(&reviewed),
            "Stop switching on this profile first."
        );
        let policy = Guarded::start_reviewed(self.get(rule.pid), rule, slot)?;
        let key = (rule.pid, policy.status().slot);
        anyhow::ensure!(
            key == reviewed,
            "Active polling profile changed. Read controls again"
        );
        anyhow::ensure!(
            !self.policies.contains_key(&key),
            "Stop switching on this profile first."
        );
        self.policies.insert(key, policy);
        Ok(())
    }
    pub fn revise_rate(&mut self, expected: Status, rule: Rule, full: bool) -> Result<()> {
        let key = (expected.rule.pid, expected.slot);
        let policy = self
            .policies
            .get_mut(&key)
            .context("Smart Polling is no longer active")?;
        anyhow::ensure!(
            policy.status().rule == expected.rule,
            "Smart Polling settings changed"
        );
        let session = self.linked.get_mut(&key.0).context("Disconnected")?;
        if let Err(e) = policy.revise(session, rule, full) {
            // Do not restore or retry after an uncertain device write.
            self.policies.remove(&key);
            return Err(e.context("Smart Polling stopped. Check the current rate"));
        }
        Ok(())
    }
    pub fn stop(&mut self, pid: u16, slot: u8) -> Result<()> {
        if let Some(policy) = self.policies.remove(&(pid, slot)) {
            policy.finish(self.get(pid))?;
        }
        Ok(())
    }
    pub fn stop_all(&mut self, only: Option<u16>, send: &impl Fn(Reply)) -> Result<()> {
        let keys = self
            .policies
            .keys()
            .copied()
            .filter(|(pid, _)| only.is_none_or(|target| *pid == target))
            .collect::<Vec<_>>();
        let mut result = self.pause_turns(only);
        for report in self.presets.stop(only) {
            report.refresh(self.get(report.pid));
            if let Err(e) = report.result {
                result = Err(anyhow::anyhow!(e));
            }
        }
        let hanbo = crate::catalog::hanbo::PID;
        if only.is_none_or(|id| id == hanbo)
            && let Some(c) = self.linked.get_mut(&hanbo)
            && let Err(e) = c.cooler_tick(true)
        {
            result = Err(e);
        }
        for (pid, status) in self.screens.values_mut().filter_map(|s| s.stop(only)) {
            if let Err(message) = &status {
                result = Err(anyhow::anyhow!("{message}"));
            }
            send(Reply::ScreenStatus(pid, status.map(Box::new)));
        }
        while let Some((_, rule)) = take_rule(&mut self.fans, only) {
            if let Err(e) = rule.stop() {
                result = Err(e);
            }
        }
        while let Some((_, rule)) = take_rule(&mut self.cooling, only) {
            if let Err(e) = rule.stop() {
                result = Err(e);
            }
        }
        while let Some((pid, mut rule)) = take_rule(&mut self.power, only) {
            if let Err(e) = rule.restore(self.get(pid)) {
                result = Err(e);
            }
        }
        while let Some((pid, rule)) = take_rule(&mut self.gaming, only) {
            if let Err(e) = rule.finish(self.get(pid)) {
                result = Err(e.context("Could not restore Gaming Mode"));
            }
        }
        while let Some((pid, rule)) = take_rule(&mut self.latency, only) {
            if let Err(e) = rule.finish(self.get(pid)) {
                result = Err(e.context("Could not restore headset latency"));
            }
        }
        for (pid, slot) in keys {
            let message = match self.stop(pid, slot) {
                Ok(()) => String::new(),
                Err(e) => {
                    let message = format!("Smart Polling stopped. Check the desktop rate. {e:#}");
                    result = Err(e);
                    message
                }
            };
            send(self.reply(pid, message));
        }
        result
    }
    // A deliberate selector change is an opportunity to restore the desktop
    // rate before leaving a slot. No writes are made to inactive profiles.
    pub fn prepare(&mut self, job: &Job, send: &impl Fn(Reply)) -> Result<()> {
        use crate::catalog::{Value, onboard::Request as R};
        if let Job::Change(c) = job
            && c.control == crate::catalog::Control::PerformanceMode
        {
            anyhow::ensure!(
                !self.cooling.contains_key(&c.pid),
                "Stop the current fan rule before changing the performance mode."
            );
        }
        let changed = match job {
            Job::Switch(t) if !t.mouse => Some(t.pid),
            Job::Memory(R::Activate(inv, ..)) => Some(inv.pid),
            Job::Memory(R::Store(plan)) => Some(plan.source.pid),
            Job::Button(t, Some(_)) => Some(t.pid),
            Job::StoreButton(review) => Some(review.target().pid),
            _ => None,
        };
        if let Some(pid) = changed {
            let paused = self.pause_turns(Some(pid));
            if let Job::Button(target, Some(_)) = job {
                // The button editor supersedes the previous game rule. Wait
                // for the UI's verified replacement, even on a failed write.
                self.turns.retain(|s| s.rule.target != *target);
            }
            paused?;
        }
        let pid = match job {
            Job::Switch(t) if !t.mouse => t.pid,
            Job::Memory(R::Activate(inv, ..)) => inv.pid,
            Job::Memory(R::Store(plan)) => {
                let pid = plan.source.pid;
                anyhow::ensure!(
                    !self.policies.contains_key(&(pid, plan.slot))
                        && !self.policies.contains_key(&(pid, 0)),
                    "Stop Smart Polling on the destination profile before saving it."
                );
                pid
            }
            Job::Change(c) if matches!(c.next, Value::Polling(_)) => {
                anyhow::bail!("Review the polling rate on the current profile first.")
            }
            Job::ManualRate(c, _) => {
                let slot = self.get(c.pid).observed().map_or(0, |(_, i)| i);
                anyhow::ensure!(
                    !self.policies.contains_key(&(c.pid, slot))
                        && !self.policies.contains_key(&(c.pid, 0)),
                    "The active polling rule changed. Edit the desktop rate from its Smart Polling card."
                );
                return Ok(());
            }
            _ => return Ok(()),
        };
        let slot = self.get(pid).observed().map_or(0, |(_, i)| i);
        // A physical change has already left the former slot. A manual
        // change can still restore its indicator while the old slot is
        // active. Never write to a different slot to finish an old rule.
        let destination = match job {
            Job::Switch(t) if !t.mouse => Some((t.target.id, t.resume_only)),
            Job::Memory(R::Activate(_, id)) => Some((*id, false)),
            _ => None,
        };
        if let Some((id, already_switched)) = destination
            && self.gaming.get(&pid).is_some_and(|r| !r.follows(id))
            && let Some(rule) = self.gaming.remove(&pid)
            && !already_switched
            && rule.follows(slot)
        {
            rule.finish(self.get(pid))?;
        }
        // Same-slot software profile handovers must not bounce through
        // the desktop rate. If a verified physical switch already occurred,
        // the previous slot is no longer safe to write at all.
        if destination.is_some_and(|(id, already_switched)| id == slot || already_switched) {
            return Ok(());
        }
        if let Some(policy) = self.policies.get_mut(&(pid, slot)) {
            let Some(session) = self.linked.get_mut(&pid) else {
                anyhow::bail!("Read the device again")
            };
            // Restoring the desktop rate can be the only state change if
            // the switch stays on this slot, fails, or saves another slot.
            match policy.step(session, Some(false)) {
                Ok(true) => send(self.reply(pid, String::new())),
                Ok(false) => {}
                Err(e) => {
                    self.policies.remove(&(pid, slot));
                    send(self.reply(pid, format!("Smart Polling stopped. {e:#}")));
                    return Err(e);
                }
            }
        }
        Ok(())
    }
    pub fn turns_pending(&self) -> bool {
        !self.turns.is_empty()
    }
    pub fn replace_turns(&mut self, rules: Vec<crate::catalog::turn::Rule>, send: &impl Fn(Reply)) {
        let mut old = std::mem::take(&mut self.turns);
        for rule in rules {
            if let Some(i) = old.iter().position(|s| s.rule == rule) {
                self.turns.push(old.swap_remove(i));
            } else {
                self.turns.push(crate::catalog::turn::Switch::new(rule));
            }
        }
        for mut s in old {
            if let Some(editor) = self.linked.get_mut(&s.rule.target.pid)
                && let Err(e) = s.finish(editor)
            {
                send(Reply::Error(format!(
                    "Check Perfect 180 on the mouse. {e:#}"
                )));
            }
        }
    }
    pub fn pause_turns(&mut self, only: Option<u16>) -> Result<()> {
        let mut result = Ok(());
        for s in &mut self.turns {
            let pid = s.rule.target.pid;
            if only.is_none_or(|p| p == pid)
                && let Some(editor) = self.linked.get_mut(&pid)
                && let Err(e) = s.finish(editor)
            {
                result = Err(e);
            }
        }
        result
    }
    pub fn focus_turns(&mut self, routes: &crate::pairing::radio::Routes, send: &impl Fn(Reply)) {
        if self.turns.is_empty() {
            return;
        }
        let focus = foreground::target();
        self.turns.retain_mut(|s| {
            let pid = s.rule.target.pid;
            let editor = self.linked.entry(pid).or_default();
            let changed = (|| -> Result<()> {
                if !editor.has_turn_link(pid) {
                    editor.read_via(pid, routes)?;
                }
                s.step(editor, focus.as_ref())
            })();
            if let Err(e) = changed {
                send(Reply::Error(format!(
                    "Perfect 180 stopped on button {}. {e:#}",
                    s.rule.target.id
                )));
                return false;
            }
            true
        });
    }
    pub fn sample_dpi(&mut self, send: &impl Fn(Reply)) {
        for controller in self
            .linked
            .values_mut()
            .chain(std::iter::once(&mut self.other))
        {
            if let Some(dpi) = controller.sample_dpi() {
                send(Reply::ObservedDpi(dpi));
            }
        }
    }
    pub fn tick(&mut self, send: &impl Fn(Reply)) {
        self.tick_power(send);
        for (pid, result) in self
            .screens
            .values_mut()
            .filter_map(system::screen::Service::tick)
        {
            send(Reply::ScreenStatus(pid, result.map(Box::new)));
        }
        for session in self.linked.values_mut() {
            if let Some((pid, slot)) = session.physical_switch() {
                self.local.remove(&pid);
                self.gaming.remove(&pid);
                send(Reply::CatalogSlot(pid, slot, session.observed_key()));
            }
        }
        let fullscreen = self
            .gaming
            .iter()
            .any(|(&pid, rule)| rule.fullscreen() && !self.inputs.held(pid));
        let full = (fullscreen || !self.policies.is_empty())
            .then(foreground::polling_active)
            .flatten()
            .map(|(full, _)| full);
        if !self.policies.is_empty() {
            self.rates(full, send);
        }
        // A held device can miss multiple linked-game or fullscreen changes.
        // Reconcile only the latest known state after the listener releases.
        self.transition_gaming(full, send);
    }
    fn rates(&mut self, full: Option<bool>, send: &impl Fn(Reply)) {
        let mut changes = BTreeMap::<u16, String>::new();
        let now = std::time::Instant::now();
        self.policies.retain(|(pid, _), policy| {
            let result = self
                .linked
                .get_mut(pid)
                .context("Disconnected")
                .and_then(|s| policy.tick(s, full, now));
            match result {
                Err(e) => {
                    changes.insert(
                        *pid,
                        format!("Smart Polling stopped. Check the rate. {e:#}"),
                    );
                    false
                }
                Ok(true) => {
                    changes.entry(*pid).or_default();
                    true
                }
                Ok(false) => true,
            }
        });
        for (pid, msg) in changes {
            send(self.reply(pid, msg));
        }
    }
}

impl Devices {
    pub fn power_status(&self) -> follow::Active {
        self.power
            .iter()
            .map(|(&pid, r)| (pid, r.status()))
            .collect()
    }
    pub fn stop_power(&mut self, pid: u16) -> Result<()> {
        if let Some(mut old) = self.power.remove(&pid) {
            old.restore(self.get(pid))?;
        }
        Ok(())
    }
    pub fn power_edit(&mut self, request: follow::Request) -> Result<()> {
        let pid = request.pid;
        let prior = self.power.remove(&pid);
        if let Some(rule) = follow::Rule::change(
            prior,
            self.get(pid),
            request,
            Supply::sample(),
            crate::activity::sample(),
        )? {
            self.power.insert(pid, rule);
        }
        Ok(())
    }
    fn tick_power(&mut self, send: &impl Fn(Reply)) {
        if self.power.is_empty() {
            return;
        }
        let supply = Supply::sample();
        let sample = crate::activity::sample();
        self.power.retain(|&pid, rule| {
            let Some(session) = self.linked.get_mut(&pid) else {
                return false;
            };
            match rule.tick(session, supply, sample) {
                Ok(changes) => {
                    if !changes.is_empty() {
                        send(Reply::PowerChanged(pid, changes));
                    }
                    true
                }
                Err(e) => {
                    let more = rule
                        .restore(session)
                        .err()
                        .map_or(String::new(), |e| format!("\n{e:#}"));
                    send(Reply::Error(format!("Power lighting stopped. {e:#}{more}")));
                    false
                }
            }
        });
    }
}

impl Devices {
    pub fn cooling_edit(&mut self, r: system::cooling::session::Request) -> Result<()> {
        use system::cooling::session::Rule;
        let pid = r.pid;
        if let Some((plan, previous)) = r.plan {
            anyhow::ensure!(
                !self.cooling.contains_key(&pid),
                "Stop following power changes before selecting new settings"
            );
            let rule = Rule::start(self.get(pid), pid, r.profile, plan, previous)?;
            self.cooling.insert(pid, rule);
        } else if let Some(rule) = self.cooling.remove(&pid) {
            rule.stop()?;
        }
        Ok(())
    }
    pub fn tick_cooling(&mut self, send: &impl Fn(Reply)) -> system::cooling::session::Active {
        if self.cooling.is_empty() {
            return BTreeMap::new();
        }
        let mut active = BTreeMap::new();
        for (pid, mut rule) in std::mem::take(&mut self.cooling) {
            match rule.tick() {
                Ok(()) => {
                    active.insert(pid, rule.status());
                    self.cooling.insert(pid, rule);
                }
                Err(e) => {
                    let extra = rule
                        .stop()
                        .err()
                        .map_or(String::new(), |error| format!("\n{error:#}"));
                    send(Reply::Error(format!(
                        "Automatic fan control stopped.\n{e:#}{extra}\nRead the current fan settings."
                    )));
                }
            }
        }
        active
    }
}

impl Devices {
    pub fn fan_edit(&mut self, r: crate::catalog::vent::session::Request) -> Result<()> {
        use crate::catalog::vent::session::Rule;
        let pid = r.pid;
        if r.start.is_some() {
            anyhow::ensure!(
                !self.fans.contains_key(&pid),
                "Stop the current fan session before starting another"
            );
            if let Some(rule) = Rule::begin(self.get(pid), r)? {
                self.fans.insert(pid, rule);
            }
        } else if let Some(rule) = self.fans.remove(&pid) {
            rule.stop()?;
        }
        Ok(())
    }
    pub fn tick_fans(&mut self, send: &impl Fn(Reply)) -> crate::catalog::vent::session::Active {
        let mut active = BTreeMap::new();
        if let Some(c) = self.linked.get_mut(&crate::catalog::hanbo::PID)
            && let Err(e) = c.cooler_tick(false)
        {
            send(Reply::Error(format!(
                "Radiator control stopped.\n{e:#}\nCheck the cooling settings."
            )));
        }
        for (pid, mut rule) in std::mem::take(&mut self.fans) {
            match rule.tick() {
                Ok(()) => {
                    active.insert(pid, rule.status());
                    self.fans.insert(pid, rule);
                }
                Err(e) => {
                    let result = rule
                        .stop()
                        .err()
                        .map_or(String::new(), |e| format!("\n{e:#}"));
                    send(Reply::Error(format!(
                        "Fan session stopped.\n{e:#}{result}\nCheck the fan settings."
                    )));
                }
            }
        }
        active
    }
}

#[cfg(test)]
mod gaming_input_tests {
    use super::*;
    const PAD: u16 = 0x022b;
    const OTHER: u16 = 0x0244;

    #[test]
    fn temporary_input_holds_both_automatic_paths_only_on_its_device() {
        assert!(crate::catalog::gaming::control(&PRODUCTS[&PAD]).is_some());
        let mut inputs = GamingInputs::default();
        let unit = units::Unit::new(PAD, b"pad", 1);
        assert!(inputs.update([PAD].into_iter(), |_| Some(unit)).is_empty());
        for (game, full) in [(true, Some(false)), (false, Some(true)), (true, None)] {
            for fullscreen in [false, true] {
                assert_eq!(inputs.target(PAD, fullscreen, game, full), None);
            }
            assert_eq!(inputs.target(OTHER, false, game, full), Some(game));
            assert_eq!(inputs.target(OTHER, true, game, full), full);
        }
        let released = inputs.update([OTHER].into_iter(), |_| None);
        assert!(GamingInputs::can_resume(released[&PAD], Some(unit), |u| u == unit));
        assert_eq!(inputs.target(OTHER, false, true, None), None);
        // No previous transition is replayed, and unknown fullscreen is not desktop.
        assert_eq!(inputs.target(PAD, false, false, Some(true)), Some(false));
        assert_eq!(inputs.target(PAD, true, true, None), None);
        assert_eq!(inputs.target(PAD, true, false, Some(true)), Some(true));
    }

    #[test]
    fn a_replacement_or_unconfirmed_arrival_cannot_resume_an_old_rule() {
        let original = units::Unit::new(PAD, b"pad", 1);
        let replug = units::Unit::new(PAD, b"pad", 2);
        let replacement = units::Unit::new(PAD, b"other", 1);
        let mut inputs = GamingInputs::default();
        inputs.update([PAD].into_iter(), |_| Some(original));
        // Acquiring a second lease must not refresh the original authorization.
        inputs.update([PAD, OTHER].into_iter(), |_| Some(replacement));
        let released = inputs.update([OTHER].into_iter(), |_| None);
        let old = released[&PAD];
        assert_eq!(old, Some(original));
        for now in [None, Some(replug), Some(replacement)] {
            assert!(!GamingInputs::can_resume(old, now, |_| panic!(
                "changed identity"
            )));
        }
        assert!(!GamingInputs::can_resume(None, None, |_| true));
        // The last inventory may still show the old connection at release.
        assert!(!GamingInputs::can_resume(old, old, |_| false));
    }
}
