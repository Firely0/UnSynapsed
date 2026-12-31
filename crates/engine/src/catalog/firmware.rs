//! Manual firmware checks. The worker only reads registered version reports.
//! The separate network lookup gets a model ID, never a serial or USB path.
use super::{
    Control, Link, PRODUCTS, Product, audio, camera, gamepad, hanbo, mixer, onboard, sound, stream,
};
use crate::model::{BASE, MOUSE, ROUTES};
use crate::pairing::radio;
use anyhow::{Context, Result, ensure};
use std::fmt;

pub mod publication;
mod seat;

const PRODUCT_HOST: &str = "https://apps.razer.com/synapse/products";

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Version([u16; 4]);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d] = self.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

impl Version {
    pub fn reported(bytes: [u8; 4]) -> Option<Self> {
        (bytes != [0; 4] && bytes != [255; 4]).then(|| Self(bytes.map(u16::from)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub pid: u16,
    pub via: Option<u16>,
}

/// Components the selected route can actually ask for. These match the
/// fields in Installed. A physical receiver need not have a receiver GET.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub device: bool,
    pub receiver: bool,
    pub stream: bool,
}

#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    pub device: Option<Version>,
    pub receiver: Option<Version>,
    // Loupedeck reports only three fields. Never add an imaginary fourth
    // number or compare it with Synapse's four-field versions.
    pub stream: Option<[u8; 3]>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Component {
    Device([u8; 4]),
    Receiver([u8; 4]),
    Stream([u8; 3]),
}

// Direct USB devices with their own interrupt, serial or camera transport.
// Each reads only the component already available.
enum Direct {
    KittyBluetooth,
    Cooler,
    Headset,
    Capture,
    Kraken(u16),
    Camera(u16),
    Stream(u16),
}

impl Direct {
    fn for_pid(pid: u16) -> Option<Self> {
        match pid {
            hanbo::PID => Some(Self::Cooler),
            super::ble::KITTY_V3 => Some(Self::KittyBluetooth),
            sound::MXIC_FIRMWARE_PID => Some(Self::Headset),
            sound::RIPSAW_HD => Some(Self::Capture),
            _ if sound::wired::registered(pid) => Some(Self::Kraken(pid)),
            _ if camera::firmware_supported(pid) => Some(Self::Camera(pid)),
            _ if stream::known(pid) => Some(Self::Stream(pid)),
            _ => None,
        }
    }

    fn read(self) -> Result<Component> {
        match self {
            Self::Cooler => hanbo::firmware().map(Component::Device),
            Self::KittyBluetooth => super::ble::kitty_v3_firmware().map(Component::Device),
            Self::Headset => sound::firmware(),
            Self::Capture => sound::ripsaw_firmware().map(Component::Device),
            Self::Kraken(pid) => sound::wired::firmware(pid).map(Component::Device),
            Self::Camera(pid) => camera::firmware(pid).map(Component::Device),
            Self::Stream(pid) => stream::firmware(pid).map(Component::Stream),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Protocol {
    Standard { tx: u8, receiver: bool },
    Usb25(u8),
    Audio,
    Controller,
    Mixer,
    Seat,
}

// Reuse the catalog's transaction addresses. A receiver can have a
// separate firmware version, but a shared dock is always its own product.
fn protocol(p: &Product) -> Option<Protocol> {
    if p.bluetooth || !matches!(p.variant, "Main" | "Receiver" | "USB") {
        return None;
    }
    if audio::firmware::supported(p.pid) || audio::firmware::dongle_supported(p.pid) {
        return Some(Protocol::Audio);
    }
    if gamepad::firmware_supported(p.pid) {
        return Some(Protocol::Controller);
    }
    if p.pid == mixer::PID {
        return Some(Protocol::Mixer);
    }
    if seat::supported(p.pid) && p.variant == "Main" && p.interface == Some(0) {
        return Some(Protocol::Seat);
    }
    if p.interface.is_none() && !p.dedicated() {
        return None;
    }
    // The four pairing masters use the receiver endpoint, never the
    // mouse or keyboard endpoint. Product 207 (HyperFlux V2) selects
    // rzDevice25LinkerMultiDevices.2b9906f7d3ec1505379e.js, which sets
    // the top three bits except for scan and pairing (00/46 and 00/41).
    if p.variant == "Main"
        && matches!(
            (p.pid, p.interface),
            (0x00a4 | 0x00b3 | 0x00cf, Some(0)) | (crate::model::DOCK, None)
        )
    {
        return Some(Protocol::Usb25(BASE));
    }
    // Each listed product's Synapse middleware calls the rzDevice25
    // implementation of getExtendedFirmwareVersion on its USB interface.
    // The initial transaction is 0, command [4, 0, 135]. No dock GET.
    // Sources are apps.razer.com/synapse/products/{decimal PID}/mw/:
    // keyboard 689 loads chunks 6737, 1694 and 3689. Direct mats,
    // stands and chassis use the equivalent 5380, 6120 or 6259 path.
    // Firefly, Glitter USB, PWM and Core X V2 (3072, 3871, 3900, 3921)
    // inherit this GET in chunks 5934, 9045, 1144 and 2016 respectively.
    if p.variant == "Main"
        && matches!(
            (p.pid, p.interface),
            (
                0x7e | 0xc00 | 0xc01 | 0xc02 | 0xc04 | 0xc05 | 0xc06 | 0xc08,
                Some(0)
            ) | (
                0xf08
                    | 0xf0d
                    | 0xf1d
                    | 0xf1f
                    | 0xf20
                    | 0xf21
                    | 0xf26
                    | 0xf27
                    | 0xf2b
                    | 0xf3c
                    | 0xf51
                    | 0xf59
                    | 0xf5c,
                Some(0)
            ) | (0x517 | 0x518, Some(1))
                | (
                    0x23e | 0x2b1 | 0xa23 | 0xf09 | 0xf13 | 0xf17 | 0xf1a | 0xf6a,
                    Some(2)
                )
        )
    {
        return Some(Protocol::Usb25(0));
    }
    let tx = match p.family {
        "Mouse" if p.dedicated() => MOUSE,
        "Mouse" => p.controls.iter().find_map(|c| match c {
            Control::Dpi { tx, .. } => Some(*tx),
            _ => None,
        })?,
        "Keyboard" | "Keypad" => {
            let tx = onboard::spec(p.pid).map(|s| s.tx).or_else(|| {
                p.controls.iter().find_map(|c| match c {
                    Control::Brightness { tx, .. } => Some(*tx),
                    _ => None,
                })
            })?;
            tx | 0x1f
        }
        "Laptop" => MOUSE,
        "Accessory" if matches!(p.pid, 0xf43 | 0xf52) => MOUSE,
        _ => return None,
    };
    // The keyboard modules opt in via hasDockExtended. A mouse's
    // independent receiver, when present, exposes getDockExtendedFirmwareVersion.
    let receiver = p.mouse_receiver() || matches!(p.pid, 0x2b4 | 0x2d2);
    Some(Protocol::Standard { tx, receiver })
}

/// A layer diagnostic needs only the mouse firmware. The profile and
/// firmware transaction IDs can differ even on the same USB interface.
pub(super) fn diagnostic_mouse_version(link: &mut Link) -> Option<Version> {
    let Protocol::Standard { tx, .. } = protocol(PRODUCTS.get(&link.pid)?)? else {
        return None;
    };
    Version::reported(standard(link, tx, 0x87).ok()?)
}

pub(super) fn standard(link: &mut Link, tx: u8, command: u8) -> Result<[u8; 4]> {
    let data = link.request(tx, 0, command, 4, &[])?;
    data.try_into().ok().context("Incomplete firmware version")
}

fn query(link: &mut Link, protocol: Protocol, via: Option<u16>) -> Result<Installed> {
    let pid = link.pid;
    let remote = via.is_some();
    let mut installed = Installed::default();
    let mut errors = vec![];
    let mut read = |reply: Result<[u8; 4]>| match reply {
        Ok(bytes) => Version::reported(bytes),
        Err(e) => {
            errors.push(e.to_string());
            None
        }
    };
    match protocol {
        Protocol::Seat => {
            ensure!(!remote, "Unsupported connection");
            return seat::read(link);
        }
        Protocol::Usb25(tx) => {
            ensure!(
                !remote && link.io.paired_receiver().is_none(),
                "Unsupported connection"
            );
            installed.device = read(standard(link, tx, 0x87));
        }
        Protocol::Mixer => {
            ensure!(!remote, "Connect the mixer directly by USB.");
            installed.device = read(mixer::firmware(link));
        }
        Protocol::Controller => {
            ensure!(
                !remote,
                "Connect the controller directly by USB to check its firmware."
            );
            installed.device = read(gamepad::firmware(link));
        }
        Protocol::Audio => {
            ensure!(
                !remote || !audio::firmware::local_only(pid),
                "Unsupported connection"
            );
            if audio::firmware::supported(pid) {
                installed.device = read(audio::firmware::read(link));
            }
            if !remote && audio::firmware::dongle_supported(pid) {
                installed.receiver = read(audio::firmware::read_dongle(link));
            }
        }
        Protocol::Standard { tx, receiver } => {
            installed.device = read(standard(link, tx, 0x87));
            if receiver && !remote {
                installed.receiver = read(standard(link, tx, 0x93));
            }
        }
    }
    if installed.device.is_none() && installed.receiver.is_none() {
        anyhow::bail!(
            "{}",
            errors
                .first()
                .map(String::as_str)
                .unwrap_or("No usable version returned by the device")
        );
    }
    Ok(installed)
}

/// Use the already opened mouse or dock in a read-only diagnostic. Only
/// issue its registered standard GETs, with no scan or network lookup.
pub(crate) fn diagnostic_versions(link: &mut Link) -> Installed {
    let Some(kind @ (Protocol::Standard { .. } | Protocol::Usb25(BASE))) =
        PRODUCTS.get(&link.pid).and_then(protocol)
    else {
        return Installed::default();
    };
    let via = link.io.paired_receiver().map(|(pid, _)| pid);
    query(link, kind, via).unwrap_or_default()
}

impl Target {
    pub fn accepts_unit(self, unit: super::units::Unit) -> bool {
        unit.pid == self.transport()
            && if self.pid == super::ble::KITTY_V3 {
                self.via.is_none() && unit.bluetooth
            } else {
                !unit.bluetooth
            }
    }

    /// A receiver child has no USB arrival of its own. This also covers
    /// dedicated mouse routes that aren't part of the catalog radio map.
    pub fn transport(self) -> u16 {
        self.via.unwrap_or(self.pid)
    }

    pub fn device_label(self) -> &'static str {
        // The listing belongs to the base model even when viewed from a
        // Bluetooth entry that cannot read the USB receiver itself.
        let model = PRODUCTS.get(&self.pid).map_or(self.pid, |p| p.model);
        if audio::firmware::receiver_listing(model) {
            "USB receiver"
        } else {
            "Device"
        }
    }

    pub fn has_receiver(self) -> bool {
        self.via.is_none()
            && (matches!(self.pid, sound::MXIC_FIRMWARE_PID | 0x570 | 0xf66)
                || seat::supported(self.pid)
                || audio::firmware::dongle_supported(self.pid)
                || PRODUCTS
                    .get(&self.pid)
                    .is_some_and(|p| p.variant == "Receiver" || p.mouse_receiver()))
    }

    pub fn readable(self) -> bool {
        let fields = self.fields();
        fields.device || fields.receiver || fields.stream
    }

    pub fn fields(self) -> Fields {
        let local = self.via.is_none();
        if let Some(direct) = Direct::for_pid(self.pid) {
            return Fields {
                device: local && !matches!(direct, Direct::Stream(_)),
                receiver: local && matches!(direct, Direct::Headset),
                stream: local && matches!(direct, Direct::Stream(_)),
            };
        }
        let (device, receiver) = match PRODUCTS.get(&self.pid).and_then(protocol) {
            None => (false, false),
            Some(Protocol::Mixer | Protocol::Controller | Protocol::Usb25(_)) => (local, false),
            Some(Protocol::Seat) => (local, local),
            Some(Protocol::Audio) => (
                (local || !audio::firmware::local_only(self.pid))
                    && audio::firmware::supported(self.pid),
                local && audio::firmware::dongle_supported(self.pid),
            ),
            Some(Protocol::Standard { receiver, .. }) => (true, local && receiver),
        };
        Fields {
            device,
            receiver,
            stream: false,
        }
    }

    pub fn read(self, usb: &[u16], radios: &radio::Routes) -> Result<Installed> {
        let p = PRODUCTS.get(&self.pid).context("Unknown firmware target")?;
        ensure!(self.readable(), "This connection does not report firmware");
        if let Some(reader) = Direct::for_pid(self.pid) {
            ensure!(
                usb.contains(&self.pid) && !radios.contains_key(&self.pid),
                "USB connection changed. Check again."
            );
            let checked = |raw| Version::reported(raw).context("No usable firmware version");
            let mut installed = Installed::default();
            match reader.read()? {
                Component::Device(raw) => installed.device = Some(checked(raw)?),
                Component::Receiver(raw) => installed.receiver = Some(checked(raw)?),
                Component::Stream(raw) => installed.stream = Some(raw),
            }
            return Ok(installed);
        }
        let kind = protocol(p).context("This connection does not report firmware")?;
        let mut link = if let Some(r) = ROUTES.iter().find(|r| {
            self.via == Some(r.pid)
                && r.paired().is_some()
                && r.model.cable().is_some_and(|c| c.pid == self.pid)
        }) {
            ensure!(
                usb.contains(&r.pid) && !r.model.direct_connection(usb),
                "Mouse connection changed. Check again."
            );
            let mut dock = Link::connect(r.id)?;
            dock.verify()?;
            dock
        } else {
            ensure!(
                self.via == radios.get(&self.pid).copied()
                    && (self.via.is_some() || usb.contains(&self.pid)),
                "Connection changed. Check again."
            );
            if p.dedicated() {
                radio::dedicated(self.pid, radios)?
            } else {
                radio::controls(self.pid, radios)?
            }
        };
        link.io = Box::new(crate::link::ReadOnly(link.io));
        query(&mut link, kind, self.via)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{ReadOnly, Transport};

    struct Reports {
        last: [u8; 90],
        tx: u8,
        device: Vec<u8>,
        receiver: Option<[u8; 4]>,
    }
    impl Transport for Reports {
        fn send(&mut self, report: &[u8; 90]) -> Result<()> {
            assert_eq!(report[1], self.tx);
            assert_eq!(&report[5..7], &[4, 0]);
            assert!(report[8..88].iter().all(|b| *b == 0));
            let version = match report[7] {
                0x87 => self.device.as_slice(),
                0x93 => self
                    .receiver
                    .as_ref()
                    .expect("Unexpected receiver request")
                    .as_slice(),
                _ => panic!("Unexpected command"),
            };
            self.last = *report;
            self.last[0] = 2;
            self.last[5] = version.len() as u8;
            self.last[8..8 + version.len()].copy_from_slice(version);
            self.last[88] = self.last[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.last)
        }
    }
    fn link(pid: u16, tx: u8, device: &[u8], receiver: Option<[u8; 4]>) -> Link {
        Link {
            pid,
            io: Box::new(ReadOnly(Box::new(Reports {
                last: [0; 90],
                tx,
                device: device.to_vec(),
                receiver,
            }))),
        }
    }

    #[test]
    fn direct_usb_versions_use_only_the_registered_device_query() -> Result<()> {
        for pid in [
            0x7e, 0x23e, 0x2b1, 0x517, 0x518, 0xa23, 0xc00, 0xc01, 0xc02, 0xc04, 0xc05, 0xc06,
            0xc08, 0xf08, 0xf09, 0xf0d, 0xf13, 0xf17, 0xf1a, 0xf1d, 0xf1f, 0xf20, 0xf21, 0xf26,
            0xf27, 0xf2b, 0xf3c, 0xf51, 0xf59, 0xf5c, 0xf6a,
        ] {
            let target = Target { pid, via: None };
            assert!(target.readable() && !target.has_receiver());
            let via = Some(crate::model::DOCK);
            assert!(!Target { pid, via }.readable());
            let protocol = protocol(&PRODUCTS[&pid]).unwrap();
            let mut usb = link(pid, 0, &[1, 2, 3, 4], None);
            let got = query(&mut usb, protocol, None)?;
            assert_eq!(got.device, Some(Version([1, 2, 3, 4])));
            assert!(got.receiver.is_none());
            assert!(query(&mut usb, protocol, via).is_err());
            for bad in [&[0; 4][..], &[255; 4], &[1, 2, 3], &[1; 5]] {
                assert!(query(&mut link(pid, 0, bad, None), protocol, None).is_err());
            }
        }
        // Shared, dual-link and wireless controllers must not
        // inherit this direct path from an interface or product family.
        for pid in [0x904, 0xa21, 0xf2c, 0xf64, 0x1400] {
            assert!(!Target { pid, via: None }.readable());
        }
        Ok(())
    }

    #[test]
    fn firmware_for_pairing_masters_never_addresses_a_mouse_or_keyboard() -> Result<()> {
        for &(pid, _) in crate::pairing::RECEIVERS {
            let direct = Target { pid, via: None };
            assert!(direct.readable() && !direct.has_receiver(), "{pid:04X}");
            let kind = protocol(&PRODUCTS[&pid]).unwrap();
            let mut master = link(pid, 0xff, &[1, 2, 3, 4], None);
            let expected = Some(Version([1, 2, 3, 4]));
            let observed = query(&mut master, kind, None)?;
            assert_eq!(observed.device, expected);
            assert!(observed.receiver.is_none());
            assert_eq!(diagnostic_versions(&mut master).device, expected);
            let via = Some(0x00a4);
            assert!(!Target { pid, via }.readable());
            assert!(query(&mut master, kind, via).is_err());
        }
        Ok(())
    }

    #[test]
    fn version_reads_keep_the_mouse_separate_from_the_dock_and_stock_receiver() -> Result<()> {
        let radio = protocol(&PRODUCTS[&0xe8]).unwrap();
        let mut usb = link(0xe8, 0x1f, &[1, 2, 3, 4], Some([9, 8, 7, 6]));
        let got = query(&mut usb, radio, None)?;
        assert_eq!(got.device, Some(Version([1, 2, 3, 4])));
        assert_eq!(got.receiver, Some(Version([9, 8, 7, 6])));
        let mut child = link(0xe8, 0x1f, &[0, 3, 1, 0], None);
        let got = query(&mut child, radio, Some(0xa4))?;
        assert_eq!(got.device, Some(Version([0, 3, 1, 0])));
        assert!(got.receiver.is_none());
        let mut dock = link(crate::model::DOCK, 0xff, &[1, 0, 6, 0], None);
        let got = query(
            &mut dock,
            protocol(&PRODUCTS[&crate::model::DOCK]).unwrap(),
            None,
        )?;
        assert_eq!(got.device, Some(Version([1, 0, 6, 0])));
        assert!(got.receiver.is_none());
        Ok(())
    }

    #[test]
    fn radio_only_mice_read_their_own_receiver_but_never_a_paired_dock() -> Result<()> {
        let mut count = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| p.variant == "Main" && p.mouse_receiver())
        {
            let kind = protocol(p).unwrap();
            let Protocol::Standard { tx, receiver: true } = kind else {
                panic!("Wrong firmware path for {}", p.name)
            };
            let direct = Target {
                pid: p.pid,
                via: None,
            };
            assert!(direct.has_receiver());
            let got = query(
                &mut link(p.pid, tx, &[1, 2, 3, 0], Some([2, 0, 1, 0])),
                kind,
                None,
            )?;
            assert_eq!(got.receiver, Some(Version([2, 0, 1, 0])));
            let via = Some(crate::model::DOCK);
            assert!(!Target { via, ..direct }.has_receiver());
            let got = query(&mut link(p.pid, tx, &[1, 2, 3, 0], None), kind, via)?;
            assert_eq!(got.receiver, None);
            count += 1;
        }
        assert_eq!(count, 12);
        Ok(())
    }

    #[test]
    fn incomplete_or_missing_versions_are_never_treated_as_zero() {
        let p = protocol(&PRODUCTS[&0xa7]).unwrap();
        for bytes in [&[][..], &[1, 2], &[0; 4], &[255; 4], &[1; 5]] {
            assert!(query(&mut link(0xa7, 0x1f, bytes, None), p, None).is_err());
        }
        let p = protocol(&PRODUCTS[&0xa8]).unwrap();
        let got = query(&mut link(0xa8, 0x1f, &[0; 4], Some([2, 0, 0, 0])), p, None).unwrap();
        assert_eq!(got.device, None);
        assert_eq!(got.receiver, Some(Version([2, 0, 0, 0])));
    }

    #[test]
    fn direct_firmware_targets_identify_the_right_component_and_require_usb() {
        for pid in [
            mixer::PID,
            hanbo::PID,
            sound::MXIC_FIRMWARE_PID,
            sound::RIPSAW_HD,
            0x520,
            0x521,
            0x526,
            0x527,
            0x533,
            0x537,
            0x549,
            0x554,
            0x560,
            0x56d,
            0xa61,
            0xa64,
            0xa68,
            0xa6c,
            0xd06,
            0xd09,
        ] {
            let direct = Target { pid, via: None };
            assert!(direct.readable());
            assert_eq!(direct.has_receiver(), pid == sound::MXIC_FIRMWARE_PID);
            assert_eq!(
                direct.device_label() == "USB receiver",
                matches!(pid, 0xa61 | 0xa64 | 0xa68 | 0xa6c)
            );
            let via = Target {
                via: Some(0xa4),
                ..direct
            };
            assert!(!via.readable());
            assert!(via.read(&[], &Default::default()).is_err());
        }
    }

    #[test]
    fn camera_firmware_requires_a_registered_direct_video_connection() {
        for pid in [0xe08, 0xe0a, 0xe0b, 0xe0c] {
            let direct = Target { pid, via: None };
            assert_eq!(direct.readable(), cfg!(any(windows, target_os = "linux")));
            assert!(!direct.has_receiver());
            assert!(direct.read(&[], &Default::default()).is_err());
            let via = Target {
                via: Some(0xa4),
                ..direct
            };
            assert!(!via.readable());
        }
        for pid in [0xe03, 0xe05, 0xe06] {
            assert!(!Target { pid, via: None }.readable());
        }
    }

    #[test]
    fn published_receiver_versions_do_not_authorize_a_dock_query() {
        // Clio and Soma Pro declare hasDongle and versionDongle in the
        // 1392 and 3942 modules, but neither declares a dock GET target.
        for pid in [0x570, 0xf66] {
            let direct = Target { pid, via: None };
            assert!(direct.has_receiver());
            assert!(audio::firmware::supported(pid));
            assert!(!audio::firmware::dongle_supported(pid));
            assert!(
                !Target {
                    via: Some(0xa4),
                    ..direct
                }
                .has_receiver()
            );
        }
    }

    #[test]
    fn catalog_component_flags_follow_the_actual_reader_and_never_borrow_a_dock() {
        use std::collections::BTreeSet;
        let mut models = BTreeSet::new();
        let mut physical = BTreeSet::new();
        let mut rows = 0;
        let mut receiver_rows = 0;
        for p in PRODUCTS.values() {
            let direct = Target {
                pid: p.pid,
                via: None,
            };
            let fields = direct.fields();
            assert_eq!(direct.readable(), fields != Fields::default());
            assert!(!fields.stream || (!fields.device && !fields.receiver));
            assert!(!fields.receiver || direct.has_receiver(), "{:04X}", p.pid);
            let paired = Target {
                via: Some(0x00a4),
                ..direct
            };
            assert!(!paired.fields().receiver && !paired.fields().stream);
            if direct.readable() {
                rows += 1;
                receiver_rows += usize::from(fields.receiver);
                models.insert(p.model);
                if fields.device && direct.device_label() == "Device" {
                    physical.insert(p.model);
                }
            }
        }
        let cameras = if cfg!(any(windows, target_os = "linux")) {
            4
        } else {
            0
        };
        assert_eq!(
            (models.len(), physical.len(), rows, receiver_rows),
            (284 + cameras, 277 + cameras, 342 + cameras, 60)
        );
        for pid in [0x0a61, 0x0a62, 0x0a64, 0x0a68, 0x0a6c] {
            assert_eq!(Target { pid, via: None }.device_label(), "USB receiver");
        }
        for pid in [0x0570, 0x0f66] {
            let direct = Target { pid, via: None };
            assert!(direct.has_receiver() && !direct.fields().receiver);
        }
    }

    #[test]
    fn targets_respect_connection_roles_and_reject_stale_routes_before_opening() {
        for product in PRODUCTS.values() {
            let target = Target {
                pid: product.pid,
                via: None,
            };
            if product.bluetooth || product.variant == "Shared" {
                assert_eq!(
                    target.readable(),
                    product.pid == super::super::ble::KITTY_V3
                );
            }
            assert!(target.read(&[], &Default::default()).is_err());
        }
        let receiver = Target {
            pid: 0x101e,
            via: None,
        };
        assert!(receiver.has_receiver());
        assert!(
            !Target {
                pid: 0xa7,
                via: None
            }
            .has_receiver()
        );
        let moved = Target {
            pid: 0xa8,
            via: Some(0xa4),
        };
        assert!(!moved.has_receiver());
        assert!(moved.read(&[0xa8], &Default::default()).is_err());
    }
}
