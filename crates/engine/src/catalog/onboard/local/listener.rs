//! Open only explicitly requested HID collections belonging to this product.
//! Never decode normal keyboard reports or a mouse sharing its receiver.
use super::{Result, Trigger, cooling, ensure, pod, reports, stick, wheel};
use anyhow::Context;

#[cfg(target_os = "macos")]
type Device = crate::mac::LocalInput;
#[cfg(not(target_os = "macos"))]
type Device = hidapi::HidDevice;

const RELATIVE: u16 = 1;
const POD: u16 = 1 << 1;
const MEDIA: u16 = 1 << 2;
const SPECIAL: u16 = 1 << 4;
const COOLING: u16 = 1 << 5;
pub(super) const DYNAMIC: u16 = 1 << 6;
const AXES: u16 = 1 << 11;

// IOHID filters by report ID. Switchblade has a separate decoder to avoid
// media-key collisions, but it uses the same physical report 4 as SPECIAL.
#[cfg(any(target_os = "macos", test))]
fn report_ids(bits: u16) -> u16 {
    if bits == DYNAMIC { SPECIAL } else { bits }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Signal {
    Special,
    Cooling,
    Pod,
    Keypad,
    Consumer,
    Wheel,
    Replaced,
    Stick,
}

impl Trigger {
    fn wanted(self) -> u16 {
        match self {
            Self::Special(code) if reports::media(code).is_some() => SPECIAL | MEDIA,
            Self::Special(_) => SPECIAL,
            Self::Dynamic(_) => DYNAMIC,
            Self::Cooling(_) => COOLING,
            Self::Pod(_) => POD | MEDIA,
            Self::Volume { .. } => MEDIA | RELATIVE,
            Self::Stick(_) => AXES,
            Self::Keypad(_) => 0,
        }
    }
}
// Published Switchblade samples have eight bytes including the report ID.
// The full 16-byte interrupt report has the same one-code format.
fn dynamic_payload(bytes: u32) -> bool {
    matches!(bytes, 7 | 15)
}

pub(super) fn key_report(bits: u16, data: &[u8]) -> Option<&[u8]> {
    if bits & DYNAMIC != 0 {
        let (&id, keys) = data.split_first()?;
        (id == 4 && dynamic_payload(keys.len().try_into().ok()?)).then_some(keys)
    } else {
        reports::decode(data)
    }
}

fn mask(wanted: u16, desc: &[u8]) -> u16 {
    let mut mask = 0;
    if wanted & POD != 0 && pod::accepts_descriptor(desc) {
        mask |= POD;
    }
    if wanted & SPECIAL != 0 && reports::accepts_descriptor(desc) {
        mask |= SPECIAL;
    }
    if wanted & DYNAMIC != 0 && reports::private_report(desc, 4, dynamic_payload, true) {
        mask |= DYNAMIC;
    }
    if wanted & COOLING != 0 && cooling::accepts_descriptor(desc) {
        mask |= COOLING;
    }
    if wanted & AXES != 0 && stick::accepts_descriptor(desc) {
        mask |= AXES;
    }
    if wanted & MEDIA != 0 && wheel::consumer(desc).is_some() {
        mask |= MEDIA;
    }
    if wanted & RELATIVE != 0 && wheel::relative(desc).is_some() {
        mask |= RELATIVE;
    }
    mask
}

#[cfg(not(target_os = "macos"))]
fn open(pid: u16, accepts: impl Fn(&[u8]) -> u16) -> Result<Vec<(Device, Vec<u8>)>> {
    use crate::catalog::units;
    use hidapi::BusType;
    // The control pod is Bluetooth only. A new pairing can appear without
    // any USB change, so keep its lookup independent of the USB snapshot.
    let api = if pid == pod::PID {
        std::sync::Arc::new(hidapi::HidApi::new()?)
    } else {
        units::usb_hid_api()?
    };
    let mut opened = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    for d in api.device_list().filter(|d| units::hid(d)) {
        let valid = if pid == pod::PID {
            matches!(d.bus_type(), BusType::Bluetooth) && matches!(d.vendor_id(), 0x1532 | 0x068e)
        } else {
            d.vendor_id() == 0x1532
                && matches!(d.bus_type(), BusType::Usb)
                && reports::input_interface(pid, d.interface_number())
        };
        if !valid || d.product_id() != pid || !visited.insert(d.path()) {
            continue;
        }
        #[cfg(windows)]
        if !matches!(
            (d.usage_page(), d.usage()),
            (1, 0) | (12, 1) | (0xff00.., _)
        ) {
            continue;
        }
        let device = if pid == pod::PID {
            units::open_hid(d, &api)
        } else {
            units::open_usb_hid(d, &api)
        };
        let Ok(dev) = device else {
            continue;
        };
        let mut desc = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
        let Ok(n) = dev.get_report_descriptor(&mut desc) else {
            continue;
        };
        if accepts(&desc[..n]) != 0 {
            opened.push((dev, desc[..n].to_vec()));
        }
    }
    Ok(opened)
}

/// Native mouse modifiers are never replacement triggers. Open just the
/// descriptor-checked private array. On Linux a single hidraw endpoint can
/// multiplex other report IDs, which are ignored without decoding them.
pub(super) struct MouseInput(Device);
impl MouseInput {
    #[cfg(target_os = "linux")]
    pub(super) fn open(
        pid: u16,
    ) -> std::result::Result<(Self, Option<super::mouse_shift::Problem>), super::mouse_shift::Problem>
    {
        super::mouse_shift::linux::open(pid).map(|(d, hint)| (Self(d), hint))
    }
    #[cfg(not(target_os = "linux"))]
    pub(super) fn open(pid: u16) -> Result<Self> {
        let accept = |d: &[u8]| {
            if reports::accepts_snapshot(d, 4, |n| n == 15) {
                SPECIAL
            } else {
                0
            }
        };
        #[cfg(target_os = "macos")]
        let mut list = Device::open(pid, accept)?;
        #[cfg(not(target_os = "macos"))]
        let mut list = open(pid, accept)?;
        ensure!(list.len() == 1, "No compatible mouse key report");
        Ok(Self(list.pop().unwrap().0))
    }
    // On a bundled mouse receiver, the secondary keyboard's Razer keys
    // use report 8. Its presses and releases cannot change report 4.
    pub(super) fn snapshot(report: &[u8]) -> Result<Option<&[u8]>> {
        if report.first() != Some(&4) {
            return Ok(None);
        }
        ensure!(report.len() == 16, "Unexpected special-key report");
        Ok(Some(&report[1..]))
    }
    // GET_INPUT_REPORT asks for the same private array selected at open.
    // It cannot select keyboard input, feature reports or an output report.
    pub(super) fn current(&self) -> Result<[u8; 15]> {
        Self::request(|report| {
            #[cfg(target_os = "macos")]
            return self.0.mouse_report(report);
            #[cfg(not(target_os = "macos"))]
            Ok(self.0.get_input_report(report)?)
        })
    }
    pub(super) fn request(read: impl FnOnce(&mut [u8; 16]) -> Result<usize>) -> Result<[u8; 15]> {
        let mut report = [0; 16];
        report[0] = 4;
        ensure!(
            read(&mut report)? == report.len(),
            "Unexpected special-key report"
        );
        Ok(Self::snapshot(&report)?
            .context("Unexpected special-key report")?
            .try_into()?)
    }
    fn read(&self, wait: bool, consume: &mut impl FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        let mut buf = [0; 256];
        #[cfg(target_os = "macos")]
        let n = self.0.read(&mut buf)?;
        #[cfg(not(target_os = "macos"))]
        let n = self.0.read_timeout(&mut buf, if wait { 32 } else { 0 })?;
        if n == 0 {
            #[cfg(target_os = "macos")]
            if wait {
                std::thread::park_timeout(std::time::Duration::from_millis(2));
            }
            return Ok(false);
        }
        if let Some(keys) = Self::snapshot(&buf[..n])? {
            consume(keys)?;
        }
        Ok(true)
    }
    pub(super) fn flush(&self, mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        for _ in 0..256 {
            if !self.read(false, &mut consume)? {
                return Ok(());
            }
        }
        anyhow::bail!("Mouse input did not settle")
    }
    pub(super) fn wait(&self, mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        self.read(true, &mut consume).map(|_| ())
    }
}

struct Source {
    device: Device,
    mask: u16,
    mouse_keys: Option<reports::MouseKeys>,
    media: Option<wheel::Layout>,
    relative: Option<wheel::Layout>,
    #[cfg(target_os = "macos")]
    pan: Option<bool>,
}
pub(super) struct Listener {
    sources: Vec<Source>,
    switches: bool,
    #[cfg(windows)]
    wheel: Option<super::raw_wheel::Wheel>,
}

impl Listener {
    pub(super) fn wheel_source(&self) -> Result<Option<bool>> {
        let relative = self.sources.iter().any(|s| s.mask & RELATIVE != 0);
        #[cfg(windows)]
        let relative = relative || self.wheel.is_some();
        let media = self.sources.iter().any(|s| s.mask & MEDIA != 0);
        ensure!(relative || media, "No accessible keyboard wheel interface.");
        Ok((relative != media).then_some(media))
    }

    pub(super) fn pod_container(&self) -> Result<crate::catalog::ble::pod::InputId> {
        #[cfg(not(target_os = "macos"))]
        use crate::catalog::ble::pod::InputId;
        let mut identity = None;
        for source in &self.sources {
            #[cfg(not(target_os = "macos"))]
            let info = source.device.get_device_info()?;
            #[cfg(windows)]
            let id = InputId::Container(crate::catalog::devnode::interface_container(
                info.path().to_str()?,
            )?);
            #[cfg(target_os = "linux")]
            let id = InputId::address(
                info.serial_number()
                    .context("No Bluetooth address on this HID interface")?,
            )?;
            #[cfg(target_os = "macos")]
            let id = source.device.pod_identity()?;
            ensure!(
                identity.is_none_or(|v| v == id),
                "More than one Control Pod. Connect one at a time."
            );
            identity = Some(id);
        }
        identity.context("Missing Control Pod input interface")
    }
    fn available(&self) -> u16 {
        self.sources.iter().fold(0, |mask, s| mask | s.mask)
    }
    // A media usage can identify a click in the passive test. It cannot
    // prove the device switched to reporting a private Razer key.
    pub(super) fn missing_key_report(&self, code: u8) -> Option<&'static str> {
        let available = self.available();
        if available & SPECIAL == 0 {
            Some(
                "This device did not expose its Razer key report. Use USB or its receiver and close other device software.",
            )
        } else if reports::media(code).is_some() && available & MEDIA == 0 {
            Some("Cannot check for a second media action on this connection.")
        } else {
            None
        }
    }

    pub(super) fn require_simultaneous_keys(&self) -> Result<()> {
        // Ordinary DKM arrays have at least 15 entries. The two legacy
        // mouse protocols also allow a single entry, which cannot report
        // a modifier and its target in the same snapshot.
        ensure!(
            self.sources
                .iter()
                .filter_map(|s| s.mouse_keys.as_ref())
                .all(reports::MouseKeys::simultaneous),
            "This connection cannot report two special keys held together. Use a shortcut to hold Hypershift."
        );
        Ok(())
    }

    pub(super) fn require_vendor(&self, trigger: Trigger) -> Result<()> {
        let available = self.available();
        match trigger {
            Trigger::Dynamic(_) => ensure!(
                available & DYNAMIC != 0,
                "Could not read Switchblade keys on USB interface 1. Close other Switchblade applications and check access."
            ),
            Trigger::Special(code) => {
                if let Some(reason) = self.missing_key_report(code) {
                    anyhow::bail!(reason)
                }
            }
            Trigger::Stick(_) => ensure!(
                self.switches || available & AXES != 0,
                "This device did not expose its digital thumbstick report. Check the USB connection."
            ),
            Trigger::Volume { .. } => (),
            Trigger::Keypad(_) => ensure!(self.switches, "Unsupported keypad"),
            Trigger::Pod(_) => ensure!(
                available & POD != 0,
                "Missing the Control Pod gesture report. Check the Bluetooth connection and command mode."
            ),
            Trigger::Cooling(_) => ensure!(
                available & COOLING != 0,
                "The cooling pad did not expose its button report. Check the USB connection."
            ),
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn take_wheel(&mut self, pid: u16, passthrough: bool) -> Result<(Device, bool)> {
        let i = self
            .sources
            .iter()
            .position(|s| s.mask == RELATIVE && s.pan.is_some())
            .context(
                "This keyboard does not expose a dedicated wheel. Its controls are unchanged.",
            )?;
        let pan = self.sources[i]
            .pan
            .context("Unknown keyboard wheel layout")?;
        // Never take the native wheel away when the app cannot relay
        // its unassigned direction or a horizontal detent.
        if passthrough || pan {
            ensure!(
                objc2_core_graphics::CGPreflightPostEventAccess(),
                "To send local shortcuts, request Accessibility in Settings → Devices."
            );
        }
        let source = self.sources.remove(i);
        Ok((source.device.seize_wheel(pid)?, pan))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn hidraw(&self, media: bool) -> Result<std::path::PathBuf> {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf};
        let mask = if media { MEDIA } else { RELATIVE };
        let source = self
            .sources
            .iter()
            .find(|s| s.mask & mask != 0)
            .context("Wheel input is no longer connected")?;
        let info = source.device.get_device_info()?;
        Ok(PathBuf::from(OsStr::from_bytes(info.path().to_bytes())))
    }

    #[cfg(windows)]
    pub(super) fn has_wheel(&self) -> bool {
        self.wheel.is_some()
    }

    pub(super) fn open(pid: u16, triggers: impl Iterator<Item = Trigger>) -> Result<Self> {
        let wanted = triggers.fold(0, |m, t| m | t.wanted());
        ensure!(
            (wanted & DYNAMIC == 0 && !crate::catalog::switchblade::supported(pid))
                || (wanted == DYNAMIC && crate::catalog::switchblade::supported(pid)),
            "Invalid Switchblade key source"
        );
        if super::keypad::supported(pid) {
            ensure!(
                super::supported(pid) && matches!(wanted, 0 | AXES),
                "Unsupported keypad input"
            );
            // No passive keyboard subscription. The four switches are
            // acquired together after successful output preflight.
            return Ok(Self {
                sources: Vec::new(),
                switches: true,
                #[cfg(windows)]
                wheel: None,
            });
        }
        let accepts = |d: &[u8]| {
            let bits = mask(wanted, d);
            if wanted & SPECIAL != 0 && reports::MouseKeys::layout(pid, d).is_some() {
                bits | SPECIAL
            } else {
                bits
            }
        };
        #[cfg(target_os = "macos")]
        let devices = Device::open(pid, |desc| report_ids(accepts(desc)))?;
        #[cfg(windows)]
        let devices = open(pid, accepts)?;
        #[cfg(target_os = "linux")]
        let devices = if wanted == SPECIAL && reports::legacy_mouse(pid) {
            super::dpi::open(pid)?
        } else {
            open(pid, accepts)?
        };
        let mut sources = Vec::new();
        let mut seen = 0;
        for (device, desc) in devices {
            let bits = accepts(&desc);
            ensure!(
                seen & bits == 0,
                "Multiple matching input interfaces. Connect a single device of this model."
            );
            ensure!(
                bits & RELATIVE == 0 || bits == RELATIVE,
                "Ambiguous wheel report"
            );
            seen |= bits;
            sources.push(Source {
                device,
                mask: bits,
                mouse_keys: reports::MouseKeys::layout(pid, &desc),
                media: wheel::consumer(&desc).filter(|_| bits & MEDIA != 0),
                relative: wheel::relative(&desc).filter(|_| bits & RELATIVE != 0),
                #[cfg(target_os = "macos")]
                pan: wheel::dedicated(&desc),
            });
        }
        #[cfg(windows)]
        let wheel = if wanted & RELATIVE != 0 && seen & RELATIVE == 0 {
            match super::raw_wheel::Wheel::open(pid) {
                Ok(w) => Some(w),
                Err(e) if seen == 0 => return Err(e),
                Err(_) => None,
            }
        } else {
            None
        };
        #[cfg(windows)]
        let available = seen != 0 || wheel.is_some();
        #[cfg(not(windows))]
        let available = seen != 0;
        ensure!(
            available,
            "No compatible input reports available. Check the connection, device mode and input permissions."
        );
        Ok(Self {
            sources,
            switches: false,
            #[cfg(windows)]
            wheel,
        })
    }

    pub(super) fn drain(
        &mut self,
        eight: bool,
        mut consume: impl FnMut(Signal, Sample<'_>) -> Result<()>,
    ) -> Result<()> {
        #[cfg(windows)]
        if let Some(wheel) = &mut self.wheel {
            for _ in 0..32 {
                let Some(delta) = wheel.read()? else { break };
                consume(Signal::Wheel, Sample::Pulse(delta))?;
            }
        }
        let mut buf = [0; 256];
        for s in &self.sources {
            for _ in 0..64 {
                #[cfg(target_os = "macos")]
                let n = s.device.read(&mut buf)?;
                #[cfg(not(target_os = "macos"))]
                let n = s
                    .device
                    .read_timeout(&mut buf, 0)
                    .context("Lost the device input interface")?;
                if n == 0 {
                    break;
                }
                let data = buf.get(..n).context("Invalid device input")?;
                if let Some(layout) = &s.relative {
                    if let Some(v) = layout.decode(data).filter(|v| *v != 0) {
                        consume(Signal::Wheel, Sample::Pulse(v))?;
                    }
                } else if s.mask & (SPECIAL | DYNAMIC) != 0 && data[0] == 4 {
                    let keys = match &s.mouse_keys {
                        Some(layout) => layout.decode(data),
                        None => key_report(s.mask, data),
                    }
                    .context("Unexpected special-key report")?;
                    consume(Signal::Special, Sample::Keys(keys))?;
                } else if s.mask & POD != 0 && data[0] == 1 {
                    if let Some(gesture) = pod::decode(data) {
                        consume(Signal::Pod, Sample::Pod(gesture))?;
                    }
                } else if s.mask & COOLING != 0 && data[0] == 5 {
                    if let Some(button) = cooling::decode(data) {
                        consume(Signal::Cooling, Sample::Cooling(button))?;
                    }
                } else if s.mask & AXES != 0 && data[0] == 11 {
                    let dirs =
                        stick::decode_all(data, eight).context("Unexpected thumbstick report")?;
                    consume(Signal::Stick, Sample::Dirs(dirs))?;
                } else if let Some(layout) = &s.media
                    && let Some(usage) = layout.decode(data)
                {
                    consume(Signal::Consumer, Sample::Media(usage))?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Sample<'a> {
    Cooling(cooling::Button),
    Pod(pod::Gesture),
    Media(i8),
    Pulse(i8),
    Button(u8, bool),
    // Boot and extended reports can press the modifier and its target
    // together. Keep these edges in the same frame until dispatch.
    KeypadFrame {
        changed: u32,
        held: u32,
        dirs: Option<[Option<&'static str>; 2]>,
    },
    Keys(&'a [u8]),
    Dirs([Option<&'static str>; 2]),
}
impl Sample<'_> {
    pub(super) fn for_input(self, kind: Signal, trigger: Trigger) -> Option<(Signal, Self)> {
        let Self::KeypadFrame {
            changed,
            held,
            dirs,
        } = self
        else {
            return Some((kind, self));
        };
        if kind != Signal::Keypad {
            return None;
        }
        match trigger {
            Trigger::Keypad(i) if changed & (1 << i) != 0 => {
                Some((kind, Self::Button(i, held & (1 << i) != 0)))
            }
            Trigger::Stick(_) => Some((Signal::Stick, Self::Dirs(dirs?))),
            _ => None,
        }
    }
    pub(super) fn pressed(self, trigger: Trigger) -> Option<bool> {
        Some(match (self, trigger) {
            (Self::Media(n), Trigger::Volume { increment, .. }) => {
                n == if increment { 1 } else { -1 }
            }
            (Self::Pulse(n), Trigger::Volume { up, .. }) => (n > 0) == up,
            (Self::Media(n), Trigger::Special(code)) => n == reports::media(code)?,
            (Self::Media(n), Trigger::Pod(gesture)) => n == gesture.media()?.0,
            (Self::Pod(g), Trigger::Pod(gesture)) if g == gesture => true,
            (Self::Keys(keys), Trigger::Special(code)) => keys.contains(&code),
            // Switchblade sends one key code followed by padding. 04 00
            // releases it. Other report-4 controls are not key snapshots.
            (Self::Keys(keys), Trigger::Dynamic(code)) => match *keys.first()? {
                0 => false,
                active @ 0x50..=0x59 => active == code,
                _ => return None,
            },
            (Self::Button(button, pressed), Trigger::Keypad(id)) if button == id => pressed,
            (Self::Cooling(button), Trigger::Cooling(id)) if button == id => true,
            (Self::Dirs(dirs), Trigger::Stick(id)) => dirs.contains(&Some(id)),
            _ => return None,
        })
    }
}

/// Accept only the calibration result on a magnetic keyboard. Text,
/// media usages and other notifications never leave this interface.
pub struct MagneticInput(Device);
fn magnetic_mask(desc: &[u8]) -> u16 {
    if reports::private_report(desc, 5, |len| (4..=63).contains(&len), true) {
        1 << 5
    } else {
        0
    }
}
use crate::catalog::onboard::actuation::magnetic::Mark;
fn key_status(data: &[u8]) -> Option<(u8, Mark)> {
    if data.len() > 64 {
        return None;
    }
    let [5, 128, id @ 1..=254, state, status, ..] = *data else {
        return None;
    };
    Some((
        id,
        match (state, status) {
            (2, _) => Mark::Down,
            (1, 1) => Mark::Good,
            (1, 0) => Mark::Failed,
            _ => return None,
        },
    ))
}
impl MagneticInput {
    pub fn open(pid: u16) -> Result<Self> {
        ensure!(
            matches!(pid, 756 | 757),
            "No magnetic switch notification on this connection"
        );
        #[cfg(target_os = "macos")]
        let mut list = Device::open(pid, magnetic_mask)?;
        #[cfg(not(target_os = "macos"))]
        let mut list = open(pid, magnetic_mask)?;
        ensure!(list.len() <= 1, "Connect only one keyboard of this model");
        Ok(Self(list.pop().context("The switch calibration notification is unavailable. Check USB and HID permissions.")?.0))
    }
    pub fn read(&self) -> Result<Option<(u8, Mark)>> {
        let mut buf = [0; 256];
        for _ in 0..128 {
            #[cfg(target_os = "macos")]
            let n = self.0.read(&mut buf)?;
            #[cfg(not(target_os = "macos"))]
            let n = self.0.read_timeout(&mut buf, 0)?;
            if n == 0 {
                return Ok(None);
            }
            if let Some(found) = key_status(&buf[..n]) {
                return Ok(Some(found));
            }
        }
        anyhow::bail!("Keyboard notifications are arriving too quickly. Try again.")
    }
}
#[test]
fn magnetic_switch_status_ignores_unrelated_keys_and_shared_reports() {
    assert_eq!(key_status(&[5, 128, 31, 1, 1]), Some((31, Mark::Good)));
    assert_eq!(key_status(&[5, 128, 59, 2, 0]), Some((59, Mark::Down)));
    assert_eq!(key_status(&[5, 128, 127, 1, 0]), Some((127, Mark::Failed)));
    for frame in [
        [9, 128, 31, 1, 1],
        [5, 128, 255, 1, 1],
        [5, 128, 0, 2, 0],
        [5, 10, 31, 1, 1],
        [5, 128, 31, 0, 2],
    ] {
        assert!(key_status(&frame).is_none());
    }
}

mod stand;
pub use stand::{StandEvent, StandInput};
mod taps;
pub use taps::{TapGesture, TapInput};

/// Notification collection on speakers with a dedicated PC output switch.
/// Do not interpret Consumer Control, volume, mute, or keyboard reports.
pub struct SpeakerInput(Device);

fn speaker_mask(desc: &[u8]) -> u16 {
    if reports::private_report(desc, 5, |len| (2..=63).contains(&len), true) {
        1 << 5
    } else {
        0
    }
}

fn switch_report(data: &[u8]) -> bool {
    matches!(data, [5, 18, _, ..]) && data.len() <= 64
}

impl SpeakerInput {
    pub fn open(pid: u16) -> Result<Self> {
        ensure!(
            crate::catalog::levels::outputs::supported(pid),
            "No playback switch on this device."
        );
        #[cfg(target_os = "macos")]
        let mut devices = Device::open(pid, speaker_mask)?;
        #[cfg(not(target_os = "macos"))]
        let mut devices = open(pid, speaker_mask)?;
        ensure!(devices.len() <= 1, "Connect one USB speaker of this model.");
        Ok(Self(devices.pop().context("Speaker notification report unavailable. Check the USB connection and HID permissions.")?.0))
    }
    pub fn switched(&self) -> Result<bool> {
        let mut buf = [0; 256];
        let mut result = false;
        for _ in 0..32 {
            #[cfg(target_os = "macos")]
            let n = self.0.read(&mut buf)?;
            #[cfg(not(target_os = "macos"))]
            let n = self.0.read_timeout(&mut buf, 0)?;
            if n == 0 {
                break;
            }
            result |= switch_report(&buf[..n]);
        }
        Ok(result)
    }
}

mod blade;
pub(in crate::catalog) use blade::BladeInput;

pub struct TravelInput(Device);
fn travel_mask(desc: &[u8]) -> u16 {
    if reports::private_report(desc, 11, |len| matches!(len, 45 | 47 | 63), true) {
        1 << 11
    } else {
        0
    }
}
fn keypad_travel_mask(desc: &[u8]) -> u16 {
    if reports::private_report(desc, 6, |len| matches!(len, 20..=23 | 31 | 63), true) {
        1 << 6
    } else {
        0
    }
}
fn legacy_travel_mask(desc: &[u8]) -> u16 {
    if reports::private_report(desc, 7, |len| matches!(len, 22 | 23 | 31 | 63), true) {
        1 << 7
    } else {
        0
    }
}
impl TravelInput {
    pub fn open(pid: u16) -> Result<Self> {
        ensure!(
            crate::game_keys::pad::supported(pid),
            "No analogue report on this keyboard"
        );
        let travel_mask: fn(&[u8]) -> u16 = if pid == 0x244 {
            keypad_travel_mask
        } else if crate::catalog::onboard::actuation::legacy(pid) {
            legacy_travel_mask
        } else {
            travel_mask
        };
        #[cfg(target_os = "macos")]
        let mut devices = Device::open(pid, travel_mask)?;
        #[cfg(not(target_os = "macos"))]
        let mut devices = open(pid, travel_mask)?;
        ensure!(
            devices.len() <= 1,
            "Connect only one keyboard of this model"
        );
        Ok(Self(devices.pop().context("No compatible analogue report. Check the USB connection and device permissions.")?.0))
    }
    pub fn read(&self, buf: &mut [u8; 256]) -> Result<usize> {
        #[cfg(target_os = "macos")]
        let n = self.0.read(buf)?;
        #[cfg(not(target_os = "macos"))]
        let n = self.0.read_timeout(buf, 0)?;
        Ok(n)
    }
}

/// Read just the calibration acknowledgement and sensor quality reports on
/// the selected device. Do not consume desktop motion or mouse buttons.
pub struct SurfaceInput(Vec<(Device, u16)>);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceEvent {
    Status(u8),
    Quality(u8, u8),
}
fn surface_mask(desc: &[u8]) -> u16 {
    let has = |id| reports::private_report(desc, id, |n| (2..=63).contains(&n), true);
    u16::from(has(5)) | (u16::from(has(90)) << 1)
}
fn surface_event(mask: u16, data: &[u8]) -> Option<SurfaceEvent> {
    if data.len() > 64 {
        return None;
    }
    match *data {
        [5, 10, event @ 0..=6, ..] if mask & 1 != 0 => Some(SurfaceEvent::Status(event)),
        [90, z, q, ..] if mask & 2 != 0 => Some(SurfaceEvent::Quality(z, q)),
        _ => None,
    }
}
impl SurfaceInput {
    pub fn open(pid: u16, laser: bool) -> Result<Self> {
        #[cfg(target_os = "macos")]
        let iter = Device::open(pid, surface_mask)?;
        #[cfg(not(target_os = "macos"))]
        let iter = open(pid, surface_mask)?;
        let mut combined = 0;
        let mut devices = vec![];
        for (dev, desc) in iter {
            let mask = surface_mask(&desc);
            ensure!(
                combined & mask == 0,
                "Connect one mouse of this model to calibrate."
            );
            combined |= mask;
            devices.push((dev, mask));
        }
        ensure!(
            combined & 1 != 0,
            "Calibration notifications are unavailable. Check the USB connection and HID permissions."
        );
        ensure!(
            !laser || combined & 2 != 0,
            "This connection does not expose the laser's height and quality samples. Use a saved calibration from this mouse."
        );
        Ok(Self(devices))
    }
    pub fn drain(&self, mut consume: impl FnMut(SurfaceEvent)) -> Result<()> {
        let mut buf = [0u8; 256];
        for (dev, mask) in &self.0 {
            for _ in 0..128 {
                #[cfg(target_os = "macos")]
                let n = dev.read(&mut buf)?;
                #[cfg(not(target_os = "macos"))]
                let n = dev.read_timeout(&mut buf, 0)?;
                if n == 0 {
                    break;
                }
                if let Some(e) = surface_event(*mask, &buf[..n]) {
                    consume(e)
                }
            }
        }
        Ok(())
    }
}
#[cfg(test)]
#[test]
fn calibration_input_is_bound_to_its_private_report() {
    assert_eq!(surface_event(1, &[5, 10, 1]), Some(SurfaceEvent::Status(1)));
    assert_eq!(
        surface_event(2, &[90, 8, 13]),
        Some(SurfaceEvent::Quality(8, 13))
    );
    for packet in [
        &[5, 11, 1][..],
        &[5, 10, 9],
        &[9, 10, 1],
        &[90, 1],
        &[77, 0, 1],
        &[4, 10, 1],
        &[5, 10],
    ] {
        assert_eq!(surface_event(3, packet), None);
    }
    assert_eq!(surface_event(1, &[90, 8, 3]), None);
    assert_eq!(surface_event(2, &[5, 10, 0]), None);
}

#[cfg(test)]
mod travel_tests {
    use super::*;
    #[test]
    fn switchblade_accepts_only_private_key_reports() {
        let desc = [
            5, 1, 9, 0, 0xa1, 1, 0x85, 4, 9, 3, 0x75, 8, 0x95, 15, 0x81, 0, 0xc0,
        ];
        let trigger = Trigger::Dynamic(0x50);
        assert_eq!(mask(trigger.wanted(), &desc), DYNAMIC);
        assert_eq!(report_ids(mask(trigger.wanted(), &desc)), 1 << 4);
        assert_eq!(report_ids(SPECIAL | MEDIA), (1 << 4) | (1 << 2));
        assert_eq!(report_ids(0), 0);
        let mut short = desc;
        short[13] = 7;
        assert_eq!(mask(trigger.wanted(), &short), DYNAMIC);
        assert_eq!(mask(Trigger::Special(0x50).wanted(), &short), 0);
        assert!(key_report(SPECIAL, &[4; 8]).is_none());
        assert!(key_report(DYNAMIC, &[1; 8]).is_none());
        for len in 0..=48 {
            assert_eq!(
                key_report(DYNAMIC, &vec![4; len]).is_some(),
                matches!(len, 8 | 16)
            );
        }
        for (offset, byte) in [(3, 6), (7, 1), (9, 4), (11, 16), (13, 21)] {
            let mut bad = desc;
            bad[offset] = byte;
            assert_eq!(mask(trigger.wanted(), &bad), 0);
        }
        assert_eq!(Sample::Media(-1).pressed(trigger), None);
        assert_eq!(Sample::Keys(&[0x50, 0]).pressed(trigger), Some(true));
        assert_eq!(Sample::Keys(&[0x51, 0x50]).pressed(trigger), Some(false));
        assert_eq!(Sample::Keys(&[0x00, 0x50]).pressed(trigger), Some(false));
        assert_eq!(Sample::Keys(&[0x60, 0x50]).pressed(trigger), None);
        assert_eq!(Sample::Keys(&[]).pressed(trigger), None);
        assert_eq!(
            Sample::Media(-1).pressed(Trigger::Special(0x50)),
            Some(true)
        );
    }
    #[test]
    fn switch_ignores_other_events_and_collections() {
        let mut desc = [
            5, 1, 9, 0, 0xa1, 1, 0x85, 5, 9, 3, 0x75, 8, 0x95, 15, 0x81, 0, 0xc0,
        ];
        assert_eq!(speaker_mask(&desc), 1 << 5);
        desc[3] = 6;
        assert_eq!(speaker_mask(&desc), 0);
        desc[3] = 0;
        desc[7] = 2;
        assert_eq!(speaker_mask(&desc), 0);
        assert!(switch_report(&[5, 18, 1, 0]));
        for bad in [&[5, 18][..], &[5, 20, 0], &[1, 18, 0], &[5, 17, 0]] {
            assert!(!switch_report(bad));
        }
    }
    #[test]
    fn analog_keypad_descriptor_checks_usage_page_size_and_id() {
        let mut desc = [
            5, 1, 9, 0, 0xa1, 1, 0x85, 6, 9, 3, 0x75, 8, 0x95, 20, 0x81, 0, 0xc0,
        ];
        assert_eq!(keypad_travel_mask(&desc), 1 << 6);
        desc[13] = 19;
        assert_eq!(keypad_travel_mask(&desc), 0);
        desc[13] = 20;
        desc[3] = 6;
        assert_eq!(keypad_travel_mask(&desc), 0);
    }
    #[test]
    fn analogue_input_is_selected_by_descriptor_not_just_id() {
        let mut desc = [
            5, 1, 9, 0, 0xa1, 1, 0x85, 11, 9, 3, 0x75, 8, 0x95, 47, 0x81, 0, 0xc0,
        ];
        assert_eq!(travel_mask(&desc), 1 << 11);
        desc[3] = 6;
        assert_eq!(travel_mask(&desc), 0);
        desc[3] = 0;
        desc[7] = 4;
        assert_eq!(travel_mask(&desc), 0);
        desc[7] = 11;
        desc[13] = 15;
        assert_eq!(travel_mask(&desc), 0);
    }
}
