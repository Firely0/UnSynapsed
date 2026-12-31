//! Synthetic movie, bypass and clock tests. No OS streams or device access.
use super::{headphones::Renderer, spatial::Plan, *};

const RATE: u32 = 48_000;

fn impulse(channel: usize) -> Frame {
    Frame::from(12, |c| f32::from(c == channel))
}
fn energy(samples: &[Pair]) -> Pair {
    std::array::from_fn(|i| samples.iter().map(|x| x[i] * x[i]).sum())
}
fn response(r: &mut Renderer, channel: usize) -> [Pair; 256] {
    std::array::from_fn(|i| {
        let f = if i == 0 {
            impulse(channel)
        } else {
            Frame::default()
        };
        r.stereo(f, i as u64, Mode::Live)
    })
}

#[test]
fn speaker_levels_only_attenuate_the_selected_channel_and_slew_on_change() {
    for enabled in [true, false] {
        let base = Plan {
            enabled,
            ..Plan::default()
        };
        let mut r = Renderer::new(RATE, base);
        for channel in 0..12 {
            let mut plan = base;
            *plan.gain_mut(channel).unwrap() = 0;
            let mut muted = Renderer::new(RATE, plan);
            assert!(response(&mut muted, channel).iter().all(|v| *v == [0.; 2]));
            let next = (channel + 1) % 12;
            assert_eq!(response(&mut muted, next), response(&mut r, next));
            muted.update(base);
            for i in 0..260 {
                muted.stereo(Frame::default(), i, Mode::Live);
            }
            assert_eq!(response(&mut muted, channel), response(&mut r, channel));
        }
    }
    let mut plan = Plan {
        enabled: false,
        ..Plan::default()
    };
    let mut r = Renderer::new(RATE, plan);
    plan.levels[0] = 0;
    r.update(plan);
    let mut last = 0.6;
    for i in 0..260 {
        let [left, right] = r.stereo(impulse(0), i, Mode::Live);
        assert_eq!(right, 0.);
        assert!(left <= last && last - left < 0.003);
        last = left;
    }
    assert_eq!(last, 0.);
    plan.levels[0] = 101;
    assert!(!plan.valid());
}

#[test]
fn movie_channels_localize_on_the_correct_side_and_keep_dialogue_centred() {
    let mut r = Renderer::new(RATE, Plan::default());
    let signals: [_; 12] = std::array::from_fn(|i| response(&mut r, i));
    for (left, right) in [(0, 1), (4, 5), (6, 7), (8, 9), (10, 11)] {
        let [near, far] = energy(&signals[left]);
        assert!(near > 2. * far);
        for (&[l, r], &[a, b]) in signals[left].iter().zip(&signals[right]) {
            assert_eq!([l, r], [b, a]);
        }
    }
    assert_ne!(signals[4], signals[6]);
    for channel in 8..12 {
        let direction = system::SPEAKER_CHANNELS
            .iter()
            .position(|&c| c == channel)
            .unwrap();
        assert!(direction >= 7);
        for (i, other) in signals.iter().enumerate() {
            if i != channel {
                assert_ne!(signals[channel], *other);
            }
        }
        // Compare the height response against the same azimuth in the
        // horizontal measurement set. This rules out simple panning.
        let (bed, angle) = match channel {
            8 => (0, -45),
            9 => (1, 45),
            10 => (4, -135),
            _ => (5, 135),
        };
        let mut plan = Plan::default();
        let index = system::SPEAKER_CHANNELS
            .iter()
            .position(|&c| c == bed)
            .unwrap();
        plan.angles[index] = angle;
        assert_eq!(angle, plan.angles[direction]);
        assert_ne!(
            signals[channel],
            response(&mut Renderer::new(RATE, plan), bed)
        );
    }
    for i in [2, 3] {
        let [l, r] = energy(&signals[i]);
        assert!(l > 0.01 && (l - r).abs() < 1e-6);
    }
    let mut plan = Plan::default();
    for azimuth in [-15, 15] {
        plan.angles[0] = azimuth;
        r.update(plan);
        let [l, r] = energy(&response(&mut r, 2));
        assert_eq!(l > r, azimuth < 0);
    }
}

#[test]
fn bypass_fold_down_preserves_centre_lfe_both_surround_pairs_and_heights() {
    let mut r = Renderer::new(
        RATE,
        Plan {
            enabled: false,
            ..Default::default()
        },
    );
    let c = 0.6 * FRAC_1_SQRT_2;
    let expected = [
        [0.6, 0.],
        [0., 0.6],
        [c, c],
        [0.32, 0.32],
        [c, 0.],
        [0., c],
        [c, 0.],
        [0., c],
        [c, 0.],
        [0., c],
        [c, 0.],
        [0., c],
    ];
    for (i, v) in expected.into_iter().enumerate() {
        assert_eq!(r.stereo(impulse(i), 0, Mode::Live), v);
    }
    assert_eq!(r.stereo(Frame::from(2, |_| 0.25), 0, Mode::Live), [0.15; 2]);
}

#[test]
fn bypass_drains_the_old_impulse_even_when_reenabled_immediately_after_a_fade() {
    let mut r = Renderer::new(RATE, Plan::default());
    r.stereo(impulse(6), 0, Mode::Live);
    r.update(Plan {
        enabled: false,
        ..Default::default()
    });
    for i in 1..320 {
        r.stereo(Frame::default(), i, Mode::Live);
    }
    r.update(Plan::default());
    for i in 320..640 {
        assert_eq!(r.stereo(Frame::default(), i, Mode::Live), [0.; 2]);
    }
}

#[test]
fn rapid_bypass_normalization_and_position_edits_ramp_instead_of_stepping() {
    let mut p = Plan::default();
    let mut r = Renderer::new(RATE, p);
    let sample = Frame::from(2, |i| if i == 0 { 0.25 } else { 0.05 });
    let mut previous = [0.; 2];
    for i in 0..3600 {
        if i >= 500 && i % 43 == 0 {
            p.enabled = !p.enabled;
            p.competitive = !p.competitive;
            p.distance = if p.enabled { 100 } else { 1 };
            p.normalize = if p.enabled { 0 } else { 100 };
            p.angles[6] = if p.enabled { -15 } else { -60 };
            p.voice = if p.enabled { 0 } else { 100 };
            r.update(p);
        }
        let out = r.stereo(sample, i, Mode::Live);
        if i >= 500 {
            for ear in 0..2 {
                assert!((out[ear] - previous[ear]).abs() < 0.005, "frame {i}");
            }
        }
        previous = out;
    }
}

#[test]
fn correlated_bass_and_maximum_boosts_do_not_clip_the_playback_endpoint() {
    for enabled in [true, false] {
        let tap = Tap::new(RATE);
        tap.feed(5000 * 12, 12, |i| {
            (TAU * 90. * (i / 12) as f32 / RATE as f32).sin() * 0.9
        });
        let mix = Mix {
            rear: 100,
            headphones: Some(Plan {
                enabled,
                bass: 100,
                voice: 100,
                normalize: 100,
                eq: [12; 10],
                ..Default::default()
            }),
            ..Default::default()
        };
        let bus = Shared::new(mix);
        bus.opened.store(true, Ordering::Release);
        let mut sink = Sink::new(bus, Mode::Live, RATE, true, Some(tap));
        let mut peak = 0f32;
        sink.render(2 * 4096, 2, |_, x| {
            assert!(x.is_finite() && x.abs() < 0.981);
            peak = peak.max(x.abs());
        });
        assert!(peak > 0.97);
    }
}

#[test]
fn preview_levels_remain_low_after_eq_and_normalization() {
    let mut r = Renderer::new(
        RATE,
        Plan {
            eq: [12; 10],
            normalize: 100,
            bass: 100,
            voice: 100,
            ..Default::default()
        },
    );
    let mut frames = [Frame::default(); 512];
    for sec in 0..8 {
        let start = sec * u64::from(RATE) + 6400;
        ambience::identify(&mut frames, RATE, start, None, false);
        let mut peak = 0f32;
        for (i, sample) in frames.iter().enumerate() {
            for v in r.stereo(*sample, start + i as u64, Mode::Test) {
                assert!(v.is_finite() && v.abs() <= 0.08);
                peak = peak.max(v.abs());
            }
        }
        assert!(peak > 0.001);
    }
}

#[test]
fn blade_stereo_is_flat_at_zero_and_applies_a_single_boost_at_one_khz() {
    let response = |db| {
        let tap = Tap::new(RATE);
        tap.feed(6000 * 2, 2, |i| {
            if i % 2 == 0 {
                (TAU * 1000. * (i / 2) as f32 / RATE as f32).sin() * 0.1
            } else {
                0.
            }
        });
        let mut eq = [0; 10];
        eq[5] = db;
        let mix = Mix {
            rear: 100,
            blade: Some(blade::Port::Speakers),
            headphones: Some(Plan {
                enabled: false,
                eq,
                ..Plan::default()
            }),
            ..Mix::default()
        };
        assert!(mix.valid());
        let bus = Shared::new(mix);
        bus.opened.store(true, Ordering::Release);
        let mut sink = Sink::new(bus, Mode::Live, RATE, true, Some(tap));
        let mut power = 0_f32;
        sink.render(4800 * 2, 2, |i, v| {
            if i % 2 == 1 {
                assert_eq!(v, 0.);
            } else if i >= 2400 * 2 {
                power += v * v;
            }
        });
        (power * 2. / 2400.).sqrt()
    };
    let flat = response(0);
    assert!((flat - 0.1).abs() < 0.002, "{flat}");
    let db = 20. * (response(6) / flat).log10();
    assert!((db - 6.).abs() < 0.2, "{db}");
}
