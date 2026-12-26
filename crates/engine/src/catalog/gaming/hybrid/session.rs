//! Ownership and shutdown coordinator for a worker-owned lease.
//! Scoped Guard adapter; no production activation here.
use crate::catalog::units::Unit;
use anyhow::{Result, ensure};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub unit: Unit,
    pub profile: String,
    // None is only valid for a single-slot interface. Multi-slot devices
    // carry the slot observed by the current editor, never a new baseline.
    pub slot: Option<u8>,
}

/// Implement only for a lease bound to the original physical arrival.
/// Restoration must check ownership and read back the original state.
pub trait Lease {
    fn check(&self, scope: &Scope) -> Result<()>;
    fn release_input(&mut self) -> Result<()>;
    fn restore_owned(&mut self) -> Result<()>;
}

/// Bridges an already acquired scoped Guard to the Hybrid session. The
/// caller owns input shutdown and must not invoke this on the hardware worker.
/// No acquisition or production activation is performed by this adapter.
pub struct GuardLease<F: FnOnce() -> Result<()>> {
    guard: Option<crate::input_mode::Guard>,
    release: Option<F>,
}

impl<F: FnOnce() -> Result<()>> GuardLease<F> {
    pub fn new(guard: crate::input_mode::Guard, release: F) -> Self {
        Self {
            guard: Some(guard),
            release: Some(release),
        }
    }
}

impl<F: FnOnce() -> Result<()>> Lease for GuardLease<F> {
    fn check(&self, scope: &Scope) -> Result<()> {
        ensure!(
            super::test_connection(scope.unit.pid) && !scope.unit.bluetooth,
            "Unvalidated Advanced Shortcut Control interface"
        );
        self.guard
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Advanced Shortcut Control guard closed"))?
            .check_unit(scope.unit)
    }

    fn release_input(&mut self) -> Result<()> {
        self.release.take().map_or(Ok(()), |release| release())
    }

    fn restore_owned(&mut self) -> Result<()> {
        // Also enforce ordering when called directly, outside Session.
        let input = self.release_input();
        let restore = self.guard.take().map_or(Ok(()), |mut guard| guard.finish());
        match (input, restore) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(e), Ok(())) | (Ok(()), Err(e)) => Err(e),
            (Err(input), Err(restore)) => Err(anyhow::anyhow!(
                "Advanced Shortcut Control input release: {input:#}; restoration: {restore:#}"
            )),
        }
    }
}

impl<F: FnOnce() -> Result<()>> Drop for GuardLease<F> {
    fn drop(&mut self) {
        let _ = self.restore_owned();
    }
}

/// The lease is already acquired by the caller; this does not grant access.
pub struct Session<L: Lease> {
    scope: Scope,
    lease: Option<L>,
}

impl<L: Lease> Session<L> {
    pub fn adopt(scope: Scope, lease: L, opted_in: bool) -> Result<Self> {
        let mut session = Self {
            scope,
            lease: Some(lease),
        };
        let validation = (|| {
            ensure!(
                opted_in && !session.scope.unit.bluetooth && !session.scope.profile.is_empty(),
                "Advanced Shortcut Control session not authorized"
            );
            session.lease.as_ref().unwrap().check(&session.scope)
        })();
        if let Err(error) = validation {
            return match session.finish() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(crate::input_mode::uncertain_restoration(format!(
                    "{error:#}; Advanced Shortcut Control cleanup: {cleanup:#}"
                ))),
            };
        }
        Ok(session)
    }

    /// Non-destructive validation for owners that must close input before restoring.
    pub fn check(&self, current: &Scope, opted_in: bool) -> Result<()> {
        ensure!(
            opted_in && current == &self.scope,
            "Advanced Shortcut Control scope changed"
        );
        self.lease
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Advanced Shortcut Control session closed"))?
            .check(current)
    }

    pub fn validate(&mut self, current: &Scope, opted_in: bool) -> Result<()> {
        let result = (|| {
            ensure!(
                opted_in && current == &self.scope,
                "Advanced Shortcut Control scope changed"
            );
            self.lease
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Advanced Shortcut Control session closed"))?
                .check(current)
        })();
        if let Err(error) = result {
            return match self.finish() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(anyhow::anyhow!(
                    "{error:#}; Advanced Shortcut Control cleanup: {cleanup:#}"
                )),
            };
        }
        Ok(())
    }

    /// Always attempt both cleanup operations, even if input release fails.
    /// The lease implementation must never restore through a replacement link.
    pub fn finish(&mut self) -> Result<()> {
        let Some(mut lease) = self.lease.take() else {
            return Ok(());
        };
        let input = lease.release_input();
        let restore = lease.restore_owned();
        match (input, restore) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(input), Err(restore)) => Err(anyhow::anyhow!(
                "Advanced Shortcut Control input release: {input:#}; restoration: {restore:#}"
            )),
        }
    }
}

impl<L: Lease> Drop for Session<L> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    struct Mock {
        calls: Rc<RefCell<Vec<&'static str>>>,
        fail: bool,
    }
    impl Lease for Mock {
        fn check(&self, _: &Scope) -> Result<()> {
            Ok(())
        }
        fn release_input(&mut self) -> Result<()> {
            self.calls.borrow_mut().push("release");
            ensure!(!self.fail, "release failed");
            Ok(())
        }
        fn restore_owned(&mut self) -> Result<()> {
            self.calls.borrow_mut().push("restore");
            Ok(())
        }
    }
    fn scope(arrival: u64) -> Scope {
        Scope {
            unit: Unit::new(0x02b3, b"fixture", arrival),
            profile: "test".into(),
            slot: Some(1),
        }
    }
    #[test]
    fn replacement_closes_once() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut session = Session::adopt(
            scope(1),
            Mock {
                calls: calls.clone(),
                fail: false,
            },
            true,
        )
        .unwrap();
        assert!(session.validate(&scope(2), true).is_err());
        assert!(session.validate(&scope(1), true).is_err());
        drop(session);
        assert_eq!(&*calls.borrow(), &["release", "restore"]);
    }
    #[test]
    fn release_failure_still_restores() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut session = Session::adopt(
            scope(1),
            Mock {
                calls: calls.clone(),
                fail: true,
            },
            true,
        )
        .unwrap();
        assert!(session.finish().is_err());
        assert_eq!(&*calls.borrow(), &["release", "restore"]);
    }
    #[test]
    fn rejected_adoption_cleans_up() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        assert!(
            Session::adopt(
                scope(1),
                Mock {
                    calls: calls.clone(),
                    fail: false
                },
                false
            )
            .is_err()
        );
        assert_eq!(&*calls.borrow(), &["release", "restore"]);
    }
}
