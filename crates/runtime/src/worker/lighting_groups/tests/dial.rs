//! Global brightness must still address the bank on which the gesture began.
use super::*;
use crate::model::Slot;
use std::{cell::Cell, rc::Rc};

fn named(byte: u8) -> Slot {
    Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([byte; 16]),
    }
}

fn toggle(targets: Targets) -> Request {
    let mut turns = Turns::default();
    turns.push(backlight::Action::Toggle);
    Request { targets, turns }
}

const FIRST: [u8; 7] = [2, 1, 0, DONGLE as u8, 0, 255, 255];
const SECOND: [u8; 7] = [2, 0, 255, 255, 1, 0, DONGLE as u8];

#[test]
fn a_resume_during_a_dial_read_blocks_the_first_set_on_each_output() -> Result<()> {
    for target in [Output::Mouse, Output::Dock, Output::Product(0x0228)] {
        let keyboard = target.dedicated().is_none();
        let pid = if keyboard { 0x0228 } else { DOCK };
        let unit = Unit::new(pid, b"original", 1);
        let resumed = Rc::new(Cell::new(false));
        let writes = Rc::new(Cell::new(0));
        let interrupted = resumed.clone();
        let sent = writes.clone();
        let observe = move |d: &[u8; 90]| {
            if d[6..8] == [15, 0x84]
                && (keyboard || (target == Output::Dock) == (d[9] == DOCK_ZONE))
            {
                interrupted.set(true);
            }
            if d[7] < 128 && interrupted.get() {
                sent.set(sent.get() + 1);
            }
        };
        let mut links = Vec::new();
        let mut targets = Targets::default();
        let mut worker = Session {
            usb: vec![pid],
            arrivals: [(pid, unit)].into(),
            observed_slot: Some(2),
            observed_key: Some(named(7)),
            ..Default::default()
        };
        if keyboard {
            links.push(crate::simulation::live_keyboard(2, 127, observe));
            targets.products.insert(pid, (unit, Some(2)));
        } else {
            worker.link = Some(crate::simulation::game_dock(move |d| {
                observe(d);
                (FIRST, named(7))
            })?);
            targets.dedicated = Some((pid, 2, unit));
        }
        worker.reconcile_device_lighting();
        let job = Job::GlobalBrightness(
            toggle(targets),
            ShortcutPress {
                at: DevicePress::Brightness(PressTime::now()),
                generation: 7,
            },
        );
        let current = resumed.clone();
        let Reply::GlobalBrightness(reply) = crate::simulation::with_control_links(links, || {
            worker
                .dispatch_with_power(job, &|_| unreachable!(), move |_| !current.get())
                .0
        })?
        else {
            panic!("missing brightness report")
        };
        assert!(resumed.get(), "{}", reply.message());
        assert_eq!(writes.get(), 0, "{}", reply.message());
        assert_eq!(reply.applied.len(), usize::from(target == Output::Dock));
        assert_eq!(
            reply.errors.len(),
            if target == Output::Mouse { 2 } else { 1 }
        );
        assert!(
            reply
                .errors
                .iter()
                .all(|e| e.ends_with("The request expired. Confirm again."))
        );
    }
    Ok(())
}

#[test]
fn a_resume_during_the_mouse_turn_leaves_the_dock_and_keyboard_untouched() -> Result<()> {
    let unit = Unit::new(DOCK, b"receiver", 1);
    let keyboard = Unit::new(0x0228, b"keyboard", 1);
    let written = Rc::new(Cell::new(false));
    let started = written.clone();
    let verified = Rc::new(Cell::new(false));
    let readback = verified.clone();
    let link = crate::simulation::game_dock(move |d| {
        if d[7] < 128 {
            assert_eq!((d[6], d[7], d[8]), (15, 4, 0));
            assert_ne!(d[9], DOCK_ZONE);
            started.set(true);
        } else if started.get() && d[6..8] == [15, 0x84] {
            readback.set(true);
        }
        (FIRST, named(7))
    })?;
    let mut worker = Session {
        link: Some(link),
        usb: vec![DOCK, keyboard.pid],
        arrivals: [(DOCK, unit), (keyboard.pid, keyboard)].into(),
        observed_slot: Some(2),
        observed_key: Some(named(7)),
        ..Default::default()
    };
    worker.reconcile_device_lighting();
    let job = Job::GlobalBrightness(
        toggle(Targets {
            dedicated: Some((DOCK, 2, unit)),
            products: [(keyboard.pid, (keyboard, Some(2)))].into(),
            identities: [(DOCK, named(7))].into(),
            ..Default::default()
        }),
        ShortcutPress {
            // The dispatch already started. Slow awake reads alone are safe.
            at: DevicePress::Brightness((Instant::now() - Duration::from_secs(1)).into()),
            generation: 7,
        },
    );
    let current = written.clone();
    let Reply::GlobalBrightness(reply) = crate::simulation::with_control_links(vec![], || {
        worker
            .dispatch_with_power(job, &|_| unreachable!(), move |press| {
                assert_eq!(press.generation, 7);
                !current.get()
            })
            .0
    })?
    else {
        panic!("missing brightness report")
    };
    assert!(written.get() && verified.get());
    assert_eq!(reply.applied.len(), 1, "{}", reply.message());
    assert_eq!(reply.errors.len(), 2);
    assert!(
        reply
            .errors
            .iter()
            .all(|e| e.ends_with("The request expired. Confirm again."))
    );
    Ok(())
}

fn mouse(replace: &str) -> Result<(usize, usize)> {
    let key = named(7);
    let unit = Unit::new(DOCK, b"receiver", 1);
    let writes = Rc::new(Cell::new(0usize));
    let link = crate::simulation::game_dock({
        let writes = writes.clone();
        let mut profile = key.clone();
        let mut slots = FIRST;
        let change = replace.to_owned();
        move |d| {
            if d[7] < 128 {
                assert_eq!((d[6], d[7], d[8]), (15, 4, 0));
                writes.set(writes.get() + 1);
            }
            if change == "profile" || change == "during" && d[6..8] == [15, 0x84] {
                profile = named(8);
            }
            if change == "receiver" {
                slots = SECOND;
            }
            (slots, profile.clone())
        }
    })?;
    let dock = crate::pairing::Inventory::read(&mut crate::simulation::dock(FIRST))?;
    let mut worker = Session {
        link: Some(link),
        usb: vec![DOCK],
        arrivals: [(DOCK, unit)].into(),
        observed_slot: Some(2),
        observed_key: Some(key.clone()),
        receiver_slots: [(DOCK, dock)].into(),
        ..Default::default()
    };
    worker.reconcile_device_lighting();
    let reply = worker.global_brightness(toggle(Targets {
        dedicated: Some((DOCK, 2, unit)),
        identities: [(DOCK, key)].into(),
        dock: Some(dock),
        ..Default::default()
    }));
    Ok((reply.applied.len(), writes.get()))
}

#[test]
fn brightness_burst_checks_the_original_mouse_bank_and_directory_before_any_live_set() -> Result<()>
{
    let (applied, writes) = mouse("unchanged")?;
    assert!(applied == 2 && writes > 0, "{applied} {writes}");
    let mut wrong = vec![];
    for case in ["profile", "receiver", "during"] {
        let got = mouse(case)?;
        if got != (0, 0) {
            wrong.push((case, got));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    Ok(())
}

#[test]
fn brightness_burst_checks_a_known_catalog_identity_but_keeps_the_slot_only_fallback() {
    let pid = 0x0228;
    let unit = Unit::new(pid, b"keyboard", 1);
    let mut worker = Session {
        usb: vec![pid],
        arrivals: [(pid, unit)].into(),
        ..Default::default()
    };
    worker.reconcile_device_lighting();
    for (identity, expected) in [(None, 1), (Some(named(2)), 1), (Some(named(7)), 0)] {
        let writes = Rc::new(Cell::new(0));
        let seen = writes.clone();
        let link = crate::simulation::live_keyboard(2, 127, move |d| {
            if d[7] < 128 {
                assert_eq!((d[6], d[7]), (15, 4));
                seen.set(seen.get() + 1);
            }
        });
        let targets = Targets {
            products: [(pid, (unit, Some(2)))].into(),
            identities: identity.into_iter().map(|key| (pid, key)).collect(),
            ..Default::default()
        };
        let reply = crate::simulation::with_control_links(vec![link], || {
            worker.global_brightness(toggle(targets))
        });
        assert_eq!(reply.applied.len(), expected, "{}", reply.message());
        assert_eq!(writes.get(), expected);
    }
}

#[test]
fn brightness_burst_and_keyboard_shortcuts_refuse_the_same_number_after_a_bank_swap() {
    let pid = 0x0228;
    let unit = Unit::new(pid, b"keyboard", 1);
    for (identity, expected) in [(None, 1), (Some([2; 16]), 1), (Some([7; 16]), 0)] {
        let writes = Rc::new(Cell::new(0));
        let seen = writes.clone();
        let link = crate::simulation::keyboard(2, 127, move |d| {
            if d[7] < 128 {
                assert_eq!((d[6], d[7], d[8]), (15, 4, 2));
                seen.set(seen.get() + 1);
            }
        });
        let request = backlight::Request {
            pid,
            action: backlight::Action::Toggle,
            expected: Some(2),
            identity,
        };
        let result = crate::catalog::units::Scope::Device(unit).run(|| {
            crate::simulation::with_control_links(vec![link], || {
                backlight::Memory::default().apply(request, &Default::default())
            })
        });
        assert_eq!(result.is_ok(), expected > 0, "{result:?}");
        assert_eq!(writes.get(), expected);
    }
}

// A profile can be replaced while fetching its last brightness, or after
// the level was set. Its successor has the same name, number and level.
struct Replacement {
    inner: Box<dyn crate::link::Transport>,
    after_set: bool,
    reads: usize,
    changed: bool,
}
impl crate::link::Transport for Replacement {
    fn send(&mut self, d: &[u8; 90]) -> Result<()> {
        match (d[6], d[7]) {
            (15, 0x84) => {
                self.reads += 1;
                self.changed |= !self.after_set && self.reads == 2;
            }
            (15, 4) => self.changed |= self.after_set,
            _ => (),
        }
        self.inner.send(d)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.inner.recv()?;
        if self.changed && reply[6..8] == [5, 0x88] && reply[9..11] == [0, 0] {
            reply[13..29].fill(8);
            reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        }
        Ok(reply)
    }
}

#[test]
fn brightness_burst_does_not_commit_or_repeat_a_change_after_a_late_bank_swap() {
    let pid = 0x0228;
    let unit = Unit::new(pid, b"keyboard", 1);
    for live in [true, false] {
        for after_set in [true, false] {
            let writes = Rc::new(Cell::new(0));
            let seen = writes.clone();
            let inspect = move |d: &[u8; 90]| {
                if d[7] < 128 {
                    assert_eq!((d[6], d[7], d[8]), (15, 4, if live { 0 } else { 2 }));
                    seen.set(seen.get() + 1);
                }
            };
            let mut link = if live {
                crate::simulation::live_keyboard(2, 127, inspect)
            } else {
                crate::simulation::keyboard(2, 127, inspect)
            };
            link.io = Box::new(Replacement {
                inner: link.io,
                after_set,
                reads: 0,
                changed: false,
            });
            let mut worker = Session {
                usb: vec![pid],
                arrivals: [(pid, unit)].into(),
                ..Default::default()
            };
            worker.reconcile_device_lighting();
            crate::catalog::units::Scope::Device(unit).run(|| {
                crate::simulation::with_control_links(vec![link], || {
                    if live {
                        let reply = worker.global_brightness(toggle(Targets {
                            products: [(pid, (unit, Some(2)))].into(),
                            identities: [(pid, named(2))].into(),
                            ..Default::default()
                        }));
                        assert!(reply.applied.is_empty(), "{}", reply.message());
                    } else {
                        let request = backlight::Request {
                            pid,
                            action: backlight::Action::Toggle,
                            expected: Some(2),
                            identity: Some([2; 16]),
                        };
                        assert!(
                            worker
                                .backlight
                                .apply(request, &Default::default())
                                .is_err()
                        );
                    }
                });
            });
            assert_eq!(
                writes.get(),
                usize::from(after_set),
                "live={live} after_set={after_set}"
            );
        }
    }
}
