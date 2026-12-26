//! Desktop power notifications on the device worker.
#[cfg(target_os = "macos")]
use unsynapsed_base::power_events::macos::Monitor;
#[cfg(target_os = "windows")]
use unsynapsed_base::power_events::windows::Monitor;
use unsynapsed_base::{
    power_events::{Capabilities, Event, Transition},
    wake::Wake,
};

#[derive(Default)]
struct Pending {
    sleeping: bool,
    shutting_down: bool,
    generation: u64,
}

impl Pending {
    fn apply(&mut self, event: Event) {
        match event {
            Event::Prepare(Transition::Sleep) => {
                if !self.sleeping {
                    self.generation = self.generation.saturating_add(1);
                }
                self.sleeping = true;
            }
            Event::Prepare(Transition::Shutdown) => {
                if !self.shutting_down {
                    self.generation = self.generation.saturating_add(1);
                }
                self.shutting_down = true;
            }
            Event::Resume => {
                self.sleeping = false;
                self.generation = self.generation.saturating_add(1);
            }
            Event::Cancel(Transition::Sleep) => self.sleeping = false,
            Event::Cancel(Transition::Shutdown) => self.shutting_down = false,
        }
    }
}

pub(super) struct Listener {
    monitor: Option<Monitor>,
    pending: Pending,
}

impl Listener {
    pub(super) fn start(wake: Wake) -> Self {
        // Simulated worker tests must not register real system listeners.
        let monitor = if unsynapsed_engine::TEST_SUPPORT {
            None
        } else {
            Monitor::start_with_wake(wake).ok()
        };
        Self {
            monitor,
            pending: Pending::default(),
        }
    }

    pub(super) fn capabilities(&self) -> Capabilities {
        self.monitor
            .as_ref()
            .map(Monitor::capabilities)
            .unwrap_or_default()
    }

    pub(super) fn drain(&mut self) -> (bool, bool, u64) {
        if let Some(monitor) = &self.monitor {
            while let Ok(event) = monitor.try_recv() {
                self.pending.apply(event);
            }
            let capabilities = monitor.capabilities();
            if !capabilities.sleep {
                self.pending.sleeping = false;
            }
            if !capabilities.shutdown {
                self.pending.shutting_down = false;
            }
        }
        (
            self.pending.sleeping,
            self.pending.shutting_down,
            self.pending.generation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(pending.generation > 2);
    }
}
