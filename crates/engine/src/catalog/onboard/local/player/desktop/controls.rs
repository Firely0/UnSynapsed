//! The player never owns a USB device. Send one command to the UI and
//! wait for that particular worker job before advancing the timeline.
use crate::{bindings::switch::Action, wake::Wake};
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Request {
    created: Instant,
    pub action: Action,
    done: SyncSender<Result<()>>,
}
impl Request {
    pub fn expired(&self) -> bool {
        self.created.elapsed() >= TIMEOUT
    }
    pub fn complete(self, result: Result<()>) {
        let _ = self.done.try_send(result);
    }
}
pub(super) struct Sender {
    tx: SyncSender<Request>,
    wake: Wake,
}
pub(super) fn channel(wake: &Wake) -> (Sender, Receiver<Request>) {
    let (tx, rx) = mpsc::sync_channel(1);
    (
        Sender {
            tx,
            wake: wake.clone(),
        },
        rx,
    )
}
impl Sender {
    pub(super) fn switch(
        &self,
        action: &Action,
        cancel: &Receiver<()>,
        focused: impl Fn() -> bool,
    ) -> Result<()> {
        self.send(action, cancel, &focused)?;
        if let Some(s) = action.scene() {
            self.send(&s.action(), cancel, &focused)
                .context("Profile switched but the lighting action did not complete")?;
        }
        Ok(())
    }

    fn send(
        &self,
        action: &Action,
        cancel: &Receiver<()>,
        focused: &impl Fn() -> bool,
    ) -> Result<()> {
        ensure!(
            super::guard::active(cancel, focused),
            "Macro stopped before its next action."
        );
        let (done, result) = mpsc::sync_channel(1);
        let start = Instant::now();
        self.tx
            .try_send(Request {
                created: start,
                action: action.clone(),
                done,
            })
            .map_err(|_| anyhow::anyhow!("Macro device controller unavailable"))?;
        self.wake.now();
        loop {
            ensure!(
                super::guard::active(cancel, focused),
                "Macro stopped before its next action."
            );
            ensure!(
                start.elapsed() < TIMEOUT,
                "Timed out waiting for the device."
            );
            match result.recv_timeout(Duration::from_millis(16)) {
                Ok(r) => return r,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("The device action was canceled."),
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_during_focus_lookup_does_not_queue_a_device_request() {
        let (sender, rx) = channel(&Wake::default());
        let (cancel, stop) = mpsc::channel();
        let next = Action::Navigate {
            model: 44,
            backward: false,
            wrap: true,
        };
        let result = sender.switch(&next, &stop, || {
            cancel.send(()).unwrap();
            true
        });
        assert!(result.is_err());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn profile_scene_requires_confirmation_and_a_fresh_target() {
        use crate::{
            bindings::switch::{Local, Scene},
            model::Slot,
            studio::Output,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        for (local, mode) in [false, true]
            .into_iter()
            .flat_map(|v| (0..4).map(move |mode| (v, mode)))
        {
            let (sender, rx) = channel(&Wake::default());
            let (cancel, stop) = mpsc::channel();
            let light = Scene {
                target: Output::Mouse,
                name: "Blue".into(),
                revision: [9; 32],
            };
            let action = if local {
                Action::Local(Box::new(Local {
                    model: 13,
                    name: "Game".into(),
                    program: [1; 32],
                    approval: [2; 32],
                    scene: Some(light.clone()),
                }))
            } else {
                Action::Profile {
                    model: 13,
                    name: "Game".into(),
                    slot: Slot::named(1, "Game"),
                    bluetooth: None,
                    scene: Some(light.clone()),
                }
            };
            let focus = Arc::new(AtomicBool::new(true));
            let live = focus.clone();
            let thread = std::thread::spawn(move || {
                sender.switch(&action, &stop, || live.load(Ordering::Acquire))
            });
            let first = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(matches!(first.action, Action::Local(_)), local);
            assert!(rx.try_recv().is_err());
            if mode == 1 {
                cancel.send(()).unwrap();
            }
            if mode == 2 {
                focus.store(false, Ordering::Release);
            }
            first.complete(if mode == 3 {
                Err(anyhow::anyhow!("Disconnected"))
            } else {
                Ok(())
            });
            if mode == 0 {
                let second = rx.recv_timeout(Duration::from_secs(1)).unwrap();
                assert_eq!(second.action, light.action());
                second.complete(Ok(()));
            }
            assert_eq!(thread.join().unwrap().is_ok(), mode == 0);
            assert!(rx.try_recv().is_err());
        }
    }
    #[test]
    fn desktop_switch_waits_for_confirmation_and_breaks_on_cancel_or_failure() {
        for mode in 0..3 {
            let (sender, rx) = channel(&Wake::default());
            let (cancel, stop) = mpsc::channel();
            let act = Action::Navigate {
                model: 44,
                backward: false,
                wrap: true,
            };
            let thread = std::thread::spawn(move || sender.switch(&act, &stop, || true));
            let r = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(!thread.is_finished());
            match mode {
                0 => r.complete(Ok(())),
                1 => r.complete(Err(anyhow::anyhow!("offline"))),
                _ => cancel.send(()).unwrap(),
            }
            assert_eq!(thread.join().unwrap().is_ok(), mode == 0);
        }
    }
}
