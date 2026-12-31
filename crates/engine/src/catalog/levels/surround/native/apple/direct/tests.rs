//! Deterministic route, identity and callback tests. No Core Audio I/O.
use super::*;

#[test]
fn only_the_explicit_separate_player_route_can_redirect_a_second_output() {
    use Delivery::{Direct, Monitor, Redirect};
    for uid in [true, false] {
        for object in [true, false] {
            for player in [true, false] {
                assert_eq!(Direct.valid(uid, object, player), uid && object);
                for delivery in [Monitor, Redirect] {
                    assert_eq!(
                        delivery.valid(uid, object, player),
                        !uid && !object && player
                    );
                }
            }
        }
    }
    for transport in [
        hal::kAudioDeviceTransportTypeBuiltIn,
        hal::kAudioDeviceTransportTypeUSB,
        hal::kAudioDeviceTransportTypeBluetooth,
        hal::kAudioDeviceTransportTypeBluetoothLE,
    ] {
        assert!(physical_target(transport));
    }
    for transport in [
        0,
        hal::kAudioDeviceTransportTypeAggregate,
        hal::kAudioDeviceTransportTypeVirtual,
        hal::kAudioDeviceTransportTypeAirPlay,
    ] {
        assert!(!physical_target(transport));
    }
    for delivery in [Direct, Monitor, Redirect] {
        assert!(!delivery.active(&Phase::Probe));
        assert!(delivery.active(&Phase::Playing));
        assert!(delivery.active(&Phase::Quiet));
    }
    assert!(!Monitor.mutes());
    assert!(Redirect.mutes());
    assert!(Direct.mutes());
}

#[test]
fn master_at_full_volume_does_not_override_a_quieter_channel_or_preset() {
    let mut mix = Mix {
        headphones: Some(Default::default()),
        rear: 100,
        ..Default::default()
    };
    assert!(full_volume(&mix));
    for gain in [0, 1, 99] {
        assert!(!full_volume(&Mix {
            master: gain,
            ..mix
        }));
        assert!(!full_volume(&Mix { rear: gain, ..mix }));
        mix.headphones.as_mut().unwrap().levels[0] = gain;
        assert!(!full_volume(&mix));
    }
    mix.headphones.as_mut().unwrap().levels[0] = 100;
    assert!(!full_volume(&Mix { mute: true, ..mix }));
    mix.headphones.as_mut().unwrap().eq[1] = -4;
    assert!(!full_volume(&mix));
    mix.headphones.as_mut().unwrap().eq[1] = 0;
    mix.headphones.as_mut().unwrap().normalize = 50;
    assert!(!full_volume(&mix));
}

#[test]
fn separate_player_never_bypasses_to_a_different_volume_on_pause() {
    let gate = Gate::new(2);
    let start = Instant::now();
    let mut watch = Watch::new(start);
    let mode = Delivery::Redirect;
    let mut check = |seconds, state, full, sample| {
        gate.rendered.store(true, Ordering::Release);
        assert!(gate.record(&mut 0, &[sample, 0.]));
        watch.activity = state;
        watch
            .check(
                start + Duration::from_secs(seconds),
                &gate,
                mode.can_bypass(|| full),
            )
            .unwrap()
    };
    assert_eq!(check(0, Activity::Playing, true, 0.), Phase::Probe);
    assert_eq!(check(1, Activity::Playing, true, 0.1), Phase::Playing);
    for full in [false, true] {
        let phase = check(90, Activity::Idle, full, 0.);
        assert!(phase == Phase::Quiet && mode.active(&phase));
    }
    assert_eq!(check(91, Activity::Playing, true, 0.2), Phase::Playing);
    assert!(Delivery::Direct.can_bypass(|| true));
    assert!(!Delivery::Direct.can_bypass(|| false));
}

#[test]
fn persistent_audio_from_an_idle_player_fails_closed() {
    let gate = Gate::new(2);
    let start = Instant::now();
    let mut watch = Watch::new(start);
    let mut check = |ms, state| {
        gate.rendered.store(true, Ordering::Release);
        assert!(gate.record(&mut 0, &[0.2, 0.1]));
        watch.activity = state;
        watch.check(start + Duration::from_millis(ms), &gate, false)
    };
    assert_eq!(check(0, Activity::Playing).unwrap(), Phase::Playing);
    assert!(check(20, Activity::Idle).is_ok()); // one last block
    assert!(check(2000, Activity::Idle).is_ok()); // resume overlap
    assert_eq!(check(2020, Activity::Playing).unwrap(), Phase::Playing);
    for ms in (2040..2800).step_by(20) {
        assert!(check(ms, Activity::Idle).is_ok());
    }
    assert!(check(2800, Activity::Idle).is_err());
}

#[test]
fn idle_requires_the_original_player_and_no_competing_output() {
    assert_eq!(activity(1, &[7], 7, true), Some(Activity::Playing));
    assert_eq!(activity(0, &[7], 7, true), Some(Activity::Idle));
    assert_eq!(activity(0, &[], 7, true), Some(Activity::Idle));
    for devices in [&[9][..], &[7, 9], &[7, 7], &[0]] {
        assert!(activity(1, devices, 7, true).is_none());
        assert!(activity(0, devices, 7, true).is_none());
    }
    assert!(activity(1, &[], 7, true).is_none());
    assert!(activity(2, &[7], 7, true).is_none());
    assert!(activity(1, &[0], 0, true).is_none());
    // The app's own AUHAL output is required throughout a pause.
    assert!(activity(0, &[7], 7, false).is_none());
    assert!(activity(0, &[], 7, false).is_none());
    assert!(activity(1, &[9], 7, false).is_none());
    assert_eq!(activity(1, &[7, 9], 7, false), Some(Activity::Playing));
}

#[test]
fn idle_discards_audio_and_resume_rechecks_devices_and_identity() {
    let gate = Gate::new(2);
    gate.switch(true, || Ok(())).unwrap();
    let mut frames = Vec::new();
    let mut send = |data: &[f32]| frames.extend_from_slice(data);
    assert!(gate.record(&mut 1, &[1., 1.]));
    let idle = gate.release(|| Ok(Activity::Idle), &mut send).unwrap();
    assert!(gate.blocks.is_empty());
    assert!(gate.record(&mut 1, &[2., 2.]));
    let mut checks = 0;
    gate.release(
        || {
            idle.confirm(
                || {
                    checks += 1;
                    Ok(Activity::Playing)
                },
                || Ok(()),
            )
        },
        &mut send,
    )
    .unwrap();
    assert_eq!(checks, 2);
    assert!(gate.record(&mut 1, &[3., 3.]));
    assert!(
        gate.release(
            || idle.confirm(|| Ok(Activity::Playing), || bail!(CHANGED)),
            &mut send,
        )
        .is_err()
    );
    let mut results = [Ok(Activity::Playing), Err(anyhow::anyhow!(CHANGED))].into_iter();
    assert!(
        gate.release(
            || idle.confirm(|| results.next().unwrap(), || Ok(())),
            &mut send,
        )
        .is_err()
    );
    assert_eq!(frames, [2., 2.]);
}

#[test]
fn brief_io_gaps_long_pauses_and_resumption_keep_the_renderer_watchdog() {
    let gate = Gate::new(2);
    let start = Instant::now();
    let mut watch = Watch::new(start);
    let mut check = |ms, state, signal, full| {
        gate.rendered.store(true, Ordering::Release);
        if signal {
            assert!(gate.record(&mut 0, &[0.25, 0.25]));
        }
        watch.activity = state;
        watch.check(start + Duration::from_millis(ms), &gate, full)
    };
    assert_eq!(
        check(0, Activity::Playing, true, false).unwrap(),
        Phase::Playing
    );
    assert_eq!(
        check(20, Activity::Idle, false, false).unwrap(),
        Phase::Playing
    );
    assert_eq!(
        check(40, Activity::Playing, true, false).unwrap(),
        Phase::Playing
    );
    assert_eq!(
        check(2000, Activity::Idle, false, false).unwrap(),
        Phase::Quiet
    );
    assert_eq!(
        check(32000, Activity::Idle, true, false).unwrap(),
        Phase::Quiet
    );
    assert_eq!(
        check(33000, Activity::Idle, false, true).unwrap(),
        Phase::PassThrough
    );
    assert_eq!(
        check(33020, Activity::Playing, true, true).unwrap(),
        Phase::Playing
    );
    assert!(check(34000, Activity::Playing, false, true).is_err());
    watch.activity = Activity::Idle;
    assert!(
        watch
            .check(start + Duration::from_secs(35), &gate, true)
            .is_err()
    );
}

#[test]
fn reject_reversed_empty_stale_or_self_referential_process_filters() {
    let app = Processes::Only(42);
    let own = Processes::Except(7);
    assert!(app.verified(7, false, 1, Some(42)));
    assert!(own.verified(7, true, 1, Some(7)));
    assert!(!app.verified(7, true, 1, Some(42)));
    assert!(!own.verified(7, false, 1, Some(7)));
    assert!(!app.verified(7, false, 2, Some(42)));
    assert!(!app.verified(7, false, 0, None));
    assert!(!app.verified(7, false, 1, Some(9)));
    assert!(!app.verified(42, false, 1, Some(42)));
    assert!(!own.verified(8, true, 1, Some(7)));
    assert!(!Processes::All.verified(7, true, 1, Some(7)));
}

#[test]
fn process_blocks_never_split_multichannel_frames() {
    for n in (2..=8).chain([12]) {
        let gate = Gate::new(n);
        gate.switch(true, || Ok(())).unwrap();
        let data: Vec<_> = (0..(541 * n)).map(|v| v as f32).collect();
        assert!(gate.record(&mut 1, &data));
        let mut flat = Vec::new();
        gate.release(
            || Ok(Activity::Playing),
            |block| {
                assert!(block.len().is_multiple_of(n));
                flat.extend_from_slice(block);
            },
        )
        .unwrap();
        assert_eq!(data, flat);
    }
}

#[test]
fn a_full_multichannel_slice_can_overlap_the_previous_verification() {
    for n in (2..=8).chain([12]) {
        let gate = Gate::new(n);
        gate.switch(true, || Ok(())).unwrap();
        let count = io::MAX_FRAMES as usize * n;
        let mut epoch = 1;
        assert!(gate.record(&mut epoch, &vec![0.25; count]));
        let mut first = 0;
        gate.release(
            || {
                assert!(gate.record(&mut epoch, &vec![0.5; count]));
                Ok(Activity::Playing)
            },
            |block| {
                first += block.len();
                assert!(block.iter().all(|&v| v == 0.25));
            },
        )
        .unwrap();
        assert_eq!(first, count);
        let mut second = 0;
        gate.release(
            || Ok(Activity::Playing),
            |block| {
                second += block.len();
                assert!(block.iter().all(|&v| v == 0.5));
            },
        )
        .unwrap();
        assert_eq!(second, count);
    }
}

#[test]
fn only_a_single_verified_stereo_output_stream_is_eligible() {
    let mut s = Source {
        purpose: Purpose::Player,
        device: 7,
        output: 12,
        input: Input::PlaybackTap,
        rate: 48000,
        map: Map::example(2),
    };
    let usb = hal::kAudioDeviceTransportTypeUSB;
    assert!(eligible(usb, &[12], &s));
    assert!(eligible(hal::kAudioDeviceTransportTypeBuiltIn, &[12], &s));
    for unsupported in [
        0,
        hal::kAudioDeviceTransportTypeVirtual,
        hal::kAudioDeviceTransportTypeAggregate,
        hal::kAudioDeviceTransportTypeBluetooth,
    ] {
        assert!(!eligible(unsupported, &[12], &s));
    }
    assert!(!eligible(usb, &[], &s));
    assert!(!eligible(usb, &[18], &s));
    assert!(!eligible(usb, &[12, 13], &s));
    s.input = Input::BlackHole(8);
    assert!(!eligible(usb, &[12], &s));
    s.input = Input::PlaybackTap;
    for n in [3, 4, 6, 8] {
        s.map = Map::example(n);
        assert!(!eligible(usb, &[12], &s));
    }
}

#[test]
fn only_blocks_captured_before_a_successful_check_reach_dsp() {
    let gate = Gate::new(2);
    let mut epoch = 0;
    let mut sent = Vec::new();
    let mut send = |data: &[f32]| sent.extend_from_slice(data);
    assert!(gate.record(&mut epoch, &[1., 1.])); // probe, direct audio
    gate.switch(true, || Ok(())).unwrap();
    assert!(gate.record(&mut epoch, &[2., 2.])); // overlaps the probe
    assert!(gate.record(&mut epoch, &[3.; 600]));
    gate.release(
        || {
            // This callback arrives during verification. It must
            // wait for a subsequent successful check.
            assert!(gate.record(&mut epoch, &[4., 4.]));
            Ok(Activity::Playing)
        },
        &mut send,
    )
    .unwrap();
    assert!(gate.release(|| bail!(UNSAFE), &mut send).is_err());
    gate.switch(false, || Ok(())).unwrap();
    gate.switch(true, || Ok(())).unwrap();
    assert!(gate.record(&mut epoch, &[5., 5.]));
    assert!(gate.record(&mut epoch, &[6., 6.]));
    gate.release(|| Ok(Activity::Playing), &mut send).unwrap();
    assert_eq!(sent.len(), 602);
    assert_eq!(sent[..600], [3.; 600]);
    assert_eq!(sent[600..], [6., 6.]);
}

#[test]
fn delayed_mute_and_release_stay_gated_and_never_repeat_the_write() {
    let gate = Gate::new(2);
    let render = || {
        let mut data = [0.; 2];
        gate.render(&mut data, |buf| buf.fill(0.25));
        data
    };
    for redirect in [true, false] {
        let mut writes = 0;
        let mut reads = 0;
        gate.switch(redirect, || {
            writes += 1;
            confirm_mute(redirect, || {
                assert_eq!(render(), [0.; 2]);
                reads += 1;
                Ok(if reads == 1 { !redirect } else { redirect })
            })
        })
        .unwrap();
        assert_eq!((writes, reads), (1, 2));
        assert_eq!(render(), if redirect { [0.25; 2] } else { [0.; 2] });
    }
}

#[test]
fn failed_tap_verification_is_terminal_even_when_the_mute_is_pending() {
    let gate = Gate::new(2);
    let mut reads = 0;
    let failed = gate.switch(true, || {
        confirm_mute(true, || {
            reads += 1;
            match reads {
                1 => Ok(false),
                2 => bail!(CHANGED),
                _ => panic!("must not retry after an identity change"),
            }
        })
    });
    assert_eq!(failed.unwrap_err().to_string(), CHANGED);
    assert_eq!(gate.epoch.load(Ordering::Acquire), 0);
    let stuck = gate.switch(true, || confirm_mute(true, || Ok(false)));
    assert_eq!(stuck.unwrap_err().to_string(), UNSAFE);
    assert_eq!(gate.epoch.load(Ordering::Acquire), 0);
}

#[test]
fn bypass_failed_changes_and_overlapping_callbacks_are_silent() {
    let gate = Gate::new(2);
    let output = || {
        let mut data = [0.; 2];
        gate.render(&mut data, |buf| buf.fill(1.));
        data
    };
    assert_eq!(output(), [0.; 2]);
    assert!(gate.switch(true, || bail!(UNSAFE)).is_err());
    assert_eq!(output(), [0.; 2]);
    gate.switch(true, || {
        assert_eq!(output(), [0.; 2]);
        Ok(())
    })
    .unwrap();
    assert_eq!(output(), [1.; 2]);
    let mut data = [1.; 2];
    gate.render(&mut data, |_| {
        assert!(
            gate.switch(false, || {
                assert_eq!(output(), [0.; 2]);
                bail!(UNSAFE)
            })
            .is_err()
        );
    });
    assert_eq!(data, [0.; 2]);
    assert_eq!(output(), [0.; 2]);
}

#[test]
fn stalled_callbacks_and_an_inconclusive_probe_stop_the_route() {
    let gate = Gate::new(2);
    let start = Instant::now();
    let mut watch = Watch::new(start);
    let late = start + Duration::from_secs(8);
    assert!(!watch.check(start, &gate, true).unwrap().redirect());
    assert!(watch.check(late, &gate, true).is_err());
    gate.rendered.store(true, Ordering::Release);
    assert!(gate.record(&mut 0, &[0., 0.]));
    assert_eq!(
        watch.check(late, &gate, true).unwrap_err().to_string(),
        NO_SIGNAL
    );
    gate.heard.store(true, Ordering::Release);
    assert_eq!(watch.check(late, &gate, true).unwrap(), Phase::Playing);
    gate.rendered.store(true, Ordering::Release);
    assert!(
        watch
            .check(late + Duration::from_secs(1), &gate, true)
            .is_err()
    );
}

#[test]
fn a_pause_can_release_direct_sound_only_at_full_volume() {
    let gate = Gate::new(2);
    let start = Instant::now();
    let mut watch = Watch::new(start);
    let mut check = |seconds, full, sample| {
        gate.rendered.store(true, Ordering::Release);
        assert!(gate.record(&mut 0, &[sample, 0.]));
        watch
            .check(start + Duration::from_secs(seconds), &gate, full)
            .unwrap()
    };
    assert_eq!(check(0, true, 0.), Phase::Probe);
    assert_eq!(check(1, false, 0.2), Phase::Playing);
    assert_eq!(check(30, true, 0.), Phase::Playing);
    let quiet = check(31, false, 0.);
    assert!(quiet.redirect() && quiet == Phase::Quiet);
    assert_eq!(check(32, true, 0.), Phase::PassThrough);
    assert_eq!(check(33, false, 0.), Phase::Quiet);
    assert_eq!(check(40, true, 0.2), Phase::Playing);
}

#[test]
fn reject_malformed_and_overflowed_blocks_without_overwriting_samples() {
    for channels in [0, 1, 9, usize::MAX] {
        assert!(!Gate::new(channels).record(&mut 1, &[0.; 8]));
    }
    let gate = Gate::new(2);
    gate.switch(true, || Ok(())).unwrap();
    let mut epoch = 1;
    assert!(!gate.record(&mut epoch, &[0.]));
    assert!(!gate.record(&mut epoch, &[0., f32::NAN]));
    for _ in 0..gate.blocks.capacity() {
        assert!(gate.record(&mut epoch, &[0.25, 0.5]));
    }
    assert!(!gate.record(&mut epoch, &[1., 1.]));
    gate.release(
        || Ok(Activity::Playing),
        |data| assert_eq!(data, [0.25, 0.5]),
    )
    .unwrap();
}
