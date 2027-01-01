//! Shared desktop power notifications for local devices and room lights.
#[cfg(target_os = "macos")]
use unsynapsed_base::power_events::macos::Monitor;
#[cfg(target_os = "windows")]
use unsynapsed_base::power_events::windows::Monitor;
use unsynapsed_base::{
    power_events::{Capabilities, Event, Transition},
    wake::Wake,
};

use std::sync::{Arc, Mutex, Weak};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub sleeping: bool,
    pub shutting_down: bool,
    pub generation: u64,
    pub desktop_generation: u64,
    pub capabilities: Capabilities,
}

impl Pending {
    fn receive(&mut self, events: impl IntoIterator<Item = Event>) {
        // Collapse duplicate resumes in this batch only. After a worker
        // observes the result, it can authorize new work. A later resume
        // must revoke that work even if the OS skipped the prepare signal.
        let mut resumed = false;
        for event in events {
            match event {
                Event::Prepare(Transition::Sleep) => {
                    if !self.sleeping {
                        self.generation = self.generation.saturating_add(1);
                    }
                    self.sleeping = true;
                    resumed = false;
                }
                Event::Prepare(Transition::Shutdown) => {
                    if !self.shutting_down {
                        self.generation = self.generation.saturating_add(1);
                    }
                    self.shutting_down = true;
                }
                #[cfg(windows)]
                Event::DesktopLost => {
                    self.desktop_generation = self.desktop_generation.saturating_add(1);
                }
                Event::Resume => {
                    if !resumed {
                        self.generation = self.generation.saturating_add(1);
                    }
                    self.sleeping = false;
                    resumed = true;
                }
                Event::Cancel(Transition::Sleep) => self.sleeping = false,
                Event::Cancel(Transition::Shutdown) => self.shutting_down = false,
            }
        }
    }

    fn observe(&mut self, caps: Capabilities) {
        // A lost listener cannot prove that no transition occurred. Revoke
        // earlier approvals once, including when the machine appeared awake.
        if (self.capabilities.sleep && !caps.sleep)
            || (self.capabilities.shutdown && !caps.shutdown)
        {
            self.generation = self.generation.saturating_add(1);
        }
        self.sleeping &= caps.sleep;
        self.shutting_down &= caps.shutdown;
        self.capabilities = caps;
    }
}

// A workspace can contain several device workers. Give them the same
// OS event history without installing a window or IOKit loop per device.
#[derive(Default)]
struct Subscribers(Mutex<Vec<Weak<Wake>>>);
impl Subscribers {
    fn register(&self, wake: &Arc<Wake>) {
        let mut subscribers = self.0.lock().unwrap_or_else(|e| e.into_inner());
        subscribers.retain(|w| w.strong_count() > 0);
        subscribers.push(Arc::downgrade(wake));
    }
    fn notify(&self) {
        let active: Vec<_> = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        for wake in active {
            wake.now();
        }
    }
}

struct Shared {
    monitor: Option<Monitor>,
    pending: Pending,
    subscribers: Arc<Subscribers>,
}

impl Shared {
    fn new() -> Self {
        let subscribers = Arc::new(Subscribers::default());
        let events = subscribers.clone();
        let monitor = if crate::TEST_SUPPORT {
            None
        } else {
            Monitor::start_with_wake(Wake::new(move || events.notify())).ok()
        };
        let capabilities = monitor
            .as_ref()
            .map(Monitor::capabilities)
            .unwrap_or_default();
        Self {
            monitor,
            pending: Pending {
                capabilities,
                ..Pending::default()
            },
            subscribers,
        }
    }
}

#[derive(Clone)]
pub struct Listener {
    shared: Arc<Mutex<Shared>>,
    // Only live workers receive a wake. The last one closes the monitor.
    _wake: Arc<Wake>,
}
impl Listener {
    pub fn start(wake: Wake) -> Self {
        static MONITOR: Mutex<Weak<Mutex<Shared>>> = Mutex::new(Weak::new());
        let mut root = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
        let shared = root.upgrade().unwrap_or_else(|| {
            let monitor = Arc::new(Mutex::new(Shared::new()));
            *root = Arc::downgrade(&monitor);
            monitor
        });
        let wake = Arc::new(wake);
        shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .subscribers
            .register(&wake);
        Self {
            shared,
            _wake: wake,
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .monitor
            .as_ref()
            .map(Monitor::capabilities)
            .unwrap_or_default()
    }

    /// Only device workers participate in the bounded Windows shutdown
    /// handoff. A desktop or room subscriber never delays their release.
    #[cfg(windows)]
    pub fn shutdown_worker(&self) -> Arc<unsynapsed_base::power_events::windows::Participant> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .monitor
            .as_ref()
            .map(Monitor::shutdown_worker)
            .unwrap_or_default()
    }

    pub fn drain(&self) -> Pending {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let Shared {
            monitor, pending, ..
        } = &mut *guard;
        if let Some(monitor) = monitor {
            pending.receive(std::iter::from_fn(|| monitor.try_recv().ok()));
            pending.observe(monitor.capabilities());
        }
        *pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_workers_share_one_listener_and_unregister_on_drop() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let register = || {
            let count = calls.clone();
            Listener::start(Wake::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            }))
        };
        let a = register();
        let b = register();
        assert!(Arc::ptr_eq(&a.shared, &b.shared));
        let subscribers = a.shared.lock().unwrap().subscribers.clone();
        subscribers.notify();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        drop(b);
        subscribers.notify();
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        drop(a);
        subscribers.notify();
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[cfg(windows)]
    #[test]
    fn desktop_lock_is_latched_separately_for_interactive_sessions() {
        let mut p = Pending::default();
        p.receive([Event::DesktopLost]);
        assert_eq!(p.desktop_generation, 1);
        assert_eq!(p.generation, 0);
        assert!(!p.sleeping && !p.shutting_down);
        p.receive([Event::Resume]);
        assert_eq!(p.generation, 1);
        assert_eq!(p.desktop_generation, 1);
    }

    #[test]
    fn unmatched_resume_invalidates_each_new_batch_even_after_a_matched_cycle() {
        let mut pending = Pending::default();
        pending.receive([Event::Resume, Event::Resume]);
        assert_eq!(pending.generation, 1);
        pending.receive([
            Event::Prepare(Transition::Sleep),
            Event::Resume,
            Event::Resume,
        ]);
        assert_eq!(pending.generation, 3);
        let approved_after_wake = pending.generation;
        pending.receive([]);
        assert_eq!(pending.generation, approved_after_wake);
        pending.receive([Event::Resume, Event::Resume]);
        assert_eq!(pending.generation, approved_after_wake + 1);
        pending.receive([
            Event::Resume,
            Event::Prepare(Transition::Sleep),
            Event::Resume,
        ]);
        assert_eq!(pending.generation, approved_after_wake + 4);
    }

    #[test]
    fn power_events_track_independent_transitions() {
        let mut pending = Pending::default();
        pending.receive([
            Event::Prepare(Transition::Sleep),
            Event::Prepare(Transition::Sleep),
            Event::Prepare(Transition::Shutdown),
        ]);
        assert!(pending.sleeping && pending.shutting_down);
        assert_eq!(pending.generation, 2);
        pending.receive([Event::Cancel(Transition::Shutdown)]);
        assert!(pending.sleeping && !pending.shutting_down);
        pending.receive([Event::Resume, Event::Resume]);
        assert!(!pending.sleeping && !pending.shutting_down);
        assert_eq!(pending.generation, 3);
    }

    #[test]
    fn losing_a_listener_invalidates_once_and_clears_only_lost_transitions() {
        let both = Capabilities {
            sleep: true,
            shutdown: true,
        };
        let sleep = Capabilities {
            sleep: true,
            shutdown: false,
        };
        let mut pending = Pending::default();
        pending.observe(Capabilities::default());
        assert_eq!(pending, Pending::default());
        pending.observe(both);
        assert_eq!(pending.generation, 0);
        pending.receive([
            Event::Prepare(Transition::Sleep),
            Event::Prepare(Transition::Shutdown),
        ]);
        pending.observe(sleep);
        assert!(pending.sleeping && !pending.shutting_down);
        assert_eq!(pending.generation, 3);
        pending.observe(Capabilities::default());
        assert!(!pending.sleeping && !pending.shutting_down);
        assert_eq!(pending.generation, 4);
        pending.observe(Capabilities::default());
        assert_eq!(pending.generation, 4);
    }

    #[test]
    fn another_worker_sees_the_same_generation_after_wake_and_listener_loss() {
        // Isolate this fixture from the real workspace singleton and from
        // other tests. No OS monitor is registered.
        let shared = Arc::new(Mutex::new(Shared {
            monitor: None,
            pending: Pending {
                capabilities: Capabilities {
                    sleep: true,
                    shutdown: true,
                },
                ..Pending::default()
            },
            subscribers: Arc::default(),
        }));
        let listener = || Listener {
            shared: shared.clone(),
            _wake: Arc::default(),
        };
        let (a, b) = (listener(), listener());
        let deliver = |event| shared.lock().unwrap().pending.receive([event]);
        deliver(Event::Resume);
        assert_eq!(a.drain().generation, 1);
        assert_eq!(b.drain(), a.drain());
        deliver(Event::Resume);
        assert_eq!(b.drain().generation, 2);
        shared
            .lock()
            .unwrap()
            .pending
            .observe(Capabilities::default());
        let lost = a.drain();
        assert_eq!(lost.generation, 3);
        assert_eq!(lost.capabilities, Capabilities::default());
        assert_eq!(b.drain(), lost);
    }
}
