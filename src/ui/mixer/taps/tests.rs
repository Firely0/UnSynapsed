//! Synthetic clocked button reports and offscreen cards. No I/O.
use super::faders::{Change, Fader};
use super::*;

const BOTH_MIC: Fader = Fader::Input(MIC, None);

fn fixture(scope: Id) -> (mpsc::Sender<Option<Event>>, Watch) {
    let (send, incoming) = mpsc::channel();
    let (stop, _) = mpsc::channel();
    let mut watch = Watch {
        scope,
        _stop: stop,
        incoming,
        ready: false,
        failed: false,
        observed: [0; 4],
        mixer: None,
        actions: Default::default(),
        after: Instant::now() - Duration::from_millis(100),
    };
    send.send(None).unwrap();
    assert_eq!(watch.read(None), None);
    assert!(watch.ready);
    (send, watch)
}

#[test]
fn first_press_stale_events_and_stopped_mixers_never_change_levels() {
    let (send, mut watch) = fixture(Id::new("tap"));
    let live = Some(Id::new("live"));
    let action = Assignment {
        change: Some(Change::Mute),
        fader: Some(BOTH_MIC),
    };
    for (i, (gesture, _)) in GESTURES.into_iter().enumerate() {
        assert_eq!(watch.read(live), None);
        watch.after = Instant::now() - Duration::from_millis(1);
        watch.actions[i] = action;
        send.send(Some((Instant::now(), gesture))).unwrap();
        assert_eq!(watch.read(live), None);
        assert_eq!(watch.observed[i], 1);
        send.send(Some((Instant::now() - Duration::from_secs(2), gesture)))
            .unwrap();
        assert_eq!(watch.read(live), None);
        assert_eq!(watch.observed[i], 1);
        send.send(Some((watch.after, gesture))).unwrap();
        assert_eq!(watch.read(live), None);
        send.send(Some((Instant::now(), gesture))).unwrap();
        assert_eq!(watch.read(live), action.binding());
        send.send(Some((Instant::now(), gesture))).unwrap();
        assert_eq!(watch.read(None), None);
        assert_eq!(watch.actions[i].binding(), None);
    }
    assert_eq!(watch.read(live), None);
    watch.actions[0] = action;
    send.send(Some((Instant::now(), TapGesture::Single)))
        .unwrap();
    drop(send);
    assert_eq!(watch.read(live), None);
    assert!(watch.failed && watch.actions.iter().all(|a| a.binding().is_none()));
}

#[test]
fn shortcuts_touch_only_live_faders_and_never_unmute() {
    let mut preset = Preset::default();
    Fader::Master(0).apply(&mut preset, Change::Up);
    BOTH_MIC.apply(&mut preset, Change::Mute);
    assert_eq!(preset, Preset::default());
    preset.outputs[0] = Some([1; 32]);
    preset.channels[MIC].source = Some(Feed::Input([2; 32]));
    Fader::Master(1).apply(&mut preset, Change::Down);
    assert_eq!(preset.master[1].value, 50);
    preset.outputs[1] = Some([3; 32]);
    let original = preset.clone();
    BOTH_MIC.apply(&mut preset, Change::Mute);
    BOTH_MIC.apply(&mut preset, Change::Up);
    assert_eq!(
        preset.channels[MIC].mix,
        [Level {
            enabled: false,
            value: 60
        }; 2]
    );
    for _ in 0..12 {
        Fader::Master(0).apply(&mut preset, Change::Down);
        BOTH_MIC.apply(&mut preset, Change::Up);
    }
    Fader::Master(0).apply(&mut preset, Change::Up);
    assert_eq!(preset.master[0].value, 0);
    assert_eq!(preset.master[1], original.master[1]);
    assert_eq!(
        preset.channels[MIC].mix,
        [Level {
            enabled: false,
            value: 100
        }; 2]
    );
    preset.master[0] = original.master[0];
    preset.channels[MIC].mix = original.channels[MIC].mix;
    assert_eq!(preset, original);
}

fn routed() -> Preset {
    let mut p = Preset {
        outputs: [Some([1; 32]), Some([2; 32])],
        ..Default::default()
    };
    for (i, channel) in p.channels.iter_mut().enumerate() {
        channel.visible = true;
        let key = [i as u8 + 3; 32];
        channel.source = Some(if Feed::Input(key).allowed(i) {
            Feed::Input(key)
        } else {
            Feed::Output(key)
        });
    }
    p
}

#[test]
fn tap_targets_only_change_the_reviewed_mix_or_linked_pair() {
    for i in 0..N {
        let mut p = routed();
        let both = Fader::Input(i, None);
        let stream = Fader::Input(i, Some(0));
        let playback = Fader::Input(i, Some(1));
        let mut expected = p.clone();
        stream.apply(&mut p, Change::Up);
        playback.apply(&mut p, Change::Down);
        assert_eq!(p, expected);
        both.apply(&mut p, Change::Down);
        expected.channels[i].edit(0, 40);
        stream.apply(&mut p, Change::Mute);
        expected.channels[i].mix[0].enabled = false;
        assert_eq!(p, expected);
        p.channels[i].linked = false;
        expected.channels[i].linked = false;
        stream.apply(&mut p, Change::Down);
        playback.apply(&mut p, Change::Up);
        expected.channels[i].edit(0, 30);
        expected.channels[i].edit(1, 50);
        assert_eq!(p, expected);
        p.monitor = true;
        expected.monitor = true;
        for fader in [both, playback] {
            for change in [Change::Up, Change::Down, Change::Mute] {
                fader.apply(&mut p, change);
            }
        }
        assert_eq!(p, expected);
        stream.apply(&mut p, Change::Down);
        expected.channels[i].edit(0, 20);
        assert_eq!(p, expected);
        p.outputs[0] = None;
        assert!(stream.available(&p, Change::Down));
        p.monitor = false;
        assert!(!stream.available(&p, Change::Down));
        assert!(playback.available(&p, Change::Down));
        p.channels[i].visible = false;
        assert!(!playback.available(&p, Change::Up));
        p.channels[i].visible = true;
        p.channels[i].source = None;
        assert!(!playback.available(&p, Change::Mute));
    }
    let mut p = routed();
    p.channels[MIC].source = Some(Feed::Output([5; 32]));
    assert!(!BOTH_MIC.available(&p, Change::Up));
    p.channels[MIC].source = Some(Feed::Input([0; 32]));
    assert!(!BOTH_MIC.available(&p, Change::Mute));
}

#[test]
fn queued_taps_cannot_switch_feed_mix_or_monitor_scope() {
    for fault in 0..6 {
        let mut p = routed();
        let (send, mut watch) = fixture(Id::new("tap"));
        let mixer = Some(faders::route(&p));
        assert_eq!(watch.read(mixer), None);
        watch.observed[2] = 1;
        watch.after = Instant::now() - Duration::from_millis(10);
        watch.actions[2].change = Some(Change::Up);
        assert!(watch.actions[2].binding().is_none());
        watch.actions[2].fader = Some(BOTH_MIC);
        p.channels[MIC].edit(1, 25);
        p.master[0].enabled = false;
        p.name = "New title".into();
        assert_eq!(mixer, Some(faders::route(&p)));
        send.send(Some((Instant::now(), TapGesture::Triple)))
            .unwrap();
        match fault {
            0 => p.monitor = true,
            1 => p.outputs.swap(0, 1),
            2 => p.channels[MIC].linked = false,
            3 => p.channels[MIC].source = Some(Feed::Input([101; 32])),
            4 => p.channels[MIC].visible = false,
            _ => p.channels[6].source = Some(Feed::Output([9; 32])),
        }
        let changed = Some(faders::route(&p));
        assert_ne!(mixer, changed);
        assert_eq!(watch.read(changed), None);
        assert_eq!(watch.observed[2], 2);
        assert_eq!(watch.actions[2].change, None);
        assert_eq!(watch.actions[2].fader, None);
        assert_eq!(watch.read(mixer), None);
        assert!(watch.actions[2].binding().is_none());
    }
}

#[test]
fn an_observed_double_tap_needs_a_separate_action_and_fader_choice() {
    use eframe::egui::{Event, PointerButton, Pos2, Rect, Shape, vec2};
    let ctx = Context::default();
    let (send, mut watch) = fixture(Id::new("tap"));
    let p = routed();
    let mixer = Some(faders::route(&p));
    send.send(Some((Instant::now(), TapGesture::Double)))
        .unwrap();
    assert_eq!(watch.read(mixer), None);
    let click = |watch: &mut Watch, label: &str| {
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420., 800.))),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    watch.assignments(ui, &p);
                },
            )
        };
        let pos = frame(vec![])
            .shapes
            .into_iter()
            .find_map(|item| {
                let Shape::Text(t) = item.shape else {
                    return None;
                };
                (t.galley.text() == label).then(|| t.visual_bounding_rect().center())
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Default::default(),
            }]);
        }
    };
    click(&mut watch, tr("Unassigned"));
    click(&mut watch, tr("Mute"));
    assert_eq!(watch.actions[1].change, Some(Change::Mute));
    assert!(watch.actions[1].binding().is_none());
    click(&mut watch, tr("Choose a fader"));
    let earlier = watch.after;
    click(
        &mut watch,
        &format!("{} · {}", tr(CHANNELS[MIC]), tr(OUTPUTS[1])),
    );
    let binding = Some((Fader::Input(MIC, Some(1)), Change::Mute));
    assert_eq!(watch.actions[1].binding(), binding);
    send.send(Some((earlier, TapGesture::Double))).unwrap();
    assert_eq!(watch.read(mixer), None);
    watch.after = Instant::now() - Duration::from_millis(2);
    send.send(Some((Instant::now(), TapGesture::Double)))
        .unwrap();
    assert_eq!(watch.read(mixer), binding);
    click(&mut watch, tr("Mute"));
    click(&mut watch, &format!("{} +10", tr("Volume up")));
    assert_eq!(watch.actions[1].change, Some(Change::Up));
    assert_eq!(watch.actions[1].binding(), None);
}

#[test]
fn translated_tap_controls_fit_a_narrow_card() {
    use crate::ui::style::{configure, configure_fonts};
    use eframe::egui::{Pos2, Rect, Shape, ViewportId, vec2};
    let ctx = Context::default();
    configure(&ctx);
    let (send, mut watch) = fixture(Id::new("tap"));
    let mut p = routed();
    p.channels[3].linked = false;
    let mixer = Some(faders::route(&p));
    for (gesture, _) in GESTURES {
        send.send(Some((Instant::now(), gesture))).unwrap();
    }
    assert_eq!(watch.read(mixer), None);
    watch.actions[0].change = Some(Change::Up);
    watch.actions[1] = Assignment {
        change: Some(Change::Mute),
        fader: Some(Fader::Input(3, Some(1))),
    };
    watch.actions[2] = Assignment {
        change: Some(Change::Down),
        fader: Some(BOTH_MIC),
    };
    let initial = Language::current();
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(340., 1400.))),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(1.5);
        let frame = crate::ui::offscreen_frame(&ctx, input, |ui| {
            card(ui, |ui| assert!(!watch.assignments(ui, &p)));
        });
        let target = format!("{} · {}", tr(CHANNELS[3]), tr(OUTPUTS[1]));
        let both = format!("{} · {}", tr(CHANNELS[MIC]), tr("Both"));
        for label in [
            tr("Choose a fader"),
            tr("Mute"),
            tr("Unassigned"),
            tr("Triple press"),
            &target,
            &both,
        ] {
            let found = frame.shapes.iter().any(|item| {
                let Shape::Text(t) = &item.shape else {
                    return false;
                };
                t.galley.text() == label
                    && item
                        .clip_rect
                        .expand(2.)
                        .contains_rect(t.visual_bounding_rect())
            });
            assert!(found, "{language:?} {label}");
        }
    }
    initial.activate();
}

#[test]
fn seiren_tap_checks_are_bound_to_the_visible_connection_and_preset() {
    let ctx = Context::default();
    for pid in [0x056a, 0x056f, 0x058e, 0x05a6] {
        let mut app = App::workspace(&ctx);
        let mut bank = app.mixer_presets().clone();
        let mut state = State {
            pid: Some(pid),
            ..Default::default()
        };
        app.hardware.connected = vec![pid];
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"left", 1));
        app.open_product(pid);
        app.open_section(
            PRODUCTS[&pid]
                .tabs()
                .iter()
                .position(|t| t.eq_ignore_ascii_case("Stream Mixer"))
                .unwrap(),
        );
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                focused: true,
                ..Default::default()
            },
            |ui| {
                state.tap_card(&app, ui, pid, &mut bank, false);
                assert!(state.taps.is_none() && state.session.is_none() && state.scan.is_none());
                let (_, scope) = target(&app, &ctx, pid, bank.current).unwrap();
                assert_ne!(target(&app, &ctx, pid, bank.current + 1).unwrap().1, scope);
                let (send, watch) = fixture(scope);
                state.taps = Some(watch);
                send.send(Some((Instant::now(), TapGesture::Triple)))
                    .unwrap();
                state.tap_card(&app, ui, pid, &mut bank, false);
                assert_eq!(state.taps.as_ref().unwrap().observed, [0, 0, 1, 0]);
                assert_eq!(&bank, app.mixer_presets());
                assert!(state.session.is_none());
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"left", 2));
                state.check_tap_scope(&app, &ctx, false);
                assert!(state.taps.is_none());
                state.taps = Some(fixture(target(&app, &ctx, pid, bank.current).unwrap().1).1);
            },
        );
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                focused: false,
                ..Default::default()
            },
            |_| {
                state.check_tap_scope(&app, &ctx, false);
            },
        );
        assert!(state.taps.is_none() && app.library.products.is_empty());
    }
}
