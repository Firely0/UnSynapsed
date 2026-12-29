use super::*;
use std::time::Duration as D;

// Hand-written bytes independent of the encoder: 100 ms followed by
// 250 ms on a five-channel strip, with distinct red, green and blue.
#[rustfmt::skip]
const LINK: [u8; 58] = [
    1, 0, 0, 0,  0, 0,  2, 0, 0, 0,
    0xcd, 0xcc, 0xcc, 0x3d,
    1, 2, 3, 0,  0, 0, 0, 0,  4, 5, 6, 0,  7, 8, 9, 0,  0, 0, 0, 0,
    0, 0, 0x80, 0x3e,
    0, 0, 0, 0,  0, 0, 0, 0,  0, 0, 0, 0,  0, 0, 0, 0,  0xff, 0xfe, 0x80, 0,
];

#[test]
fn strip_samples_hold_until_the_exact_boundary_and_skip_missed_frames() {
    let clip = parse(&LINK).unwrap();
    assert_eq!(clip.kind(), Kind::Link);
    assert_eq!(clip.frame_count(), 2);
    assert_eq!(clip.frame_duration(0), Some(D::from_millis(100)));
    assert_eq!(clip.frame_duration(1), Some(D::from_millis(250)));
    assert_eq!(clip.duration(), D::from_millis(350));
    assert_eq!(clip.colors(0).unwrap()[2], [4, 5, 6]);
    assert_eq!(clip.colors(1).unwrap()[4], [255, 254, 128]);
    let first = clip.frame(0).unwrap();
    assert_eq!(first.zone(0, 0, 1), [1, 2, 3]);
    assert!(Arc::ptr_eq(&first, &clip.frame_at(D::ZERO, false).unwrap()));
    for (ns, index) in [(99_999_999, 0), (100_000_000, 1), (349_999_999, 1)] {
        for looped in [true, false] {
            assert_eq!(clip.frame_index_at(D::from_nanos(ns), looped), Some(index));
        }
    }
    assert!(clip.frame_at(clip.duration(), false).is_none());
    assert!(clip.frame_at(D::MAX, false).is_none());
    assert_eq!(clip.frame_index_at(clip.duration(), true), Some(0));
    assert_eq!(
        clip.frame_index_at(D::from_millis(350_000_100), true),
        Some(1)
    );
    assert_eq!(clip.frame_index_at(D::MAX, true), Some(1));
    assert!(clip.frame(2).is_none());
    assert!(clip.colors(usize::MAX).is_none());
    assert!(clip.frame_duration(usize::MAX).is_none());
    assert_eq!(clip.encode(), LINK);
}

#[test]
fn file_tags_and_rgb_order_are_independent_of_the_renderer() {
    // Dimensions cross-checked with Razer's Blank_* and Random_* SDK test
    // files and RzChromaSDKTypes.h for the extended keyboard. Synthetic RGB.
    for (ty, device, kind, rows, cols) in [
        (0, 0, Kind::Link, 1, 5),
        (0, 1, Kind::Headset, 1, 5),
        (0, 2, Kind::Mousepad, 1, 15),
        (1, 0, Kind::Keyboard, 6, 22),
        (1, 1, Kind::Keypad, 4, 5),
        (1, 2, Kind::Mouse, 9, 7),
        (1, 3, Kind::Keyboard, 8, 24),
    ] {
        let mut bytes = vec![1, 0, 0, 0, ty, device, 1, 0, 0, 0, 0, 0, 0, 0x3f];
        let mut colors = Vec::new();
        for r in 0..rows {
            for c in 0..cols {
                bytes.extend([r as u8, c as u8, 250, 0]);
                colors.push([r as u8, c as u8, 250]);
            }
        }
        let clip = parse(&bytes).unwrap();
        assert_eq!(clip.kind(), kind);
        assert_eq!(clip.dimensions(), (rows, cols));
        assert_eq!(clip.colors(0).unwrap(), colors);
        assert_eq!(clip.encode(), bytes);
        let exported =
            Animation::from_frames(kind, rows, cols, [(D::from_millis(500), colors)]).unwrap();
        assert_eq!(exported.encode(), bytes);
        let frame = clip.frame(0).unwrap();
        match kind {
            Kind::Mousepad => {
                assert_eq!(frame.zone(0, 14, 20), [0, 14, 250]);
                assert_eq!(frame.zone(0, 15, 20), [0; 3]);
            }
            Kind::Mouse => assert_eq!(frame.zone(1, 0, 1), [2, 3, 250]),
            Kind::Keyboard => {
                let layout = crate::studio::layout::find(0x0227, 1).unwrap();
                let (i, w) = layout
                    .cells
                    .iter()
                    .enumerate()
                    .find(|(_, c)| c.key == Some(26))
                    .unwrap();
                let border = u8::from(rows == 8);
                assert_eq!(frame.cell(layout, w, i), [2 + border, 3 + border, 250]);
            }
            _ => {}
        }
    }
}

#[test]
fn short_frames_obey_the_sdk_floor_without_altering_the_file() {
    for seconds in [0., f32::MIN_POSITIVE, 0.01, 0.032, 0.033] {
        let mut bytes = LINK;
        bytes[10..14].copy_from_slice(&seconds.to_le_bytes());
        let clip = parse(&bytes).unwrap();
        assert_eq!(clip.frame_duration(0), Some(D::from_millis(33)));
        assert_eq!(clip.frame_index_at(D::from_millis(33), false), Some(1));
        assert_eq!(clip.duration(), D::from_millis(283));
        assert_eq!(clip.encode(), bytes);
    }
}

#[test]
fn whole_milliseconds_are_stable_across_independent_float_encoders() {
    // Binary32 seconds packed independently from the full decimal value.
    // Splitting off whole seconds first can round in either direction.
    for (ms, canonical, split) in [
        (1111, 0x3f8e_353fu32, 0x3f8e_3540u32),
        (1116, 0x3f8e_d917, 0x3f8e_d916),
        (1728, 0x3fdd_2f1b, 0x3fdd_2f1a),
    ] {
        let duration = D::from_millis(ms);
        let generated =
            Animation::from_frames(Kind::Link, 1, 5, [(duration, vec![[0; 3]; 5])]).unwrap();
        assert_eq!(generated.encode()[10..14], canonical.to_le_bytes());
        for bits in [canonical, split] {
            let mut file = LINK;
            file[10..14].copy_from_slice(&bits.to_le_bytes());
            let clip = parse(&file).unwrap();
            assert_eq!(clip.frame_duration(0), Some(duration));
            assert_eq!(clip.frame_index_at(duration, false), Some(1));
            assert_eq!(clip.encode(), file);
        }
    }
}

#[test]
fn fractional_milliseconds_survive_many_loops_and_reexport() {
    let frames = [33_000, 62_500, 125_000, 500_000]
        .into_iter()
        .enumerate()
        .map(|(i, micros)| (D::from_micros(micros), vec![[i as u8, 0, 0]; 20]));
    let original = Animation::from_frames(Kind::Keypad, 4, 5, frames).unwrap();
    let clip = parse(&original.encode()).unwrap();
    assert_eq!(clip.duration(), D::from_micros(720_500));
    let start = clip.duration() * 1_000_000;
    for (micros, index) in [(0, 0), (33_000, 1), (95_500, 2), (220_500, 3), (720_500, 0)] {
        let frame = clip.frame_at(start + D::from_micros(micros), true).unwrap();
        assert_eq!(frame.zone(0, 0, 1), [index, 0, 0]);
    }
}

#[test]
fn decoded_budget_counts_shared_storage_once_and_includes_padded_pixels() {
    let counters = 2 * size_of::<usize>();
    let fixed = size_of::<Animation>() + counters;
    let per_frame = size_of::<TimedFrame>() + counters + size_of::<Frame>();
    for (kind, rows, cols, pixels) in [
        (Kind::Headset, 1, 5, 5),
        (Kind::Mousepad, 1, 15, 20),
        (Kind::Keyboard, 8, 24, 192),
    ] {
        for n in [1, 100] {
            let frames = (0..n).map(|_| (D::from_millis(100), vec![[0; 3]; rows * cols]));
            let clip = Animation::from_frames(kind, rows, cols, frames).unwrap();
            let copy = clip.clone();
            assert!(Arc::ptr_eq(&clip.frames, &copy.frames));
            assert_eq!(
                clip.decoded_bytes(),
                fixed + n * (per_frame + pixels * size_of::<Rgb>())
            );
        }
    }
}

#[test]
fn file_and_frame_budgets_also_apply_to_generated_clips() {
    let strip = || (MIN_FRAME_DURATION, vec![[0u8; 3]; 5]);
    let at_limit = std::iter::repeat_with(strip).take(MAX_FRAMES);
    let clip = Animation::from_frames(Kind::Headset, 1, 5, at_limit).unwrap();
    let decoded = parse(&clip.encode()).unwrap();
    assert_eq!(decoded.frame_count(), MAX_FRAMES);
    assert_eq!(decoded.duration(), D::from_millis(33 * MAX_FRAMES as u64));
    assert_eq!(
        decoded.frame_index_at(decoded.duration() - D::from_nanos(1), false),
        Some(MAX_FRAMES - 1)
    );
    assert!(Animation::from_frames(Kind::Headset, 1, 5, std::iter::repeat_with(strip)).is_err());
    let largest = CANVASES.iter().find(|c| c.rows == 8).unwrap();
    assert!(largest.limit() < MAX_FRAMES);
    assert!(10 + largest.limit() * 772 <= MAX_BYTES);
    assert!(10 + (largest.limit() + 1) * 772 > MAX_BYTES);
}

#[test]
fn malformed_headers_wrong_lengths_and_non_color_data_fail_closed() {
    for n in 0..LINK.len() {
        assert!(parse(&LINK[..n]).is_err(), "length {n}");
    }
    for (offset, value) in [
        (0, 2),
        (3, 1),
        (4, 2),
        (5, 3),
        (4, 1),
        (6, 0),
        (6, 1),
        (17, 1),
        (57, 255),
    ] {
        let mut bytes = LINK;
        bytes[offset] = value;
        assert!(parse(&bytes).is_err(), "offset {offset}");
    }
    let mut bytes = LINK.to_vec();
    bytes.push(0);
    assert!(parse(&bytes).is_err());
    bytes[6..10].fill(255);
    assert!(parse(&bytes[..10]).is_err());
    bytes[6..10].copy_from_slice(&((MAX_FRAMES + 1) as u32).to_le_bytes());
    bytes.resize(10 + (MAX_FRAMES + 1) * 24, 0);
    assert!(parse(&bytes).is_err());
}

#[test]
fn malformed_timing_and_invalid_export_canvases_are_rejected() {
    for seconds in [
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        -0.001,
        3600.,
        f32::MAX,
    ] {
        let mut bytes = LINK;
        bytes[34..38].copy_from_slice(&seconds.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }
    assert!(Animation::from_frames(Kind::Link, 1, 5, []).is_err());
    for (kind, rows, cols, count) in [
        (Kind::Mousepad, 1, 20, 20),
        (Kind::Mouse, 1, 30, 30),
        (Kind::Keyboard, usize::MAX, usize::MAX, 1),
        (Kind::Headset, 1, 5, 4),
        (Kind::Keypad, 4, 5, 21),
    ] {
        assert!(
            Animation::from_frames(kind, rows, cols, [(D::from_secs(1), vec![[0; 3]; count])])
                .is_err()
        );
    }
    let link = |duration| Animation::from_frames(Kind::Link, 1, 5, [(duration, vec![[0; 3]; 5])]);
    assert_eq!(link(MAX_DURATION).unwrap().duration(), MAX_DURATION);
    assert!(link(MAX_DURATION + D::from_nanos(1)).is_err());
    assert!(link(D::MAX).is_err());
}
