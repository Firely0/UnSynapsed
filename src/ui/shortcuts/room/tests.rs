use super::*;
use crate::{
    studio::{
        Kind, Layer, Output, Timeline,
        ambient::{Preset, Rate},
    },
    wifi::{
        room::{Action, testing::fixture},
        scenes::Show,
    },
};
use eframe::egui::Event;
use std::sync::mpsc::Receiver;

type Queue = Receiver<Option<Action>>;

fn attach(app: &mut App, id: u8, label: &str) -> (Instance, Queue) {
    let (control, queue) = fixture(0x30d, id);
    let instance = control.instance();
    let light = control.light;
    app.wifi.attach_light(control);
    app.wifi.lights.rename(light, label).unwrap();
    (instance, queue)
}

fn allow(app: &mut App, link: &Link, ids: &[Instance]) {
    app.shortcuts.room.commit(
        link.clone(),
        Edit {
            binding: Some(link.clone()),
            lights: ids.iter().copied().collect(),
        },
    );
}

fn link(usage: u8, action: Destination) -> Link {
    Link {
        chord: Chord { usage, mods: 0 },
        enabled: true,
        action,
    }
}

fn sample() -> Timeline {
    Timeline {
        layers: vec![Layer::new(Kind::Wave, 4000)],
        ambient: Some(Preset {
            region: [0, 0, 100, 100],
            rate: Rate::FIVE,
            spatial: true,
            tuning: Default::default(),
            overlay: None,
        }),
        ..Default::default()
    }
}

fn show(queue: &Queue) -> Show {
    let Some(Action::Shortcut(job)) = queue.try_recv().unwrap() else {
        panic!()
    };
    job.queued_show().unwrap().clone()
}

#[test]
fn a_room_only_cycle_keeps_one_clock_and_skips_mixed_scenes_and_busy_units() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    let mut mixed = sample();
    let mut private = Layer::new(Kind::Static, 4000);
    private.target = Some(Output::Mouse);
    mixed.layers.push(private);
    app.save_test_timeline("Amber", mixed);
    app.save_test_timeline("Blue", sample());
    app.save_test_timeline("Green", sample());
    let cycle = link(104, Destination::Room(studio::Choose::Down));
    assert!(app.save_global_links(vec![cycle.clone()]));
    let (one, left) = attach(&mut app, 2, "Window");
    let (two, right) = attach(&mut app, 3, "Desk");
    let (_, other) = attach(&mut app, 4, "Kitchen");
    let press = |app: &mut App, at| app.choose_scene(cycle.chord, studio::Choose::Down, at);
    press(&mut app, Instant::now());
    assert!(left.try_recv().is_err() && right.try_recv().is_err());
    allow(&mut app, &cycle, &[one, two]);
    let since = app.shortcuts.room.0[&cycle.chord].since;
    press(&mut app, since - Duration::from_millis(1));
    assert!(left.try_recv().is_err() && right.try_recv().is_err());
    press(&mut app, Instant::now());
    let blue = show(&left);
    let synced = show(&right);
    assert!(blue.track().unwrap().matches("Blue"));
    assert!(!blue.timeline().has_ambient_settings());
    assert_eq!(blue.start(Instant::now()), synced.start(Instant::now()));
    assert!(blue.track().unwrap().same(&synced.track().unwrap()));
    let c = app.wifi.controlled_light(one).unwrap();
    c.waiting = false;
    c.playing = blue.track();
    press(&mut app, Instant::now());
    assert!(show(&left).track().unwrap().matches("Green"));
    assert!(right.try_recv().is_err() && other.try_recv().is_err());
    let skipped = &app.shortcuts.room.0[&cycle.chord].skipped;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].0.contains("Desk"));
    assert_eq!(skipped[0].1, "Waiting for the light…");
    app.save_test_timeline("Red", sample());
    assert!(app.shortcuts.room.0.is_empty());
    let saved = std::fs::read_to_string(dir.path().join("desktop.json")).unwrap();
    assert!(!saved.contains("Window") && !saved.contains("192.168.50."));
}

#[test]
fn approvals_do_not_follow_reconnections_edits_or_restored_links() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    app.save_test_timeline("Desk", sample());
    let choice = studio::Choose::Specific("Desk".into());
    let l = link(104, Destination::Room(choice.clone()));
    assert!(app.save_global_links(vec![l.clone()]));
    let (old, _) = attach(&mut app, 2, "Window");
    allow(&mut app, &l, &[old]);
    let (new, queue) = attach(&mut app, 2, "Window");
    assert_ne!(old, new);
    app.choose_scene(l.chord, choice.clone(), Instant::now());
    assert!(queue.try_recv().is_err());
    allow(&mut app, &l, &[new]);
    app.save_test_timeline("Unrelated", sample());
    assert!(!app.shortcuts.room.0.is_empty());
    let mut other = sample();
    other.level = 43;
    app.save_test_timeline("Desk", other);
    app.save_test_timeline("Desk", sample());
    assert!(app.shortcuts.room.0.is_empty());
    allow(&mut app, &l, &[new]);
    assert!(app.save_global_links(vec![]));
    assert!(app.save_global_links(vec![l.clone()]));
    app.choose_scene(l.chord, choice, Instant::now());
    assert!(queue.try_recv().is_err());
    assert!(app.shortcuts.room.0.is_empty());
}

#[test]
fn replacing_an_approval_does_not_revive_a_press_in_the_worker_queue() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    app.save_test_timeline("Blue", sample());
    let (one, queue) = attach(&mut app, 2, "Window");
    let l = link(104, Destination::Room(studio::Choose::Down));
    assert!(app.save_global_links(vec![l.clone()]));
    allow(&mut app, &l, &[one]);
    app.choose_scene(l.chord, studio::Choose::Down, Instant::now());
    let Some(Action::Shortcut(job)) = queue.try_recv().unwrap() else {
        panic!("Missing queued shortcut")
    };
    assert!(job.queued_show().is_some());
    allow(&mut app, &l, &[one]);
    assert!(job.queued_show().is_none());
    assert!(app.wifi.controlled_light(one).is_some());
}

#[test]
fn turns_cannot_leak_between_keys_or_cross_a_stream_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    app.save_test_timeline("Blue", sample());
    let up = link(104, Destination::GlobalBrightness(backlight::Action::Up));
    let down = link(105, Destination::GlobalBrightness(backlight::Action::Down));
    assert!(app.save_global_links(vec![up.clone(), down.clone()]));
    let (one, left) = attach(&mut app, 2, "Window");
    let (two, right) = attach(&mut app, 3, "Desk");
    let (three, idle) = attach(&mut app, 4, "Kitchen");
    let active = app.wifi.shortcut_show("Blue", &sample()).unwrap();
    for id in [one, two] {
        app.wifi.controlled_light(id).unwrap().playing = active.track();
    }
    allow(&mut app, &up, &[one, three]);
    allow(&mut app, &down, &[two]);
    let brighter = |app: &mut App| {
        app.queue_brightness(
            up.chord,
            backlight::Action::Up,
            DevicePress::Key(PressTime::now()),
        )
    };
    brighter(&mut app);
    app.flush_brightness();
    let Some(Action::Shortcut(job)) = left.try_recv().unwrap() else {
        panic!()
    };
    assert!(job.queued_show().is_none());
    assert!(right.try_recv().is_err() && idle.try_recv().is_err());
    assert_eq!(
        app.shortcuts.room.0[&up.chord].skipped[0].1,
        "Start streaming"
    );
    app.wifi.controlled_light(one).unwrap().waiting = false;
    brighter(&mut app);
    app.queue_brightness(
        down.chord,
        backlight::Action::Down,
        DevicePress::Key(PressTime::now()),
    );
    let c = app.wifi.controlled_light(one).unwrap();
    assert!(c.send(Action::Refresh));
    assert!(matches!(left.try_recv(), Ok(Some(Action::Refresh))));
    c.waiting = false;
    app.flush_brightness();
    assert!(left.try_recv().is_err() && idle.try_recv().is_err());
    assert!(matches!(right.try_recv(), Ok(Some(Action::Shortcut(_)))));
    brighter(&mut app);
    app.shortcuts.clear_room_shortcuts();
    app.flush_brightness();
    assert!(left.try_recv().is_err());
}

#[test]
fn every_language_previews_the_effective_lights_and_checks_nothing_implicitly() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    app.save_test_timeline("Blue", sample());
    let (one, queue) = attach(&mut app, 2, "Window");
    let l = link(104, Destination::Room(studio::Choose::Down));
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        let mut edit = Edit::default();
        let draw = |edit: &mut Edit, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(385., 950.))),
                    ..Default::default()
                },
                |ui| {
                    edit.draw(&app, ui, l.chord, Some(&l.action));
                },
            )
        };
        draw(&mut edit, vec![]);
        let frame = draw(&mut edit, vec![]);
        assert!(edit.lights.is_empty());
        let pos = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().starts_with("Window ·") => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        for pressed in [true, false] {
            draw(
                &mut edit,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(edit.lights, BTreeSet::from([one]), "{lang:?}");
        let frame = draw(&mut edit, vec![]);
        for caption in [tr(SESSION), tr(SKIP), "Blue", tr("Devices")] {
            assert!(
                frame.shapes.iter().any(
                    |s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(caption))
                ),
                "{lang:?} {caption}"
            );
        }
        assert!(app.shortcuts.room.0.is_empty());
        assert!(queue.try_recv().is_err());
    }
    previous.activate();
}

#[test]
fn a_session_can_be_approved_and_revoked_without_rewriting_a_saved_shortcut() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    app.save_test_timeline("Blue", sample());
    let (one, queue) = attach(&mut app, 2, "Window");
    let l = link(104, Destination::Room(studio::Choose::Down));
    assert!(app.save_global_links(vec![l.clone()]));
    let saved = std::fs::read(dir.path().join("desktop.json")).unwrap();
    let click = |app: &mut App, target: &str| {
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(920., 1500.))),
                    ..Default::default()
                },
                |ui| app.global_shortcuts(ui),
            )
        };
        draw(vec![]);
        let frame = draw(vec![]);
        let pos = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().starts_with(target) => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {target}"));
        for pressed in [true, false] {
            draw(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
    };
    for (save, approved) in [(false, false), (true, true), (true, false)] {
        click(&mut app, tr("Edit"));
        click(&mut app, "Window ·");
        click(&mut app, if save { tr("Save") } else { tr("Cancel") });
        assert!(app.shortcuts.editing.is_none());
        assert_eq!(app.shortcuts.room.0.contains_key(&l.chord), approved);
        if approved {
            assert_eq!(app.shortcuts.room.0[&l.chord].lights, BTreeSet::from([one]));
        }
        assert!(queue.try_recv().is_err());
        assert_eq!(
            std::fs::read(dir.path().join("desktop.json")).unwrap(),
            saved
        );
    }
}
