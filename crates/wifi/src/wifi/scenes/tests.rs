use super::*;
use crate::studio::{Output, ambient, quick};
use crate::wifi::{hue::Area, room};
use std::time::Duration;

fn mixed() -> Timeline {
    let mut mouse = Layer::new(Kind::Static, 4000);
    mouse.target = Some(Output::Mouse);
    mouse.name = "Mouse only".into();
    let mut t = Timeline {
        layers: vec![mouse, Layer::new(Kind::Tidal, 4000)],
        ambient: Some(ambient::Preset {
            region: [0, 0, 100, 100],
            spatial: true,
            rate: Default::default(),
            tuning: Default::default(),
            overlay: None,
        }),
        ..Default::default()
    };
    t.positions.insert(Output::Mouse, [43, 0]);
    t
}

#[test]
fn a_mixed_scene_needs_a_review_and_only_sends_the_visible_base() {
    let mut t = mixed();
    let mut zone = Layer::new(Kind::Static, 4000);
    zone.mask.insert(5);
    t.layers.extend([
        zone,
        Layer::new(Kind::Reactive, 4000),
        Layer::new(Kind::Battery, 4000),
    ]);
    let mut screen = Layer::new(Kind::Static, 4000);
    screen.quick = Some(quick::Live {
        screen: Some(quick::Area([0, 0, 100, 100])),
        ..Default::default()
    });
    t.layers.push(screen);
    let mut hidden = Layer::new(Kind::Fire, 4000);
    hidden.visible = false;
    t.layers.push(hidden);
    t.validate().unwrap();
    let original = t.clone();
    let mut scenes = Scenes::default();
    assert!(!room::compatible(&t) && !Area::supports(&t));
    assert!(scenes.play("Desk", &t).is_err());
    assert!(Show::temporary(&t).is_err());
    let review = Review::new(&t).unwrap();
    assert!(review.mixed());
    assert_eq!(review.counts(), (1, 6));
    assert_eq!(review.layers().filter(|(_, ok)| *ok).count(), 1);
    let show = scenes.reviewed("Desk", review);
    let projected = show.timeline();
    assert!(room::compatible(projected) && Area::supports(projected));
    assert_eq!(projected.layers, [t.layers[1].clone()]);
    assert!(!projected.has_ambient_settings() && projected.positions.is_empty());
    assert_eq!((projected.length, projected.level), (t.length, t.level));
    assert_eq!(t, original);

    t.layers[1].visible = false;
    assert!(Review::new(&t).is_none());
    t.layers[1].visible = true;
    t.length = 0;
    assert!(Review::new(&t).is_none());
}

#[test]
fn only_active_global_audio_needs_a_lan_color_grant() -> Result<()> {
    let mut t = Timeline::default();
    t.layers.push(Layer::new(Kind::Audio, 4000));
    let mut scenes = Scenes::default();
    for show in [scenes.play("Meter", &t)?, Show::temporary(&t)?] {
        assert!(show.check_meter().is_err() && show.meter().is_err());
    }
    t.layers[1].target = Some(Output::Mouse);
    let show = scenes.reviewed("Meter", Review::new(&t).unwrap());
    show.check_meter()?;
    assert!(show.meter()?.is_none());
    t.layers[1].target = None;
    t.layers[1].visible = false;
    let unlit = scenes.play("Meter", &t)?;
    unlit.check_meter()?;
    assert!(unlit.meter()?.is_none());
    Ok(())
}

#[test]
fn random_starts_belong_to_the_room_playback_and_stay_out_of_saved_layers() -> Result<()> {
    use crate::studio::Trigger;

    let mut t = Timeline::default();
    let mut wave = Layer::new(Kind::Wave, t.length);
    wave.motion.trigger = Some(Trigger::Random);
    t.layers = vec![wave, Layer::new(Kind::Breathing, t.length)];
    let saved = serde_json::to_vec(&t)?;
    let mut scenes = Scenes::default();
    let lamp = scenes.play("Random wave", &t)?;
    let area = scenes.reviewed("Random wave", Review::new(&t).unwrap());
    assert!(lamp.track().unwrap().same(&area.track().unwrap()));
    assert_eq!(lamp.timeline(), area.timeline());
    for show in [lamp, area, Show::temporary(&t)?] {
        // The playback-only phase changes the random layer even when
        // it happens to render the very same color as the preview.
        assert_ne!(show.timeline().layers[0], t.layers[0]);
        assert_eq!(show.timeline().layers[1], t.layers[1]);
        assert_eq!(serde_json::to_vec(show.timeline())?, saved);
    }
    assert_eq!(serde_json::to_vec(&t)?, saved);
    Ok(())
}

#[test]
fn one_live_revision_shares_time_across_two_lamps_and_an_area() {
    let base = mixed();
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    let mut scenes = Scenes::default();
    let review = Review::new(&base).unwrap();
    let lamp = scenes.join("Desk", review, now);
    let strip = scenes.join("Desk", review, at(970));
    let hue = scenes.join("Desk", review, at(1508));
    for show in [&lamp, &strip, &hue] {
        assert!(show.track().unwrap().same(&lamp.track().unwrap()));
        assert_eq!(show.time(at(1508), at(4980)), 980);
        assert_eq!(show.time(at(1508), at(8010)), 10);
    }
    drop(strip);
    let rejoined = scenes.join("Desk", review, at(8010));
    assert_eq!(rejoined.time(at(8010), at(8681)), 681);
    let mut saved = BTreeMap::from([("Desk".into(), base.clone())]);
    scenes.changed(&saved);
    assert!(lamp.track().unwrap().matches("Desk"));

    // Even an edit to an excluded layer makes the review out of date.
    saved.get_mut("Desk").unwrap().layers[0].name = "Logo".into();
    scenes.changed(&saved);
    for old in [&lamp, &hue, &rejoined] {
        assert!(!old.track().unwrap().matches("Desk"));
        assert_eq!(old.time(at(8010), at(9000)), 1000);
    }
    let updated = scenes.join("Desk", Review::new(&saved["Desk"]).unwrap(), at(9000));
    assert_eq!(updated.time(at(9000), at(9000)), 0);
    let same = saved.remove("Desk").unwrap();
    saved.insert("New".into(), same);
    scenes.changed(&saved);
    assert!(!updated.track().unwrap().current());
    let renamed = scenes.join("New", Review::new(&saved["New"]).unwrap(), at(9100));
    assert!(renamed.track().unwrap().matches("New"));
    scenes.changed(&BTreeMap::new());
    assert!(!renamed.track().unwrap().current());
    let recreated = scenes.join("New", Review::new(&saved["New"]).unwrap(), at(9400));
    assert!(!renamed.track().unwrap().same(&recreated.track().unwrap()));
    assert_eq!(recreated.time(at(9400), at(9512)), 112);
    drop(recreated);
    let restarted = scenes.join("New", Review::new(&saved["New"]).unwrap(), at(9600));
    assert_eq!(restarted.time(at(9800), at(9820)), 220);
}
