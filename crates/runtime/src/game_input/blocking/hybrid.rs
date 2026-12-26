//! Scoped Hybrid software shortcut blocker. It does not own device mode.
//! A saved preference alone never authorizes shortcut suppression.
use super::{Keys, Session};
use anyhow::{Result, ensure};

/// Scope is supplied by the verified physical owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub pid: u16,
    pub profile: String,
    pub collection: String,
    pub generation: u64,
}

pub fn keys(tab: bool, close: bool) -> Keys {
    Keys {
        meta: false,
        tab,
        close,
        ..Keys::default()
    }
}

/// Owns only the shortcut blocker, not the device-mode lease.
/// The physical owner verifies the lease and LED before enabling it.
pub struct HybridBlocker {
    scope: Scope,
    session: Option<Session>,
}

impl HybridBlocker {
    pub fn prepare(scope: Scope, tab: bool, close: bool, in_game: bool) -> Result<Self> {
        ensure!(cfg!(windows), "Advanced Shortcut Control requires Windows");
        ensure!(
            !scope.collection.is_empty() && !scope.profile.is_empty(),
            "Missing Advanced Shortcut Control scope"
        );
        let selected = keys(tab, close);
        let session = if selected == Keys::default() {
            None
        } else {
            let session = Session::arm(scope.pid, scope.profile.clone(), selected, in_game)?;
            #[cfg(windows)]
            let session = {
                let mut session = session;
                session.enable_hybrid_backend();
                session
            };
            Some(session)
        };
        Ok(Self { scope, session })
    }

    /// A mismatch or lost authorization closes the software input session.
    /// The physical owner independently checks its lease and LED readback.
    pub fn poll(
        &mut self,
        scope: &Scope,
        authorized: bool,
        lease_valid: bool,
        led: Option<bool>,
        game: bool,
    ) -> Result<()> {
        if &self.scope != scope || !authorized || !lease_valid || led.is_none() {
            return self.finish();
        }
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
        if led != Some(true) {
            return session.stop_hook();
        }
        if let Err(error) = session.poll(game) {
            return match self.finish() {
                Ok(()) => Err(error),
                Err(cleanup) => Err(anyhow::anyhow!(
                    "{error:#}; Advanced Shortcut Control cleanup: {cleanup:#}"
                )),
            };
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(crate) fn update_shortcuts(&mut self, scope: &Scope, tab: bool, close: bool) -> Result<()> {
        ensure!(
            &self.scope == scope,
            "Advanced Shortcut Control scope changed"
        );
        let selected = keys(tab, close);
        if selected == Keys::default() {
            // No software shortcut is selected; do not keep a hook alive.
            self.finish()?;
        } else if let Some(session) = self.session.as_mut() {
            session.update_hybrid_keys(selected)?;
        } else {
            // Only the zero-to-nonzero transition prepares a new hook.
            self.session = Self::prepare(scope.clone(), tab, close, false)?.session;
        }
        Ok(())
    }

    pub fn active(&self) -> bool {
        self.session.as_ref().is_some_and(Session::active)
    }

    #[cfg(windows)]
    pub(crate) fn debug_shortcut(&self) -> Option<Option<(&'static str, bool)>> {
        self.session.as_ref().and_then(Session::debug_shortcut)
    }

    pub fn finish(&mut self) -> Result<()> {
        if let Some(mut session) = self.session.take() {
            session.stop_hook()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hybrid_shortcuts_are_selected() {
        for tab in [false, true] {
            for close in [false, true] {
                assert_eq!(
                    keys(tab, close),
                    Keys {
                        meta: false,
                        tab,
                        close,
                        ..Keys::default()
                    }
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn update_preserves_session_and_does_not_arm_a_hook() {
        let scope = Scope {
            pid: 721,
            profile: "Test".into(),
            collection: "fixture".into(),
            generation: 1,
        };
        let mut blocker = HybridBlocker::prepare(scope.clone(), true, false, false).unwrap();
        blocker.update_shortcuts(&scope, false, true).unwrap();
        assert_eq!(blocker.session.as_ref().unwrap().keys, keys(false, true));
        assert!(!blocker.active());
        blocker.update_shortcuts(&scope, false, false).unwrap();
        assert!(blocker.session.is_none());
        blocker.update_shortcuts(&scope, true, true).unwrap();
        assert_eq!(blocker.session.as_ref().unwrap().keys, keys(true, true));
        assert!(!blocker.active());
    }

    #[test]
    fn scope_mismatch_closes_without_starting_hook() {
        let scope = Scope {
            pid: 721,
            profile: "Test".into(),
            collection: "fixture".into(),
            generation: 1,
        };
        let session =
            Session::arm(scope.pid, scope.profile.clone(), keys(true, false), false).unwrap();
        let mut blocker = HybridBlocker {
            scope: scope.clone(),
            session: Some(session),
        };
        let mut changed = scope.clone();
        changed.generation += 1;
        blocker
            .poll(&changed, true, true, Some(true), true)
            .unwrap();
        assert!(blocker.session.is_none());
        blocker.poll(&scope, true, true, Some(true), true).unwrap();
        assert!(!blocker.active());
    }
}
