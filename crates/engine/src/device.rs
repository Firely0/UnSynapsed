pub mod feedback;
pub use feedback::{Difference, SaveResult};
mod flash;
pub(crate) use flash::MacroStamp;
pub use flash::{DeleteTicket, MacroMemory, MacroStorage};
mod lights;
mod local;
pub use local::LocalState;
mod onboard;
mod onboard_keys;
pub(crate) mod onboard_meta;
mod onboard_settings;
#[cfg(any(test, feature = "test-support"))]
pub use onboard::simulated_mouse;
pub use onboard::{OnboardRequest, OnboardReview};
mod polling;
pub use polling::{Polling, PollingProfileChanged, PollingReading};
mod preflight;
pub use preflight::{ApplyCheck, EditTarget, Fields};

use crate::link::commands as cmd;
use crate::{bindings::*, link::Link, model::*};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, fmt, thread, time::Duration};

#[derive(Debug, Clone)]
pub enum Unavailable {
    Stages,
    Polling,
    Sleep,
    Threshold,
    Wheel(u8),
    SmartReel,
    Acceleration,
    Zone(&'static str, String),
    MacroList,
}

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stages => f.write_str("DPI stages"),
            Self::Polling => f.write_str("polling"),
            Self::Sleep => f.write_str("sleep"),
            Self::Threshold => f.write_str("battery threshold"),
            Self::Wheel(op) => write!(f, "wheel {op:02X}"),
            Self::SmartReel => f.write_str("wheel Smart-Reel"),
            Self::Acceleration => f.write_str("wheel acceleration"),
            Self::Zone(name, error) => write!(f, "{name} ({error})"),
            Self::MacroList => f.write_str("macro list"),
        }
    }
}

impl Snapshot {
    pub fn update_polling(&mut self, reading: Option<PollingReading>) {
        self.save = None;
        self.hz = reading.and_then(PollingReading::live).map(|rate| rate.hz);
        if !matches!(self.hz, Some(125 | 500 | 1000 | 2000)) {
            self.shared_2k_peer = None;
        }
        self.shared_hz = match reading {
            Some(PollingReading::SharedDock(hz)) => {
                self.stored_hz = None;
                Some(hz)
            }
            _ => None,
        };
    }

    pub fn editor(&self, target: Target) -> Profile {
        let mut p = self.profile.clone();
        p.target = target;
        p.name = "On mouse".into();
        p.lights.retain(|id, _| *id != 15);
        if target == Target::Dock {
            p = Profile {
                target,
                name: "On dock".into(),
                ..Default::default()
            };
            if let Some(l) = self.profile.lights.get(&15) {
                p.lights.insert(15, *l);
            }
        }
        p.options = self.light_options(target);
        p
    }

    pub fn light_options(&self, target: Target) -> LightOptions {
        let mut options = self.rules.get(&target).cloned().unwrap_or(LightOptions {
            minutes: 1,
            percent: 1,
            ..Default::default()
        });
        if target == Target::Mouse
            && let Some((enabled, value)) = self.native_dim
        {
            options.dim = enabled;
            options.percent = value;
        }
        options
    }

    pub fn active_key(&self) -> Option<Slot> {
        match self.slot {
            0 => None,
            1 => Some(Slot::named(1, "Default")),
            id => self.named_slot.as_ref().filter(|s| s.id == id).cloned(),
        }
    }
    pub fn complete(&self, area: Area) -> bool {
        use Unavailable::*;
        !self.unavailable.iter().any(|missing| match area {
            Area::Sensor => matches!(missing, Polling | Stages),
            Area::Power => matches!(missing, Sleep | Threshold),
            Area::Wheel => matches!(missing, Wheel(_) | SmartReel | Acceleration),
            Area::All => true,
            Area::Keys | Area::Lights => false,
        })
    }

    /// A one-control gesture only needs that field and its dependencies.
    /// Full-profile writes still require a complete read.
    pub fn can_edit(&self, fields: Fields, profile: &Profile) -> bool {
        use Unavailable::*;
        !self.unavailable.iter().any(|missing| match missing {
            Stages => fields.dpi,
            Polling => fields.rate || fields.policy || (fields.cap || fields.low) && profile.eco,
            Sleep => fields.sleep,
            Threshold => fields.low || fields.cap && profile.eco,
            Wheel(op) if *op == cmd::WHEEL_MODE.operation() => fields.mode || fields.modes,
            Wheel(op) if *op == cmd::WHEEL_STAGES.operation() => {
                fields.modes || fields.mode || fields.reel || fields.accel
            }
            Wheel(op) if *op == cmd::WHEEL_SPEED.operation() => fields.speed,
            Wheel(op) if *op == cmd::WHEEL_SENSITIVITY.operation() => fields.sensitivity,
            Wheel(_) => {
                fields.mode
                    || fields.modes
                    || fields.reel
                    || fields.sensitivity
                    || fields.accel
                    || fields.speed
            }
            SmartReel => fields.reel,
            Acceleration => fields.accel,
            // A zone needs a positive, fresh baseline in check_lights.
            Zone(..) | MacroList => false,
        })
    }

    pub fn missing_text(&self) -> String {
        self.unavailable
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A Synapse rewrite can replace macro IDs without updating the button
    /// reports. Only use historical labels when a unique current name agrees.
    /// Never add these IDs to names/ids or use them for writing or deleting.
    pub fn display_name(&self, id: u16) -> Option<&String> {
        self.names.get(&id).or_else(|| {
            let old = self.previous_names.get(&id)?;
            (!self.ids.contains(&id) && self.names.values().filter(|&s| s == old).count() == 1)
                .then_some(old)
        })
    }
    /// Equal names need the slot number as well, in any display language.
    pub fn needs_macro_slot(&self, name: &str) -> bool {
        self.names.values().filter(|s| *s == name).nth(1).is_some()
    }
    pub fn macro_label(&self, id: u16) -> String {
        let Some(name) = self.display_name(id) else {
            return "Macro • name unavailable".to_owned();
        };
        if self.needs_macro_slot(name) {
            format!("{name} (slot {id})")
        } else {
            name.clone()
        }
    }
}
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Only the immediate reply to a dedicated edit. Consume before caching.
    pub save: Option<SaveResult>,
    pub tracking: Option<Tracking>,
    pub native_dim: Option<(bool, usize)>,
    // The editor may display a live effect instead of the stored zone.
    pub stored_lights: BTreeMap<u8, Light>,
    pub rules: BTreeMap<Target, LightOptions>,
    pub profile: Profile,
    /// Active host threshold, which can differ from the one read from the mouse.
    pub cap_threshold: Option<u8>,
    pub battery: Option<u8>,
    pub charging: crate::catalog::Charge,
    pub slot: u8,
    pub named_slot: Option<Slot>,
    pub keys: Vec<u8>,
    pub bindings: BTreeMap<u16, [u8; 7]>,
    pub ids: Vec<u16>,
    pub names: BTreeMap<u16, String>,
    pub previous_names: BTreeMap<u16, String>,
    pub unavailable: Vec<Unavailable>,
    pub dpi: [u16; 2],
    /// Independently reported desktop rate on high-speed receivers.
    pub stored_hz: Option<u16>,
    /// Standard selector zero on a shared dock. Never a writable high-speed read.
    pub shared_hz: Option<u16>,
    /// Keyboard sharing a verified high-speed receiver when this mouse was read.
    pub shared_2k_peer: Option<u16>,
    pub hz: Option<u16>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Sensor,
    Wheel,
    Power,
    Lights,
    Keys,
    All,
}
fn number<const N: usize>(d: &[u8], i: usize) -> Result<[u8; N]> {
    d.get(i..i + N)
        .context("Short device reply")?
        .try_into()
        .context("Invalid data")
}
fn word(d: &[u8], i: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(number(d, i)?))
}
fn parse_stages(d: &[u8], max: u16) -> Result<(usize, Vec<[u16; 2]>)> {
    let [_, active, count] = number(d, 0)?;
    ensure!(
        (1..=5).contains(&count) && (1..=count).contains(&active),
        "Unexpected DPI stage index"
    );
    let mut stages = vec![];
    for i in 0..count as usize {
        let at = 3 + i * 7;
        let xy = [word(d, at + 1)?, word(d, at + 3)?];
        ensure!(
            xy.iter().all(|v| (100..=max).contains(v)),
            "DPI out of range"
        );
        stages.push(xy)
    }
    Ok((active as usize - 1, stages))
}
fn stage_data(slot: u8, p: &Profile) -> Vec<u8> {
    let mut out = vec![slot, p.active as u8 + 1, p.stages.len() as u8];
    for (i, [x, y]) in p.stages.iter().enumerate() {
        out.push(i as u8 + 1);
        out.extend(x.to_be_bytes());
        out.extend(y.to_be_bytes());
        out.extend([0, 0]);
    }
    out
}
pub use lights::{DockGame, DockLight, effect_data};
type KeyChange = (u16, [u8; 7], [u8; 7]);

pub enum MacroResolution {
    Ready,
    UploadRequired,
}

/// A name alone cannot authorize a changed macro. Pin the exact events
/// and the list of old IDs the user was told would be retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingUpload {
    pub sequence: Sequence,
    pub keep: Vec<u16>,
}
#[derive(Default)]
struct MacroPlan<'a> {
    ids: Vec<u16>,
    resolved: BTreeMap<String, (u16, flash::MacroStamp)>,
    missing: Vec<&'a Sequence>,
    retained: BTreeMap<String, Vec<u16>>,
}
impl MacroPlan<'_> {
    fn pending(&self) -> Vec<PendingUpload> {
        self.missing
            .iter()
            .map(|seq| PendingUpload {
                sequence: (**seq).clone(),
                keep: self.retained.get(&seq.name).cloned().unwrap_or_default(),
            })
            .collect()
    }

    // Reconnect can bind an existing copy without entering the upload path.
    fn bind(self, check: &mut ApplyCheck, p: &mut Profile) -> Result<()> {
        ensure!(
            self.missing.is_empty(),
            "A macro needs an onboard copy. Review its button in Customize."
        );
        for (&key, binding) in &mut p.maps {
            if binding.kind.is_macro() && binding.value == 0 {
                binding.value = p
                    .macro_names
                    .get(&key)
                    .and_then(|name| self.resolved.get(name))
                    .map(|&(id, _)| id)
                    .context("No confirmed onboard macro")?;
            }
        }
        check.resolved_macros = self.resolved.into_values().collect();
        Ok(())
    }
}

pub const WHEEL_MODES: [&str; 3] = ["Tactile", "Free-Spin", "Precision Tactile"];

fn wheel_value(command: cmd::Command, value: u8) -> String {
    match command {
        cmd::WHEEL_MODE if usize::from(value) < WHEEL_MODES.len() => {
            WHEEL_MODES[usize::from(value)].into()
        }
        cmd::WHEEL_STAGES if (1..=7).contains(&value) => WHEEL_MODES
            .iter()
            .enumerate()
            .filter_map(|(bit, &name)| (value & (1 << bit) != 0).then_some(name))
            .collect::<Vec<_>>()
            .join(", "),
        cmd::SMART_REEL | cmd::WHEEL_ACCELERATION if value <= 1 => {
            if value == 0 { "off" } else { "on" }.into()
        }
        cmd::WHEEL_SPEED | cmd::WHEEL_SENSITIVITY if value <= 4 => {
            format!("level {} of 5", value + 1)
        }
        _ => format!("unknown value 0x{value:02X}"),
    }
}

impl Link {
    fn read_stages(&mut self, slot: u8) -> Result<(usize, Vec<[u16; 2]>)> {
        ensure!((1..=5).contains(&slot), "Unknown DPI profile");
        let data = cmd::DPI_STAGES.read(self, 38, &[slot])?;
        let table = parse_stages(&data, route(self.pid).model.max_dpi)?;
        ensure!(
            data[0] == slot && data.len() >= 3 + 7 * table.1.len(),
            "Invalid onboard DPI stages"
        );
        Ok(table)
    }

    fn read_dpi(&mut self) -> Result<[u16; 2]> {
        let data = cmd::DPI.read(self, 7, &[0])?;
        let xy = [word(&data, 1)?, word(&data, 3)?];
        let max = route(self.pid).model.max_dpi;
        ensure!(
            xy.iter().all(|v| (100..=max).contains(v)),
            "Invalid sensor DPI"
        );
        Ok(xy)
    }
    fn threshold(&mut self) -> Result<u8> {
        let value = cmd::LOW_POWER.read(self, 1, &[])?;
        let [raw @ 12..=255] = value[..] else {
            bail!("Unrecognized low power threshold");
        };
        Ok(Self::threshold_percent(raw))
    }
    fn threshold_percent(raw: u8) -> u8 {
        // Older builds used floor encoding (12 for 5%, 63 for 25%).
        // Decode the nearest 5% tick for those values, but write Synapse's ceiling.
        let pct = u16::from(raw) * 100;
        (((pct + 637) / 1275) * 5).clamp(5, 100) as u8
    }
    fn read_charge(&mut self) -> Result<crate::catalog::Charge> {
        Ok(crate::catalog::Charge::from_report(&cmd::CHARGING.read(
            self,
            2,
            &[0],
        )?))
    }
    pub(crate) fn charging(&mut self) -> Result<bool> {
        self.read_charge()?
            .active()
            .context("Invalid mouse charging status")
    }
    pub fn power(&mut self) -> Result<crate::catalog::Battery> {
        let peer = self.io.paired_receiver();
        let charging = self.read_charge().unwrap_or_default();
        ensure!(
            peer == self.io.paired_receiver(),
            "Receiver changed. Refresh the device."
        );
        let [0, level] = cmd::BATTERY.read(self, 2, &[0])?[..] else {
            bail!("Invalid mouse battery level");
        };
        ensure!(
            peer == self.io.paired_receiver(),
            "Receiver changed. Refresh the device."
        );
        Ok((crate::catalog::battery::percentage(level), charging))
    }
    /// Contact is a reason to refresh power, not proof of a charging current.
    /// The paired mouse answers 00/BB on its own transaction ID, not the base.
    pub fn on_dock(&mut self) -> Option<bool> {
        if self.pid != DOCK {
            return None;
        }
        match cmd::ON_DOCK.read(self, 1, &[]).ok()?.as_slice() {
            [present @ 0..=1] => Some(*present == 1),
            _ => None,
        }
    }
    pub fn switch_mouse_slot(&mut self, id: u8) -> Result<()> {
        ensure!(
            matches!(self.pid, WIRED | DONGLE | DOCK) && (1..=5).contains(&id),
            "Invalid mouse slot"
        );
        self.switch_slot_on(MOUSE, id, Self::slot, "Profile switch")
    }

    /// An independent profile change can match our target. Only a submitted
    /// SET with a lost acknowledgement can be recovered by a matching GET.
    /// Earlier writes (including leaving driver mode) cannot prove submission.
    pub(crate) fn switch_slot_on(
        &mut self,
        tx: u8,
        id: u8,
        read_slot: impl Fn(&mut Link) -> Result<u8>,
        name: &str,
    ) -> Result<()> {
        let mut pending = false;
        let lost = match cmd::ACTIVE_SLOT.write_tracked_on(self, tx, &[id], &mut pending) {
            Ok(()) => None,
            // A switch can lead to more writes. Do not turn a status
            // response, including a timeout code, into permission for them.
            Err(e) if !pending || e.is::<crate::link::DeviceStatus>() => return Err(e),
            Err(e) => Some(e),
        };
        self.confirm(|l| Ok(read_slot(l)? == id), name)
            .map_err(|e| lost.unwrap_or(e))
    }

    pub fn confirm(&mut self, f: impl FnMut(&mut Link) -> Result<bool>, name: &str) -> Result<()> {
        self.confirm_value(name, true, f, |_| {
            format!("{name} was sent but read-back did not match.")
        })
    }
    fn confirm_value<T: Eq>(
        &mut self,
        name: &str,
        expected: T,
        mut read: impl FnMut(&mut Link) -> Result<T>,
        mismatch: impl FnOnce(T) -> String,
    ) -> Result<()> {
        // Only retry reads. A failed final read leaves the value unknown,
        // even if an earlier reply still showed the old value.
        let mut read_after = |ms| {
            thread::sleep(Duration::from_millis(ms));
            read(self)
        };
        for ms in [15, 100, 320, 700] {
            if read_after(ms).is_ok_and(|value| value == expected) {
                return Ok(());
            }
        }
        let actual = read_after(1100).with_context(|| {
            format!("Could not read {name} after sending the change. Refresh before retrying")
        })?;
        ensure!(
            actual == expected,
            "{} Refresh before retrying.",
            mismatch(actual)
        );
        Ok(())
    }
    pub fn key(&mut self, slot: u8, k: u16) -> Result<[u8; 7]> {
        self.read_key(slot, k, false)
    }
    fn read_key(&mut self, slot: u8, k: u16, require_layer_echo: bool) -> Result<[u8; 7]> {
        let mut last = None;
        for _ in 0..4 {
            let a = self.key_sample(slot, k, require_layer_echo)?;
            if last == Some(a) {
                return Ok(a);
            }
            last = Some(a)
        }
        bail!("Inconsistent button read")
    }
    fn key_sample(&mut self, slot: u8, k: u16, require_layer_echo: bool) -> Result<[u8; 7]> {
        let args = [slot, k as u8, (k >> 8) as u8];
        let data = self.assignment_sample(&args, require_layer_echo)?;
        // Some firmware echoes the last written layer. That is too
        // ambiguous to establish that a macro can be safely removed.
        ensure!(
            !require_layer_echo || data.starts_with(&args),
            "Unconfirmed button layer"
        );
        number(&data, 3)
    }
    fn keys(&mut self) -> Result<Vec<u8>> {
        let data = cmd::BUTTONS.read(self, 80, &[])?;
        let n = *data.first().context("Empty button inventory")? as usize;
        Ok(data.get(1..1 + n).context("Truncated inventory")?.to_vec())
    }
    pub fn slot(&mut self) -> Result<u8> {
        match cmd::ACTIVE_SLOT.read(self, 1, &[])?.as_slice() {
            &[n @ 1..=5] => Ok(n),
            [] => bail!("Missing field"),
            _ => bail!("Invalid slot"),
        }
    }
    /// V3 Smart Illumination Control is indexed by onboard profile.
    /// Device modes are half, quarter and off in that order.
    pub(crate) fn smart_dim(&mut self, slot: u8) -> Result<(bool, usize)> {
        ensure!((1..=5).contains(&slot), "Unknown onboard slot");
        let reply = cmd::SMART_DIMMING.read(self, 3, &[slot])?;
        let [echo, on @ 0..=1, mode @ 0..=2] = reply[..] else {
            bail!("Unsupported Smart Dimming reply")
        };
        ensure!(echo == slot, "Wrong Smart Dimming profile");
        Ok((on == 1, usize::from(2 - mode)))
    }
    fn set_smart_dim(
        &mut self,
        slot: u8,
        before: (bool, usize),
        options: &LightOptions,
        check: &ApplyCheck,
    ) -> Result<()> {
        let next = (options.dim, options.percent);
        if next == before {
            return Ok(());
        }
        ensure!(
            next.1 <= 2 && self.slot()? == slot && self.smart_dim(slot)? == before,
            "Smart Dimming changed. Refresh the mouse"
        );
        check.verify_profile(self)?;
        cmd::SMART_DIMMING.write(self, 3, &[slot, u8::from(next.0), 2 - next.1 as u8])?;
        self.confirm_setting("Smart Dimming", |l| {
            Ok((l.smart_dim(slot)? != next).then_some(Difference::Other))
        })
    }
    /// The dedicated editor has no generic control rows. Keep this quick
    /// check on the requested route. Do not request profile names, macro
    /// data or button assignments.
    pub fn mouse_diagnostic(mut self) -> Result<String> {
        ensure!(
            ROUTES.iter().any(|r| r.id == self.pid),
            "Unknown mouse route"
        );
        self.io = Box::new(crate::link::ReadOnly(self.io));
        self.verify()?;
        let slot = self.slot()?;
        let [x, y] = self.read_dpi()?;
        let tracking = self
            .read_tracking()
            .map_or_else(|_| "Unavailable".into(), |v| v.label());
        let rate = match self.observe_polling(slot) {
            Ok(PollingReading::Live(r)) => format!("{} Hz", r.hz),
            Ok(PollingReading::SharedDock(hz)) => format!("{hz} Hz (shared dock)"),
            Err(e) if e.is::<PollingProfileChanged>() => return Err(e),
            Err(_) => "Unavailable".into(),
        };
        let battery = self.power().map_or_else(
            |_| "Unavailable".into(),
            |(n, charging)| crate::catalog::Value::Battery(n, charging).display(),
        );
        self.verify()?;
        ensure!(self.slot()? == slot, "Profile changed during read");
        Ok(format!(
            "{}\nActive slot  {slot}\nDPI  {x} x {y}\nSmart Tracking  {tracking}\nPolling  {rate}\nBattery  {battery}",
            route(self.pid).model.name
        ))
    }

    pub fn snapshot(&mut self, read_keys: bool) -> Result<Snapshot> {
        self.verify()?;
        let model = route(self.pid).model;
        let mut s = Snapshot {
            tracking: self.read_tracking().ok(),
            ..Default::default()
        };
        if let Some(value) = &s.tracking {
            s.profile.tracking = value.clone();
            s.profile.has_tracking = true;
        }
        s.dpi = self.read_dpi()?;
        s.slot = self.slot().unwrap_or(0);
        let p = &mut s.profile;
        if s.slot > 1 {
            s.named_slot = self.mouse_key(s.slot).ok();
        }
        s.native_dim = self.smart_dim(s.slot).ok();
        let (dim, percent) = s.native_dim.unwrap_or((false, 1));
        p.options.dim = dim;
        p.options.percent = percent;
        match self.read_stages(s.slot) {
            Ok((active, stages)) => {
                p.active = active;
                p.stages = stages
            }
            Err(_) => {
                p.active = 0;
                p.stages = vec![s.dpi];
                s.unavailable.push(Unavailable::Stages)
            }
        }
        s.update_polling(match self.observe_polling(s.slot) {
            Err(e) if e.is::<PollingProfileChanged>() => return Err(e),
            reading => reading.ok(),
        });
        let p = &mut s.profile;
        if let Some(hz) = s.hz {
            if self.pid == DOCK {
                s.shared_2k_peer = self.shared_2k_peer(hz).ok().flatten();
            }
            if self.polling_route().receiver_polling()
                && s.slot != 0
                && let Ok(saved) = self.rate_at(s.slot)
                && let Ok(active) = self.slot()
            {
                ensure!(active == s.slot, PollingProfileChanged);
                s.stored_hz = Some(saved);
            }
            p.hz = s.stored_hz.unwrap_or(hz);
        } else if let Some(hz) = s.shared_hz {
            p.hz = hz;
        } else {
            s.unavailable.push(Unavailable::Polling)
        }
        if !self.polling_route().receiver_polling() {
            p.game_hz = 1000
        }
        if model.wireless {
            if let Ok((level, charging)) = self.power() {
                s.battery = Some(level);
                s.charging = charging
            }
            if let Ok(sec @ 60..=900) = cmd::SLEEP.read(self, 2, &[]).and_then(|v| word(&v, 0)) {
                p.sleep = sec
            } else {
                s.unavailable.push(Unavailable::Sleep)
            }
            if let Ok(t) = self.threshold() {
                p.low = t
            } else {
                s.unavailable.push(Unavailable::Threshold)
            }
        }
        if model.wheel {
            for (command, d, max) in [
                (cmd::WHEEL_MODE, &mut p.mode, 2),
                (cmd::WHEEL_STAGES, &mut p.enabled, 7),
                (cmd::WHEEL_SENSITIVITY, &mut p.sensitivity, 4),
                (cmd::WHEEL_SPEED, &mut p.speed, 4),
            ] {
                if let Ok(v) = command.byte(self, 2, &[0], 1)
                    && v <= max
                {
                    *d = v
                } else {
                    s.unavailable.push(Unavailable::Wheel(command.operation()))
                }
            }
            // A usable draft always contains the active mode. The inferred bit
            // must never become evidence for a save or a reconnect.
            if p.enabled & (1 << p.mode) == 0 {
                s.unavailable
                    .push(Unavailable::Wheel(cmd::WHEEL_STAGES.operation()));
                p.enabled |= 1 << p.mode;
            }
            match cmd::SMART_REEL.byte(self, 2, &[0], 1) {
                Ok(v @ 0..=1) => p.reel = v != 0,
                _ => s.unavailable.push(Unavailable::SmartReel),
            }
            match cmd::WHEEL_ACCELERATION.byte(self, 2, &[0], 1) {
                Ok(v @ 0..=1) => p.accel = v != 0,
                _ => s.unavailable.push(Unavailable::Acceleration),
            }
        }
        for &(id, name) in model.zones.iter().chain([(15, "Dock")].iter()) {
            if id == DOCK_ZONE && route(self.pid).paired().is_none() {
                continue;
            }
            match self.read_light(id, s.slot.max(1)) {
                Ok(l) => {
                    p.lights.insert(id, l);
                }
                Err(e) => s.unavailable.push(Unavailable::Zone(name, e.to_string())),
            }
        }
        s.stored_lights.clone_from(&p.lights);
        s.keys = self.keys().unwrap_or_default();
        if read_keys {
            for &id in &s.keys {
                if !model.has_key(id) {
                    continue;
                }
                for k in [id as u16, id as u16 + 256] {
                    if let Ok(bytes) = self.key(0, k) {
                        s.bindings.insert(k, bytes);
                    }
                }
            }
        }
        if model.macros {
            match self.macro_ids() {
                Ok(ids) => {
                    for &id in &ids {
                        if let Ok(name) = self.macro_name(id) {
                            s.names.insert(id, name);
                        }
                    }
                    s.ids = ids;
                }
                Err(_) => s.unavailable.push(Unavailable::MacroList),
            }
        }
        Ok(s)
    }
    fn apply_wheel(&mut self, p: &Profile, check: &ApplyCheck) -> Result<()> {
        let fields = check.fields;
        let slot = check.destination();
        let read_setting = |link: &mut Link, command: cmd::Command| {
            if slot == 0 {
                command.byte(link, 2, &[0], 1)
            } else {
                onboard_settings::scalar(link, slot, command)
            }
        };
        if fields.mode {
            let mask = read_setting(self, cmd::WHEEL_STAGES)
                .context("Could not read the enabled wheel modes")?;
            let newbit = 1 << p.mode;
            if mask & newbit == 0 {
                ensure!(fields.modes, "Wheel modes changed. Refresh the mouse");
                check.verify_profile(self)?;
                cmd::WHEEL_STAGES
                    .write(self, 2, &[slot, mask | newbit])
                    .context("Could not enable the requested wheel mode")?
            }
        } else if fields.modes {
            let mode = read_setting(self, cmd::WHEEL_MODE)?;
            ensure!(
                mode <= 2 && p.enabled & (1 << mode) != 0,
                "Wheel mode changed. Refresh the mouse"
            );
        }
        for (changed, command, name, v) in [
            (fields.mode, cmd::WHEEL_MODE, "wheel mode", p.mode),
            (
                fields.modes,
                cmd::WHEEL_STAGES,
                "enabled wheel modes",
                p.enabled,
            ),
            (
                fields.sensitivity,
                cmd::WHEEL_SENSITIVITY,
                "Smart-Reel sensitivity",
                p.sensitivity,
            ),
            (
                fields.reel,
                cmd::SMART_REEL,
                "Smart-Reel",
                u8::from(p.reel && p.enabled & 2 != 0),
            ),
            (
                fields.speed,
                cmd::WHEEL_SPEED,
                "scroll acceleration level",
                p.speed,
            ),
            (
                fields.accel,
                cmd::WHEEL_ACCELERATION,
                "scroll acceleration",
                u8::from(p.accel && p.enabled & 2 != 0),
            ),
        ] {
            if !changed {
                continue;
            }
            let read = |l: &mut Link| read_setting(l, command);
            if read(self).with_context(|| format!("Could not read {name}"))? == v {
                continue;
            }
            check.verify_profile(self)?;
            command
                .write(self, 2, &[slot, v])
                .with_context(|| format!("Could not send the {name} change"))?;
            let dock_mode = command == cmd::WHEEL_MODE && route(self.pid).paired().is_some();
            self.confirm_value(name, v, read, |actual| {
                let hint = if dock_mode {
                    " If the mouse is on the charging pad, lift it off and move it to wake it."
                } else {
                    ""
                };
                format!(
                    "Requested {} for {name}. The mouse reported {}.{hint}",
                    wheel_value(command, v),
                    wheel_value(command, actual)
                )
            })?;
        }
        Ok(())
    }
    // The same checks run before resolving local macros (no writes) and
    // again immediately before committing the resolved assignments.
    fn key_plan(
        &mut self,
        destination: u8,
        p: &Profile,
        allow_local: bool,
    ) -> Result<Vec<KeyChange>> {
        if p.maps.is_empty() {
            return Ok(Vec::new());
        }
        let ids = self.keys()?;
        let macro_ids = if p.maps.values().any(|a| {
            (a.kind.is_macro() && a.value != 0)
                || (destination == 0 && a.kind == ActionKind::SavedSetting)
        }) {
            self.macro_ids()?
        } else {
            Vec::new()
        };
        let mut plan = vec![];
        for (&key, a) in &p.maps {
            ensure!(ids.contains(&(key as u8)), "Button {key} is absent");
            ensure!(
                !matches!(
                    a.kind,
                    ActionKind::Controller | ActionKind::NativeDefault | ActionKind::Perfect180
                ),
                "Invalid mouse action"
            );
            ensure!(
                a.kind != ActionKind::ScrollStage || matches!(a.value, 4 | 5),
                "Invalid scroll stage"
            );
            // SavedSetting loads a stored assignment into the live map. In
            // the stored map itself this means preserve the existing button.
            if destination != 0 && a.kind == ActionKind::SavedSetting {
                continue;
            }
            let original = self.key(destination, key)?;
            if a.kind.is_macro() {
                if allow_local && a.value == 0 {
                    plan.push((key, original, original));
                    continue;
                }
                let expected = p.macro_names.get(&key);
                if !macro_ids.contains(&a.value) {
                    if let Some(name) = expected {
                        bail!("{name} is missing from the mouse. Reassign it in Customize");
                    }
                    bail!("An assigned macro is missing from the mouse. Reassign it in Customize");
                }
                if let Some(expected) = expected {
                    ensure!(
                        self.macro_name(a.value)? == *expected,
                        "The slot for “{expected}” has changed. Reassign it in Customize"
                    );
                }
            }
            let data = if a.kind == ActionKind::SavedSetting {
                let slot = self.slot()?;
                let saved = self.key(slot, key)?;
                if let Some(id) = assigned_macro(&saved) {
                    ensure!(
                        macro_ids.contains(&id),
                        "Saved button {key} refers to missing macro slot {id}"
                    );
                }
                saved
            } else {
                a.encode()?
            };
            plan.push((key, original, data))
        }
        Ok(plan)
    }
    fn apply_keys(
        &mut self,
        check: &ApplyCheck,
        p: &Profile,
        applied: &mut feedback::Applied,
    ) -> Result<()> {
        let slot = check.destination();
        let plan = self.key_plan(slot, p, false)?;
        if slot == 0 {
            applied.live_keys(&plan);
        }
        self.commit_keys(check, slot, plan)
    }

    /// Only previously verified keys from this exact linked slot. The
    /// normal transfer path can create macros. Reconnect may only resolve
    /// an existing name and matching body, never reuse a numeric macro ID.
    pub fn restore_slot_keys(
        &mut self,
        slot: Slot,
        p: &mut Profile,
        local: &[Sequence],
    ) -> Result<()> {
        ensure!(
            slot.identifies_bank()
                && p.target == Target::Mouse
                && !p.maps.is_empty()
                && p.maps.iter().all(|(&key, b)| {
                    key as u8 != 1
                        && b.kind != ActionKind::SavedSetting
                        && (!b.kind.is_macro() || b.value == 0)
                }),
            "A button requires manual review"
        );
        let mut check = self.prepare_apply(Area::Keys, p)?;
        check.pin(self, &EditTarget::Stored(slot))?;
        let before = self.key_plan(check.destination(), p, true)?;
        ensure!(
            before
                .iter()
                .all(|(_, old, _)| Binding::from_report(old).is_some()),
            "A stored button has an unrecognized assignment"
        );
        self.plan_macros(p, local, false)?.bind(&mut check, p)?;
        let after = self.key_plan(check.destination(), p, false)?;
        ensure!(
            before
                .iter()
                .map(|(k, old, _)| (k, old))
                .eq(after.iter().map(|(k, old, _)| (k, old))),
            "A button changed while checking the profile"
        );
        self.commit_keys(&check, check.destination(), after)
    }

    fn check_assignment_macros(
        &mut self,
        check: &ApplyCheck,
        plan: &[KeyChange],
    ) -> Result<BTreeMap<u16, flash::MacroStamp>> {
        // Only an earlier confirmed write can be rolled back. A one-key
        // repair can still replace an unreadable or dangling macro reference.
        let previous = plan
            .iter()
            .rev()
            .skip(1)
            .filter_map(|(key, old, _)| assigned_macro(old).map(|id| (id, *key)))
            .collect::<BTreeMap<_, _>>();
        let mut originals = BTreeMap::new();
        if !previous.is_empty() {
            let listed = self.macro_ids()?;
            for (id, key) in previous {
                ensure!(
                    listed.contains(&id),
                    "Original macro for button {key} is missing or changed"
                );
                originals.insert(id, self.macro_stamp(id)?);
            }
        }
        // Check all local macros before the first SET, even on unchanged
        // buttons. The first changed key is checked in write_key itself.
        let first = plan.first().and_then(|(_, _, next)| assigned_macro(next));
        for (&id, &expected) in &check.resolved_macros {
            if Some(id) == first {
                continue;
            }
            let matches = match originals.get(&id) {
                Some(&stamp) => stamp == expected,
                None => self.matches_macro_stamp(id, expected)?,
            };
            ensure!(
                matches,
                "The profile or macro changed. Review this assignment again."
            );
        }
        Ok(originals)
    }

    fn commit_keys(
        &mut self,
        check: &ApplyCheck,
        destination: u8,
        mut plan: Vec<KeyChange>,
    ) -> Result<()> {
        plan.retain(|&(_, old, next)| key_action(old) != key_action(next));
        let originals = self.check_assignment_macros(check, &plan)?;
        if plan.is_empty() && !check.resolved_macros.is_empty() {
            check.verify(self)?;
        } else {
            check.verify_slot(self)?;
        }
        for (index, &change) in plan.iter().enumerate() {
            if let Err(e) = self.write_key(check, destination, change, None) {
                // A missing reply does not authorize a second SET. Restore
                // only earlier changes we actually confirmed in this batch.
                let mut message = format!("Button {}: {e:#}", change.0);
                for &(button, original, written) in plan[..index].iter().rev() {
                    if let Err(reason) = self.write_key(
                        check,
                        destination,
                        (button, written, original),
                        Some(&originals),
                    ) {
                        message
                            .push_str(&format!("\nCould not restore button {button}: {reason:#}"));
                    }
                }
                bail!(message);
            }
        }
        Ok(())
    }
    fn write_key(
        &mut self,
        check: &ApplyCheck,
        destination: u8,
        (key, before, data): KeyChange,
        rollback: Option<&BTreeMap<u16, flash::MacroStamp>>,
    ) -> Result<()> {
        let restoring = rollback.is_some();
        let stored = destination != 0;
        if stored {
            // The inventory check also verifies the destination header.
            check.verify_device(self)?;
            self.check_key_destination(destination, check)?;
        } else {
            check.verify(self)?;
        }
        if let Some(id) = assigned_macro(&data) {
            // A previous SET and its readback may have outlasted the
            // preflight check. Never rely on the number alone for rollback.
            if let Some(originals) = rollback {
                let unchanged = match originals.get(&id) {
                    Some(&stamp) => {
                        self.macro_ids()?.contains(&id) && self.matches_macro_stamp(id, stamp)?
                    }
                    None => false,
                };
                ensure!(
                    unchanged,
                    "Original macro for button {key} is missing or changed"
                );
            } else if let Some(&stamp) = check.resolved_macros.get(&id) {
                ensure!(
                    self.macro_ids()?.contains(&id) && self.matches_macro_stamp(id, stamp)?,
                    "The profile or macro changed. Review this assignment again."
                );
            }
        }
        let sibling = stored
            .then(|| self.key(destination, key ^ 256))
            .transpose()?;
        let current = key_action(self.read_key(destination, key, !stored && restoring)?);
        if restoring && current == key_action(data) {
            return Ok(());
        }
        ensure!(
            current == key_action(before),
            "Assignment changed on the mouse. Refresh before retrying."
        );
        check.verify_profile(self)?;
        let mut args = [0; 10];
        args[..3].copy_from_slice(&[destination, key as u8, (key >> 8) as u8]);
        args[3..].copy_from_slice(&data);
        let pending = std::cell::Cell::new(false);
        let sent = self.set_button_report(&args, &pending);
        if sent.is_err() && !pending.get() {
            return sent;
        }
        // A receiver can lose the acknowledgment after the mouse accepted
        // the action. Require an exact layer echo for live recovery. Stored
        // maps can echo the last written layer instead, so verify both.
        let strict = !stored && (restoring || sent.is_err());
        let verified = self.confirm_value(
            "button assignment",
            key_action(data),
            |l| {
                check.verify(l)?;
                let actual = l.read_key(destination, key, strict)?;
                if let Some(old) = sibling {
                    ensure!(
                        key_action(l.key(destination, key ^ 256)?) == key_action(old),
                        "The other button layer changed"
                    );
                }
                check.verify_slot(l)?;
                Ok(key_action(actual))
            },
            |actual| {
                if actual == key_action(before) {
                    "The mouse still reports the previous assignment.".into()
                } else {
                    "The mouse reported a different assignment.".into()
                }
            },
        );
        match sent {
            Ok(()) => verified,
            Err(e) => verified.with_context(|| format!("{e:#}")),
        }
    }
    #[cfg(test)]
    pub fn resolve_macros(&mut self, p: &mut Profile, local: &[Sequence]) -> Result<()> {
        let mut check = self.prepare_apply(Area::Keys, p)?;
        self.prepare_assignments(&mut check, p, local)
    }

    // A zero ID denotes a local macro. The same resolution runs again after
    // confirmation, so a missing slot never authorizes an automatic upload.
    pub fn resolve_for_apply(
        &mut self,
        check: &mut ApplyCheck,
        p: &mut Profile,
        local: &[Sequence],
        allow_upload: bool,
    ) -> Result<MacroResolution> {
        check.verify(self)?;
        self.key_plan(check.destination(), p, true)?;
        let plan = self.plan_macros(p, local, false)?;
        if !plan.missing.is_empty() && !allow_upload {
            return Ok(MacroResolution::UploadRequired);
        }
        self.resolve_plan(plan, check, p)?;
        Ok(MacroResolution::Ready)
    }

    fn plan_macros<'a>(
        &mut self,
        p: &Profile,
        local: &'a [Sequence],
        review: bool,
    ) -> Result<MacroPlan<'a>> {
        p.device_keys_ready()?;
        let mut wanted = BTreeMap::new();
        for name in p.local_names() {
            if wanted.contains_key(name) {
                continue;
            }
            let mut choices = local.iter().filter(|s| s.name == *name);
            let seq = choices
                .next()
                .with_context(|| format!("Missing local macro “{name}”"))?;
            ensure!(choices.next().is_none(), "Duplicate local macro “{name}”");
            seq.encode()?;
            wanted.insert(name.clone(), seq);
        }
        let mut plan = MacroPlan::default();
        if wanted.is_empty() {
            return Ok(plan);
        }
        // As on catalog routes, stop when all matches are verified. A
        // later incomplete upload cannot affect an existing assignment.
        plan.ids = self.macro_ids()?;
        for &id in &plan.ids {
            let name = self.macro_name(id)?;
            let Some(seq) = wanted.get(&name) else {
                continue;
            };
            if let Some(stamp) = self.matching_macro(id, seq)? {
                wanted.remove(&name);
                plan.retained.remove(&name);
                plan.resolved.insert(name, (id, stamp));
                if wanted.is_empty() {
                    break;
                }
            } else {
                plan.retained.entry(name).or_default().push(id);
            }
        }
        for (name, seq) in wanted {
            ensure!(
                review || !plan.retained.contains_key(&name),
                "“{name}” differs from the onboard copy. Review a save in Onboard profiles to keep both versions."
            );
            plan.missing.push(seq);
        }
        Ok(plan)
    }

    fn resolve_plan(
        &mut self,
        mut plan: MacroPlan<'_>,
        check: &mut ApplyCheck,
        p: &mut Profile,
    ) -> Result<()> {
        let slot = check.slot.context("Missing assignment profile")?;
        let uploaded = self.upload_batch(
            &plan.missing,
            slot,
            check.identity.as_ref(),
            Some(&plan.ids),
        )?;
        for (seq, found) in plan.missing.drain(..).zip(uploaded) {
            plan.resolved.insert(seq.name.clone(), found);
        }
        plan.bind(check, p)
    }
    pub fn prepare_assignments(
        &mut self,
        check: &mut ApplyCheck,
        p: &mut Profile,
        local: &[Sequence],
    ) -> Result<()> {
        // For an isolated assignment change with no uploads, apply_keys
        // already builds and validates the complete plan before its first SET.
        if check.area == Area::All || (check.area == Area::Keys && p.local_names().next().is_some())
        {
            self.resolve_for_apply(check, p, local, true)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn apply(&mut self, area: Area, p: &Profile) -> Result<()> {
        let mut p = p.clone();
        let mut check = self.prepare_apply(area, &p)?;
        self.prepare_assignments(&mut check, &mut p, &[])?;
        self.apply_prepared(check, &p)
    }

    pub fn apply_prepared(&mut self, check: ApplyCheck, p: &Profile) -> Result<()> {
        self.apply_reviewed(check, p).map(|_| ())
    }

    pub fn apply_reviewed(&mut self, check: ApplyCheck, p: &Profile) -> Result<feedback::Applied> {
        let mut applied = feedback::Applied::default();
        let area = check.area;
        let fields = check.fields;
        let r = route(self.pid);
        if matches!(area, Area::Keys | Area::All) {
            ensure!(p.local_names().next().is_none(), "Unresolved local macro");
        }
        check.verify(self)?;
        if let Some(old) = &check.tracking {
            self.apply_tracking(old, &p.tracking.canonical())?;
        }
        if fields.dpi {
            let slot = check.slot.context("Missing DPI profile")?;
            let expected = (p.active, p.stages.clone());
            if self.read_stages(slot)? != expected {
                let data = stage_data(slot, p);
                check.verify_profile(self)?;
                cmd::DPI_STAGES.write(self, data.len() as u8, &data)?;
                self.confirm_setting("Stages", |l| {
                    let (active, stages) = l.read_stages(slot)?;
                    Ok(Difference::stages(p, active, &stages))
                })?;
            }
            let [x, y] = p.stages[p.active];
            // A stage write can change live DPI without updating the independent
            // DPI register restored by the next hardware profile switch.
            let live = self.read_dpi()?;
            let saved = onboard_settings::dpi(self, slot)?;
            if saved != [x, y] || live != [x, y] {
                check.verify_profile(self)?;
                let [a, b] = x.to_be_bytes();
                let [c, d] = y.to_be_bytes();
                cmd::DPI.write(self, 7, &[slot, a, b, c, d, 0, 0])?;
                self.confirm_setting("DPI", |l| {
                    let saved = onboard_settings::dpi(l, slot)?;
                    let actual = if saved != [x, y] {
                        saved
                    } else {
                        l.read_dpi()?
                    };
                    Ok((actual != [x, y]).then_some(Difference::Dpi([x, y], actual)))
                })?;
            }
            check.verify_slot(self)?;
        }
        if fields.rate {
            self.apply_rate(&check, p.rates(self.pid)[0])?;
        }
        if r.model.wheel && matches!(area, Area::Wheel | Area::All) {
            check.verify_slot(self)?;
            self.apply_wheel(p, &check)?;
        }
        if r.model.wireless && fields.sleep && word(&cmd::SLEEP.read(self, 2, &[])?, 0)? != p.sleep
        {
            check.verify_profile(self)?;
            cmd::SLEEP.write(self, 2, &p.sleep.to_be_bytes())?;
            self.confirm_setting("Sleep", |l| {
                let actual = word(&cmd::SLEEP.read(l, 2, &[])?, 0)?;
                ensure!((60..=900).contains(&actual), "Unrecognized sleep interval");
                Ok((actual != p.sleep).then_some(Difference::Sleep(p.sleep, actual)))
            })?;
        }
        if r.model.wireless && fields.low {
            let raw = (u16::from(p.low) * 255).div_ceil(100) as u8;
            let current = cmd::LOW_POWER.read(self, 1, &[])?;
            ensure!(
                matches!(current.as_slice(), [12..=255]),
                "Unexpected battery threshold"
            );
            if current != [raw] {
                check.verify_profile(self)?;
                cmd::LOW_POWER.write(self, 1, &[raw])?;
                self.confirm_setting("Battery threshold", |l| {
                    let value = cmd::LOW_POWER.read(l, 1, &[])?;
                    let [actual @ 12..=255] = value[..] else {
                        bail!("Unrecognized low power threshold");
                    };
                    let percent = Self::threshold_percent(actual);
                    Ok((actual != raw).then_some(if percent != p.low {
                        Difference::Threshold(p.low, percent)
                    } else {
                        Difference::Other
                    }))
                })?;
            }
        }
        if matches!(area, Area::Lights | Area::All) {
            check.verify_slot(self)?;
            applied.native_dim = self.apply_lights(p, &check)?;
        }
        if matches!(area, Area::Keys | Area::All) {
            check.verify_slot(self)?;
            self.apply_keys(&check, p, &mut applied)?
        }
        if check.destination() != 0 {
            check.verify_profile(self)?;
        }
        Ok(applied)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_controls_only_block_their_own_area_and_all() {
        let mut state = Snapshot::default();
        assert!(state.complete(Area::All));
        state.unavailable = vec![
            Unavailable::Zone("Wheel", "polling".into()),
            Unavailable::MacroList,
        ];
        assert!(state.complete(Area::Sensor) && state.complete(Area::Wheel));
        assert!(!state.complete(Area::All));
        assert_eq!(state.missing_text(), "Wheel (polling), macro list");
        state.unavailable.extend([
            Unavailable::SmartReel,
            Unavailable::Stages,
            Unavailable::Threshold,
        ]);
        assert!(!state.complete(Area::Sensor));
        assert!(!state.complete(Area::Power));
        assert!(!state.complete(Area::Wheel));
        assert!(state.complete(Area::Keys) && state.complete(Area::Lights));
    }
    #[test]
    fn table() {
        let p = Profile::default();
        for slot in 1..=5 {
            let data = stage_data(slot, &p);
            assert_eq!(data[0], slot);
            assert_eq!(
                parse_stages(&data, 50000).unwrap(),
                (p.active, p.stages.clone())
            );
        }
        assert!(parse_stages(&[1, 1, 5], 50000).is_err());
        assert!(parse_stages(&[1, 0, 6], 50000).is_err());
    }
    #[test]
    fn policy() {
        let p = Profile {
            eco: true,
            smart: true,
            games: "game.exe".into(),
            low: 10,
            ..Profile::default()
        };
        assert_eq!(
            p.desired(
                Some(10),
                crate::catalog::Charge::Unavailable,
                true,
                "game.exe"
            ),
            None
        );
        assert_eq!(
            p.desired(
                Some(11),
                crate::catalog::Charge::Unavailable,
                true,
                "game.exe"
            ),
            Some(4000)
        );
        assert_eq!(
            p.desired(
                Some(9),
                crate::catalog::Charge::Known(false),
                true,
                "GAME.exe"
            ),
            Some(125)
        );
        assert_eq!(
            p.desired(
                Some(9),
                crate::catalog::Charge::Known(true),
                true,
                "game.exe"
            ),
            Some(4000)
        );
        assert_eq!(
            p.desired(None, crate::catalog::Charge::Known(false), true, "other"),
            Some(1000)
        );
    }
}
#[cfg(test)]
mod historical_labels {
    use super::*;
    #[test]
    fn old_macro_ids_are_display_only() {
        let mut snapshot = Snapshot::default();
        snapshot.previous_names.insert(3, "Jump".into());
        assert_eq!(snapshot.display_name(3), None);
        snapshot.ids.push(6);
        snapshot.names.insert(6, "Jump".into());
        assert_eq!(snapshot.macro_label(3), "Jump");
        assert!(!snapshot.ids.contains(&3) && !snapshot.names.contains_key(&3));
        snapshot.names.insert(7, "Jump".into());
        assert_eq!(snapshot.display_name(3), None);
        snapshot.ids.push(3);
        snapshot.names.insert(3, "Reload".into());
        assert_eq!(snapshot.macro_label(3), "Reload");
    }
}
