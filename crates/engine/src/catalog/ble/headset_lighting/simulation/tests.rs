use super::*;

const PID: u16 = 0x0530;
const PIXELS: [u8; 9] = [196, 0, 6, 120, 20, 30, 0, 100, 44];
const START: [u8; 4] = [192, 0, 1, 5];
const STOP: [u8; 4] = [192, 0, 1, 1];

#[test]
fn one_steady_color_test_requires_a_timed_verified_return_before_approval() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        let sample_rgb = vec![196, 0, 6, 48, 0, 0, 0, 0, 48];
        for condition in 0..10 {
            let io = script(PID, 0);
            let initial = [(Control::BluetoothLight, Value::Brightness(123))];
            let mut grant = None;
            let r = inspect(&io.pinned(), &initial, &mut grant, 7)?;
            assert!(io.sent().is_empty());
            let (mut player, sample) = Player::sample_on(io.pinned(), &mut grant, r)?;
            assert!(sample.showing() && !sample.ready());
            assert_eq!(sample.unit(), paired(PID));
            assert_eq!(sample.generation(), 7);
            for _ in 0..5 {
                player.frame()?;
                assert!(!player.release_due());
            }
            assert_eq!(io.sent(), [START.to_vec(), sample_rgb.clone()]);
            if condition == 9 {
                assert!(sample.claim(&mut grant).is_err());
                player.stop()?;
                continue;
            }
            player.last.when -= SAMPLE_FOR;
            player.last.wall -= SAMPLE_FOR;
            let mut bank = scenes::Bank::default();
            bank.test_headset(player);
            assert!(bank.animated() && bank.tokens().next().is_none());
            match condition {
                0 => bank.tick()?,
                1 => {
                    io.mode.set(3);
                    assert!(bank.tick().is_err());
                }
                2 => {
                    io.ignore.set(true);
                    assert!(bank.tick().is_err());
                }
                3 => {
                    io.drop_ack.set(true);
                    assert!(bank.tick().is_err());
                }
                4 => bank.relinquish(),
                5 => bank.headset_power(false, 8)?,
                6 => bank.stop(None, None, None)?,
                7 => {
                    io.connected.set(false);
                    assert!(bank.tick().is_err());
                }
                _ => {
                    grant = None;
                    bank.tick()?;
                }
            }
            bank.tick()?;
            assert!(!bank.animated() && !sample.showing());
            assert_eq!(sample.ready(), condition == 0);
            assert_eq!(sample.claim(&mut grant).is_ok(), condition == 0);
            let mut expected = vec![START.to_vec(), sample_rgb.clone()];
            if !matches!(condition, 1 | 4 | 7) {
                expected.push(STOP.to_vec());
            }
            assert_eq!(io.sent(), expected);
        }
        Ok(())
    })
}

#[test]
fn verified_editions_require_two_positions_and_keep_spectrum_and_level() -> Result<()> {
    let mut checked = 0;
    for pid in [0x309, 0x530, 0x534, 0x562, 0x57e, 0x57f] {
        assert!(
            !scenes::candidate(pid)
                && !scenes::game_candidate(pid)
                && !scenes::ambient_candidate(pid)
        );
        Scope::Device(paired(pid)).run(|| -> Result<()> {
            for edition in (0..=255).filter(|&e| edition_ok(pid, e)) {
                let io = script(pid, edition);
                let target = io.pinned();
                let visible = io.baseline();
                let mut grant = None;
                let r = inspect(
                    &target,
                    &[(Control::BluetoothLight, visible.brightness)],
                    &mut grant,
                    7,
                )?;
                assert_eq!(r.unit(), paired(pid));
                assert!(r.valid() && io.sent().is_empty());
                assert_eq!(r.claim(&mut grant)?, visible);
                assert!(grant.is_none());
                let mut p = io.begin()?;
                assert_eq!(io.sent(), [START.to_vec(), PIXELS.to_vec()]);
                p.frame()?;
                assert_eq!(io.sent().len(), 2);
                p.last.when -= INTERVAL;
                p.frame()?;
                p.stop()?;
                assert_eq!(
                    io.sent(),
                    [
                        START.to_vec(),
                        PIXELS.to_vec(),
                        PIXELS.to_vec(),
                        STOP.to_vec()
                    ]
                );
                let seen = io.seen.borrow();
                assert_eq!(*seen.last().unwrap(), [64, 0, 0]);
                for pair in seen.windows(2) {
                    if pair[0][0] == 196 {
                        assert_eq!(pair[1], [64, 0, 0]);
                    }
                    if pair[1][0] == 192 {
                        assert_eq!(pair[0], [64, 0, 0]);
                    }
                }
                assert_eq!(io.mode.get(), 1);
                assert_eq!(io.level.get(), 123);
                checked += 1;
            }
            Ok(())
        })?;
    }
    assert_eq!(checked, 17);
    Ok(())
}

#[test]
fn grants_expire_and_cannot_be_used_by_a_new_editor() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        let io = script(PID, 0);
        let target = io.pinned();
        let initial = [(Control::BluetoothLight, Value::Brightness(123))];
        let mut grant = None;
        assert!(inspect(&target, &[], &mut grant, 7).is_err());
        let first = inspect(&target, &initial, &mut grant, 7)?;
        let mut other = None;
        let second = inspect(&target, &initial, &mut other, 7)?;
        assert!(first.claim(&mut other).is_err());
        assert!(second.valid());
        let mut later = inspect(&target, &initial, &mut other, 7)?;
        assert!(!second.valid());
        later.approved.wall -= CHECK_FOR;
        assert!(!later.valid() && later.claim(&mut other).is_err());
        let mut stale = Stamp::now();
        stale.when -= CHECK_FOR;
        assert!(Player::begin(target, io.baseline(), 2, timeline(PID), stale, 7).is_err());
        assert!(review(&mut crate::catalog::Session::default(), paired(PID), 7).is_err());
        assert!(io.sent().is_empty());
        Ok(())
    })
}

#[test]
fn unknown_profiles_and_malformed_reads_cannot_start_streaming() {
    Scope::Device(paired(PID)).run(|| {
        for mode in [0, 2, 3, 4, 5, 6, 255] {
            let io = script(PID, 0);
            io.mode.set(mode);
            assert!(io.begin().is_err() && io.sent().is_empty());
        }
        for reply in [
            vec![],
            vec![64, 2, 1, 1],
            vec![65, 1, 1, 1],
            vec![64, 1, 1],
            vec![64, 1, 0, 1],
            vec![64, 1, 1, 1, 0],
            vec![64, 1, 2, 1, 0],
        ] {
            let io = script(PID, 0);
            *io.bad_mode.borrow_mut() = Some(reply);
            assert!(io.begin().is_err() && io.sent().is_empty());
            assert!(io.stream().ready().is_err());
        }
        for (edition, level) in [(3, 123), (0, 0), (0, 122)] {
            let io = script(PID, edition);
            io.level.set(level);
            assert!(io.begin().is_err() && io.sent().is_empty());
        }
    });
    Scope::Device(paired(0x562)).run(|| {
        for (edition, level) in [(134, 154), (137, 255), (136, 100)] {
            let io = script(0x562, edition);
            io.level.set(level);
            assert!(io.pinned().read(SPECTRUM).is_err() && io.sent().is_empty());
        }
    });
}

#[test]
fn mode_change_requires_both_acknowledgement_and_readback() {
    Scope::Device(paired(PID)).run(|| {
        for fault in 0..3 {
            let io = script(PID, 0);
            match fault {
                0 => io.reject.set(true),
                1 => io.ignore.set(true),
                _ => io.drop_ack.set(true),
            }
            assert!(io.begin().is_err());
            assert_eq!(io.sent(), [START]);
            if fault == 2 {
                assert!(io.stream().ready().is_err());
            }
        }
    });
}

#[test]
fn replaced_connections_dropped_owners_and_changed_levels_receive_no_more_frames_or_restore()
-> Result<()> {
    scenes::with_device_lighting(scenes::DeviceLighting::default(), || -> Result<()> {
        for fault in 0..7 {
            scenes::device_lighting_routes([(PID, paired(PID))].into());
            let io = script(PID, 0);
            let mut p = io.begin()?;
            match fault {
                0 => io.connected.set(false),
                1 => io.mode.set(4),
                2 => io.edition.set(128),
                3 => io.level.set(121),
                4 => io.product.set(0x309),
                5 => scenes::device_lighting_routes([(PID, Unit::paired(PID, b"twin"))].into()),
                _ => scenes::device_lighting_routes([(PID, Unit::new(PID, b"usb", 1))].into()),
            }
            p.last.when -= INTERVAL;
            assert!(p.frame().is_err());
            // Reusing the same path or restoring the old values after a
            // failed ownership check must never revive the old authority.
            io.connected.set(true);
            io.mode.set(5);
            io.edition.set(0);
            io.level.set(123);
            io.product.set(PID);
            scenes::device_lighting_routes([(PID, paired(PID))].into());
            assert!(p.frame().is_err() && p.stop().is_err());
            assert_eq!(io.sent(), [START.to_vec(), PIXELS.to_vec()]);
        }
        Ok(())
    })
}

#[test]
fn dropped_frame_can_recover_only_a_still_owned_stream() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        for takeover in [true, false] {
            let io = script(PID, 0);
            io.takeover.set(takeover);
            io.fail_frame.set(!takeover);
            assert!(io.begin().is_err());
            assert_eq!(io.sent().contains(&STOP.to_vec()), !takeover);
        }
        let io = script(PID, 0);
        let player = io.begin()?;
        io.ignore.set(true);
        assert!(player.stop().is_err());
        assert_eq!(io.sent().last().unwrap(), &STOP);
        Ok(())
    })
}

#[test]
fn only_explicit_two_cell_visual_layers_are_accepted() {
    Scope::Device(paired(PID)).run(|| {
        let io = script(PID, 0);
        for i in 0..8 {
            let mut t = timeline(PID);
            let a = &mut t.layers[0];
            match i {
                0 => a.kind = Kind::Audio,
                1 => a.kind = Kind::Reactive,
                2 => a.kind = Kind::Battery,
                3 => a.target = None,
                4 => a.pixels = None,
                5 => a.pixels.as_mut().unwrap().layout = 12,
                6 => a.pixels.as_mut().unwrap().cells = [2].into(),
                _ => t.length = 0,
            }
            assert!(Player::begin(io.pinned(), io.baseline(), 3, t, Stamp::now(), 7).is_err());
        }
        assert!(!compatible(0x534, &timeline(PID)));
        assert!(!compatible(0x589, &timeline(0x589)));
        assert!(io.seen.borrow().is_empty());
    });
}

#[test]
fn the_picker_needs_explicit_layers_for_this_headset_only() {
    let mut scene = timeline(0x534);
    scene.layers[0].kind = Kind::Audio;
    scene.layers[1].kind = Kind::Reactive;
    assert!(!compatible(PID, &scene));
    scene.layers.extend(timeline(PID).layers);
    assert!(compatible(PID, &scene));
    assert!(!compatible(0x534, &scene));
    let layer = &mut scene.layers[0];
    layer.target = None;
    layer.kind = Kind::Static;
    assert!(!compatible(PID, &scene));
    scene.layers[0].visible = false;
    assert!(compatible(PID, &scene));
    scene.layers[2].motion.toggle_on_keys = true;
    assert!(!compatible(PID, &scene));
    scene.layers[2].visible = false;
    scene.layers[3].visible = false;
    assert!(!compatible(PID, &scene));
}

#[test]
fn master_opt_out_and_shutdown_deadline_outrank_a_pending_restore() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        for disabled in [true, false] {
            let io = script(PID, 0);
            let player = io.begin()?;
            let stale = if disabled {
                scenes::with_management(&Arc::new(AtomicBool::new(true)), || player.stop())
            } else {
                scenes::with_recovery_deadline(Instant::now(), || player.stop())
            };
            assert!(stale.is_err());
            assert_eq!(io.sent(), [START.to_vec(), PIXELS.to_vec()]);
        }
        Ok(())
    })
}

#[test]
fn an_old_management_grant_cannot_start_playback_or_finish_a_late_write() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        let io = script(PID, 0);
        let initial = [(Control::BluetoothLight, Value::Brightness(123))];
        let mut grant = None;
        let blocked = Arc::new(AtomicBool::new(false));
        let r =
            scenes::with_management(&blocked, || inspect(&io.pinned(), &initial, &mut grant, 7))?;
        assert!(r.valid());
        blocked.store(true, Ordering::Release);
        assert!(!r.valid());
        let another = Arc::new(AtomicBool::new(false));
        assert!(scenes::with_management(&another, || r.claim(&mut grant)).is_err());
        let r =
            scenes::with_management(&another, || inspect(&io.pinned(), &initial, &mut grant, 7))?;
        assert!(scenes::with_management(&Arc::default(), || r.claim(&mut grant)).is_err());
        *io.revoke_on_mode.borrow_mut() = Some(another.clone());
        assert!(scenes::with_management(&another, || io.begin()).is_err());
        assert!(io.sent().is_empty());
        for frame in [true, false] {
            let io = script(PID, 0);
            let mut p = io.begin()?;
            p.last.when -= INTERVAL;
            let blocked = Arc::default();
            *io.revoke_on_mode.borrow_mut() = Some(Arc::clone(&blocked));
            assert!(
                scenes::with_management(&blocked, || { if frame { p.frame() } else { p.stop() } })
                    .is_err()
            );
            assert_eq!(io.sent(), [START.to_vec(), PIXELS.to_vec()]);
        }
        Ok(())
    })
}

#[test]
fn a_stall_or_clock_jump_stops_without_emitting_a_catch_up_frame() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        for time in 0..3 {
            let io = script(PID, 0);
            let mut p = io.begin()?;
            match time {
                0 => p.last.wall -= Duration::from_secs(2),
                1 => p.last.wall += Duration::from_secs(2),
                _ => {
                    p.last.when -= MAX_GAP;
                    p.last.wall -= MAX_GAP;
                }
            }
            let mut bank = scenes::Bank::default();
            bank.test_headset(p);
            assert!(bank.tick().is_err());
            assert_eq!(io.sent(), [START.to_vec(), PIXELS.to_vec(), STOP.to_vec()]);
            assert!(!bank.has_headset());
        }
        Ok(())
    })
}

#[test]
fn a_busy_worker_retires_stale_samples_and_layers_even_without_a_frame_tick() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        for testing in [true, false] {
            for handoff in [true, false] {
                let io = script(PID, 0);
                let initial = [(Control::BluetoothLight, Value::Brightness(123))];
                let mut grant = None;
                let (mut player, sample) = if testing {
                    let r = inspect(&io.pinned(), &initial, &mut grant, 7)?;
                    let (p, s) = Player::sample_on(io.pinned(), &mut grant, r)?;
                    (p, Some(s))
                } else {
                    (io.begin()?, None)
                };
                player.last.when -= MAX_GAP;
                player.last.wall -= MAX_GAP;
                if handoff {
                    io.mode.set(3);
                }
                let mut bank = scenes::Bank::default();
                bank.test_headset(player);
                assert!(bank.headset_power(false, 7).is_err());
                assert!(!bank.has_headset());
                bank.headset_power(false, 7)?;
                bank.tick()?;
                if let Some(sample) = sample {
                    assert!(!sample.showing() && !sample.ready());
                    assert!(sample.claim(&mut grant).is_err());
                }
                assert_eq!(io.sent().len(), if handoff { 2 } else { 3 });
                assert_eq!(io.sent().contains(&STOP.to_vec()), !handoff);
            }
        }
        Ok(())
    })
}

#[test]
fn the_worker_bank_releases_only_the_matching_stream_and_never_resumes_on_wake() -> Result<()> {
    Scope::Device(paired(PID)).run(|| -> Result<()> {
        for action in 0..7 {
            let io = script(PID, 0);
            let mut bank = scenes::Bank::default();
            let mut player = io.begin()?;
            player.last.when -= INTERVAL;
            bank.test_headset(player);
            let output = Output::Product(PID);
            assert!(bank.headset_playing(paired(PID)));
            assert!(bank.animated() && !bank.fast_matrix());
            assert_eq!(bank.tokens().collect::<Vec<_>>(), [(output, 17)]);
            assert_eq!(bank.active_pids().collect::<Vec<_>>(), [PID]);
            bank.stop(Some(16), Some(output), None)?;
            bank.stop(Some(17), Some(Output::Mouse), None)?;
            bank.stop(None, None, Some(0x534))?;
            assert_eq!(io.sent().len(), 2);
            match action {
                0 => bank.stop(Some(17), Some(output), Some(PID))?,
                1 => {
                    bank.headset_power(true, 8)?;
                    bank.tick()?;
                    assert_eq!(io.sent().len(), 2);
                    bank.headset_power(false, 8)?;
                }
                2 => bank.headset_power(false, 8)?,
                3 => bank.relinquish(),
                4 => bank.retain(&[0x534]),
                5 => {
                    io.connected.set(false);
                    assert!(bank.tick().is_err());
                }
                _ => {
                    bank.headset_power(true, 8)?;
                    assert!(bank.stop(None, None, None).is_err());
                }
            }
            assert_eq!(io.sent().contains(&STOP.to_vec()), action < 3);
            assert!(!bank.headset_playing(paired(PID)) && !bank.animated());
            assert_eq!(bank.tokens().count(), 0);
        }
        Ok(())
    })
}
