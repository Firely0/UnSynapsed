//! Concrete Windows Hybrid input adapter for explicitly opted-in, scoped sessions.
use super::Backend;
use crate::game_input::blocking::hybrid::{HybridBlocker, Scope as BlockScope};
use anyhow::{Context, Result, ensure};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use unsynapsed_engine::catalog::gaming::hybrid::session::Scope;

/// The owner must use the original scoped transport, never a PID-only reopen.
pub trait ScopedLed {
    fn check(&self, scope: &Scope) -> Result<()>;
    /// Read must validate the original physical scope before and after I/O.
    fn read(&mut self) -> Result<bool>;
}

pub struct Physical<L: ScopedLed> {
    blocker: HybridBlocker,
    scope: Scope,
    block_scope: BlockScope,
    led: Option<L>,
    closed: bool,
    has_shortcuts: bool,
}
impl<L: ScopedLed> Physical<L> {
    /// Only for a validated wired or separately opted-in receiver arrival.
    pub fn open(scope: Scope, led: L, tab: bool, close: bool, authorized: bool) -> Result<Self> {
        ensure!(
            authorized
                && unsynapsed_engine::catalog::gaming::hybrid::test_connection(scope.unit.pid)
                && !scope.unit.bluetooth
                && !scope.profile.is_empty(),
            "Advanced Shortcut Control input not authorized"
        );
        led.check(&scope)?;
        let token = scope.unit.token();
        let generation = u64::from_le_bytes(token[16..].try_into()?);
        let block_scope = BlockScope {
            pid: scope.unit.pid,
            profile: scope.profile.clone(),
            collection: format!("{:?}", scope.unit),
            generation,
        };
        let blocker = HybridBlocker::prepare(block_scope.clone(), tab, close, false)?;
        Ok(Self {
            blocker,
            scope,
            block_scope,
            led: Some(led),
            closed: false,
            has_shortcuts: tab || close,
        })
    }
    fn update_shortcuts(&mut self, tab: bool, close: bool) -> Result<()> {
        self.check()?;
        // Revise the existing hook in place while any shortcut remains
        // selected. No mode cycle or hook gap on nonzero-to-nonzero edits.
        self.blocker
            .update_shortcuts(&self.block_scope, tab, close)?;
        self.has_shortcuts = tab || close;
        Ok(())
    }

    fn check(&self) -> Result<()> {
        ensure!(!self.closed, "Advanced Shortcut Control input closed");
        self.led
            .as_ref()
            .context("Advanced Shortcut Control LED transport closed")?
            .check(&self.scope)
    }
}
impl<L: ScopedLed> Backend for Physical<L> {
    fn led(&mut self) -> Result<bool> {
        ensure!(!self.closed, "Advanced Shortcut Control input closed");
        // HybridLed::read checks the scope on both sides of the actual
        // read. Do not enumerate the same USB arrival a third time here.
        self.led
            .as_mut()
            .context("Advanced Shortcut Control LED transport closed")?
            .read()
    }
    fn blocker(&mut self, enabled: bool) -> Result<()> {
        self.check()?;
        self.blocker
            .poll(&self.block_scope, true, true, Some(enabled), true)?;
        ensure!(
            self.blocker.active() == (enabled && self.has_shortcuts),
            "Advanced Shortcut Control blocker state mismatch"
        );
        Ok(())
    }
    fn close(&mut self) -> Result<()> {
        self.closed = true;
        // Join the hook before dropping its separate LED/HID link.
        // Coordinator restores the worker-owned Guard only after this
        // function returns; no auxiliary Hybrid handle remains open.
        let result = self.blocker.finish();
        drop(self.led.take());
        result
    }
}
impl<L: ScopedLed> Drop for Physical<L> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Concrete scoped transport; production callers must additionally own the
/// matching Guard and supply the current authorized profile to Coordinator.
impl ScopedLed for unsynapsed_engine::catalog::gaming::HybridLed {
    fn check(&self, scope: &Scope) -> Result<()> {
        Self::check(self, scope)
    }
    fn read(&mut self) -> Result<bool> {
        Self::read(self)
    }
}

/// Assemble a coordinator from an already owned Guard. No PID-only
/// acquisition, automatic activation, or descriptor discovery is performed.
/// Native Fn+F10 remains firmware-owned; no HID listener is required.
fn assemble(
    scope: Scope,
    guard: unsynapsed_engine::input_mode::Guard,
    tab: bool,
    close: bool,
    authorized: bool,
    uncertain: &mut bool,
) -> Result<ActiveCoordinator> {
    use unsynapsed_engine::catalog::gaming::{
        HybridLed,
        hybrid::session::{GuardLease, Session},
    };
    fn released() -> Result<()> {
        Ok(())
    }
    let lease = GuardLease::new(guard, released as fn() -> Result<()>);
    let mut session = match Session::adopt(scope.clone(), lease, authorized) {
        Ok(session) => session,
        Err(error) => {
            // Adoption has already attempted cleanup. Preserve whether
            // restoration actually failed, not a clean validation rejection.
            *uncertain = unsynapsed_engine::input_mode::restoration_uncertain(&error);
            return Err(error);
        }
    };
    let physical = (|| -> Result<_> {
        let led = HybridLed::open(scope.clone())?;
        session.check(&scope, authorized)?;
        let physical = Physical::open(scope.clone(), led, tab, close, authorized)?;
        session.check(&scope, authorized)?;
        Ok(physical)
    })();
    match physical {
        Ok(physical) => Ok(super::Coordinator::new(session, physical, scope)),
        Err(error) => match session.finish() {
            Ok(()) => Err(error),
            Err(cleanup) => {
                *uncertain = true;
                Err(anyhow::anyhow!(
                    "{error:#}; Advanced Shortcut Control cleanup: {cleanup:#}"
                ))
            }
        },
    }
}

/// Concrete owner for the background runtime. Call from outside the hardware
/// worker because scoped Host commands wait for that worker's acknowledgement.
type ActiveCoordinator = super::Coordinator<
    unsynapsed_engine::catalog::gaming::hybrid::session::GuardLease<fn() -> Result<()>>,
    Physical<unsynapsed_engine::catalog::gaming::HybridLed>,
>;

// Split device workspaces have different Owner instances, but the Windows
// shortcut hook is global. Reserve the process-wide Hybrid owner BEFORE
// entering driver mode. Release only after ordered coordinator cleanup.
static HYBRID_OWNER: AtomicBool = AtomicBool::new(false);

// A normal software hook takes the same permit as Hybrid, which reserves
// it before device mode changes. A quarantined Hybrid also excludes it.
pub(crate) struct OwnerPermit(&'static AtomicBool);
impl OwnerPermit {
    pub(crate) fn normal() -> Result<Self> {
        Self::acquire(&HYBRID_OWNER)
    }

    fn available() -> bool {
        !HYBRID_OWNER.load(Ordering::Acquire)
    }

    fn acquire(owner: &'static AtomicBool) -> Result<Self> {
        ensure!(
            owner
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok(),
            "Another device operation is in progress. Try again after it finishes."
        );
        Ok(Self(owner))
    }
}
impl Drop for OwnerPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

// Keep the exact recovery identity when an editor is removed. Never
// leak the permit or let an unrelated workspace recover that device.
type Orphan = Mutex<Option<(unsynapsed_engine::catalog::units::Unit, OwnerPermit)>>;
static ORPHAN: Orphan = Mutex::new(None);

#[derive(Default)]
pub struct Owner {
    active: Option<(Scope, bool, bool, ActiveCoordinator)>,
    permit: Option<OwnerPermit>,
    restoration_uncertain: bool,
    unresolved_unit: Option<unsynapsed_engine::catalog::units::Unit>,
}

impl Owner {
    /// An idle workspace should wait quietly for the shared hook.
    pub fn available(&self) -> bool {
        self.permit.is_some() || OwnerPermit::available()
    }

    /// Recover an orphan only on an inventory-confirmed exact arrival or
    /// a new arrival of the same physical identity. A different keyboard
    /// (even with the same PID) proves nothing about the old device.
    pub fn recover_orphan(&mut self, unit: unsynapsed_engine::catalog::units::Unit) -> bool {
        self.recover_orphan_from(&ORPHAN, unit)
    }

    fn recover_orphan_from(
        &mut self,
        orphan: &Orphan,
        unit: unsynapsed_engine::catalog::units::Unit,
    ) -> bool {
        if self.permit.is_some() {
            return false;
        }
        let mut orphan = orphan.lock().unwrap_or_else(|e| e.into_inner());
        let Some((old, _)) = orphan.as_ref() else {
            return false;
        };
        if old.persistent() != unit.persistent() {
            return false;
        }
        let (old, permit) = orphan.take().unwrap();
        if old == unit {
            self.permit = Some(permit);
            self.unresolved_unit = Some(unit);
            self.restoration_uncertain = true;
            true
        } else {
            // Replacement is not permission to write to it; it only
            // retires the old arrival's quarantine.
            drop(permit);
            false
        }
    }

    pub fn restoration_uncertain(&self) -> bool {
        self.restoration_uncertain
    }

    /// Release a quarantined permit only after the worker confirms native
    /// mode for this exact arrival, or inventory confirms its removal.
    pub fn resolve_restoration(&mut self, unit: unsynapsed_engine::catalog::units::Unit) {
        if self.unresolved_unit == Some(unit) {
            self.unresolved_unit = None;
            self.restoration_uncertain = false;
            drop(self.permit.take());
        }
    }

    fn retain_or_release(&mut self, unit: unsynapsed_engine::catalog::units::Unit) {
        if self.restoration_uncertain {
            self.unresolved_unit = Some(unit);
        } else {
            drop(self.permit.take());
        }
    }

    pub fn unresolved_unit(&self) -> Option<unsynapsed_engine::catalog::units::Unit> {
        self.unresolved_unit
    }

    pub fn active_unit(&self) -> Option<unsynapsed_engine::catalog::units::Unit> {
        self.active.as_ref().map(|(scope, _, _, _)| scope.unit)
    }

    /// None: no running scoped software hook. Some(None): no chord yet.
    /// The sample is tied to this arrival and profile and dies with its hook.
    pub fn debug_shortcut(
        &self,
        unit: unsynapsed_engine::catalog::units::Unit,
        profile: &str,
    ) -> Option<Option<(&'static str, bool)>> {
        let (scope, _, _, coordinator) = self.active.as_ref()?;
        if scope.unit != unit || scope.profile != profile {
            return None;
        }
        coordinator.backend.blocker.debug_shortcut()
    }

    pub fn owns_scope(&self, scope: &Scope) -> bool {
        self.active
            .as_ref()
            .is_some_and(|(current, _, _, _)| current == scope)
    }

    /// Reconcile a caller-verified active profile and physical arrival.
    /// None means disabled, disconnected, suspended or otherwise unauthorized.
    pub fn reconcile(
        &mut self,
        host: &unsynapsed_engine::input_mode::Host,
        desired: Option<(Scope, bool, bool)>,
    ) -> Result<bool> {
        ensure!(
            self.unresolved_unit.is_none(),
            "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
        );
        self.restoration_uncertain = false;
        let Some((scope, tab, close)) = desired else {
            return self.finish().map(|_| false);
        };
        if !unsynapsed_engine::catalog::gaming::hybrid::test_connection(scope.unit.pid)
            || scope.unit.bluetooth
            || scope.profile.is_empty()
        {
            self.finish()?;
            anyhow::bail!("Advanced Shortcut Control input not authorized");
        }
        if !self.owns_scope(&scope) {
            self.finish()?;
            self.permit = Some(OwnerPermit::acquire(&HYBRID_OWNER)?);
            let guard = match host.enter_scoped(
                scope.unit,
                unsynapsed_engine::input_mode::Mode::Hybrid { slot: scope.slot },
            ) {
                Ok(guard) => guard,
                Err(error) => {
                    self.restoration_uncertain =
                        unsynapsed_engine::input_mode::restoration_uncertain(&error);
                    self.retain_or_release(scope.unit);
                    return Err(error);
                }
            };
            let coordinator = match assemble(
                scope.clone(),
                guard,
                tab,
                close,
                true,
                &mut self.restoration_uncertain,
            ) {
                Ok(coordinator) => coordinator,
                Err(error) => {
                    self.retain_or_release(scope.unit);
                    return Err(error);
                }
            };
            self.active = Some((scope.clone(), tab, close, coordinator));
        }
        let result = {
            let (_, old_tab, old_close, coordinator) = self.active.as_mut().unwrap();
            let result = if *old_tab == tab && *old_close == close {
                coordinator.poll(&scope, true)
            } else {
                coordinator.poll_with(&scope, true, |physical| {
                    physical.update_shortcuts(tab, close)
                })
            };
            self.restoration_uncertain = coordinator.cleanup_failed;
            if matches!(&result, Ok(true)) {
                *old_tab = tab;
                *old_close = close;
            }
            result
        };
        if !matches!(&result, Ok(true)) {
            // Coordinator has already attempted ordered cleanup on OFF/error.
            drop(self.active.take());
            self.retain_or_release(scope.unit);
        }
        result
    }

    pub fn finish(&mut self) -> Result<()> {
        if let Some((scope, _, _, mut coordinator)) = self.active.take() {
            let result = coordinator.finish();
            self.restoration_uncertain = coordinator.cleanup_failed || result.is_err();
            drop(coordinator);
            self.retain_or_release(scope.unit);
            if self.restoration_uncertain && result.is_ok() {
                anyhow::bail!(
                    "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
                );
            }
            result
        } else if self.unresolved_unit.is_some() {
            anyhow::bail!(
                "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
            )
        } else {
            drop(self.permit.take());
            Ok(())
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.finish();
        // A disappearing workspace is not proof of device removal. Keep
        // its quarantine recoverable by the original physical identity.
        if let Some(unit) = self.unresolved_unit
            && let Some(permit) = self.permit.take()
        {
            let mut orphan = ORPHAN.lock().unwrap_or_else(|e| e.into_inner());
            // The process-wide permit ensures only one orphan can exist.
            debug_assert!(orphan.is_none());
            *orphan = Some((unit, permit));
        }
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[test]
    fn uncertain_cleanup_keeps_permit_until_exact_arrival_is_resolved() -> Result<()> {
        use unsynapsed_engine::catalog::units::Unit;
        static EXCLUSIVE: AtomicBool = AtomicBool::new(false);
        let unit = Unit::new(0x02b3, b"keyboard", 1);
        let replacement = Unit::new(0x02b3, b"keyboard", 2);
        let mut owner = Owner::default();
        owner.permit = Some(OwnerPermit::acquire(&EXCLUSIVE)?);
        owner.restoration_uncertain = true;
        owner.retain_or_release(unit);
        assert!(owner.finish().is_err());
        owner.resolve_restoration(replacement);
        assert!(OwnerPermit::acquire(&EXCLUSIVE).is_err());
        owner.resolve_restoration(unit);
        assert!(!owner.restoration_uncertain());
        assert!(OwnerPermit::acquire(&EXCLUSIVE).is_ok());
        Ok(())
    }

    #[test]
    fn orphan_recovery_requires_exact_unit_or_same_physical_replacement() -> Result<()> {
        use unsynapsed_engine::catalog::units::Unit;
        static EXCLUSIVE: AtomicBool = AtomicBool::new(false);
        let unit = Unit::new(0x02b3, b"original", 1);
        let other = Unit::new(0x02b3, b"other", 1);
        let replacement = Unit::new(0x02b3, b"original", 2);
        let orphan = Mutex::new(Some((unit, OwnerPermit::acquire(&EXCLUSIVE)?)));
        let mut owner = Owner::default();
        assert!(!owner.recover_orphan_from(&orphan, other));
        assert!(EXCLUSIVE.load(Ordering::Acquire));
        assert!(owner.recover_orphan_from(&orphan, unit));
        assert_eq!(owner.unresolved_unit(), Some(unit));
        assert!(owner.restoration_uncertain());
        owner.resolve_restoration(unit);
        assert!(!EXCLUSIVE.load(Ordering::Acquire));

        *orphan.lock().unwrap() = Some((unit, OwnerPermit::acquire(&EXCLUSIVE)?));
        assert!(!owner.recover_orphan_from(&orphan, replacement));
        assert!(orphan.lock().unwrap().is_none());
        assert!(!EXCLUSIVE.load(Ordering::Acquire));
        assert!(!owner.restoration_uncertain());
        Ok(())
    }

    #[test]
    fn hybrid_only_one_owner_can_reserve_the_global_hook() -> Result<()> {
        static EXCLUSIVE: AtomicBool = AtomicBool::new(false);
        let first = OwnerPermit::acquire(&EXCLUSIVE)?;
        assert!(OwnerPermit::acquire(&EXCLUSIVE).is_err());
        drop(first);
        let next = OwnerPermit::acquire(&EXCLUSIVE)?;
        assert!(OwnerPermit::acquire(&EXCLUSIVE).is_err());
        drop(next);
        assert!(!EXCLUSIVE.load(Ordering::Acquire));
        Ok(())
    }
}
