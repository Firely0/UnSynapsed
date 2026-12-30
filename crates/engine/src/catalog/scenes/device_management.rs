//! Local RGB ownership, scoped to a worker and its verified USB arrivals.
//! A pending handoff stays revoked even if the UI enables it again before
//! the worker drops the old effect. Never use a product/model ID as a key.
use crate::catalog::units::{self, Unit};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, RwLock},
};

#[derive(Default)]
struct State {
    disabled: BTreeSet<String>,
    pending: BTreeSet<String>,
    generation: u64,
}

#[derive(Clone, Default)]
pub struct DeviceLighting(Arc<RwLock<State>>);

impl DeviceLighting {
    pub fn update(&self, disabled: &BTreeSet<String>) -> Option<u64> {
        let mut state = self.0.write().unwrap_or_else(|e| e.into_inner());
        if &state.disabled == disabled {
            return None;
        }
        let changed: Vec<_> = state
            .disabled
            .symmetric_difference(disabled)
            .cloned()
            .collect();
        state.pending.extend(changed);
        state.disabled.clone_from(disabled);
        state.generation = state.generation.wrapping_add(1);
        Some(state.generation)
    }

    /// The worker has stopped the selected device. Never replace the whole
    /// exclusion list with an older copy or complete a different handoff.
    /// After timeout the editor takes over revocation and any later re-enable.
    pub fn revoke_after_release(&self, unit: Unit, deadline: std::time::Instant) {
        let mut state = self.0.write().unwrap_or_else(|e| e.into_inner());
        if std::time::Instant::now() < deadline {
            state.disabled.insert(unit.folder());
        }
    }

    fn unrestricted(&self) -> bool {
        let state = self.0.read().unwrap_or_else(|e| e.into_inner());
        state.disabled.is_empty() && state.pending.is_empty()
    }

    pub(super) fn allowed(&self, unit: Unit) -> bool {
        let state = self.0.read().unwrap_or_else(|e| e.into_inner());
        if state.disabled.is_empty() && state.pending.is_empty() {
            return true;
        }
        let key = unit.persistent().folder();
        !state.disabled.contains(&key) && !state.pending.contains(&key)
    }

    fn pending(&self) -> Option<u64> {
        let state = self.0.read().unwrap_or_else(|e| e.into_inner());
        (!state.pending.is_empty()).then_some(state.generation)
    }

    fn finish(&self, generation: u64) {
        let mut state = self.0.write().unwrap_or_else(|e| e.into_inner());
        if state.generation == generation {
            state.pending.clear();
        }
    }
}

#[derive(Default)]
struct Context {
    policy: DeviceLighting,
    routes: BTreeMap<u16, Unit>,
}
thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static TARGET: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

pub struct DeviceLightingGuard(Option<Context>, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for DeviceLightingGuard {
    fn drop(&mut self) {
        CONTEXT.set(self.0.take());
    }
}

pub fn install_device_lighting(policy: DeviceLighting) -> DeviceLightingGuard {
    DeviceLightingGuard(
        CONTEXT.replace(Some(Context {
            policy,
            routes: Default::default(),
        })),
        std::marker::PhantomData,
    )
}

pub fn with_device_lighting<T>(policy: DeviceLighting, action: impl FnOnce() -> T) -> T {
    let _guard = install_device_lighting(policy);
    action()
}

pub fn device_lighting_routes(routes: BTreeMap<u16, Unit>) {
    CONTEXT.with_borrow_mut(|context| {
        if let Some(context) = context {
            context.routes = routes;
        }
    });
}

/// A dedicated mouse and dock share the worker's open link. Unlike new
/// catalog transports, it does not enter a fresh scope for each overlay.
pub(crate) fn lighting_arrival(pid: u16) -> Option<Unit> {
    CONTEXT.with_borrow(|context| {
        context
            .as_ref()
            .map_or_else(units::selected, |c| c.routes.get(&pid).copied())
    })
}

/// Compare the physical lifetime, including a radio child's receiver. A
/// worker without a current mapping has no authority to send or restore
/// an old frame, even when both devices allow lighting. Outside a worker,
/// unscoped links retain their ordinary transport identity checks.
pub(crate) fn same_arrival(pid: u16, expected: Option<Unit>) -> bool {
    CONTEXT.with_borrow(|context| match context {
        Some(c) => expected.is_some_and(|u| !u.bluetooth && c.routes.get(&pid) == Some(&u)),
        None => units::selected().is_none_or(|u| !u.bluetooth && expected == Some(u)),
    })
}

// Capture only the verified physical arrival, not a PID-only permission.
pub(in crate::catalog) fn frame_context(pid: u16) -> Option<(DeviceLighting, Unit)> {
    CONTEXT.with_borrow(|context| {
        let c = context.as_ref()?;
        let unit = *c.routes.get(&pid)?;
        c.policy.allowed(unit).then(|| (c.policy.clone(), unit))
    })
}

pub fn device_lighting_pending() -> Option<u64> {
    CONTEXT.with_borrow(|c| c.as_ref().and_then(|c| c.policy.pending()))
}

pub fn finish_device_lighting(generation: u64) {
    CONTEXT.with_borrow(|c| {
        if let Some(c) = c {
            c.policy.finish(generation);
        }
    });
}

pub fn device_lighting_allowed(unit: Unit) -> bool {
    CONTEXT.with_borrow(|c| c.as_ref().is_none_or(|c| c.policy.allowed(unit)))
}

pub fn device_pid_allowed(pid: u16) -> bool {
    CONTEXT.with_borrow(|c| {
        c.as_ref().is_none_or(|c| {
            let unit = c
                .routes
                .get(&pid)
                .copied()
                .or_else(|| units::selected().filter(|u| u.pid == pid));
            unit.map_or_else(|| c.policy.unrestricted(), |unit| c.policy.allowed(unit))
        })
    })
}

// Explicit lighting routes can contain non-Link transports. Keep the
// target across their internal verification reads and multiple writes.
pub(crate) struct TargetGuard(Option<u16>);
impl Drop for TargetGuard {
    fn drop(&mut self) {
        TARGET.set(self.0);
    }
}
pub(crate) fn target(pid: u16) -> TargetGuard {
    TargetGuard(TARGET.replace(Some(pid)))
}
pub fn with_device_target<T>(pid: u16, action: impl FnOnce() -> T) -> T {
    let _guard = target(pid);
    action()
}
pub(super) fn target_pid() -> Option<u16> {
    TARGET.get()
}

pub(super) fn current_allowed(managed: bool) -> bool {
    if let Some(pid) = target_pid() {
        return device_pid_allowed(pid);
    }
    if !managed {
        return true;
    }
    if let Some(unit) = units::selected() {
        return device_lighting_allowed(unit);
    }
    // An unscoped protocol guard must not send a second transfer during
    // handoff. At the next worker iteration only the selected device's
    // leases are discarded; unrelated output can continue.
    device_lighting_pending().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_game_route_requires_the_original_physical_generation() {
        let receiver = Unit::new(0x28d, b"receiver", 1);
        let child = 0x00a4;
        with_device_lighting(DeviceLighting::default(), || {
            assert!(!same_arrival(child, None));
            assert!(!same_arrival(child, Some(receiver)));
            device_lighting_routes([(child, receiver)].into());
            assert_eq!(lighting_arrival(child), Some(receiver));
            assert!(same_arrival(child, Some(receiver)));
            assert!(!same_arrival(child, Some(receiver.endpoint(child))));
            for next in [
                Unit::new(receiver.pid, b"receiver", 2),
                Unit::new(receiver.pid, b"twin", 1),
                Unit::paired(receiver.pid, b"other"),
            ] {
                device_lighting_routes([(child, next)].into());
                assert!(!same_arrival(child, Some(receiver)));
            }
            device_lighting_routes(BTreeMap::new());
            assert!(!same_arrival(child, Some(receiver)));
        });
    }
    #[test]
    fn a_late_release_cannot_overwrite_a_newer_handoff() {
        use std::time::{Duration, Instant};
        let first = Unit::new(0x28d, b"one", 1);
        let second = Unit::new(0x28d, b"two", 1);
        let policy = DeviceLighting::default();
        let pending = policy.update(&[second.folder()].into()).unwrap();
        policy.revoke_after_release(first, Instant::now() + Duration::from_secs(5));
        assert!(!policy.allowed(first) && !policy.allowed(second));
        assert_eq!(policy.pending(), Some(pending));
        policy.finish(pending);
        let enable = policy.update(&[second.folder()].into()).unwrap();
        policy.finish(enable);
        policy.revoke_after_release(first, Instant::now());
        assert!(policy.allowed(first) && !policy.allowed(second));
    }

    #[test]
    fn physical_handoff_blocks_rgb_but_not_unrelated_device_settings() {
        use crate::catalog::scenes::{require_device_management, require_transport_management};
        let a = Unit::new(0x28d, b"first", 1);
        let b = Unit::new(0x025d, b"second", 1);
        let policy = DeviceLighting::default();
        with_device_lighting(policy.clone(), || {
            device_lighting_routes([(a.pid, a), (b.pid, b), (0x00a4, a)].into());
            policy.update(&[a.folder()].into()).unwrap();
            finish_device_lighting(device_lighting_pending().unwrap());
            assert!(require_device_management(a.pid).is_err());
            assert!(require_device_management(0x00a4).is_err());
            assert!(require_device_management(b.pid).is_ok());
            // Missing route evidence cannot grant RGB access while any
            // endpoint is excluded. Ordinary traffic remains available.
            assert!(require_device_management(0x999).is_err());
            assert!(require_transport_management(0x999).is_ok());
            assert!(require_transport_management(a.pid).is_ok());
            with_device_target(a.pid, || {
                assert!(require_transport_management(a.pid).is_err());
                assert!(require_transport_management(b.pid).is_err());
            });
            assert!(require_transport_management(a.pid).is_ok());
        });
    }

    #[test]
    fn device_lighting_handoff_is_scoped_and_cannot_revive_a_pending_lease() {
        let a = Unit::new(0x28d, b"first", 1);
        let b = Unit::new(0x28d, b"second", 2);
        let policy = DeviceLighting::default();
        with_device_lighting(policy.clone(), || {
            device_lighting_routes([(a.pid, a)].into());
            assert!(device_pid_allowed(a.pid));
            policy.update(&[a.folder()].into()).unwrap();
            let generation = device_lighting_pending().unwrap();
            assert!(!device_lighting_allowed(a));
            assert!(device_lighting_allowed(b));
            policy.update(&BTreeSet::new()).unwrap();
            finish_device_lighting(generation);
            assert!(!device_lighting_allowed(a));
            finish_device_lighting(device_lighting_pending().unwrap());
            assert!(device_lighting_allowed(a));
            policy.update(&[a.folder()].into()).unwrap();
            finish_device_lighting(device_lighting_pending().unwrap());
            assert!(!device_lighting_allowed(Unit::new(a.pid, b"first", 3)));
            assert!(device_lighting_allowed(b));
            device_lighting_routes([(b.pid, b)].into());
            assert!(device_pid_allowed(b.pid));
        });
    }
}
