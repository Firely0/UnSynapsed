//! Blade lighting and charge policies. The HyperFlux charge command uses
//! the mouse-side transaction on the receiver, never the keyboard endpoint.
pub mod banks;
pub mod cooling;
pub mod follow;
pub mod indicators;
pub mod panel;
pub mod screen;
pub mod static_frame;
use super::{Control, Link, Value};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const HEALTH: &str = "Battery Health Optimizer";
pub const LIGHTING: &str = "System Lighting";
const TX: u8 = 31;
const ONCE: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Charge,
    AutoPair,
    Lid,
    Vapor,
    Sleep,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Logo {
    Off,
    Static,
    Breathing,
}

impl Logo {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Static => "Static",
            Self::Breathing => "Breathing",
        }
    }
    pub fn from_id(id: u8) -> Option<Self> {
        Some(match id {
            0 => Self::Off,
            1 => Self::Static,
            2 => Self::Breathing,
            _ => return None,
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Optimizer {
    pub enabled: bool,
    pub limit: u8,
    pub full: Option<bool>,
    /// Advisory from a successful, separate SKU query. Never a charge
    /// command, a claim of authenticity or part of a saved profile.
    #[serde(skip)]
    pub battery_warning: bool,
}
impl Optimizer {
    /// On older models no override exists. On newer Blades an unreadable
    /// override makes the limit informative only, never an editable baseline.
    pub fn missing_override(self, pid: u16) -> bool {
        one_full_charge(pid) && self.full.is_none()
    }

    pub fn display(self) -> String {
        if !self.enabled {
            "Off".into()
        } else if self.full == Some(true) {
            format!("{}% · One full charge allowed", self.limit)
        } else {
            format!("{}%", self.limit)
        }
    }
    fn valid(self, pid: u16) -> bool {
        valid_limit(self.limit)
            && self.full.is_some() == one_full_charge(pid)
            && (self.enabled || self.full != Some(true))
    }
    fn raw(self) -> u8 {
        (u8::from(self.enabled) << 7) | self.limit
    }
}
/// Supported limits when the controller has a Battery Health Optimizer.
/// One full charge is an independent, temporary override.
pub const CHARGE_LIMITS: [u8; 7] = [50, 55, 60, 65, 70, 75, 80];
fn valid_limit(n: u8) -> bool {
    CHARGE_LIMITS.contains(&n)
}
/// Models that expose one full charge independently of the saved limit.
pub fn one_full_charge(pid: u16) -> bool {
    matches!(pid,0x2b6..=0x2b8|0x2c5..=0x2c7|0x2e0|0x2e1)
}
pub fn has_logo(pid: u16) -> bool {
    matches!(
        pid,
        0x233
            | 0x234
            | 0x23a
            | 0x245
            | 0x24b
            | 0x24c
            | 0x253
            | 0x256
            | 0x26d
            | 0x26e
            | 0x270
            | 0x276
            | 0x279
    ) || pid != 0xcf && Field::Charge.supported(pid)
}
pub fn dual_power(pid: u16) -> bool {
    super::PRODUCTS.get(&pid).is_some_and(|p| {
        p.family == "Laptop"
            && p.variant == "Main"
            && p.controls.contains(&Control::BladeBrightness)
    })
}

fn led_selector(pid: u16) -> u8 {
    u8::from(matches!(pid, 0x2e0 | 0x2e1))
}
fn get_byte(l: &mut Link, op: u8) -> Result<u8> {
    match l.request(TX, 7, op | 128, 1, &[])?.as_slice() {
        &[v] => Ok(v),
        _ => bail!("Invalid charge-control report"),
    }
}
fn read_charge(l: &mut Link) -> Result<Optimizer> {
    let raw = get_byte(l, 18)?;
    let limit = raw & 127;
    let enabled = raw & 128 != 0;
    // A factory reset can leave the limit at zero while disabled. Display
    // the model's starting limit without sending it until an explicit edit.
    let limit = if raw == 0 {
        if l.pid == 0xcf { 50 } else { 80 }
    } else {
        limit
    };
    ensure!(valid_limit(limit), "Unsupported charging limit");
    let full = if one_full_charge(l.pid) {
        // 07/92 and 07/8F are independent. A failed second read cannot
        // tell us the override is off or invalidate a verified charge limit.
        get_byte(l, 15).ok().map(|flags| flags & ONCE != 0)
    } else {
        None
    };
    Ok(Optimizer {
        enabled,
        limit,
        full,
        battery_warning: panel::battery_warning(l),
    })
}
fn write_charge(l: &mut Link, old: Optimizer, new: Optimizer) -> Result<()> {
    ensure!(
        !old.missing_override(l.pid),
        "Read the charge settings again before editing. The one-time charge status is unavailable."
    );
    ensure!(
        new.valid(l.pid),
        "Use a charge limit from 50% to 80% in steps of 5%"
    );
    ensure!(
        old.full.is_some() == new.full.is_some() && old.battery_warning == new.battery_warning,
        "Charge controller changed"
    );
    if old.raw() != new.raw() {
        l.request(TX, 7, 18, 1, &[new.raw()])?;
        ensure!(
            get_byte(l, 18)? == new.raw(),
            "Charge limit was not confirmed"
        );
    }
    if let (Some(previous), Some(full)) = (old.full, new.full)
        && previous != full
    {
        // 07:0F also carries boost, maximum fan speed and local dimming.
        // Never write a stale copy of those bits or restart a consumed override.
        let live = get_byte(l, 15)?;
        if (live & ONCE != 0) == full {
            return Ok(());
        }
        ensure!(
            get_byte(l, 18)? == new.raw() && get_byte(l, 15)? == live,
            "Power mode changed. Refresh before allowing a full charge."
        );
        let next = (live & !ONCE) | if full { ONCE } else { 0 };
        l.request(TX, 7, 15, 1, &[next])?;
        ensure!(
            get_byte(l, 15)? == next,
            "Power mode was not confirmed. Refresh the system."
        );
    }
    Ok(())
}
fn led(l: &mut Link, op: u8, profile: u8, zone: u8) -> Result<u8> {
    match l.request(TX, 3, op | 128, 3, &[profile, zone])?.as_slice() {
        &[p, z, v] if p == profile && z == zone => Ok(v),
        _ => bail!("Unexpected system lighting reply"),
    }
}
fn lid_on(l: &mut Link) -> Result<bool> {
    match led(l, 0, led_selector(l.pid), 4)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => bail!("Unrecognized lid lighting mode"),
    }
}
fn lid_style(l: &mut Link) -> Result<Logo> {
    match led(l, 2, led_selector(l.pid), 4)? {
        0 => Ok(Logo::Static),
        2 => Ok(Logo::Breathing),
        _ => bail!("Unrecognized lid lighting mode"),
    }
}

// Synapse 695 module 6737 (getLogoLightingFromDevice) stops at Off.
// Its hidden style can be unreadable while the LED is switched off.
fn read_logo(l: &mut Link) -> Result<Logo> {
    if lid_on(l)? {
        lid_style(l)
    } else {
        Ok(Logo::Off)
    }
}

fn write_logo(l: &mut Link, old: Value, target: Logo) -> Result<()> {
    // The display-only shortcut above never authorizes a write. Require
    // both fields even when the logo was off at the time of review.
    let on = lid_on(l)?;
    let effect = lid_style(l)?;
    ensure!(
        old == Value::Logo(if on { effect } else { Logo::Off }),
        "The lid effect changed. Refresh before editing it."
    );
    let state = target != Logo::Off;
    let style = if state { target } else { Logo::Static };
    let profile = led_selector(l.pid);
    if effect != style {
        let raw = if style == Logo::Breathing { 2 } else { 0 };
        l.request(TX, 3, 2, 3, &[profile, 4, raw])?;
        ensure!(lid_style(l)? == style, "Could not confirm lid effect");
    }
    if on != state {
        ensure!(
            lid_on(l)? == on,
            "The lid effect changed. Refresh before editing it."
        );
        l.request(TX, 3, 0, 3, &[profile, 4, u8::from(state)])
            .context("Lid effect may have changed. Check the logo power setting.")?;
    }
    Ok(())
}
impl Field {
    pub fn supported(self, pid: u16) -> bool {
        match self {
            Self::Charge => {
                pid == 0xcf || one_full_charge(pid) || matches!(pid,0x28a..=0x28c|0x29d..=0x2a0)
            }
            Self::AutoPair => pid == 0xcf,
            Self::Lid => has_logo(pid),
            Self::Vapor | Self::Sleep => pid == 0x2c7,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Lid => "Logo Effect",
            Self::Charge => HEALTH,
            Self::AutoPair => "Seamless Auto-Pairing",
            Self::Vapor => "Vapor Chamber Lighting",
            Self::Sleep => "Sleep",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Charge | Self::AutoPair => self.label(),
            _ => LIGHTING,
        }
    }
    pub fn matches(self, group: &str, label: &str) -> bool {
        group == self.group()
            && if self == Self::Charge {
                matches!(label, "Enabled" | "Charge Limit" | "Allow One Full Charge")
            } else if self == Self::AutoPair {
                label == "Enabled"
            } else {
                label == self.label()
            }
    }
    pub fn base(self) -> Option<Value> {
        match self {
            Self::Lid => Some(Value::Logo(Logo::Static)),
            Self::Vapor => Some(Value::Toggle(true)),
            Self::Sleep => Some(Value::VaporSleep {
                mode: 0,
                minutes: 0,
            }),
            Self::Charge | Self::AutoPair => None,
        }
    }
    pub fn accepts(self, v: Value) -> bool {
        match (self, v) {
            (Self::Lid, Value::Logo(_)) | (Self::Vapor, Value::Toggle(_)) => true,
            (Self::Sleep, Value::VaporSleep { mode, minutes }) => {
                matches!((mode, minutes), (0 | 1, 0) | (2, 1..=60))
            }
            _ => false,
        }
    }
    pub(super) fn read(self, l: &mut Link) -> Result<Value> {
        ensure!(self.supported(l.pid), "Unknown system control");
        Ok(match self {
            Self::Lid => Value::Logo(read_logo(l)?),
            Self::Charge => Value::Optimizer(read_charge(l)?),
            Self::AutoPair => match l.request(TX, 0, 0xd5, 1, &[])?.as_slice() {
                &[v @ 0..=1] => Value::Toggle(v == 1),
                _ => bail!("Unknown automatic pairing state"),
            },
            Self::Vapor => match led(l, 0, 0, 38)? {
                v @ 0..=1 => Value::Toggle(v != 0),
                _ => bail!("Unknown vapor chamber state"),
            },
            Self::Sleep => {
                let data = l.request(TX, 3, 161, 4, &[0, 38])?;
                let &[0, 38, mode, minutes] = data.as_slice() else {
                    bail!("No vapor chamber sleep reply")
                };
                let v = Value::VaporSleep { mode, minutes };
                ensure!(self.accepts(v), "Unknown sleep lighting state");
                v
            }
        })
    }
    pub(super) fn write(self, l: &mut Link, old: Value, new: Value) -> Result<()> {
        ensure!(self.supported(l.pid), "Unknown system control");
        if let (Self::Charge, Value::Optimizer(a), Value::Optimizer(b)) = (self, old, new) {
            return write_charge(l, a, b);
        }
        // This receiver-wide flag has its own operation. Never run the pair or
        // unpair sequence or save it in a lighting profile.
        if let (Self::AutoPair, Value::Toggle(_), Value::Toggle(on)) = (self, old, new) {
            l.request(TX, 0, 0x55, 1, &[u8::from(on)])?;
            return Ok(());
        }
        ensure!(self.accepts(new), "Invalid system setting");
        match new {
            Value::Logo(target) => write_logo(l, old, target)?,
            Value::Toggle(on) => {
                l.request(TX, 3, 0, 3, &[1, 38, u8::from(on)])?;
            }
            Value::VaporSleep { mode, minutes } => {
                l.request(TX, 3, 33, 4, &[0, 38, mode, minutes])?;
            }
            _ => bail!("Invalid lighting setting"),
        }
        Ok(())
    }
}
pub(super) fn controls(pid: u16) -> impl Iterator<Item = Control> {
    [
        Field::Lid,
        Field::Vapor,
        Field::Sleep,
        Field::Charge,
        Field::AutoPair,
    ]
    .into_iter()
    .filter(move |s| s.supported(pid))
    .map(Control::System)
}

pub(super) fn level(l: &mut Link, profile: u8) -> Result<u8> {
    led(l, 3, profile, 5)
}
pub(super) fn set_level(l: &mut Link, profile: u8, raw: u8) -> Result<()> {
    l.request(TX, 3, 3, 3, &[profile, 5, raw])?;
    Ok(())
}

#[cfg(test)]
mod optimizer_tests {
    use super::*;
    #[test]
    fn only_the_seven_documented_limits_survive_validation() {
        let mut supported = (0, 0);
        for product in crate::catalog::PRODUCTS.values().filter(|p| {
            p.family == "Laptop" && p.controls.contains(&Control::System(Field::Charge))
        }) {
            let pid = product.pid;
            supported.0 += 1;
            supported.1 += usize::from(one_full_charge(pid));
            for limit in 0..=u8::MAX {
                let known = (50..=80).contains(&limit) && limit.is_multiple_of(5);
                for full in [None, Some(false), Some(true)] {
                    let charge = Optimizer {
                        enabled: true,
                        limit,
                        full,
                        battery_warning: false,
                    };
                    assert_eq!(
                        charge.valid(pid),
                        known && full.is_some() == one_full_charge(pid)
                    );
                    if full == Some(true) {
                        assert!(
                            !Optimizer {
                                enabled: false,
                                ..charge
                            }
                            .valid(pid)
                        );
                    }
                }
            }
        }
        assert_eq!(supported, (15, 8));
    }
}
