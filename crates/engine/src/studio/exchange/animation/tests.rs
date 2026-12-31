use super::*;
use crate::chroma::animation::parse;

fn solids(colors: impl IntoIterator<Item = (u64, Rgb)>) -> Animation {
    Animation::from_frames(
        Class::Link,
        1,
        5,
        colors
            .into_iter()
            .map(|(d, rgb)| (Duration::from_millis(d), vec![rgb; 5])),
    )
    .unwrap()
}
fn dock() -> Device {
    Device::new(crate::model::DOCK, 0).unwrap()
}

#[test]
fn v1_visually_round_trips_all_classes_across_regions_strips_and_zones() -> Result<()> {
    for (model, id, kind, h, w) in [
        (0x0227, 1, Class::Keyboard, 6, 22),
        (0x0227, 3, Class::Keyboard, 6, 22),
        (0x0227, 12, Class::Keyboard, 6, 22),
        (0x0226, 1, Class::Keyboard, 8, 24),
        (0x023f, 1, Class::Keyboard, 6, 22),
        (0x022b, 0, Class::Keypad, 4, 5),
        (0x0059, 0, Class::Mouse, 9, 7),
        (0x0f08, 0, Class::Mousepad, 1, 15),
        (0x0518, 0, Class::Headset, 1, 5),
        (0x0f1a, 0, Class::Link, 1, 5),
        (crate::model::WIRED, 0, Class::Mouse, 9, 7),
        (crate::model::DOCK, 0, Class::Link, 1, 5),
    ] {
        let device = Device::new(model, id).unwrap();
        let clip = Animation::from_frames(
            kind,
            h,
            w,
            [55u64, 203, 187].into_iter().enumerate().map(|(n, d)| {
                let colors = (0..h * w).map(|i| [(i % 7) as u8, n as u8, 135]).collect();
                (Duration::from_millis(d), colors)
            }),
        )?;
        let timeline = device.timeline(&clip)?;
        assert_eq!(timeline.level, 35);
        assert_eq!(timeline.length, 445);
        let fresh = parse(&device.render(&timeline)?.encode())?;
        assert_eq!(fresh.dimensions(), (h, w), "{model:04x}");
        assert_eq!(fresh.duration(), clip.duration());
        let lights = device.lights();
        for ms in [0, 54, 55, 257, 258, 444] {
            let at = Duration::from_millis(ms);
            let expected = clip.frame_at(at, false).unwrap();
            let actual = fresh.frame_at(at, false).unwrap();
            for l in &lights {
                assert_eq!(
                    device.color(&expected, l, lights.len()),
                    device.color(&actual, l, lights.len()),
                    "{model:04x} at {ms}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn imported_w_and_a_use_visual_selections_and_the_saved_regional_layout() -> Result<()> {
    let mut plane = vec![[0; 3]; 132];
    plane[2 * 22 + 3] = [12, 23, 34];
    plane[3 * 22 + 2] = [9, 8, 7];
    let file = Animation::from_frames(
        Class::Keyboard,
        6,
        22,
        [(Duration::from_secs(1), plane.clone())],
    )?;
    let device = Device::new(0x0227, 1).unwrap();
    let review = device.review("Test\u{202e} track\n", &file)?;
    let row = &review.entries[0];
    assert_eq!(row.title, "Test track");
    assert!(row.selected && row.notes.is_empty());
    let t = row.data.as_ref().unwrap();
    assert_eq!(t.layers.len(), 2);
    for (id, color) in [(0x202, [12, 23, 34]), (0x302, [9, 8, 7])] {
        let cell = device.map.visible().find(|c| c.id == id).unwrap();
        assert_eq!(t.pixel(0, cell.region, device.map, cell, 0.)?, color);
    }
    assert_eq!(device.render(t)?.colors(0).unwrap(), plane);
    assert!(Device::new(0x0227, 3).unwrap().render(t).is_err());
    assert!(dock().render(t).is_err());
    assert!(dock().review("Other", &file).is_err());
    Ok(())
}

#[test]
fn packed_steps_preserve_every_millisecond_and_every_off_grid_boundary() -> Result<()> {
    let d = dock();
    let clip = solids((0..160u8).map(|i| (33 + u64::from(i % 11), [i, 100, 222])));
    let t = d.timeline(&clip)?;
    assert!(t.layers.len() < 10);
    for ms in 0..t.length {
        let expected = clip
            .frame_at(Duration::from_millis(u64::from(ms)), false)
            .unwrap();
        assert_eq!(
            t.sample(ms, crate::model::DOCK_ZONE, 0, None, 0.)?,
            expected.zone(0, 0, 1),
            "{ms}"
        );
    }
    let copy = d.render(&t)?;
    assert_eq!(copy.frame_count(), clip.frame_count());
    for n in 0..clip.frame_count() {
        assert_eq!(copy.frame_duration(n), clip.frame_duration(n));
        assert_eq!(copy.colors(n).unwrap()[0], clip.colors(n).unwrap()[0]);
    }
    Ok(())
}

#[test]
fn cumulative_rounding_short_loops_and_empty_or_over_budget_clips() -> Result<()> {
    let d = dock();
    let short = solids([(33, [0; 3]), (33, [1; 3])]);
    let review = d.review("Blink", &short)?;
    assert!(!review.entries[0].selected);
    assert_eq!(review.entries[0].data.as_ref().unwrap().length, 132);
    let clip = Animation::from_frames(
        Class::Link,
        1,
        5,
        (0..24).map(|n| (Duration::from_secs_f64(1. / 24.), vec![[n; 3]; 5])),
    )?;
    let timeline = d.timeline(&clip)?;
    assert_eq!(timeline.length, 1000);
    assert_eq!(d.render(&timeline)?.duration(), Duration::from_secs(1));
    let long = solids([(3_599_000, [12; 3]), (1_000, [42; 3])]);
    let timeline = d.timeline(&long)?;
    assert_eq!(timeline.length, MAX_LENGTH);
    assert!(!d.reduced_rate(&timeline));
    let exported = d.render(&timeline)?;
    assert_eq!(exported.frame_count(), 2);
    assert_eq!(exported.duration(), crate::chroma::animation::MAX_DURATION);
    assert_eq!(
        exported.frame_duration(0),
        Some(Duration::from_millis(3_599_000))
    );
    assert_eq!(exported.colors(1).unwrap()[0], [42; 3]);
    let dense = solids((0..34).map(|i| (1100, [i + 1; 3])));
    assert_eq!(d.timeline(&dense).unwrap_err().to_string(), COMPLEX);
    let unlit = Animation::from_frames(
        Class::Link,
        1,
        5,
        [(
            Duration::from_secs(1),
            vec![[0; 3], [6; 3], [0; 3], [0; 3], [0; 3]],
        )],
    )?;
    assert_eq!(d.timeline(&unlit).unwrap_err().to_string(), EMPTY);
    let dark = solids([(350, [0; 3])]);
    assert_eq!(d.timeline(&dark)?.layers.len(), 1);
    Ok(())
}

#[test]
fn finite_layer_exports_the_exact_stop_with_delay_and_pause() -> Result<()> {
    let mut timeline = Timeline::default();
    let mut layer = Layer::new(Kind::Static, timeline.length);
    layer.start = 75;
    layer.motion.period = Some(175);
    layer.motion.pause = 32;
    layer.motion.cycles = 2;
    layer.stops = [(0, [5, 90, 7]), (1000, [5, 90, 7])].into();
    timeline.layers = vec![layer];
    for kind in [Kind::Static, Kind::Gradient] {
        timeline.layers[0].kind = kind;
        let clip = dock().render(&timeline)?;
        assert_eq!(clip.frame_count(), 3);
        assert_eq!(clip.frame_duration(0), Some(Duration::from_millis(75)));
        assert_eq!(clip.frame_duration(1), Some(Duration::from_millis(414)));
        assert_eq!(clip.colors(1).unwrap()[0], [5, 90, 7]);
        assert_eq!(clip.colors(2).unwrap()[0], [0; 3]);
    }
    timeline.layers[0].end = 360;
    let clipped = dock().render(&timeline)?;
    assert_eq!(clipped.frame_duration(1), Some(Duration::from_millis(285)));
    timeline.layers[0].motion.period = Some(12);
    timeline.layers[0].motion.pause = 0;
    assert!(dock().render(&timeline).is_err());
    timeline.layers[0].kind = Kind::Wave;
    timeline.layers[0].motion.speed = Some(0);
    timeline.layers[0].motion.pause = 40;
    let stationary = dock().render(&timeline)?;
    assert_eq!(
        stationary.frame_duration(1),
        Some(Duration::from_millis(285))
    );
    Ok(())
}

#[test]
fn hour_export_bounds_work_and_keeps_late_dynamic_boundaries() -> Result<()> {
    let d = dock();
    let mut t = Timeline {
        length: MAX_LENGTH,
        ..Default::default()
    };
    t.layers[0].end = MAX_LENGTH - 500;
    t.layers[0].motion.period = Some(7_000);
    let mut tail = Layer::new(Kind::Static, MAX_LENGTH);
    tail.start = MAX_LENGTH - 500;
    tail.stops = [(0, [1, 2, 3]), (1000, [1, 2, 3])].into();
    t.layers.push(tail);
    assert!(d.reduced_rate(&t));
    let clip = d.render(&t)?;
    assert!(clip.frame_count() <= crate::chroma::animation::MAX_FRAMES);
    assert_eq!(clip.duration(), Duration::from_secs(3600));
    let last = clip.frame_count() - 1;
    assert_eq!(clip.frame_duration(last), Some(Duration::from_millis(500)));
    assert_eq!(clip.colors(last).unwrap()[0], [1, 2, 3]);
    Ok(())
}

#[test]
fn export_uses_only_selected_layers_and_rejects_live_inputs_collisions_and_subframe_cuts()
-> Result<()> {
    let d = dock();
    let mut t = Timeline {
        length: 101,
        level: 2,
        layers: vec![Layer::new(Kind::Gradient, 101)],
        ..Default::default()
    };
    let copy = d.render(&t)?;
    assert_eq!(copy.frame_count(), 3);
    assert_eq!(copy.duration(), Duration::from_millis(101));
    for (i, ms) in [0, 33, 67].into_iter().enumerate() {
        assert_eq!(
            copy.colors(i).unwrap()[0],
            t.sample(ms, crate::model::DOCK_ZONE, 0, None, 0.)?
        );
    }
    for kind in [Kind::Audio, Kind::Battery, Kind::Reactive] {
        let mut live = Layer::new(kind, 101);
        live.target = Some(Output::Mouse);
        t.layers.push(live);
        assert_eq!(d.render(&t)?.encode(), copy.encode());
        t.layers[1].target = Some(Output::Dock);
        assert!(d.render(&t).is_err());
        t.layers.pop();
    }
    t.layers[0] = Layer::new(Kind::Static, 29);
    assert!(d.render(&t).is_err());
    let strip = Device::new(0x0f1a, 0).unwrap();
    let mut t = Timeline::default();
    t.layers[0].target = Some(strip.output);
    t.layers[0].pixels = Some(layout::Selection {
        layout: 0,
        cells: BTreeSet::from([0x100]),
    });
    assert!(strip.render(&t).is_err());
    Ok(())
}
