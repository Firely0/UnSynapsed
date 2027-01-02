//! Stored switches and local activation are separate operations. Neither
//! creates a profile slot or changes the device operating mode.
use super::*;
use crate::catalog::onboard::{Inventory as Slots, Request, Response};
mod overlay;
mod polling;
use anyhow::{bail, ensure};
pub use overlay::Overlay;
pub(super) use polling::RatePolicy;
use polling::activate_rate;

/// A user-selected local mouse profile. Never turn a live selection into
/// an Area::All write, even if the current slot is linked to another profile.
#[derive(Debug, PartialEq, Eq)]
pub struct Local {
    pub pid: u16,
    pub from: Slot,
    pub profile: Profile,
    pub macros: Vec<Sequence>,
}

impl Local {
    pub fn prepare(pid: u16, from: Slot, library: &Library, name: &str) -> Result<Self> {
        ensure!(
            !Profile::reserved_name(name) && !library.onboard.values().any(|s| s == name),
            "Select an unlinked local profile"
        );
        let profile = library
            .profiles
            .iter()
            .find(|p| p.target == Target::Mouse && p.name == name)
            .context("Local mouse profile no longer exists")?;
        profile.device_keys_ready()?;
        let mut macros = Vec::new();
        for m in &library.macros {
            if profile.local_names().any(|n| n == &m.name) {
                macros.push(
                    m.playable(&library.macros)
                        .with_context(|| format!("Cannot activate “{}”", m.name))?
                        .into_owned(),
                );
            }
        }
        Ok(Self {
            pid,
            from,
            profile: profile.clone(),
            macros,
        })
    }

    pub(super) fn apply(
        &self,
        link: &mut Link,
        upload: bool,
        active: &mut Option<LocalState>,
    ) -> Result<Option<(KeyRead, Applied)>> {
        ensure!(
            link.pid == self.pid && self.profile.target == Target::Mouse,
            "Mouse connection changed. Select the profile again."
        );
        let mut p = self.profile.clone();
        [p.hz, p.game_hz] = p.rates(self.pid);
        let mut check = link.prepare_apply(Area::Keys, &p)?;
        check.pin_live(link, &self.from)?;
        let dpi = p.stages[p.active];
        ensure!(
            sensitivity::Sensor::new(self.pid)
                .is_some_and(|s| s.accepts(sensitivity::Action::Clutch(dpi))),
            "Unsupported profile DPI"
        );
        if p.local_names().next().is_some()
            && let MacroResolution::UploadRequired =
                link.resolve_for_apply(&mut check, &mut p, &self.macros, upload)?
        {
            return Ok(None);
        }
        let (state, applied) =
            LocalState::switch(link, &check, &self.from, &p, active.as_ref(), Some(dpi))?;
        *active = state;
        let resolved = self
            .profile
            .maps
            .iter()
            .filter(|(_, b)| {
                b.kind == ActionKind::SavedSetting || b.kind.is_macro() && b.value == 0
            })
            .map(|(&k, _)| (k, p.maps[&k].clone()))
            .collect();
        Ok(Some((
            KeyRead::Applied {
                resolved,
                local: self.macros.clone(),
            },
            applied,
        )))
    }
}

#[derive(Clone, Debug)]
pub struct Switch {
    pub overlay: Option<Box<Overlay>>,
    pub pid: u16,
    pub target: Slot,
    pub from: Option<Slot>,
    pub mouse: bool,
    /// Both ends of a linked-game switch must be safe to revisit.
    pub temporary: bool,
    pub resume_only: bool,
    pub rule: Option<Box<Profile>>,
}

pub enum Active {
    Mouse(Box<Snapshot>),
    Catalog(Slots),
}

pub struct Switched {
    pub overlay: Option<Box<Overlay>>,
    pub previous: Slot,
    pub selected: Slot,
    pub active: Active,
    /// The profile selection succeeded even if its independent receiver
    /// transition did not. Keep the confirmed selection in the editor.
    pub warning: Option<String>,
}

pub(super) const SOURCE_CHANGED: &str = "The active profile changed. Choose the profile again.";

impl Switch {
    pub(super) fn source_changed(&self, id: u8, key: Option<&Slot>) -> bool {
        self.from
            .as_ref()
            .is_some_and(|from| from.id != id || key.is_some_and(|now| !from.matches(now)))
    }

    fn check(&self, active: &Slot, destination: &Slot) -> Result<()> {
        if self.temporary || self.overlay.is_some() {
            ensure!(
                crate::catalog::onboard::can_reselect(self.pid, active)
                    && crate::catalog::onboard::can_reselect(self.pid, destination),
                "Slots without a stable profile ID can’t be linked."
            );
        }
        ensure!(
            !self.source_changed(active.id, Some(active)),
            SOURCE_CHANGED
        );
        ensure!(
            self.target.matches(destination),
            "The stored profile changed. Check Onboard profiles before switching."
        );
        ensure!(
            !self.resume_only || active == destination,
            "The mouse switched again"
        );
        Ok(())
    }
}

const MOUSE_DRIVER: &str = "The mouse is in driver mode. Close Synapse, reconnect the mouse and refresh before switching profiles.";
const DEVICE_DRIVER: &str =
    "Open Onboard profiles and choose Activate standalone before switching.";

fn select_existing(
    link: &mut Link,
    ticket: &Switch,
    live: &mut crate::live_effects::LiveEffects,
    blocked: &Arc<AtomicBool>,
) -> Result<(Slot, Slot)> {
    ensure!(
        ticket.pid == link.pid && matches!(link.pid, DOCK | DONGLE | WIRED),
        "Mouse connection changed"
    );
    link.verify()?;
    ensure!(link.onboard_mode()? == 0, MOUSE_DRIVER);
    let old = link.slot()?;
    let id = ticket.target.id;
    let slots = link.onboard_ids()?;
    ensure!(
        slots.contains(&old) && slots.contains(&id),
        "One of these profiles is no longer on the mouse."
    );
    let before = link.mouse_key(old)?;
    let dest = if id == old {
        before.clone()
    } else {
        link.mouse_key(id)?
    };
    ticket.check(&before, &dest)?;
    if old != id {
        lighting_groups::temporary_device_lighting(link.pid, blocked, || {
            live.end_games(link, &Default::default())?;
            live.stop_preview(link, None)
        })?;
    }
    link.verify()?;
    if old != id {
        // Ending live effects can outlast a same-number replacement.
        // Keep both actual headers even for a legacy name-only link.
        ensure!(
            link.mouse_key(old)? == before && link.mouse_key(id)? == dest,
            "Profile identity changed during selection"
        );
    }
    ensure!(
        link.slot()? == old && link.onboard_mode()? == 0,
        "Profile or mode changed during selection"
    );
    if old != id {
        link.switch_mouse_slot(id)
            .context("The device did not confirm the profile switch")?;
    }
    link.verify()?;
    ensure!(
        link.slot()? == id && link.mouse_key(id)? == dest && link.onboard_mode()? == 0,
        "Profile identity changed during selection"
    );
    Ok((before, dest))
}

fn supported_rule(p: &Profile, route: Route, limit: u16) -> bool {
    let supports = |rate| rate <= limit && route.rates.contains(&rate);
    supports(p.hz) && (!p.smart || supports(p.game_hz)) && (!p.eco || supports(p.eco_hz))
}

impl Session {
    pub(super) fn read_macro_storage(&mut self, pid: u16) -> Result<crate::device::MacroStorage> {
        ensure!(
            crate::device::MacroStorage::supported(pid),
            "No stored macros on this device"
        );
        if matches!(pid, WIRED | DONGLE | DOCK) {
            let link = self.link.as_mut().context("Connect the mouse first")?;
            ensure!(link.pid == pid, "Mouse connection changed");
            return link.macro_storage();
        }
        crate::pairing::radio::controls(pid, &self.radios)?.macro_storage()
    }

    // A directory read must not open an editor, release a local profile,
    // toggle driver mode, or read/upload the contents of any macro.
    pub(super) fn read_slots(&mut self, pid: u16) -> Result<Vec<Slot>> {
        if matches!(pid, WIRED | DONGLE | DOCK) {
            let l = self.link.as_mut().context("Connect the mouse first")?;
            ensure!(l.pid == pid, "Mouse connection changed");
            l.verify()?;
            ensure!(l.onboard_mode()? == 0, MOUSE_DRIVER);
            let active = l.slot()?;
            let ids = l.onboard_ids()?;
            ensure!(
                ids.contains(&active),
                "Profile or mode changed during selection"
            );
            let slots = ids
                .iter()
                .map(|&id| l.mouse_key(id))
                .collect::<Result<Vec<_>>>()?;
            l.verify()?;
            ensure!(
                l.slot()? == active && l.onboard_mode()? == 0 && l.onboard_ids()? == ids,
                "Profile or mode changed during selection"
            );
            return Ok(slots);
        }
        ensure!(
            crate::catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1)
                && !crate::catalog::onboard::bluetooth(pid),
            "Unsupported profile route"
        );
        let mut link = crate::pairing::radio::controls(pid, &self.radios)?;
        let inv = crate::catalog::onboard::inspect(&mut link)?;
        ensure!(!inv.driver, DEVICE_DRIVER);
        inv.slots.keys().map(|&id| inv.key(id)).collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn switch_profile(&mut self, ticket: Switch) -> Result<Switched> {
        self.switch_profile_with_updates(ticket, &|_| {})
    }

    pub(super) fn switch_profile_with_updates(
        &mut self,
        mut ticket: Switch,
        send: &dyn Fn(Reply),
    ) -> Result<Switched> {
        ensure!(
            !ticket.mouse || ticket.overlay.is_none(),
            "The active local profile changed"
        );
        if !ticket.mouse {
            let pid = ticket.pid;
            let _connection = crate::catalog::onboard::bluetooth(pid)
                .then(|| crate::catalog::ble::profile_connection(pid))
                .transpose()?;
            let Response::Inventory(inv) = self
                .extra
                .get(pid)
                .memory(&self.radios, Request::Inspect(pid))?
            else {
                bail!("No profile inventory")
            };
            ensure!(!inv.driver, DEVICE_DRIVER);
            let previous = inv.key(inv.active)?;
            if ticket.source_changed(inv.active, Some(&previous)) {
                // Inspection advanced the physical-switch monitor. The next
                // poll cannot report this change to the original editor.
                self.extra.switched(pid, inv.active, Some(previous), send);
                bail!(SOURCE_CHANGED);
            }
            let selected = inv.key(ticket.target.id)?;
            ticket.check(&previous, &selected)?;
            let mut overlay = ticket.overlay.take();
            let returning = if let Some(overlay) = &mut overlay {
                overlay.prepare(self, &ticket, &previous)?
            } else {
                false
            };
            let next = if previous == selected {
                if !ticket.resume_only
                    && let Some(local) = self.extra.local.get(&pid)
                {
                    local.release(pid, &self.radios, selected.id)?;
                }
                inv
            } else {
                let Response::Switched(now) = self
                    .extra
                    .get(pid)
                    .memory(&self.radios, Request::Activate(inv, selected.id))?
                else {
                    bail!("Profile switch was not confirmed")
                };
                now
            };
            ensure!(
                next.key(next.active)? == selected,
                "Unexpected profile after switching"
            );
            self.extra.local.remove(&pid);
            // The slot is already confirmed. An outside edit to an input
            // must leave it untouched, without an attempted second switch.
            let mut warning = None;
            if returning
                && let Some(held) = &mut overlay
                && let Err(e) = held.restore(self, &selected)
            {
                warning = Some(format!("{e:#}"));
                overlay = None;
            }
            return Ok(Switched {
                overlay,
                previous,
                selected,
                active: Active::Catalog(next),
                warning,
            });
        }
        let l = self.link.as_mut().context("Connect the mouse first")?;
        let connection = l.polling_route().connection;
        ensure!(
            l.pid == ticket.pid && self.observed_slot == Some(l.slot()?),
            "The connected mouse or profile changed."
        );
        let has_rule = ticket.rule.is_some();
        let mut rules = ticket.rule.take().map(|p| {
            let mut r = *p;
            [r.hz, r.game_hz] = r.rates(ticket.pid);
            r.eco_hz = r.eco_hz.min(r.hz);
            r
        });
        // A failed inventory read is not evidence that a rule is unsupported.
        // Abort before changing the active slot or discarding its policy.
        let over_limit = if let Some(p) = &rules {
            let route = l.polling_route();
            ensure!(
                supported_rule(p, route, u16::MAX),
                "The saved polling rule is unavailable on this connection."
            );
            !supported_rule(p, route, l.polling_limit()?)
        } else {
            false
        };
        let (previous, selected) =
            select_existing(l, &ticket, &mut self.live, &self.lighting_revoked)?;
        let changed = previous != selected;
        if changed {
            self.forget_slot();
        } else if !ticket.resume_only
            && let Some(active) = &self.local_profile
        {
            active.release(l, &selected)?;
            if active.lighting.is_some() {
                lighting_groups::temporary_device_lighting(l.pid, &self.lighting_revoked, || {
                    self.lighting.stop(l, Target::Mouse)?;
                    self.live.stop(l, Target::Mouse)
                })?;
            }
            self.local_profile = None;
        }
        let l = self.link.as_mut().unwrap();
        let mut snap = l
            .snapshot(true)
            .context("Request completed, refresh failed")?;
        l.verify().context("Request completed, refresh failed")?;
        ensure!(
            snap.active_key().as_ref() == Some(&selected)
                && l.onboard_mode()? == 0
                && l.slot()? == selected.id
                && l.mouse_key(selected.id)? == selected,
            "The profile changed before the device read finished."
        );
        let polling_route = l.polling_route();
        ensure!(
            polling_route.connection == connection,
            "Device connection changed. Refresh the mouse"
        );
        if let Some(previous) = &self.policy
            && snap.shared_hz.is_none()
            && !over_limit
        {
            // A same-slot selection is still a handover. Do not silently
            // adopt an external change as the new polling baseline.
            let now = Polling::from_snapshot(polling_route, &snap)
                .context("The polling rate or onboard profile changed or could not be verified.")?;
            if !previous.matches(&snap) || !previous.standalone_owner() || Some(now) != self.rate {
                self.policy = None;
                self.rate = None;
                bail!("The polling rate or onboard profile changed or could not be verified.");
            }
        }
        // The profile is active. Keep its other settings available without
        // applying a rate that the shared receiver cannot confirm.
        let unsupported_polling = over_limit
            || snap.shared_hz.is_some_and(|hz| {
                rules
                    .as_ref()
                    .is_some_and(|p| p.smart || p.eco || p.hz != hz)
            });
        if over_limit || snap.shared_hz.is_some() {
            rules = None;
            self.policy = None;
        }
        // A fresh attachment or physical slot change can leave this dock at
        // the USB default despite both selectors echoing 8 kHz. Use the
        // measured workaround only for that transition, never on polling,
        // refresh, or an unlinked profile. A failed pair is not retried.
        let mut warning = unsupported_polling
            .then(|| "The saved polling rule is unavailable on this connection.".to_owned());
        if (ticket.resume_only || changed)
            && let Some(rule) = &rules
            && let Some(current) = Polling::from_snapshot(polling_route, &snap)
            && current.needs_receiver_restart()
            && rule.hz == current.hz
            && snap.stored_hz == Some(current.hz)
            && rule.desired(snap.battery, snap.charging, false, "") == Some(current.hz)
            && (!rule.smart || rule.game_hz == current.hz)
            && let Err(e) = l.restart_receiver(current, &selected)
        {
            self.policy = None;
            snap.update_polling(l.observe_polling(selected.id).ok());
            ensure!(
                l.slot()? == selected.id && l.mouse_key(selected.id)? == selected,
                "Profile changed during polling recovery. Refresh the mouse."
            );
            warning = Some(format!(
                "Profile active. Check the live receiver rate. {e:#}"
            ));
        }
        let mut next_policy = None;
        if let Some(p) = rules
            && warning.is_none()
        {
            let focus = p
                .smart
                .then(|| foreground::polling_active_for(&p.games))
                .flatten();
            let incoming = RatePolicy::standalone(selected.clone(), p);
            match activate_rate(l, &incoming, &snap, focus, &mut self.policy) {
                Ok(rate) => {
                    snap.update_polling(Some(PollingReading::Live(rate)));
                    snap.unavailable
                        .retain(|field| !matches!(field, crate::device::Unavailable::Polling));
                    snap.profile.hz = snap.stored_hz.unwrap_or(rate.hz);
                    next_policy =
                        (incoming.profile.smart || incoming.profile.eco).then_some(incoming);
                }
                Err(e) if self.policy.is_some() => {
                    // Read-only preparation failed on the same bank.
                    // Recovery will revalidate the previous owner.
                    return Err(e);
                }
                Err(e) => {
                    // Do not retry a possibly applied write. A fresh read is
                    // display-only; nothing re-arms the failed policy here.
                    snap.update_polling(l.observe_polling(selected.id).ok());
                    warning = Some(format!(
                        "Profile active. Check the live receiver rate. {e:#}"
                    ));
                }
            }
            l.verify()?;
            ensure!(
                l.onboard_mode()? == 0
                    && l.slot()? == selected.id
                    && l.mouse_key(selected.id)? == selected,
                "Profile changed during polling activation. Refresh the mouse."
            );
        }
        ensure!(
            l.polling_route().connection == connection,
            "Device connection changed. Refresh the mouse"
        );
        self.remember_snapshot(polling_route, &snap);
        if has_rule || changed {
            self.policy = next_policy;
        }
        snap.rules = self.lighting.options();
        self.live.overlay(&mut snap.profile);
        self.overlay_policy(&mut snap);
        Ok(Switched {
            overlay: None,
            previous,
            selected,
            active: Active::Mouse(Box::new(snap)),
            warning,
        })
    }

    pub(super) fn overlay_policy(&self, s: &mut Snapshot) {
        // A temporary profile has no polling bank of its own. Preserve the
        // saved reading for comparison, but edit the live receiver here.
        if self
            .local_profile
            .as_ref()
            .is_some_and(|active| s.active_key().is_some_and(|key| active.on_slot(&key)))
            && let Some(hz) = s.hz
        {
            s.profile.hz = hz;
        }
        if let Some(rule) = &self.policy
            && rule.matches(s)
        {
            let policy = &rule.profile;
            s.cap_threshold = policy.eco.then_some(policy.low);
            s.profile.eco = policy.eco;
            s.profile.eco_hz = policy.eco_hz;
            s.profile.smart = policy.smart;
            s.profile.game_hz = policy.game_hz;
            s.profile.games.clone_from(&policy.games);
            s.profile.hz = policy.hz;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;

    #[test]
    fn failed_dock_inventory_keeps_the_previous_profile_and_rule() {
        struct MissingInventory(Box<dyn Transport>, bool);
        impl Transport for MissingInventory {
            fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
                assert!(!self.1, "Unexpected request after failed preflight");
                if packet[6..8] == [0, 0xbf] {
                    self.1 = true;
                    bail!("Simulated receiver inventory failure");
                }
                assert_eq!(packet[6..8], [5, 0x84]);
                self.0.send(packet)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.0.recv()
            }
        }
        let mut link = crate::simulation::mock(false);
        link.io = Box::new(MissingInventory(link.io, false));
        let mut session = Session {
            observed_slot: Some(1),
            link: Some(link),
            policy: Some(RatePolicy::default_bank(Profile {
                smart: true,
                ..Default::default()
            })),
            ..Default::default()
        };
        let switch = Switch {
            overlay: None,
            pid: DOCK,
            target: Slot::named(2, "Games"),
            from: Some(Slot::named(1, "Default")),
            mouse: true,
            temporary: false,
            resume_only: false,
            rule: Some(Box::default()),
        };
        assert!(session.switch_profile(switch).is_err());
        assert_eq!(session.observed_slot, Some(1));
        assert!(session.policy.is_some_and(|p| p.profile.smart));
    }

    #[test]
    fn profile_polling_applies_the_live_target_without_changing_the_saved_bank() {
        let mut link = crate::simulation::mock(false);
        let key = Slot::named(1, "Default");
        let snap = link.snapshot(false).unwrap();
        let rule = Profile {
            hz: 1000,
            game_hz: 4000,
            smart: true,
            ..Default::default()
        };
        let before = link.polling().unwrap();
        let incoming = RatePolicy::standalone(key, rule);
        assert_eq!(
            activate_rate(&mut link, &incoming, &snap, None, &mut None).unwrap(),
            before
        );
        let actual = activate_rate(
            &mut link,
            &incoming,
            &snap,
            Some((true, "game.exe".into())),
            &mut None,
        )
        .unwrap();
        assert_eq!(actual.hz, 4000);
        assert_eq!(link.polling().unwrap(), actual);
        assert_eq!(link.get(0, 0x40, 2, &[1]).unwrap(), [1, 8]);
    }

    #[test]
    fn shared_dock_only_limits_rates_used_by_the_rule() {
        let dock = *route(DOCK);
        let mut p = Profile {
            hz: 500,
            game_hz: 8000,
            eco: true,
            eco_hz: 125,
            ..Profile::default()
        };
        assert!(supported_rule(&p, dock, 1000));
        p.smart = true;
        assert!(!supported_rule(&p, dock, 1000));
        assert!(supported_rule(&p, dock, u16::MAX));
        p.game_hz = 1000;
        assert!(supported_rule(&p, dock, 1000));
        p.hz = 2000;
        assert!(!supported_rule(&p, dock, 1000));
        p.hz = 250;
        assert!(supported_rule(&p, dock, 1000));
        assert!(!supported_rule(&p, *route(DONGLE), u16::MAX));
    }
}
