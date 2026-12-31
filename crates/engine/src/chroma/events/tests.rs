use super::*;
use crate::chroma::{api::Session, testing};
use serde_json::json;

mod mappings;
mod reload;
mod wheels;

#[test]
fn signals_are_case_sensitive_scoped_and_inert_when_unknown() {
    let feed = Feed::default();
    let mut info = testing::registration("Adventure", "game");
    info["device_supported"] = json!(["mouse"]);
    let mut s = Session::open(&feed, &info).unwrap();
    let fire = |s: &mut Session, name: &str| {
        s.command("POST", "/chromasdk/event", &json!({"name":name}))["result"]
            .as_i64()
            .unwrap()
    };
    for name in [
        "@heal",
        "@Heal_Haptic",
        "@MadeUp",
        "@Idle_red",
        "@Heal_Haptic;fallback=@Heal",
    ] {
        assert_eq!(fire(&mut s, name), 1168, "{name}");
    }
    for name in [
        "",
        "x/y",
        "@Heal;cmd=open",
        "@Idle_Red;hotkeys=Q",
        "@Idle_Red;hotkey_cooldown=3",
        "health;fallback=../X",
        "@Heal;fallback=a;fallback=b",
    ] {
        assert_eq!(fire(&mut s, name), 87);
    }
    assert!(!feed.snapshot().active());
    assert_eq!(fire(&mut s, "HealthChanged;fallback=@Idle_Red"), 0);
    let mouse = || {
        feed.snapshot()
            .get(Kind::Mouse)
            .unwrap()
            .frame
            .zone(1, 0, 1)
    };
    assert_eq!(mouse(), [255, 0, 0]);
    assert!(feed.snapshot().get(Kind::Keyboard).is_none());
    s.command("PUT", "/chromasdk/mouse", &testing::color(0xff00));
    assert_eq!(mouse(), [0, 255, 0]);
    drop(s);
    assert!(!feed.snapshot().active());
}

#[test]
fn one_shots_yield_to_loops_and_stopping_a_loop_restores_idle() {
    let mut e = Events::default();
    let bank = Library::default();
    let now = Instant::now();
    let color = |e: &Events, t: Duration| {
        let mut frames = BTreeMap::new();
        e.overlay(&bank, now + t, 1, 63, &mut frames);
        assert_eq!(frames.len(), 6);
        frames[&Address(Kind::Headset, None)].frame.zone(1, 0, 1)
    };
    let send = |e: &mut Events, name| assert_eq!(e.fire(&bank, 63, name, now), 0);
    send(&mut e, "@Idle_Blue");
    send(&mut e, "@PoisonDamage_ON_Chroma");
    let green = color(&e, Duration::from_secs(1));
    assert!(green[1] > green[0]);
    send(&mut e, "@DamageNormal_Chroma");
    assert_eq!(color(&e, Duration::ZERO), [255, 0, 7]);
    assert_eq!(color(&e, Duration::from_secs(1)), green);
    send(&mut e, "@PoisonDamage_OFF");
    assert_eq!(color(&e, Duration::from_secs(1)), [0, 0, 255]);
}

#[test]
fn refueling_accepts_the_lighting_alias_only() {
    let bank = Library::default();
    let now = Instant::now();
    let mut e = Events::default();
    assert_eq!(e.fire(&bank, 63, "@PutGas_Haptic", now), 1168);
    assert!(e.shots.is_empty());
    for name in ["@PutGas", "@PutGas_Chroma"] {
        assert_eq!(e.fire(&bank, 63, name, now), 0);
        let mut frames = BTreeMap::new();
        e.overlay(&bank, now, 1, 63, &mut frames);
        assert_eq!(frames.len(), 6);
        assert!(!e.visible(&bank, Kind::Mouse, now + PRESET_SHOT));
    }
    assert_eq!(e.shots.len(), 1);
}

#[test]
fn saved_shots_and_idle_replace_only_overlapping_classes() {
    use Kind::{Keyboard, Link, Mouse};
    let mut bank = Library::default();
    let mut e = Events::default();
    for (name, kind, rows, cols, ms) in [
        ("@Idle_Custom", Link, 1, 5, 100),
        ("Impact", Keyboard, 6, 22, 250),
        ("Impact", Link, 1, 5, 400),
        ("Pointer", Mouse, 9, 7, 200),
        ("Flash", Link, 1, 5, 50),
    ] {
        let clip = Animation::from_frames(
            kind,
            rows,
            cols,
            [1, 2].map(|r| (Duration::from_millis(ms), vec![[r, 0, 0]; rows * cols])),
        )
        .unwrap();
        assert!(bank.add(name, Arc::new(clip)));
    }
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let send = |e: &mut Events, ms, name| assert_eq!(e.fire(&bank, 63, name, at(ms)), 0);
    send(&mut e, 0, "@Idle_Blue");
    send(&mut e, 0, "@Idle_Custom");
    send(&mut e, 0, "Impact");
    send(&mut e, 0, "@Idle_Red;hotkeys=W;hotkey_cooldown=1");
    send(&mut e, 50, "Pointer");
    send(&mut e, 100, "Flash");
    let names =
        |ms| [Keyboard, Mouse, Link].map(|k| e.track(&bank, k, at(ms)).unwrap().name.as_str());
    assert_eq!(names(100), ["Impact", "Pointer", "Flash"]);
    // Replacing Impact on Link leaves its keyboard clock untouched.
    // The old Link shot stays replaced even when Flash ends sooner.
    assert_eq!(names(200), ["Impact", "Pointer", "@Idle_Custom"]);
    assert!(e.hotkeys.sample(at(249)).is_some());
    assert!(e.hotkeys.sample(at(250)).is_none());
    assert_eq!(names(450), ["Impact", "@Idle_Blue", "@Idle_Custom"]);
    assert_eq!(names(500), ["@Idle_Blue", "@Idle_Blue", "@Idle_Custom"]);
    send(&mut e, 600, "@Idle_Green");
    assert_eq!(e.idle.len(), 1);
    send(&mut e, 600, "@Heal");
    assert_eq!(e.shots.len(), 1);
}

#[test]
fn later_model_paint_only_exempts_its_targets_from_existing_events() {
    use crate::catalog::PRODUCTS;
    let feed = Feed::default();
    let mut s = Session::open(&feed, &testing::registration("Model", "game")).unwrap();
    let post = |s: &mut Session, name| {
        assert_eq!(
            s.command("POST", "/chromasdk/event", &json!({"name":name}))["result"],
            0
        );
    };
    let rgb = |pid| {
        feed.snapshot()
            .product(&PRODUCTS[&pid])
            .unwrap()
            .frame
            .zone(1, 0, 1)
    };
    let model = "/chromasdk/devid=2EA1BB63-CA28-428D-9F06-196B88330BBB";
    post(&mut s, "@Idle_Red");
    let stored = s.command("POST", model, &testing::color(0xff00));
    assert_eq!(rgb(0x0203), [255, 0, 0]);
    assert_eq!(s.command("PUT", "/chromasdk/effect", &stored)["result"], 0);
    assert_eq!(rgb(0x0203), [0, 255, 0]);
    assert_eq!(rgb(0x0227), [255, 0, 0]);
    post(&mut s, "@Focus_ON");
    assert_ne!(rgb(0x0203), [0, 255, 0]);
    post(&mut s, "@Focus_OFF");
    assert_eq!(rgb(0x0203), [0, 255, 0]);
    assert_eq!(rgb(0x0227), [255, 0, 0]);
    post(&mut s, "@Idle_Blue");
    assert_eq!(rgb(0x0203), [0, 0, 255]);
    let blade = "/chromasdk/devid=F2BEDFAF-A0FE-4651-9D41-B6CE603A3DDD";
    assert_eq!(s.command("PUT", blade, &testing::color(5))["result"], 0);
    for pid in [0x020f, 0x0224] {
        assert_eq!(rgb(pid), [5, 0, 0]);
    }
    assert_eq!(rgb(0x0203), [0, 0, 255]);
    assert_eq!(
        s.command("PUT", "/chromasdk/keyboard", &testing::color(6))["result"],
        0
    );
    for pid in [0x0203, 0x0227, 0x020f, 0x0224] {
        assert_eq!(rgb(pid), [6, 0, 0]);
    }
    assert_eq!(rgb(0x0043), [0, 0, 255]);
}

#[test]
fn expired_effects_and_hotkeys_leave_room_for_another_keyboard_background() {
    let feed = Feed::default();
    let mut info = testing::registration("Base", "application");
    info["device_supported"] = json!(["keyboard"]);
    let base = Session::open(&feed, &info).unwrap();
    let mut game = Session::open(&feed, &testing::registration("Game", "game")).unwrap();
    let active = || feed.state().status_for(base.id).unwrap().0;
    let mut fire = |name| {
        assert_eq!(
            game.command("POST", "/chromasdk/event", &json!({"name":name}))["result"],
            0
        );
    };
    fire("@Idle_Blue;hotkeys=W");
    assert!(active());
    fire("@Focus_ON");
    assert!(!active());
    fire("@Focus_OFF");
    assert!(active());
    fire("@Heal");
    assert!(!active());
    feed.state()
        .clients
        .get_mut(&game.id)
        .unwrap()
        .events
        .shots
        .first_mut()
        .unwrap()
        .start -= Duration::from_secs(1);
    assert!(active());
}

#[test]
fn stopping_a_saved_event_cannot_reveal_an_unregistered_class() {
    let mut e = Events::default();
    let mut bank = Library::default();
    let clip = Animation::from_frames(
        Kind::Link,
        1,
        5,
        [(Duration::from_secs(1), vec![[1, 2, 3]; 5])],
    )
    .unwrap();
    assert!(bank.add("Saved_ON", Arc::new(clip)));
    let now = Instant::now();
    for event in ["Saved_ON", "Saved_OFF", "Saved_OFF_Chroma"] {
        assert_eq!(e.fire(&bank, Kind::Keyboard.bit(), event, now), 1168);
    }
    assert_eq!(
        e.fire(
            &bank,
            Kind::Keyboard.bit(),
            "Saved_OFF;fallback=@Idle_Red",
            now
        ),
        0
    );
    assert!(e.visible(&bank, Kind::Keyboard, now));
    assert_eq!(e.fire(&bank, Kind::Link.bit(), "Saved_OFF", now), 0);
}

#[test]
fn hotkeys_overlay_existing_lighting_for_the_specified_number_of_frames() {
    let mut e = Events::default();
    let bank = Library::default();
    let start = Instant::now();
    let send = |e: &mut Events, name| assert_eq!(e.fire(&bank, 63, name, start), 0);
    send(&mut e, "@Idle_Blue");
    send(&mut e, "@Idle_Green;hotkeys=W,a,S,d");
    send(&mut e, "@Idle_Red;hotkey_cooldown=30;hotkeys=w,unknown");
    let w = 2 * 22 + 3;
    let a = 3 * 22 + 2;
    let colors = e
        .hotkeys
        .sample(start + Duration::from_millis(999))
        .unwrap();
    assert_eq!(colors[w], Some([255, 0, 0]));
    assert_eq!(colors[a], Some([0, 255, 0]));
    assert_eq!(colors.iter().flatten().count(), 4);
    assert_eq!(
        e.hotkeys.sample(start + Duration::from_secs(1)).unwrap()[w],
        None
    );
    send(&mut e, "@Idle_Green;hotkeys=A;hotkey_cooldown=0");
    assert_eq!(e.hotkeys.sample(start).unwrap()[a], None);
    send(&mut e, "@ClearHotkeys");
    assert!(e.hotkeys.sample(start).is_none());
}

#[test]
fn configuration_hotkeys_mask_only_the_named_keys_including_black() {
    let feed = Feed::default();
    let mut session = Session::open(&feed, &testing::registration("Health", "game")).unwrap();
    let mut send = |name: &str| {
        assert_eq!(
            session.command("POST", "/chromasdk/event", &json!({"name":name}))["result"],
            0,
            "{name}"
        );
    };
    let layout = crate::studio::layout::find(0x0227, 1).unwrap();
    let key = |hid| {
        let index = layout
            .cells
            .iter()
            .position(|c| c.key == Some(hid))
            .unwrap();
        feed.snapshot()
            .get(Kind::Keyboard)
            .unwrap()
            .frame
            .cell(layout, &layout.cells[index], index)
    };

    send("@Idle_Blue");
    send("@Red_Solid_Chroma;hotkeys=W,A,S,D");
    send("Health;hotkeys=F1,F2;fallback=@Green_Solid_Chroma");
    send("@Idle_Black;hotkeys=f2,F3");
    // USB keyboard usages for W, A, S, D and the first four function keys.
    let [f1, f2, f3, f4] = [58, 59, 60, 61];
    for hid in [26, 4, 22, 7] {
        assert_eq!(key(hid), [255, 0, 0]);
    }
    assert_eq!(key(f1), [0, 255, 0]);
    assert_eq!(key(f2), [0; 3]);
    assert_eq!(key(f3), [0; 3]);
    assert_eq!(key(f4), [0, 0, 255]);
    let snapshot = feed.snapshot();
    let mouse = snapshot.get(Kind::Mouse).unwrap();
    assert_eq!(mouse.frame.zone(1, 0, 1), [0, 0, 255]);

    send("@Idle_Yellow");
    send("@Idle_Black;hotkey_cooldown=0;hotkeys=F2");
    assert_eq!(key(f2), [255, 255, 0]);
    assert_eq!(key(f3), [0; 3]);
    send("@ClearHotkeys");
    assert_eq!(key(f3), [255, 255, 0]);
}

#[test]
fn variable_length_keyboard_frames_count_only_while_visible() {
    let mut e = Events::default();
    let mut bank = Library::default();
    for (name, times) in [("Slow_ON", [250, 750]), ("Shot", [400, 800])] {
        let clip = Animation::from_frames(
            Kind::Keyboard,
            6,
            22,
            times.map(|ms| (Duration::from_millis(ms), vec![[1, 2, 3]; 132])),
        )
        .unwrap();
        assert!(bank.add(name, Arc::new(clip)));
    }
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let send = |e: &mut Events, ms, name| assert_eq!(e.fire(&bank, 63, name, at(ms)), 0);
    let lit = |e: &Events, ms| e.hotkeys.sample(at(ms)).is_some();
    send(&mut e, 0, "Slow_ON");
    send(&mut e, 0, "Shot");
    send(&mut e, 0, "@Idle_Red;hotkeys=W;hotkey_cooldown=3");
    // The hidden loop advances at 250 ms and wraps at 1000 ms. The
    // visible frames change at 400 ms, 1200 ms and finally 1250 ms.
    assert!(lit(&e, 1100));
    send(&mut e, 1100, "@Idle_Green");
    assert!(lit(&e, 1200));
    assert!(lit(&e, 1249));
    assert!(!lit(&e, 1250));
    send(&mut e, 1250, "@Idle_Red;hotkeys=W;hotkey_cooldown=2");
    assert!(lit(&e, 2249));
    assert!(!lit(&e, 2250));
    // Large jumps skip whole loops without enumerating frames.
    send(&mut e, 2250, "@Idle_Red;hotkeys=W;hotkey_cooldown=200000");
    assert!(lit(&e, 100002249));
    assert!(!lit(&e, 100002250));

    // A one-shot without a base freezes after its last frame.
    let mut e = Events::default();
    send(&mut e, 0, "Shot");
    send(&mut e, 0, "@Idle_Red;hotkeys=W;hotkey_cooldown=2");
    assert!(lit(&e, 60000));
    send(&mut e, 60000, "@Idle_Blue");
    assert!(lit(&e, 60033));
    assert!(!lit(&e, 60034));
}

#[test]
fn only_successful_keyboard_publications_consume_frozen_hotkeys() {
    let feed = Feed::default();
    let mut s = Session::open(&feed, &testing::registration("Runtime", "game")).unwrap();
    let id = s.id;
    let later = Instant::now() + Duration::from_secs(3600);
    let lit = || {
        feed.state().clients[&id]
            .events
            .hotkeys
            .sample(later)
            .is_some()
    };
    let keys = json!({"name":"@Idle_Red;hotkeys=Q;hotkey_cooldown=2"});
    assert_eq!(s.command("POST", "/chromasdk/event", &keys)["result"], 0);
    assert!(lit()); // No keyboard animation is advancing.
    feed.load_library(Arc::new(Library::default()));
    assert!(lit()); // Discovering an empty local library changes nothing.
    let invalid_frame = json!({"name":"@Idle_Blue"});
    let saved = s.command("POST", "/chromasdk/keyboard", &testing::color(1));
    assert_eq!(saved["result"], 0);
    assert_eq!(
        s.command("PUT", "/chromasdk/mouse", &testing::color(2))["result"],
        0
    );
    assert_eq!(
        s.command("PUT", "/chromasdk/keyboard", &invalid_frame)["result"],
        87
    );
    assert!(lit());
    assert_eq!(s.command("PUT", "/chromasdk/effect", &saved)["result"], 0);
    assert!(lit());
    assert_eq!(
        s.command("PUT", "/chromasdk/keyboard", &testing::color(3))["result"],
        0
    );
    assert!(!lit());

    // One Blade publication covers multiple models, but counts once.
    let blade = "/chromasdk/devid=F2BEDFAF-A0FE-4651-9D41-B6CE603A3DDD";
    assert_eq!(s.command("POST", "/chromasdk/event", &keys)["result"], 0);
    for visible in [true, false] {
        assert_eq!(s.command("PUT", blade, &testing::color(5))["result"], 0);
        assert_eq!(lit(), visible);
    }
    let idle = json!({"name":"@Idle_Blue"});
    assert_eq!(s.command("POST", "/chromasdk/event", &idle)["result"], 0);
    assert_eq!(s.command("POST", "/chromasdk/event", &keys)["result"], 0);
    assert_eq!(s.command("PUT", blade, &testing::color(5))["result"], 0);
    assert!(!lit()); // The class clock continues on the other keyboards.
}

#[test]
fn a_user_loop_with_an_idle_prefix_still_honors_its_stop_event() {
    let mut library = Library::default();
    let clip = Animation::from_frames(
        Kind::Mouse,
        9,
        7,
        [(Duration::from_millis(100), vec![[4, 1, 2]; 63])],
    )
    .unwrap();
    let clip = Arc::new(clip);
    assert!(library.add("@Idle_Custom_ON", clip.clone()));
    assert!(library.add("@InRain_ON", clip));
    assert!(!clip_name(&format!("{}_ON", "a".repeat(125))));
    assert!(clip_name(&format!("{}_ON", "a".repeat(124))));
    let mut events = Events::default();
    let now = Instant::now();
    for (event, visible) in [
        ("@Idle_Red", "@Idle_Red"),
        ("@Idle_Custom_ON", "@Idle_Custom_ON"),
        ("@Idle_Custom_OFF", "@Idle_Red"),
        ("@InRain_ON", "@InRain_ON"),
        ("@InRain_OFF", "@Idle_Red"),
    ] {
        assert_eq!(events.fire(&library, Kind::Mouse.bit(), event, now), 0);
        assert_eq!(
            events.track(&library, Kind::Mouse, now).unwrap().name,
            visible
        );
    }
}

#[test]
fn clips_are_grouped_by_name_and_kind_with_independent_clocks() {
    let mut e = Events::default();
    let mut bank = Library::default();
    let start = Instant::now();
    for (kind, ms) in [(Kind::Link, 500), (Kind::Headset, 125)] {
        let clip = Arc::new(
            Animation::from_frames(
                kind,
                1,
                5,
                [1, 2].map(|v| (Duration::from_millis(ms), vec![[v, 5, 9]; 5])),
            )
            .unwrap(),
        );
        assert!(!bank.add("file/name", clip.clone()));
        assert!(bank.add("Speed_ON", clip.clone()));
        assert!(!bank.add("Speed_ON", clip));
    }
    assert_eq!(e.fire(&bank, 63, "Speed_ON", start), 0);
    let mut frames = BTreeMap::new();
    e.overlay(
        &bank,
        start + Duration::from_millis(400),
        1,
        63,
        &mut frames,
    );
    assert_eq!(frames.len(), 2);
    assert_eq!(
        frames[&Address(Kind::Headset, None)].frame.zone(0, 0, 1),
        [2, 5, 9]
    );
    assert_eq!(
        frames[&Address(Kind::Link, None)].frame.zone(0, 0, 1),
        [1, 5, 9]
    );
    assert_eq!(e.fire(&bank, 63, "Speed_OFF", start), 0);
    frames.clear();
    e.overlay(&bank, start, 1, 63, &mut frames);
    assert!(frames.is_empty());
}

#[test]
fn local_preview_has_one_owner_and_cannot_outlive_the_permission_or_service() {
    let feed = Feed::default();
    let clip = Arc::new(
        Animation::from_frames(
            Kind::Link,
            1,
            5,
            [(Duration::from_millis(100), vec![[34, 25, 21]; 5])],
        )
        .unwrap(),
    );
    let first = feed.generation();
    assert_eq!(first, None);
    assert!(feed.audition(clip.clone()).is_none());
    {
        let mut s = feed.state();
        s.listening = true;
        s.generation = 3;
    }
    feed.configure(
        crate::chroma::Inventory::classes(Kind::Keyboard.bit()),
        &Default::default(),
    );
    assert!(feed.audition(clip.clone()).is_none());
    feed.configure(
        crate::chroma::Inventory::classes(Kind::Link.bit()),
        &Default::default(),
    );
    let mut game = Session::open(&feed, &testing::registration("Game", "game")).unwrap();
    game.command("PUT", "/chromasdk/chromalink", &testing::color(1));
    let old = feed.audition(clip.clone()).unwrap();
    let current = feed.audition(clip.clone()).unwrap();
    assert!(!old.status().0);
    drop(old);
    assert!(current.status().0);
    let owner = || feed.snapshot_for(3).unwrap().get(Kind::Link).unwrap().owner;
    assert_eq!(owner(), current.1);
    feed.warn(current.1, "rejected".into());
    assert_eq!(current.status(), (true, Some("rejected".into())));
    feed.state().preview.as_mut().unwrap().start -= Duration::from_secs(11);
    assert_eq!(owner(), game.id);
    let active = feed.audition(clip).unwrap();
    feed.configure(crate::chroma::Inventory::classes(0), &Default::default());
    assert!(!active.status().0);
    assert_eq!(owner(), game.id);
    feed.state().generation += 1;
    assert!(feed.snapshot_for(3).is_none());
    assert_eq!(feed.generation(), Some(4));
    feed.state().listening = false;
    assert!(feed.snapshot_for(4).is_none());
}
