use super::*;
use p::ChannelPosition::*;

fn sink(index: u32, name: &str, driver: &CStr) -> p::SinkInfo {
    let mut s = p::SinkInfo::new_dummy(index);
    s.name = CString::new(name).unwrap();
    s.driver = Some(driver.into());
    s.monitor_source_index = Some(index + 7);
    s.monitor_source_name = Some(CString::new(format!("{name}.monitor")).unwrap());
    s.owner_module_index = Some(index + 2);
    s
}

pub(in super::super) fn null() -> p::SinkInfo {
    // Observed in a private PulseAudio 16.1 server.
    let mut s = sink(1, "movie", c"module-null-sink.c");
    s.props.set_bytes(c"device.class", b"abstract\0");
    s.flags = p::SinkFlags::LATENCY | p::SinkFlags::DECIBEL_VOLUME;
    s.sample_spec = spec(6);
    s.channel_map =
        p::ChannelMap::new([FrontLeft, FrontRight, FrontCenter, Lfe, SideLeft, SideRight]);
    s
}

pub(in super::super) fn alsa() -> p::SinkInfo {
    // Relevant fields, with identifiers removed, from
    // https://askubuntu.com/questions/1449511
    let mut s = sink(3, "alsa_output.platform-Example", c"module-alsa-card.c");
    s.card_index = Some(2);
    s.flags = p::SinkFlags::HARDWARE;
    s.props.set_bytes(c"device.api", b"alsa\0");
    s.props.set_bytes(c"device.class", b"sound\0");
    s.props.set_bytes(c"alsa.card", b"0\0");
    s
}

pub(in super::super) fn pipewire() -> p::SinkInfo {
    let mut s = null();
    s.driver = Some(c"PipeWire".into());
    s.owner_module_index = None;
    s.monitor_source_index = Some(s.index);
    s.props = p::Props::new();
    s.props.set_bytes(c"media.class", b"Audio/Sink\0");
    s.props
        .set_bytes(c"factory.name", b"support.null-audio-sink\0");
    s.props.set_bytes(c"object.serial", b"29\0");
    s.props.set_bytes(c"node.virtual", b"true\0");
    s
}

fn monitor(s: &p::SinkInfo) -> p::SourceInfo {
    let mut props = s.props.clone();
    props.set_bytes(c"device.class", b"monitor\0");
    p::SourceInfo {
        index: s.monitor_source_index.unwrap(),
        name: s.monitor_source_name.clone().unwrap(),
        monitor_of_sink_index: Some(s.index),
        monitor_of_sink_name: Some(s.name.clone()),
        driver: s.driver.clone(),
        owner_module_index: s.owner_module_index,
        card_index: s.card_index,
        sample_spec: s.sample_spec,
        channel_map: s.channel_map,
        props,
        ..Default::default()
    }
}

#[test]
fn headphone_picker_keeps_playback_only_hardware_and_excludes_virtual_and_network_sinks() {
    let mut remote = alsa();
    remote.name = c"alsa_output.remote".into();
    remote.index = 9;
    remote.monitor_source_name = Some(c"alsa_output.remote.monitor".into());
    remote.flags |= p::SinkFlags::NETWORK;
    // A virtual PipeWire session can play to physical hardware even when
    // that output has no monitor suitable for the source picker.
    let pw = super::super::tests::mock(7, "alsa_output.headphones");
    let rows = [alsa(), null(), pw, remote, super::super::tests::surround()];
    let keys = rows
        .each_ref()
        .map(|s| outputs::key(s.name.to_str().unwrap()));
    let graph = Graph {
        sinks: rows.into(),
        default: Some(c"movie".into()),
    };
    let devices = capabilities(&graph, |_| None).unwrap();
    let choices = crate::catalog::levels::surround::system::Choices {
        outputs: outputs::describe(&devices.endpoints).unwrap(),
        sources: devices.sources,
        temporary: system::TemporaryOutput::Available,
        redirect_targets: devices.redirect_targets,
    };
    assert_eq!(choices.outputs.active, keys[1]);
    assert_eq!(choices.sources, [(keys[0], 2), (keys[1], 6)]);
    assert_eq!(
        keys.map(|key| choices.output_allowed(key)),
        [true, false, true, false, false]
    );
    assert!(!choices.output_allowed(outputs::key("missing")));
    let loopback = capabilities(
        &Graph {
            sinks: vec![pipewire()],
            ..graph
        },
        |_| None,
    )
    .unwrap();
    assert_eq!(loopback.sources, [(keys[1], 6)]);
    assert!(loopback.redirect_targets.is_empty());
}

#[test]
fn one_pulse_snapshot_preserves_output_keys_labels_and_verified_usb_products() {
    let mut speaker = alsa();
    speaker.description = Some(c"Headphones".into());
    let label = speaker.name.to_str().unwrap();
    let mut tap = null();
    tap.description = None;
    let mut graph = Graph {
        sinks: vec![tap, speaker.clone()],
        default: Some(speaker.name.clone()),
    };
    let devices = capabilities(&graph, |card| (card == 0).then_some(0x55a)).unwrap();
    let list = outputs::describe(&devices.endpoints).unwrap();
    assert!(!devices.pipewire);
    assert_eq!(list.active, outputs::key(label));
    assert_eq!(list.label(list.active), "Nommo V2 Pro");
    assert_eq!(list.available[1].pid, Some(0x55a));
    assert_eq!(list.label(outputs::key("movie")), "movie");
    assert!(list.available[0].pid.is_none());

    graph.sinks[1].props.set_bytes(c"api.alsa.card", b"1\0");
    let changed = capabilities(&graph, |_| panic!("conflicting cards")).unwrap();
    assert!(changed.redirect_targets.is_empty());
    graph.sinks[1].name = c"@DEFAULT_SINK@".into();
    assert!(outputs::describe(&capabilities(&graph, |_| None).unwrap().endpoints).is_err());
    graph.default = None;
    assert!(capabilities(&graph, |_| None).is_err());
}

#[test]
fn preview_rechecks_hardware_before_and_after_opening_the_pinned_stream() {
    for speaker in [
        alsa(),
        super::super::tests::mock(7, "alsa_output.headphones"),
    ] {
        let name = speaker.name.to_str().unwrap();
        let (index, target) = Destination::resolve(&[speaker.clone(), null()], name).unwrap();
        assert_eq!(index, speaker.index);
        assert!(Destination::read(&speaker).as_ref() == Some(&target));
        assert!(Destination::resolve(&[speaker.clone(), speaker.clone()], name).is_err());
        assert!(Destination::resolve(&[speaker.clone(), null()], "movie").is_err());
        assert!(Destination::resolve(&[null()], name).is_err());
        let mut replaced = speaker.clone();
        replaced.card_index = Some(41);
        assert!(Destination::read(&replaced).as_ref() != Some(&target));
        let mut network = speaker.clone();
        network.flags |= p::SinkFlags::NETWORK;
        let mut virtual_sink = null();
        virtual_sink.index = speaker.index;
        virtual_sink.name = speaker.name.clone();
        virtual_sink.monitor_source_name = Some(CString::new(format!("{name}.monitor")).unwrap());
        for unsafe_target in [virtual_sink, network] {
            assert!(Destination::read(&unsafe_target).is_none());
            assert!(Destination::resolve(&[unsafe_target], name).is_err());
        }
    }
}

#[test]
fn native_pulse_allows_independent_alsa_and_bluetooth_but_no_null_destination() {
    // https://bbs.archlinux.org/viewtopic.php?id=238407
    let mut bt = sink(8, "bluez_sink.Example", c"module-bluez5-device.c");
    bt.flags = p::SinkFlags::HARDWARE;
    bt.props.set_bytes(c"device.api", b"bluez\0");
    bt.props.set_bytes(c"device.class", b"sound\0");
    bt.props.set_bytes(c"device.bus", b"bluetooth\0");
    bt.props.set_bytes(c"device.string", b"02:00:00:00:00:01\0");
    let wireless = Endpoint::read(&bt).unwrap();
    let speakers = Endpoint::read(&alsa()).unwrap();
    let movie = Endpoint::read(&null()).unwrap();
    assert!(movie.independent(&speakers));
    assert!(movie.independent(&wireless));
    assert!(speakers.independent(&wireless));
    assert!(!wireless.independent(&movie));
    assert!(!speakers.independent(&speakers));
    bt.props.set_bytes(c"device.string", b"invalid\0");
    assert!(Endpoint::read(&bt).is_none());

    // ALSA's null PCM can carry both HARDWARE and class sound. It has no
    // backing card even if it is presented as a normal stereo sink.
    let mut simulated = sink(4, "alsa_output.mock", c"module-alsa-sink.c");
    simulated.flags = p::SinkFlags::HARDWARE;
    simulated.props.set_bytes(c"device.api", b"alsa\0");
    simulated.props.set_bytes(c"device.class", b"sound\0");
    simulated.props.set_bytes(c"device.string", b"null\0");
    assert!(Endpoint::read(&simulated).is_none());
    simulated.props.set_bytes(c"alsa.card", b"0\0");
    assert!(Endpoint::read(&simulated).is_none());
}

#[test]
fn aliases_and_reused_device_identifiers_cannot_feed_the_renderer_back_into_itself() {
    let first = Endpoint::read(&alsa()).unwrap();
    let mut second = alsa();
    second.index += 1;
    second.name = c"alsa_output.other".into();
    second.monitor_source_name = Some(c"alsa_output.other.monitor".into());
    second.monitor_source_index = Some(83);
    second.owner_module_index = Some(82);
    second.card_index = Some(81);
    assert!(!first.independent(&Endpoint::read(&second).unwrap()));
    second.props.set_bytes(c"alsa.card", b"1\0");
    let different = Endpoint::read(&second).unwrap();
    assert!(first.independent(&different));
    for alias in [
        Endpoint {
            owner: first.owner,
            ..different.clone()
        },
        Endpoint {
            card: first.card,
            ..different.clone()
        },
        Endpoint {
            monitor: first.monitor,
            ..different
        },
    ] {
        assert!(!first.independent(&alias));
    }
    assert!(unique(&[alsa(), second.clone()]).is_ok());
    second.index = first.index;
    assert!(unique(&[alsa(), second.clone()]).is_err());
    second.index += 1;
    second.name = first.name.clone();
    assert!(unique(&[alsa(), second]).is_err());
}

#[test]
fn monitor_must_match_in_both_directions_including_per_channel_order() {
    for sink in [null(), alsa(), pipewire()] {
        let endpoint = Endpoint::read(&sink).unwrap();
        let good = monitor(&sink);
        assert!(endpoint.owns(&good));
        let mut mic = good.clone();
        mic.monitor_of_sink_index = None;
        mic.monitor_of_sink_name = None;
        assert!(!endpoint.owns(&mic));
        let mut swapped = good.channel_map.into_iter().collect::<Vec<_>>();
        swapped.swap(0, 1);
        for changed in [
            p::SourceInfo {
                index: 984,
                ..good.clone()
            },
            p::SourceInfo {
                name: c"other.monitor".into(),
                ..good.clone()
            },
            p::SourceInfo {
                monitor_of_sink_index: Some(76),
                ..good.clone()
            },
            p::SourceInfo {
                monitor_of_sink_name: Some(c"other".into()),
                ..good.clone()
            },
            p::SourceInfo {
                owner_module_index: Some(80),
                ..good.clone()
            },
            p::SourceInfo {
                card_index: Some(81),
                ..good.clone()
            },
            p::SourceInfo {
                flags: p::SourceFlags::NETWORK,
                ..good.clone()
            },
            p::SourceInfo {
                sample_spec: spec(1),
                ..good.clone()
            },
            p::SourceInfo {
                channel_map: p::ChannelMap::new(swapped),
                ..good.clone()
            },
        ] {
            assert!(!endpoint.owns(&changed));
        }
        let mut other = good;
        if endpoint.serial.is_some() {
            other.props.set_bytes(c"object.serial", b"207\0");
            assert!(!endpoint.owns(&other));
        }
        other.props.set_bytes(c"device.class", b"sound\0");
        assert!(!endpoint.owns(&other));
    }
}

#[test]
fn unsupported_filters_networks_and_ambiguous_positions_are_omitted() {
    let mut pw = pipewire();
    pw.props.set_bytes(c"target.object", b"other\0");
    assert!(Endpoint::read(&pw).is_none());
    let mut native = null();
    native.driver = Some(c"module-remap-sink.c".into());
    assert!(Endpoint::read(&native).is_none());
    let mut network = alsa();
    network.flags |= p::SinkFlags::NETWORK;
    let mut duplicate = null();
    duplicate.channel_map =
        p::ChannelMap::new([FrontLeft, FrontRight, FrontCenter, Lfe, SideLeft, SideLeft]);
    let mut invalid = null();
    invalid.monitor_source_name = Some(c"microphone".into());
    assert!(
        [network, duplicate, invalid]
            .iter()
            .all(|s| Endpoint::read(s).is_none())
    );
}
