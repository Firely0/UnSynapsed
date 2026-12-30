//! The USB arrival belongs to the receiver. An unreadable scan, duplicate
//! child or change in the other slot is not evidence of a new arrival.
use super::{BTreeMap, BTreeSet, PRODUCTS, Unit};
use crate::{pairing, worker::Inventory};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    Consumed,
    Asleep,
}

#[derive(Default)]
pub(super) struct Arrivals {
    seen: BTreeMap<(Unit, u16), Seen>,
    awake: BTreeSet<(Unit, u16)>,
}

impl Arrivals {
    pub(super) fn observe(&mut self, scan: &Inventory) {
        self.awake.clear();
        self.seen.retain(|&(unit, pid), seen| {
            let receiver = unit.pid;
            let Some(&current) = scan.arrivals.get(&receiver) else {
                // A missing identity while the USB device is still enumerated
                // must not let an inconclusive scan rearm an earlier restore.
                return scan.usb.contains(&receiver);
            };
            if current != unit {
                return false;
            }
            if let Some(list) = scan.receiver_slots.get(&receiver)
                && list.receiver == receiver
            {
                match list.status(pid) {
                    pairing::Status::Awake if *seen == Seen::Asleep => return false,
                    pairing::Status::Awake | pairing::Status::Asleep => {}
                    // An unpair or unrecognized replacement breaks the
                    // sleep/wake sequence even if the same PID returns.
                    _ => *seen = Seen::Consumed,
                }
            }
            true
        });
        for (&receiver, slots) in &scan.receiver_slots {
            let Some(&unit) = scan.arrivals.get(&receiver) else {
                continue;
            };
            if unit.pid != receiver || unit.bluetooth || slots.receiver != receiver {
                continue;
            }
            for child in slots
                .devices()
                .filter(|d| pairing::carries(receiver, d.pid))
            {
                let pid = child.pid;
                if !slots.known() {
                    self.seen.insert((unit, pid), Seen::Consumed);
                    continue;
                }
                if !child.awake {
                    self.seen.insert((unit, pid), Seen::Asleep);
                    continue;
                }
                let routed = scan.radios.get(&pid) == Some(&receiver)
                    || crate::routes::paired_route(receiver, pid)
                        .is_some_and(|r| scan.paired_routes.contains(&r.id));
                if routed && unique(scan, receiver, pid) {
                    self.awake.insert((unit, pid));
                } else {
                    // Resolving an ambiguity alone is never a wake event.
                    self.seen.insert((unit, pid), Seen::Consumed);
                }
            }
        }
    }
    pub(super) fn verified(&self, unit: Unit, pid: u16) -> bool {
        self.awake.contains(&(unit, pid))
    }
    pub(super) fn take(&mut self, unit: Unit, pid: u16) -> bool {
        self.verified(unit, pid) && self.seen.insert((unit, pid), Seen::Consumed).is_none()
    }
}

fn unique(scan: &Inventory, receiver: u16, pid: u16) -> bool {
    let Some(product) = PRODUCTS.get(&pid) else {
        return false;
    };
    let same = |id| PRODUCTS.get(&id).is_some_and(|p| p.model == product.model);
    // Include numbered workspaces and dedicated Naga routes. Neither is
    // represented by the map of visible catalog children.
    scan.usb.contains(&receiver)
        && !scan
            .units
            .iter()
            .any(|u| same(u.pid) || pairing::carries(u.pid, pid))
        && !scan.usb.iter().any(|&id| {
            id != receiver
                && (same(id)
                    || pairing::carries(id, pid)
                        && scan.receiver_slots.get(&id).is_none_or(|other| {
                            other.receiver != id
                                || !other.known()
                                || other.devices().any(|d| d.awake && same(d.pid))
                        }))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{DOCK, DONGLE},
        ui::reconnect::State,
    };

    fn scan(receiver: u16, slots: [u8; 7], arrival: u64) -> Inventory {
        let mut link = unsynapsed_engine::simulation::receiver(receiver, slots);
        let list = pairing::Inventory::read(&mut link).unwrap();
        let mut scan = Inventory {
            arrivals: [(receiver, Unit::new(receiver, b"receiver", arrival))].into(),
            receiver_slots: [(receiver, list)].into(),
            usb: vec![receiver],
            shared_dock: receiver == DOCK && list.devices().count() == 2,
            ..Default::default()
        };
        for d in list.devices().filter(|d| d.awake && list.known()) {
            if let Some(route) = crate::routes::paired_route(receiver, d.pid) {
                scan.paired_routes.insert(route.id);
            } else {
                scan.radios.insert(d.pid, receiver);
            }
        }
        scan
    }

    const MOUSE: [u8; 7] = [2, 1, 0, 0xe3, 0, 255, 255];
    const SHARED: [u8; 7] = [2, 1, 0, 0xe3, 1, 2, 0x90];
    const NAGA: [u8; 7] = [2, 1, 0, 0xe8, 0, 255, 255];

    #[test]
    fn radio_restore_requires_a_verified_wake_or_new_usb_arrival() {
        for &(receiver, _) in pairing::RECEIVERS {
            let mut state = State::default();
            let awake = scan(receiver, MOUSE, 1);
            let mut asleep = MOUSE;
            asleep[1] = 0;
            let asleep = scan(receiver, asleep, 1);
            let mut timeout = awake.clone();
            timeout.radios.clear();
            timeout.receiver_slots.clear();
            let unknown = scan(receiver, [2, 1, 0, 0xe3, 0, 1, 0xff], 1);
            let mut no_id = timeout.clone();
            no_id.arrivals.clear();
            assert_eq!(state.inventory(&awake), [0xe3].into());
            assert!(state.watches[&0xe3].due);
            for missing in [&timeout, &no_id, &unknown] {
                assert!(state.inventory(missing).is_empty());
                assert!(state.inventory(&awake).is_empty());
                let w = &state.watches[&0xe3];
                assert!(!w.due && !w.device_due);
            }
            assert!(state.inventory(&asleep).is_empty());
            assert!(state.inventory(&timeout).is_empty());
            assert_eq!(state.inventory(&awake), [0xe3].into());
            assert!(state.watches[&0xe3].due);
            assert!(state.inventory(&awake).is_empty());
            assert_eq!(state.inventory(&scan(receiver, MOUSE, 2)), [0xe3].into());
            assert!(state.watches[&0xe3].due);
        }
    }

    #[test]
    fn radio_restore_does_not_replay_surviving_mouse_or_keyboard_on_a_capability_refresh() {
        let mut state = State::default();
        let mouse = scan(DOCK, MOUSE, 1);
        let shared = scan(DOCK, SHARED, 1);
        let keyboard = scan(DOCK, [2, 0, 255, 255, 1, 2, 0x90], 1);
        assert_eq!(state.inventory(&mouse), [0xe3].into());
        // The controls are invalidated and re-read when the limit changes.
        state.disconnected(0xe3);
        assert_eq!(state.inventory(&shared), [0x290].into());
        assert!(!state.watches[&0xe3].due && state.watches[&0x290].due);
        state.disconnected(0x290);
        assert!(state.inventory(&keyboard).is_empty());
        let w = &state.watches[&0x290];
        assert!(!w.due && !w.device_due);
        state.selected(0x290);
        assert!(state.inventory(&keyboard).is_empty());
        assert!(
            state.watches[&0x290].due,
            "An explicit selection remains valid"
        );
    }

    #[test]
    fn an_unknown_neighbor_or_removed_sleeper_cannot_authorize_a_restore() {
        let mut state = State::default();
        let awake = scan(DOCK, MOUSE, 1);
        let unknown = scan(DOCK, [2, 1, 0, 0xe3, 0, 2, 0xff], 1);
        assert!(state.inventory(&unknown).is_empty());
        assert!(state.inventory(&awake).is_empty());
        let asleep = scan(DOCK, [2, 0, 0, 0xe3, 0, 255, 255], 1);
        let empty = scan(DOCK, [2, 0, 255, 255, 0, 255, 255], 1);
        state.inventory(&asleep);
        state.inventory(&empty);
        assert!(state.inventory(&awake).is_empty());
        assert!(!state.watches[&0xe3].due);
        state.inventory(&asleep);
        assert_eq!(state.inventory(&awake), [0xe3].into());
    }

    #[test]
    fn radio_restore_scopes_dedicated_naga_to_each_original_master() {
        for &(rx, _) in pairing::RECEIVERS {
            let mut state = State::default();
            let pid = if rx == DOCK { DOCK } else { DONGLE };
            let first = scan(rx, NAGA, 1);
            let unit = first.arrivals[&rx];
            assert!(!state.mouse_arrived(pid, Some(unit)));
            assert!(state.inventory(&first).is_empty());
            assert!(state.mouse_arrived(pid, Some(unit)));
            if rx == DOCK {
                state.disconnected(pid);
                state.inventory(&scan(rx, [2, 1, 0, 0xe8, 1, 2, 0x90], 1));
                assert!(!state.mouse_arrived(pid, Some(unit)));
            }
            state.inventory(&first);
            assert!(!state.mouse_arrived(pid, Some(unit)));
            state.inventory(&scan(rx, [2, 0, 0, 0xe8, 0, 255, 255], 1));
            assert!(!state.mouse_arrived(pid, Some(unit)));
            state.inventory(&first);
            assert!(state.mouse_arrived(pid, Some(unit)));
            let replug = scan(rx, NAGA, 2);
            state.inventory(&replug);
            assert!(!state.mouse_arrived(pid, Some(unit)));
            assert!(state.mouse_arrived(pid, Some(replug.arrivals[&rx])));
        }
    }

    #[test]
    fn radio_restore_excludes_duplicate_unreadable_and_numbered_competitors() {
        let clean = scan(DOCK, NAGA, 1);
        let dock = clean.arrivals[&DOCK];
        for fault in 0..4 {
            let mut state = State::default();
            let mut affected = clean.clone();
            match fault {
                0 => affected.usb.push(crate::model::WIRED),
                1 => affected.usb.push(pairing::DOCK_PRO),
                2 => affected.units.push(Unit::new(DONGLE, b"another", 1)),
                _ => {
                    let other = scan(pairing::DOCK_PRO, NAGA, 2);
                    affected.usb.extend(other.usb);
                    affected.receiver_slots.extend(other.receiver_slots);
                    affected.arrivals.extend(other.arrivals);
                }
            }
            state.inventory(&affected);
            assert!(!state.verified(DOCK, dock));
            assert!(!state.mouse_arrived(DOCK, Some(dock)));
            state.inventory(&clean);
            assert!(state.verified(DOCK, dock));
            assert!(!state.mouse_arrived(DOCK, Some(dock)));
            let new = scan(DOCK, NAGA, 3);
            state.inventory(&new);
            assert!(state.mouse_arrived(DOCK, Some(new.arrivals[&DOCK])));
        }
    }
}
