use super::*;
use commands::{Action, Mapping, Operation, Source};
mod continuation;
mod health;

const KEYBOARD: u8 = Kind::Keyboard.bit();
const LINK: u8 = Kind::Link.bit();
const BOTH: u8 = KEYBOARD | LINK;

fn action(classes: u8, target: &str) -> Action {
    Action {
        classes,
        target: target.into(),
        ..Action::default()
    }
}

fn rules(title: &str, actions: Vec<Action>) -> Mapping {
    Mapping {
        title: title.into(),
        event: "Effect1".into(),
        aliases: vec!["Shield".into()],
        actions,
        fallback: String::new(),
    }
}

fn clip() -> Arc<Animation> {
    Arc::new(
        Animation::from_frames(
            Kind::Link,
            1,
            5,
            [(Duration::from_secs(5), vec![[7, 9, 11]; 5])],
        )
        .unwrap(),
    )
}

fn fire(session: &mut Session, name: &str) -> i64 {
    session.command("POST", "/chromasdk/event", &json!({"name":name}))["result"]
        .as_i64()
        .unwrap()
}

#[test]
fn same_event_uses_each_registered_titles_alias_and_fallback_on_the_remaining_classes() {
    let feed = Feed::default();
    let mut bank = Library::default();
    assert!(bank.add("Clip_ON", clip()));
    let mut a = rules("Adventure", vec![action(BOTH, "Clip_ON")]);
    a.fallback = "@Idle_Green".into();
    let preview = bank.preview_mapping(&a).unwrap();
    assert!(bank.mappings().is_empty());
    assert_eq!(preview.actions.len(), 2);
    assert_eq!(preview.actions[0].saved_clips, LINK);
    assert_eq!(preview.actions[1].saved_clips, 0);
    assert_eq!(preview.actions[1].classes, KEYBOARD);
    let b = rules("Puzzle", vec![action(KEYBOARD, "@Idle_Blue")]);
    // A name on the right is a clip or pattern, never another mapping.
    let mut indirect = rules("Adventure", vec![action(BOTH, "Effect1")]);
    indirect.event = "NoRecursion".into();
    indirect.aliases.clear();
    bank.mappings = vec![a, b, indirect].into();
    assert!(commands::valid_mappings(bank.mappings()));
    feed.load_library(Arc::new(bank));
    let mut first = Session::open(&feed, &testing::registration("Adventure", "game")).unwrap();
    let mut second = Session::open(&feed, &testing::registration("Puzzle", "game")).unwrap();
    let sample = |kind| feed.snapshot().get(kind).map(|p| p.frame.zone(0, 0, 1));
    assert_eq!(fire(&mut first, "Shield_Chroma;fallback=@Idle_Red"), 0);
    assert_eq!(sample(Kind::Link), Some([7, 9, 11]));
    assert_eq!(sample(Kind::Keyboard), Some([0, 255, 0]));
    assert_eq!(sample(Kind::Mouse), None);
    let report = feed.applications()[1].last_event.clone().unwrap();
    assert_eq!(report.event, "Shield_Chroma");
    assert_eq!(report.unmatched, 0);
    assert_eq!(report.actions.len(), 2);
    assert_eq!(report.actions[0].source, Source::Mapping);
    assert_eq!(report.actions[0].target, "Clip_ON");
    assert_eq!(report.actions[0].classes, LINK);
    assert_eq!(report.actions[1].source, Source::ConfiguredFallback);
    assert_eq!(report.actions[1].classes, KEYBOARD);
    assert_eq!(fire(&mut second, "Effect1"), 0);
    assert_eq!(sample(Kind::Keyboard), Some([0, 0, 255]));
    assert_eq!(sample(Kind::Link), Some([7, 9, 11]));
    assert_eq!(fire(&mut second, "shield"), 1168);
    assert_eq!(fire(&mut second, "Shield_Haptic;fallback=@Idle_Red"), 1168);
    assert_eq!(sample(Kind::Keyboard), Some([0, 0, 255]));
    assert_eq!(fire(&mut first, "NoRecursion"), 1168);
    drop(second);
    assert_eq!(sample(Kind::Keyboard), Some([0, 255, 0]));
    assert_eq!(fire(&mut first, "../bad"), 87);
    let report = feed.applications()[0].last_event.clone().unwrap();
    assert_eq!(report.result, 87);
    assert!(report.actions.is_empty() && report.event.is_empty());
}

#[test]
fn inline_fallback_fills_only_unresolved_classes_and_respects_hotkeys_and_stops() {
    let mut bank = Library::default();
    assert!(bank.add("Clip_ON", clip()));
    let mut events = Events::default();
    let now = Instant::now();
    assert_eq!(
        events.fire(&bank, BOTH, "Clip_ON;fallback=@Idle_Blue", now),
        0
    );
    let report = events.last.as_ref().unwrap();
    assert_eq!(report.actions[0].classes, LINK);
    assert_eq!(report.actions[1].classes, KEYBOARD);
    assert_eq!(report.actions[1].source, Source::InlineFallback);
    assert_eq!(report.unmatched, 0);
    assert_eq!(events.fire(&bank, BOTH, "Clip_OFF", now), 0);
    let report = events.last.as_ref().unwrap();
    assert_eq!(report.actions[0].operation, Operation::Stop);
    assert_eq!(report.unmatched, KEYBOARD);
    assert!(!events.visible(&bank, Kind::Link, now));
    assert!(events.visible(&bank, Kind::Keyboard, now));
    assert_eq!(
        events.fire(&bank, BOTH, "Clip_ON;hotkeys=W;fallback=@Idle_Green", now),
        0
    );
    let report = events.last.as_ref().unwrap();
    assert_eq!(report.actions[0].operation, Operation::Hotkeys);
    assert_eq!(report.actions[0].classes, KEYBOARD);
    assert!(!events.visible(&bank, Kind::Link, now));
    assert_eq!(
        events.fire(&bank, BOTH, "@Idle_Blue;hotkeys=NOT_A_KEY", now),
        1168
    );
    assert_eq!(events.fire(&bank, LINK, "@Idle_Red;hotkeys=W", now), 87);
}

#[test]
fn changing_one_mapping_releases_its_loop_and_keys_without_starting_the_replacement() {
    let feed = Feed::default();
    let mut first = Library::default();
    assert!(first.add("Clip_ON", clip()));
    let mut rule = rules(
        "Adventure",
        vec![action(LINK, "Clip_ON"), action(KEYBOARD, "@Idle_Blue")],
    );
    first.mappings = vec![rule.clone()].into();
    feed.load_library(Arc::new(first.clone()));
    let mut session = Session::open(&feed, &testing::registration("Adventure", "game")).unwrap();
    assert_eq!(fire(&mut session, "Shield"), 0);
    assert_eq!(fire(&mut session, "Effect1;hotkeys=A"), 0);
    assert_eq!(
        session.command("PUT", "/chromasdk/mouse", &testing::color(1))["result"],
        0
    );
    assert!(feed.snapshot().get(Kind::Link).is_some());
    rule.actions[0].target = "@Idle_Red".into();
    first.mappings = vec![rule].into();
    feed.load_library(Arc::new(first));
    assert!(feed.snapshot().get(Kind::Link).is_none());
    assert!(feed.snapshot().get(Kind::Keyboard).is_none());
    assert!(feed.snapshot().get(Kind::Mouse).is_some());
}

#[test]
fn a_full_loop_list_cannot_partially_apply_a_mapping() {
    let now = Instant::now();
    let mut bank = Library::default();
    let mut events = Events::default();
    assert_eq!(events.fire(&bank, LINK, "@Idle_Blue", now), 0);
    for i in 0..MAX_LOOPS {
        let name = format!("Loop{i}_ON");
        assert!(bank.add(&name, clip()));
        assert_eq!(events.fire(&bank, LINK, &name, now), 0);
    }
    assert!(bank.add("Overflow_ON", clip()));
    bank.mappings = vec![rules(
        "Limited",
        vec![action(LINK, "@Idle_Red"), action(LINK, "Overflow_ON")],
    )]
    .into();
    assert_eq!(events.fire_for(&bank, "Limited", LINK, "Effect1", now), 8);
    assert_eq!(events.loops.len(), MAX_LOOPS);
    assert_eq!(events.idle[0].name, "@Idle_Blue");
    assert!(events.last.as_ref().unwrap().actions.is_empty());
}

use super::playback::{Condition, Mode, Playback};

fn instruction(classes: u8, mode: Mode, target: &str, priority: u8, category: &str) -> Action {
    Action {
        classes,
        target: target.into(),
        playback: Playback {
            mode,
            priority,
            category: category.into(),
            ..Playback::default()
        },
    }
}
fn mapped(event: &str, actions: Vec<Action>) -> Mapping {
    Mapping {
        title: "Quest".into(),
        event: event.into(),
        actions,
        ..Mapping::default()
    }
}

#[test]
fn event_priority_is_per_canvas_and_can_be_released_by_named_or_category_stops() {
    let mut bank = Library::default();
    let mut protected = instruction(KEYBOARD, Mode::Once, "@DamageNormal", 1, "alarm");
    protected.playback.protected = true;
    let mut idle = instruction(BOTH, Mode::Once, "@Heal", 3, "");
    idle.playback.when = Condition::Idle;
    let mut busy = instruction(BOTH, Mode::Loop, "@Idle_Rainbow", 3, "storm");
    busy.playback.when = Condition::Busy;
    bank.mappings = vec![
        mapped(
            "Scene",
            vec![instruction(BOTH, Mode::Idle, "@Idle_Blue", 0, "")],
        ),
        mapped(
            "Wind",
            vec![instruction(
                KEYBOARD,
                Mode::Loop,
                "@Idle_Green",
                1,
                "weather",
            )],
        ),
        mapped(
            "Rain",
            vec![instruction(BOTH, Mode::Loop, "@Idle_Red", 0, "weather")],
        ),
        mapped("Alert", vec![protected]),
        mapped("Heal", vec![idle]),
        mapped("Storm", vec![busy]),
        mapped(
            "StopWind",
            vec![instruction(KEYBOARD, Mode::Stop, "@Idle_Green", 0, "")],
        ),
        mapped(
            "Clear",
            vec![instruction(BOTH, Mode::StopCategory, "weather", 0, "")],
        ),
        mapped(
            "Silence",
            vec![instruction(KEYBOARD, Mode::StopAll, "", 0, "")],
        ),
    ]
    .into();
    assert!(commands::valid_mappings(bank.mappings()));
    let mut events = Events::default();
    let start = Instant::now();
    let run = |e: &mut Events, name: &str, ms| {
        assert_eq!(
            e.fire_for(
                &bank,
                "Quest",
                BOTH,
                name,
                start + Duration::from_millis(ms)
            ),
            0,
            "{name}"
        );
        e.last.clone().unwrap()
    };
    let pair = |e: &Events, ms| {
        [Kind::Keyboard, Kind::Link].map(|k| {
            e.track(&bank, k, start + Duration::from_millis(ms))
                .map(|t| t.name.clone())
        })
    };
    let visible = |e: &Events, ms, keys: &str, link: &str| {
        assert_eq!(pair(e, ms), [Some(keys.into()), Some(link.into())])
    };
    run(&mut events, "Scene", 0);
    run(&mut events, "Wind", 5);
    let rain = run(&mut events, "Rain;fallback=@Heal", 10);
    assert_eq!(rain.actions[0].operation, Operation::LowerPriority);
    assert_eq!(rain.actions[0].classes, KEYBOARD);
    assert_eq!(rain.actions[1].classes, LINK);
    visible(&events, 10, "@Idle_Green", "@Idle_Red");
    run(&mut events, "Alert", 15);
    let storm = run(&mut events, "Storm", 20);
    assert_eq!(storm.actions[0].operation, Operation::Protected);
    visible(&events, 200, "@DamageNormal", "@Idle_Rainbow");
    visible(&events, 900, "@Idle_Green", "@Idle_Rainbow");
    run(&mut events, "StopWind", 925);
    visible(&events, 925, "@Idle_Blue", "@Idle_Rainbow");
    let heal = run(&mut events, "Heal", 930);
    assert_eq!(heal.actions[0].operation, Operation::Skipped);
    assert_eq!(heal.actions[0].classes, LINK);
    visible(&events, 950, "@Heal", "@Idle_Rainbow");
    run(&mut events, "Clear", 1000);
    assert!(
        events
            .loops
            .iter()
            .all(|l| l.playback.category != "weather")
    );
    visible(&events, 2000, "@Idle_Blue", "@Idle_Rainbow");
    run(&mut events, "Silence", 2010);
    assert_eq!(pair(&events, 2010), [None, Some("@Idle_Rainbow".into())]);
}

#[test]
fn a_multi_action_stop_can_release_a_protected_track_then_replace_it() {
    let mut bank = Library::default();
    let mut alarm = instruction(BOTH, Mode::Loop, "@Idle_Red", 5, "alert");
    alarm.playback.protected = true;
    bank.mappings = vec![
        mapped("Start", vec![alarm]),
        mapped(
            "Dismiss",
            vec![
                instruction(KEYBOARD, Mode::StopCategory, "alert", 0, ""),
                instruction(KEYBOARD, Mode::Loop, "@Idle_Blue", 2, ""),
            ],
        ),
    ]
    .into();
    let mut events = Events::default();
    let now = Instant::now();
    for event in ["Start", "Dismiss"] {
        assert_eq!(events.fire_for(&bank, "Quest", BOTH, event, now), 0);
    }
    assert_eq!(events.last.as_ref().unwrap().actions.len(), 2);
    assert_eq!(
        events.track(&bank, Kind::Keyboard, now).unwrap().name,
        "@Idle_Blue"
    );
    assert_eq!(
        events.track(&bank, Kind::Link, now).unwrap().name,
        "@Idle_Red"
    );
    assert_eq!(events.fire_for(&bank, "Quest", BOTH, "@Heal", now), 0);
    assert_eq!(
        events.last.as_ref().unwrap().actions[1].operation,
        Operation::Protected
    );
}

#[test]
fn invalid_priority_modes_and_control_fields_are_rejected_at_parse_time() {
    let mut conditional_stop = action(KEYBOARD, "@Rain_OFF");
    conditional_stop.playback.when = Condition::Busy;
    assert!(commands::valid_mappings(&[mapped(
        "Stop",
        vec![conditional_stop]
    )]));
    let mut bad = instruction(1, Mode::Idle, "@Idle_Green", 0, "");
    bad.playback.protected = true;
    for action in [
        bad,
        instruction(1, Mode::Loop, "Track_OFF", 0, ""),
        instruction(1, Mode::Loop, "Track", 10, ""),
        instruction(1, Mode::StopCategory, "", 0, ""),
        instruction(1, Mode::StopAll, "X", 0, ""),
        instruction(1, Mode::Stop, "X", 0, "Wrong"),
    ] {
        assert!(!commands::valid_mappings(&[mapped("Test", vec![action])]));
    }
    let bytes = serde_json::to_vec(&action(KEYBOARD, "@Heal")).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json, json!({"classes":1,"target":"@Heal"}));
    for extra in [json!({"mode":"external"}), json!({"script":"untrusted"})] {
        let invalid = json!({"classes":1,"target":"@Heal","playback":extra});
        assert!(serde_json::from_value::<Action>(invalid).is_err());
    }
}

#[test]
fn crossfade_snapshots_each_event_canvas_once_and_keeps_highlights_on_top() {
    let mut bank = Library::default();
    let action = |target: &str| {
        let mut action = instruction(63, Mode::Loop, target, 0, "");
        action.playback.fade_ms = 400;
        action
    };
    bank.mappings = vec![
        mapped("Start", vec![action("@Idle_Red")]),
        mapped("Swap", vec![action("@Idle_Blue")]),
        mapped("End", vec![action("@Idle_Green")]),
    ]
    .into();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut events = Events::default();
    let pixels = |events: &Events, ms, color| {
        for kind in Kind::ALL {
            let track = events.track(&bank, kind, at(ms)).unwrap();
            let frame = track.picture(&bank, kind, at(ms)).unwrap();
            assert!(
                frame.plane().unwrap().2.iter().all(|&v| v == color),
                "{kind:?} at {ms}"
            );
        }
    };
    assert_eq!(events.fire_for(&bank, "Quest", 63, "Start", start), 0);
    pixels(&events, 0, [0; 3]);
    pixels(&events, 200, [128, 0, 0]);
    pixels(&events, 400, [255, 0, 0]);
    assert_eq!(events.fire_for(&bank, "Quest", 63, "Swap", at(500)), 0);
    assert_eq!(events.fire(&bank, 63, "@Idle_Blue;hotkeys=W", at(550)), 0);
    pixels(&events, 700, [128, 0, 128]);
    assert_eq!(events.fire_for(&bank, "Quest", 63, "End", at(700)), 0);
    pixels(&events, 700, [128, 0, 128]);
    pixels(&events, 900, [64, 128, 64]);
    pixels(&events, 1100, [0, 255, 0]);
    let mut frames = BTreeMap::new();
    events.overlay(&bank, at(900), 1, 63, &mut frames);
    let k = &frames[&Address(Kind::Keyboard, None)].frame;
    assert_eq!(key_color(k, 26), [0, 0, 255]);
    assert_eq!(key_color(k, 4), [64, 128, 64]);
}

fn key_color(frame: &Frame, hid: u8) -> [u8; 3] {
    let layout = crate::studio::layout::find(0x0227, 1).unwrap();
    let index = layout
        .cells
        .iter()
        .position(|c| c.key == Some(hid))
        .unwrap();
    frame.cell(layout, &layout.cells[index], index)
}

#[test]
fn fades_center_standard_keys_on_the_extended_keyboard_in_both_directions() {
    let mut bank = Library::default();
    let clip = Animation::from_frames(
        Kind::Keyboard,
        8,
        24,
        [(Duration::from_secs(2), vec![[80, 0, 0]; 192])],
    )
    .unwrap();
    assert!(bank.add("Extended", Arc::new(clip)));
    let mut extend = instruction(KEYBOARD, Mode::Loop, "Extended", 0, "");
    let mut fold = instruction(KEYBOARD, Mode::Loop, "@Idle_Green", 0, "");
    extend.playback.fade_ms = 400;
    fold.playback.fade_ms = 400;
    let mut bad = extend.clone();
    bad.playback.fade_ms = 5001;
    assert!(!commands::valid_mappings(&[mapped("Wrong", vec![bad])]));
    bank.mappings = vec![mapped("Grow", vec![extend]), mapped("Shrink", vec![fold])].into();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let sample = |events: &Events, ms| {
        let track = events.track(&bank, Kind::Keyboard, at(ms)).unwrap();
        track.picture(&bank, Kind::Keyboard, at(ms)).unwrap()
    };
    let mut events = Events::default();
    assert_eq!(events.fire(&bank, 63, "@Idle_Blue", start), 0);
    assert_eq!(events.fire_for(&bank, "Quest", 63, "Grow", start), 0);
    let f = sample(&events, 200);
    let (rows, cols, data) = f.plane().unwrap();
    assert_eq!((rows, cols), (8, 24));
    for (index, &color) in data.iter().enumerate() {
        let border = matches!(index / 24, 0 | 7) || matches!(index % 24, 0 | 23);
        assert_eq!(color, [40, 0, if border { 0 } else { 128 }]);
    }
    assert_eq!(events.fire_for(&bank, "Quest", 63, "Shrink", at(200)), 0);
    let f = sample(&events, 400);
    let (rows, cols, data) = f.plane().unwrap();
    assert_eq!((rows, cols), (6, 22));
    assert!(data.iter().all(|&v| v == [20, 128, 64]));
}
