//! A failed or slow preference store must not delay Stop, logout or a lock.
//! A Tokio blocking task can keep its runtime alive after cancellation. Use
//! separate detached slots for the picker and the settings panel. Neither
//! can queue work behind stalled I/O or retain the screen-sharing runtime.
use anyhow::Result;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, oneshot};

const BUDGET: Duration = Duration::from_millis(250);
static PORTAL: Semaphore = Semaphore::const_new(1);
static SETTINGS: Semaphore = Semaphore::const_new(1);

// Even generations permit consulting the on-disk marker. Forget blocks
// every earlier checkout immediately, even if removal fails or times out.
// Only a successful explicit opt-in can clear that block.
struct Permission(AtomicUsize);
static PERMISSION: Permission = Permission(AtomicUsize::new(0));

impl Permission {
    fn revision(&self) -> usize {
        self.0.load(SeqCst)
    }

    fn forget(&self) -> usize {
        let revoke = |n: usize| n.wrapping_add(2) | 1;
        let old = self
            .0
            .fetch_update(SeqCst, SeqCst, |n| Some(revoke(n)))
            .unwrap();
        revoke(old)
    }

    fn confirm(&self, revision: usize) -> bool {
        self.0
            .compare_exchange(revision, revision & !1, SeqCst, SeqCst)
            .is_ok()
    }
}

pub(super) fn setting<T: Send + 'static>(
    change: Option<bool>,
    work: impl FnOnce(bool, &dyn Fn() -> bool) -> Result<T> + Send + 'static,
) -> Option<T> {
    settings(&SETTINGS, &PERMISSION, BUDGET, change, work)
}

fn settings<T: Send + 'static>(
    slot: &'static Semaphore,
    permission: &'static Permission,
    budget: Duration,
    change: Option<bool>,
    work: impl FnOnce(bool, &dyn Fn() -> bool) -> Result<T> + Send + 'static,
) -> Option<T> {
    let revision = if change == Some(false) {
        permission.forget()
    } else {
        permission.revision()
    };
    let permit = slot.try_acquire().ok()?;
    let (send, receive) = mpsc::sync_channel(1);
    let deadline = Instant::now() + budget;
    let current = move || Instant::now() < deadline && permission.revision() == revision;
    std::thread::Builder::new()
        .name("Ambient setting".into())
        .spawn(move || {
            if current() {
                let value = work(revision & 1 != 0, &current);
                drop(permit);
                let _ = send.send(value);
            }
        })
        .ok()?;
    let value = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()?
        .ok()?;
    (current() && (change != Some(true) || permission.confirm(revision))).then_some(value)
}

pub(super) async fn portal<T: Send + 'static>(
    work: impl FnOnce(&dyn Fn() -> bool) -> T + Send + 'static,
) -> Option<T> {
    // The token round-trip fixture syncs real files. On a busy builder a
    // slow sync can correctly discard that grant. The expiry tests below
    // use BUDGET directly and verify that late writes never take effect.
    let budget = if cfg!(test) {
        Duration::from_secs(5)
    } else {
        BUDGET
    };
    bounded(&PORTAL, &PERMISSION, budget, work).await
}

async fn bounded<T: Send + 'static>(
    slot: &'static Semaphore,
    permission: &'static Permission,
    budget: Duration,
    work: impl FnOnce(&dyn Fn() -> bool) -> T + Send + 'static,
) -> Option<T> {
    let revision = permission.revision();
    if revision & 1 != 0 {
        return None;
    }
    let permit = slot.try_acquire().ok()?;
    let (send, receive) = oneshot::channel();
    let deadline = Instant::now() + budget;
    std::thread::Builder::new()
        .name("Ambient preference".into())
        .spawn(move || {
            // A cancelled waiter closes the channel. Keep the permit until
            // the last filesystem call completes, even after a timeout.
            let current = || {
                !send.is_closed() && Instant::now() < deadline && permission.revision() == revision
            };
            if current() {
                let value = work(&current);
                drop(permit);
                if current() {
                    let _ = send.send(value);
                }
            }
        })
        .ok()?;
    tokio::time::timeout_at(deadline.into(), receive)
        .await
        .ok()?
        .ok()
        .filter(|_| Instant::now() < deadline && permission.revision() == revision)
}

#[cfg(test)]
mod tests {
    use super::super::{Choice, set_if};
    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    async fn released(slot: &'static Semaphore) -> Result<()> {
        drop(tokio::time::timeout(LIMIT, slot.acquire()).await??);
        Ok(())
    }

    #[test]
    fn stop_releases_the_current_thread_runtime_even_while_a_read_is_blocked() -> Result<()> {
        static SLOT: Semaphore = Semaphore::const_new(1);
        static POLICY: Permission = Permission(AtomicUsize::new(0));
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().to_owned();
        Choice::fixture(&path)?.accepted("original")?;
        let (started, entered) = oneshot::channel();
        let (resume, stalled) = mpsc::channel();
        let read = bounded(&SLOT, &POLICY, LIMIT, move |current| {
            let _ = started.send(());
            stalled.recv_timeout(LIMIT)?;
            Choice::take_if(&path, current)
        });
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
        };
        runtime()?.block_on(async {
            tokio::select! {
                biased;
                _ = entered => (),
                _ = read => panic!("storage stalled the Stop handler"),
            }
        });
        // Runtime teardown cannot wait on that detached filesystem call.
        assert_eq!(SLOT.available_permits(), 0);
        runtime()?.block_on(async {
            for _ in 0..20 {
                let attempted = bounded(&SLOT, &POLICY, LIMIT, |_| true).await;
                assert!(attempted.is_none());
            }
            resume.send(())?;
            released(&SLOT).await
        })?;
        assert_eq!(Choice::fixture(tmp.path())?.restore(), Some("original"));
        Ok(())
    }

    #[tokio::test]
    async fn expired_settings_and_grants_have_no_backlog_or_late_effect() -> Result<()> {
        static UI: Semaphore = Semaphore::const_new(1);
        static WORKER: Semaphore = Semaphore::const_new(1);
        static POLICY: Permission = Permission(AtomicUsize::new(0));
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().to_owned();
        let (resume, stalled) = mpsc::channel();
        let enabled = settings(&UI, &POLICY, BUDGET, Some(true), move |blocked, current| {
            stalled.recv_timeout(LIMIT)?;
            set_if(&path, true, blocked, current)
        });
        assert!(enabled.is_none());
        assert_eq!(UI.available_permits(), 0);
        assert!(settings(&UI, &POLICY, LIMIT, None, |_, _| Ok(true)).is_none());
        resume.send(())?;
        released(&UI).await?;
        assert!(!super::super::enabled(tmp.path())?);

        let (resume, stalled) = mpsc::channel();
        let grant = Choice::fixture(tmp.path())?;
        let saved = bounded(&WORKER, &POLICY, BUDGET, move |current| {
            stalled.recv_timeout(LIMIT)?;
            grant.accepted_if("late", current)
        })
        .await;
        assert!(saved.is_none());
        assert_eq!(WORKER.available_permits(), 0);
        resume.send(())?;
        released(&WORKER).await?;
        assert!(Choice::fixture(tmp.path())?.restore().is_none());
        Ok(())
    }

    #[tokio::test]
    async fn forget_invalidates_pending_storage_even_if_another_setting_is_blocked() -> Result<()> {
        static UI: Semaphore = Semaphore::const_new(1);
        static WORKER: Semaphore = Semaphore::const_new(1);
        static POLICY: Permission = Permission(AtomicUsize::new(0));
        let tmp = tempfile::tempdir()?;
        let grant = Choice::fixture(tmp.path())?;
        let (started, entered) = oneshot::channel();
        let (resume, stalled) = mpsc::channel();
        let saving = bounded(&WORKER, &POLICY, LIMIT, move |current| {
            let _ = started.send(());
            stalled.recv_timeout(LIMIT)?;
            grant.accepted_if("late", current)
        });
        tokio::pin!(saving);
        tokio::select! {
            _ = entered => (),
            _ = &mut saving => panic!("did not await storage"),
        }
        let busy = UI.try_acquire()?;
        assert!(settings(&UI, &POLICY, LIMIT, Some(false), |_, _| Ok(())).is_none());
        drop(busy);
        resume.send(())?;
        assert!(saving.await.is_none());
        assert!(bounded(&WORKER, &POLICY, LIMIT, |_| true).await.is_none());
        assert!(Choice::take(tmp.path())?.unwrap().restore().is_none());
        let edit = |remember| {
            let path = tmp.path().to_owned();
            settings(
                &UI,
                &POLICY,
                LIMIT,
                Some(remember),
                move |revoked, current| set_if(&path, remember, revoked, current),
            )
        };
        assert!(edit(true).is_none()); // Cleanup has to succeed first.
        assert!(edit(false).is_some());
        let pending = POLICY.revision();
        assert!(edit(false).is_some());
        assert!(!POLICY.confirm(pending)); // A newer Forget beats a late opt-in.
        assert!(edit(true).is_some());
        assert_eq!(bounded(&WORKER, &POLICY, LIMIT, |_| true).await, Some(true));
        Ok(())
    }
}
