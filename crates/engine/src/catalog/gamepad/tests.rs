use super::*;
mod controller_led;
use crate::{
    catalog::{Change, PRODUCTS, Readback},
    link::{DeviceStatus, Transport},
};
use std::{cell::RefCell, rc::Rc};

#[test]
fn controller_modes_never_inherit_pc_editors_or_storage() {
    let aliases = PRODUCTS
        .values()
        .filter(|p| p.controller_mode_only())
        .collect::<Vec<_>>();
    assert_eq!(aliases.len(), 12);
    for p in aliases {
        let pc = &PRODUCTS[&p.model];
        assert!(layout(pc.pid).is_some() && layout(p.pid).is_none());
        assert!(!p.has_hardware() && !p.has_controls() && p.separate_actions().is_empty());
        assert_eq!(p.tabs(), ["Overview"]);
        assert!(!p.can_assign() && p.layout().buttons.is_empty());
        assert!(!pc.layout().buttons.iter().any(|b| b.assignment_allowed(p)));
        assert!(!p.matches_setting("polling rate"));
        assert!(crate::catalog::onboard::spec(p.pid).is_none());
        assert!(!crate::catalog::onboard::bluetooth(p.pid));
        assert!(!p.switching() && calibration::spec(p.pid).is_none());
        assert_eq!(
            p.support(),
            if p.bluetooth {
                "Identification only"
            } else {
                "USB ID · Optional input test"
            }
        );
        assert_eq!(input::supported(p.pid), !p.bluetooth);
    }
}

#[test]
fn controller_receivers_advertise_only_their_own_choices() {
    for pid in [0xa59, 0xa78, 0xa79, 0x1027, 0x1032] {
        let p = &PRODUCTS[&pid];
        assert!(!p.controller_mode_only());
        assert!(!p.tabs().contains(&"Calibration"));
        assert!(p.tabs().contains(&"Power") && p.can_assign());
        for name in ["Controller Modes", "Wireless Power Saving"] {
            assert!(!p.matches_setting(&name.to_lowercase()), "{pid:04X}");
            assert!(
                !p.controls
                    .iter()
                    .any(|c| matches!(c, Control::Gamepad(s) if s.group()==name))
            );
        }
        assert!(p.matches_setting("polling rate") && !p.matches_setting("wired polling"));
        let raiju = matches!(pid, 0x1027 | 0x1032);
        assert_eq!(p.matches_setting("2000"), !raiju);
        assert_eq!(p.matches_setting("8000"), !raiju);
        assert!(PRODUCTS[&p.model].matches_setting("2000"));
    }
    for pid in [0xa45, 0xa4c] {
        let actions = PRODUCTS[&pid].separate_actions();
        assert_eq!(actions[0], "Switch to Xbox mode (wired)");
        assert_eq!(actions.contains(&"Active profile lighting"), pid == 0xa4c);
    }
    assert!(!PRODUCTS[&0x1013].can_assign());
}

#[derive(Default)]
pub(super) struct State {
    pub(super) active: u8,
    pub(super) serial: u8,
    pub(super) motor_pct: u8,
    replace_after: Option<usize>,
    pub(super) dock_status: Option<u8>,
    firmware: Option<Vec<u8>>,
    pub(super) writes: Vec<Vec<u8>>,
    bad_readback: bool,
    drop_right_reply: bool,
    lose_trigger_reply: Option<u8>,
    wrong_trigger: bool,
    lost_motor: Option<u8>,
    disconnect_on_xbox: bool,
    led_mode: u8,
    effect: Option<Vec<u8>>,
    palette: Option<Vec<u8>>,
    lost_led: bool,
    lighting_reads: Vec<Vec<u8>>,
    regions: Option<Vec<u8>>,
    strip: Option<u8>,
    wrong_motor: bool,
    change_after_analog_read: bool,
    refuse_op: Option<u8>,
    reject_op: Option<(u8, u8)>,
    external: Option<Vec<u8>>,
}

struct Device {
    pid: u16,
    state: Rc<RefCell<State>>,
    last: [u8; 90],
}

impl Transport for Device {
    fn send_observed(&mut self, packet: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        if packet[6] == 12 && self.state.borrow().refuse_op == Some(packet[7]) {
            // Our request never reached the device, but a concurrent editor
            // applied exactly the same value. Only that editor owns it.
            let mut state = self.state.borrow_mut();
            state.refuse_op = None;
            state.external = Some(packet[5..8 + usize::from(packet[5])].into());
            bail!("Controller write declined before sending")
        }
        written.set(packet[7] < 128);
        self.send(packet)
    }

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
                if self.pid == 0xa4c && packet[6] == 15 && !state.bad_readback {
                    assert_eq!(state.active, packet[8]);
                    if packet[7] == 2 {
                        let payload = packet[8..8 + usize::from(packet[5])].to_vec();
                        if payload[2] == 13 {
                            state.palette = Some(payload.clone())
                        }
                        state.effect = Some(payload);
                    } else {
                        assert_eq!(packet[7], 4);
                        state.strip = Some(packet[10]);
                    }
                    if state.lost_led {
                        bail!("lost lighting acknowledgement")
                    }
                }
                if state.replace_after == Some(state.writes.len()) {
                    // Let all echoes still match. Only the peer changed.
                    state.serial = b'Y';
                }
            }
            if packet[6..8] == [0, 0x53] && self.state.borrow().disconnect_on_xbox {
                bail!("controller disconnected during mode change");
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
        if self.pid == 0xa4c && reply[6] == 15 && reply[7] >= 128 {
            self.state
                .borrow_mut()
                .lighting_reads
                .push(reply[5..8 + usize::from(reply[5])].to_vec());
        }
        let mut state = self.state.borrow_mut();
        let slot = state.active;
        if reply[7] >= 0x80 {
            let body = match reply[5..11] {
                [80, 15, 0x80, 0, 0, 0] => state
                    .regions
                    .clone()
                    .unwrap_or_else(|| vec![10, 1, 3, 1, 32]),
                [1, 0, 0xd6, 0, 0, 0] if self.pid == 0xa4c => vec![state.led_mode],
                [80, 15, 0x82, s, 0, 0] if self.pid == 0xa4c && s == slot => {
                    state.effect.clone().expect("unexpected effect read")
                }
                [5, 15, 0x82, s, 0, 13] if self.pid == 0xa4c && s == slot => {
                    state.palette.clone().expect("unexpected palette read")
                }
                [3, 15, 0x84, s, zone, 0] if self.pid == 0xa4c && s == slot => {
                    vec![slot, zone, state.strip.unwrap_or(127)]
                }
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
                    vec![s, if state.wrong_motor { 0 } else { id }, state.motor_pct]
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
                && let Some(write) = state.writes.iter().rev().chain(&state.external).find(|w| {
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
            if reply[6..8] == [12, 0x93] && std::mem::take(&mut state.change_after_analog_read) {
                state.external = Some(vec![4, 12, 0x13, slot, reply[9], 8, 55]);
            }
        }
        reply[0] = if reply[6..8] == [0, 0x93] {
            state.dock_status.unwrap_or(5)
        } else if let Some((op, status)) = state.reject_op
            && reply[6..8] == [12, op]
        {
            // Like the refusing transport, model a concurrent matching edit.
            state.reject_op = None;
            status
        } else {
            2
        };
        reply[88] = reply[2..88].iter().fold(0, |crc, byte| crc ^ byte);
        Ok(reply)
    }
}

pub(super) fn device(pid: u16) -> (Link, Rc<RefCell<State>>) {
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
fn trigger_preflight_does_not_undo_a_matching_external_change() -> Result<()> {
    let (mut link, state) = device(0xa74);
    let setting = Setting {
        field: Field::Actuation(Side::Right),
        slot: Some(1),
        peer: peer(&mut link)?,
        alternate: None,
    };
    let target = Value::Trigger(Trigger::Analog { start: 8, end: 55 });
    state.borrow_mut().change_after_analog_read = true;
    assert!(setting.write(&mut link, target).is_err());
    assert!(state.borrow().writes.is_empty());
    assert_eq!(setting.read(&mut link)?, target);
    Ok(())
}

#[test]
fn a_trigger_mode_switch_must_recheck_the_original_bank() -> Result<()> {
    let (mut link, state) = device(0xa74);
    let setting = Setting {
        field: Field::Actuation(Side::Right),
        slot: Some(1),
        peer: peer(&mut link)?,
        alternate: None,
    };
    state.borrow_mut().change_after_analog_read = true;
    let target = Value::Trigger(Trigger::Digital {
        point: 84,
        rapid: true,
    });
    assert!(setting.write(&mut link, target).is_err());
    assert!(state.borrow().writes.is_empty());
    assert_eq!(
        setting.read(&mut link)?,
        Value::Trigger(Trigger::Analog { start: 8, end: 55 })
    );
    Ok(())
}

fn controller_edits() -> [(u8, Field, Value); 5] {
    let analog = Value::Trigger(Trigger::Analog { start: 8, end: 55 });
    let digital = Value::Trigger(Trigger::Digital {
        point: 84,
        rapid: true,
    });
    [
        (0x13, Field::Actuation(Side::Right), analog),
        (0x15, Field::Actuation(Side::Right), digital),
        (0x16, Field::Actuation(Side::Right), digital),
        (5, Field::PreventDouble, Value::Toggle(true)),
        (6, Field::Motors, Value::Motors([1; 4])),
    ]
}

#[test]
fn controller_rejection_is_not_a_lost_acknowledgement() -> Result<()> {
    for status in [3, 4, 5] {
        for (op, field, value) in controller_edits() {
            let (mut link, state) = device(0xa74);
            let setting = Setting {
                field,
                slot: Some(1),
                peer: peer(&mut link)?,
                alternate: None,
            };
            state.borrow_mut().reject_op = Some((op, status));
            let (result, evidence) = crate::link::observe_edit(|| setting.write(&mut link, value));
            let err = result.unwrap_err();
            let s = state.borrow();
            assert!(s.reject_op.is_none());
            assert_eq!(
                err.downcast_ref::<DeviceStatus>()
                    .and_then(|s| s.code_for(link.pid)),
                Some(status),
                "op {op:#x}, {err:#}"
            );
            // Writing the digital bank selects digital mode first. A refusal
            // leaves the other editor's bank and that mode untouched.
            let expected: &[u8] = match (op, status) {
                (0x16, 4) => &[0x15, 0x16, 0x16, 0x15],
                (0x16, _) => {
                    assert!(
                        format!("{err:#}").contains("Trigger was edited by another controller")
                    );
                    &[0x15, 0x16]
                }
                (_, 4) => &[op, op],
                _ => &[op],
            };
            if status == 4 {
                assert!(evidence == crate::link::EditWrite::Acknowledged);
            } else {
                assert!(evidence == crate::link::EditWrite::Attempted);
            }
            assert_eq!(s.writes.iter().map(|w| w[2]).collect::<Vec<_>>(), expected);
        }
    }
    Ok(())
}

#[test]
fn peer_change_during_recovery_preserves_the_original_device_status() -> Result<()> {
    for (op, field, value, warning) in [
        (
            6,
            Field::Motors,
            Value::Motors([1; 4]),
            "Check vibration motors [5]",
        ),
        (
            5,
            Field::PreventDouble,
            Value::Toggle(true),
            "Could not restore both thumbsticks",
        ),
    ] {
        let (mut link, state) = device(0xa78);
        let setting = Setting {
            field,
            slot: Some(1),
            peer: peer(&mut link)?,
            alternate: None,
        };
        state.borrow_mut().replace_after = Some(1);
        state.borrow_mut().reject_op = Some((op, 4));
        let err = setting.write(&mut link, value).unwrap_err();
        assert!(format!("{err:#}").contains(warning), "{err:#}");
        let status = err.downcast_ref::<DeviceStatus>().expect("missing timeout");
        assert_eq!(status.code_for(link.pid), Some(4));
        assert_eq!(status.code_for(0xa79), None);
        assert_eq!(state.borrow().writes.len(), 1);
    }
    Ok(())
}

#[test]
fn a_peer_change_after_both_stick_writes_identifies_both_unrestored_sides() -> Result<()> {
    let (mut link, state) = device(0xa78);
    let setting = Setting {
        field: Field::PreventDouble,
        slot: Some(1),
        peer: peer(&mut link)?,
        alternate: None,
    };
    state.borrow_mut().replace_after = Some(2);
    let error = setting.write(&mut link, Value::Toggle(true)).unwrap_err();
    let reason = "Controller or active profile changed. Read controls again";
    assert!(
        format!("{error:#}").contains(&format!(
            "Right Thumbstick: {reason}\nLeft Thumbstick: {reason}"
        )),
        "{error:#}"
    );
    assert_eq!(state.borrow().writes.len(), 2);
    Ok(())
}

#[test]
fn controller_recovery_only_restores_reports_that_reached_the_transport() -> Result<()> {
    for (op, field, value) in controller_edits() {
        let (mut link, state) = device(0xa74);
        let setting = Setting {
            field,
            slot: Some(1),
            peer: peer(&mut link)?,
            alternate: None,
        };
        state.borrow_mut().refuse_op = Some(op);
        let (result, evidence) = crate::link::observe_edit(|| setting.write(&mut link, value));
        let err = result.unwrap_err();
        assert!(!err.is::<DeviceStatus>(), "{err:#}");
        let state = state.borrow();
        assert!(state.refuse_op.is_none());
        if op == 0x16 {
            // We selected digital mode before the other editor changed its
            // bank. Stop and report the conflict without overwriting either.
            assert_eq!(state.writes, [[3, 12, 0x15, 1, 2, 1]]);
            assert!(err.to_string().contains("recovery incomplete"));
        } else {
            assert!(state.writes.is_empty(), "op {op:#x}");
            assert!(evidence == crate::link::EditWrite::NotSent);
        }
    }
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
fn v3_xbox_return_is_one_exact_command_on_a_confirmed_wired_controller() -> Result<()> {
    use crate::catalog::{Session, units::Unit};
    use std::time::{Duration, Instant};
    for pid in [0xa45, 0xa4c] {
        let pair = xbox::route(pid).unwrap();
        let (mut link, state) = device(pid);
        let (c, v) = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .find(|(c, _)| matches!(c,Control::Gamepad(s) if s.is_polling()))
            .unwrap();
        let unit = Unit::new(pid, b"test", 1);
        let v = v.unwrap();
        let mut editor = Session::from_controls(link, vec![(c, v)], Some(state.borrow().active));
        let request = || xbox::Request::review(unit, c, v).unwrap();
        let approved = || {
            let mut r = request();
            r.approve();
            r
        };
        let plugged = || vec![unit];
        assert!(
            request()
                .simulate(&mut editor, plugged, Instant::now())
                .is_err()
        );
        assert!(
            approved()
                .simulate(
                    &mut editor,
                    plugged,
                    Instant::now() + Duration::from_secs(6)
                )
                .is_err()
        );
        assert!(
            approved()
                .simulate(
                    &mut editor,
                    || vec![unit, Unit::new(pair.xbox, b"other", 2)],
                    Instant::now()
                )
                .is_err()
        );
        assert!(
            approved()
                .simulate(
                    &mut editor,
                    || vec![unit, Unit::new(pair.pc, b"other", 2)],
                    Instant::now()
                )
                .is_err()
        );
        let count = std::cell::Cell::new(0);
        assert!(
            approved()
                .simulate(
                    &mut editor,
                    || if count.replace(1) == 0 {
                        vec![unit]
                    } else {
                        vec![Unit::new(pid, b"test", 2)]
                    },
                    Instant::now()
                )
                .is_err()
        );
        assert!(xbox::Request::review(unit.persistent(), c, v).is_none());
        assert!(xbox::Request::review(Unit::paired(pid, b"radio"), c, v).is_none());
        for wrong in [pair.xbox, 0xa74, 0xa78, 0xa57, 0x1013] {
            assert!(xbox::Request::review(Unit::new(wrong, b"other", 1), c, v).is_none());
        }
        assert!(xbox::Request::review(unit, c, Value::Polling(500)).is_none());
        if pid == 0xa4c {
            state.borrow_mut().dock_status = Some(2);
            assert!(
                approved()
                    .simulate(&mut editor, plugged, Instant::now())
                    .is_err()
            );
            state.borrow_mut().dock_status = None;
            state.borrow_mut().serial = b'Y';
            assert!(
                approved()
                    .simulate(&mut editor, plugged, Instant::now())
                    .is_err()
            );
            state.borrow_mut().serial = b'X';
        }
        let old = state.borrow().active;
        state.borrow_mut().active = 3;
        assert!(
            approved()
                .simulate(&mut editor, plugged, Instant::now())
                .is_err()
        );
        state.borrow_mut().active = old;
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().disconnect_on_xbox = pid == 0xa4c;
        let watch = approved().simulate(&mut editor, plugged, Instant::now())?;
        assert_eq!(watch.unit(), unit);
        assert!(editor.0.is_none());
        assert!(
            approved()
                .simulate(&mut editor, plugged, Instant::now())
                .is_err()
        );
        assert_eq!(state.borrow().writes, [[1, 0, 0x53, 1]]);
        assert!(PRODUCTS[&pair.xbox].controls.is_empty());
        assert!(layout(pair.xbox).is_none());
        assert!(
            !PRODUCTS[&pid]
                .controls
                .iter()
                .any(|c| matches!(c,Control::Gamepad(s) if s.switches_usb()))
        );
        let route = layout(pid).unwrap();
        let encoded = wire::encode(route, 13, &xbox::RETURN)?;
        assert_eq!(&encoded[..10], &[4, 0, 13, 0, 0, 0, 1, 0, 83, 1]);
        for index in [0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 87, 88, 89] {
            let mut malformed = xbox::RETURN;
            malformed[index] ^= if index == 7 { 0x80 } else { 1 };
            assert!(wire::encode(route, 13, &malformed).is_err(), "{index}");
        }
    }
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
