//! The Control Pod sends one event per notch. Bound the backlog and tie it
//! to the original shortcut, profile and set of connected outputs.
use super::*;
use crate::brightness::{Request, Targets, Turns};
use crate::catalog::scenes;
use std::time::Instant;

pub(super) fn label(action: backlight::Action) -> &'static str {
    match action {
        backlight::Action::Up => tr("Global brightness up"),
        backlight::Action::Down => tr("Global brightness down"),
        backlight::Action::Toggle => tr("Toggle global brightness"),
    }
}

struct Burst {
    start: Instant,
    keys: BTreeMap<Chord, backlight::Action>,
    request: Request,
    lights: room::Levels,
}
#[derive(Default)]
pub(super) struct Pending {
    pub(super) running: bool,
    waiting: Option<Burst>,
}
impl Pending {
    pub(super) fn clear(&mut self) {
        self.waiting = None;
    }
}

impl App {
    pub(super) fn brightness_targets(&self) -> Targets {
        if self.hardware.lighting_disabled {
            return Targets::default();
        }
        let mut products = BTreeMap::new();
        let mut seen = BTreeMap::new();
        for &pid in &self.hardware.connected {
            if self.hardware.allows_lighting(pid) && scenes::adaptive::candidate(pid) {
                let model = PRODUCTS[&pid].model;
                if let Some(&old) = seen.get(&model) {
                    products.remove(&old);
                    continue;
                }
                seen.insert(model, pid);
                let arrival = self.hardware.lighting_arrival(pid);
                if let Some(unit) = arrival {
                    products.insert(pid, (unit, self.active_catalog_slot(pid)));
                }
            }
        }
        // Capture the physical receiver too. A reconnect can put a
        // different mouse on the same editor route and profile number.
        let dedicated = if self.online && self.snap.slot > 0 {
            let pid = route(self.pid).pid;
            self.hardware
                .lighting_arrival(pid)
                .filter(|_| self.hardware.allows_lighting(pid))
                .map(|unit| (self.pid, self.snap.slot, unit))
        } else {
            None
        };
        #[cfg(windows)]
        let dedicated = dedicated.filter(|(id, _, unit)| {
            // The active connection may be a child of a receiver or a
            // dock with its own paired mouse. Respect both LampArrays.
            [Some(unit.pid), route(*id).paired()]
                .into_iter()
                .flatten()
                .all(|pid| {
                    crate::catalog::dynamic_lighting::blocked(&self.hardware.owners, pid).is_none()
                })
        });
        let mut identities = BTreeMap::new();
        let mut remember = |pid, slot, key: Option<Slot>| {
            if let Some(key) = key.filter(|k| Some(k.id) == slot && k.stable_identity().is_some()) {
                identities.insert(pid, key);
            }
        };
        for (&pid, &(_, slot)) in &products {
            remember(pid, slot, self.switching.identities.get(&pid).cloned());
        }
        let mut dock = None;
        if let Some((id, slot, _)) = dedicated {
            let pid = route(id).pid;
            remember(pid, Some(slot), self.current_mouse_slot());
            if route(id).paired().is_some() {
                dock = self.hardware.receiver_slots.get(&pid).copied();
            }
        }
        Targets {
            dedicated,
            products,
            identities,
            dock,
        }
    }

    pub(super) fn queue_brightness(&mut self, key: Chord, action: backlight::Action, at: Instant) {
        let targets = self.brightness_targets();
        let lights = self.light_press(key, &Destination::GlobalBrightness(action), at);
        if targets.is_empty() && lights.empty() {
            self.msg = "No available Chroma lighting outputs.".into();
            return;
        }
        let pending = &mut self.shortcuts.levels;
        if pending.waiting.as_ref().is_some_and(|b| {
            b.request.targets != targets || b.start.elapsed() > Duration::from_millis(300)
        }) {
            pending.clear();
        }
        let b = pending.waiting.get_or_insert_with(|| Burst {
            start: Instant::now(),
            keys: BTreeMap::new(),
            lights: Default::default(),
            request: Request {
                targets,
                turns: Turns::default(),
            },
        });
        if b.request.turns.push(action) {
            b.keys.insert(key, action);
            b.lights.push(key, action, lights);
        }
    }
    pub(super) fn flush_brightness(&mut self) {
        if self.pending.is_some() {
            return;
        }
        let Some(b) = self.shortcuts.levels.waiting.take() else {
            return;
        };
        if b.start.elapsed() > Duration::from_millis(300)
            || b.request.targets != self.brightness_targets()
            || !b.keys.iter().all(|(key, action)| {
                self.global_links().iter().any(|l| {
                    l.enabled
                        && l.chord == *key
                        && l.action == Destination::GlobalBrightness(*action)
                })
            })
        {
            return;
        }
        b.lights.flush(self, b.start);
        if b.request.targets.is_empty() {
            return;
        }
        self.send(Job::GlobalBrightness(b.request));
        self.shortcuts.levels.running = self.pending.is_some();
    }
    pub(in crate::ui) fn brightness_received(&mut self) {
        self.shortcuts.levels.running = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::units::Unit;

    #[test]
    fn brightness_burst_binds_each_observed_profile_and_shared_dock() {
        let mut app = App::workspace(&Context::default());
        let keyboard = 0x026c;
        app.online = true;
        app.snap.slot = 2;
        app.pid = DOCK;
        for pid in [DOCK, keyboard] {
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"device", 1));
        }
        let bank = |byte| Slot {
            id: 2,
            label: "Work".into(),
            identity: Some([byte; 16]),
        };
        let directory = |slots| {
            let mut dock = unsynapsed_engine::simulation::dock(slots);
            crate::pairing::Inventory::read(&mut dock).unwrap()
        };
        let mouse = route(DOCK).paired().unwrap() as u8;
        app.hardware
            .receiver_slots
            .insert(DOCK, directory([2, 1, 0, mouse, 0, 255, 255]));
        app.snap.named_slot = Some(bank(7));
        app.switching.observe(keyboard, 2, Some(bank(8)));
        let before = app.brightness_targets();
        assert!(before.dedicated.is_some() && before.products.contains_key(&keyboard));
        app.snap.named_slot = Some(bank(9));
        assert_ne!(app.brightness_targets(), before);
        app.snap.named_slot = Some(bank(7));
        app.switching.observe(keyboard, 2, Some(bank(9)));
        assert_ne!(app.brightness_targets(), before);
        app.switching.observe(keyboard, 2, Some(bank(8)));
        assert_eq!(app.brightness_targets(), before);
        app.hardware
            .receiver_slots
            .insert(DOCK, directory([2, 0, 255, 255, 1, 0, mouse]));
        assert_ne!(app.brightness_targets(), before);
    }

    #[test]
    fn queued_dedicated_brightness_cannot_follow_the_same_pid_after_replug() {
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.snap.slot = 1;
        app.pid = DOCK;
        app.hardware.connected.push(DOCK);
        let first = Unit::new(DOCK, b"dock", 1);
        app.hardware.arrivals.insert(DOCK, first);
        let before = app.brightness_targets();
        assert!(before.dedicated.is_some());
        #[cfg(windows)]
        for owner in [DOCK, route(DOCK).paired().unwrap()] {
            app.hardware
                .owners
                .insert(owner, crate::catalog::dynamic_lighting::Owner::Windows);
            assert!(app.brightness_targets().dedicated.is_none());
            app.hardware.owners.remove(&owner);
        }
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 2));
        assert_ne!(app.brightness_targets(), before);
        app.hardware.arrivals.clear();
        assert!(app.brightness_targets().dedicated.is_none());
    }

    #[test]
    fn queued_brightness_cannot_follow_a_replugged_receiver() {
        let mut app = App::workspace(&Context::default());
        let child = 0x025c;
        app.hardware.connected.push(child);
        app.hardware.radios.insert(child, DOCK);
        assert!(!app.brightness_targets().products.contains_key(&child));
        let first = Unit::new(DOCK, b"receiver", 1);
        app.hardware.arrivals.insert(DOCK, first);
        let before = app.brightness_targets();
        assert_eq!(before.products[&child].0, first);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"receiver", 2));
        assert_ne!(app.brightness_targets(), before);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn queued_brightness_stays_with_the_selected_raptor() {
        use crate::catalog::display::{FAST, Target};
        let mut app = App::workspace(&Context::default());
        let first = Target::from("1-2");
        let second = Target::from("1-3");
        app.hardware.connected.push(FAST);
        app.hardware.raptors.usb = vec![first.clone(), second.clone()];
        app.hardware.raptor = Some(first);
        let before = app.brightness_targets();
        assert!(before.products.contains_key(&FAST));
        app.hardware.raptor = Some(second);
        assert_ne!(app.brightness_targets(), before);
        // An unplug may leave a single stand, or a video-only discovery.
        // Neither allows a shortcut approved for the missing stand.
        app.hardware.raptors.usb.pop();
        app.hardware.arrivals.insert(FAST, before.products[&FAST].0);
        assert!(!app.brightness_targets().products.contains_key(&FAST));
        app.hardware.raptors.usb.clear();
        assert!(!app.brightness_targets().products.contains_key(&FAST));
    }
}
