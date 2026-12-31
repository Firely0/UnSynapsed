//! Subscribe only while a Linux sleep rule is active. The D-Bus thread never
//! opens devices. Hand the delay lock to the worker for one lighting update.
use crate::wake::Wake;
use anyhow::{Context, Result, ensure};
use futures_lite::StreamExt;
use std::{sync::mpsc, time::Duration};
use tokio::sync::oneshot;
use zbus::{Connection, Proxy, zvariant::OwnedFd};

pub(super) struct Monitor {
    events: mpsc::Receiver<Option<OwnedFd>>,
    preparing: bool,
    _cancel: oneshot::Sender<()>,
}

#[derive(Default)]
pub(super) struct Sample {
    pub preparing: bool,
    pub delay: Option<OwnedFd>,
    // A prepare followed by a wake in this same poll never got a blackout.
    pub missed: bool,
}

impl Monitor {
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn simulated() -> (Self, mpsc::Sender<Option<OwnedFd>>) {
        let (send, events) = mpsc::channel();
        let (cancel, _) = oneshot::channel();
        (
            Self {
                events,
                preparing: false,
                _cancel: cancel,
            },
            send,
        )
    }

    pub(super) fn start(wake: Wake) -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, "No system bus in simulations");
        let (ready, setup) = mpsc::channel();
        let (send, events) = mpsc::channel();
        let (cancel, stopped) = oneshot::channel();
        std::thread::Builder::new()
            .name("lighting-power".into())
            .spawn(move || {
                let run = || -> Result<()> {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()?;
                    rt.block_on(async {
                        tokio::select! {
                            _ = stopped => Ok(()),
                            result = listen(&ready, send, &wake) => result,
                        }
                    })
                };
                if let Err(e) = run() {
                    let _ = ready.send(Err(e));
                    wake.now();
                }
            })?;
        setup
            .recv_timeout(Duration::from_secs(2))
            .context("Could not start sleep lighting. Check logind permissions")?
            .context("Could not start sleep lighting. Check logind permissions")?;
        Ok(Self {
            events,
            preparing: false,
            _cancel: cancel,
        })
    }

    // Pairing has exclusive access to the receiver. Release a queued
    // delay lock without scheduling a stale blackout for its next occupant.
    pub(super) fn skip_during_pairing(&mut self) -> bool {
        let skipped = self.sample().is_ok_and(|s| s.missed || s.delay.is_some());
        self.preparing = false;
        skipped
    }

    pub(super) fn sample(&mut self) -> Result<Sample> {
        // A cancelled shutdown or a fast wake may already have superseded
        // the prepare signal. Never dim in response to a stale event.
        let mut sample = Sample {
            preparing: self.preparing,
            ..Default::default()
        };
        loop {
            match self.events.try_recv() {
                Ok(next) => {
                    sample.missed = next.is_none() && (sample.missed || sample.delay.is_some());
                    sample.preparing = next.is_some();
                    sample.delay = next;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.preparing = sample.preparing;
                    return Ok(sample);
                }
                Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("Lost connection to logind"),
            }
        }
    }
}

async fn inhibit(manager: &Proxy<'_>) -> Result<OwnedFd> {
    Ok(manager
        .call(
            "Inhibit",
            &(
                "sleep:shutdown",
                "UnSynapsed",
                "Turn off device lighting",
                "delay",
            ),
        )
        .await?)
}

async fn listen(
    ready: &mpsc::Sender<Result<()>>,
    events: mpsc::Sender<Option<OwnedFd>>,
    wake: &Wake,
) -> Result<()> {
    let bus = Connection::system().await?;
    let manager = Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let mut owner = manager.receive_owner_changed().await?;
    let mut sleep = manager.receive_signal("PrepareForSleep").await?;
    let mut shutdown = manager.receive_signal("PrepareForShutdown").await?;
    let mut delay = Some(inhibit(&manager).await?);
    ready.send(Ok(()))?;
    loop {
        let signal = tokio::select! {
            _ = owner.next() => anyhow::bail!("Lost connection to logind"),
            msg = sleep.next() => msg,
            msg = shutdown.next() => msg,
        }
        .context("logind signal stream ended")?;
        let preparing = signal.body().deserialize::<bool>()?;
        if preparing {
            if let Some(fd) = delay.take() {
                events.send(Some(fd))?;
                wake.now();
            }
        } else if delay.is_none() {
            events.send(None)?;
            wake.now();
            delay = Some(inhibit(&manager).await?);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn sleep_rule_releases_delay_after_one_update_and_ignores_cancelled_requests() -> Result<()> {
        let (mut monitor, send) = Monitor::simulated();
        let (a, b) = UnixStream::pair()?;
        send.send(Some(std::os::fd::OwnedFd::from(a).into()))?;
        let sample = monitor.sample()?;
        assert!(sample.preparing && sample.delay.is_some() && !sample.missed);
        drop(sample);
        let sample = monitor.sample()?;
        assert!(sample.preparing && sample.delay.is_none() && !sample.missed);
        send.send(None)?;
        send.send(Some(std::os::fd::OwnedFd::from(b).into()))?;
        send.send(None)?;
        let sample = monitor.sample()?;
        assert!(!sample.preparing && sample.delay.is_none() && sample.missed);
        assert!(!monitor.sample()?.missed);
        drop(send);
        assert!(monitor.sample().is_err());
        Ok(())
    }
}
