use super::*;
use commands::{Action, Mapping, Operation, Source};
use playback::{Mode, Playback};

mod ownership;

const KEYBOARD: u8 = Kind::Keyboard.bit();
const MOUSE: u8 = Kind::Mouse.bit();
const LINK: u8 = Kind::Link.bit();
const ROAD: &str = "@LeftWheel_Asphalt";
const GRASS: &str = "@LeftWheel_Grass";
const WATER: &str = "@RightWheel_Water";
const MUD: &str = "@LeftWheel_Mud";

fn action(mask: u8, name: &str, mode: Mode) -> Action {
    Action {
        classes: mask,
        target: name.to_owned(),
        playback: Playback {
            mode,
            ..Playback::default()
        },
    }
}

fn map(event: &str, actions: Vec<Action>) -> Mapping {
    Mapping {
        title: "Race".into(),
        event: event.into(),
        actions,
        ..Mapping::default()
    }
}

fn link_clip() -> Arc<Animation> {
    Arc::new(
        Animation::from_frames(
            Kind::Link,
            1,
            5,
            [(Duration::from_millis(100), vec![[2, 7, 12]; 5])],
        )
        .unwrap(),
    )
}

fn mask(events: &Events, name: &str) -> u8 {
    events
        .loops
        .iter()
        .filter(|t| t.name == name)
        .fold(0, |mask, t| mask | t.kinds)
}

#[test]
fn exact_names_loop_on_all_canvases_and_repeat_without_a_restart() {
    let bank = Library::default();
    let start = Instant::now();
    let later = start + Duration::from_millis(1234);
    for side in ["Left", "Right"] {
        for surface in [
            "Asphalt", "Grass", "Gravel", "Ice", "Mud", "Sand", "Snow", "Water",
        ] {
            let name = format!("@{side}Wheel_{surface}");
            let mut events = Events::default();
            for wrong in [
                format!("{name}_Haptic"),
                format!("{name}_OFF"),
                format!("{name}_Chroma_Chroma"),
                name.to_lowercase(),
                name[1..].to_string(),
            ] {
                assert_eq!(events.fire(&bank, 63, &wrong, start), 1168, "{wrong}");
            }
            assert!(events.loops.is_empty() && events.shots.is_empty());
            assert_eq!(events.fire(&bank, 63, &name, start), 0);
            let before = events.picture(&bank, Kind::Link, later).unwrap().1;
            assert_eq!(events.fire(&bank, 63, &format!("{name}_Chroma"), later), 0);
            assert!(events.shots.is_empty());
            assert_eq!(events.loops.len(), 1);
            assert_eq!(events.loops[0].start, start);
            for kind in Kind::ALL {
                let (track, _) = events.picture(&bank, kind, later).unwrap();
                assert_eq!(track.name, name);
                assert_eq!(track.playback.mode, Mode::Loop);
            }
            let after = events.picture(&bank, Kind::Link, later).unwrap().1;
            assert_eq!(before.plane(), after.plane());
            let report = events.last.as_ref().unwrap();
            assert_eq!(report.actions.len(), 1);
            assert_eq!(report.actions[0].operation, Operation::Play);
            assert_eq!(report.actions[0].classes, 63);
            assert_eq!(report.actions[0].source, Source::Default);
        }
    }
}

#[test]
fn replacing_one_side_preserves_the_other_edge_and_phase_even_across_a_fade() {
    let mut events = Events::default();
    let mut bank = Library::default();
    let mut fade = action(63, "@Idle_Red", Mode::Once);
    fade.playback.fade_ms = 500;
    bank.mappings = vec![map("Alert", vec![fade])].into();
    let start = Instant::now();
    let later = start + Duration::from_millis(334);
    assert_eq!(events.fire(&bank, 63, WATER, start), 0);
    assert_eq!(events.fire(&bank, 63, GRASS, later), 0);
    let edge = |name: &str, x, elapsed| {
        Pattern::named(name)
            .unwrap()
            .pixel(x, 0., Pattern::phase(elapsed, true))
    };
    let right = edge(WATER, 1., later - start);
    for kind in Kind::ALL {
        let rgb = events.picture(&bank, kind, later).unwrap().1;
        let (_, cols, pixels) = rgb.plane().unwrap();
        assert_eq!(pixels[0], [31, 197, 7]);
        assert_eq!(pixels[cols - 1], right);
        if cols % 2 == 1 {
            let a = edge(GRASS, 0.5, Duration::ZERO);
            let b = edge(WATER, 0.5, later - start);
            assert_eq!(
                pixels[cols / 2],
                std::array::from_fn(|i| a[i].midpoint(b[i]))
            );
        }
    }
    assert_eq!(events.fire(&bank, KEYBOARD, ROAD, later), 0);
    assert_eq!(mask(&events, WATER), 63);
    assert_eq!(mask(&events, GRASS), 63 & !KEYBOARD);
    assert_eq!(mask(&events, ROAD), KEYBOARD);
    let before = events.picture(&bank, Kind::Keyboard, later).unwrap().1;
    assert_eq!(before.plane().unwrap().2[0], [167, 176, 179]);
    assert_eq!(before.plane().unwrap().2[21], right);
    assert_eq!(events.fire_for(&bank, "Race", 63, "Alert", later), 0);
    assert_eq!(
        events
            .picture(&bank, Kind::Keyboard, later)
            .unwrap()
            .1
            .plane(),
        before.plane()
    );
    assert_eq!(
        events
            .track(&bank, Kind::Keyboard, later + PRESET_SHOT)
            .unwrap()
            .name,
        ROAD
    );
}

#[test]
fn a_protected_alert_keeps_its_paused_surfaces_and_drops_replacement_on_that_canvas() {
    let mut alert = action(KEYBOARD, "@DamageNormal", Mode::Once);
    alert.playback.protected = true;
    alert.playback.resume_previous = true;
    let bank = Library {
        mappings: vec![map("Alert", vec![alert])].into(),
        ..Library::default()
    };
    assert!(commands::valid_mappings(bank.mappings()));
    let mut events = Events::default();
    let t = Instant::now();
    let alarm = t + Duration::from_millis(100);
    for name in [GRASS, WATER] {
        assert_eq!(events.fire(&bank, 63, name, t), 0);
    }
    let prior = events.picture(&bank, Kind::Keyboard, alarm).unwrap().1;
    assert_eq!(events.fire_for(&bank, "Race", 63, "Alert", alarm), 0);
    assert_eq!(events.fire(&bank, 63, ROAD, alarm), 0);
    assert_eq!(mask(&events, GRASS), KEYBOARD);
    assert_eq!(mask(&events, ROAD), 63 & !KEYBOARD);
    let actions = &events.last.as_ref().unwrap().actions;
    assert_eq!(actions[0].operation, Operation::Protected);
    assert_eq!(actions[0].classes, KEYBOARD);
    assert_eq!(actions[1].classes, 63 & !KEYBOARD);
    let after = events
        .picture(&bank, Kind::Keyboard, alarm + PRESET_SHOT)
        .unwrap()
        .1;
    assert_eq!(prior.plane(), after.plane());
}

#[test]
fn non_mud_surfaces_interrupt_only_same_side_siblings_and_explicit_stops_clear_mud() {
    let mut events = Events::default();
    let bank = Library {
        mappings: vec![
            map("LeaveMud", vec![action(KEYBOARD, MUD, Mode::Stop)]),
            map("Park", vec![action(63, "", Mode::StopAll)]),
        ]
        .into(),
        ..Library::default()
    };
    assert!(commands::valid_mappings(bank.mappings()));
    let t = Instant::now();
    let mut fire = |name| {
        assert_eq!(events.fire_for(&bank, "Race", 63, name, t), 0);
    };
    for name in [
        "@RightWheel_Snow",
        "@RightWheel_Grass",
        "@RightWheel_Gravel",
        "@LeftWheel_Gravel",
        MUD,
        "@LeftWheel_Water",
        ROAD,
        WATER,
    ] {
        fire(name);
    }
    assert_eq!(events.loops.len(), 3);
    for name in [MUD, ROAD, WATER] {
        assert_eq!(mask(&events, name), 63);
    }
    assert_eq!(events.fire_for(&bank, "Race", 63, "LeaveMud", t), 0);
    assert_eq!(mask(&events, MUD), 63 & !KEYBOARD);
    assert_eq!(mask(&events, ROAD), 63);
    assert_eq!(events.fire_for(&bank, "Race", 63, "Park", t), 0);
    assert_eq!(events.wheel_mask(), 0);
    assert!(events.loops.is_empty());
    assert_eq!(
        events.last.as_ref().unwrap().actions[0].operation,
        Operation::Stop
    );
}

#[test]
fn overrides_and_fallbacks_keep_their_own_timing_and_automatic_loops_do_not_own_hotkeys() {
    let mut bank = Library::default();
    assert!(bank.add(ROAD, link_clip()));
    bank.mappings = vec![
        map("Mapped", vec![action(KEYBOARD, GRASS, Mode::Auto)]),
        map("Manual", vec![action(MOUSE, GRASS, Mode::Loop)]),
        map("Quiet", vec![action(MOUSE, GRASS, Mode::Stop)]),
    ]
    .into();
    let t = Instant::now();
    let mut e = Events::default();
    assert_eq!(e.fire(&bank, 63, "Unknown;fallback=@LeftWheel_Grass", t), 0);
    assert_eq!(e.wheel_mask(), 0);
    assert_eq!(e.fire(&bank, 63, "@RightWheel_Water;hotkeys=W", t), 0);
    assert_eq!(e.wheel_mask(), 0);
    assert_eq!(e.fire_for(&bank, "Race", 63, "Mapped", t), 0);
    assert_eq!(e.fire_for(&bank, "Race", 63, "Manual", t), 0);
    assert_eq!(e.wheel_mask(), 0);
    assert_eq!(e.fire(&bank, 63, ROAD, t), 0);
    assert_eq!(e.wheel_mask(), 63 & !LINK);
    assert_eq!(e.last.as_ref().unwrap().actions[0].saved_clips, LINK);
    assert_eq!(
        e.picture(&bank, Kind::Link, t).unwrap().1.zone(0, 0, 1),
        [2, 7, 12]
    );
    assert!(!e.visible(&bank, Kind::Link, t + PRESET_SHOT));
    e.release_wheels(63, &bank, t + PRESET_SHOT);
    assert_eq!(e.loops.len(), 1);
    assert_eq!(mask(&e, GRASS), MOUSE);
    assert_eq!(e.fire_for(&bank, "Race", 63, "Quiet", t + PRESET_SHOT), 0);
    assert!(e.loops.is_empty());
}

#[test]
fn bounded_actions_and_a_partial_surface_replacement_fail_atomically_at_capacity() {
    let mut events = Events::default();
    let now = Instant::now();
    let mut bank = Library::default();
    let mut names = Vec::new();
    for i in 0..MAX_LOOPS - 1 {
        let name = format!("Loop{i}_ON");
        assert!(bank.add(&name, link_clip()));
        assert_eq!(events.fire(&bank, LINK, &name, now), 0);
        names.push(name);
    }
    assert_eq!(events.fire(&bank, KEYBOARD | MOUSE, ROAD, now), 0);
    assert_eq!(events.loops.len(), MAX_LOOPS);
    assert_eq!(events.fire(&bank, KEYBOARD, ROAD, now), 0);
    assert_eq!(events.fire(&bank, KEYBOARD, GRASS, now), 8);
    assert_eq!(mask(&events, ROAD), KEYBOARD | MOUSE);
    assert_eq!(mask(&events, GRASS), 0);
    assert!(events.last.as_ref().unwrap().actions.is_empty());
    assert_eq!(events.fire(&bank, KEYBOARD | MOUSE, GRASS, now), 0);
    assert_eq!(events.loops.len(), MAX_LOOPS);
    let stop = |n| {
        map(
            "Stop",
            names
                .iter()
                .take(n)
                .map(|s| action(LINK, s, Mode::Stop))
                .collect(),
        )
    };
    assert!(bank.preview_mapping(&stop(8)).is_some());
    assert!(bank.preview_mapping(&stop(9)).is_none());
    bank.mappings = vec![stop(8)].into();
    assert_eq!(events.fire_for(&bank, "Race", 63, "Stop", now), 0);
    assert_eq!(events.loops.len(), MAX_LOOPS - 8);
    assert_eq!(events.last.as_ref().unwrap().actions.len(), 8);
    assert_eq!(mask(&events, GRASS), KEYBOARD | MOUSE);
}
