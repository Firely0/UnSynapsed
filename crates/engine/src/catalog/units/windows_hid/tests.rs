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
fn simultaneous_cold_workers_share_one_walk() -> Result<()> {
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    let slot = Mutex::new(Cache::default());
    let now = Instant::now();
    let workers = 6;
    let start = Barrier::new(workers);
    let walks = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let tasks = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut reads = 0;
                    let data = lookup(
                        &slot,
                        || {
                            reads += 1;
                            if reads == 1 {
                                start.wait();
                            }
                            Ok(topology(1, 2, true))
                        },
                        || {
                            let index = walks.fetch_add(1, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(20));
                            Ok((index, topology(1, 2, true).paths))
                        },
                        || now,
                    )?;
                    Ok::<_, anyhow::Error>(data.unwrap())
                })
            })
            .collect::<Vec<_>>();
        let data = tasks
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(walks.load(Ordering::Relaxed), 1);
        assert!(data.iter().all(|d| Arc::ptr_eq(&data[0], d)));
        Ok(())
    })
}

#[test]
fn new_arrivals_do_not_wait_for_an_old_walk_and_failed_walks_clear() -> Result<()> {
    let f = Fixture::default();
    let now = Instant::now();
    let new = || topology(3, 4, true);
    let result = lookup(
        &f.slot,
        || Ok(topology(1, 2, true)),
        || {
            // A replacement receiver has the same collection path.
            assert_eq!(f.count(now, new)?, Some(1));
            anyhow::bail!("old device left")
        },
        || now,
    );
    assert!(result.is_err());
    assert_eq!(f.count(now, new)?, Some(1));
    let result = lookup(
        &f.slot,
        || Ok(new()),
        || anyhow::bail!("enumeration failed"),
        || now + MAX_AGE,
    );
    assert!(result.is_err());
    assert!(f.slot.lock().unwrap().pending.is_none());
    assert_eq!(f.count(now + MAX_AGE, new)?, Some(2));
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
fn an_empty_global_list_cannot_disconnect_units_that_still_have_hid_paths() -> Result<()> {
    let f = Fixture::default();
    let start = Instant::now();
    let scan = || topology(1, 2, true);
    assert_eq!(f.count(start, scan)?, Some(1));
    let expired = start + MAX_AGE;
    lookup(
        &f.slot,
        || Ok(scan()),
        || Ok((0, BTreeSet::new())),
        || expired,
    )?;
    for after in [Duration::ZERO, INCOMPLETE / 2] {
        let count = f.count(expired + after, scan)?;
        assert_eq!(count, Some(0));
        assert!(confirm_empty(count == Some(0), || Ok(scan())).is_err());
    }
    // No repeated scan while the failed global read cools down.
    assert_eq!(f.count(expired + INCOMPLETE, scan)?, Some(2));
    confirm_empty(false, || unreachable!())?;
    confirm_empty(true, || Ok(Topology::default()))?;
    let mut no_hid = Topology::default();
    no_hid.add(OTHER, 8);
    confirm_empty(true, || Ok(no_hid))?;
    Ok(())
}

#[test]
fn incomplete_capabilities_retry_even_when_the_usb_path_does_not_change() -> Result<()> {
    let start = Instant::now();
    let scan = || topology(1, 2, false);
    let pad = Collection {
        path: c"mouse",
        product: (0x1532, 0xe8),
        interface: 0,
        bus: BusType::Usb as u32,
        usage: (1, 0),
    };
    for usage in [(1, 0), (0xff00, 0), (1, 3)] {
        assert_eq!(
            Collection { usage, ..pad }.confirmed_path(),
            Some(path_key(b"mouse"))
        );
    }
    for early in [
        Collection {
            interface: -1,
            ..pad
        },
        Collection {
            usage: (0, 0),
            ..pad
        },
        Collection {
            bus: BusType::Unknown as u32,
            ..pad
        },
    ] {
        let f = Fixture::default();
        let first = lookup(
            &f.slot,
            || Ok(scan()),
            || Ok((7, early.confirmed_path().into_iter().collect())),
            || start,
        )?
        .unwrap();
        assert_eq!(f.count(start, scan)?, Some(7));
        let retry = start + INCOMPLETE;
        assert_eq!(f.count(retry, scan)?, Some(1));
        f.slot.lock().unwrap().shorten_if_current(&first);
        assert_eq!(f.count(retry + INCOMPLETE, scan)?, Some(1));
        let current = lookup(&f.slot, || Ok(scan()), || unreachable!(), || retry)?.unwrap();
        f.slot.lock().unwrap().shorten_if_current(&current);
        assert_eq!(f.count(retry + INCOMPLETE, scan)?, Some(2));
    }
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
