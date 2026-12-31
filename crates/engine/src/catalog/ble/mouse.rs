//! The mouse rzDevice30 modules use class 05 with a zero profile and
//! field for sleep and low-power settings. Sleep is in little-endian
//! seconds, unlike its USB counterpart. Keep the exact critical-level
//! byte for the conflict check, even when it falls between UI steps.
use super::Protocol;
use crate::catalog::{Change, Control, PRODUCTS, Value, power};
use anyhow::{Context, Result, bail, ensure};

const SLEEP: u8 = 4;
const CRITICAL: u8 = 2;

pub(super) fn read(device: Protocol<'_>, control: Control) -> Result<Value> {
    let pid = device.pid;
    ensure!(
        PRODUCTS.get(&pid).is_some_and(|p| {
            p.variant == "BLE" && p.family == "Mouse" && p.controls.contains(&control)
        }),
        "Unsupported Bluetooth control"
    );
    match control {
        Control::BluetoothMouseSleep => {
            let data = device.get([5, SLEEP | 0x80, 0, 0], 2)?;
            let seconds = u16::from_le_bytes(data.try_into().ok().context("Invalid sleep timer")?);
            ensure!(power::valid_timeout(pid, seconds), "Invalid sleep timer");
            Ok(Value::Sleep(seconds))
        }
        Control::BluetoothThreshold => {
            let raw = device.get([5, CRITICAL | 0x80, 0, 0], 1)?[0];
            ensure!(
                power::threshold_grid(pid).is_some() && power::readable_threshold(pid, raw),
                "Could not verify the battery threshold"
            );
            Ok(Value::Threshold(raw))
        }
        _ => bail!("Unsupported Bluetooth control"),
    }
}

pub(super) fn apply(device: Protocol<'_>, c: Change, slot: Option<u8>) -> Result<()> {
    ensure!(
        c.pid == device.pid && c.next != c.previous,
        "Invalid Bluetooth setting"
    );
    let (op, payload): (u8, &[_]) = match (c.control, c.next) {
        (Control::BluetoothMouseSleep, Value::Sleep(v)) if power::valid_timeout(c.pid, v) => {
            (SLEEP, &v.to_le_bytes())
        }
        (Control::BluetoothThreshold, Value::Threshold(v))
            if power::writable_threshold(c.pid, v) =>
        {
            (CRITICAL, &[v])
        }
        _ => bail!("Invalid Bluetooth setting"),
    };
    ensure!(
        read(device, c.control)? == c.previous,
        "Bluetooth device or value changed"
    );
    super::accessory::check_slot(device, slot)?;
    device.set([5, op, 0, 0], payload, || Ok(()))?;
    ensure!(
        read(device, c.control)? == c.next,
        "Bluetooth change was not confirmed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{read_controls, tests::Script};
    use super::*;
    use crate::catalog::saved::{compatible, setting_key};

    fn packets(io: &Script) -> Vec<Vec<u8>> {
        io.sends
            .borrow()
            .iter()
            .map(|f| {
                if f.len() == 8 {
                    f[1..].to_vec()
                } else {
                    f.clone()
                }
            })
            .collect()
    }

    fn sleep(pid: u16) -> Change {
        Change {
            pid,
            control: Control::BluetoothMouseSleep,
            previous: Value::Sleep(300),
            next: Value::Sleep(600),
        }
    }
    fn threshold(pid: u16) -> Change {
        Change {
            pid,
            control: Control::BluetoothThreshold,
            previous: Value::Threshold(13),
            next: Value::Threshold(26),
        }
    }

    #[test]
    fn paired_mouse_restore_checks_the_slot_just_before_writing() {
        for pid in [0x92, 0xa9, 0xe9] {
            for slot in [0, 1, 2, 5, 6] {
                let io = Script::default();
                let device = Protocol { io: &io, pid };
                io.reply(&[13]);
                io.reply(&[slot]);
                if slot == 2 {
                    io.reply(&[26]);
                    io.reply(&[26]);
                }
                let result = apply(device, threshold(pid), Some(2));
                assert_eq!(result.is_ok(), slot == 2, "{pid:04X} {slot} {result:?}");
                assert!(io.replies.borrow().is_empty());
                let sent = packets(&io);
                assert_eq!(sent[1], [0, 0, 0, 3, 0x82, 0, 0]);
                if slot == 2 {
                    assert_eq!(sent[2], [1, 0, 0, 5, 2, 0, 0]);
                } else {
                    assert_eq!(sent.len(), 2);
                }
            }
        }
    }

    #[test]
    fn sleep_and_threshold_commands_match_each_mouse_service() -> Result<()> {
        // GATT IDs in the product manifests with getTimeToSleep and
        // setTimeToSleep. Only editors with a critical-level field get 05/02.
        let timers = [
            0x61, 0x76, 0x82, 0x8e, 0x92, 0x95, 0x9b, 0x9d, 0xa9, 0xac, 0xb1, 0xb5, 0xba, 0xc9,
            0xce, 0xd2, 0xd5, 0xd8, 0xdc, 0xe1, 0xe4, 0xe9, 0xec, 0xb006, 0xb008, 0xb00c,
        ];
        for p in PRODUCTS.values() {
            let pid = p.pid;
            let timer = timers.contains(&pid);
            let critical = timer && !matches!(pid, 0x76 | 0x82 | 0x9b | 0x9d | 0xc9 | 0xd2 | 0xec);
            assert_eq!(
                p.controls.contains(&Control::BluetoothMouseSleep),
                timer,
                "{pid:04X}"
            );
            assert_eq!(
                p.controls.contains(&Control::BluetoothThreshold),
                critical,
                "{pid:04X}"
            );
            if !timer {
                continue;
            }
            assert_eq!(power::threshold_grid(pid).is_some(), critical);
            assert_eq!(power::valid_timeout(pid, 15), matches!(pid, 0xc9 | 0xd2));
            let io = Script::default();
            let device = Protocol { io: &io, pid };
            io.reply(&[44, 1]);
            io.reply(&[]);
            io.reply(&[88, 2]);
            apply(device, sleep(pid), None)?;
            assert_eq!(
                packets(&io),
                [
                    vec![0, 0, 0, 5, 0x84, 0, 0],
                    vec![2, 0, 0, 5, 4, 0, 0],
                    vec![88, 2],
                    vec![0, 0, 0, 5, 0x84, 0, 0]
                ]
            );
            io.sends.borrow_mut().clear();
            if !critical {
                assert!(apply(device, threshold(pid), None).is_err());
                assert!(io.sends.borrow().is_empty());
                continue;
            }
            io.reply(&[13]);
            io.reply(&[26]);
            io.reply(&[26]);
            apply(device, threshold(pid), None)?;
            assert_eq!(
                packets(&io),
                [
                    vec![0, 0, 0, 5, 0x82, 0, 0],
                    vec![1, 0, 0, 5, 2, 0, 0],
                    vec![26],
                    vec![0, 0, 0, 5, 0x82, 0, 0]
                ]
            );
            assert!(io.replies.borrow().is_empty());
        }
        Ok(())
    }

    #[test]
    fn stale_malformed_and_cross_connection_values_never_authorize_a_write() {
        let io = Script::default();
        let pid = 0xe9;
        let device = Protocol { io: &io, pid };
        for c in [
            sleep(0xe7),
            Change {
                next: Value::Sleep(15),
                ..sleep(pid)
            },
            Change {
                next: Value::Threshold(25),
                ..threshold(pid)
            },
            Change {
                next: Value::Sleep(120),
                ..threshold(pid)
            },
        ] {
            assert!(apply(device, c, None).is_err());
        }
        assert!(io.sends.borrow().is_empty());
        for r in [&[60][..], &[0, 0], &[60, 0], &[1, 44]] {
            io.reply(r);
            assert!(apply(device, sleep(pid), None).is_err());
        }
        // An oversized header fails immediately, without waiting for a body.
        io.replies
            .borrow_mut()
            .push_back(vec![0xff, 3, 0, 0, 0, 0, 0, 2]);
        assert!(apply(device, sleep(pid), None).is_err());
        assert!(io.sends.borrow().iter().all(|f| f.len() == 8 && f[1] == 0));
        assert!(io.replies.borrow().is_empty());
        let before = io.sends.borrow().len();
        assert!(apply(device, threshold(pid), None).is_err());
        assert_eq!(io.sends.borrow().len(), before);

        // Validate thresholds on a fresh stream, never after an orphaned header.
        let io = Script::default();
        let device = Protocol { io: &io, pid };
        for r in [0, 12, 26] {
            io.reply(&[r]);
            assert!(apply(device, threshold(pid), None).is_err());
        }
        assert!(io.sends.borrow().iter().all(|f| f.len() == 8 && f[1] == 0));
        assert!(io.replies.borrow().is_empty());
        assert!(
            read(
                Protocol { io: &io, pid: 0xe7 },
                Control::BluetoothMouseSleep
            )
            .is_err()
        );
    }
    #[test]
    fn unconfirmed_power_changes_stop_without_retransmitting() {
        for ack in [None, Some(&[][..]), Some(&[12][..])] {
            let io = Script::default();
            io.reply(&[13]);
            if let Some(a) = ack {
                io.reply(a);
                io.reply(&[13]);
            }
            assert!(apply(Protocol { io: &io, pid: 0xa9 }, threshold(0xa9), None).is_err());
            assert_eq!(
                io.sends
                    .borrow()
                    .iter()
                    .filter(|f| f.len() == 8 && f[1] != 0)
                    .count(),
                1
            );
        }
    }
    #[test]
    fn failed_battery_read_does_not_hide_a_valid_power_control() {
        let io = Script::default();
        io.reply(&[]);
        io.reply(&[30, 0]);
        let p = &PRODUCTS[&0xc9];
        let (_, _, rows) = read_controls(p, &io);
        assert!(matches!(
            &rows[..],
            [
                (Control::BluetoothBattery, Err(_)),
                (Control::BluetoothMouseSleep, Ok(Value::Sleep(30))),
                (Control::BluetoothStages { .. }, Err(_))
            ]
        ));
        assert_ne!(
            setting_key(Control::BluetoothMouseSleep),
            setting_key(Control::Sleep(0x1f))
        );
        assert_ne!(
            setting_key(Control::BluetoothThreshold),
            setting_key(Control::Threshold(0x1f))
        );
        assert!(compatible(
            p.pid,
            Value::Sleep(30),
            Value::Sleep(300),
            Control::BluetoothMouseSleep
        ));
        assert!(!compatible(
            0xe9,
            Value::Sleep(30),
            Value::Sleep(300),
            Control::BluetoothMouseSleep
        ));
    }
}
