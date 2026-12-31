use super::*;
use audio::*;

fn layout(labels: &[u32]) -> Vec<u32> {
    let mut words = vec![
        kAudioChannelLayoutTag_UseChannelDescriptions,
        0,
        labels.len() as u32,
    ];
    for &label in labels {
        words.extend([label, 0, 0, 0, 0]);
    }
    words
}

fn strict(n: u16, words: &[u32]) -> Option<Map> {
    let map = Map::playback(n, Some(words), Purpose::System);
    assert_eq!(map, Map::playback(n, Some(words), Purpose::Player));
    map
}

// Give each sample a unique, nonzero value. Missing slots must stay
// silent without consuming samples from the following physical frame.
fn check(map: Map, expected: &[usize]) {
    assert_eq!(expected.len(), map.width);
    assert_eq!(&map.lanes().map(usize::from)[..map.width], expected);
    let data: Vec<_> = (1..=3 * map.stride).map(|v| v as f32).collect();
    for frame in 0..3 {
        for (slot, &value) in expected.iter().enumerate() {
            let sample = map.sample(&data, frame * map.width + slot);
            assert_eq!(
                sample,
                if value == 0 {
                    0.
                } else {
                    (frame * map.stride + value) as f32
                }
            );
        }
    }
}

#[test]
fn all_supported_apple_51_orders_and_aliases() {
    for (tag, samples) in [
        (kAudioChannelLayoutTag_MPEG_5_1_A, [1, 2, 3, 4, 5, 6, 0, 0]),
        (kAudioChannelLayoutTag_MPEG_5_1_B, [1, 2, 5, 6, 3, 4, 0, 0]),
        (kAudioChannelLayoutTag_MPEG_5_1_C, [1, 3, 2, 6, 4, 5, 0, 0]),
        (kAudioChannelLayoutTag_MPEG_5_1_D, [2, 3, 1, 6, 4, 5, 0, 0]),
        (kAudioChannelLayoutTag_MPEG_5_1_E, [1, 2, 5, 6, 3, 4, 0, 0]),
        (kAudioChannelLayoutTag_AAC_5_1, [2, 3, 1, 6, 4, 5, 0, 0]),
        (
            kAudioChannelLayoutTag_AudioUnit_5_1,
            [1, 2, 3, 4, 5, 6, 0, 0],
        ),
        (kAudioChannelLayoutTag_Logic_5_1_D, [2, 3, 1, 6, 4, 5, 0, 0]),
        (kAudioChannelLayoutTag_ITU_3_2_1, [1, 2, 3, 4, 5, 6, 0, 0]),
        (kAudioChannelLayoutTag_Ogg_5_1, [1, 3, 2, 6, 4, 5, 0, 0]),
        (kAudioChannelLayoutTag_WAVE_5_1_B, [1, 2, 3, 4, 5, 6, 0, 0]),
    ] {
        check(strict(6, &[tag, 0, 0]).unwrap(), &samples);
    }
}

#[test]
fn device_headphone_monitor_keeps_dialogue_lfe_and_either_surround_pair() {
    let mut shared = super::super::Shared::new(Default::default());
    assert_eq!(Purpose::monitor(&shared, false).unwrap(), Purpose::Legacy);
    shared.mix.lock().unwrap().headphones = Some(Default::default());
    let purpose = Purpose::monitor(&shared, false).unwrap();
    assert_eq!(purpose, Purpose::Headphones);
    // The device page cannot grant access to a duplex loopback input.
    assert_eq!(Purpose::monitor(&shared, true).unwrap(), purpose);
    for (labels, destinations) in [
        (&[SR, L, R, SL, C, LFE][..], &[7, 0, 1, 6, 2, 3][..]),
        (&[C, L, R, LFE, BL, BR], &[2, 0, 1, 3, 4, 5]),
        (&[L, C, R], &[0, 2, 1]),
        (&[LFE, R, L, C], &[3, 1, 0, 2]),
        (&[L, R, C, LFE, SL, SR, BL, BR], &[0, 1, 2, 3, 6, 7, 4, 5]),
    ] {
        let map = Map::playback(labels.len() as u16, Some(&layout(labels)), purpose).unwrap();
        assert_eq!(map.width, 8);
        for (physical, &slot) in destinations.iter().enumerate() {
            let mut impulse = vec![0.; labels.len() * 3];
            impulse[labels.len() + physical] = 0.5;
            for i in 0..3 * map.width {
                let expected = if i == map.width + slot { 0.5 } else { 0. };
                assert_eq!(map.sample(&impulse, i), expected, "{labels:?}, {physical}");
            }
        }
    }
    check(Map::playback(6, None, purpose).unwrap(), &[1, 2]);
    shared.meters = Some(Default::default());
    assert_eq!(Purpose::monitor(&shared, true).unwrap(), Purpose::System);
    assert_eq!(Purpose::monitor(&shared, false).unwrap(), Purpose::Player);
}

#[test]
fn named_speakers_are_padded_without_relabeling_the_input_count() {
    for (tag, samples) in [
        (kAudioChannelLayoutTag_DVD_4, [1, 2, 0, 3, 0, 0, 0, 0]),
        (kAudioChannelLayoutTag_MPEG_3_0_B, [2, 3, 1, 0, 0, 0, 0, 0]),
        (
            kAudioChannelLayoutTag_Quadraphonic,
            [1, 2, 0, 0, 3, 4, 0, 0],
        ),
        (kAudioChannelLayoutTag_DTS_3_1, [2, 3, 1, 4, 0, 0, 0, 0]),
        (kAudioChannelLayoutTag_DVD_6, [1, 2, 0, 3, 4, 5, 0, 0]),
        (kAudioChannelLayoutTag_MPEG_5_0_D, [2, 3, 1, 0, 4, 5, 0, 0]),
        (
            kAudioChannelLayoutTag_AudioUnit_7_0,
            [1, 2, 5, 0, 6, 7, 3, 4],
        ),
        (kAudioChannelLayoutTag_WAVE_7_1, [1, 2, 3, 4, 5, 6, 7, 8]),
        (kAudioChannelLayoutTag_MPEG_7_1_C, [1, 2, 3, 4, 7, 8, 5, 6]),
        (kAudioChannelLayoutTag_MPEG_7_1_D, [1, 2, 7, 8, 3, 4, 5, 6]),
        (kAudioChannelLayoutTag_AAC_7_1_B, [2, 3, 1, 8, 6, 7, 4, 5]),
        (kAudioChannelLayoutTag_Logic_7_1_B, [1, 2, 7, 8, 5, 6, 3, 4]),
        (kAudioChannelLayoutTag_Ogg_7_1, [1, 3, 2, 8, 6, 7, 4, 5]),
        (kAudioChannelLayoutTag_EAC3_7_1_A, [1, 3, 2, 6, 7, 8, 4, 5]),
        (kAudioChannelLayoutTag_EAC3_7_1_C, [1, 3, 2, 6, 4, 5, 7, 8]),
    ] {
        let n = tag as u16;
        let map = strict(n, &[tag, 0, 0]).unwrap();
        assert_eq!(map.channels(), n as u8);
        check(map, &samples);
        assert_eq!(strict(n, &[tag, 0, 0, 0, 0, 0, 0, 0]), Some(map));
    }
}

#[test]
fn side_back_and_explicit_surround_labels_follow_the_assigned_order() {
    for (labels, expected) in [
        (
            &[C, L, R, LS, RS, BL, BR, LFE][..],
            [2, 3, 1, 8, 6, 7, 4, 5],
        ),
        (&[SR, L, R, SL, C, LFE], [2, 3, 5, 6, 0, 0, 4, 1]),
        (&[BR, R, BL, L], [4, 2, 0, 0, 3, 1, 0, 0]),
        (&[R, LFE, L], [3, 1, 0, 2, 0, 0, 0, 0]),
        (&[L, R, C, LFE, 55, 56, 63, 64], [1, 2, 3, 4, 7, 8, 5, 6]),
        (&[L, R, LS, RS, SL, SR], [1, 2, 0, 0, 3, 4, 5, 6]),
    ] {
        check(
            strict(labels.len() as u16, &layout(labels)).unwrap(),
            &expected,
        );
    }
}

#[test]
fn bitmaps_only_admit_complete_supported_positions() {
    for bitmap in 0..=0x7ff_u32 {
        let n = bitmap.count_ones() as u16;
        let supported = bitmap & !0x63f == 0
            && bitmap & 3 == 3
            && matches!(bitmap & 0x30, 0 | 0x30)
            && matches!(bitmap & 0x600, 0 | 0x600);
        let map = strict(n, &[kAudioChannelLayoutTag_UseChannelBitmap, bitmap, 0]);
        assert_eq!(map.is_some(), supported, "{bitmap:#x}");
        if let Some(map) = map {
            let mut index = 0;
            let expected = [1, 2, 4, 8, 16, 32, 512, 1024].map(|bit| {
                if bitmap & bit == 0 {
                    0
                } else {
                    index += 1;
                    index
                }
            });
            check(map, &expected[..map.width]);
        }
    }
}

#[test]
fn height_pcm_requires_the_complete_tag_bitmap_or_explicit_speaker_assignment() {
    for (tag, lanes) in [
        (
            kAudioChannelLayoutTag_Atmos_7_1_4,
            [1, 2, 3, 4, 7, 8, 5, 6, 9, 10, 11, 12],
        ),
        (
            kAudioChannelLayoutTag_Logic_Atmos_7_1_4_B,
            [1, 2, 7, 8, 3, 4, 5, 6, 9, 10, 11, 12],
        ),
    ] {
        let map = strict(12, &[tag, 0, 0]).unwrap();
        check(map, &lanes);
        assert_eq!(map.present(), [true; 12]);
        assert_eq!(map.channels(), 12);
    }
    for bitmap in [0x2d63f, 0x0500_563f] {
        check(
            strict(12, &[kAudioChannelLayoutTag_UseChannelBitmap, bitmap, 0]).unwrap(),
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
        );
    }
    let mut labels = [kAudioChannelLabel_Unused; 16];
    labels[..8].copy_from_slice(&[L, R, C, LFE, LS, RS, BL, BR]);
    labels[12..].copy_from_slice(&[
        kAudioChannelLabel_LeftTopRear,
        kAudioChannelLabel_RightTopRear,
        kAudioChannelLabel_LeftTopFront,
        kAudioChannelLabel_RightTopFront,
    ]);
    let map = Map::loopback(&layout(&labels), Some(&[1, 2])).unwrap();
    check(map, &[1, 2, 3, 4, 7, 8, 5, 6, 15, 16, 13, 14]);
    for invalid in [
        kAudioChannelLabel_Unused,
        kAudioChannelLabel_RightTopMiddle,
        kAudioChannelLabel_LeftTopFront,
    ] {
        labels[15] = invalid;
        assert!(Map::loopback(&layout(&labels), None).is_none());
    }
}

#[test]
fn unsupported_multichannel_layouts_do_not_drop_or_invent_speakers() {
    for n in [0, 1, 3, 4, 5, 6, 7, 8, 9, 12, 16, u16::MAX] {
        assert!(strict(n, &[]).is_none());
        assert!(
            strict(
                n,
                &[kAudioChannelLayoutTag_DiscreteInOrder | u32::from(n), 0, 0]
            )
            .is_none()
        );
        assert!(strict(n, &[kAudioChannelLayoutTag_Unknown | u32::from(n), 0, 0]).is_none());
    }
    for tag in [
        kAudioChannelLayoutTag_Atmos_5_1_2,
        kAudioChannelLayoutTag_MPEG_7_1_A,
        kAudioChannelLayoutTag_MPEG_7_1_B,
        kAudioChannelLayoutTag_AAC_7_1_C,
        kAudioChannelLayoutTag_MPEG_6_1_A,
        kAudioChannelLayoutTag_ITU_2_1,
        kAudioChannelLayoutTag_Ambisonic_B_Format,
        kAudioChannelLayoutTag_Hexagonal,
    ] {
        assert!(strict(tag as u16, &[tag, 0, 0]).is_none());
    }
    for labels in [
        &[L, R, C, C][..],
        &[L, R, 100],
        &[L, R, 0],
        &[L, R, SL, BR],
        &[L, R, LS],
        &[C, L, LFE],
        &[L, R, BL, BR, 63, 64],
        &[L, R, LS, RS, BL, BR, SL, SR],
        &[L, R, C, LFE, 7, 8, LS, RS],
    ] {
        assert!(strict(labels.len() as u16, &layout(labels)).is_none());
    }
}

#[test]
fn malformed_records_do_not_fall_through_to_wave() {
    let tag = kAudioChannelLayoutTag_MPEG_5_1_A;
    let bitmap = kAudioChannelLayoutTag_UseChannelBitmap;
    for words in [
        &[tag][..],
        &[tag, 0],
        &[tag, 0, 1],
        &[tag, 1, 0],
        &[tag, 0, 0, 0],
        &[tag, 0, 0, 0, 0, 0, 0, 1],
        &[kAudioChannelLayoutTag_WAVE_7_1, 0, 0],
        &[bitmap, 0x3f, 1],
        &[bitmap, 0x63f, 0],
        &[bitmap, 0x8000_001f, 0],
        &[0, 0, u32::MAX],
        &[0, 0, 0],
    ] {
        assert!(strict(6, words).is_none());
    }
    let mut words = layout(&[L, R, C, LFE, LS, RS]);
    for n in 0..words.len() {
        assert!(strict(6, &words[..n]).is_none());
    }
    words[1] = 1;
    assert!(strict(6, &words).is_none());
    words[1] = 0;
    words.push(0);
    assert!(strict(6, &words).is_none());
}

#[test]
fn stereo_legacy_and_explicit_loopback_are_independent() {
    for words in [vec![], vec![0, 0, 0], layout(&[0, 0]), layout(&[L, R])] {
        check(strict(2, &words).unwrap(), &[1, 2]);
    }
    let reversed = strict(2, &layout(&[R, L])).unwrap();
    assert!(reversed.reversed());
    check(reversed, &[2, 1]);
    for n in 2..=8 {
        assert!(Map::playback(n, None, Purpose::System).is_none());
        assert!(Map::playback(n, None, Purpose::Player).is_none());
        check(Map::playback(n, None, Purpose::Legacy).unwrap(), &[1, 2]);
        check(
            Map::playback(n, Some(&[]), Purpose::Legacy).unwrap(),
            &[1, 2],
        );
    }
    check(
        Map::playback(6, Some(&layout(&[SR, L, R, SL, C, LFE])), Purpose::Legacy).unwrap(),
        &[2, 3, 4, 1],
    );
    let map = Map::loopback(&[], None).unwrap();
    assert_eq!((map.stride, map.channels()), (16, 8));
    check(map, &[1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn loopback_follows_the_actual_lanes_for_stereo_surround_and_reordered_71() {
    for (slots, expected) in [
        (&[(13, L), (11, R)][..], [14, 12, 0, 0, 0, 0, 0, 0]),
        (
            &[(0, C), (3, L), (8, R), (12, SR), (13, SL), (15, LFE)],
            [4, 9, 1, 16, 0, 0, 14, 13],
        ),
        (
            &[
                (0, L),
                (1, R),
                (2, C),
                (3, LFE),
                (4, LS),
                (5, RS),
                (6, BL),
                (7, BR),
            ],
            [1, 2, 3, 4, 7, 8, 5, 6],
        ),
    ] {
        let mut labels = [kAudioChannelLabel_Unused; 16];
        for &(index, label) in slots {
            labels[index] = label;
        }
        let assigned = Map::loopback(&layout(&labels), None).unwrap();
        assert!(!assigned.manual_order);
        assert_eq!(assigned.stride, 16);
        assert_eq!(usize::from(assigned.channels()), slots.len());
        check(assigned, &expected);
    }
}

#[test]
fn playback_stereo_and_surround_must_share_the_same_front_pair() {
    for purpose in [Purpose::System, Purpose::Player] {
        for (labels, pair) in [
            (&[L, R][..], [1, 2]),
            (&[R, L], [2, 1]),
            (&[C, L, R, LS, RS, LFE], [2, 3]),
            (&[SR, BL, C, R, SL, L, BR, LFE], [6, 4]),
        ] {
            let n = labels.len() as u16;
            let mut prefs = Preferences {
                layout: layout(labels),
                stereo: None,
            };
            let map = prefs.playback(n, purpose).unwrap();
            prefs.stereo = Some(pair.to_vec());
            assert_eq!(prefs.playback(n, purpose), Some(map));
            for invalid in [
                vec![],
                vec![0, 1],
                vec![1],
                vec![1, 2, 3],
                vec![pair[1], pair[0]],
                vec![pair[0], pair[0]],
                vec![u32::from(n), u32::from(n) + 1],
            ] {
                prefs.stereo = Some(invalid);
                assert!(prefs.playback(n, purpose).is_none());
            }
            if n > 2 {
                prefs.stereo = Some(vec![1, 2]);
                assert!(prefs.playback(n, purpose).is_none());
            }
        }
        let prefs = Preferences {
            layout: vec![],
            stereo: None,
        };
        check(prefs.playback(2, purpose).unwrap(), &[1, 2]);
        assert!(prefs.playback(8, purpose).is_none());
    }
}

fn factory_layout() -> Vec<u32> {
    let stock: [u32; 16] = std::array::from_fn(|i| L + i as u32);
    layout(&stock)
}

#[test]
fn factory_blackhole_follows_stereo_51_and_71_without_changing_maps() {
    let map = Map::loopback(&factory_layout(), Some(&[1, 2])).unwrap();
    assert_eq!(map.lanes(), [1, 2, 3, 4, 5, 6, 10, 11, 0, 0, 0, 0]);
    assert_eq!(
        (map.stride, map.channels(), map.manual_order),
        (16, 8, false)
    );
    let expected = [
        [1., 2., 0., 0., 0., 0., 0., 0.],
        [1., 2., 3., 4., 5., 6., 0., 0.],
        [1., 2., 3., 4., 0., 0., 7., 8.],
        [1., 2., 3., 4., 5., 6., 7., 8.],
        [1., 2., 0., 0., 0., 0., 0., 0.],
    ];
    let mut data = [0.; 5 * 16];
    for (frame, values) in data.chunks_exact_mut(16).zip(expected) {
        frame[..6].copy_from_slice(&values[..6]);
        frame[9..11].copy_from_slice(&values[6..]);
    }
    assert!(map.accepts_block(&data));
    for (i, &sample) in expected.as_flattened().iter().enumerate() {
        assert_eq!(map.sample(&data, i), sample);
    }
}

#[test]
fn factory_blackhole_rejects_a_whole_block_with_any_unmapped_signal() {
    let map = Map::loopback(&factory_layout(), Some(&[1, 2])).unwrap();
    let mut data = [0.; 3 * 16];
    data[0] = 0.5;
    assert!(!map.accepts_block(&data[..47]));
    for lane in [6, 7, 8, 11, 12, 13, 14, 15] {
        for sample in [0.1, -0.1, f32::MIN_POSITIVE, f32::NAN, f32::INFINITY] {
            data[32 + lane] = sample;
            assert!(!map.accepts_block(&data), "lane {}", lane + 1);
        }
        data[32 + lane] = -0.;
        assert!(map.accepts_block(&data));
    }
}

#[test]
fn factory_blackhole_requires_the_exact_signature_and_respects_custom_assignments() {
    let stock = factory_layout();
    for pair in [None, Some(&[2, 1][..]), Some(&[1, 3]), Some(&[1])] {
        assert!(Map::loopback(&stock, pair).is_none());
    }
    for i in 0..stock.len() {
        let mut changed = stock.clone();
        changed[i] ^= 1;
        assert!(Map::loopback(&changed, Some(&[1, 2])).is_none(), "word {i}");
    }
    let mut assigned = [kAudioChannelLabel_Unused; 16];
    assigned[..8].copy_from_slice(&[L, R, C, LFE, LS, RS, BL, BR]);
    let map = Map::loopback(&layout(&assigned), Some(&[1, 2])).unwrap();
    assert!(!map.manual_order);
    assert!(map.accepts_block(&[1.; 16]));
    check(map, &[1, 2, 3, 4, 7, 8, 5, 6]);
}

#[test]
fn loopback_stereo_and_surround_must_share_the_same_front_pair() {
    let mut labels = [kAudioChannelLabel_Unused; 16];
    labels[15] = L;
    labels[12] = R;
    labels[2] = C;
    let named = layout(&labels);
    for (words, pair) in [(&[][..], [1, 2]), (&named[..], [16, 13])] {
        let map = Map::loopback(words, None).unwrap();
        assert_eq!(Map::loopback(words, Some(&pair)), Some(map));
        for other in [
            &[][..],
            &[0, 0],
            &[1],
            &[1, 2, 3],
            &[pair[1], pair[0]],
            &[pair[0], pair[0]],
            &[5, 6],
        ] {
            assert!(Map::loopback(words, Some(other)).is_none());
        }
    }
}

#[test]
fn only_unassigned_loopbacks_offer_the_documented_manual_order() {
    let numbered: [_; 16] = std::array::from_fn(|i| kAudioChannelLabel_Discrete_0 + i as u32);
    for words in [
        vec![],
        vec![0; 3],
        vec![0; 8],
        vec![kAudioChannelLayoutTag_DiscreteInOrder | 16, 0, 0],
        vec![kAudioChannelLayoutTag_Unknown | 16, 0, 0],
        layout(&[kAudioChannelLabel_Unknown; 16]),
        layout(&[kAudioChannelLabel_Discrete; 16]),
        layout(&numbered),
    ] {
        let map = Map::loopback(&words, None).unwrap();
        assert!(map.manual_order);
        check(map, &[1, 2, 3, 4, 5, 6, 7, 8]);
    }
    let mut reversed = numbered;
    reversed.swap(0, 1);
    for words in [
        vec![kAudioChannelLayoutTag_DiscreteInOrder | 8, 0, 0],
        vec![kAudioChannelLayoutTag_Unknown | 16, 1, 0],
        vec![kAudioChannelLayoutTag_UseChannelBitmap, 0x63f, 0],
        vec![kAudioChannelLayoutTag_MPEG_7_1_C, 0, 0],
        vec![0, 0, 16],
        layout(&[0; 15]),
        layout(&reversed),
        layout(&[L; 16]),
    ] {
        assert!(Map::loopback(&words, None).is_none());
    }
    for labels in [
        &[C, R][..],
        &[L, R, C, C],
        &[L, R, SL],
        &[L, R, kAudioChannelLabel_UseCoordinates],
        &[L, R, C, LFE, BL, BR, SL, SR, C],
    ] {
        let mut entries = [0; 16];
        entries[..labels.len()].copy_from_slice(labels);
        assert!(Map::loopback(&layout(&entries), None).is_none());
    }
}
