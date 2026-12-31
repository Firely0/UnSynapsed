use super::*;

#[test]
fn preset_registers_cover_each_boundary_and_all_asymmetric_pairs() {
    assert_eq!(symmetric(1, None), [52, 48, 3, 8, 10, 5, 15, 15]);
    assert_eq!(symmetric(6, None), [27, 48, 19, 8, 19, 5, 15, 8]);
    assert_eq!(symmetric(7, None), [22, 56, 23, 8, 23, 0, 14, 8]);
    assert_eq!(symmetric(10, None), [7, 56, 32, 8, 32, 0, 14, 8]);
    assert_eq!(down(1, None), [47, 48, 3, 136, 10, 5, 15, 15]);
    assert_eq!(down(9, None), [15, 56, 27, 136, 27, 0, 14, 8]);
    assert_eq!(up(10, None), [10, 56, 30, 30, 8]);
    for lift in 1..=10 {
        for land in 0..=10 {
            for ab in [None, Some([1, 1]), Some([52, 3]), Some([255, 228])] {
                let v = Profile::new(lift, (land != 0).then_some(land), ab);
                assert_eq!(v.is_ok(), land < lift);
                if let Ok(v) = v {
                    assert!(v.valid(), "{v:?}");
                    assert_eq!(
                        v.mode(),
                        3 + u8::from(land != 0) + 2 * u8::from(ab.is_some())
                    );
                }
            }
        }
    }
}

#[test]
fn measured_curves_round_once_and_verify_both_halves_share_one_sample() {
    assert_eq!(symmetric(2, Some([47, 3])), [43, 48, 6, 8, 10, 0, 14, 13]);
    assert_eq!(symmetric(10, Some([47, 3])), [10, 56, 30, 8, 30, 5, 15, 8]);
    assert_eq!(down(2, Some([47, 3])), [43, 48, 6, 8, 10, 15, 14, 13]);
    assert_eq!(up(7, Some([47, 3])), [23, 56, 21, 21, 8]);
    for a in 1..=255 {
        for n in 1..=10 {
            let x = f64::from(a) - f64::from(n - 1) * ((f64::from(a) - 8.0) / 10.0);
            assert_eq!(
                measured(n, [a, 3]).0,
                if n == 10 { x.min(10.0) as u8 } else { x as u8 }
            );
        }
    }
    for bad in [[0, 0], [0, 2], [10, 0], [1, 229], [255, 255]] {
        assert!(Profile::new(10, None, Some(bad)).is_err());
    }
    let foreign = Profile {
        sampled: true,
        curves: Curves::Separate {
            landing: down(3, Some([47, 3])),
            lift: up(7, Some([53, 3])),
        },
    };
    assert!(!foreign.valid());
    assert!(
        !Profile {
            sampled: true,
            curves: Curves::Symmetric(symmetric(7, None))
        }
        .valid()
    );
    assert!(
        !Profile {
            sampled: false,
            curves: Curves::Symmetric([255; 8])
        }
        .valid()
    );
}
