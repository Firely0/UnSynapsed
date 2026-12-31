//! Legacy audio devices use three incompatible HID protocols, separate from
//! Synapse 2.5. Never send generic mouse feature reports to these interfaces.
//! Command layouts from AudioAvneraDevice, AudioKrakenBase / Krystal,
//! AudioMxicDevice / Mabel and rzDeviceKateT2 in the product middleware.
pub mod cosplay;
mod monitor;
mod mxic_input;
mod ripsaw;
pub use ripsaw::Channel;
pub mod wired;
use super::{Change, Control, Product, Readings, Value, bands};
use anyhow::{Context, Result, bail, ensure};
use std::{thread, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Light,
    Cosplay,
    Haptic,
    Power,
    Timeout,
    Sidetone,
    SideLevel,
    Cancellation,
    Idle,
    Master,
    Mic,
    Pc,
    Hdmi,
    Mute(Channel),
    DoNotDisturb,
}

impl Setting {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Brightness",
            Self::Cosplay => "Cosplay Mode",
            Self::Haptic => "Haptic Intensity",
            Self::Power => "Power saving",
            Self::Timeout => "Timeout",
            Self::Idle => "Silence timeout",
            Self::Cancellation => super::noise::GROUP,
            Self::SideLevel => "Sidetone level",
            Self::Sidetone => "Mic monitoring (sidetone)",
            Self::Master => "Master Volume",
            Self::Mic => "Mic",
            Self::Pc => "PC",
            Self::Hdmi => "HDMI",
            Self::Mute(Channel::Master) => "Mute master output",
            Self::Mute(Channel::Pc) => "Mute PC monitor",
            Self::Mute(Channel::Hdmi) => "Mute HDMI monitor",
            Self::Mute(Channel::Mic) => "Mute mic monitor",
            Self::DoNotDisturb => "Do Not Disturb",
        }
    }
    pub fn tab(self) -> &'static str {
        match self {
            Self::Light | Self::Cosplay => "Lighting",
            Self::Power | Self::Timeout | Self::Idle => "Power",
            Self::Cancellation | Self::Haptic | Self::DoNotDisturb => "Enhancement",
            Self::Sidetone | Self::SideLevel => "Mic",
            _ => "Setting",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Light => "Brightness",
            Self::Cosplay => "Cosplay Mode",
            Self::Haptic => "Haptic Intensity",
            Self::Power | Self::Timeout | Self::Idle => "Wireless Power Saving",
            Self::Cancellation => super::noise::GROUP,
            Self::DoNotDisturb => self.label(),
            Self::Sidetone | Self::SideLevel => "Mic Monitoring (Sidetone)",
            _ => "Audio Monitoring",
        }
    }
    pub fn matches_panel(self, group: &str, label: &str) -> bool {
        self.group() == group
            && match self {
                Self::Haptic => matches!(label, "Haptic Intensity" | "Enabled"),
                Self::Cancellation => matches!(label, "Enabled" | "Level" | "Mode"),
                Self::Idle => matches!(label, "Enabled" | "Timeout"),
                Self::SideLevel => label == group,
                Self::Power | Self::Sidetone | Self::DoNotDisturb => label == "Enabled",
                Self::Light => matches!(label, "Brightness" | "Enabled"),
                Self::Cosplay => label == "Effect",
                _ => label == self.label(),
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Avnera,
    Kraken(Option<u8>),
    Mxic(u8),
    Ripsaw,
}
impl Device {
    fn route(pid: u16) -> Result<(Self, Option<i32>, &'static [Setting])> {
        use Setting::*;
        Ok(match pid {
            0x51a => (
                Self::Avnera,
                Some(5),
                &[Light, Power, Timeout, Haptic, SideLevel],
            ),
            0x51c => (Self::Avnera, Some(5), &[Light, Power, Timeout, SideLevel]),
            0x51e | 0x528 => (Self::Avnera, Some(3), &[Power, Timeout, SideLevel]),
            0x521 => (Self::Kraken(Some(4)), Some(3), &[Light, Cosplay]),
            0x526 => (Self::Kraken(None), Some(3), &[Light]),
            0x537 => (Self::Kraken(Some(15)), Some(3), &[Light]),
            // The base class reads region 1 by default. Explicitly write
            // that same region, never the all-regions write default.
            0x533 => (
                Self::Kraken(Some(1)),
                Some(3),
                &[Light, Haptic, Sidetone, SideLevel],
            ),
            0x554 => (Self::Kraken(Some(1)), Some(3), &[Light, Cosplay]),
            0x549 => (
                Self::Kraken(Some(1)),
                Some(3),
                &[Light, Sidetone, SideLevel],
            ),
            0x56d => (Self::Kraken(Some(1)), Some(3), &[Light]),
            0x539 | 0x53a => (
                Self::Mxic(1),
                Some(3),
                &[Sidetone, SideLevel, Cancellation, Idle],
            ),
            0x583 => (
                Self::Mxic(2),
                Some(3),
                &[Sidetone, SideLevel, Cancellation, Idle],
            ),
            0x53b | 0x53c => (Self::Mxic(1), Some(3), &[Sidetone, SideLevel, Idle]),
            0x555 => (
                Self::Mxic(2),
                Some(3),
                &[Sidetone, SideLevel, Idle, DoNotDisturb],
            ),
            0x584 => (Self::Mxic(2), Some(3), &[Sidetone, SideLevel, Idle]),
            // Kate has no fixed claimInterface in the manifest. Require a
            // single USB HID interface and a valid volume response.
            RIPSAW_HD => (Self::Ripsaw, None, ripsaw::FIELDS),
            _ => bail!("Unknown sound control route"),
        })
    }
}

// Products 1337 and 1339 select AudioMxicMabelT1 with remoteMode on
// interface 3 for these dongle IDs. Razer rz053adev/rz053cdev also bind
// MI_03. Keep the physical PID when opening USB and restoring a profile.
pub(super) fn audio_route(pid: u16, model: u16, variant: &str) -> bool {
    match pid {
        0x53a => model == 0x539 && variant == "Receiver",
        0x53c => model == 0x53b && variant == "Receiver",
        _ => pid == model && variant == "Main",
    }
}

// isBattery is opt-in even within one class. Avnera products 1306/1320
// enable it, as do MXIC products 1337 (including dongle 1338), 1365 and
// 1411. Their siblings 1308, 1310, 1339 and 1412 leave it off.
pub(super) fn has_battery(pid: u16) -> bool {
    matches!(pid, 0x51a | 0x528 | 0x539 | 0x53a | 0x555 | 0x583)
}

pub(super) fn controls(pid: u16, interface: Option<i32>) -> Result<Vec<Control>> {
    let (_, expected, settings) = Device::route(pid)?;
    ensure!(interface == expected, "Incorrect sound interface");
    let mut result = settings
        .iter()
        .copied()
        .map(Control::Sound)
        .collect::<Vec<_>>();
    if pid == 0x555 {
        result.push(Control::PlaybackEq);
    }
    if has_battery(pid) {
        result.push(Control::Battery(0));
    }
    Ok(result)
}

trait Reports {
    fn feature(&mut self, data: &mut [u8], read: bool) -> Result<()>;
    fn output(&mut self, data: &[u8]) -> Result<()>;
    fn status(&mut self, data: &mut [u8; 64]) -> Result<()>;
    fn input(&mut self, timeout: i32) -> Result<Vec<u8>>;
}

#[cfg(not(target_os = "macos"))]
impl Reports for hidapi::HidDevice {
    fn feature(&mut self, data: &mut [u8], read: bool) -> Result<()> {
        if read {
            ensure!(
                self.get_feature_report(data)? == data.len(),
                "Incomplete feature reply"
            );
        } else {
            self.send_feature_report(data)?;
        }
        Ok(())
    }
    fn status(&mut self, data: &mut [u8; 64]) -> Result<()> {
        ensure!(
            self.get_input_report(data)? == data.len(),
            "Short input status report"
        );
        Ok(())
    }
    fn output(&mut self, data: &[u8]) -> Result<()> {
        let n = self.write(data)?;
        ensure!(n == data.len(), "Short sound report");
        Ok(())
    }
    fn input(&mut self, timeout: i32) -> Result<Vec<u8>> {
        let mut data = [0; 65];
        let n = self.read_timeout(&mut data, timeout)?;
        Ok(data[..n].to_vec())
    }
}
#[cfg(target_os = "macos")]
enum MacReports {
    Feature(crate::mac::Audio),
    Interrupt(crate::mac::Interrupt),
}
#[cfg(target_os = "macos")]
impl Reports for MacReports {
    fn feature(&mut self, data: &mut [u8], read: bool) -> Result<()> {
        let Self::Feature(io) = self else {
            bail!("Expected USB feature reports")
        };
        if read {
            io.recv(data)?;
        } else {
            io.send(data)?;
        }
        Ok(())
    }
    fn status(&mut self, data: &mut [u8; 64]) -> Result<()> {
        let Self::Interrupt(io) = self else {
            bail!("Expected USB interrupt reports")
        };
        io.input_status(data)
    }
    fn output(&mut self, data: &[u8]) -> Result<()> {
        let Self::Interrupt(io) = self else {
            bail!("Expected USB interrupt reports")
        };
        io.write(data)?;
        Ok(())
    }
    fn input(&mut self, timeout: i32) -> Result<Vec<u8>> {
        let Self::Interrupt(io) = self else {
            bail!("Expected USB interrupt reports")
        };
        let mut bytes = [0; 65];
        let n = io.read_timeout(&mut bytes, timeout)?;
        Ok(bytes[..n].to_vec())
    }
}

fn open_reports(pid: u16, interface: Option<i32>) -> Result<Box<dyn Reports>> {
    let (device, expected, _) = Device::route(pid)?;
    ensure!(interface == expected, "Wrong USB headset interface");
    if let Device::Kraken(_) = device {
        return Ok(Box::new(wired::open(pid, false)?));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let index = if let Some(index) = interface {
            index
        } else {
            ensure!(pid == RIPSAW_HD, "Missing USB interface");
            let api = super::units::usb_hid_api()?;
            let mut hid = api
                .device_list()
                .filter(|d| crate::catalog::units::hid(d))
                .filter(|d| {
                    d.vendor_id() == 0x1532
                        && d.product_id() == pid
                        && matches!(d.bus_type(), hidapi::BusType::Usb)
                });
            let index = hid
                .next()
                .context("No capture card HID interface")?
                .interface_number();
            ensure!(
                index >= 0 && hid.all(|d| d.interface_number() == index),
                "Ambiguous capture card interface"
            );
            index
        };
        Ok(Box::new(super::audio::open_usb(pid, index)?))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Box::new(match device {
            Device::Avnera | Device::Ripsaw => {
                MacReports::Feature(crate::mac::Audio::open(pid, interface.unwrap_or(-1))?)
            }
            _ => {
                let io =
                    crate::mac::Interrupt::open(pid, interface.context("Missing USB interface")?)?;
                if matches!(pid, 0x53a | 0x53c) {
                    ensure!(
                        wired::mxic_reports(&io.descriptor()?, 1)?,
                        "Missing USB control interface"
                    );
                }
                MacReports::Interrupt(io)
            }
        }))
    }
}

fn idle(io: &mut dyn Reports) -> Result<()> {
    ensure!(
        io.input(0)?.is_empty(),
        "Unexpected pending audio report. Close other controllers and try again"
    );
    Ok(())
}
fn avnera(io: &mut dyn Reports, request: &[u8], reply: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut wire = [0; 64];
    wire[..2].copy_from_slice(&[255, 10]);
    wire[3..3 + request.len()].copy_from_slice(request);
    io.feature(&mut wire, false)?;
    thread::sleep(Duration::from_millis(100));
    if reply.is_empty() {
        return Ok(vec![]);
    }
    for retry in 0..3 {
        if retry != 0 {
            thread::sleep(Duration::from_millis(100))
        }
        wire.fill(0);
        wire[0] = 255;
        io.feature(&mut wire, true)?;
        if wire[0] == 255 && wire[3..].starts_with(reply) {
            let start = 3 + reply.len();
            return Ok(wire[start..start + size].to_vec());
        }
    }
    bail!("Missing or mismatched headset reply")
}
pub(super) fn has_receiver(pid: u16) -> bool {
    matches!(
        Device::route(pid),
        Ok((Device::Avnera | Device::Mxic(_), _, _))
    )
}

pub(super) fn online(pid: u16) -> Result<bool> {
    let (device, interface, _) = Device::route(pid)?;
    ensure!(has_receiver(pid), "No headset receiver");
    link_status(device, open_reports(pid, interface)?.as_mut())
}

// AudioAvneraDevice.getLinkStatus and AudioMxicDevice.getWirelessConnectionStatus
// refer to the headset, not to the always-present USB dongle. Mxic command
// 32 uses the same scoped remote mode as the other PA/PI headset reads.
fn link_status(device: Device, io: &mut dyn Reports) -> Result<bool> {
    match device {
        Device::Avnera => avnera_online(io),
        Device::Mxic(id) => Ok(mxic_field(io, id, 32, None)? == 1),
        _ => bail!("No headset receiver"),
    }
}

fn avnera_online(io: &mut dyn Reports) -> Result<bool> {
    let status = avnera(
        io,
        &[253, 4, 0, 0, 5, 129, 170, 198, 1],
        &[254, 0, 4, 15, 5, 129, 170, 198],
        1,
    )?;
    match status.as_slice() {
        [0] => Ok(false),
        [1] => Ok(true),
        _ => bail!("Invalid headset link status"),
    }
}
// AudioAvneraDevice.getBatteryStatus (chunk 4400) returns a six-byte
// payload. Odessa T1 inherits the same GET and charging marker.
fn avnera_power(io: &mut dyn Reports) -> Result<(u8, bool)> {
    ensure!(avnera_online(io)?, "No active headset on this receiver");
    let data = avnera(io, &[253, 4, 18, 241, 2, 5], &[254, 18, 4, 31, 8, 5], 6)?;
    let &[state, _, _, _, _, level @ 0..=100] = data.as_slice() else {
        bail!("Invalid headset battery percentage")
    };
    ensure!(avnera_online(io)?, "No active headset on this receiver");
    Ok((level, state == 5))
}
fn avnera_state(io: &mut dyn Reports, setting: Setting) -> Result<Vec<u8>> {
    ensure!(avnera_online(io)?, "No active headset on this receiver");
    match setting {
        Setting::Haptic => avnera(io, &[253, 4, 2, 241, 3, 32, 0], &[254, 2, 4, 31, 6, 32], 3),
        Setting::Light => avnera(io, &[253, 4, 18, 241, 2, 113], &[254, 18, 4, 31, 3, 113], 1),
        Setting::Power | Setting::Timeout => {
            avnera(io, &[253, 4, 18, 241, 2, 65], &[254, 18, 4, 31, 5, 65], 3)
        }
        _ => bail!("Unsupported headset field"),
    }
}

fn hyper_sense(io: &mut dyn Reports, new: Option<(bool, u8)>) -> Result<Option<Value>> {
    idle(io)?;
    let mut request = [0; 37];
    request[0] = 96;
    request[1] = if let Some((enabled, n)) = new {
        ensure!((1..=3).contains(&n), "Choose Low, Medium or High");
        request[2..5].copy_from_slice(&[1, u8::from(enabled), n]);
        138
    } else {
        139
    };
    request[36] = 0u8.wrapping_sub(request[1..36].iter().copied().fold(0u8, u8::wrapping_add));
    io.output(&request)?;
    let reply = io.input(150)?;
    ensure!(
        reply.starts_with(&[97, request[1]]) && reply.len() <= 65,
        "Missing or mismatched Kraken haptic reply"
    );
    if new.is_some() {
        return Ok(None);
    }
    let [_, _, _, _, enabled @ 0..=1, level @ 1..=3, ..] = reply[..] else {
        bail!("Unexpected Kraken intensity")
    };
    Ok(Some(Value::Haptics {
        enabled: enabled != 0,
        level,
    }))
}

fn kraken(io: &mut dyn Reports, region: Option<u8>, new: Option<u8>) -> Result<u8> {
    idle(io)?;
    let mut data = [0; 37];
    data[0] = 64;
    if let Some(value) = new {
        data[1] = 2;
        if let Some(zone) = region {
            data[3] = zone;
            data[4] = value;
        } else {
            data[3] = value;
        }
        crate::catalog::scenes::require_management()?;
        io.output(&data)?;
        thread::sleep(Duration::from_millis(30));
        return Ok(value);
    }
    data[1] = 130;
    data[2] = region.unwrap_or(0);
    io.output(&data)?;
    let bytes = io.input(150)?;
    // The wired transport already checked the exact length for this PID.
    ensure!(
        matches!(bytes.len(), 9 | 13 | 15 | 33) && bytes.starts_with(&[65, 130]),
        "Unexpected Kraken brightness response"
    );
    if let Some(id) = region {
        ensure!(bytes[3] == id, "Wrong headset region");
        Ok(bytes[4])
    } else {
        Ok(bytes[3])
    }
}

// Mabel T1 has a shorter header than the ECR and BlackShark revisions.
// Only one complete, matching PI response is accepted for a control.
fn mxic_packet(id: u8, cmd: u8, value: Option<u8>) -> [u8; 64] {
    let mut data = [0; 64];
    let offset = if id == 1 { 3 } else { 5 };
    let remote = matches!(cmd, 224 | 225);
    let n = if remote { 1 } else { 3 } + u8::from(value.is_some());
    data[..3].copy_from_slice(&[id, 128, n + 5]);
    data[offset..offset + 6].copy_from_slice(&[
        80,
        65,
        if remote { 14 } else { 8 },
        if id == 1 { 8 } else { 0 },
        n,
        cmd,
    ]);
    if !remote {
        data[offset + 7] = u8::from(value.is_some());
    }
    if let Some(v) = value {
        data[offset + 4 + n as usize] = v;
    }
    data
}
fn mxic_reply(id: u8, cmd: u8, bytes: &[u8]) -> Result<u8> {
    let start = if id == 1 { 3 } else { 2 };
    ensure!(
        bytes.len() == 64 && bytes[0] == id,
        "Invalid headset report"
    );
    let body = bytes
        .get(start..start + bytes[start - 1] as usize)
        .context("Invalid headset frame length")?;
    let remote = cmd == 224;
    ensure!(
        body.len() >= 10 && body.starts_with(&[80, 73, if remote { 14 } else { 8 }]),
        "Unexpected headset command type"
    );
    let length = u16::from_le_bytes([body[8], body[9]]) as usize;
    let payload = &body[10..];
    ensure!(
        payload.len() == length
            && if remote {
                payload.len() == 2 && payload[0] == cmd
            } else {
                payload.len() == 4 && payload.starts_with(&[cmd, 1, 1])
            },
        "Unexpected headset response"
    );
    let value = payload[length - 1];
    if cmd == 33 {
        ensure!(value <= 100, "Invalid headset battery percentage");
    } else if cmd == 42 {
        ensure!(value <= 2, "Invalid charging status");
    } else if matches!(cmd, 25 | 153) {
        ensure!(value <= 15, "Invalid sidetone volume");
    } else if matches!(cmd, 44 | 172) {
        ensure!(matches!(value, 0 | 15..=60), "Invalid silence period");
    } else if matches!(cmd, 18 | 146) {
        super::noise::from_legacy(value)?;
    } else {
        ensure!(value <= 1, "Invalid headset switch");
    }
    Ok(value)
}
// Newer receivers acknowledge delivery on the control endpoint. This
// status is separate from the interrupt response containing the value.
fn mxic_send(io: &mut dyn Reports, id: u8, cmd: u8, value: Option<u8>) -> Result<()> {
    mxic_deliver(io, id, &mxic_packet(id, cmd, value))
}

// BlackShark V2 Pro (product 1365, AudioMxicDevice). Synapse switches
// remote mode to reach each component. A firmware check must leave it
// alone, so only request the component already addressed by the receiver.
pub(super) const MXIC_FIRMWARE_PID: u16 = 0x555;

pub(super) fn firmware() -> Result<super::firmware::Component> {
    let pid = MXIC_FIRMWARE_PID;
    let (_, interface, _) = Device::route(pid)?;
    current_firmware(open_reports(pid, interface)?.as_mut())
}

fn current_firmware(io: &mut dyn Reports) -> Result<super::firmware::Component> {
    use super::firmware::Component;
    let headset = mxic_exchange(io, 2, 224, None)? == 1;
    let (command, header): (&[u8], [u8; 3]) = if headset {
        (&[2, 0, 0], [2, 1, 24])
    } else {
        (&[1, 194, 3, 248, 95, 4], [1, 194, 4])
    };
    let mut request = mxic_packet(2, command[0], None);
    request[2] = 5 + command.len() as u8;
    request[9] = command.len() as u8;
    request[10..10 + command.len()].copy_from_slice(command);
    mxic_input::idle(io, 2, false)?;
    mxic_deliver(io, 2, &request)?;
    let reply = mxic_input::read(io, 2)?;
    let n = header[2];
    ensure!(
        reply.len() == 64
            && reply[..5] == [2, 13 + n, 80, 73, 8]
            && reply[10..12] == [3 + n, 0]
            && reply[12..15] == header,
        "Unexpected headset firmware response"
    );
    // The first four headset bytes are its MC version. Other processors
    // follow in the same packet and must not be compared independently.
    let bytes = reply[15..19].try_into()?;
    Ok(if headset {
        Component::Device(bytes)
    } else {
        Component::Receiver(bytes)
    })
}

fn mxic_deliver(io: &mut dyn Reports, id: u8, p: &[u8; 64]) -> Result<()> {
    io.output(p)?;
    if id == 2 {
        thread::sleep(Duration::from_millis(20));
        let mut response = [0; 64];
        response[0] = id;
        io.status(&mut response)?;
        ensure!(response[..2] == [id, b'O'], "Headset rejected the request");
    }
    Ok(())
}
fn mxic(io: &mut dyn Reports, id: u8, new: Option<bool>) -> Result<bool> {
    Ok(mxic_field(io, id, 24, new.map(u8::from))? == 1)
}
fn mxic_field(io: &mut dyn Reports, id: u8, field: u8, new: Option<u8>) -> Result<u8> {
    remote(io, id, |io| {
        let cmd = if new.is_some() { field | 128 } else { field };
        mxic_exchange(io, id, cmd, new)
    })
}
fn mxic_exchange(io: &mut dyn Reports, id: u8, cmd: u8, value: Option<u8>) -> Result<u8> {
    mxic_input::idle(io, id, false)?;
    mxic_send(io, id, cmd, value)?;
    mxic_reply(id, cmd, &mxic_input::read(io, id)?)
}

pub const RESTORE_FAILED: &str = "Could not confirm restoration of the receiver's remote mode";

fn remote<T>(
    io: &mut dyn Reports,
    id: u8,
    op: impl FnOnce(&mut dyn Reports) -> Result<T>,
) -> Result<T> {
    let restore = mxic_exchange(io, id, 224, None)? == 0;
    let mode = |io: &mut dyn Reports, on: bool| -> Result<()> {
        mxic_send(io, id, 225, Some(on.into()))?;
        thread::sleep(Duration::from_millis(20));
        ensure!(
            mxic_exchange(io, id, 224, None)? == u8::from(on),
            "Receiver did not confirm remote mode"
        );
        Ok(())
    };
    let result = (|| {
        if restore {
            mode(io, true)?;
        }
        op(io)
    })();
    if restore {
        mode(io, false).context(RESTORE_FAILED)?;
    }
    result
}

// ProtocolAudio GET wireless connection, charging status, battery level.
// The receiver can retain values after a disconnect. Check the live link
// on both sides of the pair and discard either reading on any failure.
fn mxic_power(io: &mut dyn Reports, id: u8) -> Result<(u8, bool)> {
    let connected = |io: &mut dyn Reports| -> Result<()> {
        ensure!(
            mxic_exchange(io, id, 32, None)? == 1,
            "No headset reply. Wake the headset and read again."
        );
        Ok(())
    };
    connected(io)?;
    let charging = mxic_exchange(io, id, 42, None)?;
    let level = mxic_exchange(io, id, 33, None)?;
    connected(io)?;
    // Synapse groups 0 (no charge) and 2 (full) together.
    Ok((level, charging == 1))
}

// Background inventory and --status never switch the receiver's mode.
// Only borrow the matching handle, leaving any edit and EQ bank intact.
pub(super) fn battery(pid: u16, current: Option<&mut Session>) -> Result<(u8, bool)> {
    ensure!(has_battery(pid), "No battery control");
    let (device, interface, _) = Device::route(pid)?;
    let mut temporary;
    let io = if let Some(s) = current.filter(|s| s.pid == pid) {
        s.io.as_mut()
    } else {
        temporary = open_reports(pid, interface)?;
        temporary.as_mut()
    };
    match device {
        Device::Avnera => avnera_power(io),
        Device::Mxic(id) => {
            ensure!(
                mxic_exchange(io, id, 224, None)? == 1,
                "Receiver did not confirm remote mode"
            );
            mxic_power(io, id)
        }
        _ => bail!("Unknown sound control route"),
    }
}
// BlackShark V2 Pro uses the same protocolAudio payload inside a
// legacy PA/PI transaction. Keep remote mode scoped to a single operation.
struct Eq<'a>(&'a mut dyn Reports);
fn with_eq<T>(io: &mut dyn Reports, apply: impl FnOnce(&mut Eq<'_>) -> Result<T>) -> Result<T> {
    remote(io, 2, |io| {
        let mut eq = Eq(io);
        // On a silent link even a receiver already in remote mode can
        // drop the first wake. Repeat only the wake, never a setting.
        // https://github.com/openrazer/openrazer/pull/2862#issuecomment-5781629008
        eq.arm()?;
        apply(&mut eq)
    })
}
impl Eq<'_> {
    // The 0555 dongle can doze between commands. Synapse reasserts
    // remote mode on each one. The outer remote() restores it on exit.
    fn arm(&mut self) -> Result<()> {
        mxic_send(self.0, 2, 225, Some(1))?;
        thread::sleep(Duration::from_millis(15));
        Ok(())
    }
}
impl bands::Io for Eq<'_> {
    fn pid(&self) -> u16 {
        0x555
    }
    fn run(&mut self, op: bands::Op) -> Result<Vec<u8>> {
        let (cmd, args, n) = op.command(self.pid())?;
        let mut sent = mxic_packet(2, cmd, None);
        sent[2] += args.len() as u8;
        sent[9] += args.len() as u8;
        sent[12] = args.len() as u8;
        sent[13..13 + args.len()].copy_from_slice(&args);
        let writing = matches!(op, bands::Op::SetBands(_));
        mxic_input::idle(self.0, 2, writing)?;
        self.arm()?;
        mxic_input::idle(self.0, 2, writing)?;
        mxic_deliver(self.0, 2, &sent)?;
        let incoming = mxic_input::read(self.0, 2)?;
        ensure!(
            incoming.len() == 64
                && incoming[..5] == [2, (13 + n) as u8, 80, 73, 8]
                && incoming[10..15] == [(3 + n) as u8, 0, cmd, 1, n as u8],
            "Unexpected receiver EQ response"
        );
        Ok(incoming[15..15 + n].to_vec())
    }
    fn settle(&mut self) -> Result<()> {
        self.arm()?;
        thread::sleep(Duration::from_millis(100));
        Ok(())
    }
}
pub(super) const RIPSAW_HD: u16 = 0x0d03;

pub(super) fn ripsaw_firmware() -> Result<[u8; 4]> {
    let (_, interface, _) = Device::route(RIPSAW_HD)?;
    capture_version(open_reports(RIPSAW_HD, interface)?.as_mut())
}

fn capture_version(io: &mut dyn Reports) -> Result<[u8; 4]> {
    // Product 3331, rzDeviceKateT2. Its distinct firmware GET uses
    // character codes in the four bytes also used for monitor levels.
    let data = ripsaw(io, 22, 0)?;
    let digits: [u8; 4] = data[6..10].try_into()?;
    ensure!(
        digits.iter().all(u8::is_ascii_digit) && digits != *b"0000",
        "No usable firmware version"
    );
    Ok(digits.map(|digit| digit - b'0'))
}

fn ripsaw(io: &mut dyn Reports, cmd: u8, level: u8) -> Result<[u8; 17]> {
    ripsaw_report(io, cmd, [level, 0, 0, 0, 0])
}
fn ripsaw_report(io: &mut dyn Reports, cmd: u8, payload: [u8; 5]) -> Result<[u8; 17]> {
    let mut data = [0; 17];
    data[0] = 90;
    data[1] = cmd;
    data[7..=11].copy_from_slice(&payload);
    io.feature(&mut data, false)?;
    if !crate::TEST_SUPPORT {
        thread::sleep(Duration::from_millis(25));
    }
    data.fill(0);
    data[0] = 90;
    io.feature(&mut data, true)?;
    ensure!(
        data[0] == 90 && data[1] == cmd,
        "Unexpected monitor response"
    );
    Ok(data)
}

pub(super) struct Session {
    pub(super) pid: u16,
    device: Device,
    io: Box<dyn Reports>,
    baseline: Vec<(Setting, Value)>,
    bank: Option<bands::Bank>,
}
impl Session {
    fn battery_reading(&mut self) -> Result<Value> {
        ensure!(has_battery(self.pid), "No battery control");
        let (level, charging) = match self.device {
            Device::Avnera => avnera_power(self.io.as_mut()),
            Device::Mxic(id) => remote(self.io.as_mut(), id, |io| mxic_power(io, id)),
            _ => bail!("Unknown sound control route"),
        }?;
        Ok(Value::Battery(
            level,
            crate::catalog::Charge::Known(charging),
        ))
    }

    fn read(&mut self, setting: Setting) -> Result<Value> {
        ensure!(
            Device::route(self.pid)?.2.contains(&setting),
            "This receiver does not support that sound control"
        );
        let io = self.io.as_mut();
        if monitor::handles(self.pid, setting) {
            return monitor::read(self.pid, io)?.field(setting);
        }
        Ok(match self.device {
            Device::Kraken(_) if self.pid == 0x533 && setting == Setting::Haptic => {
                hyper_sense(io, None)?.context("Missing haptic reading")?
            }
            Device::Kraken(_) if setting == Setting::Cosplay => cosplay::read(io)?,
            Device::Kraken(region) => Value::Brightness(kraken(io, region, None)?),
            Device::Avnera => {
                let b = avnera_state(io, setting)?;
                if setting == Setting::Haptic {
                    let [enabled @ 0..=1, level @ 20..=100, 0] = b[..] else {
                        bail!("Invalid Nari haptic intensity")
                    };
                    return Ok(Value::Haptics {
                        enabled: enabled != 0,
                        level,
                    });
                }
                if setting == Setting::Light {
                    return Ok(Value::Brightness(b[0]));
                }
                let sec = u16::from_le_bytes([b[1], b[2]]);
                ensure!(
                    b[0] <= 1 && valid_time(sec),
                    "Invalid headset power saving settings"
                );
                if setting == Setting::Power {
                    Value::Toggle(b[0] == 1)
                } else {
                    Value::Sleep(sec)
                }
            }
            Device::Mxic(id) if setting == Setting::SideLevel => {
                Value::MonitorLevel(mxic_field(io, id, 25, None)?)
            }
            Device::Mxic(id) if setting == Setting::Idle => {
                Value::Sleep(u16::from(mxic_field(io, id, 44, None)?) * 60)
            }
            Device::Mxic(id) if setting == Setting::Cancellation => {
                super::noise::from_legacy(mxic_field(io, id, 18, None)?)?
            }
            // This receiver encodes DND as the MXIC 27/A7 switch,
            // separate from the 18/05 numbered reports on later models.
            Device::Mxic(2) if setting == Setting::DoNotDisturb => {
                Value::Toggle(mxic_field(io, 2, 39, None)? == 1)
            }
            Device::Mxic(id) if setting == Setting::Sidetone => Value::Toggle(mxic(io, id, None)?),
            Device::Mxic(_) => bail!("Unexpected receiver control"),
            Device::Ripsaw => ripsaw::read(io)?.field(setting)?,
        })
    }
    pub(super) fn select_game_eq(
        &mut self,
        target: Option<(bands::Bank, bands::Bank)>,
    ) -> Result<Value> {
        ensure!(self.pid == 0x555, "Unsupported receiver EQ");
        with_eq(self.io.as_mut(), |eq| {
            if let Some((old, next)) = target {
                bands::change(eq, old, next.selection())?;
            }
            bands::read(eq).map(Value::BandEq)
        })
    }
    pub(super) fn update_game_eq(&mut self, pid: u16, read: Option<Value>) {
        if self.pid == 0x555 && pid == self.pid {
            self.bank = if let Some(Value::BandEq(b)) = read {
                Some(b)
            } else {
                None
            };
        }
    }
    pub(super) fn apply(mut self, c: Change) -> Result<()> {
        if c.control == Control::PlaybackEq
            && c.pid == 0x555
            && self.pid == c.pid
            && let (Some(old), Value::BandEq(new)) = (self.bank, c.next)
        {
            ensure!(
                c.previous == Value::BandEq(old),
                "Read the receiver equalizer again"
            );
            return with_eq(self.io.as_mut(), |eq| bands::change(eq, old, new));
        }
        let Control::Sound(setting) = c.control else {
            bail!("Expected a sound control")
        };
        ensure!(
            self.pid == c.pid
                && c.previous != c.next
                && self.baseline.contains(&(setting, c.previous)),
            "Read sound controls again"
        );
        if self.device == Device::Ripsaw {
            return ripsaw::apply(self.io.as_mut(), &self.baseline, setting, c.next);
        }
        if monitor::handles(self.pid, setting) {
            return monitor::apply(self.pid, self.io.as_mut(), &self.baseline, setting, c.next);
        }
        ensure!(
            self.read(setting)? == c.previous,
            "Sound setting changed. Read again"
        );
        let io = self.io.as_mut();
        match (self.device, setting, c.next) {
            (Device::Kraken(_), Setting::Haptic, Value::Haptics { enabled, level })
                if self.pid == 0x533 =>
            {
                hyper_sense(io, Some((enabled, level)))?;
            }
            (
                Device::Avnera,
                Setting::Haptic,
                Value::Haptics {
                    enabled,
                    level: level @ 20..=100,
                },
            ) if self.pid == 0x51a
                && (level.is_multiple_of(10)
                    || matches!(c.previous, Value::Haptics { level: n, .. } if level == n)) =>
            {
                avnera(
                    io,
                    &[255, 4, 2, 241, 6, 32, u8::from(enabled), level, 0],
                    &[],
                    0,
                )?;
            }
            (Device::Kraken(_), Setting::Cosplay, v) => cosplay::write(io, v)?,
            (Device::Kraken(zone), Setting::Light, Value::Brightness(level)) => {
                kraken(io, zone, Some(level))?;
            }
            (Device::Avnera, Setting::Light, Value::Brightness(level)) => {
                crate::catalog::scenes::require_management()?;
                avnera(io, &[255, 4, 18, 241, 3, 113, level], &[], 0)?;
            }
            (Device::Avnera, Setting::Power | Setting::Timeout, value) => {
                let mut state = avnera_state(io, setting)?;
                let seconds = u16::from_le_bytes([state[1], state[2]]);
                ensure!(
                    self.baseline
                        .contains(&(Setting::Power, Value::Toggle(state[0] == 1)))
                        && state[0] <= 1
                        && self
                            .baseline
                            .contains(&(Setting::Timeout, Value::Sleep(seconds))),
                    "Power settings changed. Read again"
                );
                match (setting, value) {
                    (Setting::Power, Value::Toggle(on)) => state[0] = on.into(),
                    (Setting::Timeout, Value::Sleep(sec)) if valid_time(sec) => {
                        state[1..].copy_from_slice(&sec.to_le_bytes())
                    }
                    _ => bail!("Invalid power saving setting"),
                }
                avnera(
                    io,
                    &[255, 4, 18, 241, 5, 65, state[0], state[1], state[2]],
                    &[],
                    0,
                )?;
                ensure!(
                    avnera_state(io, setting)? == state,
                    "Headset did not confirm power settings"
                );
                return Ok(());
            }
            (Device::Mxic(id), Setting::Cancellation, value) if super::noise::adjustable(c.pid) => {
                mxic_field(io, id, 18, Some(super::noise::legacy(value)?))?;
            }
            (Device::Mxic(id), Setting::Idle, Value::Sleep(seconds))
                if super::power::valid_silence_timeout(self.pid, seconds) =>
            {
                mxic_field(io, id, 44, Some((seconds / 60) as u8))?;
            }
            (Device::Mxic(id), Setting::SideLevel, Value::MonitorLevel(level @ 0..=15)) => {
                mxic_field(io, id, 25, Some(level))?;
            }
            (Device::Mxic(2), Setting::DoNotDisturb, Value::Toggle(on)) if c.pid == 0x555 => {
                mxic_field(io, 2, 39, Some(on.into()))?;
            }
            (Device::Mxic(id), Setting::Sidetone, Value::Toggle(on)) => {
                mxic(io, id, Some(on))?;
            }
            _ => bail!("Invalid sound control or value"),
        }
        ensure!(
            self.read(setting)? == c.next,
            "Device did not confirm the sound setting"
        );
        Ok(())
    }
}

pub(crate) fn valid_time(seconds: u16) -> bool {
    (900..=3600).contains(&seconds) && seconds.is_multiple_of(60)
}

pub(super) fn open(p: &Product) -> Result<(Session, Readings)> {
    open_selected(p, |_| true)
}

pub(super) fn open_selected(
    p: &Product,
    selected: impl Fn(Control) -> bool,
) -> Result<(Session, Readings)> {
    let (device, interface, fields) = Device::route(p.pid)?;
    let mut session = Session {
        pid: p.pid,
        device,
        io: open_reports(p.pid, interface)?,
        baseline: vec![],
        bank: None,
    };
    let mut rows = vec![];
    let mut monitor = None;
    let mut ripsaw = None;
    for &s in fields {
        if !selected(Control::Sound(s)) {
            continue;
        }
        let result = if device == Device::Ripsaw {
            let state = ripsaw.get_or_insert_with(|| {
                let state = ripsaw::read(session.io.as_mut()).map_err(|e| format!("{e:#}"))?;
                state
                    .record(&mut session.baseline)
                    .map_err(|e| format!("{e:#}"))?;
                Ok::<_, String>(state)
            });
            state
                .clone()
                .and_then(|v| v.field(s).map_err(|e| format!("{e:#}")))
        } else if monitor::handles(p.pid, s) {
            // Both Kraken controls share a packet. Pin its sibling even
            // when restoring a single selected field after a reconnect.
            let state = monitor.get_or_insert_with(|| {
                let value =
                    monitor::read(p.pid, session.io.as_mut()).map_err(|e| format!("{e:#}"))?;
                value.record(&mut session.baseline);
                Ok::<_, String>(value)
            });
            state
                .clone()
                .and_then(|v| v.field(s).map_err(|e| format!("{e:#}")))
        } else {
            let result = session.read(s);
            if let Ok(v) = result {
                session.baseline.push((s, v));
            }
            result.map_err(|e| format!("{e:#}"))
        };
        rows.push((Control::Sound(s), result));
    }
    if p.pid == 0x555 && selected(Control::PlaybackEq) {
        let live = with_eq(session.io.as_mut(), |eq| bands::read(eq));
        session.bank = live.as_ref().ok().copied();
        rows.push((
            Control::PlaybackEq,
            live.map(Value::BandEq).map_err(|e| format!("{e:#}")),
        ));
    }
    if has_battery(p.pid) && selected(Control::Battery(0)) {
        rows.push((
            Control::Battery(0),
            session.battery_reading().map_err(|e| format!("{e:#}")),
        ));
    }
    Ok((session, rows))
}

#[cfg(test)]
mod tests;
