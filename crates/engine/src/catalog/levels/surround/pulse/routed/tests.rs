use super::*;
use std::cell::{Cell, RefCell};

fn sink_info(index: u32, name: &str) -> p::SinkInfo {
    let mut sink = p::SinkInfo::new_dummy(index);
    sink.flags = p::SinkFlags::HARDWARE;
    sink.name = CString::new(name).unwrap();
    sink.driver = Some(c"PipeWire".into());
    sink.props
        .set_bytes(c"object.serial", format!("{}\0", index + 30));
    sink.props.set_bytes(c"media.class", b"Audio/Sink\0");
    sink
}

pub(super) fn mock(index: u32, name: &str) -> p::SinkInfo {
    let mut sink = sink_info(index, name);
    sink.props.set_bytes(c"device.api", b"alsa\0");
    sink.props.set_bytes(c"api.alsa.pcm.card", b"3\0");
    sink
}

pub(super) fn surround() -> p::SinkInfo {
    use p::ChannelPosition::*;
    let mut sink = sink_info(8, "unsynapsed.surround.10.1");
    sink.flags = p::SinkFlags::empty();
    sink.sample_spec = spec(8);
    sink.channel_map = p::ChannelMap::new([
        FrontLeft,
        FrontRight,
        FrontCenter,
        Lfe,
        RearLeft,
        RearRight,
        SideLeft,
        SideRight,
    ]);
    sink.props.set_bytes(c"node.virtual", b"true\0");
    sink.props
        .set_bytes(c"node.link-group", sink.name.as_bytes_with_nul());
    sink.props.set_bytes(c"client.id", b"45\0");
    sink
}

#[test]
fn require_an_independent_alsa_card_even_when_pipewire_sets_hardware() {
    // Sanitized fields from publicly reported PipeWire USB, PCI and UCM
    // sinks. Object identifiers and hardware names have been replaced.
    // https://bbs.archlinux.org/viewtopic.php?pid=2297583
    // https://bbs.archlinux.org/viewtopic.php?pid=2275501
    let mut usb = mock(1, "alsa_output.usb-Example.analog-stereo");
    usb.props.set_bytes(c"api.alsa.pcm.stream", b"playback\0");
    usb.props.set_bytes(c"alsa.card", b"3\0");
    assert!(physical(&usb));
    let mut ucm = sink_info(2, "alsa_output.pci-Example.HiFi__Speaker__sink");
    ucm.props.set_bytes(c"api.alsa.open.ucm", b"true\0");
    ucm.props.set_bytes(c"api.alsa.pcm.stream", b"playback\0");
    ucm.props.set_bytes(c"api.alsa.pcm.card", b"1\0");
    ucm.props.set_bytes(c"api.alsa.card", b"1\0");
    ucm.props.set_bytes(c"alsa.card", b"1\0");
    ucm.props.set_bytes(c"device.api", b"alsa\0");
    assert!(physical(&ucm));
    // WirePlumber's split UCM playback nodes keep the card properties
    // while the underlying PCM node has class Audio/Sink/Internal.
    for api in [c"alsa:acp", c"alsa:pcm"] {
        ucm.props.set_bytes(c"device.api", api.to_bytes_with_nul());
        assert!(physical(&ucm));
    }
    ucm.props
        .set_bytes(c"media.class", b"Audio/Sink/Internal\0");
    assert!(!physical(&ucm));
    for (key, value) in [
        (c"api.alsa.pcm.card", c"2"),
        (c"api.alsa.card", c"invalid"),
        (c"api.alsa.pcm.stream", c"capture"),
        (c"api.alsa.path", c"null"),
        (c"alsa.driver_name", c"snd_aloop"),
        (c"device.api", c"bluez5"),
    ] {
        let mut invalid = usb.clone();
        invalid.props.set_bytes(key, value.to_bytes_with_nul());
        assert!(!physical(&invalid));
    }
    // Observed with an isolated PipeWire 1.0.5 SPA ALSA null PCM.
    // Even granting a stereo map and conventional name cannot turn
    // the driver and HARDWARE flag into a backing card.
    let mut null = sink_info(3, "alsa_output.null");
    null.props.set_bytes(c"device.api", b"alsa\0");
    assert!(!physical(&null));
    null.props.set_bytes(c"api.alsa.path", b"null\0");
    assert!(!physical(&null));
    usb.driver = Some(c"module-null-sink.c".into());
    assert!(!physical(&usb));
}

#[test]
fn bluez_stereo_eligibility_requires_a_well_formed_device_address() {
    // Sanitized BlueZ sink shape from https://bbs.archlinux.org/viewtopic.php?pid=2268834
    let mut bt = sink_info(12, "bluez_output.Headphones");
    bt.props.set_bytes(c"device.api", b"bluez5\0");
    assert!(!physical(&bt));
    for address in [
        c"unknown",
        c"00:00:00:00:00:00",
        c"01:02:03:04:05",
        c"01:02:03:04:05:06:07",
        c"01:02:03:04:05:xy",
    ] {
        bt.props
            .set_bytes(c"api.bluez5.address", address.to_bytes_with_nul());
        assert!(!physical(&bt));
    }
    bt.props
        .set_bytes(c"api.bluez5.address", b"02:00:00:00:00:01\0");
    assert!(physical(&bt));
    let old = Id::read(&bt).unwrap();
    bt.props
        .set_bytes(c"api.bluez5.address", b"02:00:00:00:00:02\0");
    assert!(Id::read(&bt).unwrap() != old);
    bt.channel_map = p::ChannelMap::mono();
    bt.sample_spec = spec(1);
    assert!(!physical(&bt));
}

#[test]
fn physical_outputs_are_vendor_independent_and_cannot_feed_the_virtual_sink() {
    for name in ["alsa_output.usb-Example", "alsa_output.pci-Example"] {
        let mut s = mock(5, name);
        assert!(physical(&s));
        s.props.set_bytes(c"node.virtual", b"true\0");
        assert!(!physical(&s));
    }
    let mut remote = mock(3, "alsa_output.mock");
    remote.flags = p::SinkFlags::empty();
    assert!(!physical(&remote));
    remote.flags = p::SinkFlags::HARDWARE | p::SinkFlags::NETWORK;
    assert!(!physical(&remote));
    for name in [
        "alsa_output.usb-foo.monitor",
        "unsynapsed.output.123",
        "auto_null",
        "alsa_input.USB",
    ] {
        assert!(!physical(&mock(5, name)));
    }
    assert!(!physical(&surround()));
    let group = c"unsynapsed.surround.10.1";
    let props = playback_props(group);
    assert_eq!(prop(&props, c"node.link-group"), group.to_str().ok());
    for key in [
        c"node.dont-move",
        c"node.dont-fallback",
        c"node.dont-reconnect",
    ] {
        assert_eq!(prop(&props, key), Some("true"));
    }
    assert!(flags().no_move);
}

#[test]
fn eight_channels_alone_cannot_prove_the_raw_sample_order_or_ownership() {
    use p::ChannelPosition::*;
    let mut sink = surround();
    assert!(virtual_sink(&sink));
    sink.props.set_bytes(c"node.link-group", b"other-session\0");
    assert!(!virtual_sink(&sink));
    let mut sink = surround();
    sink.sample_spec.sample_rate = 44100;
    assert!(!virtual_sink(&sink));
    sink.sample_spec = spec(8);
    sink.channel_map = p::ChannelMap::new([
        FrontLeft,
        FrontRight,
        FrontCenter,
        Lfe,
        SideLeft,
        SideRight,
        RearLeft,
        RearRight,
    ]);
    assert!(!virtual_sink(&sink));
    sink.channel_map = p::ChannelMap::stereo();
    sink.sample_spec = spec(2);
    assert!(!virtual_sink(&sink));
}

struct Fake {
    sinks: RefCell<Vec<p::SinkInfo>>,
    default: Cell<u32>,
    writes: RefCell<Vec<u32>>,
    lose_reply: Cell<bool>,
}
impl Fake {
    fn new() -> Self {
        Self {
            sinks: RefCell::new(vec![
                mock(1, "alsa_output.previous"),
                mock(2, "alsa_output.chosen"),
                surround(),
            ]),
            default: Cell::new(1),
            writes: RefCell::new(vec![]),
            lose_reply: Cell::new(false),
        }
    }
    fn id(&self, index: usize) -> Id {
        Id::read(&self.sinks.borrow()[index]).unwrap()
    }
}
impl Defaults for Fake {
    fn graph(&self) -> Result<Graph> {
        let sinks = self.sinks.borrow().clone();
        let default = sinks
            .iter()
            .find(|s| s.index == self.default.get())
            .map(|s| s.name.clone());
        Ok(Graph { sinks, default })
    }
    fn select(&self, target: &Id) -> Result<()> {
        self.writes.borrow_mut().push(target.index);
        self.default.set(target.index);
        ensure!(!self.lose_reply.replace(false), "simulated lost reply");
        Ok(())
    }
}

#[test]
fn pin_the_default_chosen_at_refresh_before_preparing_playback() {
    let fake = Fake::new();
    let expected = Some(outputs::key("alsa_output.previous"));
    assert!(fake.graph().unwrap().previous(expected).unwrap() == Some(fake.id(0)));
    fake.default.set(2);
    assert!(fake.graph().unwrap().previous(expected).is_err());
    fake.default.set(55);
    assert!(fake.graph().unwrap().previous(expected).is_err());
    assert!(fake.graph().unwrap().previous(None).unwrap().is_none());
}

#[test]
fn no_default_writes_without_consent_or_if_a_device_changed_during_setup() {
    for case in [
        "disabled",
        "stopped",
        "changed",
        "replaced",
        "other_card",
        "other_pcm",
        "ambiguous",
        "format",
    ] {
        let fake = Fake::new();
        let sink = fake.id(2);
        let output = fake.id(1);
        let previous = (case != "disabled").then(|| fake.id(0));
        let bus = Shared::new(Mix::default());
        match case {
            "stopped" => bus.stop(),
            "changed" => fake.default.set(2),
            "replaced" => fake.sinks.borrow_mut()[1]
                .props
                .set_bytes(c"object.serial", b"888\0"),
            "other_card" => fake.sinks.borrow_mut()[1].card_index = Some(999),
            "other_pcm" => fake.sinks.borrow_mut()[1]
                .props
                .set_bytes(c"api.alsa.pcm.card", b"4\0"),
            "ambiguous" => fake.sinks.borrow_mut().push(surround()),
            "format" => fake.sinks.borrow_mut()[2].sample_spec = spec(2),
            _ => {}
        }
        let mut guard = DefaultGuard::new(&fake, &sink);
        let result = guard.take(previous, &output, &bus);
        assert_eq!(result.is_ok(), matches!(case, "disabled" | "stopped"));
        drop(guard);
        assert!(fake.writes.borrow().is_empty(), "{case}");
    }
}

#[test]
fn cleanup_checks_identity_even_after_lost_ack_and_never_overwrites_an_external_edit() {
    for case in [
        "stop",
        "lost",
        "changed",
        "changed_back",
        "gone",
        "new_previous",
        "new_sink",
    ] {
        let fake = Fake::new();
        let sink = fake.id(2);
        let mut guard = DefaultGuard::new(&fake, &sink);
        fake.lose_reply.set(case == "lost");
        let result = guard.take(Some(fake.id(0)), &fake.id(1), &Shared::new(Mix::default()));
        assert_eq!(result.is_err(), case == "lost");
        assert_eq!(fake.default.get(), 8);
        match case {
            "changed" => fake.default.set(2),
            "changed_back" => {
                fake.default.set(2);
                guard.check(&fake.id(1)).unwrap();
                fake.default.set(8);
            }
            "gone" => {
                fake.sinks.borrow_mut().remove(0);
            }
            "new_previous" => fake.sinks.borrow_mut()[0]
                .props
                .set_bytes(c"object.serial", b"889\0"),
            "new_sink" => fake.sinks.borrow_mut()[2]
                .props
                .set_bytes(c"object.serial", b"890\0"),
            _ => {}
        }
        if case != "lost" {
            assert_eq!(
                guard.restore().is_err(),
                matches!(case, "gone" | "new_previous")
            );
        }
        drop(guard);
        if matches!(case, "stop" | "lost") {
            assert_eq!(*fake.writes.borrow(), [8, 1]);
            assert_eq!(fake.default.get(), 1);
        } else {
            assert_eq!(*fake.writes.borrow(), [8]);
        }
    }
}

#[test]
fn only_a_fresh_speaker_callback_counts_even_when_the_monitor_is_idle() {
    let bus = Shared::new(Mix {
        headphones: Some(spatial::Plan::default()),
        ..Default::default()
    });
    let ready = PlaybackState::for_system(&bus);
    let sink = Sink::new(bus.clone(), Mode::Live, RATE, true, Some(Tap::new(RATE)));
    let mut callback = playback_callback(ready.clone(), sink);
    let start = Instant::now();
    let mut watch = OutputWatch::new(&ready, start);
    let mut data = vec![0xff; RATE as usize / 20 * 8];
    assert_eq!(callback(&mut data), data.len());
    assert_eq!(ready.primed.load(Ordering::Acquire), 1);
    assert!(!watch.check(start).unwrap());
    assert_eq!(callback(&mut data[..7]), 0);
    assert!(!watch.check(start).unwrap());
    assert_eq!(callback(&mut data[..8]), 8);
    assert!(watch.check(start).unwrap());

    // Discard stale progress from startup. No source packets are needed
    // during playback, and a single delayed callback is allowed.
    callback(&mut data[..8]);
    let mut watch = OutputWatch::new(&ready, start);
    bus.opened.store(true, Ordering::Release);
    assert!(!watch.check(start + Duration::from_secs(1)).unwrap());
    for second in 2..60 {
        data[..128].fill(0xff);
        assert_eq!(callback(&mut data[..128]), 128);
        assert!(data[..128].iter().all(|&b| b == 0));
        assert!(watch.check(start + Duration::from_secs(second)).unwrap());
    }
    bus.stop();
    assert!(!OutputWatch::confirm(&ready, &bus).unwrap());
    bus.fail();
    assert!(OutputWatch::confirm(&ready, &bus).is_err());
}

#[test]
fn a_stalled_speaker_with_a_healthy_graph_releases_only_our_default() {
    for manual_switch in [false, true] {
        let fake = Fake::new();
        let sink = fake.id(2);
        let output = fake.id(1);
        let mut guard = DefaultGuard::new(&fake, &sink);
        guard
            .take(Some(fake.id(0)), &output, &Shared::new(Mix::default()))
            .unwrap();
        let ready = Ready::default();
        let start = Instant::now();
        let mut watch = OutputWatch::new(&ready, start);
        guard.check(&output).unwrap();
        assert!(!watch.check(start + TIMEOUT / 2).unwrap());
        if manual_switch {
            fake.default.set(output.index);
        }
        assert_eq!(
            watch.check(start + TIMEOUT).unwrap_err().to_string(),
            STOPPED
        );
        guard.restore().unwrap();
        if manual_switch {
            assert_eq!(*fake.writes.borrow(), [8]);
        } else {
            assert_eq!(*fake.writes.borrow(), [8, 1]);
        }
    }
}

#[test]
fn mid_session_output_loss_stops_playback_and_preserves_a_different_previous_default() {
    let fake = Fake::new();
    let sink = fake.id(2);
    let output = fake.id(1);
    let mut guard = DefaultGuard::new(&fake, &sink);
    guard
        .take(Some(fake.id(0)), &output, &Shared::new(Mix::default()))
        .unwrap();
    fake.sinks.borrow_mut().remove(1);
    assert!(guard.check(&output).is_err());
    guard.restore().unwrap();
    assert_eq!(*fake.writes.borrow(), [8, 1]);
}

#[test]
fn an_existing_pulse_default_is_restored_only_while_both_modules_match() {
    use existing::tests::{alsa, null};
    for case in [
        "off", "already", "normal", "lost", "source", "previous", "manual",
    ] {
        let fake = Fake::new();
        *fake.sinks.borrow_mut() = vec![alsa(), null()];
        let output = fake.id(0);
        let source = fake.id(1);
        fake.default.set(if case == "already" {
            source.index
        } else {
            output.index
        });
        let initial = fake.graph().unwrap().default.unwrap();
        let key = outputs::key(initial.to_str().unwrap());
        let previous = fake
            .graph()
            .unwrap()
            .previous((case != "off").then_some(key))
            .unwrap();
        let mut guard = DefaultGuard::new(&fake, &source);
        fake.lose_reply.set(case == "lost");
        let result = guard.take(previous, &output, &Shared::new(Mix::default()));
        assert_eq!(result.is_err(), case == "lost");
        match case {
            "source" => fake.sinks.borrow_mut()[1].owner_module_index = Some(999),
            "previous" => fake.sinks.borrow_mut()[0].monitor_source_index = Some(999),
            "manual" => {
                fake.default.set(output.index);
                guard.check(&output).unwrap();
                fake.default.set(source.index);
            }
            _ => {}
        }
        assert_eq!(guard.restore().is_err(), case == "previous");
        let expected: &[u32] = match case {
            "off" | "already" => &[],
            "normal" | "lost" => &[source.index, output.index],
            _ => &[source.index],
        };
        assert_eq!(*fake.writes.borrow(), expected, "{case}");
    }
}

#[test]
fn blade_port_requires_a_physical_pci_sink_and_follows_the_active_analog_port() {
    use p::port_info::{PortAvailable, PortType};
    let mut s = mock(8, "alsa_output.pci-0000_00_1f.3.analog-stereo");
    let pci = |card| card == 3;
    s.ports[0].port_type = PortType::Speaker;
    s.ports[0].name = c"analog-output-speaker".into();
    assert_eq!(blade_port(&s, pci), Some(blade::Port::Speakers));
    assert!(blade_port(&s, |_| false).is_none());
    let mut hp = s.ports[0].clone();
    hp.port_type = PortType::Headphones;
    hp.name = c"analog-output-headphones".into();
    s.ports.push(hp);
    assert!(blade_port(&s, pci).is_none());
    s.active_port = 1;
    assert_eq!(blade_port(&s, pci), Some(blade::Port::Headphones));
    s.ports[1].available = PortAvailable::Unknown;
    assert!(blade_port(&s, pci).is_none());
    s.ports[1].available = PortAvailable::No;
    assert!(blade_port(&s, pci).is_none());
    s.active_port = 2;
    assert!(blade_port(&s, pci).is_none());
    s.active_port = 0;
    s.ports[0].port_type = PortType::Hdmi;
    assert!(blade_port(&s, pci).is_none());
    s.ports[0].port_type = PortType::Speaker;
    s.props.set_bytes(c"node.virtual", b"true\0");
    assert!(blade_port(&s, pci).is_none());
}
