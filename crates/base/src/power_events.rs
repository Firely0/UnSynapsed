//! Desktop power notifications. Platform listeners never access devices or profiles.

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "windows")]
pub mod windows;

/// Elapsed time since Linux boot, including time spent suspended. The
/// monotonic clock used by Instant on Linux pauses while the system sleeps.
#[cfg(target_os = "linux")]
pub fn boot_time() -> Option<std::time::Duration> {
    use rustix::time::{DynamicClockId, clock_gettime_dynamic};
    clock_gettime_dynamic(DynamicClockId::Boottime)
        .ok()?
        .try_into()
        .ok()
}

/// Sleep and shutdown are independent: a platform may report only one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Sleep,
    Shutdown,
}

/// A preparation may be cancelled, or a sleeping system may resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Prepare(Transition),
    Cancel(Transition),
    Resume,
    /// A console lock or disconnect invalidates interactive lighting
    /// sessions independently of USB sleep and resume policies.
    #[cfg(windows)]
    DesktopLost,
}

/// Capabilities reported by an initialized platform listener, not inferred
/// from the operating system name alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub sleep: bool,
    pub shutdown: bool,
}

impl Capabilities {
    pub fn supports(self, transition: Transition) -> bool {
        match transition {
            Transition::Sleep => self.sleep,
            Transition::Shutdown => self.shutdown,
        }
    }
}

/// Keep liveness separate from the OS thread handle. A window or run loop
/// can disappear before the thread exits. Publish that loss before waking
/// any worker, even if no further power event arrives.
#[cfg(any(windows, target_os = "macos", test))]
mod notifications {
    use super::Event;
    use crate::wake::Wake;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};

    pub(super) struct Source {
        sender: mpsc::Sender<Event>,
        live: Arc<AtomicBool>,
        wake: Wake,
    }
    pub(super) struct Events {
        receiver: mpsc::Receiver<Event>,
        live: Arc<AtomicBool>,
    }
    pub(super) fn channel(wake: Wake) -> (Source, Events) {
        let (sender, receiver) = mpsc::channel();
        let live = Arc::new(AtomicBool::new(true));
        (
            Source {
                sender,
                live: live.clone(),
                wake,
            },
            Events { receiver, live },
        )
    }
    impl Source {
        pub(super) fn send(&self, event: Event) {
            if self.sender.send(event).is_ok() {
                self.wake.now();
            }
        }
    }
    impl Drop for Source {
        fn drop(&mut self) {
            self.live.store(false, Ordering::Release);
            self.wake.now();
        }
    }
    impl Events {
        pub(super) fn live(&self) -> bool {
            self.live.load(Ordering::Acquire)
        }
        pub(super) fn try_recv(&self) -> Result<Event, mpsc::TryRecvError> {
            self.receiver.try_recv()
        }
    }

    #[test]
    fn loss_wakes_the_worker_with_the_listener_already_inactive() {
        let (tx, rx) = mpsc::channel();
        let (mut source, events) = channel(Wake::default());
        let live = events.live.clone();
        source.wake = Wake::new(move || tx.send(live.load(Ordering::Acquire)).unwrap());
        assert!(events.live());
        source.send(Event::Resume);
        assert!(rx.try_recv().unwrap());
        assert_eq!(events.try_recv().unwrap(), Event::Resume);
        drop(source);
        assert!(!rx.try_recv().unwrap());
        assert!(!events.live());
        assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_capabilities_are_independent_and_default_off() {
        for sleep in [false, true] {
            for shutdown in [false, true] {
                let caps = Capabilities { sleep, shutdown };
                assert_eq!(caps.supports(Transition::Sleep), sleep);
                assert_eq!(caps.supports(Transition::Shutdown), shutdown);
            }
        }
        assert!(!Capabilities::default().supports(Transition::Sleep));
        assert!(!Capabilities::default().supports(Transition::Shutdown));
    }
}
