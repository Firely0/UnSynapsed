//! A product ID selects a protocol, never an individual physical device.
//! Scope the existing per-model editors, workers and input listeners together.
//! CLI callers without a scope retain the usual ambiguous-device checks.
use anyhow::Result;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, RwLock},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Unit {
    pub pid: u16,
    location: [u8; 16],
    pub bluetooth: bool,
    // Never reuse a pending request after reconnect, even at the same port.
    arrival: u64,
}

impl Unit {
    pub fn new(pid: u16, identity: &[u8], arrival: u64) -> Self {
        let hash = ring::digest::digest(&ring::digest::SHA256, identity);
        Self {
            pid,
            bluetooth: false,
            location: hash.as_ref()[..16].try_into().unwrap(),
            arrival,
        }
    }
    pub fn paired(pid: u16, key: &[u8]) -> Self {
        Self {
            bluetooth: true,
            ..Self::new(pid, key, 0)
        }
    }
    #[cfg(windows)]
    pub fn token(self) -> [u8; 24] {
        let mut value = [0; 24];
        value[..16].copy_from_slice(&self.location);
        value[16..].copy_from_slice(&self.arrival.to_le_bytes());
        value
    }
    pub fn persistent(self) -> Self {
        Self { arrival: 0, ..self }
    }
    /// Local permission key for a connection. Never use it to reopen a
    /// handle without checking the current arrival.
    pub(super) fn connection_key(self) -> [u8; 16] {
        self.location
    }
    /// Give a paired child its own preference key. This is a logical
    /// identity only. Always open the actual receiver in a physical scope.
    pub fn endpoint(self, pid: u16) -> Self {
        if self.pid == pid {
            self
        } else {
            Self::new(pid, self.folder().as_bytes(), self.arrival)
        }
    }
    pub fn folder(self) -> String {
        format!(
            "{}{:04x}-{:032x}",
            if self.bluetooth { "bt-" } else { "" },
            self.pid,
            u128::from_be_bytes(self.location)
        )
    }
}

#[derive(Clone, Default)]
pub enum Scope {
    #[default]
    Unfiltered,
    Primary(Arc<RwLock<BTreeSet<u16>>>),
    Device(Unit),
}

thread_local! {
    static ACTIVE: RefCell<Scope> = const {RefCell::new(Scope::Unfiltered)};
}

impl Scope {
    pub fn primary() -> Self {
        Self::Primary(Default::default())
    }
    pub fn run<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Reset(Scope);
        impl Drop for Reset {
            fn drop(&mut self) {
                ACTIVE.set(std::mem::take(&mut self.0));
            }
        }
        let _restore = Reset(ACTIVE.replace(self.clone()));
        f()
    }
    fn accepts(&self, pid: u16, identify: impl FnOnce() -> Option<Unit>) -> bool {
        match self {
            Self::Unfiltered => true,
            Self::Primary(split) => split.read().is_ok_and(|p| !p.contains(&pid)),
            Self::Device(unit) => unit.pid == pid && identify() == Some(*unit),
        }
    }
}

pub fn scoped<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let scope = ACTIVE.with_borrow(Clone::clone);
    move || scope.run(f)
}

pub fn selected() -> Option<Unit> {
    ACTIVE.with_borrow(|s| match s {
        Scope::Device(unit) => Some(*unit),
        _ => None,
    })
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) use crate::simulation::library_root;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) use crate::storage::directory as library_root;

pub fn directory() -> Result<PathBuf> {
    let root = library_root()?;
    Ok(selected().map_or_else(|| root.clone(), |u| root.join("devices").join(u.folder())))
}

pub fn accepts(pid: u16, identify: impl FnOnce() -> Option<Unit>) -> bool {
    ACTIVE.with_borrow(|s| s.accepts(pid, identify))
}

/// Pin even an unsplit device to its current USB arrival while opening a
/// second transport. Recheck in the original scope after claiming it.
pub(crate) fn unique_usb(pid: u16) -> Result<Unit> {
    use anyhow::{Context, ensure};
    let mut devices = physical()?
        .into_iter()
        .filter(|u| u.pid == pid && !u.bluetooth && accepts(pid, || Some(*u)));
    let unit = devices
        .next()
        .context("USB device disconnected. Refresh the device list.")?;
    ensure!(
        devices.next().is_none(),
        "More than one matching USB device. Select a single device."
    );
    Ok(unit)
}

/// The companion can address a controller model, never its USB port. Even
/// a per-unit editor must reject another identical attached controller.
#[cfg(windows)]
pub(super) fn sole_usb(expected: Unit) -> Result<bool> {
    Ok(!expected.bluetooth
        && accepts(expected.pid, || Some(expected))
        && physical()?
            .into_iter()
            .filter(|u| u.pid == expected.pid && !u.bluetooth)
            .eq([expected]))
}

// A two-device operation starts inside one selected editor. Validate
// the exact, unambiguous physical pair independently of that editor's
// filter, without ever granting unrestricted transport access.
pub(super) fn attached_pair(first: Unit, second: Unit) -> Result<bool> {
    let all = physical()?;
    Ok(single_pair(&all, first, second))
}
fn single_pair(all: &[Unit], first: Unit, second: Unit) -> bool {
    first.pid != second.pid
        && [first, second].into_iter().all(|expected| {
            !expected.bluetooth
                && all
                    .iter()
                    .filter(|u| !u.bluetooth && u.pid == expected.pid)
                    .copied()
                    .eq([expected])
        })
}

// Keep the survivor in its own workspace when a twin is unplugged. Remember
// the split across restarts as soon as a unit has its own saved data.
fn partition(
    usb: &mut Vec<u16>,
    physical: &[Unit],
    split: &mut BTreeSet<u16>,
    saved: impl Fn(Unit) -> bool,
) -> Vec<Unit> {
    let mut groups = BTreeMap::<u16, BTreeSet<Unit>>::new();
    for &unit in physical {
        if usb.contains(&unit.pid) && super::PRODUCTS.contains_key(&unit.pid) {
            groups.entry(unit.pid).or_default().insert(unit);
        }
    }
    let mut units = Vec::new();
    for (pid, group) in groups {
        // The Linux Raptor editor already correlates each USB stand with
        // a *separate* DRM display. Preserve that explicit two-bus route.
        #[cfg(target_os = "linux")]
        if pid == super::display::FAST {
            continue;
        }
        if group.len() > 1 || split.contains(&pid) || group.iter().any(|u| saved(*u)) {
            split.insert(pid);
            units.extend(group);
        }
    }
    usb.retain(|pid| !split.contains(pid));
    units
}

// Device discovery can miss the interval between unplug and replug. Keep
// the physical arrival for single devices as well as numbered editors.
#[derive(Default)]
pub struct Discovery {
    /// A missing Bluetooth unit cannot retire its owner until a successful scan.
    pub bluetooth_unavailable: bool,
    pub usb: Vec<u16>,
    pub units: Vec<Unit>,
    pub arrivals: BTreeMap<u16, Unit>,
}

impl Discovery {
    fn track(&mut self, physical: &[Unit]) {
        for &unit in physical {
            if self.usb.contains(&unit.pid) && super::PRODUCTS.contains_key(&unit.pid) {
                self.arrivals.insert(unit.pid, unit);
            }
        }
    }
}

/// A receiver child borrows its receiver's USB lifetime. Even when the
/// pairing list stays the same, settings read before a replug are stale.
pub fn same_arrival(
    pid: u16,
    old: &BTreeMap<u16, Unit>,
    before: &crate::pairing::radio::Routes,
    new: &BTreeMap<u16, Unit>,
    after: &crate::pairing::radio::Routes,
) -> bool {
    let receiver = before.get(&pid);
    let port = receiver.copied().unwrap_or(pid);
    receiver == after.get(&pid) && old.get(&port) == new.get(&port)
}

// Class drivers can own the entire USB interface, including serial, audio and video.
// Physical USB arrivals can still identify a device without a HID path.
// This fallback must never grant settings access or restore a device.
fn usb_presence(pid: u16) -> bool {
    (matches!(pid, 0x00fd | 0x0b00 | 0x0d00 | 0x0f00 | 0x0f01)
        || super::gamepad::input::usb_candidate(pid)
        || super::levels::standalone(pid))
        && super::PRODUCTS
            .get(&pid)
            .is_some_and(|p| p.interface.is_none() && p.controls.is_empty() && !p.can_write())
}

fn include_usb_presence(usb: &mut Vec<u16>, physical: &[Unit]) {
    usb.extend(
        physical
            .iter()
            .filter_map(|u| (!u.bluetooth && usb_presence(u.pid)).then_some(u.pid)),
    );
    usb.sort_unstable();
    usb.dedup();
}

// Only the read-only inventory lists the auxiliary IDs. They never
// become selectable devices or imply a connection to the main interface.
fn classify_usb(usb: &mut Vec<u16>, physical: &[Unit], inventory: bool) {
    if inventory {
        usb.extend(
            physical
                .iter()
                .filter(|u| !u.bluetooth && super::components::reference(u.pid).is_some())
                .map(|u| u.pid),
        );
    } else {
        usb.retain(|&pid| super::components::reference(pid).is_none());
        // Linux can expose a HID interface before a paired scan
        // and after the GATT service disappears. Keep that identification
        // in --inventory without offering an editor on the HID ID alone.
        #[cfg(target_os = "linux")]
        usb.retain(|&pid| {
            !super::ble::known(pid) || physical.iter().any(|u| u.bluetooth && u.pid == pid)
        });
    }
    include_usb_presence(usb, physical);
}

pub(crate) fn inventory() -> Result<Vec<u16>> {
    if ACTIVE.with_borrow(|s| matches!(s, Scope::Unfiltered)) {
        usb_ids(true)
    } else {
        Ok(discover()?.usb)
    }
}

fn usb_ids(inventory: bool) -> Result<Vec<u16>> {
    let (mut usb, bluetooth) = crate::link::connected_with_bluetooth()?;
    let mut physical = physical().unwrap_or_default();
    physical.extend(bluetooth.unwrap_or_default());
    classify_usb(&mut usb, &physical, inventory);
    Ok(usb)
}

pub fn discover() -> Result<Discovery> {
    match ACTIVE.with_borrow(Clone::clone) {
        Scope::Unfiltered => Ok(Discovery {
            usb: usb_ids(false)?,
            ..Default::default()
        }),
        Scope::Device(unit) => {
            let present = if unit.bluetooth {
                super::ble::known_units()?.contains(&unit)
            } else {
                physical()?.contains(&unit)
            };
            let mut found = Discovery {
                usb: present.then_some(unit.pid).into_iter().collect(),
                ..Default::default()
            };
            found.track(&[unit]);
            Ok(found)
        }
        Scope::Primary(split) => {
            // Use the same Bluetooth observation for PIDs and physical units.
            let (usb, bluetooth) = Scope::Unfiltered.run(crate::link::connected_with_bluetooth)?;
            let physical = physical()?;
            let saved = library_root().ok().map(|p| p.join("devices"));
            let mut pinned = split
                .write()
                .map_err(|_| anyhow::anyhow!("USB inventory unavailable"))?;
            Ok(primary(usb, physical, bluetooth, &mut pinned, |u| {
                saved
                    .as_ref()
                    .is_some_and(|dir| dir.join(u.folder()).is_dir())
            }))
        }
    }
}

fn primary(
    mut usb: Vec<u16>,
    mut physical: Vec<Unit>,
    bluetooth: Result<Vec<Unit>>,
    pinned: &mut BTreeSet<u16>,
    saved: impl Fn(Unit) -> bool,
) -> Discovery {
    // Never republish a cached arrival. A BlueZ failure must not conceal
    // changes on USB, including replacements with the same product ID.
    let bluetooth_unavailable = bluetooth.is_err();
    physical.extend(bluetooth.unwrap_or_default());
    classify_usb(&mut usb, &physical, false);
    let units = partition(&mut usb, &physical, pinned, saved);
    let mut found = Discovery {
        bluetooth_unavailable,
        usb,
        units,
        ..Default::default()
    };
    found.track(&physical);
    found
}

#[cfg(target_os = "linux")]
pub(crate) mod sysfs;
#[cfg(target_os = "linux")]
pub(super) fn linux_usb(path: &std::path::Path) -> Option<Unit> {
    use std::{
        fs,
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
    };
    let read = |key: &str| fs::read_to_string(path.join(key)).ok();
    if read("idVendor")?.trim() != "1532" {
        return None;
    }
    let pid = u16::from_str_radix(read("idProduct")?.trim(), 16).ok()?;
    let port = path.file_name()?.as_bytes();
    let mut key = port.to_vec();
    if let Some(serial) = read("serial") {
        key.push(0);
        key.extend_from_slice(serial.trim().as_bytes());
    }
    let arrival =
        fs::metadata(path).ok()?.ino() << 8 | u64::from(read("devnum")?.trim().parse::<u8>().ok()?);
    Some(Unit::new(pid, &key, arrival))
}

#[cfg(target_os = "linux")]
fn physical() -> Result<Vec<Unit>> {
    let entries = match std::fs::read_dir("/sys/bus/usb/devices") {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    Ok(entries
        .flatten()
        .filter_map(|e| linux_usb(&e.path()))
        .collect())
}

#[cfg(target_os = "linux")]
pub fn usb_parent(pid: u16, parent: &std::path::Path) -> bool {
    accepts(pid, || linux_usb(parent))
}

#[cfg(windows)]
mod integrated;
#[cfg(windows)]
mod windows_hid;
#[cfg(windows)]
pub(crate) use windows_hid::inventory as hid_inventory;
#[cfg(windows)]
pub use windows_hid::refresh_usb;

#[cfg(target_os = "linux")]
pub(crate) fn hid_inventory() -> Result<Option<std::sync::Arc<hidapi::HidApi>>> {
    Ok(Some(std::sync::Arc::new(hidapi::HidApi::new()?)))
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn usb_hid_api() -> Result<std::sync::Arc<hidapi::HidApi>> {
    hid_inventory()?
        .ok_or_else(|| anyhow::anyhow!("USB device disconnected. Refresh the device list."))
}

#[cfg(windows)]
fn physical() -> Result<Vec<Unit>> {
    use super::{
        devnode::Node,
        usb_windows::{nodes, product},
    };
    let mut list = Vec::new();
    for id in nodes("USB")? {
        let Some((pid, false)) = product(&id, |_| true) else {
            continue;
        };
        if let Ok(node) = Node::locate(&id)
            && let Ok(container) = node.device_container()
            && let Ok(arrival) = node.arrival()
            && (container.is_some() || arrival != 0)
            && let Some(unit) = integrated::usb_unit(pid, &id, container, arrival, || None)
        {
            list.push(unit);
        }
    }
    Ok(list)
}

#[cfg(windows)]
fn windows_unit(pid: u16, id: &str) -> Option<Unit> {
    let mut node = super::devnode::Node::locate(id).ok()?;
    let location = integrated::usb_unit(pid, id, node.device_container().ok()?, 0, || {
        let (parent, id) = node.parent().ok()?;
        if parent.device_container().ok()?.is_some() {
            return None;
        }
        node = parent;
        Some(id)
    })?
    .location;
    physical()
        .ok()?
        .into_iter()
        .find(|u| u.pid == pid && u.location == location)
}

#[cfg(windows)]
pub(super) fn usb_hid_unit(d: &hidapi::DeviceInfo) -> Option<Unit> {
    windows_unit(
        d.product_id(),
        &super::devnode::instance_id(d.path().to_str().ok()?).ok()?,
    )
}
#[cfg(windows)]
pub(crate) fn matches_input(pid: u16, path: &str, token: [u8; 24]) -> bool {
    token == [0; 24]
        || super::devnode::instance_id(path)
            .ok()
            .and_then(|id| windows_unit(pid, &id))
            .is_some_and(|u| u.token() == token)
}
#[cfg(windows)]
pub fn node(pid: u16, id: &str) -> bool {
    accepts(pid, || windows_unit(pid, id))
}

#[cfg(target_os = "linux")]
pub mod access;
#[cfg(target_os = "linux")]
pub(crate) mod feature;

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_usb_hid(
    d: &hidapi::DeviceInfo,
    api: &hidapi::HidApi,
) -> Result<hidapi::HidDevice> {
    let device = open_hid(d, api)?;
    #[cfg(windows)]
    windows_hid::verify(api, d, &device.get_device_info()?)?;
    Ok(device)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_hid(d: &hidapi::DeviceInfo, api: &hidapi::HidApi) -> Result<hidapi::HidDevice> {
    // hidraw numbers can be recycled between enumeration and open.
    let opened = d.open_device(api);
    #[cfg(target_os = "linux")]
    let opened = opened.map_err(|e| access::explain(d, e));
    let device = opened?;
    anyhow::ensure!(
        hid(d),
        "The selected device changed. Refresh the device list."
    );
    Ok(device)
}

#[cfg(not(target_os = "macos"))]
pub fn hid(d: &hidapi::DeviceInfo) -> bool {
    let pid = d.product_id();
    if pid == super::onboard::pod::PID && matches!(d.bus_type(), hidapi::BusType::Bluetooth) {
        return accepts(pid, || {
            #[cfg(windows)]
            {
                Some(Unit::paired(
                    pid,
                    &super::devnode::interface_container(d.path().to_str().ok()?).ok()?,
                ))
            }
            #[cfg(target_os = "linux")]
            {
                super::ble::pod::InputId::address(d.serial_number()?)
                    .ok()
                    .map(|id| id.unit())
            }
        });
    }
    accepts(pid, || {
        #[cfg(windows)]
        {
            usb_hid_unit(d)
        }
        #[cfg(target_os = "linux")]
        {
            use std::path::Path;
            let name = Path::new(d.path().to_str().ok()?).file_name()?;
            let node = Path::new("/sys/class/hidraw")
                .join(name)
                .join("device")
                .canonicalize()
                .ok()?;
            node.ancestors()
                .find(|p| p.join("idVendor").exists())
                .and_then(linux_usb)
        }
    })
}

#[cfg(target_os = "macos")]
fn physical() -> Result<Vec<Unit>> {
    crate::mac::ports::physical()
}

#[cfg(target_os = "macos")]
pub fn apple(pid: u16, identity: impl FnOnce() -> Option<Unit>) -> bool {
    accepts(pid, identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usb_pair_rejects_a_second_unit_or_a_replug_at_the_same_location() {
        let a = Unit::new(0x2b7, b"laptop", 1);
        let b = Unit::new(0xf43, b"fan", 1);
        let next = Unit::new(b.pid, b"fan", 2);
        let other = Unit::new(b.pid, b"other", 1);
        assert!(single_pair(&[b, a], a, b));
        assert!(!single_pair(&[a], a, b));
        assert!(!single_pair(&[a, next], a, b));
        assert!(!single_pair(&[a, b, other], a, b));
        assert!(!single_pair(&[a, b], a, a));
        assert!(!single_pair(&[a, b], a, Unit::paired(b.pid, b"fan")));
    }
    #[test]
    fn legacy_usb_interfaces_can_identify_a_product_without_enabling_control() {
        let ids = [0x0b00, 0x0f00, 0x0f01, 0x1010, 0x1011];
        let physical = ids.map(|pid| Unit::new(pid, b"local", 1));
        let mut usb = vec![0x0f01];
        classify_usb(&mut usb, &physical, false);
        assert_eq!(usb, ids);
        for pid in ids {
            let product = &super::super::PRODUCTS[&pid];
            assert_eq!(product.support(), "Identification only");
            assert!(!product.has_controls());
            assert!(!product.has_hardware());
            assert!(super::super::display::port(pid).is_none());
            #[cfg(target_os = "linux")]
            {
                assert!(access::commands(pid).is_none());
                assert!(access::pairing_commands(pid).is_none());
            }
        }
    }

    #[test]
    fn components_alone_never_activate_a_control_connection() {
        let physical = [
            Unit::new(0x0d02, b"audio", 1),
            Unit::new(0x0d00, b"legacy", 2),
            Unit::paired(0x0f69, b"bt"),
        ];
        let mut plain = vec![0x48f0];
        let mut inventory = plain.clone();
        classify_usb(&mut plain, &physical, false);
        classify_usb(&mut inventory, &physical, true);
        assert_eq!(plain, [0x0d00]);
        assert_eq!(inventory, [0x0d00, 0x0d02, 0x48f0]);
        plain.extend([0x0f20, 0x48f0]);
        classify_usb(&mut plain, &physical, false);
        assert_eq!(plain, [0x0d00, 0x0f20]);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn bluetooth_input_hid_ids_identify_devices_but_need_a_paired_editor() {
        // Keep the legacy Turret ID, wired Atheris, Naga receiver, both
        // BlackWidow USB routes and a Serval with a shared controller PID.
        let other = [0x0049, 0x0062, 0x00e8, 0x025a, 0x025c, 0x0900];
        let mut count = 0;
        for p in super::super::PRODUCTS.values().filter(|p| {
            p.variant == "BLE" && matches!(p.family, "Mouse" | "Keyboard") && !p.controls.is_empty()
        }) {
            count += 1;
            let mut raw = other.to_vec();
            raw.push(p.pid);
            raw.sort_unstable();
            let mut inventory = raw.clone();
            classify_usb(&mut inventory, &[], true);
            assert_eq!(inventory, raw);

            let mut dashboard = raw.clone();
            classify_usb(&mut dashboard, &[], false);
            assert_eq!(dashboard, other, "{:04X}", p.pid);
            let paired = Unit::paired(p.pid, b"paired");
            let mut online = raw.clone();
            classify_usb(&mut online, &[paired], false);
            assert_eq!(online, raw);
            // The HID interface may outlive removal from the paired list.
            classify_usb(&mut online, &[Unit::new(p.pid, b"hid", 1)], false);
            assert_eq!(online, other);
        }
        assert_eq!(count, 40);
    }

    #[test]
    fn bluetooth_outage_never_freezes_usb_arrivals_or_publishes_cached_peers() {
        let mut pinned = BTreeSet::new();
        let first = Unit::paired(0x025b, b"first");
        let second = Unit::paired(first.pid, b"second");
        let receiver = Unit::new(0x00e8, b"receiver", 1);
        let cable = |arrival| Unit::new(0x025a, b"port", arrival);
        let display = 0x1400;
        let before = primary(
            vec![receiver.pid, cable(1).pid, first.pid, display],
            vec![receiver, cable(1)],
            Ok(vec![first, second]),
            &mut pinned,
            |_| false,
        );
        assert_eq!(before.units.len(), 2);
        assert_eq!(before.arrivals[&receiver.pid], receiver);
        assert!(!before.bluetooth_unavailable);

        let mut native = vec![cable(2).pid, display];
        // A Linux HID interface can outlive its corresponding GATT service.
        if cfg!(target_os = "linux") {
            native.extend([first.pid, 0x0530, 0x0566, 0x0f2d]);
        }
        let during = primary(
            native,
            vec![cable(2)],
            Err(anyhow::anyhow!("BlueZ timed out")),
            &mut pinned,
            |_| false,
        );
        assert!(during.bluetooth_unavailable);
        assert_eq!(during.usb, [cable(2).pid, display]);
        assert!(during.units.is_empty());
        assert_eq!(during.arrivals, [(cable(2).pid, cable(2))].into());

        let after = primary(
            vec![first.pid, receiver.pid],
            vec![receiver],
            Ok(vec![first]),
            &mut pinned,
            |_| false,
        );
        assert!(!after.bluetooth_unavailable);
        assert_eq!(after.units, [first]);
        assert_eq!(after.usb, [receiver.pid]);
    }

    #[test]
    fn class_usb_presence_is_deduplicated_and_never_adds_a_control_route() {
        let mut seen = vec![0x0900];
        let usb = |pid, arrival| Unit::new(pid, b"pad", arrival);
        include_usb_presence(
            &mut seen,
            &[
                usb(0x0900, 1),
                usb(0x0a15, 2),
                usb(0x0a15, 3),
                usb(0x0a43, 4),
                Unit::paired(0x1007, b"other transport"),
                usb(0x0a45, 5),
                usb(0x030a, 6),
                usb(0xffff, 7),
                usb(0x1400, 8),
                usb(0x000e, 9),
                usb(0x000e, 10),
            ],
        );
        assert_eq!(seen, [0x000e, 0x0900, 0x0a15, 0x0a43]);
    }
    #[test]
    fn every_registered_connection_expires_at_replug_including_receiver_children() {
        for &pid in super::super::PRODUCTS.keys() {
            let a = Unit::new(pid, b"port", 1);
            let b = Unit::new(pid, b"port", 2);
            let mut found = Discovery {
                usb: vec![pid],
                ..Default::default()
            };
            found.track(&[a]);
            assert_eq!(found.arrivals.get(&pid), Some(&a));
            let next = [(pid, b)].into();
            for (device, radios) in [(pid, BTreeMap::new()), (0xabcd, [(0xabcd, pid)].into())] {
                assert!(same_arrival(
                    device,
                    &found.arrivals,
                    &radios,
                    &found.arrivals,
                    &radios
                ));
                assert!(!same_arrival(
                    device,
                    &found.arrivals,
                    &radios,
                    &next,
                    &radios
                ));
            }
        }
    }

    #[test]
    fn each_catalog_usb_id_groups_interfaces_without_merging_devices() {
        let mut tested = BTreeSet::new();
        for (&pid, product) in super::super::PRODUCTS.iter() {
            #[cfg(target_os = "linux")]
            if pid == super::super::display::FAST {
                let mut usb = vec![pid];
                let stands = [Unit::new(pid, b"1-1", 1), Unit::new(pid, b"1-2", 1)];
                assert!(partition(&mut usb, &stands, &mut BTreeSet::new(), |_| false).is_empty());
                assert_eq!(usb, [pid]); // Handled by display::Ports and its EDID checks.
                tested.insert(product.model);
                continue;
            }
            tested.insert(product.model);
            let a = Unit::new(pid, b"parent a", 11);
            let b = Unit::new(pid, b"parent b", 12);
            let mut pinned = BTreeSet::new();
            let mut usb = vec![pid];
            assert!(partition(&mut usb, &[a, a, a], &mut pinned, |_| false).is_empty());
            assert_eq!(usb, [pid]);
            let pair = partition(&mut usb, &[b, a, a, b], &mut pinned, |_| false);
            assert!(usb.is_empty());
            assert_eq!(pair.len(), 2);
            assert!(pair.contains(&a) && pair.contains(&b));
            usb.push(pid);
            assert_eq!(partition(&mut usb, &[b], &mut pinned, |_| false), [b]);
            assert!(usb.is_empty());
            usb.push(pid);
            assert_eq!(
                partition(&mut usb, &[b], &mut BTreeSet::new(), |u| u == b),
                [b]
            );
        }
        let dashboard = super::super::PRODUCTS
            .values()
            .filter(|p| p.variant == "Main")
            .collect::<Vec<_>>();
        assert_eq!(dashboard.len(), 336);
        assert!(dashboard.iter().all(|p| tested.contains(&p.model)));
    }

    #[test]
    fn identity_and_arrival_survive_nested_tasks_without_crossing_devices() {
        let a = Unit::new(0x00a4, b"left", 11);
        let b = Unit::new(a.pid, b"right", 11);
        let fresh = Unit::new(a.pid, b"left", 12);
        let parent = Scope::primary();
        let Scope::Primary(reserved) = &parent else {
            unreachable!()
        };
        reserved.write().unwrap().insert(a.pid);
        parent.run(|| {
            assert!(!accepts(a.pid, || Some(a)));
            assert!(accepts(123, || None));
            let child = Scope::Device(a).run(|| {
                assert_eq!(selected(), Some(a));
                assert!(accepts(a.pid, || Some(a)));
                assert!(!accepts(b.pid, || Some(b)));
                assert!(!accepts(a.pid, || None));
                assert!(!accepts(a.pid, || Some(fresh)));
                assert!(!accepts(123, || Some(a)));
                scoped(selected)
            });
            assert_eq!(std::thread::spawn(child).join().unwrap(), Some(a));
            assert!(selected().is_none());
            assert!(!accepts(a.pid, || Some(a)));
        });
        assert_eq!(fresh.folder(), a.folder());
        assert_ne!(a.folder(), b.folder());
        assert!(!a.folder().contains("left"));
        assert_ne!(
            Scope::Device(a).run(|| directory().unwrap()),
            Scope::Device(b).run(|| directory().unwrap())
        );
        assert!(accepts(a.pid, || None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_replug_cannot_receive_delayed_work_for_the_old_hidraw_path() {
        let root = tempfile::tempdir().unwrap();
        let port = root.path().join("1-3");
        std::fs::create_dir(&port).unwrap();
        for (k, v) in [
            ("idVendor", "1532"),
            ("idProduct", "00a4"),
            ("devnum", "17"),
            ("serial", "abc123"),
        ] {
            std::fs::write(port.join(k), v).unwrap();
        }
        let a = linux_usb(&port).unwrap();
        Scope::Device(a).run(|| {
            assert!(usb_parent(a.pid, &port));
            let hid = port.join("1-3:1.1/0003:1532:00A4.0004");
            let event = hid.join("input/input9/event12");
            assert_eq!(sysfs::hid(a, &event), Some(hid.as_path()));
            assert!(
                sysfs::hid(
                    a,
                    &port.join("1-3:1.1/0003:1532:0099.0004/input/input9/event12")
                )
                .is_none()
            );
            std::fs::write(port.join("devnum"), "18").unwrap();
            assert!(sysfs::hid(a, &event).is_none());
            assert!(!usb_parent(a.pid, &port));
            assert_eq!(a.folder(), linux_usb(&port).unwrap().folder());
            std::fs::write(port.join("serial"), "other").unwrap();
            assert_ne!(a.folder(), linux_usb(&port).unwrap().folder());
        });
    }
}
