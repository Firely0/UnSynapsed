//! Protocol 2.5 receivers. The 00/bf slot list is read on feature
//! interface 3 (00f1) or 0. Discovery *results* arrive on interface 1, not in
//! the 00/46 acknowledgement. A matching discovery and an explicit user
//! confirmation are both required before sending 00/41.
//!
//! Synapse product middleware references (on apps.razer.com/synapse/products):
//! 241/mw/6120.983263aab68f839b3436.js, 164/mw/6120.8b7bb88c238cd4bba596.js,
//! 179/mw/6120.0a4ebde97c9c91e43ca7.js and 207/mw/6259.38ff1669e5cec67368fd.js. Each uses
//! rzHardwareEventsProtocol25Parser. The low five transaction bits for
//! discovery and pairing also match razermouse_driver.c.
use crate::{
    catalog::PRODUCTS,
    link::{Link, connected, open_interface},
    model::{BASE, DOCK, DONGLE, MOUSE},
};
use anyhow::{Context, Result, bail, ensure};
use std::time::{Duration, Instant};
mod inventory;
pub mod original;
pub mod radio;
pub(crate) mod turret;
pub use inventory::{Inventory, Review};
pub use turret::{fixed_children, fixed_receiver};

pub const DOCK_PRO: u16 = 0xa4;
pub const HYPERPOLLING: u16 = 0xb3;
const HYPERFLUX: u16 = 0xcf;

pub const RECEIVERS: &[(u16, &str)] = &[
    (DOCK, "Mouse Dock V2 Pro"),
    (DOCK_PRO, "Mouse Dock Pro"),
    (HYPERPOLLING, "HyperPolling Wireless Dongle"),
    (HYPERFLUX, "HyperFlux V2 Hard Edition"),
];

// DeviceDonglePid, not wired PID. Intersection of DevicePairingBuddies
// and the explicitly classified MOUSE entries in the compatibility table.
// https://apps.razer.com/synapse/dashboard/DualDongleCompatibleDevices.json
pub const MICE: &[(u16, &str)] = &[
    (0x007d, "DeathAdder V2 Pro"),
    (0x0090, "Naga Pro"),
    (0x00b4, "Naga V2 HyperSpeed"),
    (0x0094, "Orochi V2"),
    (0x009a, "Pro Click Mini"),
    (0x00b9, "Basilisk V3 X HyperSpeed"),
    (0x00d4, "Basilisk Mobile"),
    (DONGLE, "Naga V3 Pro"),
    (0x00a8, "Naga V2 Pro"),
    (0x00ab, "Basilisk V3 Pro"),
    (0x00cd, "Basilisk V3 Pro 35K"),
    (0x00d7, "Basilisk V3 Pro 35K Phantom Green Edition"),
    (0xb00b, "Basilisk V3 Pro 35K - Xbox 25 Anniversary Edition"),
    (0x00e3, "Basilisk V4 Pro"),
    (0x00ea, "Basilisk V4 HyperSpeed"),
    (0x00b0, "Cobra Pro"),
    (0x00db, "Cobra HyperSpeed"),
    (0x009c, "DeathAdder V2 X HyperSpeed"),
    (0x00b7, "DeathAdder V3 Pro"),
    (0x00c5, "DeathAdder V3 HyperSpeed"),
    (0x00bf, "DeathAdder V4 Pro"),
    (0xb007, "DeathAdder V4 HyperSpeed"),
    (0x00a6, "Viper V2 Pro"),
    (0x00b8, "Viper V3 HyperSpeed"),
    (0x00c1, "Viper V3 Pro"),
    (0x00df, "Viper V3 Pro SE"),
    (0xb005, "Viper V4 HyperSpeed"),
];

// Only keyboards explicitly named by both the radio table and a receiver
// with canPairMultipleDevices enabled. The Single Linkers have no second slot.
pub const KEYBOARDS: &[(u16, &str)] = &[
    (0x027b, "Pro Type Ultra"),
    (0x02f5, "Reclusa Mini 65%"),
    (0x25c, "BlackWidow V3 Pro"),
    (0x271, "BlackWidow V3 Mini HyperSpeed"),
    (0x2ba, "BlackWidow V4 Mini HyperSpeed"),
    (0x290, "DeathStalker V2 Pro"),
    (0x296, "DeathStalker V2 Pro Tenkeyless"),
    (0x2c9, "BlackWidow V4 Low-profile HyperSpeed"),
    (0x2da, "Joro"),
    (0x2d5, "BlackWidow V4 Tenkeyless HyperSpeed"),
    (0x2d2, "BlackWidow V4 Low-profile Tenkeyless HyperSpeed"),
];
pub fn keyboard(pid: u16) -> bool {
    KEYBOARDS.iter().any(|p| p.0 == pid)
}

/// Standalone accessories plus bundled multi-device receivers. Retain
/// RECEIVERS for code specific to a physically separate accessory.
pub fn receivers() -> impl Iterator<Item = &'static (u16, &'static str)> + Clone {
    RECEIVERS
        .iter()
        .chain(MICE.iter().chain(KEYBOARDS).filter(|r| original::host(r.0)))
}

pub fn is_receiver(pid: u16) -> bool {
    original::host(pid) || RECEIVERS.iter().any(|r| r.0 == pid)
}
// The radio PID is learned from the scan-end notification, never guessed
// from a model. Use the class the user chose for the scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mouse,
    Keyboard,
}
impl Kind {
    pub fn of(pid: u16) -> Self {
        if keyboard(pid) {
            Self::Keyboard
        } else {
            Self::Mouse
        }
    }
    fn radios(self) -> &'static [(u16, &'static str)] {
        match self {
            Self::Mouse => MICE,
            Self::Keyboard => KEYBOARDS,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mouse => "mouse",
            Self::Keyboard => "keyboard",
        }
    }
    // Synapse 241/6120 and 207/6259 select the opposite dual-link class
    // for a category request, then reverse its high bit for scan (00/46)
    // and bind (00/41) only. 179/6120 includes UMA for mouse requests.
    // OpenRazer also uses 1F for both UMA steps and FF for unpair:
    // https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c#L5665-L5715
    fn pairing_tx(self, receiver: u16) -> u8 {
        if original::host(receiver) {
            return original::address(receiver, true);
        }
        // Synapse 164 uses rzDevice25Linker.8535b1af33e79c8180e1.js.
        // Its sendCommand clears the upper three transaction bits for
        // exactly 00/46 and 00/41 (6120 modules 25444 and 30580).
        // Inventory and unpair stay on BASE.
        if receiver == DOCK_PRO && self == Self::Mouse {
            return MOUSE;
        }
        let tx = self.tx(receiver);
        if tx == BASE { BASE } else { tx ^ 0x80 }
    }
    fn tx(self, receiver: u16) -> u8 {
        if original::host(receiver) {
            return original::address(receiver, false);
        }
        // UMA has a single slot, but its category-specific mouse scan and
        // bind use getRzDevice("MOUSE", true) just like dual-link receivers.
        match (receiver, self) {
            (DOCK | HYPERFLUX | HYPERPOLLING, Self::Mouse) => 0x9f,
            (DOCK | HYPERFLUX | HYPERPOLLING, Self::Keyboard) => MOUSE,
            _ => BASE,
        }
    }
}
/// Include factory-fixed routes for existing devices, never for pairing.
pub fn carries(receiver: u16, pid: u16) -> bool {
    fixed_children(receiver).is_some_and(|children| children.contains(&pid))
        || supports(receiver, pid)
}

pub fn supports(receiver: u16, pid: u16) -> bool {
    if original::host(receiver) {
        return original::compatible(receiver, pid);
    }
    if keyboard(pid) {
        return !matches!(pid, 0x027b | 0x02f5) && matches!(receiver, DOCK | HYPERFLUX)
            || receiver == HYPERPOLLING && matches!(pid, 0x2c9 | 0x2d2 | 0x2d5);
    }
    match pid {
        DONGLE | 0xab | 0xcd | 0xd7 | 0xb00b | 0xe3 | 0xea | 0xb0 | 0xdb | 0xdf => {
            matches!(receiver, DOCK | DOCK_PRO | HYPERPOLLING | HYPERFLUX)
        }
        0xa8 => matches!(receiver, DOCK | DOCK_PRO | HYPERFLUX),
        0x9c | 0xc1 => matches!(receiver, DOCK | HYPERFLUX),
        0xa6 | 0xb7 | 0xc5 | 0xbf => matches!(receiver, DOCK | HYPERPOLLING | HYPERFLUX),
        0xb007 | 0xb005 => matches!(receiver, HYPERPOLLING | HYPERFLUX),
        0xb8 => receiver == HYPERPOLLING,
        _ => false,
    }
}

fn open_receiver(receiver: u16) -> Result<Link> {
    if original::host(receiver) {
        return if receiver == DONGLE {
            Link::connect(receiver)
        } else {
            PRODUCTS[&receiver].open_controls()
        };
    }
    ensure!(
        RECEIVERS.iter().any(|r| r.0 == receiver),
        "Unknown receiver"
    );
    if receiver == DOCK {
        return Link::connect(receiver);
    }
    Ok(Link {
        pid: receiver,
        io: open_interface(receiver, 0, None)?,
    })
}

fn check_connections(receiver: u16, pid: u16, devices: &[u16]) -> Result<()> {
    ensure!(
        supports(receiver, pid),
        "Unsupported receiver and device combination"
    );
    let mouse = PRODUCTS
        .get(&pid)
        .context("This radio has no catalog record")?;
    ensure!(devices.contains(&receiver), "Receiver disconnected");
    ensure!(
        !devices
            .iter()
            .any(|id| PRODUCTS.get(id).is_some_and(|p| p.model == mouse.model)),
        "Disconnect the selected device’s USB cable, Bluetooth connection and original receiver"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Empty,
    Awake,
    Asleep,
    Occupied,
}

#[cfg(test)]
fn slots(receiver: u16, data: &[u8], pid: u16) -> Result<Status> {
    Ok(Inventory::parse(receiver, data)?.status(pid))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Scanning,
    Found(Vec<u16>),
    Pairing,
    Paired,
}

// Only retain discovery and pairing notifications. A scan-end record has
// a count followed by four-byte entries (PID high, PID low, layout, edition).
pub(crate) fn parse_event(data: &[u8]) -> Result<Option<Event>> {
    let [5 | 9, code @ (0x36 | 0x37), tail @ ..] = data else {
        return Ok(None);
    };
    let event = match (*code, tail) {
        (0x37, [1, ..]) => Event::Scanning,
        (0x37, [2, 0, ..]) => bail!(
            "No device found. Unplug its cable and original receiver, switch to 2.4 GHz and press a button near the receiver while scanning."
        ),
        // The 16-byte report carries up to three four-byte entries.
        (0x37, [2, count @ 1..=3, entries @ ..]) => {
            let entries = entries
                .get(..usize::from(*count) * 4)
                .context("Incomplete receiver scan")?;
            let ids = entries
                .chunks_exact(4)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .collect::<Vec<_>>();
            ensure!(
                ids.iter().all(|&id| !matches!(id, 0 | 0xffff)),
                "Invalid device in receiver scan"
            );
            Event::Found(ids)
        }
        (0x36, [1, ..]) => Event::Pairing,
        (0x36, [2, ..]) => Event::Paired,
        (0x36, [3, ..]) => bail!("Receiver pairing timed out. Check the receiver before retrying"),
        (_, [4, ..]) => bail!("Receiver operation cancelled"),
        _ => bail!("Unrecognized receiver notification"),
    };
    Ok(Some(event))
}

// Receiver interfaces may also carry unrelated high-rate pointer reports.
// Bound work separately from retained events. Never act on a partial batch:
// there could be a conflicting scan result immediately behind it.
pub(crate) const REPORT_BUDGET: usize = 2048;
pub(crate) const EVENT_BUDGET: usize = 128;

trait Events {
    fn drain(&mut self) -> Result<Vec<Event>>;
}

// USB HID short items. Accept only a Report ID followed by an Input main
// item. A byte pattern inside a usage, output or feature isn't evidence.
// The supported layouts need no long items or global push/pop.
pub(crate) fn notification_mask(mut descriptor: &[u8]) -> Result<u8> {
    let mut id = 0;
    let mut mask = 0;
    while let Some((&tag, rest)) = descriptor.split_first() {
        let size = [0, 1, 2, 4][(tag & 3) as usize];
        let value = rest.get(..size).context("Short HID descriptor item")?;
        descriptor = &rest[size..];
        match tag {
            0x85 => id = value[0],
            0x81..=0x83 => {
                mask |= match id {
                    5 => 1,
                    9 => 2,
                    _ => 0,
                }
            }
            0xfe | 0xa4 | 0xb4 => bail!("Unsupported notification descriptor"),
            _ => (),
        }
    }
    Ok(mask)
}

pub(crate) fn validate_reports(receiver: u16, mask: u8) -> Result<()> {
    ensure!(
        mask & 1 != 0 && (receiver != DOCK || mask == 3),
        "Receiver lacks the expected pairing notifications"
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub(crate) const NOTIFICATIONS: i32 = 1;
#[cfg(not(target_os = "macos"))]
struct Listener(Vec<hidapi::HidDevice>);

#[cfg(not(target_os = "macos"))]
impl Listener {
    fn open(receiver: u16) -> Result<Self> {
        let api = hidapi::HidApi::new()?;
        let devices = api
            .device_list()
            .filter(|d| crate::catalog::units::hid(d))
            .filter(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == receiver
                    && d.interface_number() == NOTIFICATIONS
            });
        // Windows splits interface 1 into top-level collections. On 00f1
        // only Col06 and Col08 carry reports 5 and 9. On Linux hidraw
        // exposes all collections from that interface on the same path.
        #[cfg(target_os = "windows")]
        let devices = devices.filter(|d| {
            let path = d.path().to_string_lossy().to_ascii_lowercase();
            ((d.usage_page() == 1 && d.usage() == 0) || d.usage_page() >= 0xff00)
                && (receiver != DOCK
                    || path.contains("&mi_01&col06#")
                    || path.contains("&mi_01&col08#"))
        });
        let mut paths = std::collections::BTreeMap::new();
        for d in devices {
            paths.insert(d.path(), d);
        }
        ensure!(
            !paths.is_empty() && (cfg!(target_os = "windows") || paths.len() == 1),
            "Missing or ambiguous receiver notification interface"
        );
        let mut reports = 0;
        let mut listeners = Vec::new();
        for device in paths.values() {
            let input = crate::catalog::units::open_hid(device, &api)
                .context("Cannot read receiver notifications")?;
            let mut descriptor = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
            let n = input.get_report_descriptor(&mut descriptor)?;
            let mask = notification_mask(&descriptor[..n])?;
            if mask != 0 {
                ensure!(
                    mask & reports == 0,
                    "Ambiguous receiver notification interface"
                );
                reports |= mask;
                listeners.push(input);
            }
        }
        validate_reports(receiver, reports)?;
        Ok(Self(listeners))
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn drain_reports(
    events: &mut Vec<Event>,
    mut read: impl FnMut(&mut [u8]) -> Result<usize>,
) -> Result<()> {
    let mut buf = [0u8; 65];
    for count in 0..=REPORT_BUDGET {
        let n = read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        ensure!(
            count < REPORT_BUDGET,
            "Receiver input was continuous. Stop moving the mouse and try again"
        );
        let data = buf.get(..n).context("Oversized receiver report")?;
        if let Some(event) = parse_event(data)? {
            ensure!(
                events.len() < EVENT_BUDGET,
                "Too many pairing notifications"
            );
            events.push(event);
        }
    }
    unreachable!()
}

#[cfg(not(target_os = "macos"))]
impl Events for Listener {
    fn drain(&mut self) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        for device in &self.0 {
            drain_reports(&mut events, |buf| Ok(device.read_timeout(buf, 0)?))?;
        }
        Ok(events)
    }
}

#[cfg(target_os = "macos")]
use crate::mac::DockEvents as Listener;

#[cfg(target_os = "macos")]
impl Events for Listener {
    fn drain(&mut self) -> Result<Vec<Event>> {
        self.receive()
    }
}

const TIMEOUT: Duration = Duration::from_secs(60);

enum Phase {
    Scanning(Kind),
    Found(Vec<u16>),
    Confirmed(u16),
    Verifying(u16),
    Stopped,
}

/// One worker owns both handles from scan through read-back. There are
/// no retries of either SET, and no further writes on error or Drop.
pub struct Pairing {
    dock: Link,
    events: Box<dyn Events>,
    phase: Phase,
    before: Inventory,
    started: Instant,
    last_check: Option<Instant>,
}

impl Pairing {
    pub fn start_for(review: Review, receiver: u16, kind: Kind) -> Result<Self> {
        let before = review.inventory;
        let dock = review.claim(receiver)?;
        let events = Box::new(Listener::open(receiver)?);
        Self::scan(dock, events, kind, before)
    }
    pub fn found(&self) -> Option<&[u16]> {
        match &self.phase {
            Phase::Found(ids) => Some(ids),
            _ => None,
        }
    }
    pub fn confirm(&mut self, receiver: u16, pid: u16) -> Result<()> {
        self.check_time()?;
        ensure!(
            receiver == self.dock.pid && self.found().is_some_and(|ids| ids.contains(&pid)),
            "The discovery changed. Check the receiver again."
        );
        self.phase = Phase::Confirmed(pid);
        Ok(())
    }
    fn scan(
        mut dock: Link,
        mut events: Box<dyn Events>,
        kind: Kind,
        inspected: Inventory,
    ) -> Result<Self> {
        let before = Inventory::read(&mut dock)?;
        inspected.unchanged(&before)?;
        ensure!(
            before.available(kind),
            "The {} slot is occupied or unavailable. Check the receiver again.",
            kind.label()
        );
        ensure!(
            events.drain()?.is_empty(),
            "Another pairing operation is active"
        );
        let started = Instant::now();
        let ack = dock.request(kind.pairing_tx(dock.pid), 0, 0x46, 1, &[1])?;
        ensure!(
            ack.first() == Some(&1),
            "Receiver did not confirm scan start"
        );
        Ok(Self {
            dock,
            events,
            phase: Phase::Scanning(kind),
            before,
            started,
            last_check: None,
        })
    }

    pub fn poll(&mut self) -> Result<Option<u16>> {
        self.poll_before_bind(|_| Ok(()))
    }

    /// A second occupant changes the dock's polling limits. Release owned
    /// temporary settings only after confirmation, while the first occupant
    /// can still answer on its original connection.
    pub fn poll_before_bind(
        &mut self,
        release: impl FnOnce(Inventory) -> Result<()>,
    ) -> Result<Option<u16>> {
        // Inspect all direct connections, including a twin managed by another
        // editor. Receiver operations stay confined to the reviewed handle.
        self.advance_with(
            || crate::catalog::units::Scope::Unfiltered.run(connected),
            release,
        )
    }

    fn check_time(&self) -> Result<()> {
        ensure!(
            self.started.elapsed() < TIMEOUT,
            "Timed out. Check the receiver before retrying"
        );
        Ok(())
    }

    #[cfg(test)]
    fn advance(&mut self, inventory: impl FnMut() -> Result<Vec<u16>>) -> Result<Option<u16>> {
        self.advance_with(inventory, |_| Ok(()))
    }

    fn advance_with(
        &mut self,
        mut inventory: impl FnMut() -> Result<Vec<u16>>,
        release: impl FnOnce(Inventory) -> Result<()>,
    ) -> Result<Option<u16>> {
        let phase = std::mem::replace(&mut self.phase, Phase::Stopped);
        self.check_time()?;
        match phase {
            Phase::Scanning(kind) => {
                let mut found = None;
                for event in self.events.drain()? {
                    match event {
                        Event::Scanning if found.is_none() => (),
                        Event::Found(ids) if found.is_none() => found = Some(ids),
                        _ => bail!("Conflicting receiver notifications. Check the receiver"),
                    }
                }
                let Some(ids) = found else {
                    self.phase = Phase::Scanning(kind);
                    return Ok(None);
                };
                let devices = inventory()?;
                self.before.unchanged(&Inventory::read(&mut self.dock)?)?;
                let mut choices = Vec::new();
                let mut blocked = None;
                for &pid in &ids {
                    if !supports(self.dock.pid, pid) || Kind::of(pid) != kind {
                        continue;
                    }
                    // Binding identifies only the radio PID. Two editions
                    // with the same PID cannot be distinguished during SET.
                    if ids.iter().filter(|&&id| id == pid).count() != 1 {
                        blocked = Some(anyhow::anyhow!(
                            "Multiple devices of the same model found. Turn the others off and scan again."
                        ));
                    } else if let Err(e) = check_connections(self.dock.pid, pid, &devices) {
                        blocked = Some(e);
                    } else {
                        choices.push(pid);
                    }
                }
                if choices.is_empty()
                    && let Some(error) = blocked
                {
                    return Err(error);
                }
                ensure!(
                    !choices.is_empty(),
                    "No compatible {} found. Check the receiver and the device type.",
                    kind.label()
                );
                self.phase = Phase::Found(choices);
                return Ok(None);
            }
            Phase::Found(choices) => {
                ensure!(
                    self.events.drain()?.is_empty(),
                    "The discovery changed. Scan again."
                );
                self.phase = Phase::Found(choices);
                return Ok(None);
            }
            Phase::Confirmed(pid) => {
                let mut check = || -> Result<Inventory> {
                    check_connections(self.dock.pid, pid, &inventory()?)?;
                    let current = Inventory::read(&mut self.dock)?;
                    self.before.unchanged(&current)?;
                    current.require_free(pid)?;
                    ensure!(
                        self.events.drain()?.is_empty(),
                        "Receiver state changed during the scan"
                    );
                    self.check_time()?;
                    Ok(current)
                };
                let current = check()?;
                if (current.receiver == DOCK || original::host(current.receiver))
                    && current.devices().next().is_some()
                {
                    release(current)?;
                    // Restoration can take time. A competing scan, replug,
                    // cable or change in occupancy cancels the pending bind.
                    check()?;
                }
                let [hi, lo] = pid.to_be_bytes();
                let ack = self
                    .dock
                    .request(
                        Kind::of(pid).pairing_tx(self.dock.pid),
                        0,
                        0x41,
                        3,
                        &[1, hi, lo],
                    )
                    .context(
                        "Pairing may have been sent. Check the receiver before trying again",
                    )?;
                ensure!(
                    ack.first() == Some(&1),
                    "Unconfirmed pairing request. Check the receiver"
                );
                self.phase = Phase::Verifying(pid);
            }
            Phase::Verifying(pid) => {
                let mut paired = false;
                for event in self.events.drain()? {
                    paired |= event == Event::Paired;
                    ensure!(
                        matches!(event, Event::Pairing | Event::Paired),
                        "Unexpected scan during pairing. Check the receiver"
                    );
                }
                // Drain inputs frequently, but avoid a feature request on
                // every tick while waiting for the radio to connect.
                if !paired
                    && self
                        .last_check
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
                {
                    self.phase = Phase::Verifying(pid);
                    return Ok(None);
                }
                self.last_check = Some(Instant::now());
                // Neither a success notification nor a SET echo identifies
                // the new occupant. Check the radio and its neighbor twice.
                let after = Inventory::read(&mut self.dock)?;
                if self.before.paired(&after, pid)? {
                    let second = Inventory::read(&mut self.dock)?;
                    ensure!(
                        self.before.paired(&second, pid)?,
                        "Pairing changed during verification."
                    );
                    return Ok(Some(pid));
                }
                self.phase = Phase::Verifying(pid);
            }
            Phase::Stopped => bail!("Pairing session has ended"),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    const EMPTY: [u8; 7] = [2, 0, 255, 255, 0, 255, 255];
    const ACTIVE: [u8; 7] = [2, 1, 0, 232, 0, 255, 255];
    const SLEEP: [u8; 7] = [2, 0, 0, 232, 0, 255, 255];
    const FOUND: [u8; 8] = [5, 0x37, 2, 1, 0, 232, 0, 0];

    #[test]
    fn mouse_hypershift_requires_an_awake_unambiguous_private_report() -> Result<()> {
        use crate::catalog::{onboard::local::mouse_shift::Source, units::Unit};
        let unit = Unit::new(DOCK, b"dock", 1);
        let check = |list: Inventory| Source::identify(unit, Some(&list)).map(|s| s.mouse());
        assert_eq!(check(Inventory::parse(DOCK, &ACTIVE)?), Some(DONGLE));
        assert!(Source::identify(unit, None).is_none());
        assert_eq!(check(Inventory::parse(DOCK_PRO, &ACTIVE)?), None);
        for data in [
            EMPTY,
            SLEEP,
            [2, 1, 0, 232, 1, 2, 0xc7],
            [2, 1, 0, 0xa8, 0, 255, 255],
        ] {
            assert_eq!(check(Inventory::parse(DOCK, &data)?), None);
        }
        Ok(())
    }

    #[test]
    fn only_confirmed_mouse_radios() {
        let mut seen = std::collections::BTreeSet::new();
        for &(pid, _) in MICE {
            let product = &PRODUCTS[&pid];
            assert_eq!(product.family, "Mouse");
            assert!(seen.insert(pid));
            assert!(original::host(pid) || receivers().any(|&(r, _)| supports(r, pid)));
            for &(r, _) in RECEIVERS {
                assert_eq!(check_connections(r, pid, &[r]).is_ok(), supports(r, pid));
                assert!(check_connections(r, pid, &[r, pid]).is_err());
                assert!(check_connections(r, pid, &[r, product.model]).is_err());
            }
        }
        for (r, count) in [
            (DOCK, 17),
            (DOCK_PRO, 11),
            (HYPERPOLLING, 17),
            (HYPERFLUX, 19),
        ] {
            assert_eq!(MICE.iter().filter(|m| supports(r, m.0)).count(), count);
        }
        assert!(check_connections(DOCK, DONGLE, &[DOCK, 0xa7]).is_ok());
        assert!(check_connections(DOCK, DONGLE, &[0xa7]).is_err());
        assert!(!supports(HYPERPOLLING, 0xa8));
        assert!(!supports(DOCK_PRO, 0xc1));
        for invalid in [0, 0xffff, DOCK, 0xe7, 0xe9, 0xa7] {
            assert!(!supports(DOCK, invalid));
        }
        assert!(!supports(0x7e, DONGLE));
    }

    #[test]
    fn only_true_input_report_ids_qualify() -> Result<()> {
        assert_eq!(notification_mask(&[0x85, 5, 0x81, 2, 0x85, 9, 0x81, 0])?, 3);
        assert_eq!(notification_mask(&[0x85, 5, 0xb1, 2, 0x85, 9, 0x91, 0])?, 0);
        assert_eq!(notification_mask(&[0x26, 0x85, 5, 0x81, 2])?, 0);
        assert!(notification_mask(&[0x85]).is_err());
        assert!(notification_mask(&[0x85, 5, 0x81]).is_err());
        assert!(validate_reports(DOCK, 1).is_err());
        assert!(validate_reports(DOCK_PRO, 0).is_err());
        assert!(validate_reports(HYPERPOLLING, 2).is_err());
        assert!(validate_reports(HYPERPOLLING, 1).is_ok());
        Ok(())
    }

    #[test]
    fn decode_slots_and_fail_closed_on_malformed_state() {
        assert_eq!(slots(DOCK, &EMPTY, DONGLE).unwrap(), Status::Empty);
        assert_eq!(slots(DOCK, &ACTIVE, DONGLE).unwrap(), Status::Awake);
        assert_eq!(slots(DOCK, &SLEEP, DONGLE).unwrap(), Status::Asleep);
        assert_eq!(slots(DOCK, &SLEEP, 0xa8).unwrap(), Status::Occupied);
        for r in [DOCK_PRO, HYPERPOLLING] {
            assert_eq!(slots(r, &[1, 0, 255, 255], DONGLE).unwrap(), Status::Empty);
            assert_eq!(slots(r, &[1, 0, 0, 232], DONGLE).unwrap(), Status::Asleep);
            assert!(slots(r, &[1, 0, 255, 255, 0, 0, 168], DONGLE).is_err());
        }
        // Dock Pro firmware 2.1 reports two records despite one mouse slot.
        // https://github.com/openrazer/openrazer/pull/3028#issuecomment-7919775858
        let empty = Inventory::parse(DOCK_PRO, &[2, 0, 255, 255, 0, 255, 255, 0]).unwrap();
        let paired = Inventory::parse(DOCK_PRO, &[2, 1, 0, 0xcd, 0, 255, 255, 0]).unwrap();
        assert!(empty.available(Kind::Mouse) && !empty.available(Kind::Keyboard));
        assert!(empty.paired(&paired, 0xcd).unwrap());
        assert!(!paired.available(Kind::Mouse) && !paired.available(Kind::Keyboard));
        let mut padded = vec![2, 0, 255, 255, 1, 0, 232];
        padded.resize(80, 0);
        assert_eq!(slots(DOCK, &padded, DONGLE).unwrap(), Status::Awake);
        padded[9] = 1;
        assert!(slots(DOCK, &padded, DONGLE).is_err());
        for malformed in [
            &[][..],
            &[1, 0, 255, 255],
            &[2, 0, 255, 255],
            &[2, 0, 0, 0, 0, 255, 255],
            &[2, 1, 255, 255, 0, 255, 255],
            &[2, 0, 255, 255, 3, 0, 232],
        ] {
            assert!(slots(DOCK, malformed, DONGLE).is_err());
        }
    }

    #[test]
    fn parse_only_expected_notifications() {
        assert_eq!(parse_event(&[1, 0x37, 1]).unwrap(), None);
        assert_eq!(parse_event(&[5, 0x15, 0]).unwrap(), None);
        assert_eq!(
            parse_event(&FOUND).unwrap(),
            Some(Event::Found(vec![DONGLE]))
        );
        assert_eq!(
            parse_event(&[9, 0x37, 2, 1, 0xb0, 11, 0, 0]).unwrap(),
            Some(Event::Found(vec![0xb00b]))
        );
        for invalid in [
            &FOUND[..2],
            &FOUND[..7],
            &[9, 0x37, 2, 0],
            &[5, 0x37, 2, 2, 0, 205, 0, 0],
            &[5, 0x37, 2, 1, 255, 255, 0, 0],
            &[5, 0x37, 2, 4, 0, 205, 0, 0],
            &[5, 0x37, 4],
            &[9, 0x36, 3],
            &[5, 0x36, 4],
            &[5, 0x36, 5],
        ] {
            assert!(parse_event(invalid).is_err());
        }
    }

    #[test]
    fn burst_of_unrelated_reports_preserves_pairing_results() -> Result<()> {
        let mut events = Vec::new();
        let mut reports =
            std::iter::repeat_n(&[1, 2, 3][..], 1500).chain([&FOUND[..], &[5, 0x37, 1][..]]);
        drain_reports(&mut events, |buf| {
            let Some(report) = reports.next() else {
                return Ok(0);
            };
            buf[..report.len()].copy_from_slice(report);
            Ok(report.len())
        })?;
        assert_eq!(events, [Event::Found(vec![DONGLE]), Event::Scanning]);
        Ok(())
    }

    #[test]
    fn a_partial_batch_never_counts_as_a_clean_scan() {
        let mut events = Vec::new();
        let mut first = true;
        let result = drain_reports(&mut events, |buf| {
            if std::mem::take(&mut first) {
                buf[..FOUND.len()].copy_from_slice(&FOUND);
                return Ok(FOUND.len());
            }
            buf[0] = 1;
            Ok(1)
        });
        assert!(result.is_err());
        assert_eq!(events, [Event::Found(vec![DONGLE])]);
        let mut events = Vec::new();
        let result = drain_reports(&mut events, |buf| {
            buf[..3].copy_from_slice(&[5, 0x37, 1]);
            Ok(3)
        });
        assert!(result.is_err());
        assert_eq!(events.len(), EVENT_BUDGET);
    }

    // Fake the two independent HID endpoints. These tests must never
    // enumerate, open or alter a physically connected device.
    struct Rig {
        slots: Cell<[u8; 7]>,
        chips: Cell<[u8; 8]>,
        writes: RefCell<Vec<Vec<u8>>>,
        reports: RefCell<Vec<Vec<u8>>>,
        bad_ack: Cell<bool>,
        after_removal: Cell<Option<[u8; 7]>>,
        endpoints: RefCell<Vec<u8>>,
    }
    impl Rig {
        fn new() -> Rc<Self> {
            Rc::new(Self {
                slots: Cell::new(EMPTY),
                chips: Cell::new([2, 1, 0, 0, 2, 1, 0, 0]),
                writes: RefCell::default(),
                reports: RefCell::default(),
                bad_ack: Cell::new(false),
                after_removal: Cell::default(),
                endpoints: RefCell::default(),
            })
        }
        fn notify(&self, data: &[u8]) {
            self.reports.borrow_mut().push(data.to_vec());
        }
        fn start(self: &Rc<Self>) -> Result<Pairing> {
            self.start_for(DOCK, Kind::Mouse)
        }
        fn start_for(self: &Rc<Self>, receiver: u16, kind: Kind) -> Result<Pairing> {
            let mut dock = Link {
                pid: receiver,
                io: Box::new(Feature(self.clone(), [0; 90])),
            };
            let before = Inventory::read(&mut dock)?;
            Pairing::scan(dock, Box::new(self.clone()), kind, before)
        }
    }
    impl Events for Rc<Rig> {
        fn drain(&mut self) -> Result<Vec<Event>> {
            self.reports
                .borrow_mut()
                .drain(..)
                .filter_map(|r| parse_event(&r).transpose())
                .collect()
        }
    }
    struct Feature(Rc<Rig>, [u8; 90]);
    impl Transport for Feature {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            let mut reply = *packet;
            match (packet[1], packet[6], packet[7], packet[5]) {
                (BASE, 0, 0x87, 4) => reply[8..16].copy_from_slice(&self.0.chips.get()),
                (BASE, 0, 0xbf, 80) => reply[8..15].copy_from_slice(&self.0.slots.get()),
                (0x9f | MOUSE | BASE, 0, 0x46, 1)
                | (0x9f | MOUSE | BASE, 0, 0x41, 3)
                | (0x9f | MOUSE | BASE, 0, 0x42, 2) => {
                    self.0
                        .writes
                        .borrow_mut()
                        .push(packet[7..8 + packet[5] as usize].to_vec());
                    self.0.endpoints.borrow_mut().push(packet[1]);
                    if packet[7] == 0x42
                        && let Some(slots) = self.0.after_removal.take()
                    {
                        self.0.slots.set(slots);
                        if self.0.bad_ack.get() {
                            bail!("Lost unpair reply");
                        }
                    }
                    if self.0.bad_ack.get() {
                        reply[8] = 4;
                    }
                }
                _ => panic!("Unexpected dock command"),
            }
            reply[0] = 2;
            reply[88] = reply[2..88].iter().fold(0, |v, x| v ^ x);
            self.1 = reply;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.1)
        }
    }
    fn poll(session: &mut Pairing) -> Result<bool> {
        let receiver = session.dock.pid;
        let result = session.advance(|| Ok(vec![receiver]))?;
        if let Some(&[pid]) = session.found() {
            session.confirm(receiver, pid)?;
            return Ok(session.advance(|| Ok(vec![receiver]))?.is_some());
        }
        Ok(result.is_some())
    }

    fn reviewed(rig: &Rc<Rig>) -> Result<Review> {
        Review::from_link(Link {
            pid: DOCK,
            io: Box::new(Feature(rig.clone(), [0; 90])),
        })
    }
    const BOTH: [u8; 7] = [2, 1, 0, 232, 1, 2, 92];
    #[test]
    fn keyboards_have_a_separate_slot_only_on_multi_device_receivers() -> Result<()> {
        for &(k, _) in KEYBOARDS {
            if matches!(k, 0x027b | 0x02f5) {
                assert!(original::host(k));
                assert!(RECEIVERS.iter().all(|r| !supports(r.0, k)));
                continue;
            }
            for receiver in [DOCK, HYPERFLUX] {
                assert!(supports(receiver, k));
                assert_eq!(slots(receiver, &SLEEP, k)?, Status::Empty);
                assert!(
                    check_connections(receiver, k, &[receiver]).is_ok(),
                    "{k:04X}"
                );
                assert!(check_connections(receiver, k, &[receiver, k]).is_err());
            }
            assert!(!supports(DOCK_PRO, k));
            assert_eq!(
                supports(HYPERPOLLING, k),
                matches!(k, 0x2c9 | 0x2d2 | 0x2d5)
            );
        }
        assert_eq!(slots(DOCK, &BOTH, DONGLE)?, Status::Awake);
        assert_eq!(slots(DOCK, &BOTH, 0x25c)?, Status::Awake);
        assert_eq!(slots(DOCK, &BOTH, 0x271)?, Status::Occupied);
        for (device, expected) in [(0x25c, 0x1f), (DONGLE, 0x9f)] {
            assert_eq!(Kind::of(device).tx(DOCK), expected);
            assert_eq!(Kind::of(device).tx(HYPERFLUX), expected);
        }
        assert_eq!(Kind::Mouse.tx(DOCK_PRO), 0xff);
        for receiver in [DOCK, HYPERFLUX] {
            assert_eq!(Kind::Mouse.pairing_tx(receiver), 0x1f);
            assert_eq!(Kind::Keyboard.pairing_tx(receiver), 0x9f);
        }
        // Single-device receivers route mouse discovery and binding
        // separately from inventory and removal. They have no keyboard slot.
        assert_eq!(Kind::Mouse.pairing_tx(DOCK_PRO), 0x1f);
        assert_eq!(Kind::Keyboard.pairing_tx(DOCK_PRO), BASE);
        assert_eq!(Kind::Mouse.pairing_tx(HYPERPOLLING), 0x1f);
        assert_eq!(Kind::Keyboard.pairing_tx(HYPERPOLLING), 0x9f);
        Ok(())
    }
    #[test]
    fn hyperpolling_checks_both_chips_and_keeps_a_single_guest_even_with_two_records() -> Result<()>
    {
        let rig = Rig::new();
        let read = || {
            Review::from_link(Link {
                pid: HYPERPOLLING,
                io: Box::new(Feature(rig.clone(), [0; 90])),
            })
        };
        for bad in [
            [0; 8],
            [4, 1, 0, 0, 4, 1, 0, 0],
            [3, 2, 0, 0, 3, 1, 0, 0],
            [3, 2, 0, 0, 0, 0, 0, 0],
        ] {
            rig.chips.set(bad);
            assert!(read().is_err());
        }
        for major in [0, 1, 2] {
            rig.chips.set([major, 1, 0, 0, major, 1, 0, 0]);
            let inventory = read()?.inventory;
            assert!(inventory.available(Kind::Mouse) && !inventory.available(Kind::Keyboard));
            assert_eq!(inventory.status(0x02d5), Status::Occupied);
        }
        let before = read()?;
        rig.chips.set([3, 2, 0, 0, 3, 2, 0, 0]);
        assert!(before.claim(HYPERPOLLING).is_err());
        let inventory = read()?.inventory;
        assert!(!inventory.available(Kind::Mouse) && inventory.available(Kind::Keyboard));
        assert_eq!(inventory.status(0x02d5), Status::Empty);
        assert_eq!(inventory.status(DONGLE), Status::Occupied);
        rig.slots.set([2, 0, 255, 255, 0, 2, 0xd5]);
        let inventory = read()?.inventory;
        assert_eq!(inventory.status(0x02d5), Status::Asleep);
        assert!(!inventory.available(Kind::Mouse) && !inventory.available(Kind::Keyboard));
        for bad in [
            [2, 1, 0, 0xcd, 0, 255, 255],
            [2, 1, 0, 0xcd, 0, 2, 0xd5],
            [2, 1, 2, 0x90, 0, 255, 255],
        ] {
            rig.slots.set(bad);
            assert!(!read()?.inventory.known());
            assert!(rig.start_for(HYPERPOLLING, Kind::Keyboard).is_err());
        }
        assert!(rig.writes.borrow().is_empty());
        rig.slots.set(EMPTY);
        let mut session = rig.start_for(HYPERPOLLING, Kind::Keyboard)?;
        rig.notify(&[5, 0x37, 2, 1, 2, 0xd5, 0, 0]);
        session.advance(|| Ok(vec![HYPERPOLLING]))?;
        session.confirm(HYPERPOLLING, 0x2d5)?;
        rig.chips.set([2, 1, 0, 0, 2, 1, 0, 0]);
        assert!(session.advance(|| Ok(vec![HYPERPOLLING])).is_err());
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        Ok(())
    }

    #[test]
    fn discovery_alone_never_binds_and_a_sleeping_neighbor_must_survive() -> Result<()> {
        let rig = Rig::new();
        rig.slots.set(SLEEP);
        let mut p = rig.start_for(DOCK, Kind::Keyboard)?;
        rig.notify(&[5, 0x37, 2, 1, 2, 92, 0, 0]);
        for _ in 0..3 {
            assert_eq!(p.advance(|| Ok(vec![DOCK]))?, None);
        }
        assert_eq!(p.found(), Some(&[0x25c][..]));
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        assert!(p.confirm(DOCK, DONGLE).is_err());
        p.confirm(DOCK, 0x25c)?;
        assert_eq!(p.advance(|| Ok(vec![DOCK]))?, None);
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1], vec![0x41, 1, 2, 92]]);
        assert_eq!(*rig.endpoints.borrow(), [0x9f, 0x9f]);
        rig.slots.set(BOTH);
        assert_eq!(p.advance(|| Ok(vec![DOCK]))?, Some(0x25c));
        let before = Inventory::parse(DOCK, &SLEEP)?;
        assert!(
            before
                .paired(&Inventory::parse(DOCK, &[2, 1, 2, 92, 0, 255, 255])?, 0x25c)
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn changing_the_neighbor_after_discovery_refuses_confirmation() -> Result<()> {
        let rig = Rig::new();
        rig.slots.set([2, 1, 2, 92, 0, 255, 255]);
        let mut p = rig.start()?;
        rig.notify(&FOUND);
        assert_eq!(p.advance(|| Ok(vec![DOCK]))?, None);
        rig.slots.set(EMPTY);
        p.confirm(DOCK, DONGLE)?;
        assert!(p.advance(|| Ok(vec![DOCK])).is_err());
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        Ok(())
    }
    #[test]
    fn dock_releases_once_after_confirmation_then_rechecks_the_bind() -> Result<()> {
        for fault in 0..6 {
            let rig = Rig::new();
            rig.slots.set(ACTIVE);
            let mut pairing = rig.start_for(DOCK, Kind::Keyboard)?;
            rig.notify(&[5, 0x37, 2, 1, 2, 92, 0, 0]);
            let calls = Cell::new(0);
            let usb = || {
                Ok(if fault == 4 && calls.get() != 0 {
                    vec![DOCK, 0x25c]
                } else {
                    vec![DOCK]
                })
            };
            let release = |list: Inventory| {
                assert_eq!(list.status(DONGLE), Status::Awake);
                assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
                calls.set(calls.get() + 1);
                match fault {
                    1 => bail!("Failed to restore a preview"),
                    2 => rig.slots.set(EMPTY),
                    3 => rig.notify(&FOUND),
                    _ => (),
                }
                Ok(())
            };
            pairing.advance_with(usb, release)?;
            pairing.advance_with(usb, release)?;
            assert_eq!(calls.get(), 0);
            pairing.confirm(DOCK, 0x25c)?;
            if fault == 5 {
                rig.slots.set(EMPTY);
            }
            let bind = pairing.advance_with(usb, release);
            if fault == 0 {
                bind?;
                rig.slots.set(BOTH);
                assert_eq!(pairing.advance_with(usb, release)?, Some(0x25c));
                assert_eq!(*rig.writes.borrow(), [vec![0x46, 1], vec![0x41, 1, 2, 92]]);
            } else {
                assert!(bind.is_err());
                assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
            }
            assert!(pairing.advance_with(usb, release).is_err());
            assert_eq!(calls.get(), i32::from(fault != 5));
        }
        Ok(())
    }

    #[test]
    fn dock_unpair_never_releases_on_stale_review_or_commits_after_a_failed_release() -> Result<()>
    {
        for fault in 0..4 {
            let rig = Rig::new();
            rig.slots.set(BOTH);
            let review = reviewed(&rig)?;
            if fault == 1 {
                rig.slots.set(ACTIVE);
            }
            let mut released = false;
            rig.after_removal.set(Some(ACTIVE));
            let result = review.remove_after(DOCK, 0x25c, |slots| {
                assert!(rig.writes.borrow().is_empty());
                released = true;
                assert_eq!(slots, Inventory::parse(DOCK, &BOTH)?);
                match fault {
                    2 => bail!("Lost acknowledgement"),
                    3 => rig.slots.set(EMPTY),
                    _ => (),
                }
                Ok(())
            });
            assert_eq!(released, fault != 1);
            assert_eq!(result.is_ok(), fault == 0);
            assert_eq!(rig.writes.borrow().len(), usize::from(fault == 0));
        }
        Ok(())
    }

    #[test]
    fn unpair_never_repeats_a_write_and_requires_the_other_slot_to_survive() -> Result<()> {
        for ack_lost in [true, false] {
            let rig = Rig::new();
            rig.slots.set(BOTH);
            rig.bad_ack.set(ack_lost);
            rig.after_removal.set(Some(SLEEP));
            let result = reviewed(&rig)?.remove(DOCK, 0x25c)?;
            assert_eq!(result.status(DONGLE), Status::Asleep);
            assert_eq!(result.status(0x25c), Status::Empty);
            assert_eq!(*rig.writes.borrow(), [vec![0x42, 2, 92]]);
            assert_eq!(*rig.endpoints.borrow(), [0x1f]);
        }
        let rig = Rig::new();
        rig.slots.set(BOTH);
        rig.after_removal.set(Some(EMPTY));
        assert!(reviewed(&rig)?.remove(DOCK, DONGLE).is_err());
        assert_eq!(*rig.writes.borrow(), [vec![0x42, 0, 232]]);
        assert_eq!(*rig.endpoints.borrow(), [0x9f]);
        Ok(())
    }
    #[test]
    fn removal_preflight_never_writes_or_authorizes_a_later_pairing() -> Result<()> {
        let rig = Rig::new();
        rig.slots.set(BOTH);
        let mut review = reviewed(&rig)?;
        assert!(review.validate(HYPERFLUX, Some(DONGLE)).is_err());
        assert!(review.validate(DOCK, Some(0x271)).is_err());
        review.validate(DOCK, Some(DONGLE))?;
        assert!(rig.writes.borrow().is_empty());
        rig.slots.set(ACTIVE);
        assert!(review.validate(DOCK, Some(DONGLE)).is_err());
        assert!(review.remove(DOCK, DONGLE).is_err());
        assert!(rig.writes.borrow().is_empty());
        Ok(())
    }
    #[test]
    fn stale_unpair_wrong_pid_or_unknown_neighbor_sends_nothing() -> Result<()> {
        let rig = Rig::new();
        rig.slots.set(ACTIVE);
        assert!(reviewed(&rig)?.remove(DOCK, 0x25c).is_err());
        let review = reviewed(&rig)?;
        rig.slots.set(BOTH);
        assert!(review.remove(DOCK, DONGLE).is_err());
        rig.slots.set([2, 1, 0, 232, 0, 0, 3]);
        assert!(reviewed(&rig)?.remove(DOCK, DONGLE).is_err());
        assert!(rig.writes.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn scan_bind_and_unpair_use_the_confirmed_receiver_and_category() -> Result<()> {
        for (receiver, pid, pairing_tx, unpair_tx) in [
            (DOCK, 0x00e3u16, 0x1f, 0x9f),
            (DOCK, 0x0290, 0x9f, 0x1f),
            (HYPERFLUX, 0xb007, 0x1f, 0x9f),
            (HYPERFLUX, 0x0290, 0x9f, 0x1f),
            (HYPERPOLLING, 0xb005, 0x1f, 0xff),
            (HYPERPOLLING, 0x02c9, 0x9f, 0xff),
            (HYPERPOLLING, 0x02d2, 0x9f, 0xff),
            (HYPERPOLLING, 0x02d5, 0x9f, 0xff),
            (DOCK_PRO, 0x00a8, 0x1f, 0xff),
            (DOCK_PRO, 0xb00b, 0x1f, 0xff),
        ] {
            let rig = Rig::new();
            let [hi, lo] = pid.to_be_bytes();
            let single = matches!(receiver, DOCK_PRO | HYPERPOLLING);
            if receiver == HYPERPOLLING && keyboard(pid) {
                rig.chips.set([3, 2, 0, 0, 3, 2, 0, 0]);
            }
            if single {
                rig.slots.set([1, 0, 255, 255, 0, 0, 0]);
            }
            let empty = rig.slots.get();
            let mut session = rig.start_for(receiver, Kind::of(pid))?;
            rig.notify(&[5, 0x37, 2, 1, hi, lo, 0, 0]);
            assert_eq!(session.advance(|| Ok(vec![receiver]))?, None);
            assert_eq!(session.found(), Some(&[pid][..]));
            assert!(session.confirm(receiver, DONGLE).is_err());
            assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
            session.confirm(receiver, pid)?;
            assert_eq!(session.advance(|| Ok(vec![receiver]))?, None);
            rig.slots.set(if single {
                [1, 1, hi, lo, 0, 0, 0]
            } else {
                [2, 0, 255, 255, 1, hi, lo]
            });
            assert_eq!(session.advance(|| Ok(vec![receiver]))?, Some(pid));
            assert_eq!(*rig.writes.borrow(), [vec![0x46, 1], vec![0x41, 1, hi, lo]]);
            assert_eq!(*rig.endpoints.borrow(), [pairing_tx, pairing_tx]);
            drop(session);
            let review = Review::from_link(Link {
                pid: receiver,
                io: Box::new(Feature(rig.clone(), [0; 90])),
            })?;
            rig.after_removal.set(Some(empty));
            let after = review.remove(receiver, pid)?;
            assert_eq!(after.status(pid), Status::Empty);
            assert_eq!(rig.writes.borrow()[2], [0x42, hi, lo]);
            assert_eq!(*rig.endpoints.borrow(), [pairing_tx, pairing_tx, unpair_tx]);
        }
        let rig = Rig::new();
        assert!(rig.start_for(DOCK_PRO, Kind::Keyboard).is_err());
        assert!(rig.start_for(HYPERPOLLING, Kind::Keyboard).is_err());
        assert!(rig.start_for(0x7e, Kind::Mouse).is_err());
        assert!(rig.writes.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn original_dock_never_retries_an_unconfirmed_scan_or_bind_on_the_linker() -> Result<()> {
        for fail_scan in [true, false] {
            let rig = Rig::new();
            rig.slots.set([1, 0, 255, 255, 0, 0, 0]);
            rig.bad_ack.set(fail_scan);
            let scan = rig.start_for(DOCK_PRO, Kind::Mouse);
            if fail_scan {
                assert!(scan.is_err());
                assert_eq!(*rig.endpoints.borrow(), [MOUSE]);
            } else {
                let mut session = scan?;
                rig.notify(&[5, 0x37, 2, 1, 0, 0xa8, 0, 0]);
                session.advance(|| Ok(vec![DOCK_PRO]))?;
                assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
                session.confirm(DOCK_PRO, 0xa8)?;
                rig.bad_ack.set(true);
                assert!(session.advance(|| Ok(vec![DOCK_PRO])).is_err());
                assert!(session.advance(|| Ok(vec![DOCK_PRO])).is_err());
                assert_eq!(*rig.endpoints.borrow(), [MOUSE, MOUSE]);
            }
        }
        Ok(())
    }

    #[test]
    fn catalog_scans_require_a_compatible_discovery_before_confirmation() -> Result<()> {
        for &(receiver, _) in RECEIVERS {
            for &(pid, _) in MICE.iter().chain(KEYBOARDS) {
                let rig = Rig::new();
                let kind = Kind::of(pid);
                let scan = rig.start_for(receiver, kind);
                if kind == Kind::Keyboard && !matches!(receiver, DOCK | HYPERFLUX) {
                    assert!(scan.is_err());
                    assert!(rig.writes.borrow().is_empty());
                    continue;
                }
                let mut session = scan?;
                assert!(session.confirm(receiver, pid).is_err());
                let [hi, lo] = pid.to_be_bytes();
                rig.notify(&[5, 0x37, 2, 1, hi, lo, 0, 0]);
                let read = session.advance(|| Ok(vec![receiver]));
                assert_eq!(
                    read.is_ok(),
                    supports(receiver, pid),
                    "{receiver:04x}/{pid:04x}"
                );
                if read.is_ok() {
                    assert_eq!(session.found(), Some(&[pid][..]));
                    assert!(session.confirm(0, pid).is_err());
                    assert!(session.confirm(receiver, 0).is_err());
                    session.confirm(receiver, pid)?;
                    assert!(session.confirm(receiver, pid).is_err());
                }
                assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
            }
        }
        Ok(())
    }

    #[test]
    fn first_dock_pro_lists_distinct_compatible_mice_and_pairs_only_the_selected_radio()
    -> Result<()> {
        let rig = Rig::new();
        let mut session = rig.start_for(DOCK_PRO, Kind::Mouse)?;
        // Keyboard, original Basilisk V3 Pro, and Basilisk V3 Pro 35K.
        rig.notify(&[5, 0x37, 2, 3, 2, 92, 0, 0, 0, 0xab, 0, 0, 0, 0xcd, 0, 128]);
        for _ in 0..2 {
            assert_eq!(session.advance(|| Ok(vec![DOCK_PRO]))?, None);
        }
        assert_eq!(session.found(), Some(&[0xab, 0xcd][..]));
        assert!(session.confirm(DOCK_PRO, 0x25c).is_err());
        assert!(session.confirm(DOCK_PRO, DONGLE).is_err());
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        session.confirm(DOCK_PRO, 0xcd)?;
        assert_eq!(session.advance(|| Ok(vec![DOCK_PRO]))?, None);
        rig.slots.set([2, 1, 0, 0xcd, 0, 255, 255]);
        assert_eq!(session.advance(|| Ok(vec![DOCK_PRO]))?, Some(0xcd));
        assert_eq!(*rig.endpoints.borrow(), [MOUSE, MOUSE]);
        assert_eq!(
            *rig.writes.borrow(),
            [vec![0x46, 1], vec![0x41, 1, 0, 0xcd]]
        );
        Ok(())
    }

    #[test]
    fn only_unique_disconnected_candidates_are_offered() -> Result<()> {
        for excluded in [0xcc, 0xcd, 0xce] {
            let rig = Rig::new();
            let mut session = rig.start_for(DOCK_PRO, Kind::Mouse)?;
            rig.notify(&[5, 0x37, 2, 2, 0, 0xcd, 0, 0, 0, 0xab, 0, 0]);
            session.advance(|| Ok(vec![DOCK_PRO, excluded]))?;
            assert_eq!(session.found(), Some(&[0xab][..]));
            assert!(session.confirm(DOCK_PRO, 0xcd).is_err());
            session.confirm(DOCK_PRO, 0xab)?;
            session.advance(|| Ok(vec![DOCK_PRO, excluded]))?;
            assert_eq!(
                *rig.writes.borrow(),
                [vec![0x46, 1], vec![0x41, 1, 0, 0xab]]
            );
        }
        let rig = Rig::new();
        let mut session = rig.start_for(DOCK_PRO, Kind::Mouse)?;
        rig.notify(&[5, 0x37, 2, 3, 0, 0xcd, 0, 0, 0, 0xab, 0, 0, 0, 0xcd, 0, 128]);
        session.advance(|| Ok(vec![DOCK_PRO]))?;
        assert_eq!(session.found(), Some(&[0xab][..]));
        assert!(session.confirm(DOCK_PRO, 0xcd).is_err());
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        Ok(())
    }

    #[test]
    fn no_bind_after_discovery_times_out_or_the_connection_changes() -> Result<()> {
        for condition in 0..5 {
            let rig = Rig::new();
            let mut session = rig.start_for(DOCK_PRO, Kind::Mouse)?;
            rig.notify(&[5, 0x37, 2, 1, 0, 0xcd, 0, 0]);
            assert_eq!(session.advance(|| Ok(vec![DOCK_PRO]))?, None);
            let mut attached = vec![DOCK_PRO];
            session.confirm(DOCK_PRO, 0xcd)?;
            match condition {
                0 => session.started -= TIMEOUT,
                1 => attached.push(0xcc), // USB
                2 => attached.push(0xce), // Bluetooth
                3 => rig.notify(&FOUND),
                _ => attached.clear(),
            }
            assert!(session.advance(|| Ok(attached.clone())).is_err());
            assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        }
        Ok(())
    }

    #[test]
    fn require_scan_end_then_verify_single_active_radio() -> Result<()> {
        let rig = Rig::new();
        let mut session = rig.start()?;
        rig.notify(&[5, 0x37, 1]);
        assert!(!poll(&mut session)?);
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        rig.notify(&FOUND);
        assert!(!poll(&mut session)?);
        rig.notify(&[9, 0x36, 2]);
        assert!(!poll(&mut session)?);
        rig.slots.set(SLEEP);
        assert!(!poll(&mut session)?);
        rig.slots.set(ACTIVE);
        session.last_check = Some(Instant::now() - Duration::from_secs(1));
        assert!(poll(&mut session)?);
        assert!(poll(&mut session).is_err());
        assert_eq!(*rig.writes.borrow(), [vec![0x46, 1], vec![0x41, 1, 0, 232]]);
        assert_eq!(*rig.endpoints.borrow(), [0x1f, 0x1f]);
        Ok(())
    }

    #[test]
    fn pairing_notification_triggers_immediate_readback_between_slot_checks() -> Result<()> {
        let rig = Rig::new();
        let mut session = rig.start()?;
        rig.notify(&FOUND);
        assert!(!poll(&mut session)?);
        assert!(!poll(&mut session)?);
        rig.slots.set(ACTIVE);
        rig.notify(&[9, 0x36, 2]);
        assert!(poll(&mut session)?);
        Ok(())
    }

    #[test]
    fn no_scan_on_occupied_sleeping_or_stale_dock() {
        for state in [
            ACTIVE,
            SLEEP,
            [2, 0, 255, 255, 0, 0, 168],
            [2, 1, 0, 232, 1, 0, 168],
        ] {
            let rig = Rig::new();
            rig.slots.set(state);
            assert!(rig.start().is_err());
            assert!(rig.writes.borrow().is_empty());
        }
        let rig = Rig::new();
        rig.notify(&FOUND);
        assert!(rig.start().is_err());
        assert!(rig.writes.borrow().is_empty());
    }

    #[test]
    fn wrong_ambiguous_or_changed_target_cannot_trigger_bind() -> Result<()> {
        for report in [
            &[5, 0x37, 2, 1, 0, 0x42, 0, 0][..],
            &[5, 0x37, 2, 1, 2, 92, 0, 0],
            &[5, 0x37, 2, 2, 0, 232, 0, 0, 0, 232, 0, 0],
            &[9, 0x36, 2],
        ] {
            let rig = Rig::new();
            let mut session = rig.start()?;
            rig.notify(report);
            assert!(poll(&mut session).is_err());
            rig.notify(&FOUND);
            assert!(poll(&mut session).is_err());
            assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        }
        for condition in 0..4 {
            let rig = Rig::new();
            let mut session = rig.start()?;
            rig.notify(&FOUND);
            let mut devices = vec![DOCK];
            match condition {
                0 => rig.slots.set(SLEEP),
                1 => devices.push(DONGLE),
                2 => session.started -= TIMEOUT,
                _ => rig.notify(&FOUND),
            }
            assert!(session.advance(|| Ok(devices.clone())).is_err());
            assert_eq!(*rig.writes.borrow(), [vec![0x46, 1]]);
        }
        Ok(())
    }

    #[test]
    fn never_unpair_or_repeat_after_uncertain_write_or_wrong_readback() -> Result<()> {
        for bad_ack in [true, false] {
            let rig = Rig::new();
            let mut session = rig.start()?;
            rig.bad_ack.set(bad_ack);
            rig.notify(&FOUND);
            if !bad_ack {
                assert!(!poll(&mut session)?);
                rig.notify(&[5, 0x36, 2]);
                rig.slots.set([2, 1, 0, 168, 0, 255, 255]);
            }
            assert!(poll(&mut session).is_err());
            assert!(poll(&mut session).is_err());
            drop(session);
            assert_eq!(*rig.writes.borrow(), [vec![0x46, 1], vec![0x41, 1, 0, 232]]);
        }
        Ok(())
    }
}
