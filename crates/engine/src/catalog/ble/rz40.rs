//! Kraken Kitty V3 BT, product 05A4 with PnP ID 05AA. Its rzDevice40Ble
//! service uses the same UUIDs as Rz30, but each of these four queries
//! fits in one notification, including its own header and checksum.

use super::{Channel, accessory::transaction};
use crate::catalog::{Battery, Charge, firmware::Version};
use anyhow::{Context, Result, bail, ensure};

fn xor(data: &[u8]) -> u8 {
    data.iter().fold(0, |sum, b| sum ^ b)
}

fn query<const N: usize>(io: &dyn Channel, [class, op]: [u8; 2]) -> Result<[u8; N]> {
    let _limit = super::deadline::exchange();
    let len = match (class, op) {
        (0, 0x86 | 0x87) | (7, 0x80) => 0,
        (7, 0x84) => 2, // battery zero and padding
        _ => bail!("Unsupported Bluetooth control"),
    };
    // Device type 3 in the upper bits, five bits for the sequence.
    let tx = 0x60 | transaction();
    let mut request = [0, tx, 0, 0, 0, len, class, op, 0, 0, 0, 0];
    let end = 8 + usize::from(len);
    request[end] = xor(&request[2..end]);
    io.send(&request[..end + 2])?;
    for _ in 0..4 {
        let reply = io.receive()?;
        ensure!(reply.len() >= 10, "Invalid Bluetooth response length");
        let size = usize::from(u16::from_be_bytes([reply[4], reply[5]]));
        let end = 8 + size;
        ensure!(
            reply.len() == end + 2
                && reply[2..4] == [0, 0]
                && reply[end] == xor(&reply[2..end])
                && reply[end + 1] == 0,
            "Unexpected Bluetooth headset response"
        );
        if reply[0] == 10 {
            continue; // unsolicited headset event
        }
        ensure!(
            reply[0] == 2 && reply[1] == tx && reply[6..8] == [class, op],
            "Unexpected Bluetooth headset response"
        );
        return reply[8..end]
            .try_into()
            .ok()
            .context("Unexpected Bluetooth headset response");
    }
    bail!("No Bluetooth reply")
}

fn checked<T>(io: &dyn Channel, read: impl FnOnce() -> Result<T>) -> Result<T> {
    let edition: [u8; 3] = query(io, [0, 0x86])?;
    ensure!(
        matches!(edition[1], 0 | 128 | 129),
        "Unknown headset edition"
    );
    let result = read()?;
    ensure!(
        query::<3>(io, [0, 0x86])? == edition,
        "Headset changed. Read the controls again."
    );
    Ok(result)
}

pub(super) fn battery(io: &dyn Channel) -> Result<Battery> {
    battery_while(io, &mut || true)
}

pub(super) fn battery_while(
    io: &dyn Channel,
    proceed: &mut dyn FnMut() -> bool,
) -> Result<Battery> {
    ensure!(proceed(), "Bluetooth accessory is busy");
    checked(io, || {
        ensure!(proceed(), "Bluetooth accessory is busy");
        let [id, level] = query(io, [7, 0x80])?;
        ensure!(
            id == 0 && level <= 100,
            "Invalid headset battery percentage"
        );
        ensure!(proceed(), "Bluetooth accessory is busy");
        let charge = match query::<2>(io, [7, 0x84]) {
            Ok(status) => {
                ensure!(status[0] == id, "Invalid headset battery");
                Charge::from_report(&status)
            }
            Err(_) => Charge::Unavailable,
        };
        ensure!(proceed(), "Bluetooth accessory is busy");
        Ok((level, charge))
    })
}

pub(super) fn firmware(io: &dyn Channel) -> Result<[u8; 4]> {
    checked(io, || {
        let bytes = query(io, [0, 0x87])?;
        ensure!(
            Version::reported(bytes).is_some(),
            "Invalid audio firmware reply"
        );
        Ok(bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::super::Stream;
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    // Independent request bytes from the 05A4 device40 command table.
    // Patch only the sequence in replies so these also run in parallel.
    struct Headset {
        stream: Stream,
        script: RefCell<VecDeque<(u8, Vec<u8>)>>,
        answers: RefCell<VecDeque<Vec<u8>>>,
        corrupt: Option<usize>,
    }

    impl Headset {
        fn new(script: &[(u8, &[u8])]) -> Self {
            Self {
                stream: Stream::default(),
                script: RefCell::new(script.iter().map(|(op, b)| (*op, b.to_vec())).collect()),
                answers: Default::default(),
                corrupt: None,
            }
        }
    }
    impl Channel for Headset {
        fn stream(&self) -> &Stream {
            &self.stream
        }

        fn transmit(&self, data: &[u8]) -> Result<()> {
            let (op, payload) = self
                .script
                .borrow_mut()
                .pop_front()
                .expect("unexpected command");
            let tx = data[1];
            assert_eq!(tx >> 5, 3);
            match op {
                0x86 => assert_eq!(data, [0, tx, 0, 0, 0, 0, 0, 0x86, 0x86, 0]),
                0x87 => assert_eq!(data, [0, tx, 0, 0, 0, 0, 0, 0x87, 0x87, 0]),
                0x80 => assert_eq!(data, [0, tx, 0, 0, 0, 0, 7, 0x80, 0x87, 0]),
                0x84 => assert_eq!(data, [0, tx, 0, 0, 0, 2, 7, 0x84, 0, 0, 0x81, 0]),
                _ => unreachable!(),
            }
            if payload.is_empty() {
                return Ok(());
            }
            let mut frame = vec![2, tx, 0, 0, 0, payload.len() as u8, data[6], op];
            frame.extend(payload);
            let sum = xor(&frame[2..]);
            frame.extend([sum, 0]);
            if let Some(i) = self.corrupt {
                frame[i] ^= 1;
            }
            self.answers.borrow_mut().push_back(frame);
            Ok(())
        }
        fn next_packet(&self) -> Result<Vec<u8>> {
            self.answers
                .borrow_mut()
                .pop_front()
                .context("headset asleep")
        }
    }

    #[test]
    fn single_battery_is_a_percentage_and_identity_brackets_each_read() {
        for (variant, level, status, charge) in [
            (0, 0, 0, Charge::Known(false)),
            (128, 73, 4, Charge::Fast),
            (129, 100, 6, Charge::Limited),
        ] {
            let ed = &[0, variant, 12];
            let io = Headset::new(&[
                (0x86, ed),
                (0x80, &[0, level]),
                (0x84, &[0, status]),
                (0x86, ed),
            ]);
            io.answers
                .borrow_mut()
                .push_back(vec![10, 0, 0, 0, 0, 1, 7, 0x80, 50, 0xb4, 0]);
            assert_eq!(battery(&io).unwrap(), (level, charge));
            assert!(io.script.borrow().is_empty());
            let io = Headset::new(&[(0x86, ed), (0x87, &[2, 0, 7, 0]), (0x86, ed)]);
            assert_eq!(firmware(&io).unwrap(), [2, 0, 7, 0]);
            assert!(io.script.borrow().is_empty());
        }
    }

    #[test]
    fn foreground_work_can_interrupt_only_between_headset_commands() {
        for permitted in 0..4 {
            let first = [0, 0, 3];
            let io = Headset::new(&[
                (0x86, &first),
                (0x80, &[0, 82]),
                (0x84, &[0, 1]),
                (0x86, &first),
            ]);
            assert!(battery_while(&io, &mut || 4 - io.script.borrow().len() < permitted).is_err());
            assert_eq!(io.script.borrow().len(), 4 - permitted);
            assert!(io.answers.borrow().is_empty());
            assert!(io.stream().ready().is_ok());
        }
    }

    #[test]
    fn stops_on_sleep_wrong_edition_changed_identity_or_invalid_values() {
        let ed = &[0, 128, 9];
        let io = Headset::new(&[(0x86, ed), (0x80, &[0, 81]), (0x84, &[]), (0x86, ed)]);
        assert_eq!(battery(&io).unwrap(), (81, Charge::Unavailable));
        for invalid in [&[][..], &[1, 44], &[0, 101], &[0, 255], &[0], &[0, 88, 32]] {
            assert!(battery(&Headset::new(&[(0x86, ed), (0x80, invalid)])).is_err());
        }
        assert!(battery(&Headset::new(&[(0x86, &[0, 130, 9])])).is_err());
        assert!(
            battery(&Headset::new(&[
                (0x86, ed),
                (0x80, &[0, 65]),
                (0x84, &[1, 0])
            ]))
            .is_err()
        );
        assert!(
            battery(&Headset::new(&[
                (0x86, ed),
                (0x80, &[0, 65]),
                (0x84, &[0, 1]),
                (0x86, &[0, 128, 10])
            ]))
            .is_err()
        );
        for invalid in [&[0; 4][..], &[255; 4], &[1, 2]] {
            assert!(firmware(&Headset::new(&[(0x86, ed), (0x87, invalid)])).is_err());
        }
    }

    #[test]
    fn bad_status_sequence_command_length_or_checksum_never_produces_a_value() {
        for i in 0..13 {
            let mut io = Headset::new(&[(0x86, &[0, 0, 9])]);
            io.corrupt = Some(i);
            assert!(query::<3>(&io, [0, 0x86]).is_err());
        }
    }
}
