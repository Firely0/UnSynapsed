use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

const WHEEL: Mode = Mode::Buttons {
    special: false,
    media_wheel: true,
};
const KEY: Mode = Mode::Buttons {
    special: true,
    media_wheel: false,
};

#[derive(Default)]
struct State {
    mode: u8,
    report: u8,
    mapping: u8,
    keyboard_slot: u8,
    keyboard_usage: u8,
    changes: Vec<(u8, u8)>,
    fail: u8,
    writes: Vec<u8>,
    lose_enter_ack: bool,
    lose_next_mode_read: bool,
    stale_driver_reads: u8,
    lose_restore_ack: bool,
    reject_restore: bool,
    pad: [u8; 2],
    lose_pad_ack: u8,
}
struct Keyboard {
    pid: u16,
    state: Rc<RefCell<State>>,
    reply: [u8; 90],
}

impl Transport for Keyboard {
    fn send(&mut self, command: &[u8; 90]) -> Result<()> {
        let mut state = self.state.borrow_mut();
        assert!(matches!(command[1], 0 | 128 | 0x1f | 0x3f | 0xff));
        self.reply = *command;
        if command[6] == 5 {
            match command[7] {
                0x84 => self.reply[8] = state.keyboard_slot,
                0x88 => {}
                _ => panic!("Profile write in temporary session"),
            }
        } else if command[6] == 2 {
            let op = command[7];
            match (op, &command[8..8 + usize::from(command[5])]) {
                (0xa5, [id @ (0x5c | 0xd1), 0]) => {
                    self.reply[9] = state.pad[usize::from(*id == 0xd1)]
                }
                (0x25, [id @ (0x5c | 0xd1), value @ 0..=1]) => {
                    assert_eq!(command[1], 0);
                    state.pad[usize::from(*id == 0xd1)] = *value;
                    state.changes.push((*id, *value));
                    if state.lose_pad_ack == *id {
                        state.lose_pad_ack = 0;
                        bail!("Lost button reply");
                    }
                }
                (0x8d, [1, 31, 0, ..]) => {
                    self.reply[11..15].copy_from_slice(&[2, 2, 0, state.keyboard_usage])
                }
                (0xb8, [0]) => self.reply[8] = state.report,
                (0xb9, [1, 0]) => self.reply[9] = state.mapping,
                (0x38, [value @ 0..=1]) => {
                    state.report = *value;
                    state.changes.push((op, *value));
                }
                (0x39, [1, value @ 0..=2]) => {
                    state.mapping = *value;
                    state.changes.push((op, *value));
                }
                _ => panic!("Unexpected keypad control"),
            }
            if state.fail == op {
                state.fail = 0;
                bail!("Lost acknowledgement")
            }
        } else {
            assert_eq!(&command[5..7], &[2, 0]);
            if self.pid == 0x022b {
                assert_eq!(command[1], 0x1f);
            }
            assert_eq!(command[9], 0);
            match command[7] {
                0x84 => {
                    ensure!(state.fail != 0x84, "Missing mode reply");
                    if std::mem::take(&mut state.lose_next_mode_read) {
                        bail!("Transient missing mode reply");
                    }
                    if state.stale_driver_reads > 0 {
                        state.stale_driver_reads -= 1;
                        self.reply[8] = 3;
                    } else {
                        self.reply[8] = state.mode;
                    }
                }
                4 => {
                    if matches!(self.pid, 0x011a | 0x011b) {
                        assert_eq!(command[1], 0);
                        assert!(matches!(command[8], 0 | 2));
                        assert_eq!(command[88], 6 ^ command[8]);
                    } else {
                        assert!(matches!(command[8], 0 | 3));
                    }
                    state.writes.push(command[8]);
                    if state.reject_restore && command[8] == 0 {
                        bail!("Restore failed");
                    }
                    state.mode = command[8];
                    if (state.lose_enter_ack && command[8] != 0)
                        || (state.lose_restore_ack && command[8] == 0)
                    {
                        anyhow::bail!("lost acknowledgement");
                    }
                }
                _ => panic!("a temporary input session must never write a profile"),
            }
        }
        self.reply[0] = 2;
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, v| a ^ v);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply)
    }
}
fn link(pid: u16, initial: u8) -> (Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(State {
        mode: initial,
        ..Default::default()
    }));
    let io = Box::new(Keyboard {
        pid,
        state: state.clone(),
        reply: [0; 90],
    });
    (Link { pid, io }, state)
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn legacy_mode(link: Link, focused: bool) -> Result<Temporary> {
    let (keys, initial) = legacy::Keys::probe(link)?;
    keys.enter(&initial, focused).map(Temporary::Legacy)
}

#[test]
fn original_macro_column_uses_mode_two_and_restores_only_its_own_changes() -> Result<()> {
    for pid in [0x011a, 0x011b] {
        let (device, state) = link(pid, 0);
        state.borrow_mut().lose_enter_ack = true;
        let mut session = legacy_mode(device, true)?;
        session.verify()?;
        assert_eq!(state.borrow().writes, [2]);
        drop(session);
        assert_eq!(state.borrow().writes, [2, 0]);

        let (device, state) = link(pid, 2);
        let mut session = legacy_mode(device, true)?;
        session.verify()?;
        drop(session);
        assert!(state.borrow().writes.is_empty());

        let (device, state) = link(pid, 0);
        let mut session = legacy_mode(device, true)?;
        state.borrow_mut().mode = 3;
        assert!(session.verify().is_err());
        state.borrow_mut().mode = 2;
        drop(session);
        assert_eq!(state.borrow().writes, [2]);
        assert_eq!(state.borrow().mode, 2);

        let (device, state) = link(pid, 0);
        let mut session = legacy_mode(device, true)?;
        state.borrow_mut().mode = 3;
        assert!(session.finish().is_err());
        drop(session);
        assert_eq!(state.borrow().writes, [2]);
        assert_eq!(state.borrow().mode, 3);
    }
    Ok(())
}
#[test]
fn legacy_mode_refuses_a_tournament_board_busy_keyboard_lost_focus_or_failed_get() {
    for (pid, initial, focused) in [
        (0x011c, 0, true),
        (0x011b, 3, true),
        (0x011a, 0, false),
        (0x011b, 9, true),
    ] {
        let (device, state) = link(pid, initial);
        assert!(legacy_mode(device, focused).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    let (device, state) = link(0x011a, 0);
    state.borrow_mut().fail = 0x84;
    assert!(legacy_mode(device, true).is_err());
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn a_cancelled_macro_key_request_cannot_release_a_newer_session() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let target = crate::foreground::Target {
        app: "example".into(),
        window: 0,
    };
    let host = Host::new(move |cmd| tx.send(cmd).is_ok());
    assert!(host.legacy_keys(0x011c, &target).is_err());
    drop(host.legacy_keys(0x011a, &target)?);
    let (device, state) = link(0x011a, 0);
    let lease = legacy_mode(device, true)?;
    let mut modes = Modes::default();
    modes
        .0
        .insert(0x011a, (lease, Arc::new(Mutex::new(Ok(Instant::now())))));
    for _ in 0..2 {
        assert!(modes.process(rx.try_recv()?, false).is_none());
    }
    assert_eq!(state.borrow().writes, [2]);
    drop(modes);
    assert_eq!(state.borrow().writes, [2, 0]);
    Ok(())
}

#[test]
fn cooling_buttons_are_independent_and_do_not_touch_the_driver_or_fans() -> Result<()> {
    use cooling::Button::*;
    let mut buttons = cooling::Buttons::default();
    let (dev, state) = link(cooling::PID, 0);
    buttons.add(Fan);
    let mut session = Temporary::enter(dev, Mode::Cooling(buttons), deadline())?;
    session.verify()?;
    assert_eq!(state.borrow().pad, [0, 1]);
    session.finish()?;
    assert_eq!(state.borrow().pad, [0, 0]);
    assert_eq!(state.borrow().changes, [(0xd1, 1), (0xd1, 0)]);
    assert!(state.borrow().writes.is_empty());

    buttons.add(Lighting);
    let (dev, state) = link(cooling::PID, 3);
    state.borrow_mut().pad = [1, 0];
    let mut session = Temporary::enter(dev, Mode::Cooling(buttons), deadline())?;
    assert_eq!(state.borrow().pad, [1, 1]);
    state.borrow_mut().pad = [0, 1];
    assert!(session.verify().is_err());
    drop(session);
    assert_eq!(state.borrow().pad, [0, 0]);
    assert_eq!(state.borrow().changes, [(0xd1, 1), (0xd1, 0)]);
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn cooling_buttons_restore_even_on_a_lost_second_reply() {
    let mut buttons = cooling::Buttons::default();
    buttons.add(cooling::Button::Lighting);
    buttons.add(cooling::Button::Fan);
    let mode = Mode::Cooling(buttons);
    let (dev, state) = link(cooling::PID, 0);
    state.borrow_mut().lose_pad_ack = 0xd1;
    assert!(Temporary::enter(dev, mode, deadline()).is_err());
    assert_eq!(state.borrow().pad, [0, 0]);
    assert_eq!(
        state.borrow().changes,
        [(0x5c, 1), (0xd1, 1), (0xd1, 0), (0x5c, 0)]
    );
    for (pid, bad) in [(0x2c4, 0), (cooling::PID, 7)] {
        let (dev, state) = link(pid, 0);
        state.borrow_mut().pad[1] = bad;
        assert!(Temporary::enter(dev, mode, deadline()).is_err());
        assert!(state.borrow().changes.is_empty());
        assert!(state.borrow().writes.is_empty());
    }
}

#[test]
fn only_a_verified_standalone_keyboard_can_be_switched() {
    for (pid, initial) in [(0x2c4, 3), (0x2c4, 7), (0x2eb, 0), (0x00f1, 0), (0xffff, 0)] {
        let (dev, state) = link(pid, initial);
        assert!(Temporary::enter(dev, WHEEL, deadline()).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    let (device, state) = link(0x2c4, 0);
    assert!(Temporary::enter(device, WHEEL, Instant::now()).is_err());
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn stop_and_failed_ack_return_to_the_original_mode_using_the_same_transport() -> Result<()> {
    for pid in [0x2b3, 0x2c4] {
        let (dev, state) = link(pid, 0);
        let lease = Temporary::enter(dev, WHEEL, deadline())?;
        assert_eq!(state.borrow().writes, [3]);
        drop(lease);
        assert_eq!(state.borrow().writes, [3, 0]);
        assert_eq!(state.borrow().mode, 0);

        let (dev, state) = link(pid, 0);
        state.borrow_mut().lose_enter_ack = true;
        assert!(Temporary::enter(dev, WHEEL, deadline()).is_err());
        assert_eq!(state.borrow().writes, [3, 0]);
        assert_eq!(state.borrow().mode, 0);
    }
    Ok(())
}

#[test]
fn restoring_an_already_restored_keyboard_is_read_only() -> Result<()> {
    let (dev, state) = link(0x2c4, 0);
    let mut lease = Temporary::enter(dev, WHEEL, deadline())?;
    state.borrow_mut().mode = 0;
    lease.finish()?;
    drop(lease);
    assert_eq!(state.borrow().writes, [3]);
    Ok(())
}

#[test]
fn confirmed_mode_loss_prevents_restoring_over_a_new_owner() -> Result<()> {
    fn check(pid: u16, mode: Mode) -> Result<()> {
        let (device, state) = link(pid, 0);
        let session = Temporary::enter(device, mode, deadline())?;
        let health = Arc::new(Mutex::new(Ok(Instant::now())));
        let mut modes = Modes::default();
        modes.0.insert(pid, (session, health.clone()));

        state.borrow_mut().mode = 0;
        modes.tick();
        assert!(check_health(&health).is_err());
        // Another controller enters software mode before the listener stops.
        state.borrow_mut().mode = 3;
        modes.tick();
        assert!(check_health(&health).is_err());
        let (mut session, _) = modes.0.remove(&pid).unwrap();
        session.finish()?;
        drop(session);
        assert_eq!(state.borrow().writes, [3]);
        assert_eq!(state.borrow().mode, 3);
        Ok(())
    }

    #[cfg(windows)]
    check(0x022b, Mode::Keypad(Unit::new(0x022b, b"keypad", 1)))?;
    check(0x02c4, WHEEL)
}

#[test]
fn a_missing_mode_reply_requires_fresh_readback_before_restoration() -> Result<()> {
    for recovered in [false, true] {
        let (device, state) = link(0x02c4, 0);
        let mut session = Temporary::enter(device, WHEEL, deadline())?;
        state.borrow_mut().fail = 0x84;
        assert!(session.verify().is_err());
        if recovered {
            state.borrow_mut().fail = 0;
        }
        assert_eq!(session.finish().is_ok(), recovered);
        state.borrow_mut().fail = 0;
        drop(session);
        assert_eq!(
            state.borrow().writes,
            if recovered { vec![3, 0] } else { vec![3] }
        );
        assert_eq!(state.borrow().mode, if recovered { 0 } else { 3 });
    }
    Ok(())
}

#[test]
fn all_special_key_routes_share_one_temporary_switch_and_borrow_existing_mode() -> Result<()> {
    let mut models = std::collections::BTreeSet::new();
    let mut connections = 0;
    for p in PRODUCTS.values().filter(|p| {
        inputs::mode_tx(p.pid).is_some()
            && p.layout()
                .buttons
                .iter()
                .any(|b| inputs::route(p, b) == Some(Route::Special))
    }) {
        models.insert(p.model);
        connections += 1;
        for initial in [0, 3] {
            let (dev, state) = link(p.pid, initial);
            let mut session = Temporary::enter(dev, KEY, deadline())?;
            session.verify()?;
            assert_eq!(state.borrow().mode, 3);
            session.finish()?;
            assert_eq!(state.borrow().mode, initial);
            assert_eq!(
                state.borrow().writes,
                if initial == 3 { vec![] } else { vec![3, 0] }
            );
        }
    }
    assert_eq!(models.len(), 28);
    assert!(connections > models.len());
    let (dev, state) = link(0x292, 0);
    let selection = Mode::Buttons {
        special: true,
        media_wheel: true,
    };
    let shared = Temporary::enter(dev, selection, deadline())?;
    drop(shared);
    assert_eq!(state.borrow().writes, [3, 0]);
    Ok(())
}

#[test]
fn digital_stick_round_trips_all_modes_without_writing_assignments() -> Result<()> {
    for original in 0..=2 {
        for driver in [0, 3] {
            for eight in [false, true] {
                let (dev, state) = link(joystick::PID, driver);
                state.borrow_mut().report = u8::from(original != 0);
                state.borrow_mut().mapping = original;
                let mut session = Temporary::enter(dev, Mode::Stick { eight }, deadline())?;
                session.verify()?;
                assert_eq!(state.borrow().report, 1);
                let target = if eight { 2 } else { 1 };
                assert_eq!(state.borrow().mapping, target);
                session.finish()?;
                let s = state.borrow();
                assert_eq!(
                    (s.mode, s.report, s.mapping),
                    (driver, u8::from(original != 0), original)
                );
                assert_eq!(
                    s.changes.len(),
                    if target == original {
                        0
                    } else if original == 0 {
                        4
                    } else {
                        2
                    }
                );
                assert_eq!(s.writes.len(), if driver == 0 { 2 } else { 0 });
            }
        }
    }
    Ok(())
}

#[test]
fn stick_mode_errors_restore_both_settings_and_never_guess_mixed_state() {
    let target = Mode::Stick { eight: true };
    for op in [0xb8, 0xb9, 0x38, 0x39] {
        let (dev, state) = link(joystick::PID, 0);
        state.borrow_mut().fail = op;
        assert!(Temporary::enter(dev, target, deadline()).is_err());
        let s = state.borrow();
        assert_eq!((s.report, s.mapping, s.mode), (0, 0, 0));
    }
    for (pid, mode) in [
        (joystick::PID, KEY),
        (0x292, target),
        (0x28d, KEY),
        (joystick::PID, target),
    ] {
        let (dev, state) = link(pid, 0);
        state.borrow_mut().report = 1;
        assert!(Temporary::enter(dev, mode, deadline()).is_err());
        assert!(state.borrow().writes.is_empty() && state.borrow().changes.is_empty());
    }
}

#[test]
fn a_changed_mode_invalidates_playback_without_reverting_an_external_stick_setting() -> Result<()> {
    let (dev, state) = link(joystick::PID, 0);
    let session = Temporary::enter(dev, Mode::Stick { eight: true }, deadline())?;
    let health = Arc::new(Mutex::new(Ok(Instant::now())));
    let guard = Guard {
        pid: joystick::PID,
        host: None,
        health: health.clone(),
        unit: None,
        stop_receipt: Arc::new(Mutex::new(None)),
        stop_requested: false,
    };
    let mut modes = Modes::default();
    modes.0.insert(joystick::PID, (session, health));
    modes.tick();
    guard.check()?;
    state.borrow_mut().mapping = 1;
    modes.tick();
    assert!(guard.check().is_err());
    let (mut session, _) = modes.0.remove(&joystick::PID).unwrap();
    assert!(session.finish().is_err());
    drop(session);
    assert_eq!(state.borrow().mapping, 1);
    assert_eq!(state.borrow().mode, 0);
    Ok(())
}

#[test]
fn depth_test_reads_assignment_and_restores_mode_on_profile_change() -> Result<()> {
    let mut keys = travel::Selection::default();
    keys.include(31);
    let enter = |usage| {
        let (device, state) = link(719, 0);
        state.borrow_mut().keyboard_slot = 1;
        state.borrow_mut().keyboard_usage = usage;
        let result = Temporary::enter(device, Mode::Travel(keys), deadline());
        (result, state)
    };
    let (fail, state) = enter(5);
    assert!(fail.is_err());
    assert!(state.borrow().writes.is_empty());
    let (ok, state) = enter(4);
    let mut session = ok?;
    assert_eq!(state.borrow().writes, [3]);
    session.verify()?;
    state.borrow_mut().keyboard_slot = 2;
    assert!(session.verify().is_err());
    session.finish()?;
    assert_eq!(state.borrow().writes, [3, 0]);
    Ok(())
}

#[test]
fn stale_guard_stop_preserves_new_owner() -> Result<()> {
    let (device, state) = link(0x011a, 0);
    let lease = legacy_mode(device, true)?;
    let mut modes = Modes::default();
    let active = Arc::new(Mutex::new(Ok(Instant::now())));
    modes.0.insert(0x011a, (lease, active.clone()));
    let (reply, rx) = std::sync::mpsc::sync_channel(1);
    assert!(
        modes
            .process(
                Command::Change(Change {
                    pid: 0x011a,
                    start: None,
                    owner: Arc::new(Mutex::new(Ok(Instant::now()))),
                    unit: None,
                    stop_receipt: None,
                    deadline: Instant::now() + TIMEOUT,
                    reply,
                }),
                false
            )
            .is_none()
    );
    assert!(rx.recv()?.is_ok());
    assert_eq!(state.borrow().writes, [2]);
    assert!(Arc::ptr_eq(&modes.0[&0x011a].1, &active));
    drop(modes);
    assert_eq!(state.borrow().writes, [2, 0]);
    Ok(())
}

#[test]
fn hybrid_candidates_and_native_selection_routes_cannot_write_mode() {
    for pid in [
        0x026b, 0x026c, 0x02e6, 0x02f0, 0x02d1, 0x02e4, 0x02e5, 0x02f4,
    ] {
        let (device, state) = link(pid, 0);
        state.borrow_mut().keyboard_slot = 1;
        assert!(Temporary::enter(device, Mode::Hybrid { slot: Some(1) }, deadline()).is_err());
        assert!(state.borrow().writes.is_empty());
        assert_eq!(state.borrow().mode, 0);
    }
}

#[test]
fn hybrid_wired_and_receiver_mode_is_owned_and_restored() -> Result<()> {
    for pid in [0x02b3, 0x02b4] {
        let (device, state) = link(pid, 0);
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        state.borrow_mut().keyboard_slot = 1;
        let mut session = Temporary::enter(device, Mode::Hybrid { slot }, deadline())?;
        assert_eq!(state.borrow().writes, [3]);
        session.verify()?;
        session.finish()?;
        assert_eq!(state.borrow().writes, [3, 0]);
        assert_eq!(state.borrow().mode, 0);

        let (device, state) = link(pid, 3);
        state.borrow_mut().keyboard_slot = 1;
        assert!(Temporary::enter(device, Mode::Hybrid { slot }, deadline()).is_err());
        assert!(state.borrow().writes.is_empty());
        assert_eq!(state.borrow().mode, 3);
    }
    Ok(())
}

#[test]
fn uncertain_restoration_is_distinct_from_clean_rejection() {
    let rejected = ModeFailure::from_error(anyhow::anyhow!("Input setup request expired"));
    assert!(!restoration_uncertain(&rejected.into_error()));
    let failed = ModeFailure::from_error(ModeUncertain("restore failed".into()).into());
    assert!(restoration_uncertain(&failed.into_error()));
}

#[test]
fn hybrid_native_verification_rejects_invalid_scope_without_opening_hardware() {
    let unit = Unit::new(0x1234, b"fixture", 1);
    let (reply, rx) = std::sync::mpsc::sync_channel(1);
    let mut modes = Modes::default();
    assert!(
        modes
            .process(
                Command::VerifyHybridNative(VerifyHybridNative {
                    unit,
                    deadline: Instant::now() + TIMEOUT,
                    reply,
                }),
                false
            )
            .is_none()
    );
    assert!(rx.try_recv().unwrap().is_err());
}

#[test]
fn hybrid_native_recovery_only_reads_both_validated_routes() -> Result<()> {
    for pid in [0x02b3, 0x02b4] {
        for mode in [0, 3] {
            let (mut device, state) = link(pid, mode);
            let tx = inputs::mode_tx(pid).unwrap();
            assert_eq!(confirm_hybrid_native(&mut device, tx).is_ok(), mode == 0);
            assert!(state.borrow().writes.is_empty());
            assert_eq!(state.borrow().mode, mode);
        }
    }
    Ok(())
}

#[test]
fn hybrid_refuses_stale_slot_before_writing_driver_mode() -> Result<()> {
    for pid in [0x02b3, 0x02b4] {
        let (device, state) = link(pid, 0);
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        state.borrow_mut().keyboard_slot = 2;
        if slot.is_some() {
            assert!(Temporary::enter(device, Mode::Hybrid { slot }, deadline()).is_err());
            assert!(state.borrow().writes.is_empty());
            assert_eq!(state.borrow().mode, 0);
        }
    }
    Ok(())
}

#[test]
fn hybrid_protection_is_bound_to_arrival_until_confirmed_native() -> Result<()> {
    let unit = Unit::new(0x02b3, b"fixture", 1);
    let replacement = Unit::new(0x02b3, b"fixture", 2);
    let mut modes = Modes::default();
    modes.1.insert(unit);
    assert!(modes.hybrid_protected(unit));
    assert!(!modes.hybrid_protected(replacement));
    modes.forget_replaced_hybrid(|_| Some(unit));
    assert!(modes.hybrid_protected(unit));
    modes.forget_replaced_hybrid(|_| None);
    assert!(modes.hybrid_protected(unit));
    modes.forget_replaced_hybrid(|_| Some(replacement));
    assert!(!modes.hybrid_protected(unit));
    Ok(())
}

#[test]
fn automatic_protection_clears_only_after_successful_owned_stop() -> Result<()> {
    for force_failure in [false, true] {
        let pid = 0x02b3;
        let unit = Unit::new(pid, b"fixture", 1);
        let (device, state) = link(pid, 0);
        state.borrow_mut().keyboard_slot = 1;
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        let lease = Temporary::enter(device, Mode::Hybrid { slot }, deadline())?;
        let health = Arc::new(Mutex::new(Ok(Instant::now())));
        let mut modes = Modes::default();
        modes.0.insert(pid, (lease, health.clone()));
        modes.1.insert(unit);
        if force_failure {
            state.borrow_mut().fail = 0x84;
        }
        let (reply, rx) = sync_channel(1);
        modes.process(
            Command::Change(Change {
                pid,
                start: None,
                owner: health,
                unit: Some(unit),
                stop_receipt: None,
                deadline: deadline(),
                reply,
            }),
            false,
        );
        assert_eq!(rx.try_recv()?.is_err(), force_failure);
        assert_eq!(modes.hybrid_protected(unit), force_failure);
        if !force_failure {
            assert_eq!(state.borrow().writes, [3, 0]);
        }
    }
    Ok(())
}

#[test]
fn failed_stop_receipt_cannot_be_replayed_as_success() -> Result<()> {
    let unit = Unit::new(0x02b3, b"fixture", 1);
    let receipt = Arc::new(Mutex::new(Some(Err("restore unconfirmed".into()))));
    let (reply, rx) = sync_channel(1);
    let mut modes = Modes::default();
    modes.process(
        Command::Change(Change {
            pid: unit.pid,
            start: None,
            owner: Arc::new(Mutex::new(Ok(Instant::now()))),
            unit: Some(unit),
            stop_receipt: Some(receipt),
            deadline: deadline(),
            reply,
        }),
        false,
    );
    let result = rx.try_recv()?;
    assert!(result.is_err());
    assert!(result.unwrap_err().uncertain);
    Ok(())
}

#[test]
fn ambiguous_restore_is_read_back_without_repeating_mode_write() -> Result<()> {
    for rejected in [false, true] {
        let pid = 0x02b3;
        let (device, state) = link(pid, 0);
        state.borrow_mut().keyboard_slot = 1;
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        let mut lease = Temporary::enter(device, Mode::Hybrid { slot }, deadline())?;
        state.borrow_mut().lose_restore_ack = !rejected;
        state.borrow_mut().reject_restore = rejected;
        assert_eq!(lease.finish_reported().is_err(), rejected);
        drop(lease);
        assert_eq!(state.borrow().writes, [3, 0]);
        assert_eq!(state.borrow().mode, if rejected { 3 } else { 0 });
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn tartarus_v2_keypad_borrows_driver_mode_and_restores_it() -> Result<()> {
    let mode = Mode::Keypad(Unit::new(0x022b, b"keypad", 1));
    for initial in [0, 3] {
        let (dev, state) = link(0x22b, initial);
        let mut session = Temporary::enter(dev, mode, deadline())?;
        session.verify()?;
        assert_eq!(state.borrow().mode, 3);
        session.finish()?;
        assert_eq!(state.borrow().mode, initial);
        assert_eq!(
            state.borrow().writes,
            if initial == 3 { vec![] } else { vec![3, 0] }
        );
    }
    // A lost acknowledgement must still be rolled back.
    let (dev, state) = link(0x22b, 0);
    state.borrow_mut().lose_enter_ack = true;
    assert!(Temporary::enter(dev, mode, deadline()).is_err());
    assert_eq!(state.borrow().mode, 0);
    // No evidence for other keypads.
    let (dev, state) = link(0x244, 0);
    assert!(Temporary::enter(dev, mode, deadline()).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[cfg(windows)]
#[test]
fn tartarus_v2_filter_and_control_link_must_share_one_usb_arrival() -> Result<()> {
    let pid = 0x022b;
    let unit = Unit::new(pid, b"first", 1);
    let twin = Unit::new(pid, b"second", 1);
    let replugged = Unit::new(pid, b"first", 2);
    for other in [twin, replugged] {
        assert!(keypad_link(pid, unit, |_| Ok(other), || panic!("wrong keypad")).is_err());
        let (dev, state) = link(pid, 0);
        let mut arrivals = [unit, other].into_iter();
        assert!(
            keypad_link(
                pid,
                unit,
                |_| Ok(arrivals.next().unwrap()),
                || {
                    assert_eq!(units::selected(), Some(unit));
                    Ok(dev)
                }
            )
            .is_err()
        );
        assert!(state.borrow().writes.is_empty());
    }
    for wrong in [Unit::new(0x0244, b"pro", 1), Unit::paired(pid, b"wireless")] {
        assert!(keypad_link(pid, wrong, |_| Ok(wrong), || panic!("wrong route")).is_err());
    }
    assert!(keypad_link(pid, unit, |_| bail!("unplugged"), || panic!("unplugged")).is_err());
    let (dev, state) = link(pid, 0);
    let device = keypad_link(pid, unit, |_| Ok(unit), || Ok(dev))?;
    let mut session = Temporary::enter(device, Mode::Keypad(unit), deadline())?;
    state.borrow_mut().lose_restore_ack = true;
    session.finish()?;
    drop(session);
    assert_eq!(state.borrow().writes, [3, 0]);
    assert_eq!(state.borrow().mode, 0);
    Ok(())
}

#[cfg(windows)]
#[test]
fn tartarus_v2_uncertain_restoration_is_reported_without_replaying_a_write() -> Result<()> {
    let mode = Mode::Keypad(Unit::new(0x022b, b"keypad", 1));
    let (dev, state) = link(0x022b, 0);
    let mut session = Temporary::enter(dev, mode, deadline())?;
    state.borrow_mut().reject_restore = true;
    assert!(session.finish().is_err());
    drop(session);
    assert_eq!(state.borrow().writes, [3, 0]);
    assert_eq!(state.borrow().mode, 3);

    let (dev, state) = link(0x022b, 0);
    state.borrow_mut().lose_enter_ack = true;
    state.borrow_mut().reject_restore = true;
    let error = Temporary::enter(dev, mode, deadline()).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("Could not restore the original mode")
    );
    assert_eq!(state.borrow().writes, [3, 0]);

    let (dev, state) = link(0x022b, 0);
    let mut session = Temporary::enter(dev, mode, deadline())?;
    state.borrow_mut().mode = 7;
    assert!(session.verify().is_err());
    assert!(session.finish().is_err());
    drop(session);
    assert_eq!(state.borrow().writes, [3]);
    assert_eq!(state.borrow().mode, 7);
    Ok(())
}

#[test]
fn hybrid_owned_stop_recovers_one_missing_mode_reply() -> Result<()> {
    for pid in [0x02b3, 0x02b4] {
        let (device, state) = link(pid, 0);
        state.borrow_mut().keyboard_slot = 1;
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        let mut session = Temporary::enter(device, Mode::Hybrid { slot }, deadline())?;
        state.borrow_mut().lose_next_mode_read = true;
        session.finish()?;
        assert_eq!(state.borrow().writes, [3, 0]);
        assert_eq!(state.borrow().mode, 0);
    }
    Ok(())
}

#[test]
fn hybrid_acquisition_waits_for_native_without_resetting_unknown_owner() -> Result<()> {
    for pid in [0x02b3, 0x02b4] {
        let (device, state) = link(pid, 0);
        state.borrow_mut().keyboard_slot = 1;
        state.borrow_mut().stale_driver_reads = 2;
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        let mut session = Temporary::enter(device, Mode::Hybrid { slot }, deadline())?;
        assert_eq!(state.borrow().writes, [3]);
        session.finish()?;
        assert_eq!(state.borrow().writes, [3, 0]);

        let (device, state) = link(pid, 3);
        state.borrow_mut().keyboard_slot = 1;
        assert!(Temporary::enter(device, Mode::Hybrid { slot }, deadline()).is_err());
        assert!(state.borrow().writes.is_empty());
        assert_eq!(state.borrow().mode, 3);
    }
    Ok(())
}

#[test]
fn failed_hybrid_stop_retains_original_lease_for_recovery() -> Result<()> {
    for pid in [0x02b3, 0x02b4] {
        let unit = Unit::new(pid, b"fixture", 1);
        let (device, state) = link(pid, 0);
        state.borrow_mut().keyboard_slot = 1;
        let slot = onboard::spec(pid).filter(|s| s.slots > 1).map(|_| 1);
        let lease = Temporary::enter(device, Mode::Hybrid { slot }, deadline())?;
        let health = Arc::new(Mutex::new(Ok(Instant::now())));
        let mut modes = Modes::default();
        modes.0.insert(pid, (lease, health.clone()));
        modes.1.insert(unit);
        state.borrow_mut().reject_restore = true;
        let (reply, rx) = sync_channel(1);
        modes.process(
            Command::Change(Change {
                pid,
                start: None,
                owner: health,
                unit: Some(unit),
                stop_receipt: None,
                deadline: deadline(),
                reply,
            }),
            false,
        );
        assert!(rx.try_recv()?.is_err());
        assert!(modes.hybrid_protected(unit));
        assert!(modes.0.is_empty());
        state.borrow_mut().reject_restore = false;
        modes.3.get_mut(&unit).unwrap().finish_reported()?;
        assert_eq!(state.borrow().mode, 0);
        assert_eq!(state.borrow().writes, [3, 0, 0]);
    }
    Ok(())
}
