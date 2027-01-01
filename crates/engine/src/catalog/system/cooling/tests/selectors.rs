//! Controllers can latch a group, apply each SET independently, or mirror it.
//! Exercise those cases with the same transport and power fixture.
use super::*;

#[test]
fn a_shared_speed_still_receives_the_complete_pair() -> Result<()> {
    for manual in [false, true] {
        for lag in [false, true] {
            let (mut link, ec) = mock();
            {
                let mut state = ec.borrow_mut();
                state.mode.fill([0, u8::from(manual)]);
                state.speeds.fill(38);
                state.shared_speed = true;
                state.slow_speed = lag;
            }
            let old = read_with(&mut link, ac)?;
            let mut next = old;
            next.set_rpm(42);
            change_with(&mut link, ac, old, next)?;
            assert_eq!(read_with(&mut link, ac)?, next);
            let first_speed = if manual { 0 } else { 2 };
            assert_eq!(
                ec.borrow().writes[first_speed..],
                [vec![1, 1, 42], vec![1, 2, 42]]
            );
        }
    }
    Ok(())
}

#[test]
fn a_matching_unsubmitted_speed_cannot_complete_a_pending_pair() -> Result<()> {
    let (mut link, ec) = mock();
    {
        let mut state = ec.borrow_mut();
        state.mode.fill([0, 1]);
        state.speeds.fill(38);
        state.paired = true;
        state.after_pending_selector = Some(|ec| ec.speeds[1] = 42);
    }
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert!(change_with(&mut link, ac, old, next).is_err());
    let state = ec.borrow();
    assert_eq!(state.speeds, [38, 42]);
    assert_eq!(state.writes, [vec![1, 1, 42]]);
    Ok(())
}

#[test]
fn a_lost_shared_speed_reply_cannot_authorize_overwriting_a_peer() -> Result<()> {
    for stale in [false, true] {
        let (mut link, ec) = mock();
        {
            let mut state = ec.borrow_mut();
            state.mode.fill([0, 1]);
            state.speeds.fill(38);
            state.shared_speed = true;
            state.lost_ack = 1;
            state.on_lost_ack = Some(if stale {
                |ec| {
                    ec.speeds[1] = 33;
                    ec.delayed[1] = Some(38);
                }
            } else {
                |ec| ec.speeds[1] = 33
            });
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(42);
        let error = change_with(&mut link, ac, old, next).unwrap_err();
        assert!(error.to_string().contains("Could not confirm restoration"));
        let state = ec.borrow();
        assert_eq!(state.speeds, [42, 33]);
        assert_eq!(state.writes, [vec![1, 1, 42]]);
    }
    Ok(())
}

#[test]
fn both_fans_must_still_be_ready_before_the_first_selector() -> Result<()> {
    for paired in [false, true] {
        let (mut link, ec) = mock();
        ec.borrow_mut().paired = paired;
        ec.borrow_mut().shared_mode = !paired;
        let old = read_with(&mut link, ac)?;
        let mut manual = old;
        manual.set_rpm(42);
        let (manual, _) = change_with(&mut link, ac, old, manual)?;

        // The last limits read completes the snapshot after both targets.
        ec.borrow_mut().after_target_readback = Some(if paired {
            |ec| ec.mode[1] = [5, 0]
        } else {
            |ec| ec.speeds[1] = 33
        });
        let mut next = manual;
        next.set_rpm(if paired { 46 } else { 0 });
        assert!(change_with(&mut link, ac, manual, next).is_err());
        let state = ec.borrow();
        assert_eq!(state.writes.len(), 4);
        assert_eq!(state.mode[0], [0, 1]);
        assert_eq!(state.mode[1], if paired { [5, 0] } else { [0, 1] });
        assert_eq!(state.speeds, if paired { [42, 42] } else { [42, 33] });
    }
    Ok(())
}

#[test]
fn a_pending_pair_cannot_latch_over_a_new_target_on_the_first_fan() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().mode.fill([0, 1]);
    ec.borrow_mut().paired = true;
    ec.borrow_mut().after_pending_selector = Some(|ec| ec.speeds[0] = 33);
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert!(change_with(&mut link, ac, old, next).is_err());
    let state = ec.borrow();
    assert_eq!(state.speeds, [33, 39]);
    assert_eq!(state.writes, [vec![1, 1, 42]]);
    Ok(())
}

#[test]
fn both_presets_must_still_match_before_latching_the_second_selector() -> Result<()> {
    for external in [0, 1] {
        let (mut link, ec) = mock();
        {
            let mut state = ec.borrow_mut();
            state.paired = true;
            state.after_second_mode_read = Some(if external == 0 {
                |ec| ec.mode[0] = [5, 0]
            } else {
                |ec| ec.mode[1] = [5, 0]
            });
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(42);
        let changed = change_with(&mut link, ac, old, next);
        let state = ec.borrow();
        assert!(
            changed.is_err(),
            "selector {external} overwritten by {:?}",
            state.writes
        );
        assert_eq!(state.mode[external], [5, 0]);
        assert_eq!(state.mode[1 - external], [0, 0]);
        assert_eq!(state.writes, [vec![1, 1, 0, 1]]);
    }
    Ok(())
}

#[test]
fn a_pending_mode_switch_cannot_adopt_an_external_manual_peer() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().paired = true;
    ec.borrow_mut().after_pending_selector = Some(|ec| {
        ec.mode[1] = [0, 1];
        ec.speeds[1] = 33;
    });
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert!(change_with(&mut link, ac, old, next).is_err());
    let state = ec.borrow();
    assert_eq!(state.mode, [[0, 0], [0, 1]]);
    assert_eq!(state.speeds, [38, 33]);
    assert_eq!(state.writes, [vec![1, 1, 0, 1]]);
    Ok(())
}

#[test]
fn a_preset_rollback_cannot_overwrite_another_fan_through_a_mirrored_selector() -> Result<()> {
    for (fixed, code) in [(false, 2), (true, 0), (true, 2)] {
        for lost in [1, 2] {
            for external in [0, 1] {
                let (mut link, ec) = mock();
                {
                    let mut state = ec.borrow_mut();
                    state.mode.fill([0, u8::from(fixed)]);
                    state.shared_mode = true;
                    state.lost_ack = lost;
                    state.on_lost_ack = Some(if external == 0 {
                        |ec| ec.mode[0] = [5, 0]
                    } else {
                        |ec| ec.mode[1] = [5, 0]
                    });
                }
                let old = read_with(&mut link, ac)?;
                let mut next = old;
                next.select(code);
                next.set_rpm(0);
                let error = change_with(&mut link, ac, old, next).unwrap_err();
                assert!(error.to_string().contains("Could not confirm restoration"));
                let state = ec.borrow();
                assert_eq!(state.writes.len(), lost);
                assert_eq!(state.mode[external], [5, 0]);
                assert_eq!(state.mode[1 - external], [code, 0]);
            }
        }
    }
    Ok(())
}

#[test]
fn a_late_mirrored_switch_cannot_authorize_individual_recovery() -> Result<()> {
    for fixed in [false, true] {
        let (mut link, ec) = mock();
        {
            let mut state = ec.borrow_mut();
            state.mode.fill([0, u8::from(fixed)]);
            // The second selector reports its old mode once before switching.
            state.after_second_mode_read = Some(|ec| {
                ec.mode[1] = ec.mode[0];
                ec.shared_mode = true;
            });
            state.lost_ack = 2;
            state.on_lost_ack = Some(|ec| ec.mode[1] = [5, 0]);
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.select(2);
        assert!(change_with(&mut link, ac, old, next).is_err());
        let state = ec.borrow();
        assert_eq!(state.mode, [[2, 0], [5, 0]]);
        assert_eq!(state.writes, [vec![1, 1, 2, 0], vec![1, 2, 2, 0]]);
    }
    Ok(())
}

#[test]
fn a_second_selector_change_blocks_the_remaining_preset_write() -> Result<()> {
    for mode in [false, true] {
        let (mut link, ec) = mock();
        ec.borrow_mut().mode.fill([0, 1]);
        ec.borrow_mut().after_second_mode_read = Some(if mode {
            |ec| ec.mode[1] = [5, 0]
        } else {
            |ec| ec.speeds[1] = 33
        });
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.select(2);
        assert!(change_with(&mut link, ac, old, next).is_err());
        let state = ec.borrow();
        assert_eq!(state.mode[1], if mode { [5, 0] } else { [0, 1] });
        assert_eq!(state.speeds[1], if mode { 39 } else { 33 });
        assert_eq!(state.writes, [vec![1, 1, 2, 0]]);
    }
    Ok(())
}

#[test]
fn an_intermediate_auto_preset_cannot_reset_a_peer_already_back_in_manual() -> Result<()> {
    for (mirrored, lost) in [(true, 1), (true, 2), (false, 1), (false, 2)] {
        let (mut link, ec) = mock();
        {
            let mut state = ec.borrow_mut();
            state.mode.fill([0, 1]);
            state.shared_mode = mirrored;
            state.lost_ack = lost;
            // Another controller restored the GPU's exact original setting.
            state.on_lost_ack = Some(|ec| ec.mode[1] = [0, 1]);
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.select(2);
        let error = change_with(&mut link, ac, old, next).unwrap_err();
        let state = ec.borrow();
        assert_eq!(state.speeds, [38, 39]);
        if !mirrored && lost == 2 {
            // We observed the CPU change alone before the second SET.
            assert_eq!(state.mode, [[0, 1]; 2]);
            assert_eq!(&state.writes[lost..], [vec![1, 1, 0, 0], vec![1, 1, 0, 1]]);
        } else {
            assert!(error.to_string().contains("Could not confirm restoration"));
            assert_eq!(state.mode, [[2, 0], [0, 1]]);
            assert_eq!(state.writes.len(), lost);
        }
    }
    Ok(())
}

#[test]
fn a_lost_automatic_selector_cannot_claim_a_matching_unsent_peer() -> Result<()> {
    for fixed in [false, true] {
        let (mut link, ec) = mock();
        ec.borrow_mut().mode.fill([0, u8::from(fixed)]);
        ec.borrow_mut().lost_ack = 1;
        ec.borrow_mut().shared_mode = true;
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.select(2);
        let error = change_with(&mut link, ac, old, next).unwrap_err();
        assert!(error.to_string().contains("Could not confirm restoration"));
        let state = ec.borrow();
        assert_eq!(state.writes, [vec![1, 1, 2, 0]]);
        assert_eq!(state.mode, [[2, 0]; 2]);
    }
    Ok(())
}

#[test]
fn an_independent_restore_checks_manual_limits_and_power_after_switching_back() -> Result<()> {
    fn reset(ec: &mut Fans) {
        ec.mode[0] = [5, 0];
        ec.speeds[1] = 34;
    }
    let cases: [(Drift, bool, Option<Vec<u8>>); 4] = [
        (|ec| ec.mode[0] = [5, 0], true, None),
        (reset, true, Some(vec![1, 2, 39])),
        (
            |ec| {
                reset(ec);
                // The GPU still reports 2900–5100 in Auto. Manual changes it.
                ec.limits_after_mode = Some([21, 29, 35]);
            },
            false,
            Some(vec![1, 2, 0, 0]),
        ),
        (
            |ec| {
                reset(ec);
                ec.adapter_after_mode = Some([7, 17]);
            },
            false,
            Some(vec![1, 2, 0, 0]),
        ),
    ];
    for (drift, manual, expected) in cases {
        let (mut link, ec) = mock();
        link.pid = 0x02e0;
        ec.borrow_mut().mode.fill([0, 1]);
        ec.borrow_mut().lost_ack = 2;
        ec.borrow_mut().on_lost_ack = Some(drift);
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(0);
        assert!(change_with(&mut link, ac, old, next).is_err());
        let state = ec.borrow();
        assert_eq!(state.mode, [[5, 0], [0, u8::from(manual)]]);
        assert_eq!(state.speeds[1], if manual { 39 } else { 34 });
        assert_eq!(state.writes[2], [1, 2, 0, 1]);
        assert_eq!(&state.writes[3..], expected.as_slice());
    }
    Ok(())
}

#[test]
fn a_pair_restore_only_keeps_valid_retained_manual_speeds() -> Result<()> {
    let cases: [(Drift, bool); 4] = [
        (|ec| ec.limits_after_mode = Some([21, 29, 35]), false),
        (|ec| ec.adapter_after_mode = Some([7, 17]), false),
        (|ec| ec.limits_after_mode = Some([31, 37, 44]), true),
        (
            |ec| {
                // Same limits as above, but the EC supplies different defaults.
                ec.speeds = [33, 34];
                ec.limits_after_mode = Some([31, 37, 44]);
            },
            false,
        ),
    ];
    for (paired, mirrored) in [(false, false), (true, false), (false, true)] {
        for (drift, retained) in cases {
            let (mut link, ec) = mock();
            link.pid = 0x02e0;
            {
                let mut state = ec.borrow_mut();
                state.mode.fill([0, 1]);
                state.paired = paired;
                state.shared_mode = mirrored;
                state.lost_ack = 2;
                state.on_lost_ack = Some(drift);
            }
            let old = read_with(&mut link, ac)?;
            let mut next = old;
            next.set_rpm(0);
            let error = change_with(&mut link, ac, old, next).unwrap_err();
            assert!(error.to_string().contains("Could not confirm restoration"));
            let state = ec.borrow();
            assert_eq!(state.mode, [[0, u8::from(retained)]; 2]);
            assert!(state.writes.iter().all(|v| v.len() == 4));
            assert_eq!(
                state.writes.len(),
                if retained {
                    4
                } else if mirrored {
                    5
                } else {
                    6
                }
            );
        }
    }
    Ok(())
}

#[test]
fn a_lost_manual_recovery_reply_cannot_release_retained_or_newer_targets() -> Result<()> {
    let cases: [(Drift, [u8; 2]); 3] = [
        (
            |ec| {
                ec.lost_ack = 4;
                ec.on_lost_ack = Some(|ec| ec.delayed[0] = Some(33));
            },
            [38, 39],
        ),
        (
            |ec| {
                ec.lost_ack = 4;
                ec.on_lost_ack = Some(|ec| {
                    ec.delayed = [Some(33), Some(34)];
                    ec.speeds = [48, 49];
                });
            },
            [48, 49],
        ),
        (
            |ec| {
                // Both replies are lost before either manual speed is
                // sampled. Stable readings cannot identify who set them.
                ec.lost_ack = 4;
                ec.on_lost_ack = Some(|ec| ec.speeds = [48, 49]);
            },
            [48, 49],
        ),
    ];
    for shared in [false, true] {
        for (drift, expected) in cases {
            let (mut link, ec) = mock();
            link.pid = 0x02e0;
            {
                let mut state = ec.borrow_mut();
                state.mode.fill([0, 1]);
                state.shared_mode = shared;
                // Both switches take effect. A stale speed may arrive first.
                state.lost_ack = 2;
                state.on_lost_ack = Some(drift);
            }
            let old = read_with(&mut link, ac)?;
            let mut next = old;
            next.set_rpm(0);
            let error = change_with(&mut link, ac, old, next).unwrap_err();
            assert_eq!(
                error.to_string().contains("Could not confirm restoration"),
                expected != [38, 39]
            );
            let state = ec.borrow();
            assert_eq!(state.writes.len(), 4, "{:?}", state.writes);
            assert_eq!(state.mode, [[0, 1]; 2]);
            assert_eq!(state.speeds, expected);
        }
    }
    Ok(())
}

#[test]
fn an_unobserved_pair_needs_evidence_of_invalid_live_targets_before_auto() -> Result<()> {
    fn lost(ec: &mut Fans, limits: Option<[u8; 3]>, adapter: Option<[u8; 2]>) {
        ec.lost_ack = 4;
        ec.speeds = [33, 34];
        ec.limits_after_mode = limits;
        ec.adapter_after_mode = adapter;
    }
    let cases: [(Drift, bool); 5] = [
        (|ec| lost(ec, Some([21, 29, 35]), None), true),
        (|ec| lost(ec, Some([0; 3]), None), true),
        (|ec| lost(ec, None, Some([0, 14])), true),
        (|ec| lost(ec, Some([36, 43, 50]), None), false),
        (|ec| lost(ec, None, Some([7, 17])), false),
    ];
    for (drift, retain) in cases {
        let (mut link, ec) = mock();
        link.pid = 0x02e0;
        {
            let mut state = ec.borrow_mut();
            state.mode.fill([0, 1]);
            state.paired = true;
            state.lost_ack = 2;
            state.on_lost_ack = Some(drift);
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(0);
        let error = change_with(&mut link, ac, old, next).unwrap_err();
        assert!(error.to_string().contains("Could not confirm restoration"));
        let state = ec.borrow();
        assert_eq!(state.mode, [[0, u8::from(retain)]; 2], "{:?}", state.writes);
        assert_eq!(state.speeds, [33, 34]);
        assert_eq!(state.writes.len(), if retain { 4 } else { 6 });
        assert!(state.writes.iter().all(|v| v.len() == 4));
    }
    Ok(())
}

#[test]
fn a_delayed_speed_after_a_lost_final_reply_still_allows_verified_group_recovery() -> Result<()> {
    for shared in [false, true] {
        for initial in [[38, 38], [38, 39]] {
            let (mut link, ec) = mock();
            {
                let mut state = ec.borrow_mut();
                state.mode.fill([0, 1]);
                state.speeds = initial;
                state.shared_mode = shared;
                state.slow_speed = true;
                state.lost_ack = 2;
            }
            let old = read_with(&mut link, ac)?;
            let mut next = old;
            next.set_rpm(42);
            assert!(change_with(&mut link, ac, old, next).is_err());
            assert_eq!(read_with(&mut link, ac)?, old);
            let state = ec.borrow();
            assert_eq!(state.writes.len(), 4);
            assert_eq!(state.writes[2], [1, 1, initial[0]]);
            assert_eq!(state.writes[3], [1, 2, initial[1]]);
        }
    }
    Ok(())
}

#[test]
fn an_interrupted_independent_manual_restore_checks_its_live_speed() -> Result<()> {
    for changed in [false, true] {
        let (mut link, ec) = mock();
        link.pid = 0x02e0;
        {
            let mut state = ec.borrow_mut();
            state.mode.fill([0, 1]);
            state.lost_ack = 2;
            state.on_lost_ack = Some(|ec| {
                ec.mode[0] = [5, 0];
                ec.lost_ack = 3;
                ec.limits_after_mode = Some([21, 29, 35]);
            });
            if changed {
                state.speeds[1] = 34;
            }
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(0);
        assert!(change_with(&mut link, ac, old, next).is_err());
        let state = ec.borrow();
        assert_eq!(state.mode, [[5, 0], [0, u8::from(changed)]]);
        assert_eq!(state.writes.len(), if changed { 3 } else { 4 });
        assert!(state.writes.iter().all(|v| v.len() == 4));
    }
    Ok(())
}

#[test]
fn a_delayed_paired_mode_read_cannot_leave_out_of_range_manual_targets() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    ec.borrow_mut().mode.fill([0, 1]);
    ec.borrow_mut().paired = true;
    ec.borrow_mut().lost_ack = 2;
    ec.borrow_mut().on_lost_ack = Some(|ec| {
        ec.lost_ack = 4;
        ec.limits_after_mode = Some([21, 29, 35]);
    });
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(0);
    let error = change_with(&mut link, ac, old, next).unwrap_err();
    assert!(error.to_string().contains("Could not confirm restoration"));
    let state = ec.borrow();
    assert_eq!(state.mode, [[0, 0]; 2]);
    assert_eq!(state.writes.len(), 6);
    assert!(state.writes.iter().all(|v| v.len() == 4));
    Ok(())
}

#[test]
fn a_speed_pair_cannot_be_restored_after_a_selector_leaves_manual() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().mode.fill([0, 1]);
    ec.borrow_mut().paired = true;
    ec.borrow_mut().lost_ack = 2;
    ec.borrow_mut().on_lost_ack = Some(|ec| ec.mode[0] = [5, 0]);
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    let error = change_with(&mut link, ac, old, next).unwrap_err();
    assert!(error.to_string().contains("Could not confirm restoration"));
    let state = ec.borrow();
    assert_eq!(state.mode, [[5, 0], [0, 1]]);
    assert_eq!(state.writes, [vec![1, 1, 42], vec![1, 2, 42]]);
    Ok(())
}

#[test]
fn a_stale_speed_cannot_authorize_latching_a_pending_recovery_pair() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    ec.borrow_mut().mode.fill([0, 1]);
    ec.borrow_mut().paired = true;
    ec.borrow_mut().lost_ack = 2;
    ec.borrow_mut().on_lost_ack = Some(|ec| {
        ec.after_pending_selector = Some(|ec| {
            ec.speeds[0] = 33;
            ec.delayed[0] = Some(42);
        });
    });
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    let error = change_with(&mut link, ac, old, next).unwrap_err();
    assert!(error.to_string().contains("Could not confirm restoration"));
    let state = ec.borrow();
    assert_eq!(state.speeds, [33, 42]);
    assert_eq!(
        state.writes,
        [vec![1, 1, 42], vec![1, 2, 42], vec![1, 1, 38]]
    );
    Ok(())
}

#[test]
fn a_stale_second_speed_cannot_authorize_a_pending_pair() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().mode.fill([0, 1]);
    ec.borrow_mut().paired = true;
    ec.borrow_mut().after_pending_selector = Some(|ec| {
        ec.delayed[1] = Some(ec.speeds[1]);
        ec.speeds[1] = 33;
    });
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert!(change_with(&mut link, ac, old, next).is_err());
    let state = ec.borrow();
    assert_eq!(state.speeds, [38, 33]);
    assert_eq!(state.writes, [vec![1, 1, 42]]);
    Ok(())
}

#[test]
fn independent_modes_do_not_prove_independent_speed_control() -> Result<()> {
    let (mut link, ec) = mock();
    {
        let mut state = ec.borrow_mut();
        state.mode.fill([0, 1]);
        state.speeds.fill(38);
        state.shared_speed = true;
        state.lost_ack = 2;
        state.on_lost_ack = Some(|ec| {
            ec.mode[0] = [0, 1];
            ec.speeds.fill(33);
        });
    }
    let old = read_with(&mut link, ac)?;
    let mut auto = old;
    auto.set_rpm(0);
    let e = change_with(&mut link, ac, old, auto).unwrap_err();
    assert!(e.to_string().contains("Could not confirm restoration"));
    let state = ec.borrow();
    assert_eq!(state.speeds, [33, 33]);
    assert_eq!(state.mode, [[0, 1], [0, 0]]);
    assert!(state.writes.iter().all(|v| v.len() == 4));
    Ok(())
}

#[test]
fn a_mirrored_speed_cannot_restore_a_split_pair_through_one_selector() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().mode.fill([0, 1]);
    ec.borrow_mut().shared_speed = true;
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    let error = change_with(&mut link, ac, old, next).unwrap_err();
    assert!(error.to_string().contains("Could not confirm restoration"));
    assert_eq!(ec.borrow().writes, [vec![1, 1, 42]]);
    Ok(())
}

#[test]
fn charger_negotiation_invalidates_the_last_fan_read() -> Result<()> {
    for manual in [false, true] {
        let (mut link, ec) = mock();
        ec.borrow_mut().mode.fill([0, u8::from(manual)]);
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(42);
        // The initial snapshot still matches. Power is renegotiated
        // immediately before the first mode or target write.
        ec.borrow_mut().negotiating = 1;
        ec.borrow_mut().during_negotiation = Some(if manual {
            |ec| ec.speeds[0] = 33
        } else {
            |ec| ec.mode[0] = [5, 0]
        });
        assert!(apply_fans(&mut link, ac, old, next, &mut FanWrites::default()).is_err());
        assert!(ec.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn shared_speed_follows_the_complete_reported_address_list() -> Result<()> {
    let (mut link, ec) = mock();
    {
        let mut state = ec.borrow_mut();
        state.ids = vec![3, 1, 4, 2];
        state.shared_speed = true;
        state.shared_mode = true;
        state.speeds.fill(38);
    }
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert_eq!(change_with(&mut link, ac, old, next)?.0, next);
    let order = [3, 1, 4, 2];
    let expected = order
        .map(|id| vec![1, id, 0, 1])
        .into_iter()
        .chain(order.map(|id| vec![1, id, 42]))
        .collect::<Vec<_>>();
    assert_eq!(ec.borrow().writes, expected);
    Ok(())
}

#[test]
fn a_lost_switch_cannot_release_a_target_changed_between_auto_commands() -> Result<()> {
    for paired in [false, true] {
        for curve in [false, true] {
            let (mut link, ec) = mock();
            let old = read_with(&mut link, ac)?;
            {
                let mut state = ec.borrow_mut();
                state.paired = paired;
                state.lost_ack = 2;
                state.on_lost_ack = Some(|ec| {
                    // We could not read the initial speeds. The other
                    // target changes just as we start returning to Auto.
                    ec.lost_ack = 3;
                    ec.on_lost_ack = Some(|ec| ec.speeds[1] = 33);
                });
            }
            if curve {
                let mut rule =
                    session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
                assert!(rule.simulate_curve([42, 45]).is_err());
                rule.stop()?;
            } else {
                let mut next = old;
                next.set_rpm(42);
                assert!(change_with(&mut link, ac, old, next).is_err());
            }
            let state = ec.borrow();
            assert_eq!(state.speeds[1], 33);
            assert_eq!(state.mode[1], [0, 1]);
            assert_eq!(&state.writes[2..], [vec![1, 1, 0, 0]]);
        }
    }
    Ok(())
}

#[test]
fn a_refused_auto_cannot_be_applied_via_a_mirrored_selector() -> Result<()> {
    let (mut link, ec) = mock();
    let old = read_with(&mut link, ac)?;
    ec.borrow_mut().shared_mode = true;
    ec.borrow_mut().lost_ack = 2;
    ec.borrow_mut().on_lost_ack = Some(|ec| {
        ec.refuse = Some(2);
        ec.on_denial = Some(|ec| ec.refuse = None);
    });
    let mut next = old;
    next.set_rpm(42);
    let error = change_with(&mut link, ac, old, next).unwrap_err();
    assert!(error.to_string().contains("Could not confirm restoration"));
    assert_eq!(ec.borrow().writes.len(), 2);
    assert_eq!(ec.borrow().mode, [[0, 1]; 2]);
    Ok(())
}

#[test]
fn an_interrupted_curve_warns_if_manual_speeds_never_arrive() -> Result<()> {
    let (mut link, ec) = mock();
    let old = read_with(&mut link, ac)?;
    ec.borrow_mut().lost_ack = 2;
    ec.borrow_mut().on_lost_ack = Some(|ec| ec.unsupported = Some(0x81));
    let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
    let message = rule.simulate_curve([42, 45]).unwrap_err().to_string();
    assert!(
        message.contains("Auto could not be confirmed for CPU, GPU"),
        "{message}"
    );
    rule.stop()?;
    assert_eq!(ec.borrow().writes.len(), 2);
    Ok(())
}
