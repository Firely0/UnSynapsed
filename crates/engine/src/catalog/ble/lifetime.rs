//! Event-driven GATT clients can already be connected again by the time
//! a worker observes a disconnect. Only a new connection gets a new flag.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Default)]
pub(super) struct Lifetime(Arc<AtomicBool>);

impl Lifetime {
    pub(super) fn signal(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(super) fn current(&self, connected: bool) -> bool {
        if !connected {
            self.signal();
        }
        !self.0.load(Ordering::Acquire)
    }
}

#[cfg(test)]
#[test]
fn no_reconnect_or_late_callback_can_restore_the_previous_stream() {
    for event in [true, false] {
        let lost = Lifetime::default();
        let callback = lost.clone();
        assert!(lost.current(true));
        if event {
            std::thread::spawn(move || callback.signal())
                .join()
                .unwrap();
        } else {
            assert!(!lost.current(false));
        }
        assert!(!lost.current(true));
        let fresh = Lifetime::default();
        lost.signal();
        assert!(fresh.current(true));
    }
}
