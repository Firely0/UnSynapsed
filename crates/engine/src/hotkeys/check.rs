//! Local shortcut receipt test. Consume the existing registered shortcut
//! queue only. Never request a grant, create output, resolve the target,
//! or turn a test notification into an action.
use super::*;

pub struct Tester {
    epoch: std::sync::Weak<()>,
    keys: BTreeSet<Chord>,
    received: Option<Chord>,
}

impl Tester {
    pub fn start(registry: &mut Registry, proposed: impl Iterator<Item = Chord>) -> Option<Self> {
        if registry.overflowed() || registry.input.is_none() {
            return None;
        }
        let keys: BTreeSet<_> = proposed
            .filter(|&key| key.valid() && registry.registered(key))
            .collect();
        if keys.is_empty() {
            return None;
        }
        registry.discard_pending();
        Some(Self {
            epoch: Arc::downgrade(&registry.hold_epoch),
            keys,
            received: None,
        })
    }

    pub fn keys(&self) -> &BTreeSet<Chord> {
        &self.keys
    }

    pub fn received(&self) -> Option<Chord> {
        self.received
    }

    fn current(&self, registry: &Registry) -> bool {
        self.epoch
            .upgrade()
            .is_some_and(|token| Arc::ptr_eq(&token, &registry.hold_epoch))
            && !registry.overflowed()
            && self.keys.iter().all(|&key| registry.registered(key))
    }

    /// Return false when the original registration ended, changed or
    /// overflowed. The caller must stop testing and discard pending edges.
    pub fn poll(&mut self, registry: &mut Registry) -> bool {
        if !self.current(registry) {
            return false;
        }
        for _ in 0..PRESS_CAPACITY {
            let Some(press) = registry.poll_press() else {
                break;
            };
            if self.keys.contains(&base_chord(press.key, &registry.mouse)) {
                self.received = Some(press.key);
            }
        }
        self.current(registry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(key: Chord, at: Instant) -> Press {
        Press {
            key,
            at: at.into(),
            window: None,
            #[cfg(target_os = "macos")]
            mouse_app: None,
        }
    }

    #[test]
    fn testing_drains_only_the_registered_listener_and_never_replays_a_press() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let denied = Chord {
            usage: 105,
            mods: 0,
        };
        let other = Chord {
            usage: 106,
            mods: 0,
        };
        let (tx, rx) = mpsc::sync_channel(PRESS_CAPACITY);
        let mut registry = Registry {
            requested: [key, denied, other].into(),
            errors: [(denied, "denied".into())].into(),
            input: Some(rx),
            ..Default::default()
        };
        assert!(Tester::start(&mut registry, [denied].into_iter()).is_none());
        tx.send(notification(key, Instant::now())).unwrap();
        let mut test = Tester::start(&mut registry, [key, denied].into_iter()).unwrap();
        assert_eq!(test.keys(), &[key].into());
        let cutoff = registry.discarded_through.unwrap();
        let now = cutoff + Duration::from_millis(1);
        for (key, at) in [(key, cutoff), (denied, now), (other, now)] {
            tx.send(notification(key, at)).unwrap();
        }
        assert!(test.poll(&mut registry));
        assert_eq!(test.received(), None);
        tx.send(notification(key, now)).unwrap();
        assert!(test.poll(&mut registry));
        assert_eq!(test.received(), Some(key));
        assert!(registry.poll().is_none());
        registry.discard_pending();
        tx.send(notification(key, cutoff)).unwrap();
        assert!(!test.poll(&mut registry));
        assert!(registry.poll().is_none());
        assert!(registry.registered(key));
        assert!(!registry.registered(denied));
    }

    #[test]
    fn a_changed_grant_or_restarted_listener_ends_the_test_even_for_the_same_key() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let mut registry = Registry {
            requested: [key].into(),
            mouse: [key].into(),
            ..Default::default()
        };
        let (events, input) = registry.channel(&Wake::default());
        registry.input = Some(input);
        let mut test = Tester::start(&mut registry, [key].into_iter()).unwrap();
        let held = Chord { mods: 2, ..key };
        events.offer(notification(
            held,
            Instant::now() + Duration::from_millis(1),
        ));
        assert!(test.poll(&mut registry));
        assert_eq!(test.received(), Some(held));
        registry.errors.insert(key, "revoked".into());
        assert!(!test.poll(&mut registry));
        registry.retire_input();
        registry.errors.clear();
        let (_events, input) = registry.channel(&Wake::default());
        registry.input = Some(input);
        assert!(registry.registered(key));
        assert!(!test.poll(&mut registry));
        let mut next = Tester::start(&mut registry, [key].into_iter()).unwrap();
        registry.overflow.store(true, Ordering::Release);
        assert!(!next.poll(&mut registry));
    }
}
