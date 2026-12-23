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

pub fn directory() -> Result<PathBuf> {
    let root = crate::storage::directory()?;
    Ok(selected().map_or_else(|| root.clone(), |u| root.join("devices").join(u.folder())))
}

pub fn accepts(pid: u16, identify: impl FnOnce() -> Option<Unit>) -> bool {
    ACTIVE.with_borrow(|s| s.accepts(pid, identify))
}

/// Pin even an unsplit device to its current USB arrival while opening a
/// second transport. Recheck in the original scope after claiming it.
pub(super) fn unique_usb(pid: u16) -> Result<Unit> {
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
pub fn discover() -> Result<Discovery> {
    match ACTIVE.with_borrow(Clone::clone) {
        Scope::Unfiltered => Ok(Discovery {
            usb: crate::link::connected()?,
            ..Default::default()
        }),
        Scope::Device(unit) => {
            let present = if unit.bluetooth {
                super::ble::connected().contains(&unit.pid)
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
            let mut usb = Scope::Unfiltered.run(crate::link::connected)?;
            let mut physical = physical()?;
            physical.extend(super::ble::known_units());
            let saved = crate::storage::directory().ok().map(|p| p.join("devices"));
            let mut pinned = split
                .write()
                .map_err(|_| anyhow::anyhow!("USB inventory unavailable"))?;
            let units = partition(&mut usb, &physical, &mut pinned, |u| {
                saved
                    .as_ref()
                    .is_some_and(|dir| dir.join(u.folder()).is_dir())
            });
            let mut found = Discovery {
                usb,
                units,
                ..Default::default()
            };
            found.track(&physical);
            Ok(found)
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_usb(path: &std::path::Path) -> Option<Unit> {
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
            && let Ok(container) = node.container()
            && let Ok(arrival) = node.arrival()
        {
            list.push(Unit::new(pid, &container, arrival));
        }
    }
    Ok(list)
}

#[cfg(windows)]
fn windows_unit(pid: u16, container: [u8; 16]) -> Option<Unit> {
    let location = Unit::new(pid, &container, 0).location;
    physical()
        .ok()?
        .into_iter()
        .find(|u| u.pid == pid && u.location == location)
}

#[cfg(windows)]
pub(crate) fn matches_input(pid: u16, path: &str, token: [u8; 24]) -> bool {
    token == [0; 24]
        || super::devnode::interface_container(path)
            .ok()
            .and_then(|c| windows_unit(pid, c))
            .is_some_and(|u| u.token() == token)
}
#[cfg(windows)]
pub fn node(pid: u16, id: &str) -> bool {
    accepts(pid, || {
        windows_unit(
            pid,
            super::devnode::Node::locate(id).ok()?.container().ok()?,
        )
    })
}

#[cfg(target_os = "linux")]
pub mod access;
#[cfg(target_os = "linux")]
pub(crate) mod feature;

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
            windows_unit(
                pid,
                super::devnode::interface_container(d.path().to_str().ok()?).ok()?,
            )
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
            std::fs::write(port.join("devnum"), "18").unwrap();
            assert!(!usb_parent(a.pid, &port));
            assert_eq!(a.folder(), linux_usb(&port).unwrap().folder());
            std::fs::write(port.join("serial"), "other").unwrap();
            assert_ne!(a.folder(), linux_usb(&port).unwrap().folder());
        });
    }
}
