//! An attached receiver can outlive its mouse by hours. While waiting for a
//! wake, inspect that receiver's slots without reopening unrelated controls.
use super::*;
use crate::catalog::units::{self, Unit};
use crate::pairing;

pub(super) const RETRY: Duration = Duration::from_secs(4);

// Numbered editors are created by the primary scan. Their first discovery
// shares that inventory. Only an explicit USB rescan needs to discard it.
#[cfg(any(windows, test))]
pub(super) fn refresh_usb(unit: Option<crate::catalog::units::Unit>, first: bool) -> bool {
    !first || unit.is_none()
}

pub(super) fn paired_editor(unit: Unit) -> bool {
    unit.bluetooth && units::selected() == Some(unit)
}

// The primary's explicit scan cannot refill a numbered worker's thread-local
// service cache. Its Device scope filters both lookups to the exact service.
pub(super) fn recheck_bluetooth(
    unit: Unit,
    connected: impl FnOnce() -> Vec<u16>,
    scan: impl FnOnce(Option<u16>) -> Result<()>,
) -> Result<()> {
    anyhow::ensure!(
        paired_editor(unit),
        "The device reconnected. Read the settings again."
    );
    if !connected().contains(&unit.pid) {
        scan(Some(unit.pid))?;
    }
    Ok(())
}

// A failed sensor read can delay only that exact connection. The same
// dongle path can acquire a new arrival before the next periodic scan.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct MouseConnection {
    route: u16,
    unit: crate::catalog::units::Unit,
    slots: Option<pairing::Inventory>,
    profile: Option<u8>,
}

impl MouseConnection {
    pub(super) fn current(session: &Session) -> Option<Self> {
        let id = session.link.as_ref()?.pid;
        let unit = session.arrival(route(id).pid)?;
        (!unit.bluetooth && unit != unit.persistent()).then(|| Self {
            route: id,
            unit,
            slots: session.receiver_slots.get(&unit.pid).copied(),
            profile: session.observed_slot,
        })
    }

    fn sleeping_original(self) -> bool {
        self.route == self.unit.pid
            && route(self.route).connection == crate::routes::Connection::Receiver
            && pairing::original::host(self.route)
            && self
                .slots
                .is_some_and(|s| s.receiver == self.route && s.asleep(self.route))
    }

    pub(super) fn sensor_retry(self) -> Duration {
        // A slot report can itself be stale. Bound the delay from the
        // failed sensor read, independently of subsequent inventories.
        if self.sleeping_original() {
            INVENTORY_INTERVAL
        } else {
            RETRY
        }
    }
}

impl Session {
    // A direct receiver remains open when its mouse switches transports.
    // Check its slots between sensor retries only after a failed mouse
    // read on the same receiver with a verified sleeping primary.
    pub(super) fn check_sleeping_receiver(&mut self, waiting: impl FnOnce() -> bool) {
        let Some((connection, at)) = self.failed_mouse_read else {
            return;
        };
        if !connection.sleeping_original()
            || !(RETRY..INVENTORY_INTERVAL).contains(&at.elapsed())
            || self.mouse_wake.checked.is_some_and(|t| t.elapsed() < RETRY)
            || MouseConnection::current(self) != Some(connection)
            || waiting()
        {
            return;
        }
        let Some(link) = self.link.as_mut() else {
            return;
        };
        let slots = pairing::Inventory::read(link);
        self.mouse_wake.checked = Some(Instant::now());
        if let Ok(slots) = slots
            && slots.known()
        {
            // Publish the change through normal discovery. A slot check
            // alone cannot reassign a child or establish a new connection.
            if Some(slots) != connection.slots {
                self.last_scan = None;
            }
            if slots.asleep(connection.route) {
                return;
            }
        }
        // A wake or unreliable slot list needs the ordinary sensor check.
        self.failed_mouse_read = None;
    }
}

#[derive(Default)]
pub(super) struct MouseWake {
    receivers: Vec<&'static Route>,
    checked: Option<Instant>,
}

impl MouseWake {
    pub(super) fn observe(&mut self, scan: &Inventory, now: Instant) {
        self.receivers.clear();
        for r in ROUTES {
            if r.connection != crate::routes::Connection::Cable
                && scan.usb.contains(&r.pid)
                && !scan.battery.contains_key(&r.id)
                && !(r.pid == DOCK && scan.standalone_dock())
            {
                self.receivers.push(r);
            }
        }
        self.checked = Some(now);
    }

    pub(super) fn changed(
        &mut self,
        known: &BTreeMap<u16, pairing::Inventory>,
        mut inspect: impl FnMut(u16) -> Option<pairing::Inventory>,
        mut responsive: impl FnMut(&Route) -> bool,
    ) -> bool {
        if self.receivers.is_empty() || self.checked.is_some_and(|t| t.elapsed() < RETRY) {
            return false;
        }
        let changed = self.receivers.iter().any(|r| {
            let previous = known.get(&r.pid);
            if previous.is_some_and(|s| s.asleep(r.paired().unwrap_or(r.pid))) {
                inspect(r.pid).is_some_and(|current| Some(&current) != previous)
            } else {
                // Some firmware does not report slots. Verify only the
                // missing mouse before refreshing the whole catalogue.
                responsive(r)
            }
        });
        self.checked = Some(Instant::now());
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Charge, units::Discovery};
    use crate::link::Transport;
    use std::{cell::Cell, rc::Rc};

    fn slots(receiver: u16, pid: u16, awake: bool) -> pairing::Inventory {
        let [hi, lo] = pid.to_be_bytes();
        let mut link =
            crate::simulation::receiver(receiver, [2, awake.into(), hi, lo, 0, 255, 255]);
        pairing::Inventory::read(&mut link).unwrap()
    }

    #[test]
    fn paired_retry_belongs_to_one_editor_and_preserves_a_live_service() {
        use units::Scope;
        let unit = Unit::paired(0x00e9, b"one");
        let twin = Unit::paired(unit.pid, b"two");
        let usb = Unit::new(DONGLE, b"usb", 1);
        let session = Session::default();
        let request = |target, arrival| Request {
            id: RequestId(1),
            job: Job::RecheckBluetooth(target),
            arrival,
        };
        for (scope, target) in [
            (Scope::primary(), unit),
            (Scope::Unfiltered, unit),
            (Scope::Device(twin), unit),
            (Scope::Device(usb), usb),
        ] {
            scope.run(|| {
                assert!(!session.current_request(&request(target, None)));
                assert!(recheck_bluetooth(target, || unreachable!(), |_| unreachable!()).is_err());
            });
        }
        Scope::Device(unit).run(|| {
            assert!(session.current_request(&request(unit, None)));
            assert!(!session.current_request(&request(unit, Some(twin))));
            recheck_bluetooth(unit, || vec![unit.pid], |_| unreachable!()).unwrap();
            let seen = Cell::new(None);
            recheck_bluetooth(unit, Vec::new, |pid| {
                assert_eq!(units::selected(), Some(unit));
                seen.set(pid);
                Ok(())
            })
            .unwrap();
            assert_eq!(seen.get(), Some(unit.pid));
            assert!(recheck_bluetooth(unit, Vec::new, |_| anyhow::bail!("offline")).is_err());
        });
    }

    #[derive(Default)]
    struct Requests {
        slots: Cell<usize>,
        sensor: Cell<usize>,
        fail: Cell<Option<(u8, u8)>>,
    }

    struct OriginalReceiver {
        receiver: Option<Link>,
        mouse: Link,
        probing: bool,
        requests: Rc<Requests>,
    }

    impl Transport for OriginalReceiver {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            assert_ne!(d[7] & 0x80, 0, "Unexpected write during wake check");
            self.probing = matches!((d[6], d[7]), (0, 0xbf | 0xc5));
            if self.probing {
                self.requests.slots.set(self.requests.slots.get() + 1);
                self.receiver.as_mut().context("No slot list")?.io.send(d)
            } else {
                self.requests.sensor.set(self.requests.sensor.get() + 1);
                if self.requests.fail.get() == Some((d[6], d[7])) {
                    anyhow::bail!("Mouse unavailable");
                }
                self.mouse.io.send(d)
            }
        }

        fn recv(&mut self) -> Result<[u8; 90]> {
            if self.probing {
                self.receiver.as_mut().unwrap().io.recv()
            } else {
                self.mouse.io.recv()
            }
        }
    }

    fn sleeping_editor(awake: Option<bool>) -> (Session, Rc<Requests>) {
        let requests = Rc::new(Requests::default());
        let receiver = awake.map(|value| {
            crate::simulation::receiver(DONGLE, [2, value.into(), 0, 0xe8, 0, 255, 255])
        });
        let mut session = Session {
            link: Some(Link {
                pid: DONGLE,
                io: Box::new(OriginalReceiver {
                    receiver,
                    mouse: crate::simulation::power_reports(|| (255, 0, 0)),
                    requests: requests.clone(),
                    probing: false,
                }),
            }),
            usb: vec![DONGLE],
            arrivals: [(
                DONGLE,
                crate::catalog::units::Unit::new(DONGLE, b"receiver", 1),
            )]
            .into(),
            receiver_slots: [(DONGLE, slots(DONGLE, DONGLE, false))].into(),
            last_scan: Some(Instant::now()),
            observed_slot: Some(1),
            ..Default::default()
        };
        let _ = session.mouse_unavailable();
        session.failed_mouse_read.as_mut().unwrap().1 = Instant::now() - RETRY;
        (session, requests)
    }

    fn wired_editor() -> (Session, Rc<Requests>) {
        let (mut session, requests) = sleeping_editor(None);
        session.link.as_mut().unwrap().pid = WIRED;
        session.usb = vec![WIRED];
        session.arrivals = [(WIRED, Unit::new(WIRED, b"mouse", 1))].into();
        session.receiver_slots.clear();
        session.failed_mouse_read = None;
        session.last_scan = None;
        session.power = (Some(99), Charge::Known(false));
        (session, requests)
    }

    fn wired_scan(other: u64) -> Discovery {
        Discovery {
            usb: vec![WIRED],
            arrivals: [(WIRED, Unit::new(WIRED, b"mouse", 1))].into(),
            units: vec![Unit::new(0xb7, b"other", other)],
            ..Default::default()
        }
    }

    #[test]
    fn recovered_editor_rechecks_a_deferred_scan_once_when_idle() {
        for fail_again in [false, true] {
            let (mut session, requests) = wired_editor();
            let probe = |s: &mut Session, busy| {
                s.last_presence = Some(Instant::now() - PRESENCE_INTERVAL);
                s.check_presence(|| Ok(wired_scan(2)), || busy, &|_| {})
                    .transpose()
                    .unwrap()
            };
            let _ = session.mouse_unavailable();
            let skipped = probe(&mut session, false).unwrap();
            assert_eq!(skipped.deferred_mouse, Some(WIRED));
            assert!(skipped.plates.is_empty());
            assert_eq!(requests.sensor.get(), 0);
            assert!(probe(&mut session, false).is_none());
            session.failed_mouse_read.as_mut().unwrap().1 = Instant::now() - RETRY;
            assert!(matches!(session.tick(), Some(Reply::Tick(Some(100), ..))));
            assert!(probe(&mut session, true).is_none());

            if fail_again {
                requests.fail.set(Some((4, 0x85)));
            }
            let resumed = probe(&mut session, false).expect("refresh the missing mouse");
            if fail_again {
                assert_eq!(resumed.deferred_mouse, Some(WIRED));
                requests.fail.set(None);
                session.failed_mouse_read.as_mut().unwrap().1 = Instant::now() - RETRY;
                assert!(matches!(session.tick(), Some(Reply::Tick(Some(100), ..))));
            } else {
                assert_eq!(resumed.deferred_mouse, None);
                assert_eq!(resumed.battery[&WIRED], (100, Charge::Known(false)));
            }
            assert!(probe(&mut session, false).is_none());
        }
    }

    #[test]
    fn background_mouse_failure_suppresses_duplicate_reads_across_ticks_and_other_arrivals() {
        // The cable uses the same dedicated mouse probes without opening a
        // separate receiver for slot discovery. Only the mock link is used.
        for (failure, reads) in [((4, 0x85), 1), ((7, 0x80), 3)] {
            let (mut session, requests) = wired_editor();
            requests.fail.set(Some(failure));
            let failures = Cell::new(0);
            let probe = |session: &mut Session, other| {
                session.last_presence = Some(Instant::now() - PRESENCE_INTERVAL);
                session
                    .check_presence(|| Ok(wired_scan(other)), || false, &|reply| {
                        assert!(matches!(
                            reply,
                            Reply::Tick(None, Charge::Unavailable, None, _)
                        ));
                        failures.set(failures.get() + 1);
                    })
                    .unwrap()
                    .unwrap()
            };
            let first = probe(&mut session, 1);
            assert!(first.battery.is_empty() && first.plates.is_empty());
            assert_eq!(requests.sensor.get(), reads);
            assert_eq!(failures.get(), 1);
            assert!(session.tick().is_none());
            assert_eq!(session.power, (None, Charge::Unavailable));
            let second = probe(&mut session, 2);
            assert_eq!(second.units, wired_scan(2).units);
            assert!(second.battery.is_empty() && second.plates.is_empty());
            assert_eq!(requests.sensor.get(), reads);
            assert_eq!(failures.get(), 1);

            // A requested refresh may prove the same mouse is awake now.
            requests.fail.set(None);
            let fresh = session.scan_usb(wired_scan(2));
            assert_eq!(fresh.battery[&WIRED], (100, Charge::Known(false)));
            assert!(requests.sensor.get() > reads);
            assert!(!session.retrying_mouse());

            // No arrival token means the inventory cannot defer a new read.
            requests.fail.set(Some(failure));
            let mut unidentified = wired_scan(2);
            unidentified.arrivals.clear();
            session.arrivals.clear();
            session.scan_usb_while_idle(unidentified, || false, Some(&|_| unreachable!()));
            assert!(!session.retrying_mouse());
            assert!(matches!(session.tick(), Some(Reply::Tick(None, ..))));
        }
    }

    #[test]
    fn open_editor_checks_only_sleeping_receiver_until_sensor_retry_is_due() {
        let (mut session, requests) = sleeping_editor(Some(false));
        let _ = session.mouse_unavailable();
        session.check_sleeping_receiver(|| unreachable!());
        assert_eq!(requests.slots.get(), 0);
        session.failed_mouse_read.as_mut().unwrap().1 = Instant::now() - RETRY;
        for _ in 0..20 {
            session.check_sleeping_receiver(|| false);
            assert!(session.tick().is_none());
        }
        assert!(session.last_scan.is_some());
        assert_eq!(requests.slots.get(), 2);
        assert_eq!(requests.sensor.get(), 0);
        session.mouse_wake.checked = Some(Instant::now() - RETRY);
        session.check_sleeping_receiver(|| false);
        assert_eq!(requests.slots.get(), 4);
        assert!(session.tick().is_none());
        // Firmware can keep reporting sleep even after the sensor is awake.
        session.failed_mouse_read.as_mut().unwrap().1 = Instant::now() - INVENTORY_INTERVAL;
        session.check_sleeping_receiver(|| unreachable!());
        assert!(matches!(session.tick(), Some(Reply::Tick(Some(100), ..))));
        assert!(requests.sensor.get() > 0);
    }

    #[test]
    fn open_editor_resumes_sensor_after_wake_or_unavailable_slot_report() {
        for awake in [Some(true), None] {
            let (mut session, requests) = sleeping_editor(awake);
            session.check_sleeping_receiver(|| true);
            assert!(session.retrying_mouse());
            assert_eq!(requests.slots.get(), 0);
            session.check_sleeping_receiver(|| false);
            assert!(!session.retrying_mouse());
            assert!(requests.slots.get() > 0);
            assert_eq!(requests.sensor.get(), 0);
            assert_eq!(session.last_scan.is_none(), awake == Some(true));
            assert!(matches!(session.tick(), Some(Reply::Tick(Some(100), ..))));
            assert!(requests.sensor.get() > 0);
        }
    }

    #[test]
    fn sleeping_original_does_not_delay_other_routes_or_a_same_path_replug() {
        use crate::catalog::units::Unit;
        let (mut session, requests) = sleeping_editor(Some(false));
        session.arrivals.insert(0xb7, Unit::new(0xb7, b"second", 1));
        assert!(session.retrying_mouse());
        session.arrivals.insert(0xb7, Unit::new(0xb7, b"second", 2));
        assert!(session.retrying_mouse());
        session
            .arrivals
            .insert(DONGLE, Unit::new(DONGLE, b"receiver", 2));
        session.check_sleeping_receiver(|| unreachable!());
        assert!(!session.retrying_mouse());
        assert_eq!(requests.slots.get(), 0);
        assert!(matches!(session.tick(), Some(Reply::Tick(Some(100), ..))));

        let (mut session, _) = sleeping_editor(Some(false));
        let delay = |session: &Session| MouseConnection::current(session).unwrap().sensor_retry();
        assert_eq!(delay(&session), INVENTORY_INTERVAL);
        for route in [DOCK, WIRED] {
            session.link.as_mut().unwrap().pid = route;
            session
                .arrivals
                .insert(route, Unit::new(route, b"other route", 1));
            assert_eq!(delay(&session), RETRY);
        }
        session.link.as_mut().unwrap().pid = DONGLE;
        session.radios.insert(DONGLE, 0x271);
        session
            .arrivals
            .insert(0x271, Unit::new(0x271, b"shared", 1));
        assert_eq!(delay(&session), RETRY);
        session.radios.clear();
        session.receiver_slots.clear();
        assert_eq!(delay(&session), RETRY);
        session
            .receiver_slots
            .insert(DONGLE, slots(DONGLE, DONGLE, true));
        assert_eq!(delay(&session), RETRY);
    }

    #[test]
    fn numbered_editors_reuse_the_primary_usb_scan_until_manual_refresh() {
        use crate::catalog::units::Unit;
        let paired = Unit::paired(0x00e8, b"paired");
        let left = Unit::new(0x00b7, b"left", 1);
        let right = Unit::new(0x00b7, b"right", 2);
        assert!(refresh_usb(None, true));
        for unit in [paired, left, right] {
            assert!(!refresh_usb(Some(unit), true));
        }
        assert!(refresh_usb(Some(paired), false));
        assert!(refresh_usb(Some(left), false));
        assert!(refresh_usb(None, false));
    }

    #[test]
    fn sleeping_naga_probes_only_its_receiver_then_refreshes_on_wake() {
        for receiver in [DONGLE, DOCK] {
            let sleeping = slots(receiver, DONGLE, false);
            let awake = slots(receiver, DONGLE, true);
            assert!(sleeping.asleep(DONGLE) && !awake.asleep(DONGLE));
            for other in [false, true] {
                let mut scan = Inventory {
                    usb: vec![receiver],
                    receiver_slots: [(receiver, sleeping)].into(),
                    ..Default::default()
                };
                if other {
                    scan.usb.push(0xb7);
                    scan.receiver_slots.insert(0xb7, slots(0xb7, 0xb7, true));
                }
                let mut pending = MouseWake::default();
                pending.observe(&scan, Instant::now());
                assert!(!pending.changed(
                    &scan.receiver_slots,
                    |_| unreachable!(),
                    |_| unreachable!()
                ));
                for current in [Some(sleeping), None, Some(awake)] {
                    pending.checked = Some(Instant::now() - RETRY);
                    let changed = pending.changed(
                        &scan.receiver_slots,
                        |target| {
                            assert_eq!(target, receiver);
                            current
                        },
                        |_| unreachable!(),
                    );
                    assert_eq!(changed, current == Some(awake));
                    assert!(!pending.changed(
                        &scan.receiver_slots,
                        |_| unreachable!(),
                        |_| unreachable!()
                    ));
                }
                scan.battery.insert(receiver, (75, Charge::Known(false)));
                pending.observe(&scan, Instant::now() - RETRY);
                assert!(!pending.changed(
                    &scan.receiver_slots,
                    |_| unreachable!(),
                    |_| unreachable!()
                ));
            }
        }
    }

    #[test]
    fn unknown_receiver_retries_are_bounded_and_standalone_docks_stay_idle() {
        let mut pending = MouseWake::default();
        let mut scan = Inventory {
            usb: vec![DOCK, WIRED, 0xb7],
            ..Default::default()
        };
        for awake in [false, true] {
            pending.observe(&scan, Instant::now() - RETRY);
            assert_eq!(
                pending.changed(
                    &scan.receiver_slots,
                    |_| unreachable!(),
                    |route| {
                        assert_eq!(route.pid, DOCK);
                        awake
                    }
                ),
                awake
            );
            assert!(!pending.changed(&scan.receiver_slots, |_| unreachable!(), |_| unreachable!()));
        }
        scan.receiver_slots.insert(DOCK, slots(DOCK, 0xa8, false));
        assert!(scan.standalone_dock());
        pending.observe(&scan, Instant::now() - RETRY);
        assert!(!pending.changed(&scan.receiver_slots, |_| unreachable!(), |_| unreachable!()));
    }

    #[test]
    fn failed_presence_waits_after_completion_and_never_catches_up() {
        let mut session = Session {
            last_presence: Some(Instant::now() - PRESENCE_INTERVAL),
            last_scan: Some(Instant::now()),
            usb: vec![DONGLE, 0xb7],
            ..Default::default()
        };
        assert!(!session.needs_scan(&[DONGLE, 0xb7]));
        assert!(session.needs_scan(&[DONGLE]));
        let finished = Cell::new(Instant::now());
        let result = session.check_presence(
            || {
                finished.set(Instant::now());
                anyhow::bail!("device list changed")
            },
            || false,
            &|_| unreachable!(),
        );
        assert!(matches!(result, Some(Err(_))));
        assert!(session.last_presence.unwrap() >= finished.get());
        assert!(session.last_scan.is_none());
        assert!(
            session
                .check_presence(|| unreachable!(), || false, &|_| unreachable!())
                .is_none()
        );
        assert_eq!(session.usb, [DONGLE, 0xb7]);
    }

    #[test]
    fn bluetooth_outage_ends_even_when_the_next_scan_has_no_peers() {
        let mut session = Session {
            last_scan: Some(Instant::now()),
            ..Default::default()
        };
        for unavailable in [true, false] {
            session.last_presence = Some(Instant::now() - PRESENCE_INTERVAL);
            let update = session
                .check_presence(
                    || {
                        Ok(Discovery {
                            bluetooth_unavailable: unavailable,
                            ..Default::default()
                        })
                    },
                    || true,
                    &|_| unreachable!(),
                )
                .unwrap()
                .unwrap();
            assert_eq!(update.bluetooth_unavailable, unavailable);
            assert!(update.usb.is_empty() && update.units.is_empty());
        }
    }

    #[test]
    fn queued_command_postpones_wake_probe_without_losing_the_next_change() {
        let mut session = Session {
            last_presence: Some(Instant::now() - PRESENCE_INTERVAL),
            last_scan: Some(Instant::now()),
            usb: vec![DONGLE],
            ..Default::default()
        };
        let checked = Instant::now() - RETRY;
        session.mouse_wake = MouseWake {
            checked: Some(checked),
            receivers: vec![route(DONGLE)],
        };
        assert!(
            session
                .check_presence(
                    || Ok(Discovery {
                        usb: vec![DONGLE],
                        ..Default::default()
                    }),
                    || true,
                    &|_| unreachable!(),
                )
                .is_none()
        );
        assert_eq!(session.mouse_wake.checked, Some(checked));
        session.last_presence = Some(Instant::now() - PRESENCE_INTERVAL);
        let removed =
            session.check_presence(|| Ok(Discovery::default()), || true, &|_| unreachable!());
        assert!(removed.unwrap().unwrap().usb.is_empty());
        assert!(session.mouse_wake.receivers.is_empty());
    }

    #[test]
    fn failed_read_does_not_delay_a_replug_wake_or_changed_profile() {
        use crate::catalog::units::Unit;
        let mut session = Session {
            link: Some(crate::simulation::mock(false)),
            observed_slot: Some(1),
            ..Default::default()
        };
        let _ = session.mouse_unavailable();
        assert!(!session.retrying_mouse());
        let unit = |arrival| Unit::new(DOCK, b"same path", arrival);
        session.arrivals.insert(DOCK, unit(1));
        let _ = session.mouse_unavailable();
        assert!(session.retrying_mouse());
        session.arrivals.insert(DOCK, unit(2));
        assert!(!session.retrying_mouse());
        session
            .receiver_slots
            .insert(DOCK, slots(DOCK, DONGLE, false));
        let _ = session.mouse_unavailable();
        assert!(session.retrying_mouse());
        session
            .receiver_slots
            .insert(DOCK, slots(DOCK, DONGLE, true));
        assert!(!session.retrying_mouse());
        let _ = session.mouse_unavailable();
        session.observed_slot = Some(2);
        assert!(!session.retrying_mouse());
        let _ = session.mouse_unavailable();
        session.arrivals.clear();
        assert!(!session.retrying_mouse());
    }

    #[test]
    fn unavailable_mouse_backs_off_reports_and_resumes_after_verified_read() {
        let reports = Rc::new(Cell::new(0));
        let counter = reports.clone();
        let mut session = Session {
            link: Some(crate::simulation::power_reports(move || {
                counter.set(counter.get() + 1);
                (255, 0, 0)
            })),
            arrivals: [(DOCK, crate::catalog::units::Unit::new(DOCK, b"receiver", 1))].into(),
            observed_slot: Some(1),
            ..Default::default()
        };
        let _ = session.mouse_unavailable();
        for _ in 0..100 {
            assert!(session.retrying_mouse() && session.tick().is_none());
        }
        assert_eq!(reports.get(), 0);
        session.failed_mouse_read.as_mut().unwrap().1 = Instant::now() - RETRY;
        assert!(matches!(session.tick(), Some(Reply::Tick(Some(100), ..))));
        assert!(reports.get() > 0 && !session.retrying_mouse());
        let _ = session.mouse_unavailable();
        session.forget_slot();
        assert!(!session.retrying_mouse());
    }
}
