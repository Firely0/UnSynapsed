//! Timed level fixtures only. Nothing in these tests opens an endpoint.
use super::*;
use crate::meter::{CALIBRATING, LOUD, MISSING, Mode, Monitor, SAMPLE, STARTUP, Status};
use anyhow::Result;

fn band(at: Instant, rms: f32) -> Reading {
    Reading {
        at,
        rms,
        peak: rms * 2.,
        bands: [if rms == 0. { 0 } else { 16 }; 32],
    }
}

fn burst(at: Instant) -> Reading {
    let mut frame = band(at, 0.14);
    frame.peak = 0.54;
    frame.bands[1] = 44;
    for i in [10, 11, 14, 16, 18, 19, 25] {
        frame.bands[i] = 31;
    }
    frame
}

fn calibrated(rms: f32) -> (Detector, Instant) {
    let mut detector = Detector::default();
    let now = Instant::now();
    for i in 0..=50 {
        let state = detector.sample(band(now + SAMPLE * i, rms));
        assert_eq!(u32::from(state.progress()), i * 2);
        assert_eq!(state.calibrated(), i == 50);
        assert_eq!(state.hit, None);
    }
    (detector, now + CALIBRATION)
}

#[test]
fn a_seat_grant_cannot_outlive_interrupted_audio_the_window_or_its_expiry() -> Result<()> {
    use crate::meter::Signal;
    for case in 0..5 {
        let ready = |e| Status::Live {
            signal: Signal::analyzed(e),
            sounding: true,
        };
        let session = Session::simulated(ready(Energy::simulated(100, 72, false, None)));
        let source = session.impact_source()?;
        let old = source.approved;
        let check = old
            + match case {
                1 => UI_LIMIT,
                2 => LIMIT,
                _ => SAMPLE,
            };
        let mut next = Energy::simulated(100, 70, false, Some(check));
        if case == 0 {
            // An overload was published late and quieted while the USB
            // worker was busy. A healthy current peak cannot re-arm it.
            next.interruption = Some(old);
        } else if case == 3 {
            next.hit = Some(old);
        }
        {
            let mut state = session.0.lock().unwrap();
            state.published = check;
            state.heartbeat = if case == 1 { old } else { check };
            state.status = ready(next);
        }
        match case {
            3 => assert!(source.latest(check)?.is_none()),
            4 => assert_eq!(source.latest(check)?, Some(check)),
            _ => assert!(source.latest(check).is_err()),
        }
    }
    Ok(())
}

#[test]
fn resumed_color_updates_cannot_renew_an_expired_seat_grant() -> Result<()> {
    use crate::meter::Signal;
    let active = |hit| Status::Live {
        signal: Signal::analyzed(Energy::simulated(100, 60, false, hit)),
        sounding: true,
    };
    for delay in [UI_LIMIT - Duration::from_millis(1), UI_LIMIT, UI_LIMIT * 3] {
        let session = Session::simulated(active(None));
        let seat = session.impact_source()?;
        let at = seat.approved + delay;
        // Both workers were busy. Audio continued. The window updates
        // before the seat worker next checks its approval.
        {
            let mut state = session.0.lock().unwrap();
            state.heartbeat = seat.approved;
            assert!(state.publish(at, active(Some(at))));
            state.renew(at);
            assert!(!state.status.ended());
        }
        if delay >= UI_LIMIT {
            assert!(seat.latest(at).is_err());
        } else {
            assert_eq!(seat.latest(at)?, Some(at));
        }
        assert!(fresh(&session.0, at, at, true).is_ok());
    }
    Ok(())
}

#[test]
fn aggregate_levels_from_generated_output_blocks_separate_bursts_from_sustained_tones() {
    use crate::catalog::levels::surround::spectrum::generated_levels;
    use std::f32::consts::TAU;
    for rate in [32_000, 44_100, 48_000, 96_000, 192_000] {
        for case in 0..7 {
            let mut frame = generated_levels(rate, |i| {
                let t = i as f32 / rate as f32;
                let tone = |hz: f32| (t * hz * TAU).sin();
                // Keep the noise bandwidth similar across playback rates.
                let mut x = (i as u32 * 32_000 / rate).wrapping_mul(2_654_435_761);
                x = (x ^ (x >> 13)).wrapping_mul(1_664_525);
                let noise = x as f32 / u32::MAX as f32 * 2. - 1.;
                match case {
                    0 => 0.,
                    1 => {
                        0.15 * tone(125.)
                            + 0.09 * tone(600.)
                            + 0.07 * tone(1900.)
                            + 0.025 * tone(3500.)
                            + 0.008 * noise
                    }
                    2 => 0.23 * tone(100.),
                    3 => 0.31 * noise,
                    4 => 0.42, // DC
                    5 => (1.2 * noise + 0.4 * tone(150.)).clamp(-1., 1.),
                    _ if t < 0.015 => 0.,
                    _ => (0.31 * noise + 0.21 * tone(125.)) * (-(t - 0.015) / 0.05).exp(),
                }
            });
            let (mut detector, now) = calibrated(0.03);
            frame.at = now + SAMPLE;
            let first = detector.sample(frame);
            assert_eq!(first.hit.is_some(), case == 6, "{rate} {case} {frame:?}");
            assert_eq!(first.too_loud(), case == 5);
            for i in 2..=30 {
                frame.at = now + SAMPLE * i;
                assert_eq!(detector.sample(frame).hit.is_some(), case == 6 && i <= 5);
            }
        }
    }
}

#[test]
fn only_distinct_sounding_levels_count_towards_the_two_second_reference() -> Result<()> {
    let now = Instant::now();
    let mut session = Monitor::new(Mode::Energy, now);
    let read = |m: &mut Monitor, t, rms| m.update(t, Ok(Some(band(t, rms))));
    for i in 0..=100 {
        let Status::Live {
            signal,
            sounding: false,
        } = read(&mut session, now + SAMPLE * i, 0.)
        else {
            panic!("silence must not calibrate the meter");
        };
        assert_eq!(signal.energy().unwrap().progress(), 0);
        assert_eq!(signal.level(), 0.);
    }
    let t = now + SAMPLE * 100;
    for i in 1..50 {
        for _ in 0..3 {
            let s = read(&mut session, t + SAMPLE * i, 0.04);
            assert_eq!(s.frame(true).unwrap_err().to_string(), CALIBRATING);
            let Status::Live { signal, .. } = s else {
                unreachable!()
            };
            assert_eq!(u32::from(signal.energy().unwrap().progress()), i * 2);
        }
    }
    assert!(
        read(&mut session, t + CALIBRATION, 0.04)
            .frame(true)?
            .energy()
            .unwrap()
            .calibrated()
    );

    let mut stalled = Detector::default();
    let mut frame = stalled.sample(band(now, 0.02));
    for i in 1..=10 {
        frame = stalled.sample(band(now + Duration::from_secs(i), 0.02));
    }
    assert!(frame.progress() <= 30);
    assert!(frame.interruption.is_some());
    Ok(())
}

#[test]
fn steady_levels_follow_their_own_reference_and_changing_levels_shift_color_without_hits() {
    for rms in [0.02, 0.04, 0.1, 0.24] {
        let (mut detector, mut at) = calibrated(rms);
        let mut listen = |input| {
            at += SAMPLE;
            let energy = detector.sample(band(at, input));
            assert_eq!(energy.hit, None);
            energy
        };
        for _ in 0..60 {
            listen(rms);
        }
        let settled = listen(rms);
        assert_eq!(settled.amount(), 50);
        assert_eq!(settled.color(settled.level()), [5, 103, 89]);
        for _ in 0..80 {
            listen(rms * 0.25);
        }
        let soft = listen(rms * 0.25);
        assert!(soft.amount() < 25);
        let [r, g, b] = soft.color(soft.level());
        assert!(b > g && g > r);
        if rms <= 0.1 {
            for _ in 0..60 {
                listen(rms * 4.);
            }
            let louder = listen(rms * 4.);
            assert!(louder.amount() > 80);
            let [r, g, b] = louder.color(louder.level());
            assert!(r > g && g > b);
        }
        for _ in 0..15 {
            listen(0.);
        }
        let silent = listen(0.);
        assert_eq!(silent.amount(), 0);
        assert_eq!(silent.color(silent.level()), [0; 3]);
    }
}

#[test]
fn speech_like_formants_and_a_steady_mix_with_recurring_bass_do_not_trip_the_detector() {
    for speech in [false, true] {
        let (mut detector, mut t) = calibrated(0.05);
        for i in 0..300 {
            t += SAMPLE;
            let mut frame = if speech {
                let mut frame = band(t, if i % 11 < 3 { 0.02 } else { 0.14 });
                frame.peak = 3.2 * frame.rms;
                frame.bands[1] = 39;
                for k in [5, 6, 11, 15, 19] {
                    frame.bands[k] = 29
                }
                if i % 11 == 0 {
                    frame.bands = [0; 32]
                }
                frame
            } else {
                // Broad, moderately changing levels with a steady treble
                // floor and a recurring low note.
                let mut frame = burst(t);
                frame.rms = 0.061 + 0.032 * (i as f32 * 0.29).sin().abs();
                frame.bands[1] = if i % 12 == 0 { 44 } else { 24 };
                frame
            };
            if i % 13 == 0 {
                frame = band(t, 0.);
            }
            assert_eq!(detector.sample(frame).hit, None);
        }
    }
}

#[test]
fn sudden_bass_plus_broad_onset_has_a_short_lifetime_and_cooldown() {
    for case in 0..9 {
        let (mut detector, at) = calibrated(if case == 8 { 0.10 } else { 0.04 });
        let t = at + SAMPLE;
        let mut input = burst(t);
        match case {
            1 => input.bands[0..3].fill(0),
            2 => input.bands[9..].fill(0),
            3 => input.bands[17..].fill(0),
            4 => input.peak = 0.28,
            5 => input.rms = 0.05,
            6 => input.at += FRESH,
            7 => input.peak = 0.98,
            _ => {}
        }
        let hit = detector.sample(input);
        assert_eq!(hit.hit.is_some(), case == 0, "case {case}");
        if case != 0 {
            continue;
        }
        assert_eq!(detector.sample(input), hit);
        for i in 1..=16 {
            let moment = t + SAMPLE * i;
            let result = detector.sample(band(moment, 0.03));
            assert_eq!(result.hit, (i <= 4).then_some(t));
        }
        assert_eq!(detector.sample(burst(t + SAMPLE * 17)).hit, None);
        for i in 18..=36 {
            assert_eq!(detector.sample(band(t + SAMPLE * i, 0.03)).hit, None);
        }
        let next = t + SAMPLE * 37;
        assert_eq!(detector.sample(burst(next)).hit, Some(next));
        assert_eq!(detector.sample(band(next + SAMPLE, 0.)).hit, None);
    }
}

#[test]
fn overloaded_and_stalled_audio_invalidate_previous_approvals_even_after_recovery() {
    for overload in [false, true] {
        let (mut d, now) = calibrated(0.04);
        let early = d.sample(burst(now + SAMPLE));
        assert!(early.hit.is_some());
        let t = now + if overload { SAMPLE * 2 } else { SAMPLE * 7 };
        let state = d.sample(band(t, if overload { 0.45 } else { 0.04 }));
        assert_eq!(state.interruption, Some(t));
        assert_eq!(state.too_loud(), overload);
        assert_eq!(state.hit, None);
        for i in 1..=26 {
            let next = d.sample(band(t + SAMPLE * i, 0.04));
            assert_eq!(next.interruption, Some(t));
            assert_eq!(next.too_loud(), overload && i < 25);
        }
    }
}

#[test]
fn clipping_tiny_noise_and_invalid_levels_never_arm_a_session() {
    let now = Instant::now();
    for tiny in [false, true] {
        let mut monitor = Monitor::new(Mode::Energy, now);
        for i in 0..=750 {
            let t = now + SAMPLE * i;
            let frame = band(t, if tiny { 0.002 } else { 0.49 });
            let status = monitor.update(t, Ok(Some(frame)));
            assert!(status.frame(true).is_err());
            if t == now + STARTUP {
                assert_eq!(
                    status,
                    Status::Ended(if tiny {
                        "Calibration timed out. Start again when ready."
                    } else {
                        LOUD
                    })
                );
            }
        }
    }
    for case in 0..6 {
        let mut monitor = Monitor::new(Mode::Energy, now);
        let mut frame = burst(now);
        match case {
            0 => frame.rms = f32::NAN,
            1 => frame.peak = f32::INFINITY,
            2 => frame.bands[1] = 61,
            3 => frame.rms = 0.7,
            4 => frame.peak = -0.1,
            _ => frame.rms = -0.1,
        }
        assert_eq!(monitor.update(now, Ok(Some(frame))), Status::Ended(MISSING));
    }
}
