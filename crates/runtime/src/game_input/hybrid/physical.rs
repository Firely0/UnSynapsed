//! Concrete Windows Hybrid input adapter for explicitly opted-in, scoped sessions.
use super::Backend;
use crate::game_input::blocking::hybrid::{HybridBlocker, Scope as BlockScope};
use crate::game_input::{blocking, claims::Claim, windows::on_user_desktop};
use anyhow::{Context, Result, ensure};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use unsynapsed_engine::catalog::gaming::hybrid::session::Scope;
use unsynapsed_engine::model::Slot;

mod handoff;
mod runner;
pub use handoff::AfterHybrid;

/// Live authorization from a local Start gesture or a separately reviewed,
/// computer-local startup grant revalidated by the caller. The live indicator
/// must have been sampled after this authorization.
#[derive(Clone, Debug)]
pub struct Approval {
    scope: Scope,
    identity: Slot,
    keys: blocking::Keys,
    armed_at: std::time::Instant,
    power_generation: u64,
}

impl Approval {
    pub fn arm(
        scope: Scope,
        identity: Slot,
        tab: bool,
        close: bool,
        power_generation: u64,
    ) -> Result<Self> {
        let unit = scope.unit;
        ensure!(
            unsynapsed_engine::catalog::gaming::hybrid::test_connection(unit.pid)
                && !unit.bluetooth
                && unit != unit.persistent()
                && !scope.profile.is_empty()
                && scope.slot == Some(identity.id)
                && identity.identifies_bank()
                && crate::catalog::onboard::spec(unit.pid)
                    .is_some_and(|spec| (1..=spec.slots).contains(&identity.id)),
            "Connect the device and read the active profile to start shortcut blocking."
        );
        Ok(Self {
            scope,
            identity,
            keys: blocking::hybrid::keys(tab, close),
            armed_at: std::time::Instant::now(),
            power_generation,
        })
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn keys(&self) -> blocking::Keys {
        self.keys
    }
    pub fn matches(
        &self,
        scope: &Scope,
        identity: Option<&Slot>,
        tab: bool,
        close: bool,
        power_generation: u64,
    ) -> bool {
        &self.scope == scope
            && identity == Some(&self.identity)
            && self.keys == blocking::hybrid::keys(tab, close)
            && self.power_generation == power_generation
    }
    pub fn indicator_on(&self, sample: Option<(std::time::Instant, bool)>) -> bool {
        sample.is_some_and(|(at, on)| on && at > self.armed_at)
    }
}

/// The owner must use the original scoped transport, never a PID-only reopen.
trait ScopedLed {
    fn check(&self, scope: &Scope) -> Result<()>;
    /// Read must validate the original physical scope before and after I/O.
    fn read(&mut self) -> Result<bool>;
}

struct Physical<L: ScopedLed> {
    blocker: HybridBlocker,
    block_scope: BlockScope,
    led: Option<L>,
    closed: bool,
    has_shortcuts: bool,
    live: Arc<AtomicBool>,
}
impl<L: ScopedLed> Physical<L> {
    /// Only for a validated wired or separately opted-in receiver arrival.
    fn open(scope: Scope, led: L, tab: bool, close: bool, live: Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            live.load(Ordering::Acquire)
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
        let blocker = HybridBlocker::prepare(block_scope.clone(), tab, close, false, live.clone())?;
        Ok(Self {
            blocker,
            block_scope,
            led: Some(led),
            closed: false,
            has_shortcuts: tab || close,
            live,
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
        ensure!(
            !self.closed && self.live.load(Ordering::Acquire),
            "Advanced Shortcut Control input closed"
        );
        ensure!(
            self.led.is_some(),
            "Advanced Shortcut Control LED transport closed"
        );
        Ok(())
    }
}
impl<L: ScopedLed> Backend for Physical<L> {
    fn led(&mut self) -> Result<bool> {
        self.check()?;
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
    approval: &Approval,
    guard: unsynapsed_engine::input_mode::Guard,
    live: Arc<AtomicBool>,
    uncertain: &mut bool,
) -> Result<ActiveCoordinator> {
    let scope = approval.scope.clone();
    let authorized = live.load(Ordering::Acquire);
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
        let led = HybridLed::open(scope.clone(), approval.identity.clone())?;
        session.check(&scope, authorized)?;
        let physical = Physical::open(
            scope.clone(),
            led,
            approval.keys.tab,
            approval.keys.close,
            live,
        )?;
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

fn orphan(unit: crate::catalog::units::Unit, permit: OwnerPermit) {
    let mut orphan = ORPHAN.lock().unwrap_or_else(|e| e.into_inner());
    debug_assert!(orphan.is_none());
    *orphan = Some((unit, permit));
}

#[derive(Default)]
pub struct Owner {
    active: Option<runner::Task>,
    deferred: Option<AfterHybrid>,
    permit: Option<OwnerPermit>,
    restoration_uncertain: bool,
    unresolved_unit: Option<unsynapsed_engine::catalog::units::Unit>,
}

impl Owner {
    /// An idle workspace should wait quietly for the shared hook.
    pub fn available(&self) -> bool {
        self.active.is_some() || self.permit.is_some() || OwnerPermit::available()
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
        if self.permit.is_some() || self.active.is_some() {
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
        self.active.as_ref().map(|task| task.approval.scope.unit)
    }

    /// None: no running scoped software hook. Some(None): no chord yet.
    /// The sample is tied to this arrival and profile and dies with its hook.
    #[cfg(debug_assertions)]
    pub fn debug_shortcut(
        &self,
        unit: unsynapsed_engine::catalog::units::Unit,
        profile: &str,
    ) -> Option<Option<(&'static str, bool)>> {
        let task = self.active.as_ref()?;
        let scope = &task.approval.scope;
        if scope.unit != unit || scope.profile != profile {
            return None;
        }
        task.debug_shortcut()
    }

    pub fn owns_scope(&self, scope: &Scope) -> bool {
        self.active
            .as_ref()
            .is_some_and(|task| &task.approval.scope == scope)
    }

    pub fn running(&self) -> bool {
        self.active.as_ref().is_some_and(runner::Task::running)
    }
    pub fn stopping(&self) -> bool {
        self.active.as_ref().is_some_and(runner::Task::stopping)
    }
    pub fn after(&mut self) -> Option<AfterHybrid> {
        let task = self.active.as_ref().filter(|task| task.stopping())?;
        let after = task.after();
        self.deferred = Some(after.clone());
        Some(after)
    }
    /// Cleanup may have completed while the native request is still in
    /// the queue. Its original arrival remains revocable until dispatch.
    pub fn deferred_unit(&self) -> Option<crate::catalog::units::Unit> {
        self.deferred
            .as_ref()
            .filter(|after| after.ready() != Some(false))
            .map(|after| after.unit)
    }
    pub fn cancel_deferred(&mut self) {
        if let Some(after) = self.deferred.take() {
            after.cancel();
        }
    }
    fn collect(&mut self) -> Result<()> {
        let task = self
            .active
            .take()
            .context("Advanced Shortcut Control input closed")?;
        let unit = task.approval.scope.unit;
        let (result, mut cleanup) = match task.join() {
            Ok(done) => done,
            Err(error) => {
                self.recover_orphan(unit);
                return Err(error);
            }
        };
        self.permit = cleanup.permit.take();
        self.restoration_uncertain = cleanup.uncertain;
        self.retain_or_release(unit);
        result
    }
    /// Reconcile a caller-verified active profile and physical arrival.
    /// The UI never waits for USB, installation or release of driver mode.
    pub fn reconcile(
        &mut self,
        host: &unsynapsed_engine::input_mode::Host,
        desired: Option<&Approval>,
    ) -> Result<bool> {
        ensure!(
            self.unresolved_unit.is_none(),
            "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
        );
        let Some(approval) = desired else {
            return self.finish().map(|_| false);
        };
        if let Some(task) = &mut self.active {
            if task.finished() {
                self.collect()?;
                return Ok(false);
            }
            if task.approval.scope != approval.scope
                || task.approval.identity != approval.identity
                || task.approval.power_generation != approval.power_generation
            {
                task.stop();
                self.cancel_deferred();
                return Ok(false);
            }
            if let Err(error) = on_user_desktop(|| Ok(())) {
                task.stop();
                self.cancel_deferred();
                return Err(error);
            }
            task.heartbeat(approval.keys());
            return Ok(!task.stopping());
        }
        on_user_desktop(|| Ok(()))?;
        self.cancel_deferred();
        self.restoration_uncertain = false;
        self.active = Some(runner::Task::spawn(host.clone(), approval.clone())?);
        Ok(true)
    }

    /// True once cleanup is complete, false while the worker is finishing.
    pub fn finish(&mut self) -> Result<bool> {
        if let Some(task) = &mut self.active {
            task.stop();
            if !task.finished() {
                return Ok(false);
            }
            let result = self.collect();
            // An activation rejected after cancellation is a clean stop if
            // the original mode has been retained or verified restored.
            if self.restoration_uncertain {
                result?;
            }
        }
        ensure!(
            self.unresolved_unit.is_none(),
            "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
        );
        Ok(true)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.cancel_deferred();
        let _ = self.finish();
        // An unfinished worker owns its own cleanup token and claim. Do not
        // join it here while Window is still draining device commands.
        if let Some(unit) = self.unresolved_unit
            && let Some(permit) = self.permit.take()
        {
            orphan(unit, permit);
        }
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;
    use unsynapsed_engine::catalog::units::Unit;

    #[test]
    fn cleanup_completion_neither_dispatches_nor_hides_a_queued_write() {
        for pid in [0x02b3, 0x02b4] {
            for phase in ["stopping", "restored", "dispatched"] {
                let unit = Unit::new(pid, b"original", 1);
                let after = AfterHybrid::new(unit, 5);
                assert!(after.claim());
                assert!(!after.claim());
                let mut owner = Owner::default();
                assert!(owner.deferred.replace(after.clone()).is_none());
                assert!(owner.active_unit().is_none());
                assert_eq!(owner.deferred_unit(), Some(unit));
                if phase == "stopping" {
                    owner.cancel_deferred();
                }
                after.finish(true);
                if phase == "restored" {
                    assert_eq!(owner.deferred_unit(), Some(unit));
                    owner.cancel_deferred();
                }
                assert_eq!(after.dispatch(), phase == "dispatched");
                assert!(owner.deferred_unit().is_none());
                assert!(!after.dispatch());
            }
        }
    }

    #[test]
    fn a_replaceable_bank_needs_real_profile_metadata_before_approval() {
        for pid in [0x02b3, 0x02b4] {
            for (id, identity, allowed) in [
                (1, None, true),
                (2, None, false),
                (2, Some([0; 16]), false),
                (2, Some([0xff; 16]), false),
                (2, Some([0x2d; 16]), true),
            ] {
                let scope = Scope {
                    unit: Unit::new(pid, b"keyboard", 1),
                    slot: Some(id),
                    profile: "My keyboard".into(),
                };
                let slot = Slot {
                    id,
                    label: "My keyboard".into(),
                    identity,
                };
                assert_eq!(
                    Approval::arm(scope, slot, true, false, 1).is_ok(),
                    allowed,
                    "{pid:04x} slot {id}"
                );
            }
        }
    }

    #[test]
    fn only_a_new_gesture_for_the_same_arrival_slot_profile_and_mask_can_activate() -> Result<()> {
        let mut mode_commands = 0;
        for pid in [0x02b3, 0x02b4] {
            let unit = Unit::new(pid, b"keyboard", 1);
            let scope = Scope {
                unit,
                slot: Some(1),
                profile: "Local".into(),
            };
            let identity = Slot::named(1, "Player");
            let approval = Approval::arm(scope.clone(), identity.clone(), true, false, 7)?;
            assert!(approval.matches(&scope, Some(&identity), true, false, 7));
            assert!(!approval.matches(&scope, Some(&identity), true, false, 9));
            assert!(!approval.indicator_on(None));
            assert!(!approval.indicator_on(Some((approval.armed_at, true))));
            let later = approval.armed_at + std::time::Duration::from_millis(1);
            assert!(!approval.indicator_on(Some((later, false))));
            assert!(approval.indicator_on(Some((later, true))));
            assert!(!approval.matches(&scope, Some(&identity), false, true, 7));
            assert!(!approval.matches(&scope, None, true, false, 7));
            let mut changed = identity.clone();
            changed.identity = Some([1; 16]);
            assert!(!approval.matches(&scope, Some(&changed), true, false, 7));
            for other in [
                Scope {
                    unit: Unit::new(pid, b"keyboard", 2),
                    ..scope.clone()
                },
                Scope {
                    unit: Unit::new(pid, b"other", 1),
                    ..scope.clone()
                },
                Scope {
                    unit: Unit::new(0x02b5, b"keyboard", 1),
                    ..scope.clone()
                },
                Scope {
                    profile: "Copy".into(),
                    ..scope.clone()
                },
                Scope {
                    slot: Some(2),
                    ..scope.clone()
                },
            ] {
                assert!(!approval.matches(&other, Some(&identity), true, false, 7));
            }
            for other in [
                Scope {
                    unit: unit.persistent(),
                    ..scope.clone()
                },
                Scope {
                    unit: Unit::paired(pid, b"keyboard"),
                    ..scope.clone()
                },
                Scope {
                    profile: String::new(),
                    ..scope.clone()
                },
                Scope {
                    slot: Some(0),
                    ..scope.clone()
                },
                Scope {
                    slot: None,
                    ..scope.clone()
                },
                Scope {
                    slot: Some(6),
                    ..scope.clone()
                },
            ] {
                assert!(Approval::arm(other, identity.clone(), true, true, 7).is_err());
            }
            let mut owner = Owner::default();
            let host =
                unsynapsed_engine::input_mode::Host::new(|_| panic!("USB command in a test build"));
            assert!(!owner.reconcile(&host, None)?);
            if owner.reconcile(&host, Some(&approval)).is_ok() {
                mode_commands += 1;
            }
            assert!(owner.active_unit().is_none());
        }
        assert_eq!(mode_commands, 0);
        Ok(())
    }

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
