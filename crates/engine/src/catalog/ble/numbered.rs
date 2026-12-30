//! A numbered editor owns its notification stream on another worker. A
//! dashboard rescan can recognize that subscription, but must never borrow
//! the connection, send commands, or enable a second subscriber.
use super::{Unit, deadline, units};
use anyhow::{Result, anyhow};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};

// Keep only hashes. The Pod's physical unit may represent several service
// paths, so the service used to subscribe is part of the match as well.
type Key = (Unit, Unit);
fn key(unit: Unit, service: &str) -> Key {
    (unit, Unit::paired(unit.pid, service.as_bytes()))
}

// A host can report a new subscriber on the same path after a rapid
// reconnect. Require proof from the original fd or callback generation.
type Witness = dyn Fn() -> bool + Send + Sync;
static LIVE: Mutex<BTreeMap<Key, Weak<Witness>>> = Mutex::new(BTreeMap::new());

pub(super) struct Subscription {
    key: Key,
    generation: Arc<Witness>,
}

impl Subscription {
    pub(super) fn new(
        unit: Unit,
        service: &str,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Option<Self> {
        if !unit.bluetooth || units::selected() != Some(unit) {
            return None;
        }
        let key = key(unit, service);
        let generation: Arc<Witness> = Arc::new(active);
        LIVE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::downgrade(&generation));
        Some(Self { key, generation })
    }

    pub(super) fn current(&self) -> bool {
        let held = LIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.key)
            .is_some_and(|g| g.ptr_eq(&Arc::downgrade(&self.generation)));
        held && (self.generation)()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        if live
            .get(&self.key)
            .is_some_and(|g| g.ptr_eq(&Arc::downgrade(&self.generation)))
        {
            live.remove(&self.key);
        }
    }
}

pub(super) fn disconnected(unit: Unit, service: &str) {
    LIVE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key(unit, service));
}

// Only for a previously verified dashboard entry. A primary worker must
// already have excluded this PID from its own set of accessible devices.
// None allows regular identification. A lost owner returns an error,
// preventing a competing subscription in the same scan.
pub(super) fn verified<T>(
    unit: Unit,
    service: &str,
    verify: impl FnOnce() -> Result<T>,
) -> Option<Result<T>> {
    if units::selected().is_some() || units::accepts(unit.pid, || Some(unit)) {
        return None;
    }
    let key = key(unit, service);
    let before = LIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()?;
    // Never lock across an OS call. A disconnect, unsubscribe or even a
    // second subscription on exactly the same path invalidates this scan.
    let current = || before.upgrade().is_some_and(|check| check());
    let result = if current() {
        verify()
    } else {
        Err(anyhow!("Bluetooth disconnected"))
    };
    let connected = current();
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if !live.get(&key).is_some_and(|now| now.ptr_eq(&before)) {
        return Some(Err(anyhow!("Bluetooth disconnected")));
    }
    if !connected || result.is_err() && deadline::check().is_ok() {
        live.remove(&key);
    }
    Some(if connected {
        result
    } else {
        Err(anyhow!("Bluetooth disconnected"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use units::Scope;

    fn retained(unit: Unit, service: &str, check: impl FnOnce() -> bool) -> bool {
        verified(unit, service, || {
            anyhow::ensure!(check(), "Bluetooth disconnected");
            Ok(())
        })
        .is_some_and(|result| result.is_ok())
    }

    fn split(unit: Unit) -> Scope {
        let primary = Scope::primary();
        if let Scope::Primary(pids) = &primary {
            pids.write().unwrap().insert(unit.pid);
        }
        primary
    }

    #[test]
    fn only_the_excluded_dashboard_can_recognize_an_owned_service() {
        let first = Unit::paired(0x566, b"first");
        let other = Unit::paired(0x566, b"other");
        let owner = Scope::Device(first);
        let primary = split(first);
        assert!(Subscription::new(first, "a", || true).is_none());
        let guard = std::thread::spawn(move || {
            Scope::Device(first).run(|| Subscription::new(first, "a", || true).unwrap())
        })
        .join()
        .unwrap();
        assert!(!retained(first, "a", || panic!()));
        owner.run(|| assert!(!retained(first, "a", || panic!())));
        Scope::primary().run(|| assert!(!retained(first, "a", || panic!())));
        primary.run(|| {
            assert!(!retained(first, "b", || panic!()));
            assert!(!retained(other, "a", || panic!()));
            assert!(retained(first, "a", || true));
            assert!(!retained(first, "a", || {
                drop(guard);
                true
            }));
            assert!(!retained(first, "a", || panic!()));
        });
    }

    #[test]
    fn a_reused_host_path_needs_the_original_stream_even_when_the_os_reports_notify() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let unit = Unit::paired(0x530, b"same host");
        for lost_before_check in [true, false] {
            let connected = Arc::new(AtomicBool::new(true));
            let witness = connected.clone();
            let owner = Scope::Device(unit).run(|| {
                Subscription::new(unit, "same service", move || {
                    witness.load(Ordering::Acquire)
                })
                .unwrap()
            });
            connected.store(!lost_before_check, Ordering::Release);
            split(unit).run(|| {
                let probe = verified(unit, "same service", || {
                    assert!(!lost_before_check);
                    connected.store(false, Ordering::Release);
                    Ok(())
                });
                // Never ask the caller to fall back to a second subscription.
                assert!(matches!(probe, Some(Err(_))));
                connected.store(true, Ordering::Release);
                assert!(!owner.current());
                assert!(!retained(unit, "same service", || panic!()));
            });
        }
    }

    #[test]
    fn a_scan_timeout_does_not_revoke_an_otherwise_live_owner() {
        let unit = Unit::paired(0xe9, b"busy scan");
        let owner = Scope::Device(unit).run(|| Subscription::new(unit, "timer", || true).unwrap());
        split(unit).run(|| {
            {
                let _expired = deadline::until(std::time::Instant::now());
                assert!(matches!(
                    verified(unit, "timer", deadline::check),
                    Some(Err(_))
                ));
            }
            assert!(owner.current());
            assert!(retained(unit, "timer", || true));
        });
    }

    #[test]
    fn losing_the_host_or_the_subscription_requires_fresh_identification() {
        let unit = Unit::paired(0xe9, b"mouse");
        let owner = Scope::Device(unit);
        let subscribe = || owner.run(|| Subscription::new(unit, "service", || true).unwrap());
        let first = subscribe();
        split(unit).run(|| {
            assert!(!retained(unit, "service", || false));
            assert!(!first.current());
            assert!(!retained(unit, "service", || true));
            let second = subscribe();
            drop(first);
            assert!(second.current());
            let mut replacement = None;
            assert!(!retained(unit, "service", || {
                disconnected(unit, "service");
                replacement = Some(subscribe());
                true
            }));
            assert!(!second.current());
            drop(second);
            assert!(replacement.unwrap().current());
            assert!(!retained(unit, "service", || true));
        });
    }
}
