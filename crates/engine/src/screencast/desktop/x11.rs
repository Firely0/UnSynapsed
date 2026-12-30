//! One login listener per policy. No D-Bus work is
//! performed per frame. A closed channel never becomes ready again.
use super::*;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::watch;

pub(crate) struct X11Session(watch::Receiver<bool>);

impl X11Session {
    pub(crate) fn start() -> Result<Arc<Self>> {
        static ACTIVE: Mutex<Weak<X11Session>> = Mutex::new(Weak::new());
        Self::listen_on(&ACTIVE, true)
    }

    // Aether has no X11 blanking fallback. Require logind even for an
    // X11 desktop, and never share a grant across these two policies.
    pub(crate) fn require_login() -> Result<Arc<Self>> {
        static STRICT: Mutex<Weak<X11Session>> = Mutex::new(Weak::new());
        Self::listen_on(&STRICT, false)
    }

    fn listen_on(slot: &Mutex<Weak<Self>>, x11_fallback: bool) -> Result<Arc<Self>> {
        let mut active = slot.lock().unwrap();
        if let Some(existing) = active.upgrade()
            && existing.ready().is_ok()
        {
            return Ok(existing);
        }
        let (tx, rx) = watch::channel(false);
        std::thread::Builder::new()
            .name("lighting-login".into())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(listen(tx, monitor(false, x11_fallback)));
                }
            })?;
        let session = Arc::new(Self(rx));
        *active = Arc::downgrade(&session);
        Ok(session)
    }

    /// False while we check the login. After a denial, lock, logout or
    /// suspend the player must stop, even if the next frame is cached.
    pub(crate) fn ready(&self) -> Result<bool> {
        let ready = *self.0.borrow();
        ensure!(self.0.has_changed().is_ok(), "{CLOSED}");
        Ok(ready)
    }
}

async fn listen(
    tx: watch::Sender<bool>,
    open: impl Future<Output = Result<Option<impl Future<Output = ()>>>>,
) {
    let stop = tokio::select! {
        biased;
        () = tx.closed() => return,
        result = tokio::time::timeout(Duration::from_secs(5),open) => match result {
            Ok(Ok(stop)) => stop,
            _ => return,
        }
    };
    if let Some(stop) = stop {
        tokio::select! {
            biased;
            () = stop => (),
            () = async {
                if tx.send(true).is_ok() {
                    tx.closed().await;
                }
            } => (),
        }
    } else if tx.send(true).is_ok() {
        // No login service is present. Continue to require a visible X11
        // desktop on both sides of each native read.
        tx.closed().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    use tokio::sync::oneshot;

    #[test]
    fn no_sample_before_login_and_no_cached_frame_after_lock() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (tx, rx) = watch::channel(false);
                let mut state = X11Session(rx);
                assert!(!state.ready().unwrap());
                let (lock, wait) = oneshot::channel();
                let task = tokio::spawn(listen(
                    tx,
                    ready(Ok(Some(async move {
                        let _ = wait.await;
                    }))),
                ));
                state.0.changed().await.unwrap();
                assert!(state.ready().unwrap());
                lock.send(()).unwrap();
                task.await.unwrap();
                assert!(state.ready().is_err());
            });
    }

    #[test]
    fn a_failed_or_already_closed_session_never_admits_a_frame() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                for result in [Ok(Some(ready(()))), Err(anyhow::anyhow!("locked"))] {
                    let (tx, rx) = watch::channel(false);
                    listen(tx, ready(result)).await;
                    assert!(!*rx.borrow());
                    assert!(X11Session(rx).ready().is_err());
                }
            });
    }

    #[test]
    fn the_last_player_can_cancel_a_pending_or_open_session() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (tx, rx) = watch::channel(false);
                drop(rx);
                listen(tx, pending::<Result<Option<std::future::Pending<()>>>>()).await;
                let (tx, mut rx) = watch::channel(false);
                let task = tokio::spawn(listen(tx, ready(Ok(None::<std::future::Pending<()>>))));
                rx.changed().await.unwrap();
                drop(rx);
                tokio::time::timeout(Duration::from_secs(1), task)
                    .await
                    .unwrap()
                    .unwrap();
            });
    }
}
