//! A radio ID is a logical child, never proof of a directly attached USB
//! device. Snapshot all receivers once on the hardware worker. Keep the
//! original receiver handle and verify its slot again before every write.
use super::*;
use crate::catalog::units::{self, Scope, Unit};
use crate::link::Transport;
use std::collections::{BTreeMap, BTreeSet};
mod input;
pub use input::InputSource;

pub type Routes = BTreeMap<u16, u16>;

pub fn discover(usb: &[u16]) -> (Routes, bool) {
    let (routes, dock) = discover_with_dock(usb);
    (routes, dock.is_some_and(|s| s.devices().count() > 1))
}

/// Keep the actual dock slots from the same scan. The list of awake
/// catalog children omits sleeping devices and the dedicated Naga.
pub fn discover_with_dock(usb: &[u16]) -> (Routes, Option<Inventory>) {
    let (routes, slots) = discover_slots(usb);
    (routes, slots.get(&DOCK).copied())
}

/// Preserve the distinction between an observed sleep and an absent,
/// unreadable or ambiguous child. Reuse the same reads used for routing.
pub fn discover_slots(usb: &[u16]) -> (Routes, BTreeMap<u16, Inventory>) {
    discover_slots_at(usb, &BTreeMap::new())
}

/// Keep each receiver on the USB arrival captured at the start of this
/// scan, even if another device of the same model appears during discovery.
pub fn discover_slots_at(
    usb: &[u16],
    arrivals: &BTreeMap<u16, Unit>,
) -> (Routes, BTreeMap<u16, Inventory>) {
    inspect_receivers(usb, arrivals, |pid| {
        let mut link = open_controls(pid).ok()?;
        Inventory::read_for_scan(&mut link).ok()
    })
}

fn inspect_receivers(
    usb: &[u16],
    arrivals: &BTreeMap<u16, Unit>,
    mut inspect: impl FnMut(u16) -> Option<Inventory>,
) -> (Routes, BTreeMap<u16, Inventory>) {
    let lists = receivers()
        .map(|r| r.0)
        .chain(turret::receivers())
        .filter(|pid| usb.contains(pid))
        .filter_map(|pid| {
            let slots = match arrivals.get(&pid) {
                Some(&unit)
                    if !unit.bluetooth && unit.pid == pid && units::accepts(pid, || Some(unit)) =>
                {
                    Scope::Device(unit).run(|| inspect(pid))
                }
                Some(_) => None,
                None => inspect(pid),
            };
            Some((pid, slots?))
        })
        .collect::<BTreeMap<_, _>>();
    (resolve(usb, lists.values().copied()), lists)
}

pub(crate) fn resolve(usb: &[u16], lists: impl Iterator<Item = Inventory>) -> Routes {
    let mut seen = BTreeSet::new();
    let mut routes = Routes::new();
    let mut ambiguous = BTreeSet::new();
    for list in lists.filter(|list| list.known() && usb.contains(&list.receiver)) {
        for d in list.devices().filter(|d| d.awake) {
            if d.pid == list.receiver {
                continue;
            }
            let Some(p) = PRODUCTS.get(&d.pid) else {
                continue;
            };
            if usb
                .iter()
                .any(|id| PRODUCTS.get(id).is_some_and(|q| q.model == p.model))
            {
                continue;
            }
            if !seen.insert(p.model) {
                ambiguous.insert(p.model);
            }
            // A dedicated mouse/dock pair owns separate device and receiver
            // lighting. Keep using that route when it is available.
            if crate::routes::paired_route(list.receiver, d.pid).is_none() {
                routes.insert(d.pid, list.receiver);
            }
        }
    }
    routes.retain(|pid, _| !ambiguous.contains(&PRODUCTS[pid].model));
    routes
}

fn open_controls(receiver: u16) -> Result<Link> {
    if fixed_children(receiver).is_some() {
        return Ok(Link {
            pid: receiver,
            io: open_interface(receiver, 0, None)?,
        });
    }
    open_receiver(receiver)
}

pub fn controls(pid: u16, routes: &Routes) -> Result<Link> {
    if let Some(&receiver) = routes.get(&pid) {
        if fixed_children(receiver).is_some() {
            return turret::attach(open_controls(receiver)?, pid);
        }
        return Radio::attach(open_receiver(receiver)?, pid);
    }
    PRODUCTS
        .get(&pid)
        .context("Unknown control device")?
        .open_controls()
}

pub fn dedicated(pid: u16, routes: &Routes) -> Result<Link> {
    if routes.contains_key(&pid) {
        controls(pid, routes)
    } else {
        Link::connect(pid)
    }
}

/// Keep the firmware check, paired slot list and child GETs on the
/// receiver selected by --via. Do not include names or USB paths.
pub fn diagnostic(pid: u16, receiver: u16) -> Result<(Link, String)> {
    diagnostic_on(pid, open_controls(receiver)?)
}

fn diagnostic_on(pid: u16, mut receiver: Link) -> Result<(Link, String)> {
    receiver.io = Box::new(crate::link::ReadOnly(receiver.io));
    let id = receiver.pid;
    if fixed_children(id).is_some() {
        return Ok((
            turret::attach(receiver, pid)?,
            format!("Fixed receiver {id:04X}  Device {pid:04X} awake"),
        ));
    }
    let slots = Inventory::read(&mut receiver)
        .with_context(|| format!("Could not read paired devices on receiver {id:04X}"))?;
    let devices = slots
        .devices()
        .map(|d| {
            let status = if d.awake { "awake" } else { "asleep" };
            format!("{:04X} {status}", d.pid)
        })
        .collect::<Vec<_>>()
        .join(", ");
    ensure!(
        slots.known(),
        "Receiver {id:04X} reported an unknown or ambiguous pairing ({devices})"
    );
    match slots.status(pid) {
        Status::Awake => (),
        Status::Asleep => {
            bail!("Receiver {id:04X} reported {devices}. Wake {pid:04X} and try again.")
        }
        Status::Empty if devices.is_empty() => {
            bail!("Receiver {id:04X} reported no paired devices.")
        }
        Status::Empty | Status::Occupied => {
            bail!("Receiver {id:04X} did not list {pid:04X}. It reported {devices}.")
        }
    }
    let firmware = crate::catalog::firmware::diagnostic_versions(&mut receiver)
        .device
        .map_or_else(|| "unavailable".into(), |v| v.to_string());
    ensure!(
        slots == Inventory::read(&mut receiver)?,
        "Receiver pairing changed during read."
    );
    let link = Radio::from_inventory(receiver, pid, slots, false)?;
    Ok((
        link,
        format!("Receiver firmware  {firmware}\nPaired devices  {devices}"),
    ))
}

struct Radio {
    receiver: Link,
    pid: u16,
    checked: Instant,
    attached: Inventory,
    pin_slot: bool,
    shared: bool,
}
impl Radio {
    fn attach(mut receiver: Link, pid: u16) -> Result<Link> {
        let slots = Inventory::read(&mut receiver)?;
        Self::from_inventory(receiver, pid, slots, false)
    }
    fn from_inventory(receiver: Link, pid: u16, slots: Inventory, pin_slot: bool) -> Result<Link> {
        ensure!(
            receiver.pid == slots.receiver
                && receiver.pid != pid
                && slots.status(pid) == Status::Awake,
            "Wake the paired device and refresh."
        );
        Ok(Link {
            pid,
            io: Box::new(Self {
                receiver,
                pid,
                checked: Instant::now(),
                attached: slots,
                pin_slot,
                shared: slots.devices().count() > 1,
            }),
        })
    }
    fn verify(&mut self) -> Result<Inventory> {
        let list = self.attached.refresh(&mut self.receiver)?;
        if original::host(self.receiver.pid) || self.receiver.pid == HYPERPOLLING {
            self.attached.unchanged(&list)?;
        }
        ensure!(
            list.status(self.pid) == Status::Awake
                && (!self.pin_slot || self.attached.same_awake_child(&list, self.pid)),
            "Paired device changed or went to sleep. Refresh the receiver."
        );
        self.shared = list.devices().count() > 1;
        self.checked = Instant::now();
        Ok(list)
    }

    // 00:40 sits between the pairing commands. Check the report against
    // the addressed child and recheck its limits on the same handle.
    fn check_polling(&mut self, report: &[u8; 90]) -> Result<()> {
        use crate::catalog::{Control, polling};
        let read = report[7] == 0xc0;
        // The HyperPolling dongle also accepts a one-byte live GET. It
        // must never authorize a short SET, a slot read or another bank.
        let short_live = read
            && report[5] == 1
            && report[8] == 0
            && self.receiver.pid == HYPERPOLLING
            && !self.shared
            && self.pid != DONGLE
            && !keyboard(self.pid);
        ensure!(
            (report[5] == 2 || short_live)
                && report[8] <= 5
                && report[10..88].iter().all(|b| *b == 0),
            "Invalid device polling request"
        );
        let hz = if read {
            ensure!(report[9] == 0, "Invalid polling read");
            None
        } else {
            let code = report[9];
            ensure!(code.is_power_of_two(), "Invalid polling rate");
            Some(8000 / u16::from(code))
        };
        let rx = self.receiver.pid;
        let mut mouse = None;
        let rates = if self.pid == DONGLE {
            let r = crate::routes::route(self.pid).via(Some(rx));
            ensure!(
                r.receiver_polling() && report[1] == MOUSE && report[8] == 0 && !self.shared,
                "Polling requires a dedicated high-speed receiver"
            );
            r.rates
        } else if keyboard(self.pid) || original::host(rx) {
            let Some(&control) = PRODUCTS.get(&self.pid).and_then(|p| {
                p.controls
                    .iter()
                    .find(|c| matches!(c, Control::FastPolling { tx, .. } if *tx == report[1]))
            }) else {
                if keyboard(self.pid) {
                    bail!("No high-speed polling command for this keyboard")
                }
                bail!("No high-speed polling command for this mouse and receiver")
            };
            control.rates_for(self.pid)
        } else {
            ensure!(report[1] == MOUSE, "Invalid mouse polling address");
            ensure!(
                crate::catalog::onboard::spec(self.pid).is_some_and(|s| report[8] <= s.slots),
                "Invalid mouse polling selector"
            );
            let mut control = polling::paired_mouse(self.pid, rx, self.shared, None)
                .context("No high-speed polling command for this mouse and receiver")?;
            if self.shared && rx == DOCK && hz == Some(2000) {
                control = polling::verify_shared_2k(&mut self.receiver, self.pid)
                    .context("This receiver cannot use 2000 Hz. Refresh the device.")?;
                self.verify()?;
                ensure!(self.shared, "Receiver changed. Refresh the device.");
            } else if !self.shared
                && hz.is_some_and(|n| n > 1000 && !control.rates_for(self.pid).contains(&n))
            {
                let fw = polling::mouse_firmware(&mut self.receiver);
                self.verify()?;
                ensure!(!self.shared, "Receiver changed. Refresh the device.");
                control = polling::paired_mouse(self.pid, rx, self.shared, fw)
                    .context("Receiver changed. Refresh the device.")?;
            }
            mouse = Some(control);
            control.rates_for(self.pid)
        };
        if let Some(hz) = hz {
            let limit = polling::control_limit(self.pid, Some(rx), self.shared, mouse);
            ensure!(
                rates.contains(&hz) && hz <= limit,
                "This receiver cannot use {hz} Hz. Refresh the device."
            );
        }
        Ok(())
    }
}
impl Transport for Radio {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        Some((self.receiver.pid, self.shared))
    }
    fn send(&mut self, report: &[u8; 90]) -> Result<()> {
        self.send_observed(report, &std::cell::Cell::new(false))
    }
    fn send_observed(&mut self, report: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        self.send_guarded(report, written, None)
    }
    fn send_guarded(
        &mut self,
        report: &[u8; 90],
        written: &std::cell::Cell<bool>,
        check: Option<crate::link::WriteCheck<'_>>,
    ) -> Result<()> {
        // Upper transaction bits select the dual-link endpoint. The low
        // five are request IDs. Never turn a receiver-specific operation
        // (0xe0) into a child command, or send it to the opposite endpoint.
        let endpoint = if keyboard(self.pid) { 0x80 } else { 0 };
        ensure!(
            report[1] & 0xe0 == endpoint,
            "Use the original receiver or cable for this control."
        );
        ensure!(
            !(report[6] == 0 && matches!(report[7] & 127, 0x3f | 0x41 | 0x42 | 0x46)),
            "Use the receiver page for this operation."
        );
        // Threshold and polling reads can resolve a lost acknowledgement.
        // Recheck the child even immediately after a write.
        if report[7] < 128
            || report[6..8] == [7, 0x81]
            || report[6..8] == [0, 0xc0] && self.pid != DONGLE && !keyboard(self.pid)
            || self.checked.elapsed() >= Duration::from_millis(250)
        {
            let current = self.verify()?;
            // Smart Dimming stores a profile setting. Compare with the
            // session's original pair even when a GET refreshed the cache.
            if report[6..8] == [7, 0x13] {
                self.attached.unchanged(&current)?;
            }
        }
        if report[6] == 0 && report[7] & 0x7f == 0x40 {
            self.check_polling(report)?;
        }
        // The child checks above can block after the original Link check.
        if report[7] < 128 {
            crate::catalog::scenes::require_transport_management(self.pid)?;
        }
        self.receiver.io.send_guarded(report, written, check)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.receiver.io.recv()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn a_receiver_scan_cannot_borrow_a_replacement_or_another_workspace() {
        let usb = [DOCK, 0x271, 0x904];
        let arrivals = usb
            .map(|pid| (pid, Unit::new(pid, b"first", 1)))
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut checked = BTreeSet::new();
        Scope::primary().run(|| {
            inspect_receivers(&usb, &arrivals, |pid| {
                checked.insert(pid);
                assert_eq!(units::selected(), Some(arrivals[&pid]));
                assert!(units::accepts(pid, || Some(arrivals[&pid])));
                assert!(!units::accepts(pid, || Some(Unit::new(pid, b"first", 2))));
                assert!(!units::accepts(pid, || Some(Unit::new(pid, b"twin", 1))));
                None
            });
            assert_eq!(units::selected(), None);
        });
        assert_eq!(checked, usb.into_iter().collect());
        Scope::Device(Unit::new(DOCK, b"first", 2)).run(|| {
            inspect_receivers(&usb, &arrivals, |_| panic!("wrong workspace"));
        });
        for wrong in [Unit::paired(DOCK, b"radio"), arrivals[&0x271]] {
            inspect_receivers(&[DOCK], &BTreeMap::from([(DOCK, wrong)]), |_| {
                panic!("wrong receiver")
            });
        }
    }
    fn pair(receiver: u16, mouse: u16, keys: u16) -> Inventory {
        let [a, b] = mouse.to_be_bytes();
        let [c, d] = keys.to_be_bytes();
        Inventory::parse(receiver, &[2, 1, a, b, 1, c, d]).unwrap()
    }
    #[test]
    fn a_single_naga_status_never_opens_a_pairing_or_standalone_dock_route() -> Result<()> {
        for online in [0, 1] {
            let mut dock = crate::simulation::dock([1, online, 0, 0xe8, 0, 0, 0]);
            assert!(Inventory::read(&mut dock).is_err());
            let slots = Inventory::read_for_scan(&mut dock)?;
            assert_eq!(
                slots.status(DONGLE),
                if online == 1 {
                    Status::Awake
                } else {
                    Status::Asleep
                }
            );
            assert!(!slots.standalone_dock());
            assert!(!slots.available(Kind::Mouse) && !slots.available(Kind::Keyboard));
            assert!(resolve(&[DOCK], [slots].into_iter()).is_empty());
        }
        for invalid in [
            [1, 2, 0, 0xe8, 0, 0, 0],
            [1, 1, 0, 0xe8, 0, 255, 255],
            [1, 1, 0, 0xe3, 0, 0, 0],
            [1, 1, 2, 0x90, 0, 0, 0],
            [1, 0, 255, 255, 0, 0, 0],
        ] {
            assert!(Inventory::read_for_scan(&mut crate::simulation::dock(invalid)).is_err());
        }
        Ok(())
    }
    #[test]
    fn standalone_dock_requires_known_slots_without_a_naga() {
        assert!(pair(DOCK, 0xe3, 0x290).standalone_dock());
        assert!(!pair(DOCK, DONGLE, 0x290).standalone_dock());
        assert!(!pair(DOCK, 0xe3, 0x777).standalone_dock());
        assert!(!pair(DOCK, 0xe3, 0xa8).standalone_dock());
        assert!(!pair(HYPERFLUX, 0xe3, 0x290).standalone_dock());
        assert!(Inventory::parse(DOCK, &[1, 1, 0, 0xe3]).is_err());
        assert!(Inventory::parse(DOCK, &[2, 1, 0, 0xe3, 0]).is_err());
        for (pid, available) in [(0xe3, true), (0xe8, false)] {
            let asleep = Inventory::parse(DOCK, &[2, 0, 0, pid, 0, 255, 255]).unwrap();
            assert_eq!(asleep.standalone_dock(), available);
        }
    }
    #[test]
    fn logical_devices_require_unique_supported_radios_and_prefer_a_cable() {
        let two = pair(DOCK, 0xa8, 0x25c);
        assert_eq!(
            resolve(&[DOCK], [two].into_iter()),
            Routes::from([(0xa8, DOCK), (0x25c, DOCK)])
        );
        assert_eq!(
            resolve(&[DOCK, 0xa7], [two].into_iter()),
            Routes::from([(0x25c, DOCK)])
        );
        let other = pair(HYPERFLUX, 0xa8, 0x271);
        assert_eq!(
            resolve(&[DOCK, HYPERFLUX], [two, other].into_iter()),
            Routes::from([(0x25c, DOCK), (0x271, HYPERFLUX)])
        );
        assert!(resolve(&[DOCK], [pair(DOCK, 0xa8, 0x777)].into_iter()).is_empty());
        let dedicated = pair(DOCK, DONGLE, 0x25c);
        assert_eq!(
            resolve(&[DOCK], [dedicated].into_iter()),
            Routes::from([(0x25c, DOCK)])
        );
        let asleep = Inventory::parse(DOCK, &[2, 0, 0, 0xa8, 1, 2, 0x5c]).unwrap();
        assert_eq!(
            resolve(&[DOCK], [asleep].into_iter()),
            Routes::from([(0x25c, DOCK)])
        );
    }
    #[derive(Default)]
    struct Device {
        slots: [u8; 7],
        original: Option<u16>,
        opt_out: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        forwarded: Vec<(u8, u8, u8)>,
        threshold: u8,
        polling_code: u8,
        polling_requests: Vec<(u8, u8)>,
        live_len: Option<u8>,
        saved_code: Option<u8>,
        active: Option<u8>,
        firmware: [u8; 4],
        firmware_denied: bool,
        unshare_on_firmware: bool,
        dock_firmware: [u8; 4],
        hyperpolling: Option<Kind>,
        keyboard_mode: u8,
    }
    struct Fake(Rc<RefCell<Device>>, [u8; 90]);
    impl Transport for Fake {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.1 = *d;
            self.1[0] = 2;
            let original = self.0.borrow().original;
            if let Some(id) = original
                && d[6..8] == [0, 0xc5]
            {
                let [a, b] = id.to_be_bytes();
                self.1[8..11].copy_from_slice(&[1 + u8::from(keyboard(id)), a, b]);
            } else if d[1] == BASE && d[6..8] == [0, 0x87] && self.0.borrow().hyperpolling.is_some()
            {
                let major = if self.0.borrow().hyperpolling == Some(Kind::Keyboard) {
                    3
                } else {
                    2
                };
                self.1[8..16].copy_from_slice(&[major, 1, 0, 0, major, 1, 0, 0]);
            } else if d[6..8] == [0, 0xbf] && (d[1] == BASE || original.is_some()) {
                self.1[5] = 7;
                self.1[8..15].copy_from_slice(&self.0.borrow().slots);
                if let Some(flag) = self.0.borrow_mut().opt_out.take() {
                    flag.store(true, std::sync::atomic::Ordering::Release);
                }
            } else {
                let mut dev = self.0.borrow_mut();
                let command = (d[1], d[6], d[7]);
                dev.forwarded.push(command);
                match command {
                    (MOUSE, 2, 0x84) => self.1[8..11].copy_from_slice(&[2, 1, 57]),
                    (_, 2, 0x8c) if d[9] == 57 => {
                        let binding = match d[10] {
                            0 => [12, 5, 1, 2, 3, 4, 212],
                            _ => [17, 1, 213, 0, 0, 0, 0],
                        };
                        self.1[11..18].copy_from_slice(&binding);
                    }
                    (MOUSE, 5, 0x84) => self.1[8] = dev.active.unwrap_or(1),
                    (MOUSE, 7, 0x81) => self.1[8] = dev.threshold,
                    (MOUSE, 7, 1) => dev.threshold = d[8],
                    (MOUSE, 0, 0x87) => {
                        self.1[8..12].copy_from_slice(&dev.firmware);
                        if dev.firmware_denied {
                            self.1[0] = 5;
                        }
                        if dev.unshare_on_firmware {
                            dev.slots[4..].copy_from_slice(&[0, 255, 255]);
                        }
                    }
                    (BASE, 0, 0x87) | (MOUSE, 0, 0x93) => {
                        self.1[8..12].copy_from_slice(&dev.dock_firmware)
                    }
                    (MOUSE | 0x9f, 0, 0xc0) => {
                        dev.polling_requests.push((d[5], d[8]));
                        if d[8] == 0 {
                            self.1[5] = dev.live_len.unwrap_or(2);
                            self.1[9] = dev.polling_code;
                        } else {
                            self.1[5] = 2;
                            self.1[9] = dev.saved_code.unwrap_or(dev.polling_code);
                        }
                    }
                    (MOUSE | 0x9f, 0, 0x40) => dev.polling_code = d[9],
                    (MOUSE, 4, 0x85) => self.1[9..13].copy_from_slice(&[10, 40, 10, 40]),
                    (MOUSE, 4, 0x86) if d[8] == 4 => {
                        self.1[5] = 10;
                        self.1[8..18].copy_from_slice(&[4, 1, 1, 0, 12, 128, 12, 128, 12, 128]);
                    }
                    (0x80, 0, 0x84) => self.1[8] = dev.keyboard_mode,
                    (0x80, 0, 4) => dev.keyboard_mode = d[8],
                    (0x80, 5, 0x84 | 0x80) => self.1[8] = 1,
                    (0x80, 5, 0x8a) => self.1[8] = 5,
                    (0x80, 5, 0x81) => self.1[8..10].copy_from_slice(&[1, 1]),
                    _ => {}
                }
            }
            self.1[88] = self.1[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.1)
        }
    }

    #[test]
    fn focused_input_checks_the_reviewed_slot_on_open_and_before_restore() -> Result<()> {
        // A catalog mouse, the dedicated dock, a single-record dock and a
        // shared original keyboard receiver all use the same review rule.
        for (receiver, pid, child, before, after) in [
            (
                DOCK,
                0xa8,
                0xa8,
                [2, 1, 0, 0xa8, 1, 2, 0x5c],
                [2, 1, 2, 0x5c, 1, 0, 0xa8],
            ),
            (
                DOCK,
                DOCK,
                DONGLE,
                [2, 0, 255, 255, 1, 0, 0xe8],
                [2, 1, 0, 0xe8, 0, 255, 255],
            ),
            (
                DOCK,
                DOCK,
                DONGLE,
                [1, 1, 0, 0xe8, 0, 0, 0],
                [2, 1, 0, 0xe8, 0, 255, 255],
            ),
            (
                DOCK_PRO,
                0xa8,
                0xa8,
                [1, 1, 0, 0xa8, 0, 0, 0],
                [2, 1, 0, 0xa8, 0, 255, 255],
            ),
            (
                0x025c,
                0xa8,
                0xa8,
                [2, 1, 2, 0x5c, 1, 0, 0xa8],
                [2, 1, 0, 0xa8, 1, 2, 0x5c],
            ),
        ] {
            let device = Rc::new(RefCell::new(Device {
                slots: before,
                original: original::host(receiver).then_some(receiver),
                ..Default::default()
            }));
            let open = || Link {
                pid: receiver,
                io: Box::new(Fake(device.clone(), [0; 90])),
            };
            let snapshot = Inventory::read_for_scan(&mut open())?;
            let (slot, count) = snapshot.awake_slot(child).unwrap();
            let source = InputSource {
                arrival: Unit::new(receiver, b"dock", 1),
                child: Some((child, slot, count)),
            };
            let routes = if pid == DOCK {
                Routes::new()
            } else {
                Routes::from([(pid, receiver)])
            };
            assert!(source.current(pid, &routes, &BTreeMap::from([(receiver, snapshot)])));
            device.borrow_mut().slots = after;
            assert!(source.attach(open(), pid).is_err());
            assert!(device.borrow().forwarded.is_empty());

            device.borrow_mut().slots = before;
            let mut link = source.attach(open(), pid)?;
            if before[6] == 0x5c {
                device.borrow_mut().slots[4] = 0; // Only the other child slept.
            }
            let set = |link: &mut Link| link.set(4, 5, 7, &[0, 3, 32, 3, 32, 0, 0]);
            set(&mut link)?;
            assert_eq!(device.borrow().forwarded, [(MOUSE, 4, 5)]);
            device.borrow_mut().slots = after;
            assert!(set(&mut link).is_err());
            assert_eq!(device.borrow().forwarded, [(MOUSE, 4, 5)]);
        }
        Ok(())
    }

    #[test]
    fn smart_dimming_rechecks_the_pairing_before_forwarding_a_stored_write() -> Result<()> {
        let alone = [2, 1, 0, 0xcd, 0, 255, 255];
        let shared = [2, 1, 0, 0xcd, 1, 2, 0x5c];
        for (before, after, allowed) in [
            (alone, alone, true),
            (shared, shared, true),
            (shared, [2, 1, 0, 0xcd, 0, 2, 0x5c], true), // Same keyboard asleep.
            (alone, shared, false),
            (shared, alone, false),
            (shared, [2, 1, 0, 0xcd, 1, 2, 0x90], false),
            (alone, [2, 0, 0, 0xcd, 0, 255, 255], false),
            (alone, [2, 1, 0, 0xcd, 1, 0, 0xcd], false),
            (alone, [2, 1, 0, 0xab, 0, 255, 255], false),
        ] {
            let device = Rc::new(RefCell::new(Device {
                slots: before,
                ..Default::default()
            }));
            let mut mouse = Radio::attach(
                Link {
                    pid: DOCK,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
                0xcd,
            )?;
            device.borrow_mut().slots = after;
            if before == shared && after[6] == 0x90 {
                // A GET can refresh the radio while the editor is open.
                // Replacing one keyboard with another still looks shared.
                mouse.request(MOUSE, 7, 0x81, 1, &[])?;
                assert_eq!(device.borrow().forwarded, &[(MOUSE, 7, 0x81)]);
                device.borrow_mut().forwarded.clear();
            }
            let result = crate::link::commands::SMART_DIMMING.write(&mut mouse, 3, &[1, 1, 1]);
            assert_eq!(result.is_ok(), allowed, "{before:?} → {after:?}");
            let forwarded = &device.borrow().forwarded;
            if allowed {
                assert_eq!(forwarded, &[(MOUSE, 7, 0x13)]);
            } else {
                assert!(forwarded.is_empty(), "{before:?} → {after:?}");
            }
        }
        Ok(())
    }
    #[test]
    fn diagnostic_distinguishes_empty_asleep_and_unverified_before_any_child_request() {
        for (receiver, slots, expected) in [
            (DOCK_PRO, [1, 0, 255, 255, 0, 0, 0], "no paired devices"),
            (DOCK_PRO, [1, 0, 0, 0xa8, 0, 0, 0], "00A8 asleep"),
            (DOCK_PRO, [1, 1, 0, 0xab, 0, 0, 0], "00AB awake"),
            (DOCK, [2, 0, 255, 255, 0, 2, 0x90], "0290 asleep"),
            (DOCK, [2, 1, 0, 0xa8, 1, 0, 0xab], "unknown or ambiguous"),
            (DOCK_PRO, [1, 0, 0, 0x42, 0, 0, 0], "unknown or ambiguous"),
            (DOCK_PRO, [1, 1, 255, 255, 0, 0, 0], "Invalid receiver slot"),
        ] {
            let device = Rc::new(RefCell::new(Device {
                slots,
                ..Default::default()
            }));
            let result = diagnostic_on(
                0xa8,
                Link {
                    pid: receiver,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
            );
            let error = format!("{:#}", result.err().expect("no awake Naga route"));
            assert!(error.contains(expected), "{error}");
            assert!(device.borrow().forwarded.is_empty());
        }
    }

    #[test]
    fn shared_basilisk_rechecks_mouse_firmware_live_selector_and_pairing_before_forwarding()
    -> Result<()> {
        let slots = [2, 1, 0, 0xe3, 0, 2, 0x5c];
        let device = Rc::new(RefCell::new(Device {
            slots,
            polling_code: 8,
            dock_firmware: [9; 4],
            firmware: [1, 0, 11, 9],
            ..Default::default()
        }));
        let mut mouse = Radio::attach(
            Link {
                pid: DOCK,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            0xe3,
        )?;
        let write =
            |mouse: &mut Link, slot, divisor| mouse.request(MOUSE, 0, 0x40, 2, &[slot, divisor]);
        assert!(write(&mut mouse, 0, 4).is_err());
        device.borrow_mut().firmware = [1, 0, 12, 0];
        device.borrow_mut().firmware_denied = true;
        assert!(write(&mut mouse, 0, 4).is_err());
        device.borrow_mut().firmware_denied = false;
        device.borrow_mut().live_len = Some(1);
        assert!(write(&mut mouse, 1, 4).is_err());
        device.borrow_mut().live_len = None;
        device.borrow_mut().unshare_on_firmware = true;
        assert!(write(&mut mouse, 0, 4).is_err());
        device.borrow_mut().unshare_on_firmware = false;
        device.borrow_mut().slots = slots;
        for code in [1, 2, 3, 32] {
            assert!(write(&mut mouse, 0, code).is_err());
        }
        assert!(
            device
                .borrow()
                .forwarded
                .iter()
                .all(|&(_, _, op)| op >= 128)
        );
        device.borrow_mut().forwarded.clear();
        write(&mut mouse, 0, 4)?;
        device.borrow_mut().firmware_denied = true;
        assert!(write(&mut mouse, 1, 4).is_err());
        device.borrow_mut().firmware_denied = false;
        write(&mut mouse, 1, 4)?;
        assert_eq!(
            device.borrow().forwarded,
            [
                (MOUSE, 0, 0x87),
                (MOUSE, 0, 0xc0),
                (MOUSE, 0, 0x40),
                (MOUSE, 0, 0x87),
                (MOUSE, 0, 0x87),
                (MOUSE, 0, 0xc0),
                (MOUSE, 0, 0x40),
            ]
        );
        Ok(())
    }

    #[test]
    fn basilisk_v4_pro_dock_polling_uses_the_two_byte_live_query() -> Result<()> {
        // https://github.com/infinityInfinite/secbird/issues/72 reports
        // 00F1 interface 3, transaction 1F, these BF/87/84 values, no
        // 00:85, and 00 08 for 00:C0. Its logger displays the requested
        // bytes. Simulate a declared length of two here and one below.
        let device = Rc::new(RefCell::new(Device {
            slots: [2, 1, 0, 0xe3, 0, 255, 255],
            active: Some(1),
            firmware: [1, 2, 0, 0],
            polling_code: 8,
            ..Default::default()
        }));
        let (link, _) = diagnostic_on(
            0xe3,
            Link {
                pid: DOCK,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
        )?;
        let (rows, trace) = crate::catalog::paired_readings(&PRODUCTS[&0xe3], DOCK, link)?;
        let (c, value) = rows
            .into_iter()
            .find(|(c, _)| c.label() == "Polling")
            .unwrap();
        assert_eq!(value, Ok(crate::catalog::Value::Polling(1000)));
        assert_eq!(c.profile_polling_slot(), None);
        assert!(trace.contains("len=2 selector=0  status=02 len=2 data=[00, 08] checksum=ok"));
        let d = device.borrow();
        assert_eq!(d.polling_requests, [(2, 0), (2, 0), (2, 1)]);
        assert!(!d.forwarded.contains(&(MOUSE, 0, 0x85)));
        assert!(d.forwarded.iter().all(|c| c.2 >= 128));
        Ok(())
    }

    #[test]
    fn basilisk_v4_pro_dock_polling_reports_short_live_and_checks_profile_separately() -> Result<()>
    {
        use crate::catalog::{Value, paired_readings};
        let pid = 0xe3;
        assert_eq!(DOCK, 0xf1);
        for shared in [false, true] {
            for saved_code in [4, 3] {
                let device = Rc::new(RefCell::new(Device {
                    slots: if shared {
                        [2, 1, 0, 0xe3, 0, 2, 0x5c]
                    } else {
                        [2, 1, 0, 0xe3, 0, 255, 255]
                    },
                    active: Some(3),
                    firmware: [1, 2, 3, 4],
                    dock_firmware: [5, 6, 7, 8],
                    live_len: Some(1),
                    polling_code: 0xc7, // Padding after a one-byte reply must never be logged or used.
                    saved_code: Some(saved_code),
                    ..Default::default()
                }));
                let (link, info) = diagnostic_on(
                    pid,
                    Link {
                        pid: DOCK,
                        io: Box::new(Fake(device.clone(), [0; 90])),
                    },
                )?;
                assert!(info.contains("Receiver firmware  5.6.7.8"));
                assert!(info.contains("00E3 awake"));
                assert_eq!(info.contains("025C asleep"), shared);
                let (rows, trace) = paired_readings(&PRODUCTS[&pid], DOCK, link)?;
                assert!(trace.contains("Mouse firmware  1.2.3.4"));
                assert!(!trace.contains("C7"));
                assert!(trace.contains("len=2 selector=0  status=02 len=1 data=[00] checksum=ok"));
                assert!(trace.contains("len=2 selector=3  status=02 len=2 data=[03"));
                let (c, value) = rows
                    .into_iter()
                    .find(|(c, _)| c.label() == "Polling")
                    .unwrap();
                if saved_code == 4 {
                    assert_eq!(value, Ok(Value::Polling(2000)));
                    assert_eq!(c.profile_polling_slot(), Some(3));
                    assert_eq!(
                        c.rates_for(pid).last(),
                        Some(if shared { &1000 } else { &8000 })
                    );
                } else {
                    assert!(value.is_err());
                }
                let d = device.borrow();
                assert!(d.forwarded.iter().all(|c| c.2 >= 128));
                assert!(!d.forwarded.contains(&(MOUSE, 0, 0x93)));
                assert!(d.polling_requests.iter().all(|r| matches!(r, (2, 0 | 3))));
            }
        }
        Ok(())
    }

    #[test]
    fn basilisk_direct_polling_diagnostic_observes_live_and_saved_without_writes() -> Result<()> {
        use crate::catalog::polling::diagnostic;
        for pid in [0xe2, 0xe3] {
            let device = Rc::new(RefCell::new(Device {
                active: Some(4),
                firmware: [1, 2, 3, 4],
                dock_firmware: [5, 6, 7, 8],
                polling_code: 1,
                saved_code: Some(8),
                ..Default::default()
            }));
            let p = diagnostic::direct(pid).unwrap();
            let (rows, trace) = diagnostic::read(
                p,
                Link {
                    pid,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
            )?;
            assert!(trace.contains("Mouse firmware  1.2.3.4"));
            assert_eq!(trace.contains("Receiver firmware  5.6.7.8"), pid == 0xe3);
            assert!(trace.contains("Stored polling profile 4  1000 Hz (live 8000 Hz)"));
            assert!(
                trace.contains("Input 57 layer 0: live format recognized"),
                "{trace}"
            );
            assert!(
                trace.contains("Input 57 layer 1: live format unrecognized"),
                "{trace}"
            );
            assert!(!trace.contains("212") && !trace.contains("213"));
            assert!(
                trace.contains("DPI stages 4: IDs consecutive, Z mirrors X/Y"),
                "{trace}"
            );
            assert!(!trace.contains("3200"));
            assert!(rows.iter().any(|(c, value)| c.label() == "Polling"
                && *value == Ok(crate::catalog::Value::Polling(8000))));
            let d = device.borrow();
            assert_eq!(d.polling_requests, [(2, 0), (2, 4)]);
            assert!(d.forwarded.iter().all(|c| c.2 >= 128));
        }
        Ok(())
    }

    #[test]
    fn paired_polling_diagnostic_checks_the_selected_receiver_and_only_sends_gets() -> Result<()> {
        let device = Rc::new(RefCell::new(Device {
            hyperpolling: Some(Kind::Mouse),
            slots: [1, 1, 0, 0xb7, 0, 0, 0],
            firmware: [2, 0, 2, 0],
            polling_code: 8,
            ..Default::default()
        }));
        let mouse = || {
            Radio::attach(
                Link {
                    pid: HYPERPOLLING,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
                0xb7,
            )
        };
        let p = &PRODUCTS[&0xb7];
        assert!(crate::catalog::paired_readings(p, DOCK, mouse()?).is_err());
        assert!(device.borrow().forwarded.is_empty());
        let (rows, trace) = crate::catalog::paired_readings(p, HYPERPOLLING, mouse()?)?;
        assert!(trace.contains("Mouse firmware  2.0.2.0"));
        let (control, value) = rows
            .into_iter()
            .find(|(c, _)| c.label() == "Polling")
            .unwrap();
        assert_eq!(value, Ok(crate::catalog::Value::Polling(1000)));
        let line = crate::catalog::polling::paired_diagnostic(p.pid, control).unwrap();
        assert!(line.contains("high-speed live"));
        assert!(line.contains("125, 500, 1000, 2000, 4000, 8000 Hz"));
        assert!(device.borrow().forwarded.iter().all(|c| c.2 >= 128));
        device.borrow_mut().slots[1] = 0;
        assert!(mouse().is_err());
        Ok(())
    }
    #[test]
    fn polling_read_is_discarded_if_the_dock_becomes_shared() -> Result<()> {
        let device = Rc::new(RefCell::new(Device {
            slots: [2, 1, 0, 0xb7, 0, 255, 255],
            firmware: [2, 0, 2, 0],
            polling_code: 8,
            ..Default::default()
        }));
        let mouse = Radio::attach(
            Link {
                pid: DOCK,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            0xb7,
        )?;
        device.borrow_mut().slots[4..].copy_from_slice(&[1, 2, 0x5c]);
        let err = crate::catalog::paired_readings(&PRODUCTS[&0xb7], DOCK, mouse).unwrap_err();
        assert!(err.to_string().contains("pairing changed"));
        assert!(device.borrow().forwarded.iter().all(|c| c.2 >= 128));
        Ok(())
    }
    #[test]
    fn a_shortcut_revoked_during_receiver_verification_never_reaches_the_keyboard() -> Result<()> {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let pid = 0x025c;
        assert!(crate::catalog::backlight::supported(pid));
        let device = Rc::new(RefCell::new(Device {
            slots: [2, 0, 255, 255, 1, 2, 0x5c],
            ..Default::default()
        }));
        let mut keyboard = Radio::attach(
            Link {
                pid: DOCK,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            pid,
        )?;
        let interrupted = Arc::new(AtomicBool::new(false));
        device.borrow_mut().opt_out = Some(interrupted.clone());
        let mut sent = false;
        let check = interrupted.clone();
        let result = crate::link::with_shortcut_write(
            pid,
            move || {
                ensure!(!check.load(Ordering::Acquire), "shortcut expired");
                Ok(())
            },
            || keyboard.set_tracked(0x9f, (15, 4), &[0, 5, 20], || sent = true),
        );
        assert!(interrupted.load(Ordering::Acquire));
        assert!(device.borrow().forwarded.is_empty(), "SET after resume");
        assert!(!sent);
        assert_eq!(result.unwrap_err().to_string(), "shortcut expired");
        // A later manual edit on the same handle remains independent.
        keyboard.request(0x9f, 15, 4, 3, &[0, 5, 20])?;
        assert_eq!(device.borrow().forwarded, [(0x9f, 15, 4)]);
        Ok(())
    }

    #[test]
    fn opt_out_during_child_verification_blocks_only_the_pending_lighting_job() -> Result<()> {
        use std::sync::{Arc, atomic::AtomicBool};
        let device = Rc::new(RefCell::new(Device {
            hyperpolling: Some(Kind::Mouse),
            slots: [1, 1, 0, 0xb7, 0, 0, 0],
            ..Default::default()
        }));
        let mut mouse = Radio::attach(
            Link {
                pid: HYPERPOLLING,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            0xb7,
        )?;
        let blocked = Arc::new(AtomicBool::new(false));
        device.borrow_mut().opt_out = Some(blocked.clone());
        let result =
            crate::catalog::scenes::with_management(&blocked, || mouse.set(15, 4, 3, &[0, 1, 20]));
        assert_eq!(
            result.unwrap_err().to_string(),
            crate::catalog::scenes::MANAGEMENT_DISABLED
        );
        assert!(device.borrow().forwarded.is_empty());
        mouse.set(7, 1, 1, &[20])?;
        assert_eq!(mouse.get(7, 1, 1, &[])?, [20]);
        Ok(())
    }

    #[test]
    fn keyboard_hyperpolling_stays_on_its_bank_and_cannot_use_8000_hz() -> Result<()> {
        for pid in [0x02c9u16, 0x02d2, 0x02d5] {
            let [hi, lo] = pid.to_be_bytes();
            let device = Rc::new(RefCell::new(Device {
                slots: [2, 0, 255, 255, 1, hi, lo],
                hyperpolling: Some(Kind::Keyboard),
                polling_code: 8,
                ..Default::default()
            }));
            let mut keys = Radio::attach(
                Link {
                    pid: HYPERPOLLING,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
                pid,
            )?;
            assert!(keys.request(MOUSE, 0, 0x40, 2, &[0, 2]).is_err());
            assert!(keys.request(0x9f, 0, 0x40, 2, &[0, 1]).is_err());
            keys.request(0x9f, 0, 0x40, 2, &[0, 2])?;
            assert_eq!(keys.request(0x9f, 0, 0xc0, 2, &[0])?, [0, 2]);
            device.borrow_mut().slots[1..4].copy_from_slice(&[1, 0, 0xab]);
            assert!(keys.request(0x9f, 0, 0x40, 2, &[0, 8]).is_err());
            assert_eq!(
                device.borrow().forwarded,
                [(0x9f, 0, 0x40), (0x9f, 0, 0xc0)]
            );
        }
        Ok(())
    }

    #[test]
    fn hyperpolling_deathadder_limits_short_reads_and_rechecks_each_write() -> Result<()> {
        let device = Rc::new(RefCell::new(Device {
            hyperpolling: Some(Kind::Mouse),
            slots: [1, 1, 0, 0xb7, 0, 0, 0],
            firmware: [2, 0, 2, 0],
            polling_code: 8,
            ..Default::default()
        }));
        let mut mouse = Radio::attach(
            Link {
                pid: HYPERPOLLING,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            0xb7,
        )?;
        assert_eq!(mouse.request(MOUSE, 0, 0xc0, 1, &[0])?, [0, 8]);
        assert_eq!(mouse.request(MOUSE, 0, 0xc0, 2, &[1])?, [1, 8]);
        assert!(mouse.request(MOUSE, 0, 0xc0, 1, &[1]).is_err());
        assert!(mouse.request(MOUSE, 0, 0x40, 1, &[0]).is_err());
        assert!(mouse.request(MOUSE, 0, 0x40, 2, &[2, 1]).is_err());
        assert!(mouse.request(BASE, 0, 0x40, 2, &[1, 1]).is_err());
        assert!(mouse.request(MOUSE, 0, 0x40, 2, &[0, 32]).is_err());
        mouse.request(MOUSE, 0, 0x40, 2, &[1, 1])?;
        device.borrow_mut().firmware = [2, 0, 1, 0];
        assert!(mouse.request(MOUSE, 0, 0x40, 2, &[1, 1]).is_err());
        device.borrow_mut().slots[3] = 0xa6;
        assert!(mouse.request(MOUSE, 0, 0x40, 2, &[0, 4]).is_err());
        // The receiver rejects a stale child before forwarding the SET.
        let written = std::cell::Cell::new(false);
        let mut report = [0; 90];
        report[1] = MOUSE;
        report[5..10].copy_from_slice(&[2, 0, 0x40, 0, 4]);
        assert!(mouse.io.send_observed(&report, &written).is_err());
        assert!(!written.get());
        assert_eq!(
            device
                .borrow()
                .forwarded
                .iter()
                .copied()
                .filter(|c| c.2 < 128)
                .collect::<Vec<_>>(),
            [(MOUSE, 0, 0x40)]
        );
        Ok(())
    }
    #[test]
    fn paired_mouse_cannot_reuse_a_faster_receivers_capabilities() -> Result<()> {
        let device = Rc::new(RefCell::new(Device {
            slots: [1, 1, 0, 0xcd, 0, 0, 0],
            firmware: [1, 0, 4, 0],
            polling_code: 8,
            ..Default::default()
        }));
        let mut mouse = Radio::attach(
            Link {
                pid: DOCK_PRO,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            0xcd,
        )?;
        assert_eq!(mouse.request(MOUSE, 0, 0xc0, 2, &[0])?, [0, 8]);
        mouse.request(MOUSE, 0, 0x40, 2, &[0, 1])?;
        device.borrow_mut().firmware = [1, 0, 3, 0];
        assert!(mouse.request(MOUSE, 0, 0x40, 2, &[1, 1]).is_err());
        mouse.request(MOUSE, 0, 0x40, 2, &[0, 2])?;
        assert_eq!(device.borrow().polling_code, 2);
        assert!(mouse.request(BASE, 0, 0x40, 2, &[0, 1]).is_err());
        assert!(mouse.request(MOUSE, 0, 0xc0, 1, &[0]).is_err());
        Ok(())
    }
    #[test]
    fn high_speed_radio_uses_the_live_rate_and_rechecks_the_mouse() -> Result<()> {
        for rx in [DOCK_PRO, HYPERPOLLING] {
            let device = Rc::new(RefCell::new(Device {
                hyperpolling: (rx == HYPERPOLLING).then_some(Kind::Mouse),
                slots: [1, 1, 0, DONGLE as u8, 0, 0, 0],
                polling_code: 8,
                ..Default::default()
            }));
            let mut mouse = Radio::attach(
                Link {
                    pid: rx,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
                DONGLE,
            )?;
            let r = mouse.polling_route();
            assert_eq!(r.paired(), None);
            assert!(r.receiver_polling());
            let first = mouse.polling()?;
            assert_eq!(first.hz, 1000);
            let snap = crate::device::Snapshot {
                slot: 3,
                hz: Some(1000),
                ..Default::default()
            };
            assert_eq!(Some(first), crate::device::Polling::from_snapshot(r, &snap));
            let fast = mouse.set_rate(first, 8000)?;
            assert_eq!(fast.hz, 8000);
            assert_eq!(device.borrow().polling_code, 1);
            assert!(mouse.set_rate(fast, 250).is_err());
            assert!(mouse.request(MOUSE, 0, 0x40, 2, &[1, 8]).is_err());
            assert!(mouse.request(MOUSE, 0, 0x40, 2, &[0, 3]).is_err());
            assert!(mouse.request(MOUSE, 0, 0xc0, 1, &[0]).is_err());
            device.borrow_mut().slots[3] = 0xa8;
            assert!(mouse.set_rate(fast, 1000).is_err());
            assert_eq!(device.borrow().polling_code, 1);
            assert_eq!(
                device
                    .borrow()
                    .forwarded
                    .iter()
                    .filter(|c| c.2 < 128)
                    .copied()
                    .collect::<Vec<_>>(),
                [(MOUSE, 0, 0x40)]
            );
        }
        Ok(())
    }
    #[test]
    fn keyboard_standalone_keeps_its_slot_and_never_targets_the_docked_mouse() -> Result<()> {
        use crate::catalog::onboard;
        for (slots, key_index) in [
            ([2, 1, 0, 0xe8, 1, 2, 0xd5], 4),
            ([2, 1, 2, 0xd5, 1, 0, 0xe8], 1),
        ] {
            let list = Inventory::parse(DOCK, &slots)?;
            // This mouse uses the dedicated dock route. The keyboard
            // remains addressable as a separate logical device.
            assert_eq!(
                resolve(&[DOCK], [list].into_iter()),
                Routes::from([(0x2d5, DOCK)])
            );
            assert!(resolve(&[DOCK, 0x2d7], [list].into_iter()).is_empty());
            let device = Rc::new(RefCell::new(Device {
                slots,
                keyboard_mode: 3,
                ..Default::default()
            }));
            let make = || Link {
                pid: DOCK,
                io: Box::new(Fake(device.clone(), [0; 90])),
            };
            let mut mouse = make();
            let mut keys = Radio::attach(make(), 0x2d5)?;
            mouse.verify()?;
            assert!(mouse.check_polling_link(8000).is_err());
            let before = onboard::inspect(&mut keys)?;
            assert!(before.driver);
            let after = before.activate(&mut keys, before.active)?;
            assert!(!after.driver);
            assert_eq!(before.active, after.active);
            assert_eq!(before.slots, after.slots);
            assert_eq!(
                device
                    .borrow()
                    .forwarded
                    .iter()
                    .copied()
                    .filter(|&(_, _, op)| op < 128)
                    .collect::<Vec<_>>(),
                [(0x80, 0, 4)]
            );
            device.borrow_mut().slots[key_index] = 0;
            assert!(keys.request(0x80, 0, 4, 2, &[3, 0]).is_err());
            assert_eq!(device.borrow().keyboard_mode, 0);
            mouse.verify()?;
        }
        Ok(())
    }
    #[test]
    fn bundled_radios_route_only_the_other_device_and_recheck_the_primary() -> Result<()> {
        for &(host, _) in receivers().filter(|r| original::host(r.0)) {
            for &(guest, _) in MICE.iter().chain(KEYBOARDS).filter(|r| supports(host, r.0)) {
                let [a, b] = host.to_be_bytes();
                let [c, d] = guest.to_be_bytes();
                let slots = [2, 1, a, b, 1, c, d];
                let state = Inventory::parse(host, &slots)?;
                assert_eq!(
                    resolve(&[host], [state].into_iter()),
                    [(guest, host)].into()
                );
                let cable = PRODUCTS[&guest].model;
                assert!(resolve(&[host, cable], [state].into_iter()).is_empty());
                let device = Rc::new(RefCell::new(Device {
                    slots,
                    original: Some(host),
                    ..Default::default()
                }));
                let make = || Link {
                    pid: host,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                };
                let mut link = Radio::attach(make(), guest)?;
                let child = if keyboard(guest) { 0x9f } else { MOUSE };
                let tx = if guest == 0x007d { 0x3f } else { child };
                let (class, op, len) = if keyboard(guest) {
                    (7, 0x80, 2)
                } else {
                    (4, 0x85, 7)
                };
                link.request(tx, class, op, len, &[0])?;
                assert!(link.request(child ^ 0x80, 5, 4, 1, &[1]).is_err());
                assert!(link.request(child, 0, 0x42, 2, &[a, b]).is_err());
                device.borrow_mut().original = Some(guest);
                assert!(link.request(child, 7, 3, 2, &[0, 60]).is_err());
                assert_eq!(device.borrow().forwarded, [(child, class, op)]);
            }
        }
        Ok(())
    }

    #[test]
    fn reads_are_class_specific_and_writes_require_the_same_awake_radio() -> Result<()> {
        let device = Rc::new(RefCell::new(Device {
            slots: [2, 1, 0, 0xa8, 1, 2, 0x5c],
            ..Default::default()
        }));
        let make = || Link {
            pid: DOCK,
            io: Box::new(Fake(device.clone(), [0; 90])),
        };
        let mut mouse = Radio::attach(make(), 0xa8)?;
        let mut keys = Radio::attach(make(), 0x25c)?;
        assert!(mouse.request(0x9f, 5, 4, 1, &[1]).is_err());
        assert!(keys.request(0x1f, 5, 4, 1, &[1]).is_err());
        assert!(keys.request(BASE, 0, 0x42, 2, &[0, 0xa8]).is_err());
        assert!(mouse.request(MOUSE, 0, 0x42, 2, &[0, 0xa8]).is_err());
        mouse.request(MOUSE, 4, 0x85, 7, &[0])?;
        keys.request(0x80, 5, 4, 1, &[1])?;
        device.borrow_mut().slots[1] = 0;
        assert!(mouse.request(MOUSE, 4, 5, 7, &[0]).is_err());
        device.borrow_mut().slots[6] = 0x71;
        assert!(keys.request(0x80, 5, 4, 1, &[1]).is_err());
        assert_eq!(device.borrow().forwarded, [(MOUSE, 4, 0x85), (0x80, 5, 4)]);
        Ok(())
    }
    #[test]
    fn threshold_readback_requires_the_same_awake_mouse_even_immediately_after_set() -> Result<()> {
        use crate::catalog::{Control, Value, paired_readings};

        let device = Rc::new(RefCell::new(Device {
            slots: [2, 1, 0, 0xab, 1, 2, 0x5c],
            threshold: 77,
            polling_code: 8,
            ..Default::default()
        }));
        let attach = || {
            Radio::attach(
                Link {
                    pid: DOCK,
                    io: Box::new(Fake(device.clone(), [0; 90])),
                },
                0xab,
            )
        };
        let (rows, _) = paired_readings(&PRODUCTS[&0xab], DOCK, attach()?)?;
        assert!(rows.contains(&(Control::Threshold(BASE), Ok(Value::Threshold(77)))));
        assert!(device.borrow().forwarded.iter().all(|c| c.2 >= 128));
        device.borrow_mut().forwarded.clear();

        let mut mouse = attach()?;
        assert!(mouse.request(BASE, 7, 1, 1, &[13]).is_err());
        assert_eq!(mouse.request(MOUSE, 7, 0x81, 1, &[])?, [77]);
        mouse.request(MOUSE, 7, 1, 1, &[13])?;
        assert_eq!(device.borrow().threshold, 13);
        device.borrow_mut().slots[3] = 0xcd;
        assert!(mouse.request(MOUSE, 7, 0x81, 1, &[]).is_err());
        assert!(mouse.request(MOUSE, 7, 1, 1, &[77]).is_err());
        assert_eq!(device.borrow().forwarded, [(MOUSE, 7, 0x81), (MOUSE, 7, 1)]);
        Ok(())
    }
    #[test]
    fn shared_dock_caps_the_rate_when_a_second_device_is_paired() -> Result<()> {
        let device = Rc::new(RefCell::new(Device {
            slots: [2, 0, 255, 255, 1, 2, 0xc9],
            ..Default::default()
        }));
        let mut keys = Radio::attach(
            Link {
                pid: DOCK,
                io: Box::new(Fake(device.clone(), [0; 90])),
            },
            0x2c9,
        )?;
        keys.request(0x9f, 0, 0xc0, 2, &[1])?;
        keys.request(0x9f, 0, 0x40, 2, &[1, 2])?;
        assert!(keys.request(0x9f, 0, 0x40, 2, &[1, 1]).is_err());
        assert!(keys.request(0x9f, 0, 0xc0, 1, &[1]).is_err());
        assert!(keys.request(0x9f, 0, 0x40, 2, &[6, 2]).is_err());
        // A paired mouse still occupies its slot while it's asleep.
        device.borrow_mut().slots[1..4].copy_from_slice(&[0, 0, 0xa8]);
        assert!(keys.request(0x9f, 0, 0x40, 2, &[1, 2]).is_err());
        keys.request(0x9f, 0, 0x40, 2, &[1, 8])?;
        assert!(keys.request(0x9f, 0, 0x42, 2, &[2, 0xc9]).is_err());
        assert_eq!(
            device.borrow().forwarded,
            [(0x9f, 0, 0xc0), (0x9f, 0, 0x40), (0x9f, 0, 0x40)]
        );
        Ok(())
    }
    #[test]
    fn every_advertised_keyboard_and_mouse_uses_its_own_bank() {
        for &(pid, _) in MICE.iter().chain(KEYBOARDS) {
            if pid == DONGLE {
                continue;
            }
            if pid == 0x027b {
                // Pro Type Ultra has controls but no onboard profile protocol.
                assert!(crate::catalog::onboard::spec(pid).is_none());
                assert!(matches!(
                    PRODUCTS[&pid].battery_control(),
                    Some(crate::catalog::Control::Battery(0x9f))
                ));
                continue;
            }
            let spec = crate::catalog::onboard::spec(pid).unwrap();
            assert_eq!(
                spec.tx & 0xe0,
                if keyboard(pid) { 0x80 } else { 0 },
                "{pid:04X}"
            );
        }
    }
}
