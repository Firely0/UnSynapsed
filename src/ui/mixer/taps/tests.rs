//! Synthetic clocked button reports and offscreen cards. No I/O.
use super::*;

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
        actions: [None; 4],
        after: Instant::now() - Duration::from_millis(100),
    };
    send.send(None).unwrap();
    assert_eq!(watch.read(false), None);
    assert!(watch.ready);
    (send, watch)
}

#[test]
fn first_press_stale_events_and_stopped_mixers_never_change_levels() {
    let (send, mut watch) = fixture(Id::new("tap"));
    let action = Some((Fader::Mic, Change::Mute));
    for (i, (gesture, _)) in GESTURES.into_iter().enumerate() {
        watch.actions[i] = action;
        send.send(Some((Instant::now(), gesture))).unwrap();
        assert_eq!(watch.read(true), None);
        assert_eq!(watch.observed[i], 1);
        send.send(Some((Instant::now() - Duration::from_secs(2), gesture)))
            .unwrap();
        assert_eq!(watch.read(true), None);
        assert_eq!(watch.observed[i], 1);
        send.send(Some((watch.after, gesture))).unwrap();
        assert_eq!(watch.read(true), None);
        send.send(Some((Instant::now(), gesture))).unwrap();
        assert_eq!(watch.read(true), action);
        send.send(Some((Instant::now(), gesture))).unwrap();
        assert_eq!(watch.read(false), None);
        assert_eq!(watch.actions[i], None);
    }
    watch.actions[0] = action;
    send.send(Some((Instant::now(), TapGesture::Single)))
        .unwrap();
    drop(send);
    assert_eq!(watch.read(true), None);
    assert!(watch.failed && watch.actions.iter().all(Option::is_none));
}

#[test]
fn shortcuts_touch_only_live_faders_and_never_unmute() {
    let mut preset = Preset::default();
    Fader::Master(0).apply(&mut preset, Change::Up);
    Fader::Mic.apply(&mut preset, Change::Mute);
    assert_eq!(preset, Preset::default());
    preset.outputs[0] = Some([1; 32]);
    preset.channels[MIC].source = Some(Feed::Input([2; 32]));
    let original = preset.clone();
    Fader::Mic.apply(&mut preset, Change::Mute);
    Fader::Mic.apply(&mut preset, Change::Up);
    assert_eq!(
        preset.channels[MIC].mix,
        [Level {
            enabled: false,
            value: 60
        }; 2]
    );
    for _ in 0..12 {
        Fader::Master(0).apply(&mut preset, Change::Down);
        Fader::Master(1).apply(&mut preset, Change::Down);
        Fader::Mic.apply(&mut preset, Change::Up);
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
