//! Read the requested settings before the worker can allocate macros, stop
//! lighting automation, or commit any part of a profile. Still recheck at SET.
use super::*;

/// A settings edit authorizes only the changed fields. A section or profile
/// apply authorizes every field in that section, as before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub dpi: bool,
    pub rate: bool,
    /// Receiver profile rate the user saw, independent of the live override.
    pub stored_hz: Option<u16>,
    /// Explicit second click on the current desktop value.
    pub reselect: bool,
    /// A one-shot replay of verified settings from this computer.
    pub restoring: bool,
    pub policy: bool,
    pub sleep: bool,
    pub low: bool,
    pub cap: bool,
    pub mode: bool,
    pub modes: bool,
    pub reel: bool,
    pub sensitivity: bool,
    pub accel: bool,
    pub speed: bool,
    pub zones: u32,
    pub dim: bool,
    /// Host timers are independent of any zone or native dimming change.
    pub display: bool,
    pub sleep_off: bool,
    pub idle: bool,
    pub baseline: Option<[(u8, Light); 4]>,
    pub native_dim: Option<(bool, usize)>,
}

impl Fields {
    fn for_area(area: Area) -> Self {
        let sensor = matches!(area, Area::Sensor | Area::All);
        let power = matches!(area, Area::Power | Area::All);
        let wheel = matches!(area, Area::Wheel | Area::All);
        Self {
            dpi: sensor,
            rate: sensor,
            policy: sensor,
            sleep: power,
            low: power,
            cap: power,
            mode: wheel,
            modes: wheel,
            reel: wheel,
            sensitivity: wheel,
            accel: wheel,
            speed: wheel,
            dim: matches!(area, Area::Lights | Area::All),
            display: matches!(area, Area::Lights | Area::All),
            sleep_off: matches!(area, Area::Lights | Area::All),
            idle: matches!(area, Area::Lights | Area::All),
            ..Self::default()
        }
    }

    fn valid_edit(self, area: Area) -> bool {
        if self.reselect && (!self.rate || area != Area::Sensor) {
            return false;
        }
        if area != Area::Lights
            && (self.zones != 0 || self.dim || self.display || self.sleep_off || self.idle)
        {
            return false;
        }
        let sensor = self.dpi || self.rate || self.policy;
        let power = self.sleep || self.low || self.cap;
        let wheel =
            self.mode || self.modes || self.reel || self.sensitivity || self.accel || self.speed;
        match area {
            Area::Sensor => sensor && !power && !wheel,
            Area::Power => power && !sensor && !wheel,
            Area::Wheel => wheel && !sensor && !power,
            Area::Lights => !sensor && !power && !wheel,
            Area::Keys | Area::All => false,
        }
    }
}

/// Mouse edits carry the bank seen when the gesture began. Even a live
/// edit can update the active bank's DPI stages or lighting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditTarget {
    /// Keep buttons, wheel and live receiver polling on selector zero.
    Live(Slot),
    Stored(Slot),
    /// A local profile is active over this exact, otherwise unrelated slot.
    Overlay(Slot),
    /// Dock lighting has its own store. The paired route still checks the selector.
    Dock(u8),
}

impl EditTarget {
    pub fn slot(&self) -> u8 {
        match self {
            Self::Dock(id) => *id,
            Self::Live(slot) | Self::Stored(slot) | Self::Overlay(slot) => slot.id,
        }
    }

    pub fn mouse_key(&self) -> Option<&Slot> {
        match self {
            Self::Dock(_) => None,
            Self::Live(key) | Self::Stored(key) | Self::Overlay(key) => Some(key),
        }
    }

    pub fn matches_snapshot(&self, snapshot: &Snapshot) -> bool {
        snapshot.slot != 0
            && self.slot() == snapshot.slot
            && self
                .mouse_key()
                .is_none_or(|key| snapshot.active_key().as_ref() == Some(key))
    }
}

pub struct ApplyCheck {
    // Local lighting is applied by LiveEffects on selector zero. A local
    // brightness edit must never reach the stored lighting command path.
    pub(super) local_lighting: bool,
    pub(super) area: Area,
    pub(super) automatic: bool,
    pub fields: Fields,
    route: u16,
    pub slot: Option<u8>,
    // The bank being changed. In a reviewed transfer it can be
    // different from the active selector in `slot`.
    pub(super) identity: Option<Slot>,
    // Only local macros resolved for this transfer. Explicit hardware
    // references do not acquire an unrelated same-named library body.
    pub(super) resolved_macros: BTreeMap<u16, flash::MacroStamp>,
    destination: u8,
    pub polling: Option<Polling>,
    pub(super) saved_polling: Option<u16>,
    pub(super) tracking: Option<Tracking>,
}
impl ApplyCheck {
    pub fn pin(&mut self, l: &mut Link, target: &EditTarget) -> Result<()> {
        ensure!(
            self.slot == Some(target.slot()),
            "Onboard profile changed. Refresh the mouse"
        );
        let key = match target {
            EditTarget::Dock(_) => bail!("Wrong target for this profile"),
            EditTarget::Live(key) if !key.identifies_bank() => {
                bail!("Refresh the current onboard profile")
            }
            EditTarget::Live(key) | EditTarget::Overlay(key) => return self.pin_live(l, key),
            EditTarget::Stored(key) => key,
        };
        ensure!(
            l.onboard_ids()?.contains(&key.id),
            "Onboard profile no longer present. Refresh the mouse"
        );
        self.destination = key.id;
        self.identity = Some(key.clone());
        self.verify_profile(l)?;
        if self.fields.rate && l.polling_route().receiver_polling() {
            let old = l
                .rate_at(key.id)
                .context("Cannot verify the saved polling rate")?;
            ensure!(
                self.fields.stored_hz == Some(old),
                "Saved polling changed. Refresh the mouse"
            );
            self.saved_polling = Some(old);
            self.verify_profile(l)?;
        }
        Ok(())
    }

    pub(super) fn destination(&self) -> u8 {
        self.destination
    }

    /// Pin the identity under the live overlay without selecting its stored bank.
    pub fn pin_live(&mut self, l: &mut Link, key: &Slot) -> Result<()> {
        ensure!(
            self.destination == 0 && self.slot == Some(key.id),
            "Active profile changed"
        );
        self.identity = Some(key.clone());
        self.verify_profile(l)
    }

    pub(super) fn verify_profile(&self, l: &mut Link) -> Result<()> {
        if let Some(key) = &self.identity {
            l.verify_mouse_key(key)?;
        }
        self.verify_slot(l)
    }

    pub(super) fn verify_slot(&self, l: &mut Link) -> Result<()> {
        if let Some(slot) = self.slot {
            ensure!(
                l.slot()? == slot,
                "Onboard profile changed. Refresh the mouse"
            );
        }
        Ok(())
    }
    pub(super) fn verify_device(&self, l: &mut Link) -> Result<()> {
        ensure!(self.route == l.pid, "Device connection changed");
        l.verify()
    }
    pub fn verify(&self, l: &mut Link) -> Result<()> {
        self.verify_device(l)?;
        self.verify_profile(l)
    }
}
impl Link {
    pub fn prepare_apply(&mut self, area: Area, p: &Profile) -> Result<ApplyCheck> {
        self.prepare(area, p, Fields::for_area(area), None)
    }

    pub fn prepare_edit(
        &mut self,
        area: Area,
        p: &Profile,
        fields: Fields,
        pid: u16,
        target: &EditTarget,
    ) -> Result<ApplyCheck> {
        let slot = target.slot();
        ensure!(
            pid == self.pid,
            "Device connection changed. Refresh the mouse"
        );
        ensure!(
            (1..=5).contains(&slot)
                && !(fields.restoring
                    && matches!(target, EditTarget::Stored(key) if !key.identifies_bank())),
            "Refresh the current onboard profile"
        );
        ensure!(fields.valid_edit(area), "Invalid settings edit");
        ensure!(
            matches!(target, EditTarget::Dock(_)) == (p.target == Target::Dock),
            "Wrong target for this profile"
        );
        if matches!(target, EditTarget::Overlay(_)) {
            // Live sensitivity is handled by LocalState, which owns its
            // pre-activation value. Never point its changes at a stage bank.
            ensure!(
                !fields.dpi && p.target == Target::Mouse,
                "This setting needs the active local editor"
            );
            ensure!(
                !fields.dim || fields.native_dim.is_none(),
                "Smart Dimming is stored in the mouse profile. Save to an onboard profile to change it"
            );
            ensure!(
                !(fields.rate || fields.policy || fields.cap && p.eco)
                    || self.polling_route().receiver_polling(),
                "This connection stores polling in an onboard slot"
            );
        }
        if area == Area::Lights {
            let mut available = 0u32;
            for &id in p.lights.keys() {
                ensure!(
                    id < 32 && (id == DOCK_ZONE) == (p.target == Target::Dock),
                    "Lighting target changed. Refresh the device"
                );
                available |= 1 << id;
            }
            ensure!(
                fields.zones & !available == 0 && (!fields.dim || p.target == Target::Mouse),
                "Lighting selection changed. Refresh the device"
            );
        }
        let mut check = self.prepare(area, p, fields, Some(target))?;
        if p.target == Target::Mouse {
            check.pin(self, target)?;
        }
        Ok(check)
    }

    fn prepare(
        &mut self,
        area: Area,
        p: &Profile,
        fields: Fields,
        target: Option<&EditTarget>,
    ) -> Result<ApplyCheck> {
        let expected_slot = target.map(EditTarget::slot);
        let r = self.polling_route();
        ensure!(
            p.target == Target::Mouse
                || (p.target == Target::Dock
                    && area == Area::Lights
                    && r.paired().is_some()
                    && p.lights.keys().all(|&id| id == DOCK_ZONE)),
            "Wrong target for this profile"
        );
        p.validate(&r)?;
        if matches!(area, Area::Keys | Area::All) {
            p.device_keys_ready()?;
        }
        self.verify()?;
        let mut check = ApplyCheck {
            local_lighting: area == Area::Lights && matches!(target, Some(EditTarget::Overlay(_))),
            area,
            automatic: expected_slot.is_some(),
            fields,
            route: self.pid,
            slot: expected_slot,
            identity: None,
            resolved_macros: BTreeMap::new(),
            destination: 0,
            polling: None,
            saved_polling: None,
            tracking: None,
        };
        if expected_slot.is_some() {
            check.verify_slot(self)?;
        } else if matches!(area, Area::All | Area::Lights | Area::Keys | Area::Sensor) {
            check.slot = Some(self.slot()?);
        }
        if fields.rate || fields.policy || (fields.cap || fields.low) && p.eco {
            if fields.rate || fields.policy {
                self.check_polling_link(if fields.policy && p.smart {
                    p.hz.max(p.game_hz)
                } else {
                    p.hz
                })?;
            }
            let rate = self.polling().context("Cannot verify polling")?;
            ensure!(
                check.slot.is_none_or(|slot| rate.matches_slot(slot)),
                "Polling profile changed. Refresh the mouse"
            );
            check.polling = Some(rate);
        }
        if matches!(area, Area::All | Area::Lights) {
            self.check_lights(p, &check)?;
        }
        if fields.dpi {
            // Validate the separate per-slot register before changing stages
            // or allocating macros for a full profile.
            onboard_settings::dpi(self, check.slot.context("Missing DPI profile")?)?;
        }
        if area == Area::All {
            if p.has_tracking {
                check.tracking = Some(
                    self.read_tracking()
                        .context("Cannot verify saved sensor calibration")?,
                );
            }
            self.read_stages(check.slot.context("Missing DPI profile")?)
                .context("Cannot read sensitivity stages")?;
            self.read_dpi()?;
            if r.model.wheel {
                for (command, limit) in [
                    (cmd::WHEEL_MODE, 2),
                    (cmd::WHEEL_STAGES, 7),
                    (cmd::WHEEL_SENSITIVITY, 4),
                    (cmd::SMART_REEL, 1),
                    (cmd::WHEEL_SPEED, 4),
                    (cmd::WHEEL_ACCELERATION, 1),
                ] {
                    let value = command
                        .byte(self, 2, &[0], 1)
                        .context("Cannot read wheel settings")?;
                    ensure!(value <= limit, "Unrecognized wheel setting");
                }
            }
            if r.model.wireless {
                let sleep = cmd::SLEEP.read(self, 2, &[])?;
                ensure!(
                    (60..=900).contains(&word(&sleep, 0)?),
                    "Unrecognized sleep interval"
                );
                self.threshold()?;
            }
        }
        check.verify_slot(self)?;
        Ok(check)
    }
}
