use super::*;
use std::time::Duration;

fn make(edge: Edge, stop: Stop) -> Timeline {
    let mut layer = Layer::new(Kind::Static, 1000);
    layer.target = Some(Output::Dock);
    layer.motion.period = Some(200);
    layer.motion.trigger = Some(Trigger::Input {
        edge,
        keys: Keys::Selected,
        stop,
    });
    layer.stops = [(0, [8, 10, 12]), (1000, [8, 10, 12])].into();
    Timeline {
        layers: vec![layer],
        length: 1000,
        ..Timeline::default()
    }
}

fn at(t: &Timeline, b: &Button, now: Instant) -> bool {
    t.simulate_buttons(b, now)
        .sample(42, 15, 0, None, 0.)
        .unwrap()
        != [0; 3]
}

#[test]
fn press_release_hold_and_toggle_have_separate_clocks() {
    let now = Instant::now();
    let press = make(Edge::Press, Stop::End);
    let release = make(Edge::Release, Stop::End);
    let held = make(Edge::Press, Stop::Release);
    let on = make(Edge::Press, Stop::Toggle);
    let off = make(Edge::Release, Stop::Toggle);
    let mut b = Button::default();
    let mut sample = |down, up, holding, ms| {
        let time = now + Duration::from_millis(ms);
        b.update(down, up, holding, time);
        [&press, &release, &held, &on, &off].map(|t| at(t, &b, time))
    };
    assert_eq!(sample(false, false, true, 0), [false; 5]);
    assert_eq!(sample(false, true, false, 30), [false; 5]);
    assert_eq!(
        sample(true, false, true, 40),
        [true, false, true, true, false]
    );
    assert_eq!(
        sample(false, false, true, 1045),
        [true, false, true, true, false]
    );
    assert_eq!(
        sample(false, true, false, 1050),
        [true, true, false, true, true]
    );
    assert_eq!(
        sample(true, false, true, 1100),
        [true, true, true, false, true]
    );
    assert_eq!(
        sample(false, true, false, 1140),
        [true, true, false, false, false]
    );
    assert!(!at(&press, &Button::default(), now));
}

#[test]
fn repeated_start_is_relative_to_activation_and_never_resurrects_on_wrap() {
    let now = Instant::now();
    let mut t = make(Edge::Press, Stop::End);
    t.layers[0].start = 100;
    t.layers[0].motion.pause = 50;
    t.layers[0].motion.cycles = 2;
    let mut b = Button::default();
    b.update(true, false, true, now);
    let sample = |b: &Button, ms| at(&t, b, now + Duration::from_millis(ms));
    assert!(!sample(&b, 99));
    assert!(sample(&b, 100));
    assert!(sample(&b, 599));
    assert!(!sample(&b, 600));
    assert!(!sample(&b, 1100));
    b.update(true, false, true, now + Duration::from_millis(2000));
    assert!(sample(&b, 2100));
}

#[test]
fn any_selected_and_linked_sources_keep_exact_visual_scope_across_backup() -> Result<()> {
    let map = layout::find(0x26c, 1).unwrap();
    let cell = map.visible().find(|c| c.key == Some(4)).unwrap();
    let mut t = make(Edge::Press, Stop::End);
    assert!(t.layers[0].trigger_keys().is_none());
    let layer = &mut t.layers[0];
    layer.target = Some(Output::Product(0x26c));
    layer.pixels = Some(layout::Selection {
        layout: 1,
        cells: [cell.id].into(),
    });
    assert_eq!(layer.trigger_keys().unwrap(), (0x26c, 1, [4].into()));
    let linked = layer.trigger_selection().unwrap();
    layer.motion.trigger = Some(Trigger::Input {
        edge: Edge::Release,
        stop: Stop::End,
        keys: Keys::Any,
    });
    let all = layer.trigger_keys().unwrap().2;
    assert!(all.contains(&4) && all.len() > 40);
    layer.motion.trigger = Some(Trigger::Input {
        edge: Edge::Press,
        stop: Stop::End,
        keys: linked,
    });
    layer.target = Some(Output::Dock);
    layer.pixels = None;
    assert_eq!(layer.trigger_keys().unwrap(), (0x26c, 1, [4].into()));
    t.validate()?;
    assert!(!Program::Layers(t.clone()).startup_safe(Output::Dock));
    let now = Instant::now();
    let mut button = Button::default();
    button.update(true, false, true, now);
    let preview = t.simulate_buttons(&button, now);
    let backup = exchange::Backup::new([("Linked".into(), preview)].into())?;
    let value = serde_json::to_value(&backup)?;
    assert_eq!(value["version"], 6);
    let imported: exchange::Backup = serde_json::from_value(value)?;
    assert_eq!(imported.into_timelines()?["Linked"], t);
    let Some(Trigger::Input {
        keys: Keys::Linked { selection, .. },
        ..
    }) = &mut t.layers[0].motion.trigger
    else {
        panic!()
    };
    selection.cells.insert(65535);
    assert!(t.validate().is_err());
    Ok(())
}

#[test]
fn random_offset_does_not_cut_short_finite_playback() {
    let mut l = Layer::new(Kind::Breathing, 3000);
    l.motion.period = Some(1000);
    l.motion.cycles = 2;
    let clock = l.progress(0);
    l.motion.trigger = Some(Trigger::Random);
    l.random_phase = Some(500);
    assert_ne!(l.progress(0), clock);
    assert_eq!(l.progress(0), Some(0.5));
    assert_eq!(l.progress(1000), Some(0.5));
    assert!(l.progress(1999).is_some());
    assert!(l.progress(2000).is_none());
}

#[test]
fn invalid_or_ambiguous_modes_fail_before_use() {
    assert!(make(Edge::Release, Stop::Release).validate().is_err());
    let mut t = make(Edge::Press, Stop::Toggle);
    t.layers[0].motion.cycles = 1;
    assert!(t.validate().is_err());
    t.layers[0].motion.cycles = 0;
    t.layers[0].motion.toggle_on_keys = true;
    assert!(t.validate().is_err());
    t.layers[0].motion.toggle_on_keys = false;
    t.layers[0].kind = Kind::Battery;
    assert!(t.validate().is_err());
}
