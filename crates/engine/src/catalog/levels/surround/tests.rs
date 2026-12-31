use super::{
    dsp::{Sink, Tap},
    *,
};

#[test]
fn audio_workers_resolve_endpoints_for_the_selected_usb_unit() {
    use crate::catalog::units::{Scope, Unit, selected};

    let (route, _) = route();
    let mut workers = [b"left".as_slice(), b"right".as_slice()].map(|port| {
        let unit = Unit::new(route.pid, port, 1);
        Scope::Device(unit).run(|| {
            Session::spawn(
                route,
                "test".into(),
                Mix::default(),
                Mode::Live,
                move |_| {
                    assert_eq!(selected(), Some(unit));
                    Ok(())
                },
            )
            .unwrap()
        })
    });
    assert_eq!(selected(), None);
    for worker in &mut workers {
        worker.handle.take().unwrap().join().unwrap().unwrap();
    }
}

fn route() -> (Route, outputs::Endpoints) {
    (
        Route {
            pid: 1392,
            blade: None,
            front: Some(outputs::key("a")),
            rear: Some(outputs::key("b")),
            source: None,
        },
        (
            "a".into(),
            vec![
                ("a".into(), "front".into(), None),
                ("b".into(), "rear".into(), Some(1392)),
                ("c".into(), "loopback".into(), None),
            ],
        ),
    )
}
#[test]
fn front_is_never_wired_back_into_its_own_monitor() {
    let (mut r, mut endpoints) = route();
    let active = r.resolve(&endpoints, Mode::Live).unwrap();
    assert_eq!(active.source, Some(Source::Monitor("a".into())));
    assert!(active.front.is_none());
    assert_eq!(active.rear, "b");
    let demo = r.resolve(&endpoints, Mode::Test).unwrap();
    assert!(demo.source.is_none());
    assert_eq!(demo.front.as_deref(), Some("a"));
    r.source = r.front;
    assert!(r.resolve(&endpoints, Mode::Live).is_err());
    r.source = r.rear;
    assert!(r.resolve(&endpoints, Mode::Live).is_err());
    r.source = Some(outputs::key("c"));
    assert_eq!(
        r.resolve(&endpoints, Mode::Live).unwrap().front.as_deref(),
        Some("a")
    );
    endpoints.1[1].2 = None;
    assert!(r.resolve(&endpoints, Mode::Live).is_err());
}
fn block(s: &mut Sink, frames: usize) -> Vec<f32> {
    let mut out = vec![0.; frames * 2];
    s.render(out.len(), 2, |i, v| out[i] = v);
    out
}

fn preview_bus(solo: Option<usize>) -> Shared {
    let mut bus = Shared::new(Mix {
        headphones: Some(Default::default()),
        ..Mix::default()
    });
    let mut meters = system::Meters::default();
    meters.solo = solo;
    bus.meters = Some(Arc::new(meters));
    bus
}

#[test]
fn preview_waits_for_the_last_complete_buffer_at_the_actual_output_rate() {
    for (rate, solo, heights) in [
        (32_000, Some(0), false),
        (44_100, Some(3), false),
        (48_000, None, false),
        (48_000, None, true),
        (48_000, Some(11), true),
        (96_000, Some(5), false),
        (192_000, Some(7), false),
    ] {
        let mut bus = preview_bus(solo);
        Arc::get_mut(bus.meters.as_mut().unwrap())
            .unwrap()
            .test_heights = heights;
        let mut sink = Sink::new(bus.clone(), Mode::Test, rate, true, None);
        let frames = rate as usize / 10;
        // Outputs can receive several silent buffers before the first
        // callback is acknowledged. None of them belongs to the sweep.
        for _ in 0..3 {
            assert!(block(&mut sink, frames).iter().all(|&v| v == 0.));
        }
        let start = Instant::now();
        let mut preview = Preview::begin(&bus, start).unwrap();
        let steps = if solo.is_some() {
            10
        } else if heights {
            120
        } else {
            80
        };
        for step in 1..=steps {
            let data = block(&mut sink, frames);
            if step % 10 == 3 {
                assert!(data.iter().any(|v| v.abs() > 0.0001), "{rate}: {step}");
            }
            let now = start + Duration::from_millis(step * 100);
            assert!(preview.running(now).unwrap());
        }
        // Zero frames and partial frames cannot acknowledge the final block.
        sink.render(0, 2, |_, _| unreachable!());
        sink.render(1, 2, |_, v| assert_eq!(v, 0.));
        let end = start + Duration::from_millis(steps * 100 + 25);
        assert!(preview.running(end).unwrap());
        block(&mut sink, 1);
        assert!(!preview.running(end).unwrap());
        drop(preview);
        assert!(!bus.opened.load(Ordering::Acquire));
    }
}

#[test]
fn stalled_or_trickling_preview_callbacks_cannot_pass_on_wall_time() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    for (solo, end) in [(Some(3), 1000), (None, 8000)] {
        let bus = preview_bus(solo);
        let progress = &bus.meters.as_ref().unwrap().preview_ms;
        let mut preview = Preview::begin(&bus, start).unwrap();
        for ms in (100..=end).step_by(100) {
            progress.store((ms - 1) as u32, Ordering::Release);
            assert!(preview.running(at(ms)).unwrap());
        }
        assert!(preview.running(at(end + 2000)).is_err());
        drop(preview);
        assert!(!bus.opened.load(Ordering::Acquire));
    }
    let bus = preview_bus(Some(6));
    let mut preview = Preview::begin(&bus, start).unwrap();
    assert!(preview.running(at(2000)).is_err());
    drop(preview);
    let mut preview = Preview::begin(&bus, start).unwrap();
    for tick in 1..=3 {
        let progress = &bus.meters.as_ref().unwrap().preview_ms;
        progress.store(tick, Ordering::Release);
        assert_eq!(
            preview.running(at(u64::from(tick) * 1000)).is_err(),
            tick == 3
        );
    }
}

#[test]
fn preview_stop_and_failure_take_precedence_during_startup_and_after_the_last_sweep() {
    let start = Instant::now();
    for failed in [false, true] {
        let bus = preview_bus(Some(2));
        bus.stop();
        if failed {
            bus.fail();
        }
        let starting = Preview::begin(&bus, start);
        assert_eq!(starting.is_err(), failed);
        assert!(!bus.opened.load(Ordering::Acquire));

        let bus = preview_bus(None);
        let mut playing = Preview::begin(&bus, start).unwrap();
        bus.meters
            .as_ref()
            .unwrap()
            .preview_ms
            .store(8000, Ordering::Release);
        let end = start + Duration::from_secs(8);
        // A server can queue the tail ahead of real playback time.
        assert!(playing.running(end - Duration::from_millis(1)).unwrap());
        bus.stop();
        if failed {
            bus.fail();
        }
        assert_eq!(playing.running(end).is_err(), failed);
        drop(playing);
        assert!(!bus.opened.load(Ordering::Acquire));
    }
}

#[test]
fn alignment_controls_the_correct_side_and_test_has_no_live_input() {
    for (rear, delay) in [(true, 10), (false, -10)] {
        let shared = Shared::new(Mix {
            delay,
            ..Mix::default()
        });
        let mut a = Sink::new(shared.clone(), Mode::Align, 48000, rear, None);
        let mut b = Sink::new(shared.clone(), Mode::Align, 48000, !rear, None);
        assert!(block(&mut a, 240).iter().all(|v| *v == 0.));
        shared.opened.store(true, Ordering::Release);
        assert!(block(&mut a, 480).iter().all(|v| *v == 0.));
        let test = block(&mut b, 480);
        assert!(test.iter().any(|v| v.abs() > 0.01));
        assert!(test.iter().all(|v| v.abs() <= 0.045));
        assert!(block(&mut a, 480).iter().any(|v| v.abs() > 0.01));
        shared.stop();
        assert!(block(&mut b, 240).iter().all(|v| *v == 0.));
    }
}
#[test]
fn clarity_changes_reach_both_the_meter_and_output_in_one_mic_preview() {
    let mix = |clarity| Mix {
        rear: 40,
        mic: Some(voice::Plan {
            clarity,
            ..Default::default()
        }),
        ..Default::default()
    };
    let session = Session {
        route: Route {
            pid: 0x568,
            rear: Some(outputs::key("headset")),
            source: Some(outputs::key("mic")),
            ..Default::default()
        },
        mode: Mode::Mic,
        profile: "Default".into(),
        shared: Shared::new(mix(0)),
        handle: None,
    };
    let tap = Tap::new(48_000);
    let sine = |i: usize| (std::f32::consts::TAU * 2500. * i as f32 / 48_000.).sin() * 0.2;
    tap.feed(2400, 1, sine);
    let mut sink = Sink::new(
        session.shared.clone(),
        Mode::Mic,
        48_000,
        true,
        Some(tap.clone()),
    );
    session.shared.opened.store(true, Ordering::Release);
    for (clarity, expected) in [(0, 0.20), (100, 0.40), (0, 0.20), (50, 0.28), (100, 0.40)] {
        session.update(mix(clarity));
        tap.feed(4800, 1, sine);
        // Let the filter settle and reset the peak from the previous level.
        block(&mut sink, 2400);
        session.peak();
        let peak = block(&mut sink, 2400)
            .into_iter()
            .map(f32::abs)
            .fold(0., f32::max);
        assert!((peak - 0.4 * expected).abs() < 0.005, "{clarity}: {peak}");
        assert!((f32::from(session.peak()) - 100. * expected).abs() <= 1.);
    }
}

#[test]
fn mirror_and_mute_change_during_playback() {
    let shared = Shared::new(Mix::default());
    let tap = Tap::new(48000);
    tap.feed(12000, 2, |_| 0.5);
    let mut s = Sink::new(shared.clone(), Mode::Live, 44100, true, Some(tap));
    shared.opened.store(true, Ordering::Release);
    assert!(block(&mut s, 1000).iter().all(|v| *v == 0.));
    shared.mix.lock().unwrap().duplicate = true;
    assert!(block(&mut s, 1000).iter().all(|v| (*v - 0.4).abs() < 0.002));
    shared.mix.lock().unwrap().mute = true;
    assert!(block(&mut s, 100).iter().all(|v| *v == 0.));
}

#[test]
fn changing_blade_output_does_not_apply_a_headphone_curve_to_speakers() {
    use blade::Port;
    let speaker = Mix {
        blade: Some(Port::Speakers),
        headphones: Some(spatial::Plan {
            enabled: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut phones = speaker;
    phones.headphones.as_mut().unwrap().eq[0] = 6;
    assert!(!phones.valid());
    phones.blade = Some(Port::Headphones);
    assert!(phones.valid());
    let session = Session {
        route: Route {
            pid: 0x2e1,
            blade: speaker.blade,
            source: Some([1; 32]),
            rear: Some([2; 32]),
            ..Default::default()
        },
        mode: Mode::Live,
        profile: "Default".into(),
        handle: None,
        shared: Shared::new(speaker),
    };
    session.update(phones);
    assert!(session.shared.stopped());
    assert_eq!(*session.shared.mix.lock().unwrap(), speaker);
}

#[test]
fn seiren_app_mic_uses_the_processed_signal_without_monitor_attenuation() {
    for preview in [false, true] {
        let route = Route {
            pid: 0x542,
            source: Some([1; 32]),
            rear: preview.then_some([2; 32]),
            ..Default::default()
        };
        let mix = Mix {
            mic: Some(voice::Plan {
                high_pass: true,
                limiter: true,
                ..Default::default()
            }),
            rear: 100,
            ..Default::default()
        };
        let mut s = Session::spawn(route, "Test".into(), mix, Mode::Mic, move |bus| {
            let tap = Tap::new(48_000);
            let mut sink = Sink::new(bus.clone(), Mode::Mic, 48_000, true, Some(tap.clone()));
            bus.opened.store(true, Ordering::Release);
            assert_eq!(bus.sidetone.is_some(), preview);
            let mut peak = 0_f32;
            for _ in 0..40 {
                tap.feed(480, 1, |n| (std::f32::consts::TAU * n as f32 / 48.).sin());
                peak = block(&mut sink, 480).into_iter().fold(peak, f32::max);
            }
            let limit = if preview { 0.12 } else { 0.8 };
            assert!(peak <= limit + 0.0001 && peak > limit - 0.01, "peak {peak}");
            assert_eq!(bus.stopped(), preview);
            Ok(())
        })
        .unwrap();
        s.handle.take().unwrap().join().unwrap().unwrap();
    }
}

fn sidetone_sink(level: u8, rate: u32) -> (Session, Tap, Sink) {
    let route = Route {
        pid: 0x56d,
        source: Some([1; 32]),
        rear: Some([2; 32]),
        ..Route::default()
    };
    let session = Session {
        route,
        mode: Mode::Sidetone,
        profile: "Local".into(),
        shared: Shared {
            #[cfg(any(windows, target_os = "macos"))]
            watched_mic: Some(route),
            sidetone: Some(Arc::new(Sidetone {
                loud: AtomicBool::new(false),
            })),
            ..Shared::new(Mix::sidetone(level))
        },
        handle: None,
    };
    let tap = Tap::new(rate);
    let sink = Sink::new(
        session.shared.clone(),
        Mode::Sidetone,
        rate,
        true,
        Some(tap.clone()),
    );
    session.shared.opened.store(true, Ordering::Release);
    (session, tap, sink)
}

#[test]
fn sidetone_drops_stale_audio_and_limits_dry_monitor_gain() {
    assert_eq!(Mode::Mic.duration(), Some(Duration::from_secs(60)));
    assert_eq!(Mode::Sidetone.duration(), None);
    let (s, tap, mut output) = sidetone_sink(100, 48_000);
    tap.feed(4800, 1, |_| -1.);
    tap.feed(480, 1, |_| 0.1);
    let first = block(&mut output, 240);
    assert!(first.iter().all(|&v| (0.0..=0.0151).contains(&v)));
    assert!(first.iter().any(|&v| v > 0.001));
    for (percent, expected) in [(100, 0.015), (20, 0.003), (50, 0.0075)] {
        s.update(Mix::sidetone(percent));
        for _ in 0..48 {
            tap.feed(240, 1, |_| 0.1);
            block(&mut output, 240);
        }
        tap.feed(240, 1, |_| 0.1);
        let peak = block(&mut output, 240).into_iter().fold(0., f32::max);
        assert!((peak - expected).abs() < 0.0002, "{percent}: {peak}");
    }
    s.update(Mix::sidetone(0));
    assert!(!s.opened());
    tap.feed(480, 1, |_| 0.1);
    assert!(block(&mut output, 480).iter().all(|&v| v == 0.));
}

#[test]
fn sidetone_stops_on_sustained_loud_input_and_never_adds_gain_or_eq() {
    for rate in [32_000, 44_100, 48_000, 96_000] {
        let (s, tap, mut output) = sidetone_sink(100, rate);
        let count = rate as usize / 100;
        for i in 0..45 {
            tap.feed(count, 1, |n| {
                if i == 1 {
                    1.
                } else if i < 19 {
                    0.04
                } else {
                    (std::f32::consts::TAU * 1000. * n as f32 / rate as f32).sin()
                }
            });
            assert!(block(&mut output, count).iter().all(|x| x.abs() <= 0.15001));
            if i < 35 {
                assert!(s.opened())
            }
        }
        assert!(!s.opened());
        assert!(
            s.shared
                .sidetone
                .as_ref()
                .unwrap()
                .loud
                .load(Ordering::Acquire)
        );
        assert!(block(&mut output, count).iter().all(|&x| x == 0.));
    }
    let (s, _, _) = sidetone_sink(25, 48_000);
    s.update(Mix {
        mic: Some(voice::Plan {
            normalize: 100,
            ..Default::default()
        }),
        ..Mix::sidetone(25)
    });
    assert!(!s.opened());
}
