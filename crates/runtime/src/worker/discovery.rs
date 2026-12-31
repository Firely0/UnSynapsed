//! An attached receiver can outlive its mouse by hours. While waiting for a
//! wake, inspect that receiver's slots without reopening unrelated controls.
use super::*;
use crate::pairing;

pub(super) const RETRY: Duration = Duration::from_secs(4);

// Numbered editors are created by the primary scan. Their first discovery
// shares that inventory. Only an explicit USB rescan needs to discard it.
#[cfg(any(windows, test))]
pub(super) fn refresh_usb(unit: Option<crate::catalog::units::Unit>, first: bool) -> bool {
    !first || unit.is_none()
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
    use std::{cell::Cell, rc::Rc};

    fn slots(receiver: u16, pid: u16, awake: bool) -> pairing::Inventory {
        let [hi, lo] = pid.to_be_bytes();
        let mut link =
            crate::simulation::receiver(receiver, [2, awake.into(), hi, lo, 0, 255, 255]);
        pairing::Inventory::read(&mut link).unwrap()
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
        );
        assert!(matches!(result, Some(Err(_))));
        assert!(session.last_presence.unwrap() >= finished.get());
        assert!(session.last_scan.is_none());
        assert!(
            session
                .check_presence(|| unreachable!(), || false)
                .is_none()
        );
        assert_eq!(session.usb, [DONGLE, 0xb7]);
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
                    || true
                )
                .is_none()
        );
        assert_eq!(session.mouse_wake.checked, Some(checked));
        session.last_presence = Some(Instant::now() - PRESENCE_INTERVAL);
        let removed = session.check_presence(|| Ok(Discovery::default()), || true);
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
