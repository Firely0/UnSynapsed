use super::*;
use crate::{
    catalog::{Change, PRODUCTS, Readback},
    link::Transport,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct State {
    active: u8,
    serial: u8,
    replace_after: Option<usize>,
    dock_status: Option<u8>,
    firmware: Option<Vec<u8>>,
    writes: Vec<Vec<u8>>,
    bad_readback: bool,
    drop_right_reply: bool,
    lose_trigger_reply: Option<u8>,
    wrong_trigger: bool,
    lost_motor: Option<u8>,
    regions: Option<Vec<u8>>,
    strip: Option<u8>,
    wrong_motor: bool,
}

struct Device {
    pid: u16,
    state: Rc<RefCell<State>>,
    last: [u8; 90],
}

impl Transport for Device {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        wire::encode(layout(self.pid).unwrap(), 0, packet)?;
        self.last = *packet;
        assert_eq!(packet[1], 0);
        if packet[7] < 0x80 {
            self.state
                .borrow_mut()
                .writes
                .push(packet[5..8 + usize::from(packet[5])].into());
            {
                let mut state = self.state.borrow_mut();
                if let [3, 15, 4, 1, 0, raw] = packet[5..11] {
                    state.strip = Some(raw);
                }
                if state.replace_after == Some(state.writes.len()) {
                    // Let all echoes still match. Only the peer changed.
                    state.serial = b'Y';
                }
            }
            if packet[6..8] == [12, 6] && self.state.borrow().lost_motor == Some(packet[9]) {
                self.state.borrow_mut().lost_motor = None;
                bail!("Lost motor acknowledgement")
            }
            if packet[6] == 12 && self.state.borrow().lose_trigger_reply == Some(packet[7]) {
                self.state.borrow_mut().lose_trigger_reply = None;
                bail!("Lost trigger write reply")
            }
            if packet[6..8] == [12, 5]
                && packet[9] == 2
                && packet[16] == 1
                && std::mem::take(&mut self.state.borrow_mut().drop_right_reply)
            {
                bail!("No acknowledgement for right stick");
            }
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.last;
        let state = self.state.borrow();
        let slot = state.active;
        if reply[7] >= 0x80 {
            let body = match reply[5..11] {
                [80, 15, 0x80, 0, 0, 0] => state
                    .regions
                    .clone()
                    .unwrap_or_else(|| vec![10, 1, 3, 1, 32]),
                [3, 15, 0x84, 1, zone, 0] => vec![
                    1,
                    if state.bad_readback { 0 } else { zone },
                    state.strip.unwrap_or(80),
                ],
                [4, 0, 0x87, 0, 0, 0] => state.firmware.clone().expect("Unexpected firmware read"),
                [4, 0, 0x93, 0, 0, 0] if self.pid == 0xa4c => vec![1, 0, 0, 0],
                [2, 7, 0x84, 0, 0, 0] => vec![0, 1],
                [2, 7, 0x80, 0, 0, 0] => vec![0, 128],
                [22, 0, 0x82, 0, 0, 0] => vec![state.serial; 22],
                [1, 5, 0x80, 0, 0, 0] => vec![3],
                [80, 5, 0x81, 0, 0, 0] => vec![3, 1, 2, 3],
                [1, 0, 0xd3, 0, 0, 0] if matches!(self.pid, 0xa74 | 0xa75 | 0xa7c | 0xa7d) => {
                    vec![2]
                }
                [1, 5, 0x84, 0, 0, 0] => vec![state.active],
                [2, 0, 0x8e, s, 0, 0] if s == slot && matches!(self.pid, 0xa45 | 0xa4c) => {
                    vec![s, 1]
                }
                [2, 0, 0xc0, s, 0, 0] if s == slot && !matches!(self.pid, 0xa45 | 0xa4c) => vec![
                    s,
                    if matches!(self.pid, 0x1027 | 0x1032) {
                        16
                    } else {
                        8
                    },
                ],
                [2, 12, 0x97, s, 0, 0] if s == slot => vec![s, 0],
                [9, 12, 0x85, s @ 1..=3, id @ 1..=2, 0] => {
                    vec![s, id, 0, 7, 0xa0, 0x3c, 0x0e, 0xe0, 0]
                }
                [3, 12, 0x86, s @ 1..=4, id @ 5..=8, 0] => {
                    vec![s, if state.wrong_motor { 0 } else { id }, 0]
                }
                [3, 12, 0x82, s, id @ 1..=2, 0] if s == slot => vec![s, id, 50],
                [2, 12, 0x9c, 1, 0, 0] if self.pid == 0x1013 => vec![1, 0],
                [2, 12, 0x9b, s, 0, 0] if s == slot && !socd_options(self.pid).is_empty() => {
                    vec![s, 0]
                }
                [3, 12, 0x92, s, side @ 1..=2, 0] if s == slot => vec![s, side, 0],
                [3, 12, 0x95, s, side @ 1..=2, 0] => vec![s, side, 0],
                [4, 12, 0x93, s, side @ 1..=2, 0] => {
                    vec![s, if state.wrong_trigger { 3 - side } else { side }, 0, 100]
                }
                [4, 12, 0x96, s, side @ 1..=2, 0] => vec![s, side, 10, 0],
                [2, 7, 0x83, 0, 0, 0] if self.pid == 0xa4c => vec![44, 1],
                [2, 7, 0x83, 0, 0, 0] => vec![1, 44],
                _ => panic!("Unexpected read for {:04X}: {:?}", self.pid, &reply[5..11]),
            };
            // A whole-strip write (region zero) changes the level, but the
            // following get echoes the selected hardware zone, not zero.
            let body = if reply[6] != 15
                && !state.bad_readback
                && let Some(write) = state.writes.iter().rev().find(|w| {
                    w[1] == reply[6]
                        && w[2] | 128 == reply[7]
                        && (!matches!(reply[7], 0x85 | 0x86 | 0x82 | 0x92 | 0x93 | 0x95 | 0x96)
                            || w[3..5] == reply[8..10])
                }) {
                &write[3..]
            } else {
                &body[..]
            };
            reply[5] = body.len() as u8;
            reply[8..8 + body.len()].copy_from_slice(body);
        }
        reply[0] = if reply[6..8] == [0, 0x93] {
            state.dock_status.unwrap_or(5)
        } else {
            2
        };
        reply[88] = reply[2..88].iter().fold(0, |crc, byte| crc ^ byte);
        Ok(reply)
    }
}

fn device(pid: u16) -> (Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(State {
        active: if pid == 0xa4c { 2 } else { 1 },
        serial: b'X',
        ..Default::default()
    }));
    let io = Box::new(Device {
        pid,
        state: state.clone(),
        last: [0; 90],
    });
    (Link { pid, io }, state)
}

#[test]
fn kitsune_broadcast_brightness_needs_one_verified_strip() -> Result<()> {
    let (mut link, state) = device(0x1013);
    let control = STRIP_BRIGHTNESS;
    let initial = control.read(&mut link)?;
    assert_eq!(initial, Value::Brightness(80));
    for regions in [
        vec![10, 1, 3, 1, 31],
        vec![1, 1, 3, 1, 32],
        vec![10, 1, 3, 32, 1, 5, 1, 3, 1, 32],
        vec![10, 1, 3, 32],
    ] {
        state.borrow_mut().regions = Some(regions);
        assert!(
            control
                .change(&mut link, initial, Value::Brightness(96))
                .is_err()
        );
    }
    state.borrow_mut().regions = None;
    state.borrow_mut().bad_readback = true;
    assert!(control.read(&mut link).is_err());
    state.borrow_mut().bad_readback = false;
    assert!(control.read_at(&mut link, 2).is_err());
    assert!(control.read(&mut device(0xa57).0).is_err());
    assert!(state.borrow().writes.is_empty());
    control.change(&mut link, initial, Value::Brightness(96))?;
    assert_eq!(state.borrow().writes, [vec![3, 15, 4, 1, 0, 96]]);
    assert_eq!(control.read(&mut link)?, Value::Brightness(96));
    Ok(())
}

#[test]
fn reads_controller_firmware_only_over_direct_usb() -> Result<()> {
    for pid in [
        0xa45, 0xa4c, 0xa57, 0xa5a, 0xa74, 0xa75, 0xa7c, 0xa7d, 0x1013, 0x1025, 0x1030,
    ] {
        let (mut link, state) = device(pid);
        link.io = Box::new(crate::link::ReadOnly(link.io));
        state.borrow_mut().firmware = Some(vec![2, 0, 15, 0]);
        assert!(firmware_supported(pid));
        assert_eq!(firmware(&mut link)?, [2, 0, 15, 0]);
        assert!(state.borrow().writes.is_empty());
    }
    for pid in [0xa59, 0xa78, 0xa79, 0x1027, 0x1032, 0x1012, 0xa43, 0x1028] {
        assert!(!firmware_supported(pid));
        assert!(firmware(&mut device(pid).0).is_err());
    }
    Ok(())
}

#[test]
fn ambiguous_wolverine_connections_and_invalid_versions_fail_closed() {
    let (mut link, state) = device(0xa4c);
    link.io = Box::new(crate::link::ReadOnly(link.io));
    for status in [0, 1, 2, 3, 4, 255] {
        state.borrow_mut().dock_status = Some(status);
        // No controller response is queued. Only an explicit unsupported
        // response to the dock query can authorize the second request.
        assert!(firmware(&mut link).is_err());
    }
    state.borrow_mut().dock_status = Some(5);
    for bytes in [vec![], vec![1, 2, 3], vec![1; 5], vec![0; 4], vec![255; 4]] {
        state.borrow_mut().firmware = Some(bytes);
        assert!(firmware(&mut link).is_err());
    }
    assert!(state.borrow().writes.is_empty());
}

pub(in crate::catalog) fn check_route(product: &Product) {
    let (mut link, state) = device(product.pid);
    let rows = read_controls(product, &mut link);
    assert_eq!(rows.len(), product.controls.len());
    assert!(!rows.is_empty() && state.borrow().writes.is_empty());
    if product.variant == "Receiver" {
        assert!(rows.contains(&(
            Control::Battery(0),
            Ok(Value::Battery(50, crate::catalog::Charge::Known(true)))
        )));
        assert!(!rows.iter().any(|(c, _)| c.live_only()));
    }
    assert!(rows.iter().any(|(_, v)| matches!(v, Ok(Value::Polling(_)))));
    for (control, value) in rows {
        let value = value.unwrap();
        assert_eq!(product.diagnostic_label(control), Some(control.label()));
        if let Control::Gamepad(s) = control {
            assert_eq!(PRODUCTS[&0x0228].diagnostic_label(control), None);
            assert_eq!(value, s.starting_value_for(product.pid));
        }
    }
}

#[test]
fn profile_polling_and_usb_high_speed_commands_use_different_divisors() {
    for (pid, hz, expected) in [
        (0xa45, 250, [2, 0, 0x0e, 1, 4]),
        (0xa4c, 250, [2, 0, 0x0e, 2, 4]),
        (0xa57, 8000, [2, 0, 0x40, 1, 1]),
        (0xa5a, 4000, [2, 0, 0x40, 1, 2]),
        (0xa74, 500, [2, 0, 0x40, 1, 16]),
        (0xa7c, 8000, [2, 0, 0x40, 1, 1]),
        (0x1013, 250, [2, 0, 0x40, 1, 32]),
        (0x1025, 2000, [2, 0, 0x40, 1, 4]),
        (0x1030, 500, [2, 0, 0x40, 1, 16]),
    ] {
        let (mut link, state) = device(pid);
        let (c, old) = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .find(|(c, _)| !c.rates_for(pid).is_empty())
            .unwrap();
        c.change(&mut link, old.unwrap(), Value::Polling(hz))
            .unwrap();
        assert_eq!(state.borrow().writes, [expected]);
    }
}

#[test]
fn switches_and_sleep_use_exact_selector_and_byte_order() {
    for (pid, field, new, expected) in [
        (
            0xa45,
            Field::FourWay,
            Value::Toggle(true),
            vec![2, 12, 0x17, 1, 1],
        ),
        (
            0xa57,
            Field::LeftCircular,
            Value::Toggle(true),
            vec![3, 12, 0x12, 1, 1, 1],
        ),
        (
            0x1025,
            Field::RightCircular,
            Value::Toggle(true),
            vec![3, 12, 0x12, 1, 2, 1],
        ),
        (
            0x1013,
            Field::InstantSwitch,
            Value::Toggle(true),
            vec![2, 12, 0x1c, 1, 1],
        ),
        (
            0xa4c,
            Field::Sleep,
            Value::Sleep(900),
            vec![2, 7, 3, 0x84, 3],
        ),
        (
            0xa57,
            Field::Sleep,
            Value::Sleep(900),
            vec![2, 7, 3, 3, 0x84],
        ),
    ] {
        let (mut link, state) = device(pid);
        let slot = (!matches!(field, Field::Sleep | Field::InstantSwitch)).then_some(1);
        let s = Setting {
            field,
            slot,
            peer: slot.and_then(|_| peer(&mut link).unwrap()),
            alternate: None,
        };
        Control::Gamepad(s)
            .change(&mut link, s.starting_value(), new)
            .unwrap();
        assert_eq!(state.borrow().writes, [expected]);
    }
}

#[test]
fn changed_slot_or_unadvertised_profile_cannot_be_written() {
    let (mut link, state) = device(0xa4c);
    let (c, old) = read_controls(&PRODUCTS[&0xa4c], &mut link)
        .into_iter()
        .find(|(c, _)| !c.rates_for(0xa4c).is_empty())
        .unwrap();
    state.borrow_mut().active = 3;
    assert!(
        c.change(&mut link, old.unwrap(), Value::Polling(250))
            .is_err()
    );
    state.borrow_mut().active = 2;
    state.borrow_mut().dock_status = Some(2);
    assert!(
        c.change(&mut link, Value::Polling(1000), Value::Polling(250))
            .is_err()
    );
    state.borrow_mut().active = 6;
    assert!(active_slot(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn receiver_edits_require_the_same_controller_and_active_preset() -> Result<()> {
    for pid in [0xa59, 0xa78, 0xa79, 0x1027, 0x1032] {
        let (mut link, state) = device(pid);
        state.borrow_mut().active = 3;
        let (c, old) = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .find(|(c, _)| !c.rates_for(pid).is_empty())
            .unwrap();
        let old = old.unwrap();
        let new = Value::Polling(250);
        state.borrow_mut().serial = b'Y';
        assert!(c.change(&mut link, old, new).is_err());
        state.borrow_mut().serial = b'X';
        state.borrow_mut().active = 1;
        assert!(c.change(&mut link, old, new).is_err());
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().active = 3;
        c.change(&mut link, old, new)?;
        assert_eq!(state.borrow().writes, [[2, 0, 0x40, 3, 32]]);
        if matches!(pid, 0x1027 | 0x1032) {
            assert_eq!(c.rates_for(pid), [250, 500]);
        }
    }
    Ok(())
}

#[test]
fn changed_peer_stops_multi_report_edits_and_recovery_even_with_matching_echoes() -> Result<()> {
    for (field, target, first_op) in [
        (Field::Motors, Value::Motors([1; 4]), 6),
        (Field::PreventDouble, Value::Toggle(true), 5),
        (
            Field::Actuation(Side::Right),
            Value::Trigger(Trigger::Digital {
                point: 65,
                rapid: true,
            }),
            0x15,
        ),
    ] {
        for slot in [1, 3] {
            let (mut link, state) = device(0xa78);
            let setting = Setting {
                field,
                slot: (slot == 1).then_some(slot),
                peer: peer(&mut link)?,
                alternate: None,
            };
            state.borrow_mut().replace_after = Some(1);
            let result = if slot == 1 {
                Control::Gamepad(setting).change(&mut link, setting.starting_value(), target)
            } else {
                setting.write_slot(&mut link, slot, target)
            };
            assert!(result.is_err());
            let state = state.borrow();
            assert_eq!(state.writes.len(), 1, "{field:?}, slot {slot}");
            assert_eq!(state.writes[0][1..4], [12, first_op, slot]);
        }
    }
    Ok(())
}

#[test]
fn peer_replaced_on_lost_ack_cannot_receive_rollback_writes() -> Result<()> {
    let (mut link, state) = device(0xa79);
    let setting = Setting {
        field: Field::Motors,
        slot: None,
        peer: peer(&mut link)?,
        alternate: None,
    };
    state.borrow_mut().replace_after = Some(2);
    state.borrow_mut().lost_motor = Some(6);
    let target = Value::Motors([3; 4]);
    assert!(setting.write_slot(&mut link, 3, target).is_err());
    assert!(setting.write_slot(&mut link, 3, target).is_err());
    assert_eq!(
        state.borrow().writes,
        [[3, 12, 6, 3, 5, 50], [3, 12, 6, 3, 6, 50]]
    );
    Ok(())
}

#[test]
fn reject_unavailable_controls_and_never_repeat_unconfirmed_write() {
    let (mut link, state) = device(0xa57);
    let polling = Setting {
        field: Field::Polling,
        slot: Some(1),
        peer: peer(&mut link).unwrap(),
        alternate: std::option::Option::None,
    };
    for rate in [0, 125, 500, 16000] {
        assert!(polling.write(&mut link, Value::Polling(rate)).is_err());
    }
    let sleep = Setting {
        field: Field::Sleep,
        slot: None,
        peer: std::option::Option::None,
        alternate: std::option::Option::None,
    };
    assert!(sleep.write(&mut link, Value::Sleep(301)).is_err());
    link.pid = 0xa59;
    state.borrow_mut().serial = b'Y';
    assert!(polling.write(&mut link, Value::Polling(1000)).is_err());
    assert!(sleep.write(&mut link, Value::Sleep(900)).is_err());
    assert!(state.borrow().writes.is_empty());
    link.pid = 0xa57;
    state.borrow_mut().serial = b'X';
    state.borrow_mut().bad_readback = true;
    assert!(
        Control::Gamepad(polling)
            .change(&mut link, Value::Polling(1000), Value::Polling(8000))
            .is_err()
    );
    assert_eq!(state.borrow().writes.len(), 1);
}

#[test]
fn opposite_directions_keep_their_firmware_codes_and_model_options() -> Result<()> {
    use Socd::*;
    for (pid, codes) in [
        (0x1013, &[0u8, 2, 1, 4, 3][..]),
        (0x1025, &[0, 2, 1, 3]),
        (0x1030, &[0, 2, 1, 3]),
        (0xa74, &[0, 2, 1]),
        (0xa75, &[0, 2, 1]),
        (0xa7c, &[0, 2, 1]),
        (0xa7d, &[0, 2, 1]),
    ] {
        let options = socd_options(pid);
        let s = Setting {
            field: Field::OpposingDirections,
            slot: std::option::Option::None,
            peer: std::option::Option::None,
            alternate: std::option::Option::None,
        };
        assert!(PRODUCTS[&pid].controls.contains(&Control::Gamepad(s)));
        assert_eq!(options.iter().map(|&m| m as u8).collect::<Vec<_>>(), codes);
        for mode in [Last, First, AbsoluteUp, None] {
            let (mut link, state) = device(pid);
            let s = Setting {
                slot: (pid != 0x1013).then_some(1),
                peer: peer(&mut link)?,
                ..s
            };
            let c = Control::Gamepad(s);
            if codes.contains(&(mode as u8)) {
                c.change(&mut link, Value::Socd(Neutral), Value::Socd(mode))?;
                assert_eq!(state.borrow().writes, [vec![2, 12, 27, 1, mode as u8]]);
                assert_eq!(s.read(&mut link)?, Value::Socd(mode));
            } else {
                assert!(s.write(&mut link, Value::Socd(mode)).is_err());
                assert!(state.borrow().writes.is_empty());
            }
        }
    }
    for pid in [0xa57, 0xa59, 0x1012] {
        assert!(socd_options(pid).is_empty());
    }
    Ok(())
}

#[test]
fn stick_edits_keep_the_other_side_and_each_calibration_field() -> Result<()> {
    for pid in [
        0xa45, 0xa4c, 0xa57, 0xa5a, 0xa74, 0xa75, 0xa7c, 0xa7d, 0x1025, 0x1030,
    ] {
        let (mut l, state) = device(pid);
        let slot = if pid == 0xa4c { 2 } else { 1 };
        let peer = peer(&mut l)?;
        let setting = |field| {
            Control::Gamepad(Setting {
                field,
                slot: Some(slot),
                peer,
                alternate: std::option::Option::None,
            })
        };
        let left = setting(Field::Deadzone(Side::Left));
        let right = setting(Field::Deadzone(Side::Right));
        let clutch = setting(Field::Clutch(Side::Right));
        let both = setting(Field::PreventDouble);
        left.change(&mut l, Value::Deadzone(7), Value::Deadzone(11))?;
        assert_eq!(
            state.borrow().writes,
            [vec![9, 12, 5, slot, 1, 0, 11, 0xa0, 0x3c, 0x0e, 0xe0, 0]]
        );
        assert_eq!(right.read(&mut l)?, Value::Deadzone(7));
        both.change(&mut l, Value::Toggle(false), Value::Toggle(true))?;
        assert_eq!(left.read(&mut l)?, Value::Deadzone(11));
        assert_eq!(right.read(&mut l)?, Value::Deadzone(7));
        clutch.change(&mut l, Value::Clutch(50), Value::Clutch(80))?;
        assert_eq!(state.borrow().writes[3], [3, 12, 2, slot, 2, 80]);
        right.change(&mut l, Value::Deadzone(7), Value::Deadzone(0))?;
        assert_eq!(
            state.borrow().writes[4],
            [9, 12, 5, slot, 2, 0, 0, 0xa0, 0x3c, 0x0e, 0xe0, 1]
        );
        assert_eq!(both.read(&mut l)?, Value::Toggle(true));
        assert!(
            clutch
                .change(&mut l, Value::Clutch(80), Value::Clutch(8))
                .is_err()
        );
        assert!(
            left.change(&mut l, Value::Deadzone(11), Value::Deadzone(4))
                .is_err()
        );
        assert_eq!(state.borrow().writes.len(), 5);
    }
    Ok(())
}

#[test]
fn lost_right_stick_reply_restores_both_copies_of_prevention() -> Result<()> {
    let (mut link, state) = device(0xa57);
    state.borrow_mut().drop_right_reply = true;
    let switch = Control::Gamepad(Setting {
        field: Field::PreventDouble,
        slot: Some(1),
        peer: peer(&mut link)?,
        alternate: std::option::Option::None,
    });
    assert!(
        switch
            .change(&mut link, Value::Toggle(false), Value::Toggle(true))
            .is_err()
    );
    assert_eq!(
        state
            .borrow()
            .writes
            .iter()
            .map(|w| (w[4], w[11]))
            .collect::<Vec<_>>(),
        [(1, 1), (2, 1), (2, 0), (1, 0)]
    );
    assert_eq!(switch.read(&mut link)?, Value::Toggle(false));
    Ok(())
}

#[test]
fn trigger_modes_are_independent_and_checked_on_each_controller_route() -> Result<()> {
    let analog = Value::Trigger(Trigger::Analog { start: 0, end: 100 });
    let digital = Value::Trigger(Trigger::Digital {
        point: 61,
        rapid: true,
    });
    let narrow = Value::Trigger(Trigger::Analog { start: 97, end: 98 });
    let mut models = std::collections::BTreeSet::new();
    let mut routes = 0;
    for p in PRODUCTS.values().filter(|p| layout(p.pid).is_some()) {
        let (mut link, state) = device(p.pid);
        let rows = read_controls(p, &mut link);
        let slots: Vec<_> = rows
            .into_iter()
            .filter_map(|(c, v)| match c {
                Control::Gamepad(Setting {
                    field: Field::Actuation(_),
                    ..
                }) => {
                    assert_eq!(v, Ok(analog));
                    Some(c)
                }
                _ => None,
            })
            .collect();
        if matches!(p.model, 0xa5a | 0x1013) {
            assert!(slots.is_empty());
            continue;
        }
        assert_eq!(slots.len(), 2);
        models.insert(p.model);
        routes += 1;
        let slot = if p.pid == 0xa4c { 2 } else { 1 };
        slots[0].change(&mut link, analog, digital)?;
        slots[1].change(&mut link, analog, narrow)?;
        assert_eq!(
            state.borrow().writes,
            [
                vec![3, 12, 0x15, slot, 1, 1],
                vec![4, 12, 0x16, slot, 1, 61, 1],
                vec![4, 12, 0x13, slot, 2, 97, 98]
            ]
        );
        assert_eq!(slots[0].read(&mut link)?, digital);
        let fresh = read_controls(p, &mut link);
        let change = Change {
            pid: p.pid,
            control: slots[0],
            previous: analog,
            next: digital,
        };
        assert_eq!(
            change.readback(&fresh),
            Readback::Confirmed,
            "{:04X}",
            p.pid
        );
        let right = Change {
            control: slots[1],
            next: narrow,
            ..change
        };
        assert_eq!(right.readback(&fresh), Readback::Confirmed);
        let (Control::Gamepad(bound), _) = change.refreshed(&fresh).unwrap() else {
            unreachable!()
        };
        for other in [
            slots[0],
            Control::Gamepad(Setting {
                slot: Some(3),
                ..bound
            }),
            Control::Gamepad(Setting {
                peer: Some([0xfe; 16]),
                ..bound
            }),
            Control::Gamepad(Setting {
                alternate: None,
                ..bound
            }),
        ] {
            let row = (other, Ok(digital));
            assert_eq!(change.readback(&vec![row.clone()]), Readback::Unavailable);
            let mut duplicate = fresh.clone();
            duplicate.push(row);
            assert_eq!(change.readback(&duplicate), Readback::Unavailable);
        }
        // A write invalidates the previous binding of the controller editor.
        let left = |link: &mut Link| {
            read_controls(p, link)
                .into_iter()
                .find_map(|(c, _)| {
                    matches!(
                        c,
                        Control::Gamepad(Setting {
                            field: Field::Actuation(Side::Left),
                            ..
                        })
                    )
                    .then_some(c)
                })
                .unwrap()
        };
        let back = Change {
            control: left(&mut link),
            previous: digital,
            next: analog,
            ..change
        };
        back.control.change(&mut link, digital, analog)?;
        assert_eq!(
            back.readback(&read_controls(p, &mut link)),
            Readback::Confirmed
        );
        assert_eq!(slots[1].read(&mut link)?, narrow);
        assert_eq!(
            state.borrow().writes.last().unwrap(),
            &[3, 12, 0x15, slot, 1, 0]
        );
        assert!(slots[0].change(&mut link, analog, digital).is_err());
        let fresh = left(&mut link);
        let Control::Gamepad(s) = fresh else {
            unreachable!()
        };
        assert_eq!(s.alternate().map(Value::Trigger), Some(digital));
        fresh.change(&mut link, analog, digital)?;
        assert_eq!(state.borrow().writes.len(), 5);
    }
    assert_eq!((models.len(), routes), (7, 14));
    Ok(())
}
#[test]
fn trigger_rejects_invalid_ranges_wrong_sides_and_unconfirmed_slot_changes() -> Result<()> {
    let (mut l, state) = device(0xa4c);
    let s = Setting {
        field: Field::Actuation(Side::Left),
        slot: Some(2),
        peer: peer(&mut l)?,
        alternate: std::option::Option::None,
    };
    for value in [
        Trigger::Analog { start: 1, end: 1 },
        Trigger::Analog { start: 90, end: 8 },
        Trigger::Analog { start: 0, end: 101 },
        Trigger::Digital {
            point: 0,
            rapid: true,
        },
        Trigger::Digital {
            point: 101,
            rapid: false,
        },
    ] {
        assert!(s.write(&mut l, Value::Trigger(value)).is_err());
    }
    let new = Value::Trigger(Trigger::Digital {
        point: 10,
        rapid: true,
    });
    state.borrow_mut().wrong_trigger = true;
    assert!(s.write(&mut l, new).is_err());
    state.borrow_mut().wrong_trigger = false;
    state.borrow_mut().active = 3;
    assert!(s.write(&mut l, new).is_err());
    assert!(s.write_slot(&mut l, 4, new).is_err());
    assert!(state.borrow().writes.is_empty());
    s.write_slot(&mut l, 1, new)?;
    assert_eq!(s.read_slot(&mut l, 1)?, new);
    assert_eq!(s.read_slot(&mut l, 3)?, s.starting_value());
    Ok(())
}
#[test]
fn trigger_mode_and_bank_recover_when_a_write_reply_is_lost() -> Result<()> {
    for lost in [0x15, 0x16, 0x13] {
        let (mut l, state) = device(0xa74);
        let setting = Setting {
            field: Field::Actuation(Side::Right),
            slot: Some(1),
            peer: peer(&mut l)?,
            alternate: std::option::Option::None,
        };
        state.borrow_mut().lose_trigger_reply = Some(lost);
        let target = if lost == 0x13 {
            Trigger::Analog { start: 8, end: 55 }
        } else {
            Trigger::Digital {
                point: 84,
                rapid: true,
            }
        };
        assert!(setting.write(&mut l, Value::Trigger(target)).is_err());
        assert!(state.borrow().lose_trigger_reply.is_none());
        assert_eq!(setting.read(&mut l)?, setting.starting_value());
        assert_eq!(l.request(0, 12, 0x96, 4, &[1, 2])?, [1, 2, 10, 0]);
        assert!(state.borrow().writes.iter().all(|w| w[3..5] == [1, 2]));
    }
    Ok(())
}

#[test]
fn vibration_covers_all_motors_and_slot_specific_transports() -> Result<()> {
    let mut devices = vec![];
    for p in PRODUCTS.values().filter(|p| p.family == "Gamepad") {
        let (mut link, state) = device(p.pid);
        if !p.controls.iter().any(|c| c.label() == "Haptic Intensity") {
            continue;
        }
        devices.push(p.pid);
        let (c, old) = read_controls(p, &mut link)
            .into_iter()
            .find(|(c, _)| c.label() == "Haptic Intensity")
            .unwrap();
        let slot = if p.pid == 0xa4c { 2 } else { 1 };
        assert_eq!(old, Ok(Value::Motors([0; 4])));
        c.change(&mut link, old.unwrap(), Value::Motors([1, 2, 5, 6]))?;
        assert_eq!(
            state.borrow().writes,
            [
                [3, 12, 6, slot, 5, 17],
                [3, 12, 6, slot, 6, 33],
                [3, 12, 6, slot, 7, 83],
                [3, 12, 6, slot, 8, 100]
            ]
        );
        let Control::Gamepad(s) = c else {
            unreachable!()
        };
        if p.pid == 0xa4c {
            s.write_slot(&mut link, 1, Value::Motors([4; 4]))?;
            assert_eq!(s.read_slot(&mut link, 1)?, Value::Motors([4; 4]));
            state.borrow_mut().active = 1;
            assert!(
                c.change(
                    &mut link,
                    Value::Motors([1, 2, 5, 6]),
                    Value::Motors([0; 4])
                )
                .is_err()
            );
        }
        assert_eq!(s.read_slot(&mut link, slot)?, Value::Motors([1, 2, 5, 6]));
    }
    devices.sort_unstable();
    assert_eq!(
        devices,
        [0xa45, 0xa4c, 0xa74, 0xa75, 0xa78, 0xa79, 0xa7c, 0xa7d]
    );
    Ok(())
}

#[test]
fn mismatched_motor_reply_stops_and_partial_update_restores_individual_motors() -> Result<()> {
    let (mut link, state) = device(0xa74);
    let (c, _) = read_controls(&PRODUCTS[&0xa74], &mut link)
        .into_iter()
        .find(|(c, _)| c.label() == "Haptic Intensity")
        .unwrap();
    let off = Value::Motors([0; 4]);
    let custom = Value::Motors([1, 5, 3, 6]);
    state.borrow_mut().wrong_motor = true;
    assert!(c.change(&mut link, off, custom).is_err());
    state.borrow_mut().wrong_motor = false;
    assert!(
        c.change(&mut link, off, Value::Motors([1, 2, 3, 7]))
            .is_err()
    );
    assert!(state.borrow().writes.is_empty());
    c.change(&mut link, off, custom)?;
    state.borrow_mut().lost_motor = Some(7);
    assert!(c.change(&mut link, custom, Value::Motors([4; 4])).is_err());
    assert_eq!(c.read(&mut link)?, custom);
    assert_eq!(
        state.borrow().writes[4..]
            .iter()
            .map(|w| w[4])
            .collect::<Vec<_>>(),
        [5, 6, 7, 7, 6, 5]
    );
    Ok(())
}

#[test]
fn usb_modes_require_a_fresh_read_and_are_never_profile_edits() -> Result<()> {
    for pid in [0xa74, 0xa75, 0xa7c, 0xa7d] {
        let (mut l, state) = device(pid);
        let (c, v) = read_controls(&PRODUCTS[&pid], &mut l)
            .into_iter()
            .find(|(c, _)| c.label() == "Controller Modes")
            .unwrap();
        let Control::Gamepad(s) = c else {
            unreachable!()
        };
        assert_eq!(v, Ok(Value::UsbMode(UsbMode::XInput)));
        assert!(c.live_only() && !s.profile_supported());
        assert!(crate::catalog::saved::starting_value(pid, c).is_none());
        let xbox = Value::UsbMode(UsbMode::Xbox);
        assert!(s.write_slot(&mut l, 1, xbox).is_err());
        assert!(
            c.change(&mut l, Value::UsbMode(UsbMode::Hid), xbox)
                .is_err()
        );
        assert!(state.borrow().writes.is_empty());
        c.change(&mut l, v.unwrap(), xbox)?;
        assert_eq!(state.borrow().writes, [[1, 0, 0x53, 1]]);
    }
    Ok(())
}
