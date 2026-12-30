use super::*;

fn signal(rate: u32) -> Signal {
    let signal = Signal::new(rate, Default::default());
    signal.bus.opened.store(true, Ordering::Release);
    signal
}
fn usb(pid: u16) -> Unit {
    Unit::new(pid, b"test mic", 1)
}
fn mic() -> rates::Format {
    rates::Format {
        id: "capture".into(),
        name: "Test mic".into(),
        hz: 48_000,
        supported: vec![48_000, 96_000],
        signature: vec![1],
    }
}
fn render(player: &mut Player, frames: usize, n: usize) -> Vec<f32> {
    let mut values = vec![f32::NAN; frames * n];
    player.render(values.len(), n, |i, v| values[i] = v);
    values
}

#[test]
fn only_v3_mics_use_the_opt_in_capture_and_test_builds_never_open_audio() {
    for pid in crate::catalog::PRODUCTS.keys().copied() {
        assert_eq!(supported(pid), matches!(pid, 0x56a | 0x56f | 0x58e | 0x5a6));
        assert!(Session::record(usb(pid), &mic(), 48_000).is_err());
    }
    assert!(Session::record(usb(0x58e), &mic(), 44_100).is_err());
    let mut test = Session::simulated(usb(0x58e), mic());
    assert!(test.matches(usb(0x58e), &mic()));
    let mut other = mic();
    other.id = "new".into();
    assert!(!test.matches(usb(0x58e), &other));
    assert!(!test.matches(usb(0x5a6), &mic()));
    assert!(test.play([1; 32]).is_err());
    test.expires = Instant::now();
    assert!(test.expired() && test.poll().is_err());
}

#[test]
fn report_distinguishes_silence_quiet_and_peaks_on_either_channel() {
    for (left, right, level) in [
        (0., 0., Level::Silent),
        (0.01, -0.01, Level::Quiet),
        (0.1, -0.1, Level::Usable),
        (0., 0.99, Level::Hot),
    ] {
        let report = Report::analyze(&[[left, right]; 100]);
        assert_eq!(report.level, level);
        assert_eq!(report.peak, report.rms);
    }
    let report = Report::analyze(&[[0.5, 0.25], [0., 0.]]);
    assert_eq!((report.peak, report.rms), (-6, -9));
}

#[test]
fn five_second_limit_rejects_more_samples_and_truncated_or_invalid_input() {
    for rate in [44_100, 48_000, 96_000] {
        let s = signal(rate);
        let limit = rate as usize * 5;
        s.capture(limit + 3, 1, |i| {
            assert!(i < limit);
            0.11
        });
        s.capture(4, 2, |_| panic!());
        assert_eq!(s.samples.lock().unwrap().len(), limit);
        assert_eq!(s.position.load(Ordering::Acquire), limit);
        s.wait(false, || Ok(())).unwrap();
        assert!(s.wait(false, || bail!("replaced")).is_err());
    }
    for (n, ch, v) in [(1, 0, 0.), (1, 2, 0.), (3, 3, 0.), (1, 1, f32::NAN)] {
        let s = signal(48_000);
        s.capture(n, ch, |_| v);
        assert!(s.bus.stopped() && s.samples.lock().unwrap().is_empty());
    }
}

#[test]
fn playback_keeps_time_and_stereo_at_a_new_rate_with_a_safe_ceiling() {
    let s = signal(96_000);
    s.capture(s.length() * 2, 2, |i| if i % 2 == 0 { 1. } else { -0.5 });
    let mut player = s.player(48_000);
    let first = render(&mut player, 1, 6);
    assert_eq!(first, vec![0.; 6]);
    let frames = render(&mut player, 48_000 * 5 - 1, 6);
    assert!(frames.iter().all(|v| v.abs() <= 0.15));
    assert_eq!(&frames[6 * 1234..6 * 1235], &[0.15, -0.075, 0., 0., 0., 0.]);
    assert_eq!(render(&mut player, 3, 2), vec![0.; 6]);
    assert_eq!(s.position.load(Ordering::Acquire), s.length());
}

#[test]
fn discarding_wipes_the_buffer_and_late_callbacks_cannot_refill_it() {
    let s = signal(48_000);
    s.capture(4800, 1, |_| 0.01);
    let mut player = s.player(48_000);
    let mut test = Session::simulated(usb(0x58e), mic());
    test.samples = s.samples.clone();
    test.job = Some(Job {
        worker: thread::spawn(|| Ok(())),
        signal: s.clone(),
    });
    assert!(test.progress().unwrap() > 0.);
    assert!(render(&mut player, 512, 2).iter().any(|v| *v > 0.));
    drop(test);
    s.capture(10, 1, |_| panic!());
    assert!(s.bus.stopped() && s.samples.lock().unwrap().is_empty());
    assert_eq!(render(&mut player, 512, 2), vec![0.; 1024]);
}

#[test]
fn playback_never_opens_a_default_or_surviving_output_on_disconnect() {
    let listed = |ids: &[&str]| {
        (
            "default".into(),
            ids.iter()
                .map(|id| (id.to_string(), "same".into(), None))
                .collect(),
        )
    };
    let key = outputs::key("chosen");
    assert_eq!(
        endpoint(key, listed(&["default", "chosen"])).unwrap(),
        "chosen"
    );
    assert!(endpoint(key, listed(&["default"])).is_err());
    assert!(endpoint(key, listed(&["chosen", "chosen"])).is_err());
}

#[test]
fn microphone_worker_rechecks_the_original_usb_arrival_and_preserves_output_scope() {
    use units::Scope;
    let unit = usb(0x58e);
    let replacement = Unit::new(0x58e, b"test mic", 2);
    let peer = Unit::new(0x58e, b"other mic", 1);
    let paired = Unit::paired(0x58e, b"test mic");
    let read = |physical| {
        inspect_input(unit, |pid| {
            assert_eq!(units::selected(), Some(unit));
            ensure!(
                units::accepts(pid, || Some(physical)),
                "The microphone changed."
            );
            Ok(mic())
        })
    };
    let session = Session::simulated(unit, mic());
    for scope in [Scope::Unfiltered, Scope::primary(), Scope::Device(unit)] {
        scope.run(|| {
            let prior = units::selected();
            assert_eq!(read(unit).unwrap(), mic());
            for other in [peer, replacement, paired] {
                assert!(read(other).is_err());
                assert!(!session.matches(other, &mic()));
                assert_eq!(units::selected(), prior);
            }
        });
    }
    Scope::Device(peer).run(|| {
        assert!(inspect_input(unit, |_| panic!()).is_err());
        assert_eq!(units::selected(), Some(peer));
    });
    for other in [paired, usb(0x530)] {
        assert!(inspect_input(other, |_| panic!()).is_err());
    }
    // A primary editor may lose ownership while inspecting its endpoint.
    let scope = Scope::primary();
    let Scope::Primary(split) = &scope else {
        panic!()
    };
    scope.run(|| {
        assert!(
            inspect_input(unit, |pid| {
                split.write().unwrap().insert(pid);
                Ok(mic())
            })
            .is_err()
        );
        assert!(inspect_input(unit, |_| panic!()).is_err());
    });
}
