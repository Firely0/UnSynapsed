//! Wireless Control Pod (rzDevice30Layla), Head Cushion, mice and keyboards (rzDevice30).
//! Replies carry no product ID. The transport must verify the PnP ID
//! before dispatching here and serialize transactions on this connection.
use super::{Channel, Protocol};
use crate::catalog::Value;
use anyhow::{Context, Result, bail, ensure};
use std::sync::atomic::{AtomicU8, Ordering};

const POD: u16 = 0x0566;
const CUSHION: u16 = 0x0f36;

pub(super) fn transaction() -> u8 {
    // rzDevice30._getTransactionId wraps after 30. A reply echoes only this
    // byte, not the command or region, so avoid reusing it across requests.
    static NEXT: AtomicU8 = AtomicU8::new(0);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some((n + 1) % 31))
        .unwrap()
}

pub(super) fn response(chan: &dyn Channel, tx: u8) -> Result<Vec<u8>> {
    header(chan, tx, 0)
}

pub(super) fn header(chan: &dyn Channel, tx: u8, padded_width: usize) -> Result<Vec<u8>> {
    let packet = chan.receive()?;
    ensure!(
        packet.len() >= 8 && packet[0] == tx && packet[4..7] == [0; 3],
        "Unexpected Bluetooth response"
    );
    // A complete failure or unsupported-command reply ends the transaction.
    // Never treat busy, a wrong sequence or a missing payload as terminal.
    if matches!(packet[7], 3 | 5)
        && packet[1..4] == [0; 3]
        && (packet.len() == 8 || packet.len() == padded_width)
    {
        chan.stream().rejected();
    }
    ensure!(packet[7] == 2, "Bluetooth command failed ({})", packet[7]);
    Ok(packet)
}

fn battery(chan: &dyn Channel) -> Result<Value> {
    // Layla selects battery 0. Unlike the cushion, the length is big-endian
    // and the entire answer arrives in a single notification.
    let tx = transaction();
    chan.send(&[tx, 0, 0, 0, 5, 0x81, 0, 0])?;
    let reply = response(chan, tx)?;
    ensure!(
        reply.len() == 9 && reply[1..4] == [0, 0, 1],
        "Invalid control pod battery report"
    );
    Ok(Value::ChargeLevel((u16::from(reply[8]) * 100 / 255) as u8))
}

fn chroma_read(chan: &dyn Channel, op: u8, profile: u8, region: u8) -> Result<Vec<u8>> {
    let tx = transaction();
    chan.stream().request(|| {
        chan.send(&[tx, 0, 0, 0, 0x10, op, profile, region])?;
        chroma_response(chan, tx)
    })
}

fn chroma_response(chan: &dyn Channel, tx: u8) -> Result<Vec<u8>> {
    let header = response(chan, tx)?;
    // The legacy protocol delivers an 8-byte header followed by separate
    // notifications of at most 20 bytes. Region IDs occupy six bits.
    ensure!(
        header.len() == 8 && header[2..4] == [0, 0] && (1..=63).contains(&header[1]),
        "Invalid cushion response length"
    );
    let len = usize::from(header[1]);
    let mut data = Vec::with_capacity(len);
    while data.len() < len {
        let frame = chan.receive()?;
        ensure!(
            !frame.is_empty() && frame.len() <= 20 && data.len() + frame.len() <= len,
            "Invalid cushion payload"
        );
        data.extend_from_slice(&frame);
    }
    Ok(data)
}

// The legacy service sends an eight-byte command header, then a separate
// payload write. Profile replies fit in a single data notification.
// Some firmware delivers the header and data in one notification.
pub(super) fn input_battery(chan: &dyn Channel, pid: u16) -> Result<crate::catalog::Battery> {
    input_battery_while(chan, pid, &mut || true)
}

pub(super) fn input_battery_while(
    chan: &dyn Channel,
    pid: u16,
    proceed: &mut dyn FnMut() -> bool,
) -> Result<crate::catalog::Battery> {
    use crate::catalog::{Charge, battery::percentage};

    let transport = Protocol { io: chan, pid };
    let get = |op: u8, id: u8| -> Result<u8> {
        let [byte] = transport.get([5, op, 0, id], 1)?[..] else {
            bail!("Expected a single Bluetooth battery value");
        };
        Ok(byte)
    };
    ensure!(proceed(), "Bluetooth accessory is busy");
    let id = get(0x80, 1)?;
    ensure!(id != 0xff, "Invalid Bluetooth battery ID");
    ensure!(proceed(), "Bluetooth accessory is busy");
    let level = percentage(get(0x81, id)?);
    let charge = match pid {
        // Atheris and the seven mice with external cells.
        0x0061 | 0x0082 | 0x0095 | 0x009b | 0x009d | 0x00b5 | 0x00ba | 0x00e1 => Charge::LevelOnly,
        _ => {
            ensure!(proceed(), "Bluetooth accessory is busy");
            match get(0x85, id) {
                Ok(status @ (0..=2 | 6)) => Charge::from_report(&[0, status]),
                _ => Charge::Unavailable,
            }
        }
    };
    Ok((level, charge))
}

pub(super) fn active_profile(chan: Protocol<'_>) -> Result<u8> {
    let [slot] = chan.get([3, 0x82, 0, 0], 1)?[..] else {
        bail!("Missing active Bluetooth profile")
    };
    Ok(slot)
}

// Check again after the last value/capability read and before sending the
// first fragment. The slot is an approval boundary, never a wire address.
pub(super) fn check_slot(chan: Protocol<'_>, expected: Option<u8>) -> Result<()> {
    if let Some(id) = expected {
        ensure!(
            super::profile_capacity(chan.pid).is_some_and(|limit| (1..=limit).contains(&id))
                && active_profile(chan)? == id,
            "Profile changed before restoring settings"
        );
    }
    Ok(())
}

pub(super) fn profiles(chan: Protocol<'_>, limit: u8) -> Result<(u8, u8, Vec<u8>)> {
    let [capacity] = chan.get([3, 0x89, 0, 0], 1)?[..] else {
        bail!("Missing Bluetooth profile capacity")
    };
    ensure!(
        (1..=limit).contains(&capacity),
        "Unexpected Bluetooth profile capacity"
    );
    let active = active_profile(chan)?;
    // Unlike 2.5 HID, 3.0 command 03/80 returns only IDs, without a count.
    let mut slots = chan.get([3, 0x80, 0, 0], 8)?;
    slots.sort_unstable();
    ensure!(
        slots.first() == Some(&1)
            && slots.contains(&active)
            && slots.iter().all(|&id| id <= capacity)
            && slots.windows(2).all(|w| w[0] != w[1]),
        "Invalid Bluetooth profile list"
    );
    ensure!(
        active == active_profile(chan)?,
        "Bluetooth profile changed during refresh"
    );
    Ok((capacity, active, slots))
}

pub(super) fn activate_profile(
    chan: Protocol<'_>,
    limit: u8,
    slot: u8,
    validate: impl FnOnce(u8, u8, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let (capacity, active, slots) = profiles(chan, limit)?;
    ensure!(
        capacity > 1 && slots.contains(&slot),
        "Choose an existing Bluetooth profile"
    );
    validate(capacity, active, slots)?;
    if slot == active {
        return Ok(());
    }
    ensure!(
        chan.get([1, 0x82, 0, 0], 2)? == [0, 0],
        "Use standalone mode before switching Bluetooth profiles"
    );
    chan.set([3, 2, 0, 0], &[slot], || Ok(()))?;
    ensure!(
        active_profile(chan)? == slot,
        "Bluetooth profile switch was not confirmed"
    );
    Ok(())
}

pub(super) fn read(chan: &dyn Channel, pid: u16) -> Result<Value> {
    match pid {
        POD => battery(chan),
        CUSHION => {
            // A global write affects every region. Check each one, including
            // on the fresh read immediately before writing and on readback.
            let regions = chroma_read(chan, 0x80, 0, 1)?;
            let mut seen = 0u64;
            let mut level = None;
            for id in regions {
                let region = id & 0x3f;
                let mask = 1u64 << region;
                ensure!(region != 0 && seen & mask == 0, "Invalid cushion region");
                seen |= mask;
                let data = chroma_read(chan, 0x85, 1, region)?;
                let &[raw] = data.as_slice() else {
                    bail!("Invalid cushion brightness")
                };
                ensure!(
                    *level.get_or_insert(raw) == raw,
                    "Cushion regions have different brightness"
                );
            }
            Ok(Value::Brightness(level.context("No cushion regions")?))
        }
        _ => bail!("Unsupported BLE accessory"),
    }
}

pub(super) fn write(chan: &dyn Channel, pid: u16, value: Value) -> Result<()> {
    let (CUSHION, Value::Brightness(raw)) = (pid, value) else {
        bail!("Unsupported BLE accessory write");
    };
    // Profile 1, AllRegion. The one-byte payload is its own GATT write.
    let tx = transaction();
    crate::catalog::scenes::require_management()?;
    chan.stream().request(|| {
        chan.send(&[tx, 1, 0, 0, 0x10, 5, 1, 0])?;
        crate::catalog::scenes::require_management()?;
        chan.send(&[raw])?;
        let ack = response(chan, tx)?;
        ensure!(
            ack.len() == 8 && ack[1..4] == [0; 3],
            "Invalid cushion brightness acknowledgement"
        );
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::Script;
    use super::*;
    use std::sync::{Arc, atomic::AtomicBool};

    impl Script {
        fn inventory(&self, slots: &[u8], final_active: u8) {
            self.reply(&[5]);
            self.reply(&[1]);
            self.reply(slots);
            self.reply(&[final_active]);
        }
    }

    #[test]
    fn bluetooth_battery_routes_match_the_input_ids_and_do_not_inherit_usb_controls() {
        use crate::catalog::{
            Charge, PRODUCTS,
            ble::{self, Family},
        };

        let ids = PRODUCTS
            .keys()
            .copied()
            .filter(|&pid| ble::input_battery(pid))
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                0x0061, 0x0076, 0x0082, 0x008e, 0x0092, 0x0095, 0x009b, 0x009d, 0x00a9, 0x00ac,
                0x00b1, 0x00b5, 0x00ba, 0x00c9, 0x00ce, 0x00d2, 0x00d5, 0x00d8, 0x00dc, 0x00e1,
                0x00e4, 0x00e9, 0x00ec, 0x0248, 0x025b, 0x0272, 0x0278, 0x0291, 0x0297, 0x02b5,
                0x02bb, 0x02c3, 0x02ca, 0x02ce, 0x02d3, 0x02d6, 0x02f6, 0xb006, 0xb008, 0xb00c,
            ]
        );
        let mut level_only = 0;
        for pid in ids {
            let io = Script::default();
            let [lo, hi] = pid.to_le_bytes();
            assert_eq!(
                ble::parse_pnp(&[2, 0x32, 0x15, lo, hi, 0, 0], Family::Rz30).unwrap(),
                pid
            );
            assert!(ble::power(&io, PRODUCTS[&pid].model).is_err());
            assert!(io.sends.borrow().is_empty());
            io.reply(&[3]);
            io.replies
                .borrow_mut()
                .push_back(vec![0xff, 1, 0, 0, 0, 0, 0, 2, 254]);
            io.reply(&[1]);
            let (level, charge) = ble::power(&io, pid).unwrap();
            assert_eq!(level, 99);
            let sent = io.sends.borrow();
            assert_eq!(sent[0][1..], [0, 0, 0, 5, 0x80, 0, 1]);
            assert_eq!(sent[1][1..], [0, 0, 0, 5, 0x81, 0, 3]);
            if charge == Charge::LevelOnly {
                level_only += 1;
                assert_eq!(sent.len(), 2);
            } else {
                assert_eq!(charge, Charge::Known(true));
                assert_eq!(sent.len(), 3);
                assert_eq!(sent[2][1..], [0, 0, 0, 5, 0x85, 0, 3]);
            }
        }
        assert_eq!(level_only, 8);
    }

    #[test]
    fn bluetooth_power_rejects_unlisted_ids_and_preserves_levels_independently() {
        use crate::catalog::Charge;
        for list in [&[][..], &[0xff], &[1, 2]] {
            let io = Script::default();
            io.reply(list);
            assert!(input_battery(&io, 0xe9).is_err());
            assert_eq!(io.sends.borrow().len(), 1);
        }
        for malformed in [
            vec![0xff, 0, 0, 0, 0, 0, 0, 2],
            vec![0xff, 1, 0, 0, 0, 0, 0, 3, 1],
            vec![0xff, 1, 0, 0, 0, 0, 0, 2, 3],
            vec![0x40, 1, 0, 0, 0, 0, 0, 2, 1],
            vec![0xff, 1, 0, 0, 0, 0, 0, 2, 1, 0],
        ] {
            let io = Script::default();
            io.reply(&[1]);
            io.reply(&[127]);
            io.replies.borrow_mut().push_back(malformed);
            assert_eq!(
                input_battery(&io, 0x02ca).unwrap(),
                (49, Charge::Unavailable)
            );
        }
    }

    #[test]
    fn bluetooth_mouse_switches_only_after_matching_inventory_and_mode() {
        let io = Script::default();
        io.inventory(&[3, 1], 1);
        io.reply(&[0, 0]);
        io.reply(&[]);
        io.replies
            .borrow_mut()
            .push_back(vec![0xff, 1, 0, 0, 0, 0, 0, 2, 3]);
        activate_profile(
            Protocol {
                io: &io,
                pid: 0x00e9,
            },
            5,
            3,
            |capacity, active, slots| {
                assert_eq!((capacity, active, slots), (5, 1, vec![1, 3]));
                Ok(())
            },
        )
        .unwrap();
        let sent = io.sends.borrow();
        assert_eq!(sent.len(), 8);
        assert_eq!(sent[0][1..], [0, 0, 0, 3, 0x89, 0, 0]);
        assert_eq!(sent[1][1..], [0, 0, 0, 3, 0x82, 0, 0]);
        assert_eq!(sent[2][1..], [0, 0, 0, 3, 0x80, 0, 0]);
        assert_eq!(sent[4][1..], [0, 0, 0, 1, 0x82, 0, 0]);
        assert_eq!(sent[5][1..], [1, 0, 0, 3, 2, 0, 0]);
        assert_eq!(sent[6], [3]);
        assert_eq!(sent[7][1..], sent[1][1..]);
        assert!(io.replies.borrow().is_empty());
    }

    #[test]
    fn stale_bluetooth_inventory_stops_before_mode_check_or_write() {
        let io = Script::default();
        io.inventory(&[1, 2, 3], 1);
        let result = activate_profile(
            Protocol {
                io: &io,
                pid: 0x00e9,
            },
            5,
            2,
            |_, _, slots| {
                ensure!(slots == [1, 2], "Inventory changed");
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "Inventory changed");
        assert_eq!(io.sends.borrow().len(), 4);
        assert!(io.sends.borrow().iter().all(|p| p[5] >= 0x80));
    }

    #[test]
    fn invalid_or_changing_bluetooth_slots_never_write() {
        for (slots, active) in [
            ([0, 1], 1),
            ([1, 1], 1),
            ([1, 6], 1),
            ([1, 2], 2),
            ([1, 3], 1),
            ([1, 2], 1),
        ] {
            let io = Script::default();
            io.inventory(&slots, active);
            io.reply(&[3, 0]);
            assert!(
                activate_profile(
                    Protocol {
                        io: &io,
                        pid: 0x00e9
                    },
                    5,
                    2,
                    |_, _, _| Ok(())
                )
                .is_err()
            );
            assert!(
                io.sends
                    .borrow()
                    .iter()
                    .all(|p| p.len() == 8 && p[5] >= 0x80)
            );
        }
    }

    #[test]
    fn bluetooth_profile_ack_cannot_replace_readback_or_trigger_retry() {
        let io = Script::default();
        io.inventory(&[1, 2], 1);
        io.reply(&[0, 0]);
        io.reply(&[2]);
        io.reply(&[1]);
        assert!(
            activate_profile(
                Protocol {
                    io: &io,
                    pid: 0x00e9
                },
                5,
                2,
                |_, _, _| Ok(())
            )
            .is_err()
        );
        assert_eq!(io.sends.borrow().len(), 8);
    }

    #[test]
    fn pod_reads_one_big_endian_frame_and_never_writes() {
        let io = Script::default();
        io.replies
            .borrow_mut()
            .push_back(vec![0xff, 0, 0, 1, 0, 0, 0, 2, 128]);
        assert_eq!(read(&io, POD).unwrap(), Value::ChargeLevel(50));
        assert!(write(&io, POD, Value::Brightness(1)).is_err());
        assert!(write(&io, CUSHION, Value::ChargeLevel(1)).is_err());
        assert!(read(&io, 0).is_err());
        assert_eq!(io.sends.borrow().len(), 1);
        assert_eq!(io.sends.borrow()[0][1..], [0, 0, 0, 5, 0x81, 0, 0]);
    }

    #[test]
    fn cushion_uses_discovered_region_and_split_global_write() {
        let io = Script::default();
        io.replies.borrow_mut().extend([
            vec![0xff, 1, 0, 0, 0, 0, 0, 2],
            vec![0xc4],
            vec![0xff, 1, 0, 0, 0, 0, 0, 2],
            vec![95],
            vec![0xff, 0, 0, 0, 0, 0, 0, 2],
        ]);
        assert_eq!(read(&io, CUSHION).unwrap(), Value::Brightness(95));
        write(&io, CUSHION, Value::Brightness(207)).unwrap();
        let sent = io.sends.borrow();
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0][1..], [0, 0, 0, 16, 128, 0, 1]);
        assert_eq!(sent[1][1..], [0, 0, 0, 16, 133, 1, 4]);
        assert_eq!(sent[2][1..], [1, 0, 0, 16, 5, 1, 0]);
        assert_eq!(sent[3], [207]);
    }

    #[test]
    fn lighting_handoff_skips_the_remaining_cushion_transfers() {
        for after_header in [false, true] {
            let blocked = Arc::<AtomicBool>::default();
            let io = Script {
                handoff: after_header.then(|| blocked.clone()),
                ..Default::default()
            };
            io.reply(&[4]);
            io.reply(&[95]);
            let result = crate::catalog::scenes::with_management(&blocked, || {
                assert_eq!(read(&io, CUSHION)?, Value::Brightness(95));
                if !after_header {
                    blocked.store(true, Ordering::Release);
                }
                write(&io, CUSHION, Value::Brightness(207))
            });
            assert_eq!(io.sends.borrow().len(), 2 + usize::from(after_header));
            assert_eq!(
                result.unwrap_err().to_string(),
                crate::catalog::scenes::MANAGEMENT_DISABLED
            );
            assert_eq!(io.stream().ready().is_ok(), !after_header);
        }
    }

    #[test]
    fn global_brightness_needs_uniform_distinct_regions() {
        for (region, raw, expected) in [
            (5, 95, Some(Value::Brightness(95))),
            (5, 90, None),
            (4, 95, None),
        ] {
            let io = Script::default();
            io.replies.borrow_mut().extend([
                vec![0xff, 2, 0, 0, 0, 0, 0, 2],
                vec![0xc4, region],
                vec![0xff, 1, 0, 0, 0, 0, 0, 2],
                vec![95],
                vec![0xff, 1, 0, 0, 0, 0, 0, 2],
                vec![raw],
            ]);
            assert_eq!(read(&io, CUSHION).ok(), expected);
            assert_eq!(io.sends.borrow().len(), if region == 4 { 2 } else { 3 });
        }
    }

    #[test]
    fn rejects_stale_malformed_and_failed_replies() {
        let io = Script::default();
        for packet in [
            vec![0xfe, 0, 0, 1, 0, 0, 0, 2, 128],
            vec![0xff, 0, 0, 1, 0, 0, 0, 3, 128],
            vec![0xff, 1, 0, 0, 0, 0, 0, 2, 128],
            vec![0xff, 0, 0, 1, 0, 0, 0, 2],
            vec![],
        ] {
            io.replies.borrow_mut().push_back(packet);
            assert!(read(&io, POD).is_err());
        }
        for frame in [vec![0x80], vec![1, 2]] {
            let io = Script::default();
            io.replies
                .borrow_mut()
                .extend([vec![0xff, 1, 0, 0, 0, 0, 0, 2], frame]);
            assert!(read(&io, CUSHION).is_err());
        }
        let io = Script::default();
        io.replies
            .borrow_mut()
            .push_back(vec![0xff, 0, 0, 0, 0, 0, 0, 1]);
        assert!(write(&io, CUSHION, Value::Brightness(42)).is_err());
        assert_eq!(io.sends.borrow().len(), 2);
    }
}
