//! Synthetic USB topology and descriptors only. No host enumeration or opens.
use super::*;
use std::cell::Cell;

const NAGA: &str = r"USB\VID_1532&PID_00E8\receiver";
const OTHER: &str = r"USB\VID_1532&PID_00B7\other";
const COLLECTION: &str = r"HID\VID_1532&PID_00E8&MI_00&Col01\one";

fn topology(usb: u64, collection: u64, other: bool) -> Topology {
    let mut result = Topology::default();
    if usb > 0 {
        result.add(NAGA, usb);
        result.add(COLLECTION, collection);
        result.paths.insert(path_key(b"mouse"));
    }
    if other {
        result.add(OTHER, 8);
        result.paths.insert(path_key(b"another"));
    }
    result
}

#[derive(Default)]
struct Fixture {
    slot: Mutex<Cache<usize>>,
    enumerations: Cell<usize>,
}

impl Fixture {
    fn count(&self, now: Instant, scan: impl Fn() -> Topology) -> Result<Option<usize>> {
        lookup(
            &self.slot,
            || Ok(scan()),
            || {
                self.enumerations.set(self.enumerations.get() + 1);
                Ok((self.enumerations.get(), scan().paths))
            },
            || now,
        )
        .map(|r| r.map(|v| *v))
    }
}

#[test]
fn only_usb_parents_and_composite_interfaces_trigger_discovery() {
    for id in [
        NAGA,
        OTHER,
        r"usb\vid_1532&pid_00e8&mi_01\test",
        r"USB\VID_26CE&PID_01A2\board",
        r"USB\VID_26CE&PID_01A2&MI_00\board",
    ] {
        assert!(relevant(id));
    }
    for id in [
        COLLECTION,
        r"BTHLEDEVICE\VID_1532&PID_00E9\paired",
        r"USB\VID_1234&PID_00E8\other",
        r"USB\VID_26CE&PID_01A21\other",
        r"ROOT\USB\VID_1532&PID_00E8\other",
        r"USB\VID_1532&PID_00E8\bad\path",
    ] {
        assert!(!relevant(id));
    }
}

#[test]
fn bluetooth_churn_with_or_without_a_second_mouse_does_not_repeat_hid_walks() -> Result<()> {
    for (receiver, other) in [(0, false), (0, true), (1, false), (1, true)] {
        let fixture = Fixture::default();
        let start = Instant::now();
        for seconds in 0..120 {
            let now = start + Duration::from_secs(seconds);
            // Each presence tick plus several opens for radio, battery,
            // ownership and the plate. Only the native BT state changes.
            for _ in 0..5 {
                let scan = || {
                    let mut state = topology(receiver, 1, other);
                    let id = r"BTHENUM\VID_1532&PID_00E9\paired";
                    if seconds % 2 == 0 && relevant(id) {
                        state.add(id, seconds + 1);
                    }
                    state
                };
                assert_eq!(
                    fixture.count(now, scan)?,
                    (receiver > 0 || other).then_some(1)
                );
            }
        }
        assert_eq!(
            fixture.enumerations.get(),
            usize::from(receiver > 0 || other)
        );
    }
    Ok(())
}

#[test]
fn same_path_replug_new_collection_and_duplicate_mouse_each_invalidate() -> Result<()> {
    let f = Fixture::default();
    let now = Instant::now();
    assert_eq!(f.count(now, || topology(1, 2, false))?, Some(1));
    assert_eq!(f.count(now, || topology(3, 2, false))?, Some(2));
    assert_eq!(f.count(now, || topology(3, 4, false))?, Some(3));
    assert_eq!(
        f.count(now, || {
            let mut t = topology(3, 4, false);
            t.paths.insert(path_key(b"new collection"));
            t
        })?,
        Some(4)
    );
    assert_eq!(
        f.count(now, || {
            let mut t = topology(3, 4, false);
            t.add(r"USB\VID_1532&PID_00E8\second", 5);
            t
        })?,
        Some(5)
    );
    assert_eq!(f.count(now, Topology::default)?, None);
    assert_eq!(f.count(now, || topology(3, 4, false))?, Some(6));
    Ok(())
}

#[test]
fn failed_probe_or_change_mid_enumeration_discards_both_snapshots() -> Result<()> {
    let f = Fixture::default();
    let now = Instant::now();
    f.count(now, || topology(1, 1, false))?;
    let mut n = 1;
    let result = lookup(
        &f.slot,
        || {
            n += 1;
            Ok(topology(n, 1, false))
        },
        || Ok((42, BTreeSet::new())),
        || now,
    );
    assert!(result.is_err() && f.slot.lock().unwrap().snapshot.is_none());
    assert_eq!(f.count(now, || topology(1, 1, false))?, Some(2));
    let result = lookup(&f.slot, || anyhow::bail!("gone"), || unreachable!(), || now);
    assert!(result.is_err() && f.slot.lock().unwrap().snapshot.is_none());
    Ok(())
}

#[test]
fn bounded_retry_for_incomplete_descriptors_and_no_reuse_without_arrival() -> Result<()> {
    let f = Fixture::default();
    let start = Instant::now();
    let observe = || topology(1, 2, false);
    lookup(
        &f.slot,
        || Ok(observe()),
        || Ok((7, BTreeSet::new())),
        || start,
    )?;
    assert_eq!(f.count(start, observe)?, Some(7));
    assert_eq!(f.count(start + INCOMPLETE, observe)?, Some(1));
    assert_eq!(f.count(start + INCOMPLETE + MAX_AGE, observe)?, Some(2));
    for _ in 0..2 {
        f.count(start, || topology(1, 0, false))?;
        assert!(f.slot.lock().unwrap().snapshot.is_none());
    }
    assert_eq!(f.enumerations.get(), 4);
    Ok(())
}

#[test]
fn a_worker_reuses_descriptors_until_a_refresh_on_another_thread() -> Result<()> {
    let f = Fixture::default();
    let now = Instant::now();
    let scan = || topology(1, 2, false);
    assert_eq!(f.count(now, scan)?, Some(1));
    let slot = &f.slot;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let data = lookup(slot, || Ok(scan()), || unreachable!(), || now).unwrap();
            assert_eq!(data.as_deref(), Some(&1));
            slot.lock().unwrap().clear();
        });
    });
    assert_eq!(f.count(now, scan)?, Some(2));
    Ok(())
}

#[test]
fn a_late_enumeration_cannot_reinstall_descriptors_after_refresh() -> Result<()> {
    let f = Fixture::default();
    let now = Instant::now();
    let scan = || topology(1, 2, true);
    let result = lookup(
        &f.slot,
        || Ok(scan()),
        || {
            f.slot.try_lock().unwrap().clear();
            assert_eq!(f.count(now, scan)?, Some(1));
            Ok((42, scan().paths))
        },
        || now,
    )?;
    assert_eq!(result.as_deref(), Some(&42));
    assert_eq!(f.count(now, scan)?, Some(1));
    Ok(())
}

#[test]
fn opened_collection_must_match_the_exact_usb_descriptor() {
    let mouse = Collection {
        path: c"one",
        product: (0x1532, 0xe8),
        interface: 0,
        bus: BusType::Usb as u32,
        usage: (1, 2),
    };
    assert!(check(mouse, mouse).is_ok());
    for other in [
        Collection {
            path: c"two",
            ..mouse
        },
        Collection {
            product: (0x1532, 0xe7),
            ..mouse
        },
        Collection {
            interface: 1,
            ..mouse
        },
        Collection {
            usage: (0x59, 1),
            ..mouse
        },
        Collection {
            bus: BusType::Bluetooth as u32,
            ..mouse
        },
    ] {
        assert!(check(mouse, other).is_err());
    }
    let bluetooth = Collection {
        bus: BusType::Bluetooth as u32,
        ..mouse
    };
    assert!(check(bluetooth, bluetooth).is_err());
}
