//! HIDAPI on Windows opens every HID collection during enumeration, including
//! unrelated Bluetooth devices. Check USB topology through Configuration
//! Manager before paying that cost. Cache descriptors only, never open handles,
//! ownership, a selected unit or the result of an authorization check.
use super::{
    super::{devnode::Node, usb_windows},
    Unit,
};
use anyhow::{Result, ensure};
use hidapi::{BusType, DeviceInfo, HidApi};
use std::{
    collections::BTreeSet,
    ffi::CStr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::core::GUID;

const HID: GUID = GUID::from_u128(0x4d1e55b2_f16f_11cf_88cb_001111000030);
const MAX_AGE: Duration = Duration::from_secs(120);
// A HID interface can appear before the driver can return its descriptor.
const INCOMPLETE: Duration = Duration::from_secs(10);

#[derive(Clone, Default, PartialEq, Eq)]
struct Topology {
    nodes: BTreeSet<Unit>,
    paths: BTreeSet<Unit>,
    missing_arrival: bool,
}

fn relevant(id: &str) -> bool {
    let id = id.to_ascii_uppercase();
    usb_windows::product(&id, |_| true).is_some()
        || id
            .strip_prefix(r"USB\VID_26CE&PID_01A2")
            .is_some_and(|tail| tail.starts_with('\\') || tail.starts_with("&MI_"))
}

fn path_key(path: &[u8]) -> Unit {
    Unit::new(0, &path.to_ascii_lowercase(), 0)
}

impl Topology {
    fn add(&mut self, id: &str, arrival: u64) {
        self.missing_arrival |= arrival == 0;
        self.nodes
            .insert(Unit::new(0, id.to_ascii_uppercase().as_bytes(), arrival));
    }

    fn read() -> Result<Self> {
        let mut found = Self::default();
        // Include composite interfaces as well as their USB parents. A
        // collection can be replaced while the parent remains attached.
        for id in usb_windows::nodes("USB")?
            .into_iter()
            .filter(|id| relevant(id))
        {
            let node = Node::locate(&id)?;
            found.add(&id, node.arrival().unwrap_or(0));
            for child in node.children()? {
                if !child.to_ascii_uppercase().starts_with(r"HID\") {
                    continue;
                }
                let hid = Node::locate(&child)?;
                found.add(&child, hid.arrival().unwrap_or(0));
                for path in usb_windows::paths_for(&HID, &child)? {
                    found.paths.insert(path_key(path.as_bytes()));
                }
            }
        }
        Ok(found)
    }
}

struct Snapshot<T> {
    topology: Topology,
    sampled: Instant,
    lifetime: Duration,
    data: Arc<T>,
}

// Only one worker needs to enumerate after a USB change. Other workers can
// copy a finished snapshot or wait on that walk without holding the cache
// lock. Refresh detaches the walk so a late result cannot repopulate it.
#[derive(Default)]
struct Cache<T> {
    pending: Option<(Topology, Arc<Mutex<()>>)>,
    snapshot: Option<Snapshot<T>>,
}

impl<T> Cache<T> {
    fn clear(&mut self) {
        self.pending = None;
        self.snapshot = None;
    }

    fn shorten_if_current(&mut self, data: &T) {
        if let Some(snapshot) = &mut self.snapshot
            && std::ptr::eq(snapshot.data.as_ref(), data)
        {
            snapshot.lifetime = INCOMPLETE;
        }
    }
}

static SNAPSHOT: Mutex<Cache<HidApi>> = Mutex::new(Cache {
    pending: None,
    snapshot: None,
});

/// A user-requested USB rescan should also retry a previously missing path.
pub fn refresh_usb() {
    SNAPSHOT.lock().unwrap().clear();
}

fn lookup<T>(
    slot: &Mutex<Cache<T>>,
    mut observe: impl FnMut() -> Result<Topology>,
    enumerate: impl FnOnce() -> Result<(T, BTreeSet<Unit>)>,
    now: impl Fn() -> Instant,
) -> Result<Option<Arc<T>>> {
    let walk;
    let _owner;
    let topology = loop {
        let topology = observe().inspect_err(|_| slot.lock().unwrap().clear())?;
        let at = now();
        let mut cache = slot.lock().unwrap();
        if topology.nodes.is_empty() {
            cache.clear();
            return Ok(None);
        }
        if let Some(snapshot) = &cache.snapshot
            && snapshot.topology == topology
            && at.saturating_duration_since(snapshot.sampled) < snapshot.lifetime
        {
            return Ok(Some(Arc::clone(&snapshot.data)));
        }
        if let Some((started, pending)) = &cache.pending
            && !topology.missing_arrival
            && *started == topology
        {
            let pending = Arc::clone(pending);
            drop(cache);
            drop(pending.lock().unwrap());
            // A collection could have arrived or disappeared while we waited.
            continue;
        }
        cache.snapshot = None;
        walk = Arc::new(Mutex::new(()));
        _owner = walk.lock().unwrap();
        cache.pending = Some((topology.clone(), Arc::clone(&walk)));
        break topology;
    };
    let result = enumerate().and_then(|(data, paths)| {
        ensure!(
            topology == observe()?,
            "USB devices changed during discovery"
        );
        Ok((Arc::new(data), paths))
    });
    let mut cache = slot.lock().unwrap();
    if cache
        .pending
        .as_ref()
        .is_some_and(|(_, p)| Arc::ptr_eq(p, &walk))
    {
        cache.pending = None;
        if !topology.missing_arrival
            && let Ok((data, paths)) = &result
        {
            let lifetime = if *paths == topology.paths {
                MAX_AGE
            } else {
                INCOMPLETE
            };
            cache.snapshot = Some(Snapshot {
                topology,
                sampled: now(),
                lifetime,
                data: Arc::clone(data),
            });
        }
    }
    result.map(|(data, _)| Some(data))
}

pub(crate) fn inventory() -> Result<Option<Arc<HidApi>>> {
    let inventory = lookup(
        &SNAPSHOT,
        Topology::read,
        || {
            let api = HidApi::new()?;
            let paths = api
                .device_list()
                .filter(|d| {
                    d.vendor_id() == 0x1532 || (d.vendor_id(), d.product_id()) == (0x26ce, 0x01a2)
                })
                .filter_map(|d| Collection::from(d).confirmed_path())
                .collect();
            Ok((api, paths))
        },
        Instant::now,
    )?;
    // The Windows backend can also return an empty list if its global
    // interface query failed. Don't interpret that as every mouse, radio
    // and keyboard leaving at once, or drop those workers and sessions.
    confirm_empty(
        inventory
            .as_ref()
            .is_some_and(|api| api.device_list().next().is_none()),
        Topology::read,
    )?;
    Ok(inventory)
}

fn confirm_empty(empty: bool, observe: impl FnOnce() -> Result<Topology>) -> Result<()> {
    ensure!(
        !empty || observe()?.paths.is_empty(),
        "USB inventory unavailable"
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Collection<'a> {
    path: &'a CStr,
    product: (u16, u16),
    bus: u32,
    interface: i32,
    usage: (u16, u16),
}

impl<'a> From<&'a DeviceInfo> for Collection<'a> {
    fn from(info: &'a DeviceInfo) -> Self {
        Self {
            path: info.path(),
            product: (info.vendor_id(), info.product_id()),
            bus: info.bus_type() as u32,
            interface: info.interface_number(),
            usage: (info.usage_page(), info.usage()),
        }
    }
}

impl Collection<'_> {
    // HIDAPI can list a path before Windows supplies its capabilities or
    // interface. Shorten retention only. Some valid collections have usage
    // zero, and a device-specific fallback may accept a missing interface.
    fn confirmed_path(self) -> Option<Unit> {
        (self.bus == BusType::Usb as u32 && self.interface >= 0 && self.usage != (0, 0))
            .then(|| path_key(self.path.to_bytes()))
    }
}

pub(super) fn verify(api: &HidApi, expected: &DeviceInfo, opened: &DeviceInfo) -> Result<()> {
    check(Collection::from(expected), Collection::from(opened))
        .inspect_err(|_| SNAPSHOT.lock().unwrap().shorten_if_current(api))
}

fn check(expected: Collection<'_>, opened: Collection<'_>) -> Result<()> {
    ensure!(
        opened.bus != BusType::Bluetooth as u32 && expected == opened,
        "The USB control interface changed. Refresh the device list."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
