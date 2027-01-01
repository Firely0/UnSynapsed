use super::super::{Render, dsp::Tap};
use super::*;
use std::sync::atomic::Ordering;

#[test]
fn routes_must_be_explicit_distinct_and_current() {
    let mut p = Preset::default();
    assert!(p.validate_routes().is_err());
    p.outputs[0] = Some([1; 32]);
    assert!(p.validate_routes().is_err());
    p.channels[MIC].source = Some(Feed::Input([2; 32]));
    assert!(p.validate_routes().is_ok());
    p.monitor = true;
    assert!(p.validate_routes().is_err());
    p.outputs[1] = p.outputs[0];
    assert!(p.validate_routes().is_err());
    p.outputs[1] = Some([3; 32]);
    p.channels[HEADPHONES].source = Some(Feed::Output([3; 32]));
    assert!(p.validate_routes().is_err());
    p.channels[HEADPHONES].source = Some(Feed::Output([4; 32]));
    p.channels[0] = p.channels[HEADPHONES];
    assert!(p.validate_routes().is_err());
    p.channels[0].visible = false;
    let mut devices = Devices {
        returns: Default::default(),
        inputs: outputs::describe(&("mic".into(), vec![("mic".into(), "Mic".into(), Some(1422))]))
            .unwrap(),
        outputs: outputs::describe(&(
            "one".into(),
            ["one", "two", "input"]
                .into_iter()
                .map(|id| (id.into(), id.into(), None))
                .collect(),
        ))
        .unwrap(),
    };
    assert!(p.check(1422, &devices).is_err());
    p.outputs = [Some(outputs::key("one")), Some(outputs::key("two"))];
    p.channels[MIC].source = Some(Feed::Input(outputs::key("mic")));
    p.channels[HEADPHONES].source = Some(Feed::Output(outputs::key("input")));
    p.check(1422, &devices).unwrap();
    assert!(p.check(1446, &devices).is_err());
    assert!(p.check(0, &devices).is_err());
    devices
        .outputs
        .available
        .retain(|o| o.key != outputs::key("two"));
    assert!(p.check(1422, &devices).is_err());
}
#[test]
fn mixer_presets_keep_stable_ids_and_do_not_reuse_deleted_shortcuts() {
    let mut b = Bank::default();
    assert!(b.pristine());
    assert!(b.remove().is_err());
    b.presets.get_mut(&1).unwrap().channels[MIC].edit(1, 87);
    b.add(true).unwrap();
    assert_eq!(b.presets[&2].channels[MIC].mix[0].value, 87);
    b.remove().unwrap();
    b.add(false).unwrap();
    assert_eq!(b.current, 3);
    assert_eq!(b.presets[&3].channels[MIC].mix[0].value, 50);
    b.validate().unwrap();
    assert_eq!(
        b,
        serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap()
    );
    b.presets.get_mut(&3).unwrap().name = " default PRESET ".into();
    assert!(b.validate().is_err());
    b.presets.get_mut(&3).unwrap().name = "New".into();
    b.presets.get_mut(&3).unwrap().master[0].value = 101;
    assert!(b.validate().is_err());
}
#[test]
fn split_mix_mutes_monitor_and_stop_apply_on_the_next_audio_block() {
    let mut p = Preset::default();
    p.channels[MIC].linked = false;
    p.channels[MIC].edit(0, 80);
    p.channels[MIC].edit(1, 30);
    p.master[1].value = 100;
    let live = Live::new(&p);
    let mut buses: [Mixdown; 2] = std::array::from_fn(|i| {
        let feed = Tap::new(48000);
        feed.feed(12000, 2, |s| if s % 2 == 0 { 0.5 } else { -0.5 });
        Mixdown::new(i, live.clone(), vec![(MIC, feed)], 48000)
    });
    let check = |buses: &mut [Mixdown; 2], expected: [f32; 2]| {
        for (bus, value) in buses.iter_mut().zip(expected) {
            let mut out = [f32::NAN; 1025];
            bus.render(out.len(), 4, |i, v| out[i] = v);
            assert!(out.iter().all(|x| x.is_finite()));
            assert!((out[1020] - value).abs() < 0.0001);
            assert!((out[1021] + value).abs() < 0.0001);
            assert_eq!(&out[1022..], &[0.; 3]);
        }
    };
    check(&mut buses, [0., 0.]);
    live.bus.opened.store(true, Ordering::Release);
    check(&mut buses, [0.2, 0.15]);
    p.monitor = true;
    live.set_levels(&p);
    check(&mut buses, [0.2, 0.4]);
    p.channels[MIC].mix[0].enabled = false;
    live.set_levels(&p);
    check(&mut buses, [0., 0.]);
    p.monitor = false;
    live.set_levels(&p);
    check(&mut buses, [0., 0.15]);
    live.bus.stop();
    check(&mut buses, [0., 0.]);
}

#[test]
fn muted_capture_cannot_play_on_release_even_between_render_callbacks() {
    for blocks in [0, 30] {
        let mut preset = Preset::default();
        let live = Live::new(&preset);
        let taps: [Tap; 2] = std::array::from_fn(|_| Tap::new(48_000));
        let mut buses: [Mixdown; 2] = std::array::from_fn(|bus| {
            Mixdown::new(bus, live.clone(), vec![(MIC, taps[bus].clone())], 48_000)
        });
        live.bus.opened.store(true, Ordering::Release);
        let capture = |value| {
            for tap in &taps {
                tap.feed(480, 1, |_| value);
            }
        };
        let mut render = || {
            std::array::from_fn::<_, 2, _>(|i| {
                let mut peak = 0f32;
                buses[i].render(960, 2, |_, v| peak = peak.max(v.abs()));
                peak
            })
        };
        for _ in 0..20 {
            capture(0.);
            render();
        }
        preset.channels[MIC].mix[0].enabled = false;
        live.set_levels(&preset);
        for _ in 0..blocks {
            capture(0.6);
            assert_eq!(render()[0], 0.);
        }
        // The last block arrives during mute and is first read after release.
        capture(0.6);
        preset.channels[MIC].mix[0].enabled = true;
        live.set_levels(&preset);
        let mut monitor = 0f32;
        for _ in 0..12 {
            capture(0.);
            let [stream, other] = render();
            assert_eq!(stream, 0.);
            monitor = monitor.max(other);
        }
        assert!(monitor > 0.1);
        capture(0.4);
        assert!((0..12).any(|_| {
            capture(0.);
            render()[0] > 0.05
        }));
    }
}

#[test]
fn mixer_hosts_use_the_right_microphone_and_can_monitor_without_one() -> Result<()> {
    let mut devices = Devices {
        returns: Default::default(),
        inputs: capture_list(&outputs::Endpoints::default())?,
        outputs: outputs::describe(&(
            "out".into(),
            vec![
                ("out".into(), "Output".into(), None),
                ("src".into(), "Game".into(), None),
            ],
        ))?,
    };
    let mut p = Preset::default();
    p.outputs[0] = Some(outputs::key("out"));
    p.channels[HEADPHONES].source = Some(Feed::Output(outputs::key("src")));
    let mut hosts: Vec<u16> = crate::catalog::PRODUCTS
        .keys()
        .copied()
        .filter(|&id| supported(id))
        .collect();
    hosts.sort_unstable();
    assert_eq!(hosts, [1346, 1347, 1386, 1391, 1422, 1446, 3334, 3337]);
    for &id in &hosts {
        p.check(id, &devices)?;
    }
    p.channels[MIC].source = Some(Feed::Input(outputs::key("in")));
    assert!(p.check(3334, &devices).is_err());
    for id in hosts {
        devices.inputs =
            outputs::describe(&("in".into(), vec![("in".into(), "External".into(), None)]))?;
        assert_eq!(p.check(id, &devices).is_ok(), matches!(id, 3334 | 3337));
        devices.inputs.available[0].pid = Some(id);
        p.check(id, &devices)?;
    }
    assert!(!supported(1342));
    Ok(())
}

#[test]
fn console_checks_capture_identity_and_separates_four_buses() -> Result<()> {
    use console::{Console, PID};
    let devices = Devices {
        returns: Default::default(),
        inputs: outputs::describe(&(
            "xlr".into(),
            vec![
                ("xlr".into(), "XLR".into(), Some(PID)),
                ("webcam".into(), "Webcam".into(), None),
            ],
        ))?,
        outputs: outputs::describe(&(
            "head".into(),
            ["head", "stream", "line", "chat", "game"]
                .into_iter()
                .map(|id| (id.into(), id.into(), None))
                .collect(),
        ))?,
    };
    let mut p = Console::default();
    assert!(p.check(&devices).is_err());
    p.sources[0] = Some(Feed::Input(outputs::key("webcam")));
    p.sources[3] = Some(Feed::Output(outputs::key("game")));
    p.destinations = ["head", "stream", "line", "chat"].map(|s| Some(outputs::key(s)));
    p.routing[0][0] = true;
    assert!(p.check(&devices).is_err());
    p.sources[0] = Some(Feed::Input(outputs::key("xlr")));
    p.check(&devices)?;
    let mut stale = p;
    stale.destinations[2] = Some(outputs::key("game"));
    assert!(stale.check(&devices).is_err());
    stale.destinations[2] = p.destinations[0];
    assert!(stale.check(&devices).is_err());
    p.routing[1][3] = true;
    p.routing[2][0] = true;
    p.routing[2][3] = true;
    p.inputs[0].value = 80;
    p.inputs[3].value = 20;
    let live = Live::new(&p);
    live.bus.opened.store(true, Ordering::Release);
    let mut buses: [Mixdown; 4] = std::array::from_fn(|bus| {
        let mic = Tap::new(48000);
        mic.feed(12000, 2, |i| if i % 2 == 0 { 0.5 } else { 0. });
        let game = Tap::new(48000);
        game.feed(12000, 2, |i| if i % 2 == 1 { 0.5 } else { 0. });
        Mixdown::new(bus, live.clone(), vec![(0, mic), (3, game)], 48000)
    });
    for (bus, expected) in buses
        .iter_mut()
        .zip([[0.2, 0.], [0., 0.05], [0.2, 0.05], [0., 0.]])
    {
        let mut peak = [0f32; 2];
        bus.render(1024, 2, |i, v| peak[i % 2] = peak[i % 2].max(v.abs()));
        for i in 0..2 {
            assert!((peak[i] - expected[i]).abs() < 0.001, "{peak:?}");
        }
    }
    p.outputs[2].enabled = false;
    live.set_levels(&p);
    buses[2].render(128, 2, |_, v| assert_eq!(v, 0.));
    Ok(())
}

#[test]
fn virtual_cable_return_is_blocked_on_every_bus_even_while_muted() {
    let input = outputs::key("to-app");
    let output = outputs::key("from-app");
    let devices = Devices {
        inputs: outputs::describe(&(
            "to-app".into(),
            vec![("to-app".into(), "Cable".into(), None)],
        ))
        .unwrap(),
        outputs: outputs::describe(&(
            "from-app".into(),
            vec![
                ("from-app".into(), "Cable".into(), None),
                ("desk".into(), "Cable".into(), None),
            ],
        ))
        .unwrap(),
        returns: [(input, output)].into(),
    };
    let mut p = Preset::default();
    p.channels[MIC].source = Some(Feed::Input(input));
    for bus in 0..2 {
        p.outputs = [None; 2];
        p.outputs[bus] = Some(output);
        p.master[bus].enabled = false;
        assert!(p.check(0xd06, &devices).is_err());
        p.outputs[bus] = Some(outputs::key("desk"));
        p.check(0xd06, &devices).unwrap();
    }
    let mut c = console::Console::default();
    c.sources[5] = Some(Feed::Input(input));
    for bus in 0..console::BUSES.len() {
        c.destinations = [None; 4];
        c.destinations[bus] = Some(output);
        c.routing[bus][5] = true;
        c.muted[bus][5] = true;
        assert!(c.check(&devices).is_err());
        c.destinations[bus] = Some(outputs::key("desk"));
        c.check(&devices).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn paired_cables_are_compared_by_adapter_and_direction_only() {
    use super::super::cable::Port;
    let port = |flow, id: &str, adapter: &str| Port {
        adapter: adapter.into(),
        id: id.into(),
        label: "Cable".into(),
        flow,
        default_output: false,
    };
    let ports = [
        port(Flow::Playback, "one", "A"),
        port(Flow::Capture, "two", "A"),
        port(Flow::Playback, "three", "B"),
    ];
    assert_eq!(
        cable_returns(&ports),
        [(outputs::key("two"), outputs::key("one"))].into()
    );
}
