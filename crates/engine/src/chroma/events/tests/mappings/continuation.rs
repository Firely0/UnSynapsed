use super::*;
use Kind::{Keyboard, Link};

fn interrupt(target: &str) -> Action {
    let mut action = instruction(KEYBOARD, Mode::Once, target, 0, "alerts");
    action.playback.resume_previous = true;
    action
}

struct Nested {
    bank: Library,
    events: Events,
    start: Instant,
}

impl Nested {
    fn new() -> Self {
        let mut bank = Library::default();
        for (name, kind, rows, cols, values) in [
            ("Idle_ON", Keyboard, 6, 22, vec![10, 20]),
            ("Shot", Keyboard, 6, 22, vec![30, 40]),
            ("Shot", Link, 1, 5, vec![41, 42, 43]),
            ("First", Keyboard, 6, 22, vec![60, 70]),
            ("Second", Keyboard, 6, 22, vec![90]),
        ] {
            let frames = values
                .into_iter()
                .map(|v| (Duration::from_millis(100), vec![[v, 0, 0]; rows * cols]));
            let clip = Animation::from_frames(kind, rows, cols, frames).unwrap();
            assert!(bank.add(name, Arc::new(clip)));
        }
        bank.mappings = vec![
            mapped("A", vec![interrupt("First")]),
            mapped("B", vec![interrupt("Second")]),
            mapped(
                "DropA",
                vec![instruction(KEYBOARD, Mode::Stop, "First", 0, "")],
            ),
            mapped(
                "DropB",
                vec![instruction(KEYBOARD, Mode::Stop, "Second", 0, "")],
            ),
            mapped(
                "Both",
                vec![instruction(KEYBOARD, Mode::StopCategory, "alerts", 0, "")],
            ),
            mapped(
                "Extra",
                vec![action(LINK, "@Idle_Red"), interrupt("Second")],
            ),
        ]
        .into();
        assert!(commands::valid_mappings(bank.mappings()));
        let mut s = Self {
            bank,
            events: Events::default(),
            start: Instant::now(),
        };
        s.send(0, "Idle_ON");
        s.send(20, "Shot");
        s.send(70, "A");
        s.send(150, "B");
        s
    }

    fn at(&self, ms: u64) -> Instant {
        self.start + Duration::from_millis(ms)
    }

    fn send(&mut self, ms: u64, name: &str) {
        assert_eq!(
            self.events
                .fire_for(&self.bank, "Quest", BOTH, name, self.at(ms)),
            0,
            "{name}"
        );
    }

    fn color(&self, kind: Kind, ms: u64) -> Option<u8> {
        let now = self.at(ms);
        let track = self.events.track(&self.bank, kind, now)?;
        Some(track.picture(&self.bank, kind, now)?.plane()?.2[0][0])
    }

    fn check(&self, expected: &[(u64, u8)]) {
        for &(ms, color) in expected {
            assert_eq!(self.color(Keyboard, ms), Some(color), "at {ms} ms");
        }
    }
}

#[test]
fn nested_interruptions_preserve_positions_and_count_only_visible_keyboard_advances() {
    let mut s = Nested::new();
    s.send(160, "@Idle_Green;hotkeys=W;hotkey_cooldown=5");
    s.check(&[
        (160, 90),
        (249, 90),
        (250, 60),
        (269, 60),
        (270, 70),
        (369, 70),
        (370, 30),
        (419, 30),
        (420, 40),
        (519, 40),
        (520, 10),
        (600, 20),
    ]);
    assert_eq!(s.color(Link, 160), Some(42));
    assert_eq!(s.color(Link, 319), Some(43));
    assert_eq!(s.color(Link, 320), None);
    assert!(s.events.hotkeys.sample(s.at(519)).is_some());
    assert!(s.events.hotkeys.sample(s.at(520)).is_none());
}

#[test]
fn stopping_inner_outer_or_both_releases_only_the_unspent_pause() {
    let mut s = Nested::new();
    s.send(190, "DropA");
    s.check(&[(249, 90), (250, 30), (300, 40), (400, 10)]);
    let mut s = Nested::new();
    s.send(190, "DropB");
    s.check(&[(190, 60), (210, 70), (310, 30), (360, 40), (460, 10)]);
    let mut s = Nested::new();
    s.send(190, "Both");
    s.check(&[(190, 30), (239, 30), (240, 40), (340, 10), (420, 20)]);
    let mut s = Nested::new();
    s.send(190, "Second");
    s.check(&[(190, 90), (290, 20), (320, 10)]);
}

#[test]
fn library_edits_release_a_suspended_shot_without_borrowing_the_new_clip_clock() {
    let mut s = Nested::new();
    let mut next = s.bank.clone();
    next.clips.remove("First");
    let position = s.at(190);
    s.events.reconcile(&s.bank, &next, "Quest", position);
    s.bank = next;
    s.check(&[(249, 90), (250, 30), (300, 40), (400, 10)]);
}

#[test]
fn interruption_limit_is_atomic_and_expired_layers_are_reclaimed() {
    let mut s = Nested::new();
    for _ in 0..6 {
        s.send(160, "B");
    }
    assert_eq!(s.events.shots.len(), 9);
    assert_eq!(
        s.events
            .fire_for(&s.bank, "Quest", BOTH, "Extra", s.at(160)),
        8
    );
    assert!(s.events.idle.is_empty());
    assert_eq!(s.events.shots.len(), 9);
    s.send(1500, "Extra");
    assert_eq!(s.events.shots.len(), 1);
    assert_eq!(s.events.idle.len(), 1);
    let mut wrong = interrupt("First");
    wrong.playback.mode = Mode::Loop;
    assert!(!commands::valid_mappings(&[mapped("Invalid", vec![wrong])]));
}
