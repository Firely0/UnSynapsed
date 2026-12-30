//! Freyja and Soma Sensa HD both use their product ID for the USB
//! receiver. Bluetooth and the Pro chair have different transports.
use super::{Installed, Link, Version, standard};
use anyhow::{Context, Result, ensure};

pub(super) fn supported(pid: u16) -> bool {
    matches!(pid, 0x0f45 | 0x0f6d)
}

pub(super) fn read(link: &mut Link) -> Result<Installed> {
    ensure!(
        supported(link.pid) && link.io.paired_receiver().is_none(),
        "Unsupported connection"
    );
    // Synapse products 3909 and 3949 use rzDevice25, USB interface 0.
    // Their firmware check starts with the local receiver GET. A missing
    // or malformed receiver reply cannot identify an active seat.
    let receiver =
        Version::reported(standard(link, 0, 0x93)?).context("No usable firmware version")?;
    // getPowerOnStatusCommon uses successful device edition (00/86),
    // distinct from dock edition (00/BC). Accept edition zero. A sleeping
    // or disconnected seat does not invalidate the receiver reading.
    let device = match link.request(1, 0, 0x86, 3, &[]).as_deref() {
        Ok(edition) if edition.len() == 3 && edition != [255; 3] => {
            standard(link, 2, 0x87).ok().and_then(Version::reported)
        }
        _ => None,
    };
    Ok(Installed {
        receiver: Some(receiver),
        device,
        stream: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{PRODUCTS, Target, protocol, query};
    use super::*;
    use crate::link::{ReadOnly, Transport};
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    #[derive(Clone, Copy)]
    enum Fault {
        Disconnect,
        WrongEndpoint,
        WrongCommand,
        BadChecksum,
        Short,
        Long,
        Empty,
        Missing,
    }
    struct Trace {
        fault: Option<(u8, Fault)>,
        last: u8,
        sent: Arc<AtomicU8>,
    }
    impl Transport for Trace {
        fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
            let tx = cmd[1];
            assert_eq!(
                &cmd[5..8],
                &[[4, 0, 0x93], [3, 0, 0x86], [4, 0, 0x87]][usize::from(tx)]
            );
            assert!(cmd[8..88].iter().all(|&b| b == 0));
            let before = self.sent.fetch_or(1 << tx, Ordering::Relaxed);
            assert!(before == (1 << tx) - 1 || before == (2 << tx) - 1);
            self.last = tx;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let tx = self.last;
            let mut reply = [0; 90];
            reply[..2].copy_from_slice(&[2, tx]);
            let bytes = match tx {
                0 => &[4, 0, 0x93, 3, 1, 5, 0][..],
                1 => &[3, 0, 0x86, 0, 0, 0],
                2 => &[4, 0, 0x87, 1, 9, 0, 2],
                _ => unreachable!(),
            };
            reply[5..5 + bytes.len()].copy_from_slice(bytes);
            if let Some((_, fault)) = self.fault.filter(|(i, _)| *i == tx) {
                match fault {
                    Fault::Disconnect => anyhow::bail!("Disconnected"),
                    Fault::WrongEndpoint => reply[1] |= 0xe0,
                    Fault::WrongCommand => reply[7] ^= 1,
                    Fault::BadChecksum => reply[88] = 1,
                    Fault::Short => reply[5] -= 1,
                    Fault::Long => reply[5] += 1,
                    Fault::Empty => reply[8..12].fill(0),
                    Fault::Missing => reply[8..12].fill(255),
                }
            }
            reply[88] ^= reply[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(reply)
        }
    }

    fn simulate(pid: u16, fault: Option<(u8, Fault)>, expected: u8) -> Result<Installed> {
        let sent = Arc::new(AtomicU8::new(0));
        let mut usb = Link {
            pid,
            io: Box::new(ReadOnly(Box::new(Trace {
                fault,
                last: 0,
                sent: sent.clone(),
            }))),
        };
        let protocol = protocol(&PRODUCTS[&pid]).unwrap();
        assert!(query(&mut usb, protocol, Some(0xa4)).is_err());
        assert_eq!(sent.load(Ordering::Relaxed), 0);
        let result = query(&mut usb, protocol, None);
        assert_eq!(sent.load(Ordering::Relaxed), expected);
        result
    }

    #[test]
    fn usb_receiver_and_awake_seat_are_measured_independently() -> Result<()> {
        for pid in [0x0f45, 0x0f6d] {
            let direct = Target { pid, via: None };
            assert!(direct.readable() && direct.has_receiver());
            assert!(direct.read(&[pid + 1], &Default::default()).is_err());
            assert!(
                !Target {
                    pid,
                    via: Some(0xa4)
                }
                .readable()
            );
            assert!(
                !Target {
                    pid: pid + 1,
                    via: None
                }
                .readable()
            );
            let both = simulate(pid, None, 0b111)?;
            assert_eq!(both.receiver, Some(Version([3, 1, 5, 0])));
            assert_eq!(both.device, Some(Version([1, 9, 0, 2])));
            for fault in [
                Fault::Disconnect,
                Fault::WrongEndpoint,
                Fault::WrongCommand,
                Fault::BadChecksum,
                Fault::Short,
                Fault::Long,
                Fault::Missing,
                Fault::Empty,
            ] {
                assert!(simulate(pid, Some((0, fault)), 0b001).is_err());
                if !matches!(fault, Fault::Empty) {
                    let inactive = simulate(pid, Some((1, fault)), 0b011)?;
                    assert_eq!(inactive.receiver, both.receiver);
                    assert_eq!(inactive.device, None);
                }
                let missing = simulate(pid, Some((2, fault)), 0b111)?;
                assert_eq!(missing.receiver, both.receiver);
                assert_eq!(missing.device, None);
            }
        }
        Ok(())
    }
}
