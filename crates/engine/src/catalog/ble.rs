//! Paired-device GATT support. The explicit scan opens only the
//! services selected by the accessory and input device manifests. A
//! generic service UUID or a friendly name never authorizes a write.
use super::units::{self, Unit};
use super::{Change, Control, Product, Readings, Value};
use anyhow::{Context, Result, bail, ensure};
use std::rc::Rc;
#[cfg(unix)]
mod paired;
#[cfg_attr(windows, path = "ble/winrt.rs")]
#[cfg_attr(target_os = "macos", path = "ble/core_bluetooth.rs")]
#[cfg_attr(target_os = "linux", path = "ble/bluez.rs")]
mod transport;
#[cfg(unix)]
pub use paired::scan_for;
#[cfg(unix)]
use paired::{current, shared};
use transport::Connection;
#[cfg(target_os = "linux")]
pub(crate) use transport::InputPeer;
#[cfg(windows)]
pub use transport::scan_for;
#[cfg(windows)]
use transport::{current, shared};
pub(crate) fn known_units() -> Result<Vec<Unit>> {
    #[cfg(windows)]
    let mut known = transport::known_units();
    #[cfg(unix)]
    let mut known = paired::known_units()?;
    known.retain(|&u| units::accepts(u.pid, || Some(u)));
    Ok(known)
}
pub fn connected() -> Vec<u16> {
    known_units()
        .unwrap_or_default()
        .into_iter()
        .map(|u| u.pid)
        .collect()
}
fn unique<'a>(pid: u16, candidates: impl Iterator<Item = &'a Unit>) -> Result<Unit> {
    let mut selected = candidates
        .copied()
        .filter(|&u| u.pid == pid && units::accepts(pid, || Some(u)));
    let first = selected
        .next()
        .context("Scan paired Bluetooth devices first")?;
    ensure!(
        selected.next().is_none(),
        "Choose a specific Bluetooth device from the dashboard"
    );
    Ok(first)
}

mod accessory;
mod deadline;
mod dpi;
pub mod equalizer;
pub mod headset_lighting;
mod inventory;
pub use inventory::BatteryPoll;
#[cfg(any(windows, target_os = "macos"))]
mod lifetime;
#[cfg(any(windows, target_os = "macos"))]
use lifetime::Lifetime;
mod mouse;
mod numbered;
mod protocol30;
use protocol30::Protocol;
pub(super) mod lighting;
pub mod pod;
mod rz40;
mod service;

type Shared = (Rc<Connection>, service::Reservation);

/// Each successful write consumes its editor. Keep the first subscription
/// and its reservation until the last readback, even without a slot number.
#[derive(Default)]
pub(super) struct RestoreConnection(Option<Shared>);

impl RestoreConnection {
    pub(super) fn hold(&mut self, editor: &super::Session, unit: Unit) -> Result<()> {
        let Some(super::SpecialSession::Bluetooth(panel)) = &editor.1 else {
            anyhow::bail!("Read Bluetooth controls again");
        };
        let io = &panel.connection;
        ensure!(
            panel.pid == unit.pid && io.stream().unit.get() == Some(unit),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        current(io)?;
        hold_subscription(&mut self.0, io, || panel.service.enter())
    }
}

fn hold_subscription<T, R>(
    held: &mut Option<(Rc<T>, R)>,
    io: &Rc<T>,
    reserve: impl FnOnce() -> Result<R>,
) -> Result<()> {
    if let Some((first, _)) = held {
        ensure!(
            Rc::ptr_eq(first, io),
            "Bluetooth connection changed. Stop playback and scan again."
        );
    } else {
        *held = Some((Rc::clone(io), reserve()?));
    }
    Ok(())
}

pub(super) const KITTY_V3: u16 = 0x05aa;
pub const PRO_TYPE: u16 = lighting::WHITE;

trait Channel {
    fn stream(&self) -> &Stream;
    fn transmit(&self, data: &[u8]) -> Result<()>;
    fn next_packet(&self) -> Result<Vec<u8>>;

    // A numbered worker can take over a model during an operation. Do
    // not send another fragment or accept a result across that handoff.
    fn send(&self, data: &[u8]) -> Result<()> {
        self.stream().on_route(|| self.transmit(data))
    }

    fn receive(&self) -> Result<Vec<u8>> {
        self.stream().on_route(|| self.next_packet())
    }
}

// A timed-out headset reply can match a later command. For Rz30 a
// continuation has no header at all, and an interrupted SET can leave
// the peripheral waiting for the rest of its payload. Keep that stream
// out of use until the whole exchange has been accounted for. The Pod
// and rz40 instead use self-contained, sequence-checked packets, allowing
// the Pod to read its current mode even after a missing acknowledgement.
#[derive(Default)]
struct Stream {
    pending: std::cell::Cell<bool>,
    unit: std::cell::Cell<Option<Unit>>,
}

impl Stream {
    fn bind(&self, unit: Unit) -> Result<()> {
        ensure!(
            unit.bluetooth && self.unit.get().is_none_or(|old| old == unit),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        self.unit.set(Some(unit));
        self.check_route()
    }

    fn check_route(&self) -> Result<()> {
        ensure!(
            self.unit
                .get()
                .is_none_or(|unit| units::accepts(unit.pid, || Some(unit))),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        Ok(())
    }

    fn on_route<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.check_route()?;
        let result = f()?;
        self.check_route()?;
        Ok(result)
    }

    fn ready(&self) -> Result<()> {
        ensure!(
            !self.pending.get(),
            "Bluetooth notification stream interrupted. Scan again."
        );
        Ok(())
    }

    fn request<T>(&self, transfer: impl FnOnce() -> Result<T>) -> Result<T> {
        self.ready()?;
        let _limit = deadline::exchange();
        deadline::check()?;
        self.pending.set(true);
        let result = transfer()?;
        deadline::check()?;
        self.pending.set(false);
        Ok(result)
    }

    fn rejected(&self) {
        self.pending.set(false);
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Kitty,
    Pod,
    Rz30,
}
impl Family {
    fn ids(self) -> [u128; 3] {
        let audio = 0x416d0000_2d52_617a_6572_424c4501f40a;
        match self {
            Self::Rz30 => [
                0x52401523_f97c_7f90_0e7f_6c6f4e36db1c,
                0x52401524_f97c_7f90_0e7f_6c6f4e36db1c,
                0x52401525_f97c_7f90_0e7f_6c6f4e36db1c,
            ],
            _ => [
                if self == Self::Kitty {
                    0x416d656c_2d52_617a_6572_424c4501f40a
                } else {
                    0x0000fd65_0000_1000_8000_00805f9b34fb
                },
                audio,
                audio + (1u128 << 96),
            ],
        }
    }
    fn command(self, request: bool, command: bool) -> Result<bool> {
        ensure!(
            request || command,
            "Bluetooth command characteristic is read-only"
        );
        Ok(command && (self == Self::Kitty || !request))
    }
    fn of(pid: u16) -> Option<Self> {
        match pid {
            0x309 | 0x530 | 0x534 | 0x562 | 0x57e | 0x57f => Some(Self::Kitty),
            0x566 => Some(Self::Pod),
            0xf36 | KITTY_V3 | lighting::STRIPS => Some(Self::Rz30),
            _ if input_battery(pid) || supports_profiles(pid) => Some(Self::Rz30),
            _ => None,
        }
    }
}
pub(crate) fn known(pid: u16) -> bool {
    Family::of(pid).is_some()
}

// Rescanning a service with an open editor must not subscribe a second
// time. A matching host path alone cannot vouch for the old connection.
fn verify_rescan(
    pid: u16,
    family: Family,
    subscribed: bool,
    identity: impl FnOnce() -> Result<u16>,
) -> Result<()> {
    ensure!(subscribed, "Bluetooth notifications unavailable");
    ensure!(
        Family::of(pid) == Some(family) && identity()? == pid,
        "Bluetooth product changed"
    );
    Ok(())
}

impl Connection {
    fn recheck(&self, family: Family) -> Result<()> {
        self.stream().ready()?;
        verify_rescan(self.pid, family, self.subscribed()?, || {
            if family == Family::Kitty {
                kitty_id(self)
            } else {
                self.product(family)
            }
        })
    }
}

// BLE product IDs use a separate service and command set. A USB model
// with onboard memory does not imply support over Bluetooth.
fn profile_capacity(pid: u16) -> Option<u8> {
    let p = super::PRODUCTS.get(&pid)?;
    let spec = super::onboard::MODELS.get(&p.model)?;
    let supported = match p.family {
        "Mouse" => spec.feature("bleObm"),
        // Some keyboards can activate an existing slot over Bluetooth
        // even though the full memory editor requires USB.
        "Keyboard" => spec.feature("bleSwitchOnly"),
        _ => false,
    };
    (p.variant == "BLE" && supported && (1..=8).contains(&spec.slots)).then_some(spec.slots)
}

pub(crate) fn supports_profiles(pid: u16) -> bool {
    profile_capacity(pid).is_some()
}

fn razer_vendor(source: u8, vendor: u16, pid: u16) -> bool {
    matches!(
        (source, vendor, pid),
        (2, 0x1532, _) | (1, 0x068e, _)
        // These two captures report the Bluetooth company ID with USB source.
        | (2, 0x068e, 0x00e9 | 0x00ec)
    )
}

fn parse_pnp(b: &[u8], family: Family) -> Result<u16> {
    let &[source, vl, vh, lo, hi, _, _] = b else {
        bail!("Invalid PnP ID")
    };
    let pid = u16::from_le_bytes([lo, hi]);
    ensure!(
        razer_vendor(source, u16::from_le_bytes([vl, vh]), pid),
        "Expected a Razer PnP ID"
    );
    ensure!(
        Family::of(pid) == Some(family),
        "Incorrect Bluetooth product"
    );
    Ok(pid)
}

// rzAWBLENotifyParser reserves type 2 for unsolicited events (e.g. battery
// changes). They share the reply characteristic and can arrive while idle.
fn is_headset_event(family: Family, data: &[u8]) -> bool {
    family == Family::Kitty
        && matches!(data, [_, 2, len, payload @ ..] if *len != 0 && usize::from(*len) == payload.len())
}

const KITTY_SET_BRIGHTNESS: u8 = 193;

fn kitty(io: &dyn Channel, cmd: u8, arg: Option<u8>, len: usize) -> Result<Vec<u8>> {
    kitty_packet(io, cmd, arg.as_slice(), len)
}

fn kitty_packet(io: &dyn Channel, cmd: u8, payload: &[u8], len: usize) -> Result<Vec<u8>> {
    if matches!(cmd, KITTY_SET_BRIGHTNESS | headset_lighting::SET_MODE) {
        crate::catalog::scenes::require_management()?;
    }
    ensure!(
        payload.len() <= 10 && len <= 10,
        "Invalid Bluetooth response length"
    );
    let mut data = [0; 13];
    data[0] = cmd;
    data[2] = payload.len() as u8;
    data[3..3 + payload.len()].copy_from_slice(payload);
    io.stream().request(|| {
        io.send(&data[..3 + payload.len()])?;
        let reply = io.receive()?;
        ensure!(
            reply.len() == 3 + len && reply.starts_with(&[cmd, 1, len as u8]),
            "Unexpected Bluetooth headset response"
        );
        Ok(reply[3..].to_vec())
    })
}
fn kitty_id(io: &dyn Channel) -> Result<u16> {
    // AudioAWKittyBLE names the two product-ID bytes type and model.
    let pid = u16::from_be_bytes(kitty(io, 3, None, 2)?.try_into().unwrap());
    ensure!(
        Family::of(pid) == Some(Family::Kitty),
        "Unknown Bluetooth headset"
    );
    Ok(pid)
}
// AudioAWKittyBLE overrides AudioAWBase's minute-based timer commands.
// The wire value is an index, including zero for disabled.
const KITTY_TIMER: [u8; 6] = [0, 5, 15, 30, 45, 60];
fn set_kitty_timer(io: &dyn Channel, minutes: u8) -> Result<()> {
    let index = KITTY_TIMER
        .iter()
        .position(|&m| m == minutes)
        .context("Unsupported sleep timer")?;
    ensure!(
        kitty(io, 167, Some(index as u8), 1)? == [0],
        "Sleep timer rejected"
    );
    Ok(())
}
#[cfg(target_os = "linux")]
pub fn wayland_input(pid: u16) -> bool {
    input_battery(pid) && super::PRODUCTS[&pid].bluetooth
}

#[cfg(any(target_os = "linux", test))]
fn address_bytes(id: &str) -> Option<[u8; 6]> {
    let mut parts = id.split(':');
    let mut bytes = [0u8; 6];
    for byte in &mut bytes {
        let p = parts
            .next()
            .filter(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))?;
        *byte = u8::from_str_radix(p, 16).ok()?;
    }
    (parts.next().is_none() && bytes != [0; 6] && bytes != [255; 6]).then_some(bytes)
}

fn input_battery(pid: u16) -> bool {
    super::PRODUCTS.get(&pid).is_some_and(|p| {
        p.variant == "BLE"
            && matches!(p.family, "Mouse" | "Keyboard")
            && p.controls.contains(&Control::BluetoothBattery)
    })
}

fn power(io: &dyn Channel, pid: u16) -> Result<super::Battery> {
    match pid {
        KITTY_V3 => rz40::battery(io),
        _ if input_battery(pid) => accessory::input_battery(io, pid),
        _ => bail!("Unsupported Bluetooth control"),
    }
}

pub(super) fn battery(pid: u16) -> Result<super::Battery> {
    let _limit = deadline::operation();
    let (io, _access) = shared(pid)?;
    power(io.as_ref(), pid)
}

pub(super) fn kitty_v3_firmware() -> Result<[u8; 4]> {
    let _limit = deadline::operation();
    let (io, _access) = shared(KITTY_V3)?;
    rz40::firmware(io.as_ref())
}

fn read(io: &dyn Channel, pid: u16, c: Control) -> Result<Value> {
    if c == Control::BluetoothBattery {
        let (level, charge) = power(io, pid)?;
        return Ok(Value::Battery(level, charge));
    }
    if matches!(
        c,
        Control::BluetoothMouseSleep | Control::BluetoothThreshold
    ) {
        return mouse::read(Protocol { io, pid }, c);
    }
    if Family::of(pid) != Some(Family::Kitty) {
        return accessory::read(io, pid);
    }
    Ok(match c {
        Control::BluetoothSleep => {
            let index = kitty(io, 39, None, 1)?[0];
            let &minutes = KITTY_TIMER
                .get(usize::from(index))
                .context("Invalid sleep timer")?;
            Value::PowerMinutes(minutes)
        }
        Control::BluetoothLight => {
            let raw = kitty(io, 65, None, 1)?[0];
            // Kitty V2 editions 134 and 137 scale the UI to 60% of
            // the firmware range. Keep the exact byte for conflict checks.
            if pid == 0x562 && matches!(kitty(io, 4, None, 1)?[0], 134 | 137) {
                ensure!(raw <= 153, "Headset brightness outside the edition range");
                Value::LimitedBrightness(raw)
            } else {
                Value::Brightness(raw)
            }
        }
        _ => bail!("Unsupported Bluetooth control"),
    })
}

pub(super) struct Session {
    pub(super) pid: u16,
    connection: Rc<Connection>,
    service: service::Service,
    headset_review: Option<std::sync::Weak<()>>,
    initial: Vec<(Control, Value)>,
    lighting: Option<lighting::Capabilities>,
    dpi: Option<dpi::Table>,
}
pub fn profiles(pid: u16) -> Result<(u8, u8, Vec<u8>)> {
    let _limit = deadline::operation();
    let capacity = profile_capacity(pid).context("No Bluetooth profile support")?;
    let (io, _access) = shared(pid)?;
    accessory::profiles(
        Protocol {
            io: io.as_ref(),
            pid,
        },
        capacity,
    )
}

/// Keep the verified subscription alive across inspection, activation and
/// readback. Each operation still resolves the current device via shared().
pub fn profile_connection(pid: u16) -> Result<impl Drop> {
    ensure!(supports_profiles(pid), "No Bluetooth profile support");
    Ok(shared(pid)?.0)
}

pub(crate) fn activate_profile(
    pid: u16,
    slot: u8,
    validate: impl FnOnce(u8, u8, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let _limit = deadline::operation();
    let capacity = profile_capacity(pid).context("No Bluetooth profile support")?;
    ensure!(
        capacity > 1 && (1..=capacity).contains(&slot),
        "Invalid Bluetooth profile slot"
    );
    let (io, _access) = shared(pid)?;
    io.stream().ready()?;
    ensure!(io.subscribed()?, "Bluetooth notifications unavailable");
    ensure!(
        io.product(Family::Rz30)? == pid,
        "Bluetooth product changed"
    );
    accessory::activate_profile(
        Protocol {
            io: io.as_ref(),
            pid,
        },
        capacity,
        slot,
        validate,
    )
}

fn read_controls(
    p: &Product,
    io: &dyn Channel,
) -> (Option<lighting::Capabilities>, Option<dpi::Table>, Readings) {
    let mut capabilities = None;
    let mut table = None;
    let mut eq = None;
    let mut readings = Vec::with_capacity(p.controls.len());
    for &template in &p.controls {
        let mut c = template;
        let result = if let Control::BluetoothEffect { zone, .. } = c {
            let light =
                match capabilities.get_or_insert_with(|| lighting::Capabilities::read(io, p.pid)) {
                    Ok(light) => light,
                    Err(e) => {
                        readings.push((c, Err(format!("{e:#}"))));
                        continue;
                    }
                };
            // An unpopulated controller port has no effect to read. A failed
            // query on an advertised port still needs to be visible.
            let Ok(actual) = light.control(zone) else {
                continue;
            };
            c = actual;
            light.current(io, zone)
        } else if let Control::BluetoothEq(side) = c {
            match eq.get_or_insert_with(|| equalizer::read(io, p.pid)) {
                Ok(curve) => Ok(Value::BluetoothEq(curve.for_side(side))),
                Err(e) => {
                    readings.push((c, Err(format!("{e:#}"))));
                    continue;
                }
            }
        } else if matches!(c, Control::BluetoothStages { .. }) {
            dpi::Table::read(Protocol { io, pid: p.pid }).map(|t| {
                c = t.control;
                let value = t.value;
                table = Some(t);
                value
            })
        } else {
            read(io, p.pid, c)
        };
        readings.push((c, result.map_err(|e| format!("{e:#}"))));
    }
    (capabilities.and_then(Result::ok), table, readings)
}

pub(super) fn open(p: &Product) -> Result<(Session, Readings)> {
    let _limit = deadline::operation();
    let (connection, access) = shared(p.pid)?;
    let (lighting, dpi, readings) = read_controls(p, connection.as_ref());
    let initial = readings
        .iter()
        .filter_map(|(c, result)| Some((*c, *result.as_ref().ok()?)))
        .collect();
    Ok((
        Session {
            pid: p.pid,
            connection,
            service: access.service,
            headset_review: None,
            initial,
            lighting,
            dpi,
        },
        readings,
    ))
}
impl Session {
    pub(super) fn profile_directory(&self) -> Result<(u8, u8, Vec<u8>)> {
        let _limit = deadline::operation();
        let _access = self.service.enter()?;
        let capacity = profile_capacity(self.pid).context("No Bluetooth profile support")?;
        current(&self.connection)?;
        self.connection.recheck(Family::Rz30)?;
        let directory = accessory::profiles(
            Protocol {
                io: self.connection.as_ref(),
                pid: self.pid,
            },
            capacity,
        )?;
        current(&self.connection)?;
        Ok(directory)
    }

    pub(super) fn apply(
        self,
        c: Change,
        evidence: &mut Option<super::WriteEvidence>,
        slot: Option<u8>,
    ) -> Result<()> {
        let _limit = deadline::operation();
        if matches!(c.control, Control::BluetoothEq(_)) {
            *evidence = Some(super::WriteEvidence::NotSent);
        }
        ensure!(
            self.pid == c.pid
                && !c.control.read_only()
                && c.next != c.previous
                && self.initial.contains(&(c.control, c.previous)),
            "Read Bluetooth controls again"
        );
        let _access = self.service.enter()?;
        let io = self.connection.as_ref();
        current(&self.connection)?;
        io.stream().ready()?;
        ensure!(io.subscribed()?, "Bluetooth notifications unavailable");
        if matches!(c.control, Control::BluetoothEq(_)) {
            return equalizer::apply(io, c, evidence, || current(&self.connection));
        }
        let family = Family::of(c.pid).context("Unknown Bluetooth model")?;
        let pid = if family == Family::Kitty {
            kitty_id(io)?
        } else {
            io.product(family)?
        };
        ensure!(pid == c.pid, "Bluetooth device or value changed");
        if matches!(
            c.control,
            Control::BluetoothMouseSleep | Control::BluetoothThreshold
        ) {
            return mouse::apply(Protocol { io, pid }, c, slot);
        }
        if matches!(c.control, Control::BluetoothStages { .. }) {
            return self
                .dpi
                .context("Read Bluetooth controls again")?
                .apply(Protocol { io, pid }, c);
        }
        if matches!(c.control, Control::BluetoothEffect { .. }) {
            return self
                .lighting
                .context("Read Bluetooth controls again")?
                .apply(io, c, slot);
        }
        ensure!(
            read(io, pid, c.control)? == c.previous,
            "Bluetooth device or value changed"
        );
        match (family, c.control, c.next) {
            (Family::Kitty, Control::BluetoothSleep, Value::PowerMinutes(n)) => {
                set_kitty_timer(io, n)?
            }
            (
                Family::Kitty,
                Control::BluetoothLight,
                Value::Brightness(v) | Value::LimitedBrightness(v),
            ) => {
                ensure!(
                    matches!(
                        (c.previous, c.next),
                        (Value::Brightness(_), Value::Brightness(_))
                            | (
                                Value::LimitedBrightness(_),
                                Value::LimitedBrightness(0..=153)
                            )
                    ),
                    "Wrong headset brightness scale"
                );
                ensure!(
                    kitty(io, KITTY_SET_BRIGHTNESS, Some(v), 1)? == [0],
                    "Brightness rejected"
                );
            }
            (Family::Rz30, Control::BluetoothLight, Value::Brightness(_)) => {
                accessory::write(io, pid, c.next)?
            }
            _ => bail!("Invalid Bluetooth setting"),
        }
        ensure!(
            read(io, pid, c.control)? == c.next,
            "Bluetooth change was not confirmed"
        );
        Ok(())
    }
}
#[cfg(test)]
pub(super) mod tests;
