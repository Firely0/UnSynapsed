use super::*;
use Kind::{Keyboard, Link, Mouse};

fn clip(kind: Kind, colors: &[u8], ms: u64) -> Arc<Animation> {
    let (rows, cols) = match kind {
        Keyboard => (6, 22),
        Mouse => (9, 7),
        Link => (1, 5),
        _ => unreachable!(),
    };
    let frames = colors
        .iter()
        .map(|&red| (Duration::from_millis(ms), vec![[red, 0, 0]; rows * cols]));
    Arc::new(Animation::from_frames(kind, rows, cols, frames).unwrap())
}

fn library(items: &[(&str, Kind, u8)]) -> Library {
    let mut library = Library::default();
    for &(name, kind, red) in items {
        assert!(library.add(name, clip(kind, &[red], 200)));
    }
    library
}

#[test]
fn reload_preserves_only_unchanged_bindings_on_each_canvas_and_client() {
    let feed = Feed::default();
    let original = library(&[("Shield_ON", Keyboard, 2), ("Shield_ON", Mouse, 3)]);
    let weak = Arc::downgrade(original.clip("Shield_ON", Keyboard).unwrap());
    feed.load_library(Arc::new(original));
    let mut game = Session::open(&feed, &testing::registration("Shield", "game")).unwrap();
    let mut other = Session::open(&feed, &testing::registration("Other", "application")).unwrap();
    let send = |s: &mut Session, name| {
        assert_eq!(
            s.command("POST", "/chromasdk/event", &json!({"name":name}))["result"],
            0
        );
    };
    let color = |kind| feed.snapshot().get(kind).map(|p| p.frame.zone(1, 0, 1));
    send(&mut other, "@Idle_Blue");
    send(&mut game, "Shield_ON");
    // A keyboard cooldown used to retain the previous library's animation.
    send(&mut game, "@Idle_Red;hotkeys=W;hotkey_cooldown=9999");
    let reloaded = library(&[("Shield_ON", Keyboard, 2), ("Shield_ON", Mouse, 3)]);
    feed.load_library(Arc::new(reloaded));
    assert!(weak.upgrade().is_none());
    assert_eq!(color(Mouse), Some([3, 0, 0]));
    assert_eq!(color(Link), Some([0, 0, 255]));
    let next = library(&[
        ("Shield_ON", Keyboard, 2),
        ("Shield_ON", Mouse, 4),
        ("Shield_ON", Link, 5),
    ]);
    feed.load_library(Arc::new(next));
    // A changed mouse and newly mapped Link wait for a fresh event.
    assert_eq!(color(Mouse), Some([0, 0, 255]));
    assert_eq!(color(Link), Some([0, 0, 255]));
    send(&mut game, "@ClearHotkeys");
    assert_eq!(color(Keyboard), Some([2, 0, 0]));
    send(&mut game, "Shield_ON");
    assert_eq!(color(Mouse), Some([4, 0, 0]));
    assert_eq!(color(Link), Some([5, 0, 0]));
    feed.load_library(Arc::new(library(&[("Shield_ON", Link, 5)])));
    assert_eq!(color(Keyboard), Some([0, 0, 255]));
    assert_eq!(color(Mouse), Some([0, 0, 255]));
    assert_eq!(color(Link), Some([5, 0, 0]));
    send(&mut game, "Shield_OFF");
    assert_eq!(color(Link), Some([0, 0, 255]));
}

#[test]
fn switching_between_a_preset_and_a_saved_clip_never_restarts_an_active_event() {
    let start = Instant::now();
    let mut e = Events::default();
    let stock = Library::default();
    let custom = library(&[("@Idle_Red", Mouse, 9), ("@Heal", Keyboard, 5)]);
    let visible =
        |e: &Events, bank: &Library, kind| e.track(bank, kind, start).map(|t| t.name.clone());
    assert_eq!(e.fire(&stock, 63, "@Idle_Red", start), 0);
    assert_eq!(e.fire(&stock, 63, "@Heal", start), 0);
    e.reconcile(&stock, &custom, "", start);
    assert_eq!(visible(&e, &custom, Keyboard).as_deref(), Some("@Idle_Red"));
    assert_eq!(visible(&e, &custom, Mouse).as_deref(), Some("@Heal"));
    assert!(!e.visible(&custom, Mouse, start + PRESET_SHOT));
    assert!(e.visible(&custom, Link, start + PRESET_SHOT));
    assert_eq!(e.fire(&custom, 63, "@Idle_Red", start), 0);
    assert_eq!(e.fire(&custom, 63, "@Heal", start), 0);
    e.reconcile(&custom, &stock, "", start);
    assert_eq!(visible(&e, &stock, Keyboard).as_deref(), Some("@Idle_Red"));
    assert!(!e.visible(&stock, Mouse, start + PRESET_SHOT));
    assert!(e.visible(&stock, Link, start + PRESET_SHOT));
}

#[test]
fn unchanged_timing_survives_redecode_and_removed_keyboard_layers_release_the_clock() {
    let mut e = Events::default();
    let make = || {
        let mut library = library(&[("Tint", Keyboard, 12)]);
        assert!(library.add("Slow_ON", clip(Keyboard, &[3, 6], 250)));
        assert!(library.add("Flash", clip(Keyboard, &[1, 2], 200)));
        library
    };
    let a = make();
    let b = make();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for event in [
        "Slow_ON",
        "Flash",
        "Unknown;fallback=Tint_Chroma;hotkeys=Q",
        "@Idle_Blue;hotkeys=W;hotkey_cooldown=3",
    ] {
        assert_eq!(e.fire(&a, 63, event, start), 0);
    }
    let w = 2 * 22 + 3;
    let q = 2 * 22 + 2;
    e.reconcile(&a, &b, "", at(225));
    assert_eq!(e.hotkeys.sample(at(225)).unwrap()[q], Some([12, 0, 0]));
    let mut c = Library::default();
    assert!(c.add("Slow_ON", clip(Keyboard, &[3, 6], 250)));
    assert!(c.add("Tint", clip(Keyboard, &[13], 200)));
    e.reconcile(&b, &c, "", at(300));
    // Flash advanced once at 200 ms. The underlying loop resumes at
    // frame 1 with its original 500 ms deadline and no hidden advances.
    let keys = e.hotkeys.sample(at(300)).unwrap();
    assert_eq!(keys[q], None);
    assert_eq!(keys[w], Some([0, 0, 255]));
    let track = e.track(&c, Keyboard, at(300)).unwrap();
    assert_eq!(track.start, start);
    assert_eq!(
        track.picture(&c, Keyboard, at(300)).unwrap().zone(0, 0, 1),
        [6, 0, 0]
    );
    assert!(e.hotkeys.sample(at(749)).is_some());
    assert!(e.hotkeys.sample(at(750)).is_none());
    // A timing-only change is a new binding. Until retrigger the
    // remaining cooldown is frozen, with no old clip retained.
    let mut d = Library::default();
    assert!(d.add("Slow_ON", clip(Keyboard, &[3, 6], 500)));
    e.reconcile(&c, &d, "", at(600));
    assert!(!e.visible(&d, Keyboard, at(600)));
    assert!(e.hotkeys.sample(at(5000)).is_some());
    assert_eq!(e.fire(&d, 63, "Slow_ON", at(5000)), 0);
    assert!(e.hotkeys.sample(at(5499)).is_some());
    assert!(e.hotkeys.sample(at(5500)).is_none());
}

#[test]
fn adding_a_custom_rain_loop_cannot_hide_the_builtin_stop_event() {
    let mut e = Events::default();
    let now = Instant::now();
    let stock = Library::default();
    let custom = library(&[("@InRain_ON", Mouse, 1)]);
    assert_eq!(e.fire(&stock, 63, "@Rain_ON", now), 0);
    e.reconcile(&stock, &custom, "", now);
    assert!(e.visible(&custom, Keyboard, now));
    assert_eq!(e.fire(&custom, 63, "@InRain_ON", now), 0);
    assert_eq!(e.fire(&custom, 63, "@InRain_OFF", now), 0);
    assert!(e.loops.is_empty());
}
