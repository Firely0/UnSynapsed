//! Synapse Sage / SagePC controllers. The product manifest determines
//! the numbered report, interface and polling command. Other console and
//! Bluetooth IDs are different transports and are deliberately absent.
use super::{Control, Link, Product, Readings, Value};
use anyhow::{Context, Result, bail, ensure};

pub mod calibration;
pub mod input;
pub mod lighting;
mod motors;
pub mod pulse;
mod sticks;
mod triggers;
mod wire;
pub mod xbox;
use sticks::Side;
pub use sticks::{CLUTCH, DEADZONES};
pub use triggers::Trigger;
pub(super) use wire::open;

#[cfg(test)]
pub(super) mod tests;

pub const TIMEOUTS: [u16; 5] = [300, 900, 1800, 2700, 3600];

/// Simultaneous opposite cardinal directions. The displayed order differs
/// from the controller's codes for both First/Last and Absolute Up/None.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum Socd {
    Neutral = 0,
    Last = 1,
    First = 2,
    None = 3,
    AbsoluteUp = 4,
}
impl Socd {
    pub fn label(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::First => "First Input Priority",
            Self::Last => "Last Input Priority",
            Self::AbsoluteUp => "Absolute Up Priority",
            Self::None => "No SOCD Cleaning",
        }
    }
}

/// The controller re-enumerates on change. Never include this setting
/// in a profile, on reconnect or in a batch of game-linked edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum UsbMode {
    Hid = 0,
    Xbox = 1,
    XInput = 2,
}
impl UsbMode {
    pub const MODES: [Self; 3] = [Self::XInput, Self::Hid, Self::Xbox];
    pub fn label(self) -> &'static str {
        match self {
            Self::Hid => "HID",
            Self::Xbox => "Xbox",
            Self::XInput => "XInput",
        }
    }
    pub fn shortcut(self) -> &'static str {
        match self {
            Self::XInput => "Function + Menu + A",
            Self::Hid => "Function + Menu + Y",
            Self::Xbox => "Function + Menu + X",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::XInput => "Standard controller input for PC games.",
            Self::Hid => "Direct HID input. Some games only recognize XInput.",
            Self::Xbox => {
                "Xbox compatibility. Device settings may become unavailable until you switch back."
            }
        }
    }
    pub fn confirmation(self) -> String {
        let mut msg = format!(
            "Restart the controller in {} mode? Your controller will briefly disconnect.",
            self.label()
        );
        if self == Self::Xbox {
            msg.push_str("\n\nTo edit settings again, switch to XInput with Function + Menu + A or HID with Function + Menu + Y.");
        }
        msg
    }
}
pub fn socd_options(pid: u16) -> &'static [Socd] {
    use Socd::*;
    match pid {
        0x1013 => &[Neutral, First, Last, AbsoluteUp, None],
        0x1025 | 0x1027 | 0x1030 | 0x1032 => &[Neutral, First, Last, None],
        0xa74 | 0xa75 | 0xa78 | 0xa79 | 0xa7c | 0xa7d => &[Neutral, First, Last],
        _ => &[],
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    model: u16,
    variant: &'static str,
    interface: i32,
    report: u8,
}

pub(super) fn layout(pid: u16) -> Option<Layout> {
    let (model, variant) = match pid {
        0xa45 | 0xa4c | 0xa57 | 0xa5a | 0xa74 | 0xa7c | 0x1013 | 0x1025 | 0x1030 => (pid, "Main"),
        0xa75 => (0xa74, "USB"),
        0xa7d => (0xa7c, "USB"),
        0xa59 => (0xa57, "Receiver"),
        0xa78 | 0xa79 => (0xa74, "Receiver"),
        0x1027 => (0x1025, "Receiver"),
        0x1032 => (0x1030, "Receiver"),
        _ => return None,
    };
    Some(Layout {
        model,
        variant,
        interface: if model == 0x1013 { 2 } else { 1 },
        report: if matches!(model, 0xa57 | 0xa74 | 0xa7c) {
            10
        } else {
            4
        },
    })
}

impl Layout {
    fn firmware_endpoint(self) -> bool {
        matches!(self.variant, "Main" | "USB")
    }
    fn has_motors(self) -> bool {
        matches!(self.model, 0xa45 | 0xa4c | 0xa74 | 0xa7c)
    }
    fn has_triggers(self) -> bool {
        matches!(
            self.model,
            0xa45 | 0xa4c | 0xa57 | 0xa74 | 0xa7c | 0x1025 | 0x1030
        )
    }
    fn has_battery(self) -> bool {
        matches!(self.model, 0xa4c | 0xa57 | 0xa74 | 0x1025 | 0x1030)
    }

    fn fields(self) -> impl Iterator<Item = Field> {
        use Field::*;
        use Side::*;
        [
            Polling,
            Motors,
            Enumeration,
            OpposingDirections,
            FourWay,
            InstantSwitch,
            LeftCircular,
            RightCircular,
            Deadzone(Left),
            Deadzone(Right),
            PreventDouble,
            Clutch(Left),
            Clutch(Right),
            Actuation(Left),
            Actuation(Right),
            Sleep,
        ]
        .into_iter()
        .filter(move |field| match field {
            Polling => true,
            Motors => self.has_motors(),
            Enumeration => self.variant != "Receiver" && matches!(self.model, 0xa74 | 0xa7c),
            Actuation(_) => self.has_triggers(),
            Sleep => self.variant != "Receiver" && self.has_battery(),
            InstantSwitch => self.model == 0x1013,
            OpposingDirections => !socd_options(self.model).is_empty(),
            _ => self.model != 0x1013,
        })
    }
}

pub(super) const STRIP_BRIGHTNESS: Control = Control::Brightness {
    tx: 0,
    extended: true,
    zone: 0,
};

// SagePC reads the first region but sets AllRegion on profile 1, even
// with no onboard slots. All seven Kitsune editions have one 32-LED strip.
// Only use the broadcast if this controller reports exactly that geometry.
pub(super) fn strip_brightness(link: &mut Link, slot: u8) -> Result<Value> {
    ensure!(link.pid == 0x1013 && slot == 1, "Invalid lighting route");
    let data = link.request(0, 15, 0x80, 80, &[])?;
    let &[zone @ (5 | 10 | 11), _, 3, rows, cols] = super::region_records(&data)? else {
        bail!("No compatible lighting zones")
    };
    ensure!(
        matches!((rows, cols), (1, 32) | (32, 1)),
        "No compatible lighting zones"
    );
    let data = link.request(0, 15, 0x84, 3, &[slot, zone])?;
    ensure!(
        data.len() == 3 && data[..2] == [slot, zone],
        "Invalid brightness response"
    );
    Ok(Value::Brightness(data[2]))
}

pub(super) fn controls(
    pid: u16,
    model: u16,
    family: &str,
    variant: &str,
    interface: Option<i32>,
) -> Result<Vec<Control>> {
    let route = layout(pid).context("Unknown controller")?;
    let expected_family = if model == 0x1013 {
        "Arcade controller"
    } else {
        "Gamepad"
    };
    ensure!(
        route.model == model
            && route.variant == variant
            && interface == Some(route.interface)
            && family == expected_family,
        "Wrong controller route for {pid:04X}"
    );
    let mut controls = Vec::new();
    if route.has_battery() {
        controls.push(Control::Battery(0));
    }
    if pid == 0x1013 {
        controls.push(STRIP_BRIGHTNESS);
    }
    for field in route.fields() {
        controls.push(Control::Gamepad(Setting {
            field,
            slot: None,
            peer: None,
            alternate: None,
        }));
    }
    Ok(controls)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Polling,
    Motors,
    Enumeration,
    Deadzone(Side),
    PreventDouble,
    Clutch(Side),
    Actuation(Side),
    FourWay,
    LeftCircular,
    RightCircular,
    InstantSwitch,
    OpposingDirections,
    Sleep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    field: Field,
    slot: Option<u8>,
    peer: Option<Peer>,
    // The non-active trigger bank from this read. A mode switch can
    // restore it without silently resetting the user's actuation point.
    alternate: Option<Trigger>,
}

pub(super) fn firmware_supported(pid: u16) -> bool {
    layout(pid).is_some_and(Layout::firmware_endpoint)
}

// Both Sage transports inherit the controller's four-byte extended version
// GET. A receiver's own version must never be compared to a controller build.
pub(super) fn firmware(link: &mut Link) -> Result<[u8; 4]> {
    ensure!(
        firmware_supported(link.pid) && link.io.paired_receiver().is_none(),
        "Connect the controller directly by USB to read its firmware"
    );
    if link.pid == 0xa4c {
        wire::require_wired_v3_pro(link.io.as_mut())?;
    }
    let version: [u8; 4] = link
        .request(0, 0, 0x87, 4, &[])?
        .try_into()
        .ok()
        .context("Invalid controller firmware reply")?;
    ensure!(
        version != [0; 4] && version != [0xff; 4],
        "Missing controller firmware version"
    );
    Ok(version)
}

// The receiver remains present when its controller disconnects or changes.
// Use the same controller serial on its USB aliases, including 0A4C where
// cable and receiver share a PID. Keep only the fingerprint in slot links.
pub(super) type Peer = [u8; 16];

pub(super) fn peer(link: &mut Link) -> Result<Option<Peer>> {
    if !layout(link.pid).is_some_and(Layout::has_battery) {
        return Ok(None);
    }
    let bytes = link.request(0, 0, 0x82, 22, &[])?;
    let serial = bytes.split(|&b| b == 0).next().unwrap_or_default();
    ensure!(
        bytes.len() == 22
            && serial.iter().all(u8::is_ascii_graphic)
            && serial
                .iter()
                .any(|b| b.is_ascii_alphanumeric() && *b != b'0'),
        "Wake the controller and check its connection"
    );
    let hash = ring::digest::digest(&ring::digest::SHA256, serial);
    Ok(Some(hash.as_ref()[..16].try_into()?))
}

fn active_slot(link: &mut Link) -> Result<u8> {
    let ids = super::onboard::controller_slots(link)?;
    let slot = super::onboard::active(link)?;
    ensure!(ids.contains(&slot), "Active controller profile unavailable");
    Ok(slot)
}

// Multi-report edits may target an inactive preset. Keep the original active
// preset and controller identity for every step, including any recovery write.
#[derive(Clone, Copy)]
struct WriteGuard {
    slot: u8,
    active: u8,
    peer: Option<Peer>,
}
impl WriteGuard {
    fn check(self, link: &mut Link) -> Result<()> {
        let ids = super::onboard::controller_slots(link)?;
        ensure!(
            ids.contains(&self.slot)
                && ids.contains(&self.active)
                && super::onboard::active(link)? == self.active
                && peer(link)? == self.peer,
            "Controller or active profile changed. Read controls again"
        );
        Ok(())
    }
}

#[cfg(test)]
fn read_controls(product: &Product, link: &mut Link) -> Readings {
    read_controls_observed(product, link, &mut super::ReadFailure::default())
}

pub(super) fn read_controls_observed(
    product: &Product,
    link: &mut Link,
    failure: &mut super::ReadFailure,
) -> Readings {
    // Bind all profile controls to the same physical slot. The surrounding
    // session checks the active ID before and after this batch. Each reply
    // echoes its slot and changes recheck the selection before writing.
    let selection = super::onboard::spec(link.pid)
        .filter(|s| s.controller())
        .map(|_| active_slot(link).and_then(|id| Ok((id, peer(link)?))));
    product
        .controls
        .iter()
        .map(|&control| {
            let Control::Gamepad(mut s) = control else {
                return (
                    control,
                    control.read(link).map_err(|e| failure.message(control, &e)),
                );
            };
            if s.profile_supported()
                && let Some(selection) = &selection
            {
                match selection {
                    Ok((id, peer)) => {
                        s.slot = Some(*id);
                        s.peer = *peer;
                    }
                    Err(e) => return (control, Err(failure.message(control, e))),
                }
            }
            let reading = (|| -> Result<Value> {
                s.check_polling(link)?;
                let slot = s.slot.unwrap_or(1);
                let value = s.read_at(link, slot)?;
                if let (Field::Actuation(side), Value::Trigger(active)) = (s.field, value) {
                    let selector = triggers::Selector { slot, side };
                    s.alternate = Some(
                        selector
                            .bank(link, !active.digital())
                            .context("Cannot read the other trigger mode")?,
                    );
                }
                Ok(value)
            })();
            (
                Control::Gamepad(s),
                reading.map_err(|e| failure.message(Control::Gamepad(s), &e)),
            )
        })
        .collect()
}

pub(super) fn battery(link: &mut Link) -> Result<Value> {
    ensure!(
        layout(link.pid).is_some_and(Layout::has_battery),
        "Controller has no battery"
    );
    let charging = match link.request(0, 7, 0x84, 2, &[0]).as_deref() {
        Ok([0, 0 | 6]) => super::Charge::Known(false),
        Ok([0, 1 | 4 | 5]) => super::Charge::Known(true),
        _ => super::Charge::Unavailable,
    };
    let [0, raw] = link.request(0, 7, 0x80, 2, &[0])?[..] else {
        bail!("Invalid controller battery response")
    };
    Ok(Value::Battery((u16::from(raw) * 100 / 255) as u8, charging))
}

impl Setting {
    pub(super) fn same_field(self, other: Self) -> bool {
        self.field == other.field
    }

    /// A switch between analog and digital swaps the trigger banks. The
    /// old active setting must now be the alternate on the same side, slot
    /// and controller. Never accept two readings for the same side.
    pub(super) fn trigger_readback(
        mut self,
        previous: Trigger,
        rows: &Readings,
    ) -> Option<(Control, Value)> {
        let Field::Actuation(_) = self.field else {
            return None;
        };
        let mut candidates = rows.iter().filter(
            |(control, _)| matches!(control, Control::Gamepad(fresh) if self.same_field(*fresh)),
        );
        let (control, Ok(Value::Trigger(actual))) = candidates.next()? else {
            return None;
        };
        if candidates.next().is_some() || !actual.valid() {
            return None;
        }
        if previous.digital() != actual.digital() {
            self.alternate = Some(previous);
        }
        (*control == Control::Gamepad(self)).then_some((*control, Value::Trigger(*actual)))
    }

    pub fn switches_usb(self) -> bool {
        self.field == Field::Enumeration
    }
    pub fn alternate(self) -> Option<Trigger> {
        self.alternate.filter(|t| t.valid())
    }

    pub(super) fn tab(self) -> &'static str {
        match self.field {
            Field::LeftCircular
            | Field::RightCircular
            | Field::Deadzone(_)
            | Field::PreventDouble
            | Field::Clutch(_) => "Thumbsticks",
            Field::Actuation(_) => "Triggers",
            Field::Sleep => "Power",
            _ => "Customize",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self.field {
            Field::Polling => "Polling",
            Field::Enumeration => "Controller Modes",
            Field::Motors => "Haptic Intensity",
            Field::FourWay => "4-way D-pad (ignore diagonals)",
            Field::LeftCircular => "Circular mode on left thumbstick",
            Field::Deadzone(Side::Left) => "Left thumbstick deadzone",
            Field::Deadzone(Side::Right) => "Right thumbstick deadzone",
            Field::Clutch(Side::Left) => "Left thumbstick sensitivity clutch",
            Field::Clutch(Side::Right) => "Right thumbstick sensitivity clutch",
            Field::Actuation(Side::Left) => "Left trigger",
            Field::Actuation(Side::Right) => "Right trigger",
            Field::PreventDouble => "Prevent double deadzones",
            Field::RightCircular => "Circular mode on right thumbstick",
            Field::InstantSwitch => "Instant mode switching",
            Field::OpposingDirections => "SOCD Settings",
            Field::Sleep => "Sleep after inactivity",
        }
    }

    pub(super) fn is_polling(self) -> bool {
        self.field == Field::Polling
    }

    pub fn group(self) -> &'static str {
        match self.field {
            Field::Polling => "Polling Rate",
            Field::Enumeration => "Controller Modes",
            Field::Motors => "Haptic Intensity",
            Field::FourWay => "D-pad Directions",
            Field::Deadzone(_) => "Deadzone",
            Field::Clutch(_) => "Sensitivity Clutch",
            Field::Actuation(Side::Left) => "Left Trigger Mode",
            Field::Actuation(Side::Right) => "Right Trigger Mode",
            Field::PreventDouble => "Prevent Double Deadzones",
            Field::LeftCircular | Field::RightCircular => "Circularity Mode",
            Field::InstantSwitch => "Mode Switcher",
            Field::OpposingDirections => "SOCD Settings",
            Field::Sleep => "Wireless Power Saving",
        }
    }

    pub fn side_label(self) -> Option<&'static str> {
        match self.field {
            Field::Deadzone(s) | Field::Clutch(s) => Some(s.label()),
            _ => None,
        }
    }
    pub fn matches_panel(self, group: &str, label: &str) -> bool {
        if self.group() != group {
            return false;
        }
        label
            == match self.field {
                Field::Polling => "Polling Rate",
                Field::Enumeration => "Mode",
                Field::Motors => return matches!(label, "Enabled" | "Haptic Intensity"),
                Field::Actuation(_) => {
                    return matches!(
                        label,
                        "Mode" | "Range Start" | "Range End" | "Actuation Point" | "Rapid Trigger"
                    );
                }
                Field::FourWay => "Directions",
                Field::OpposingDirections => "SOCD Settings",
                Field::Deadzone(s) | Field::Clutch(s) => s.label(),
                Field::PreventDouble => "Enabled",
                Field::LeftCircular | Field::RightCircular | Field::InstantSwitch => "Mode",
                Field::Sleep => "Timeout",
            }
    }

    pub(super) fn starting_value_for(self, pid: u16) -> Value {
        if self.field == Field::Polling && matches!(pid, 0x1027 | 0x1032) {
            return Value::Polling(500);
        }
        self.starting_value()
    }

    pub fn starting_value(self) -> Value {
        match self.field {
            Field::Polling => Value::Polling(1000),
            Field::Motors => Value::Motors([0; 4]),
            Field::Enumeration => Value::UsbMode(UsbMode::XInput),
            Field::OpposingDirections => Value::Socd(Socd::Neutral),
            Field::Deadzone(_) => Value::Deadzone(7),
            Field::Clutch(_) => Value::Clutch(50),
            Field::Actuation(_) => Value::Trigger(Trigger::Analog { start: 0, end: 100 }),
            Field::Sleep => Value::Sleep(TIMEOUTS[0]),
            _ => Value::Toggle(false),
        }
    }

    pub(super) fn rates_for(self, pid: u16) -> &'static [u16] {
        if self.field != Field::Polling {
            return &[];
        }
        match pid {
            0xa45 | 0xa4c | 0x1013 => &[250, 1000],
            0xa57 | 0xa59 | 0xa5a => &[250, 1000, 2000, 4000, 8000],
            0xa74 | 0xa75 | 0xa78 | 0xa79 | 0xa7c | 0xa7d => &[250, 500, 1000, 2000, 4000, 8000],
            0x1025 | 0x1030 => &[250, 500, 1000, 2000],
            0x1027 | 0x1032 => &[250, 500],
            _ => &[],
        }
    }

    fn check_route(self, link: &mut Link) -> Result<u8> {
        let route = layout(link.pid).context("Unknown controller route")?;
        ensure!(
            route.fields().any(|field| field == self.field),
            "Unavailable controller setting"
        );
        self.check_polling(link)?;
        if self.profile_supported() && route.model != 0x1013 {
            let slot = self.slot.context("Read the controller profile first")?;
            ensure!(
                slot == active_slot(link)? && self.peer == peer(link)?,
                "Controller or active profile changed. Read controls again"
            );
            Ok(slot)
        } else {
            // Kitsune, USB enumeration and sleep have no profile selector.
            ensure!(
                self.slot.is_none() && self.peer.is_none(),
                "Unexpected controller profile"
            );
            Ok(1)
        }
    }

    fn check_polling(self, link: &mut Link) -> Result<()> {
        if link.pid == 0xa4c && self.field == Field::Polling {
            wire::require_wired_v3_pro(link.io.as_mut())?;
        }
        Ok(())
    }

    // 00:0e is the original 1 kHz profile command. 00:40 uses an
    // 8 kHz divisor even on Kitsune, where the UI tops out at 1 kHz.
    fn polling(pid: u16) -> (u8, u16) {
        match pid {
            0xa45 | 0xa4c => (0x0e, 1000),
            _ => (0x40, 8000),
        }
    }

    // Class 0C setters and getters share a selector. The two stick
    // commands are independent so one confirmation affects one stick.
    fn switch(self, slot: u8) -> Result<(u8, Vec<u8>)> {
        Ok(match self.field {
            Field::FourWay => (0x17, vec![slot]),
            Field::LeftCircular => (0x12, vec![slot, 1]),
            Field::RightCircular => (0x12, vec![slot, 2]),
            Field::InstantSwitch => (0x1c, vec![slot]),
            _ => bail!("Expected a controller switch"),
        })
    }

    pub(super) fn read(self, link: &mut Link) -> Result<Value> {
        let slot = self.check_route(link)?;
        self.read_at(link, slot)
    }

    pub(super) fn profile_supported(self) -> bool {
        matches!(
            self.field,
            Field::Polling
                | Field::Motors
                | Field::FourWay
                | Field::LeftCircular
                | Field::RightCircular
                | Field::OpposingDirections
                | Field::Deadzone(_)
                | Field::PreventDouble
                | Field::Clutch(_)
                | Field::Actuation(_)
        )
    }

    // Profile storage can target an inactive, allocated controller slot.
    // Interactive controls still require the slot bound during discovery.
    pub(super) fn for_profile(self, peer: Option<Peer>) -> Self {
        Self { peer, ..self }
    }

    fn check_profile(self, link: &mut Link, slot: u8) -> Result<()> {
        ensure!(
            self.profile_supported()
                && layout(link.pid).is_some_and(|r| r.fields().any(|field| field == self.field)),
            "Unavailable controller profile setting"
        );
        self.check_polling(link)?;
        ensure!(
            super::onboard::controller_slots(link)?.contains(&slot),
            "Unknown controller profile"
        );
        ensure!(
            self.peer == peer(link)?,
            "Controller changed. Review the profile again"
        );
        Ok(())
    }

    pub(super) fn read_slot(self, link: &mut Link, slot: u8) -> Result<Value> {
        self.check_profile(link, slot)?;
        self.read_at(link, slot)
    }

    fn read_at(self, link: &mut Link, slot: u8) -> Result<Value> {
        match self.field {
            Field::Polling => {
                let (op, base) = Self::polling(link.pid);
                let [id, code] = link.request(0, 0, op | 0x80, 2, &[slot])?[..] else {
                    bail!("Invalid controller polling response")
                };
                ensure!(
                    id == slot && code.is_power_of_two(),
                    "Invalid controller divisor"
                );
                let rate = base / u16::from(code);
                ensure!(
                    self.rates_for(link.pid).contains(&rate),
                    "Unsupported controller polling rate"
                );
                Ok(Value::Polling(rate))
            }
            Field::Enumeration => {
                let [code] = link.request(0, 0, 0xd3, 1, &[])?[..] else {
                    bail!("Invalid controller mode reply")
                };
                Ok(Value::UsbMode(
                    *UsbMode::MODES
                        .iter()
                        .find(|&&m| m as u8 == code)
                        .context("Unknown controller mode")?,
                ))
            }
            Field::Motors => Ok(Value::Motors(motors::read(link, slot)?)),
            Field::Deadzone(side) => sticks::deadzone(link, slot, side),
            Field::Clutch(side) => sticks::clutch(link, slot, side),
            Field::Actuation(side) => triggers::Selector { slot, side }
                .read(link)
                .map(Value::Trigger),
            Field::PreventDouble => sticks::prevent(link, slot),
            Field::OpposingDirections => {
                let data = link.request(0, 12, 0x9b, 2, &[slot])?;
                let [id, code] = data[..] else {
                    bail!("Invalid SOCD response")
                };
                ensure!(id == slot, "Controller profile changed");
                socd_options(link.pid)
                    .iter()
                    .copied()
                    .find(|v| *v as u8 == code)
                    .map(Value::Socd)
                    .context("Unrecognized SOCD setting")
            }
            Field::Sleep => {
                let bytes = link.request(0, 7, 0x83, 2, &[])?.as_slice().try_into()?;
                // Sage overrides the generic big-endian timer. SagePC
                // inherits the standard command unchanged.
                let seconds = if link.pid == 0xa4c {
                    u16::from_le_bytes(bytes)
                } else {
                    u16::from_be_bytes(bytes)
                };
                ensure!(
                    TIMEOUTS.contains(&seconds),
                    "Unknown controller sleep timer"
                );
                Ok(Value::Sleep(seconds))
            }
            _ => {
                let (op, selector) = self.switch(slot)?;
                let data = link.request(0, 12, op | 0x80, selector.len() as u8 + 1, &selector)?;
                match data.strip_prefix(selector.as_slice()) {
                    Some(&[state @ 0..=1]) => Ok(Value::Toggle(state == 1)),
                    _ => bail!("Invalid controller switch response"),
                }
            }
        }
    }

    pub(super) fn enumerate(self, link: &mut Link, old: Value, mode: UsbMode) -> Result<()> {
        ensure!(
            self.switches_usb() && self.read(link)? == old && old != Value::UsbMode(mode),
            "Controller mode changed. Read it again"
        );
        // Changing enumeration drops this handle. The next inspection must
        // discover the attachment again, even if the PID remains unchanged.
        link.request(0,0,0x53,1,&[mode as u8])
            .context("The controller may be restarting. Check its mode after it reconnects before trying again")?;
        Ok(())
    }

    pub(super) fn write(self, link: &mut Link, value: Value) -> Result<()> {
        let slot = self.check_route(link)?;
        self.write_at(link, slot, value, slot)
    }

    pub(super) fn write_slot(self, link: &mut Link, slot: u8, value: Value) -> Result<()> {
        let active = super::onboard::active(link)?;
        self.check_profile(link, slot)?;
        self.write_at(link, slot, value, active)
    }

    fn write_at(self, link: &mut Link, slot: u8, value: Value, active: u8) -> Result<()> {
        let guard = WriteGuard {
            slot,
            active,
            peer: self.peer,
        };
        match (self.field, value) {
            (Field::Actuation(side), Value::Trigger(value)) => {
                return triggers::Selector { slot, side }.write(link, value, self.alternate, guard);
            }
            (Field::Motors, Value::Motors(v)) => {
                return motors::write_profile(link, slot, v, guard);
            }
            (Field::Deadzone(side), Value::Deadzone(v)) => {
                return sticks::set_deadzone(link, slot, side, v, guard);
            }
            (Field::Clutch(side), Value::Clutch(v)) if CLUTCH.contains(&v) => {
                link.request(0, 12, 2, 3, &[slot, side as u8, v])?;
                return Ok(());
            }
            (Field::PreventDouble, Value::Toggle(v)) => {
                return sticks::set_prevent(link, slot, v, guard);
            }
            _ => {}
        }
        match value {
            Value::Polling(hz) if self.rates_for(link.pid).contains(&hz) => {
                let (op, base) = Self::polling(link.pid);
                link.request(0, 0, op, 2, &[slot, (base / hz) as u8])?;
            }
            Value::Sleep(seconds) if self.field == Field::Sleep && TIMEOUTS.contains(&seconds) => {
                let bytes = if link.pid == 0xa4c {
                    seconds.to_le_bytes()
                } else {
                    seconds.to_be_bytes()
                };
                link.request(0, 7, 3, 2, &bytes)?;
            }
            Value::Socd(mode)
                if self.field == Field::OpposingDirections
                    && socd_options(link.pid).contains(&mode) =>
            {
                link.request(0, 12, 0x1b, 2, &[slot, mode as u8])?;
            }
            Value::Toggle(enabled) => {
                let (op, mut data) = self.switch(slot)?;
                data.push(u8::from(enabled));
                link.request(0, 12, op, data.len() as u8, &data)?;
            }
            _ => bail!("Unsupported controller setting"),
        }
        Ok(())
    }
}
