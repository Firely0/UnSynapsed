//! Desktop power notifications on the device worker.
#[cfg(target_os = "macos")]
use unsynapsed_base::power_events::macos::Monitor;
#[cfg(target_os = "windows")]
use unsynapsed_base::power_events::windows::Monitor;
use unsynapsed_base::{
    power_events::{Capabilities, Event, Transition},
    wake::Wake,
};

use std::sync::{Arc, Mutex, Weak};

#[derive(Default, Clone, Copy)]
struct Pending {
    sleeping: bool,
    shutting_down: bool,
    generation: u64,
    resume_seen: bool,
}

impl Pending {
    fn apply(&mut self, event: Event) {
        match event {
            Event::Prepare(Transition::Sleep) => {
                if !self.sleeping {
                    self.generation = self.generation.saturating_add(1);
                }
                self.sleeping = true;
                self.resume_seen = false;
            }
            Event::Prepare(Transition::Shutdown) => {
                if !self.shutting_down {
                    self.generation = self.generation.saturating_add(1);
                }
                self.shutting_down = true;
            }
            Event::Resume => {
                if self.sleeping || !self.resume_seen {
                    self.generation = self.generation.saturating_add(1);
                }
                self.sleeping = false;
                self.resume_seen = true;
            }
            Event::Cancel(Transition::Sleep) => self.sleeping = false,
            Event::Cancel(Transition::Shutdown) => self.shutting_down = false,
        }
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
        let monitor = if unsynapsed_engine::TEST_SUPPORT {
            None
        } else {
            Monitor::start_with_wake(Wake::new(move || events.notify())).ok()
        };
        Self {
            monitor,
            pending: Pending::default(),
            subscribers,
        }
    }
}

pub(super) struct Listener {
    shared: Arc<Mutex<Shared>>,
    // Only live workers receive a wake. The last one closes the monitor.
    _wake: Arc<Wake>,
}
impl Listener {
    pub(super) fn start(wake: Wake) -> Self {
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

    pub(super) fn capabilities(&self) -> Capabilities {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .monitor
            .as_ref()
            .map(Monitor::capabilities)
            .unwrap_or_default()
    }

    pub(super) fn drain(&self) -> (bool, bool, u64) {
        let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let Shared {
            monitor, pending, ..
        } = &mut *guard;
        if let Some(monitor) = monitor {
            while let Ok(event) = monitor.try_recv() {
                pending.apply(event);
            }
            let capabilities = monitor.capabilities();
            if !capabilities.sleep {
                pending.sleeping = false;
            }
            if !capabilities.shutdown {
                pending.shutting_down = false;
            }
        }
        (pending.sleeping, pending.shutting_down, pending.generation)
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

    #[test]
    fn unmatched_resume_invalidates_once_and_a_new_sleep_starts_a_generation() {
        let mut pending = Pending::default();
        pending.apply(Event::Resume);
        pending.apply(Event::Resume);
        assert_eq!(pending.generation, 1);
        pending.apply(Event::Prepare(Transition::Sleep));
        pending.apply(Event::Resume);
        pending.apply(Event::Resume);
        assert_eq!(pending.generation, 3);
    }

    #[test]
    fn power_events_track_independent_transitions() {
        let mut pending = Pending::default();
        pending.apply(Event::Prepare(Transition::Sleep));
        pending.apply(Event::Prepare(Transition::Sleep));
        pending.apply(Event::Prepare(Transition::Shutdown));
        assert!(pending.sleeping && pending.shutting_down);
        assert_eq!(pending.generation, 2);
        pending.apply(Event::Cancel(Transition::Shutdown));
        assert!(pending.sleeping && !pending.shutting_down);
        pending.apply(Event::Resume);
        pending.apply(Event::Resume);
        assert!(!pending.sleeping && !pending.shutting_down);
        assert_eq!(pending.generation, 3);
    }
}
