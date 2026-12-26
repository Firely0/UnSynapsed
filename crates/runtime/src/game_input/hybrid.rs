//! Hybrid coordinator follows native Gaming Mode readback.
use anyhow::{Result, ensure};
use unsynapsed_engine::catalog::gaming::hybrid::session::{Lease, Scope, Session};

/// Adapter owned by the background coordinator, not the hardware worker.
/// Implementations must verify LED readback and release hooks on close.
pub trait Backend {
    fn led(&mut self) -> Result<bool>;
    fn blocker(&mut self, enabled: bool) -> Result<()>;
    fn close(&mut self) -> Result<()>;
}

// The Windows adapter binds the LED transport to the same verified
// physical lease. Activation is resolved by the scoped UI owner.
#[cfg(windows)]
pub mod physical;

pub struct Coordinator<L: Lease, B: Backend> {
    session: Session<L>,
    backend: B,
    closed: bool,
    cleanup_failed: bool,
    scope: Scope,
}

impl<L: Lease, B: Backend> Coordinator<L, B> {
    pub fn new(session: Session<L>, backend: B, scope: Scope) -> Self {
        Self {
            session,
            backend,
            closed: false,
            cleanup_failed: false,
            scope,
        }
    }

    // True means the original lease is still active; false means LED OFF
    // has been observed and both hook and driver-mode lease are closed.
    pub fn poll(&mut self, scope: &Scope, authorized: bool) -> Result<bool> {
        self.poll_with(scope, authorized, |_| Ok(()))
    }

    pub(super) fn poll_with(
        &mut self,
        scope: &Scope,
        authorized: bool,
        update: impl FnOnce(&mut B) -> Result<()>,
    ) -> Result<bool> {
        ensure!(!self.closed, "Advanced Shortcut Control coordinator closed");
        // Scope transitions close the backend before restoring the lease.
        // Lease implementations must also release input on validation failure.
        let result = (|| {
            ensure!(
                authorized && scope == &self.scope,
                "Advanced Shortcut Control scope changed"
            );
            self.session.check(scope, authorized)?;
            if !self.backend.led()? {
                self.finish()?;
                return Ok(false);
            }
            // The worker may have detected a disconnect or lost mode
            // while the independent LED read was in flight.
            self.session.check(scope, authorized)?;
            update(&mut self.backend)?;
            self.backend.blocker(true)?;
            Ok(true)
        })();
        match result {
            Ok(active) => Ok(active),
            Err(error) => match self.finish() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(anyhow::anyhow!(
                    "{error:#}; Advanced Shortcut Control cleanup: {cleanup:#}"
                )),
            },
        }
    }

    pub fn finish(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let input = self.backend.close();
        let restore = self.session.finish();
        self.cleanup_failed = input.is_err() || restore.is_err();
        match (input, restore) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(e), Ok(())) | (Ok(()), Err(e)) => Err(e),
            (Err(a), Err(b)) => Err(anyhow::anyhow!(
                "Advanced Shortcut Control input: {a:#}; restore: {b:#}"
            )),
        }
    }
}
impl<L: Lease, B: Backend> Drop for Coordinator<L, B> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use unsynapsed_engine::catalog::units::Unit;
    type Log = Rc<RefCell<Vec<&'static str>>>;
    struct TestLease(Log, Rc<RefCell<bool>>);
    impl Lease for TestLease {
        fn check(&self, _: &Scope) -> Result<()> {
            ensure!(!*self.1.borrow(), "lease lost");
            Ok(())
        }
        fn release_input(&mut self) -> Result<()> {
            self.0.borrow_mut().push("release");
            Ok(())
        }
        fn restore_owned(&mut self) -> Result<()> {
            self.0.borrow_mut().push("restore");
            Ok(())
        }
    }
    struct TestBackend {
        log: Log,
        led: bool,
        fail_read: bool,
        lose_on_read: Option<Rc<RefCell<bool>>>,
    }
    impl Backend for TestBackend {
        fn led(&mut self) -> Result<bool> {
            ensure!(!self.fail_read, "LED read failed");
            if let Some(lost) = &self.lose_on_read {
                *lost.borrow_mut() = true;
            }
            Ok(self.led)
        }
        fn blocker(&mut self, enabled: bool) -> Result<()> {
            self.log
                .borrow_mut()
                .push(if enabled { "on" } else { "off" });
            Ok(())
        }
        fn close(&mut self) -> Result<()> {
            self.log.borrow_mut().push("close");
            Ok(())
        }
    }
    fn fixture(fail_read: bool) -> (Coordinator<TestLease, TestBackend>, Scope, Log) {
        let scope = Scope {
            unit: Unit::new(0x02b3, b"fixture", 1),
            profile: "test".into(),
            slot: Some(1),
        };
        let log = Log::default();
        let session = Session::adopt(
            scope.clone(),
            TestLease(log.clone(), Rc::new(RefCell::new(false))),
            true,
        )
        .unwrap();
        let backend = TestBackend {
            log: log.clone(),
            led: true,
            fail_read,
            lose_on_read: None,
        };
        (
            Coordinator::new(session, backend, scope.clone()),
            scope,
            log,
        )
    }
    #[test]
    fn cleanup_failure_survives_repeated_close() {
        struct FailingLease;
        impl Lease for FailingLease {
            fn check(&self, _: &Scope) -> Result<()> {
                Ok(())
            }
            fn release_input(&mut self) -> Result<()> {
                Ok(())
            }
            fn restore_owned(&mut self) -> Result<()> {
                anyhow::bail!("restore failed")
            }
        }
        let (_, scope, log) = fixture(false);
        let session = Session::adopt(scope.clone(), FailingLease, true).unwrap();
        let backend = TestBackend {
            log,
            led: false,
            fail_read: false,
            lose_on_read: None,
        };
        let mut c = Coordinator::new(session, backend, scope.clone());
        assert!(c.poll(&scope, true).is_err());
        assert!(c.cleanup_failed);
        assert!(c.finish().is_ok());
        assert!(c.cleanup_failed);
    }

    #[test]
    fn native_state_then_profile_change_closes_once() {
        let (mut c, mut scope, log) = fixture(false);
        c.poll(&scope, true).unwrap();
        scope.profile = "other".into();
        assert!(c.poll(&scope, true).is_err());
        drop(c);
        assert_eq!(&*log.borrow(), &["on", "close", "release", "restore"]);
    }
    #[test]
    fn verified_led_off_closes_guard_without_waiting_for_another_read() {
        let (mut c, scope, log) = fixture(false);
        assert!(c.poll(&scope, true).unwrap());
        c.backend.led = false;
        assert!(!c.poll(&scope, true).unwrap());
        assert!(c.poll(&scope, true).is_err());
        assert_eq!(&*log.borrow(), &["on", "close", "release", "restore"]);
    }

    #[test]
    fn shortcut_edits_do_not_restore_the_device_mode() {
        let (mut c, scope, log) = fixture(false);
        assert!(c.poll(&scope, true).unwrap());
        assert!(
            c.poll_with(&scope, true, |backend| {
                backend.log.borrow_mut().push("edit");
                Ok(())
            })
            .unwrap()
        );
        assert_eq!(&*log.borrow(), &["on", "edit", "on"]);
        c.finish().unwrap();
        assert_eq!(
            &*log.borrow(),
            &["on", "edit", "on", "close", "release", "restore"]
        );
    }

    #[test]
    fn failed_read_never_enables_blocker() {
        let (mut c, scope, log) = fixture(true);
        assert!(c.poll(&scope, true).is_err());
        assert_eq!(&*log.borrow(), &["close", "release", "restore"]);
    }
    #[test]
    fn changed_slot_closes_existing_controller_before_restore() {
        let (mut coordinator, mut scope, log) = fixture(false);
        assert!(coordinator.poll(&scope, true).unwrap());
        scope.slot = Some(2);
        assert!(coordinator.poll(&scope, true).is_err());
        assert_eq!(&*log.borrow(), &["on", "close", "release", "restore"]);
    }

    #[test]
    fn lease_loss_closes_backend_before_restore() {
        let scope = Scope {
            unit: Unit::new(0x02b3, b"fixture", 1),
            profile: "test".into(),
            slot: Some(1),
        };
        for during_read in [true, false] {
            let log = Log::default();
            let lost = Rc::new(RefCell::new(false));
            let session =
                Session::adopt(scope.clone(), TestLease(log.clone(), lost.clone()), true).unwrap();
            let backend = TestBackend {
                log: log.clone(),
                led: true,
                fail_read: false,
                lose_on_read: during_read.then(|| lost.clone()),
            };
            let mut c = Coordinator::new(session, backend, scope.clone());
            *lost.borrow_mut() = !during_read;
            assert!(c.poll(&scope, true).is_err());
            assert_eq!(&*log.borrow(), &["close", "release", "restore"]);
        }
    }
}
