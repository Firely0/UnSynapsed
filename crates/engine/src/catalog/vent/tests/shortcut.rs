use super::{Arc, Link, Mutex, PAD, Result, Sim, State};
use crate::catalog::{
    units::{Unit, selected},
    vent::shortcut::{Pair, Ready, Request},
};

fn pair() -> Pair {
    Pair {
        blade: Unit::new(0x02b7, b"blade", 1),
        pad: Unit::new(PAD, b"pad", 2),
        levels: [1150, 1850, 2650],
    }
}

fn state() -> Arc<Mutex<State>> {
    Arc::new(Mutex::new(State {
        power: [1; 2],
        pad: [0, 5, 0],
        short_pad: true,
        ..Default::default()
    }))
}

fn binding(s: &Arc<Mutex<State>>, u: Unit) -> Result<Link> {
    assert_eq!(selected(), Some(u));
    Ok(Link {
        pid: u.pid,
        io: Box::new(Sim {
            state: s.clone(),
            last: [0; 90],
        }),
    })
}

fn run(s: &Arc<Mutex<State>>, r: Request) -> Result<Ready> {
    let p = r.pair();
    r.run(
        |a, b| Ok(a == p.blade && b == p.pad),
        |u| binding(s, u),
        || true,
    )
}

#[test]
fn exact_board_and_both_live_usb_arrivals_required() {
    let mut p = pair();
    for pid in [
        0x029f, 0x02b7, 0x02c6, 0x02e0, 0x02e1, 0x02b8, 0x02c5, PAD, 0,
    ] {
        p.blade.pid = pid;
        let valid = matches!(pid, 0x029f | 0x02b7 | 0x02c6 | 0x02e0);
        assert_eq!(p.valid(), valid);
        assert_eq!(run(&state(), Request::Check(p)).is_ok(), valid);
    }
    let p = pair();
    let b = p.blade.pid;
    let direct = |pid| Some(if pid == PAD { p.pad } else { p.blade });
    assert!(p.matches(&[b, PAD], &[], direct));
    assert!(!p.matches(&[b, PAD], &[Unit::new(PAD, b"second", 4)], direct));
    for bad in [
        &[b][..],
        &[PAD],
        &[b, PAD, PAD],
        &[b, b, PAD],
        &[b, PAD, 0x02e0],
    ] {
        assert!(!p.matches(bad, &[], direct));
    }
    for pid in [b, PAD] {
        for invalid in [
            direct(pid).unwrap().persistent(),
            Unit::paired(pid, b"radio"),
            Unit::new(pid, b"new", 2),
        ] {
            assert!(!p.matches(&[b, PAD], &[], |i| if pid == i {
                Some(invalid)
            } else {
                direct(i)
            }));
        }
    }
    assert!(
        !Pair {
            pad: p.pad.persistent(),
            ..p
        }
        .valid()
    );
    assert!(
        !Pair {
            levels: [1200, 1801, 2500],
            ..p
        }
        .valid()
    );
    assert!(
        !Pair {
            levels: [1200, 1800, 2750],
            ..p
        }
        .valid()
    );
}

#[test]
fn a_success_can_update_only_an_existing_approved_pad_reading() -> Result<()> {
    use super::{Control, Program, Value, board_with_pad};
    let p = pair();
    let s = state();
    let checked = run(&s, Request::Check(p))?;
    let ready = run(&s, Request::Next(checked))?;
    let (mut editor, _, _) = board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 5, 0]);
    let allowed = |editor: &crate::catalog::Session| editor.0.as_ref().unwrap().1.clone();
    assert_eq!(
        allowed(&editor),
        [(Control::Vent(1), Value::Vent(checked.setting()))]
    );
    ready.update(&mut editor);
    assert_eq!(
        allowed(&editor),
        [(Control::Vent(1), Value::Vent(ready.setting()))]
    );
    editor.0.as_mut().unwrap().0.pid = super::PWM;
    checked.update(&mut editor);
    assert_eq!(
        allowed(&editor),
        [(Control::Vent(1), Value::Vent(ready.setting()))]
    );
    editor.0.as_mut().unwrap().0.pid = PAD;
    editor.0.as_mut().unwrap().1.clear();
    ready.update(&mut editor);
    assert!(allowed(&editor).is_empty());
    Ok(())
}

#[test]
fn six_modes_reuse_custom_speeds_and_never_touch_the_blade_or_pad_buttons() -> Result<()> {
    let s = state();
    let mut ready = run(&s, Request::Check(pair()))?;
    assert!(s.lock().unwrap().out.is_empty());
    for (i, target) in [
        [1, 0, 23],
        [1, 1, 37],
        [1, 2, 53],
        [0, 3, 0],
        [0, 4, 0],
        [0, 5, 0],
        [1, 0, 23],
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(run(&s, Request::Refresh(ready))?, ready);
        s.lock().unwrap().delay = true;
        ready = run(&s, Request::Next(ready))?;
        let got = s.lock().unwrap();
        assert_eq!(got.pad, target);
        assert_eq!(got.out.len(), i + 1);
        assert_eq!(got.out[i], (0x10, target.to_vec()));
    }
    Ok(())
}

#[test]
fn no_adoption_of_fixed_off_ambiguous_or_reserved_targets() {
    for pad in [
        [1, 0, 23],
        [0, 0, 23],
        [1, 4, 0],
        [0, 6, 0],
        [0, 7, 0],
        [4, 5, 0],
    ] {
        let s = state();
        s.lock().unwrap().pad = pad;
        assert!(run(&s, Request::Check(pair())).is_err());
        assert!(s.lock().unwrap().out.is_empty());
    }
    for change in [
        (|s: &mut State| s.power[0] = 0) as fn(&mut State),
        |s| s.power[1] = 0,
        |s| s.software_pad = Some([1, 0, 23]),
        |s| s.listing = Some([1, 1, 15, 67, 0]),
        |s| s.listing = Some([1, 1, 15, 42, 0]),
        |s| s.blade_modes = [7; 2],
        |s| s.blade_modes = [0, 7],
        |s| s.blade_modes = [255; 2],
        |s| s.edition = 255,
    ] {
        let s = state();
        let ready = run(&s, Request::Check(pair())).unwrap();
        change(&mut s.lock().unwrap());
        assert!(run(&s, Request::Check(pair())).is_err());
        assert!(run(&s, Request::Next(ready)).is_err());
        assert!(s.lock().unwrap().out.is_empty());
    }
}

#[test]
fn power_owner_and_replacement_checked_again_before_the_single_write() {
    for n in 1..=4 {
        let s = state();
        let ready = run(&s, Request::Check(pair())).unwrap();
        let mut check = 0;
        assert!(
            Request::Next(ready)
                .run(
                    |_, _| {
                        check += 1;
                        Ok(check != n)
                    },
                    |u| binding(&s, u),
                    || true,
                )
                .is_err()
        );
        assert!(s.lock().unwrap().out.is_empty());
    }
    assert_changed_pad_blocks_step(3);
}

#[test]
fn wake_during_the_last_power_read_cancels_the_shortcut() {
    let s = state();
    let ready = run(&s, Request::Check(pair())).unwrap();
    s.lock().unwrap().pad_reports.clear();
    // The host suspends and resumes as the final power check returns.
    // The same pair remains attached and every device reply is valid.
    let awake = || {
        // Two checks during discovery, then one immediately before SET.
        let state = s.lock().unwrap();
        state.pad_reports.iter().filter(|r| r.1 == 0xd7).count() < 3
    };
    let result = Request::Next(ready).run(|_, _| Ok(true), |u| binding(&s, u), awake);
    assert!(!awake());
    assert!(result.is_err());
    assert!(s.lock().unwrap().out.is_empty());
}

#[test]
fn a_target_changed_during_the_last_usb_scan_blocks_the_shortcut() {
    assert_changed_pad_blocks_step(4);
}

fn assert_changed_pad_blocks_step(scan: u8) {
    for change in [
        (|s: &mut State| s.power[0] = 0) as fn(&mut State),
        |s| s.power[1] = 0,
        |s| s.edition = 2,
        |s| s.pad = [0, 4, 0],
        |s| s.software_pad = Some([1, 1, 24]),
        |s| s.listing = Some([1, 1, 15, 67, 0]),
        |s| s.blade_modes = [7; 2],
    ] {
        let s = state();
        let ready = run(&s, Request::Check(pair())).unwrap();
        let mut check = 0;
        assert!(
            Request::Next(ready)
                .run(
                    |_, _| {
                        check += 1;
                        if check == scan {
                            change(&mut s.lock().unwrap());
                        }
                        Ok(true)
                    },
                    |u| binding(&s, u),
                    || true,
                )
                .is_err()
        );
        assert!(s.lock().unwrap().out.is_empty());
    }
}

#[test]
fn stale_approvals_and_lost_replies_never_replay_or_restore_an_old_target() {
    for change in [
        (|s: &mut State| s.lose_mode_ack = true) as fn(&mut State),
        |s| s.ignored = true,
        |s| s.fail_after_pad_set = true,
    ] {
        let s = state();
        let ready = run(&s, Request::Check(pair())).unwrap();
        change(&mut s.lock().unwrap());
        assert!(run(&s, Request::Next(ready)).is_err());
        assert_eq!(s.lock().unwrap().out, [(0x10, vec![1, 0, 23])]);
    }
    let s = state();
    let ready = run(&s, Request::Check(pair())).unwrap();
    let next = run(&s, Request::Next(ready)).unwrap();
    assert!(run(&s, Request::Next(ready)).is_err());
    s.lock().unwrap().pad[2] += 1;
    assert!(run(&s, Request::Next(next)).is_err());
    assert_eq!(s.lock().unwrap().out.len(), 1);
}
