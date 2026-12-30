//! Short, isolated sounds and control contention in the first render callback.
use super::*;

const RATES: [(u32, u32); 4] = [
    (48_000, 48_000),
    (44_100, 48_000),
    (32_000, 192_000),
    (192_000, 32_000),
];

#[test]
fn short_sounds_drain_before_a_different_source_resumes_after_silence() {
    for (source, rate) in RATES {
        for headphones in [false, true] {
            let tap = Tap::new(source);
            let mut input = if headphones {
                Input::headphones(tap.clone(), rate)
            } else {
                Input::new(tap.clone())
            };
            // A 10 ms notification, one frame after an underrun, then a
            // regular 50 ms block. Alternate ears to detect stale frames.
            for (ear, count) in [(0, source / 100), (1, 1), (0, source / 20)] {
                tap.feed(count as usize * 2, 2, |i| f32::from(i % 2 == ear) * 0.25);
                let mut output = vec![Frame::default(); rate as usize];
                for chunk in output.chunks_mut(237) {
                    input.read(chunk, rate);
                }
                let mut peak = 0f32;
                let mut sum = 0f32;
                for f in &output {
                    assert_eq!(f.front[1 - ear], 0.);
                    assert_eq!(f.surround[..2], f.front);
                    peak = peak.max(f.front[ear].abs());
                    sum += f.front[ear];
                }
                assert!(peak > 0.02, "{source} → {rate}, {count} frames");
                if count > 1 {
                    let expected = 0.25 * count as f32 * rate as f32 / source as f32;
                    assert!((sum / expected - 1.).abs() < 0.01);
                }
                let start = output.iter().position(|f| f.front != [0.; 2]).unwrap();
                if count < source / 25 {
                    assert!((rate as usize / 25..rate as usize * 81 / 1000).contains(&start));
                } else {
                    assert!(start < rate as usize / 1000);
                }
                assert!(
                    output[rate as usize / 8..]
                        .iter()
                        .all(|f| f.front == [0.; 2])
                );
                assert!(tap.data.is_empty());
                assert!(input.window.is_none());
            }
        }
    }
}

#[test]
fn the_final_impulse_survives_the_headphone_filter_delay() {
    for width in [8, 12] {
        let last = width - 1;
        for (source, rate) in RATES {
            let tap = Tap::new(source);
            let mut input = Input::headphones(tap.clone(), rate);
            let count = source as usize / 100;
            tap.feed(count * width, width, |i| f32::from(i == count * width - 1));
            let mut output = vec![Frame::default(); rate as usize / 8];
            // One read straddles the entire prebuffer, pulse and filter tail.
            input.read(&mut output, rate);
            let (at, peak) = output
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.surround[last].abs().total_cmp(&b.surround[last].abs()))
                .unwrap();
            assert!(peak.surround[last] > 0.08, "{source} → {rate}");
            assert!((rate as usize * 89 / 1000..rate as usize * 92 / 1000).contains(&at));
            assert!(output.iter().all(|f| {
                f.surround[..last]
                    .iter()
                    .chain(&f.surround[width..])
                    .all(|&sample| sample == 0.)
            }));
            assert!(input.window.is_none());
        }
    }
}

fn contested(mix: Mix) -> Vec<f32> {
    let tap = Tap::new(48_000);
    tap.feed(6000, 2, |i| if i % 2 == 0 { 0.25 } else { 0. });
    let bus = Shared::new(mix);
    let mut sink = Sink::new(bus.clone(), Mode::Live, 48_000, true, Some(tap));
    bus.opened.store(true, Ordering::Release);
    let _guard = bus.mix.lock().unwrap();
    let mut output = vec![f32::NAN; 4096];
    sink.render(output.len(), 2, |i, v| output[i] = v);
    assert_eq!(bus.stopped(), !mix.valid());
    output
}

#[test]
fn busy_first_callback_keeps_the_validated_gain_delay_and_eq() {
    for mix in [
        Mix {
            master: 0,
            ..Default::default()
        },
        Mix {
            rear: 0,
            ..Default::default()
        },
        Mix {
            mute: true,
            ..Default::default()
        },
        Mix {
            master: 101,
            ..Default::default()
        },
        Mix {
            master: 0,
            headphones: Some(Default::default()),
            ..Default::default()
        },
    ] {
        assert!(contested(mix).iter().all(|&v| v == 0.));
    }
    let output = contested(Mix {
        master: 30,
        rear: 20,
        duplicate: true,
        delay: 10,
        eq: [[-6, 0, 0], [6, 0, 0]],
        ..Default::default()
    });
    assert!(output[..2 * 480].iter().all(|&v| v == 0.));
    assert!(output[2 * 480] > 0.);
    assert!(output.iter().skip(1).step_by(2).all(|&v| v == 0.));
    let expected = 0.25 * 0.3 * 0.2 * 10f32.powf(6. / 20.);
    assert!((output[4094] - expected).abs() < 0.00005);
}
