use super::*;

#[test]
fn software_effects_check_the_product_page_and_the_renderer() {
    for (pid, choices, tidal) in [
        (0x30c, &[][..], false),
        (0x30d, &[8, 7, 3, 4], true),
        (0x30e, &[], false),
        (0x30f, &[], false),
        (0x310, &[1, 2, 5, 6], true),
        (0x316, &[1, 2, 5, 6], true),
        (0x317, &[3, 4], true),
    ] {
        assert_eq!(directions(pid), choices);
        for direction in 0..=12 {
            for rate in [0, 15, 16, 25, 33, 40, 55, 75, 100] {
                let wave = Effect::Wave { direction, rate };
                let expected =
                    choices.contains(&direction) && RATES.iter().any(|(v, _)| rate == *v);
                assert_eq!(wave.show(pid, 35).is_ok(), expected, "{pid:04X} {wave:?}");
            }
        }
        let tide = Effect::Tidal {
            colors: [[12, 34, 56], [90, 80, 70]],
        };
        assert_eq!(tide.show(pid, 100).is_ok(), tidal);
        assert!(tide.show(pid, 101).is_err());
        for gain in [0, 1, 100, MAX_AUDIO_GAIN, MAX_AUDIO_GAIN + 1] {
            let audio = Effect::Audio {
                color: [20, 30, 40],
                gain,
            };
            assert_eq!(
                audio.show(pid, 35).is_ok(),
                pid != 0x30c && crate::meter::AVAILABLE && (1..=MAX_AUDIO_GAIN).contains(&gain)
            );
        }
    }
}

fn frame(pid: u16, direction: u8, time: u32) -> Vec<Rgb> {
    let effect = Effect::Wave {
        direction,
        rate: 33,
    };
    let show = effect.show(pid, 100).unwrap();
    assert!(!show.fits(None));
    let track = show.track().unwrap();
    assert!(!track.matches("Wave"));
    assert_eq!(track.effect(), Some(effect));
    let other = if pid == 0x30d { 0x317 } else { 0x30d };
    let layout = strip::Layout::split(16, 2);
    assert!(Canvas::for_show(other, Some(24), layout, &show).is_err());
    let canvas = Canvas::for_show(pid, Some(24), layout, &show).unwrap();
    let mut rgb = vec![];
    canvas
        .render(show.timeline(), time, 0., None, |packet| {
            rgb.extend(
                packet[14..packet.len() - 2]
                    .chunks_exact(3)
                    .map(|chunk| [chunk[0], chunk[1], chunk[2]]),
            );
            Ok(())
        })
        .unwrap();
    rgb
}

fn same(a: Rgb, b: Rgb) {
    assert!(
        a.into_iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2),
        "{a:?} {b:?}"
    );
}

#[test]
fn wrapped_columns_and_vertical_rows_travel_in_both_directions() {
    for (direction, next) in [(8, 1), (7, 7)] {
        let before = frame(0x30d, direction, 0);
        let shifted = frame(0x30d, direction, 500);
        assert_eq!(before.len(), 80);
        assert_ne!(before[0], before[1]);
        for row in 0..10 {
            same(before[0], shifted[row * 8 + next]);
        }
    }
    for (direction, next) in [(3, 2), (4, 4)] {
        let before = frame(0x30d, direction, 0);
        let shifted = frame(0x30d, direction, 400);
        for col in 0..8 {
            same(before[3 * 8], shifted[next * 8 + col]);
        }
    }
    // Each standing bar is wired from bottom to top.
    for (direction, next) in [(3, 13), (4, 7)] {
        let before = frame(0x317, direction, 0);
        let shifted = frame(0x317, direction, 400);
        for base in [0, 30] {
            same(before[10], shifted[base + next]);
        }
    }
}

#[test]
fn split_wave_travels_along_the_assigned_strip_and_across_the_bar_gap() {
    for (direction, next) in [(1, 5), (2, 7), (5, 5), (6, 7)] {
        let before = frame(0x310, direction, 0);
        let shifted = frame(0x310, direction, 250);
        assert_eq!(before.len(), 24);
        assert_eq!(&before[16..], &[[0; 3]; 8]);
        same(before[6], shifted[next]);
        if direction >= 5 {
            for i in 0..8 {
                same(shifted[i], shifted[15 - i]);
            }
        }
    }
    for (direction, next) in [(5, 16), (6, 18)] {
        let before = frame(0x316, direction, 0);
        let shifted = frame(0x316, direction, 79);
        assert_eq!(before.len(), 40);
        same(before[17], shifted[next]);
        for i in 0..20 {
            same(shifted[i], shifted[39 - i]);
        }
    }
}
