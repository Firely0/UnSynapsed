//! A numbered editor owns its notification stream on another worker. A
//! dashboard rescan can recognize that subscription, but must never borrow
//! the connection, send commands, or enable a second subscriber.
use super::{Unit, units};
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

static LIVE: Mutex<BTreeMap<Key, Weak<()>>> = Mutex::new(BTreeMap::new());

pub(super) struct Subscription {
    key: Key,
    generation: Arc<()>,
}

impl Subscription {
    pub(super) fn new(unit: Unit, service: &str) -> Option<Self> {
        if !unit.bluetooth || units::selected() != Some(unit) {
            return None;
        }
        let key = key(unit, service);
        let generation = Arc::new(());
        LIVE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, Arc::downgrade(&generation));
        Some(Self { key, generation })
    }

    pub(super) fn current(&self) -> bool {
        LIVE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.key)
            .is_some_and(|g| g.ptr_eq(&Arc::downgrade(&self.generation)))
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
pub(super) fn verified<T>(
    unit: Unit,
    service: &str,
    verify: impl FnOnce() -> Option<T>,
) -> Option<T> {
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
    let active = verify();
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if !live.get(&key).is_some_and(|now| now.ptr_eq(&before)) {
        return None;
    }
    if active.is_none() {
        live.remove(&key);
    }
    active
}

#[cfg(test)]
mod tests {
    use super::*;
    use units::Scope;

    fn retained(unit: Unit, service: &str, check: impl FnOnce() -> bool) -> bool {
        verified(unit, service, || check().then_some(())).is_some()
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
        assert!(Subscription::new(first, "a").is_none());
        let guard = std::thread::spawn(move || {
            Scope::Device(first).run(|| Subscription::new(first, "a").unwrap())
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
    fn losing_the_host_or_the_subscription_requires_fresh_identification() {
        let unit = Unit::paired(0xe9, b"mouse");
        let owner = Scope::Device(unit);
        let subscribe = || owner.run(|| Subscription::new(unit, "service").unwrap());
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
