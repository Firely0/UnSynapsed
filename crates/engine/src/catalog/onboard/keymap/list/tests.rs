use super::*;
use crate::link::Transport;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default)]
struct State {
    active: Cell<u8>,
    refuse: Cell<bool>,
    status: Cell<Option<u8>>,
    slot: Cell<u8>,
    driver: Cell<bool>,
    lost: Cell<bool>,
    identity: Cell<u8>,
    wrong_echo: Cell<bool>,
    ids: RefCell<Vec<u8>>,
    switches: RefCell<Vec<u8>>,
    reads_until_release: Cell<Option<usize>>,
}
struct Device {
    data: Rc<State>,
    reply: [u8; 90],
}
impl Transport for Device {
    fn send(&mut self, req: &[u8; 90]) -> Result<()> {
        let s = &self.data;
        let mut a = *req;
        assert_eq!(req[1], 0);
        let args = &req[8..8 + req[5] as usize];
        match (req[6], req[7], args) {
            (5, 0x84, [0]) => a[8] = s.slot.get(),
            (0, 0x84, [0, 0]) => a[8] = if s.driver.get() { 3 } else { 0 },
            (2, 0xb6, [2, 0]) => {
                a[9] = s.active.get();
                if let Some(n) = s.reads_until_release.get() {
                    s.reads_until_release.set(Some(n.saturating_sub(1)));
                }
            }
            (2, 0xb2, [2]) => {
                let list = s.ids.borrow();
                a[5] = 2 + list.len() as u8;
                a[9] = list.len() as u8;
                a[10..10 + list.len()].copy_from_slice(&list);
            }
            (2, 0xb5, [2, id, offset, 120, ..]) => {
                assert_eq!(args.len(), 80);
                assert!(matches!(offset, 0 | 64));
                let mut rec = [0; 120];
                rec[0] = *id;
                rec[1] = s.identity.get();
                let label = if *id == 3 {
                    "A".repeat(54) + "β"
                } else {
                    String::new()
                };
                rec[16..16 + label.len()].copy_from_slice(label.as_bytes());
                let offset = usize::from(*offset);
                let chunk = &rec[offset..(offset + 64).min(120)];
                a[12..12 + chunk.len()].copy_from_slice(chunk);
                if s.wrong_echo.get() && offset > 0 {
                    a[9] = 9;
                }
            }
            (2, 0x36, [2, id]) => {
                s.switches.borrow_mut().push(*id);
                s.active.set(*id);
            }
            _ => panic!("unexpected command or storage write"),
        }
        a[0] = 2;
        a[88] = a[2..88].iter().fold(0, |v, n| v ^ n);
        self.reply = a;
        Ok(())
    }
    fn send_observed(&mut self, req: &[u8; 90], written: &Cell<bool>) -> Result<()> {
        if req[7] == 0x36 && self.data.refuse.replace(false) {
            // A different editor selected the very same map.
            self.data.active.set(3);
            bail!("Selection was not sent");
        }
        written.set(true);
        self.send(req)
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        if self.reply[7] == 0x36
            && let Some(status) = self.data.status.take()
        {
            self.reply[0] = status;
        }
        if self.reply[7] == 0x36 && self.data.lost.replace(false) {
            bail!("lost reply")
        }
        Ok(self.reply)
    }
}
fn fixture() -> (Link, Rc<State>) {
    let s = Rc::new(State::default());
    s.slot.set(2);
    s.active.set(1);
    s.ids.replace(vec![1, 3]);
    (
        Link {
            pid: joystick::PID,
            io: Box::new(Device {
                data: s.clone(),
                reply: [0; 90],
            }),
        },
        s,
    )
}

#[test]
fn a_release_during_the_last_map_read_prevents_the_shortcut_write() -> Result<()> {
    let (mut link, state) = fixture();
    let maps = Maps::read(&mut link, 2)?;
    // Two current-map reads surround the list and one immediately precedes SET.
    state.reads_until_release.set(Some(3));
    let key = state.clone();
    let result = crate::link::with_shortcut_write(
        joystick::PID,
        move || {
            ensure!(key.reads_until_release.get() != Some(0), "released");
            Ok(())
        },
        || maps.switch(&mut link, 3),
    );
    assert_eq!(state.reads_until_release.get(), Some(0));
    assert!(state.switches.borrow().is_empty(), "switch after release");
    assert_eq!(result.unwrap_err().to_string(), "released");
    assert_eq!(state.active.get(), 1);
    // Manual changes and later restores never inherit the failed check.
    let held = maps.switch(&mut link, 3)?;
    assert_eq!(held.switch(&mut link, 1)?, maps);
    assert_eq!(*state.switches.borrow(), [3, 1]);
    Ok(())
}

#[test]
fn a_shortcut_checks_once_and_never_blocks_keymap_recovery() -> Result<()> {
    use crate::link::with_shortcut_write;
    let (mut link, state) = fixture();
    let maps = Maps::read(&mut link, 2)?;
    // No SET means the check is discarded on return.
    with_shortcut_write(
        joystick::PID,
        || panic!("no change"),
        || maps.switch(&mut link, 1),
    )?;
    let held = maps.switch(&mut link, 3)?;
    assert_eq!(held.switch(&mut link, 1)?, maps);
    assert_eq!(state.switches.take(), [3, 1]);
    let check = state.clone();
    state.lost.set(true);
    with_shortcut_write(
        joystick::PID,
        move || {
            assert!(check.switches.borrow().is_empty());
            Ok(())
        },
        || -> Result<()> {
            let held = maps.switch(&mut link, 3)?;
            assert_eq!(held.switch(&mut link, 1)?, maps);
            Ok(())
        },
    )?;
    assert_eq!(*state.switches.borrow(), [3, 1]);
    Ok(())
}

#[test]
fn reads_nonconsecutive_maps_and_switches_once_after_a_lost_reply() -> Result<()> {
    let (mut l, s) = fixture();
    let maps = Maps::read(&mut l, 2)?;
    assert_eq!(maps.entries[0].name, "Keymap 1");
    assert_eq!(maps.entries[1].name, "A".repeat(54) + "β");
    assert!(s.switches.borrow().is_empty());
    assert!(maps.switch(&mut l, 2).is_err());
    s.lost.set(true);
    let changed = maps.switch(&mut l, 3)?;
    assert_eq!(changed.active, 3);
    assert_eq!(changed.switch(&mut l, 3)?, changed);
    assert!(maps.switch(&mut l, 3).is_err());
    assert_eq!(*s.switches.borrow(), [3]);
    Ok(())
}

#[test]
fn a_matching_map_cannot_authorize_a_held_switch_after_refusal() -> Result<()> {
    for status in [Some(3), Some(5), Some(4), None] {
        let (mut link, s) = fixture();
        let maps = Maps::read(&mut link, 2)?;
        s.status.set(status);
        s.refuse.set(status.is_none());
        let receipt = maps.switch(&mut link, 3);
        if status == Some(4) {
            assert_eq!(receipt?.active, 3);
        } else {
            let error = receipt.unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<crate::link::DeviceStatus>()
                    .and_then(|e| e.code_for(link.pid)),
                status
            );
        }
        assert_eq!(
            *s.switches.borrow(),
            if status.is_some() { vec![3] } else { vec![] }
        );
        assert_eq!(s.active.get(), 3);
    }
    Ok(())
}

#[test]
fn stale_lists_wrong_slots_and_duplicate_ids_never_send_a_switch() -> Result<()> {
    let (mut l, s) = fixture();
    let maps = Maps::read(&mut l, 2)?;
    s.driver.set(true);
    assert!(maps.switch(&mut l, 3).is_err());
    s.driver.set(false);
    s.slot.set(3);
    assert!(maps.switch(&mut l, 3).is_err());
    s.slot.set(2);
    s.identity.set(5);
    assert!(maps.switch(&mut l, 3).is_err());
    s.wrong_echo.set(true);
    assert!(Maps::read(&mut l, 2).is_err());
    s.wrong_echo.set(false);
    for broken in [
        vec![1, 1],
        vec![],
        vec![1, 0],
        vec![1, 255],
        vec![3, 5],
        (1..=9).collect(),
    ] {
        s.ids.replace(broken);
        assert!(Maps::read(&mut l, 2).is_err());
    }
    assert!(s.switches.borrow().is_empty());
    Ok(())
}

#[test]
fn a_temporary_switch_only_restores_its_own_unchanged_selection() -> Result<()> {
    for interference in 0..=4 {
        let (mut link, state) = fixture();
        let before = Maps::read(&mut link, 2)?;
        let held = before.switch(&mut link, 3)?;
        match interference {
            1 => state.active.set(1),
            2 => state.identity.set(27),
            3 => state.slot.set(3),
            4 => state.driver.set(true),
            _ => {}
        }
        let restore = held.switch(&mut link, before.active);
        if interference == 0 {
            assert_eq!(restore?, before);
            assert_eq!(*state.switches.borrow(), [3, 1]);
        } else {
            assert!(restore.is_err());
            assert_eq!(*state.switches.borrow(), [3]);
        }
    }
    Ok(())
}
