//! Synapse extended firmware reads. The logical device and receiver GETs
//! return major/minor/internal/reserved. Each audio transport handles its
//! own wire format and addressing.
use super::{headset_receiver, layout, modern, single_chair, valkyrie};
use crate::{catalog::power::clio, link::Link};
use anyhow::{Context, Result, ensure};

fn numbered_device(pid: u16) -> bool {
    valkyrie(pid)
        || clio(pid)
        || layout(pid).is_some_and(|l| l.speaker_report())
        || matches!(pid, 0x56a | 0x56f | 0x58e | 0x5a6 | 0x5b6 | 0xf66)
}

fn numbered_dongle(pid: u16) -> bool {
    // Only the BlackShark V3 X and Clio X modules select the dock
    // command for these USB IDs. Barracuda V2 X uses only the device GET.
    matches!(pid, 0x57d | 0xa5b | 0x1021 | 0x5a2)
}

// Hammerhead publishes one versionDevice for its USB receiver. It has no
// separate versionDongle or comparable left/right earbud versions.
pub(in crate::catalog) fn receiver_listing(pid: u16) -> bool {
    modern::model(pid).is_some_and(modern::Model::receiver_listing)
}

pub(in crate::catalog) fn local_only(pid: u16) -> bool {
    modern::model(pid).is_some_and(|m| m.receiver_listing() || m.firmware_command().is_some())
}

pub(in crate::catalog) fn supported(pid: u16) -> bool {
    numbered_device(pid)
        || receiver_listing(pid)
        || modern::model(pid).and_then(modern::Model::firmware_command) == Some(0x87)
}

pub(in crate::catalog) fn dongle_supported(pid: u16) -> bool {
    numbered_dongle(pid)
        || modern::model(pid).and_then(modern::Model::firmware_command) == Some(0x93)
}

pub(super) fn allowed(pid: u16, packet: &[u8; 90]) -> bool {
    let valid = match packet[5..8] {
        [4, 0, 0x87] => numbered_device(pid),
        [4, 0, 0x93] => numbered_dongle(pid),
        [1, 0, 0xb8] => clio(pid),
        _ => false,
    };
    valid && packet[8..88].iter().all(|&b| b == 0)
}

fn version(link: &mut Link, command: u8) -> Result<[u8; 4]> {
    let reply = link.request(0x1f, 0, command, 4, &[])?;
    // The Nommo V2 Pro also returns a ten-byte composite report. The
    // Synapse 1370 decoder reads major/minor/internal/reserved at 0..4,
    // matching versionDevice 1.6.1.0 on the captured unit. The other
    // six bytes have no confirmed component identity.
    let reply = if (link.pid, command, reply.len()) == (super::v2::PRO, 0x87, 10) {
        &reply[..4]
    } else {
        reply.as_slice()
    };
    let value: [u8; 4] = reply
        .try_into()
        .ok()
        .context("Invalid audio firmware reply")?;
    ensure!(
        value != [0; 4] && value != [0xff; 4],
        "Missing audio firmware version"
    );
    Ok(value)
}

pub(in crate::catalog) fn read(link: &mut Link) -> Result<[u8; 4]> {
    ensure!(supported(link.pid), "Unsupported audio firmware query");
    ensure!(
        !local_only(link.pid) || link.io.paired_receiver().is_none(),
        "Unsupported connection"
    );
    if receiver_listing(link.pid) {
        return version(link, 0x93);
    }
    if headset_receiver(link.pid) || clio(link.pid) {
        ensure!(
            link.request(0x1f, 0, 0xb8, 1, &[])? == [1],
            "No connected audio device"
        );
    } else if link.pid == 0xf66 {
        ensure!(
            single_chair(&link.request(0x1f, 0, 0xbf, 80, &[])?),
            "No single connected chair"
        );
    }
    version(link, 0x87)
}

pub(in crate::catalog) fn read_dongle(link: &mut Link) -> Result<[u8; 4]> {
    ensure!(
        dongle_supported(link.pid) && link.io.paired_receiver().is_none(),
        "Unsupported audio receiver query"
    );
    version(link, 0x93)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{ReadOnly, Transport};
    use std::collections::VecDeque;

    struct Script {
        layout: super::super::Layout,
        steps: VecDeque<([u8; 3], Vec<u8>)>,
        reply: [u8; 91],
    }

    impl Transport for Script {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            let (header, data) = self.steps.pop_front().expect("Unexpected request");
            let wire = &mut self.reply;
            *wire = self.layout.encode(packet)?;
            let end = self.layout.size - 2;
            assert_eq!(&wire[..6], &[self.layout.id, 0, 31, 0, 0, 0]);
            assert_eq!(wire[6..9], header);
            assert!(wire[9..end].iter().all(|&b| b == 0));
            let start = 1 + self.layout.checksum_start;
            assert_eq!(wire[end], super::super::xor(&wire[start..end]));
            wire[1] = 2;
            wire[6] = data.len() as u8;
            wire[9..9 + data.len()].copy_from_slice(&data);
            wire[end] = super::super::xor(&wire[start..end]);
            Ok(())
        }

        fn recv(&mut self) -> Result<[u8; 90]> {
            self.layout.decode(&self.reply[..self.layout.size])
        }
    }

    fn link(pid: u16, steps: &[([u8; 3], &[u8])]) -> Link {
        let script = Script {
            layout: layout(pid).unwrap(),
            steps: steps.iter().map(|(h, d)| (*h, d.to_vec())).collect(),
            reply: [0; 91],
        };
        Link {
            pid,
            io: Box::new(ReadOnly(Box::new(script))),
        }
    }

    #[test]
    fn nommo_pro_extended_reply_reports_only_the_main_firmware() {
        // https://github.com/aderiz/nommo-mac/blob/main/docs/PROTOCOL.md
        let data = [1, 6, 1, 0, 1, 5, 1, 0, 1, 1];
        let mut full = link(0x55a, &[([4, 0, 0x87], &data)]);
        assert_eq!(read(&mut full).unwrap(), [1, 6, 1, 0]);
        for pid in [0x54a, 0x55c, 0x55e] {
            assert!(read(&mut link(pid, &[([4, 0, 0x87], &data)])).is_err());
        }
        for n in 5..10 {
            assert!(read(&mut link(0x55a, &[([4, 0, 0x87], &data[..n])])).is_err());
        }
        let mut empty = data;
        empty[..4].fill(0);
        assert!(read(&mut link(0x55a, &[([4, 0, 0x87], &empty)])).is_err());
    }

    #[test]
    fn numbered_audio_reads_only_live_device_firmware() {
        let device = [0, 3, 1, 0];
        for pid in [
            0x532, 0x548, 0x54a, 0x55a, 0x55c, 0x55e, 0x5a3, 0x56a, 0x56f, 0x58e, 0x5a6, 0x570,
            0x5a2, 0x5b6, 0x57c, 0x57d, 0xa54, 0xa5b, 0x1021, 0x1022, 0x5b2, 0x5b3, 0x5a4, 0xf66,
        ] {
            assert!(supported(pid));
            let mut steps = vec![];
            match pid {
                0x57d | 0xa5b | 0x1021 | 0x5b2 | 0x570 | 0x5a2 => {
                    steps.push(([1, 0, 0xb8], &[1][..]));
                }
                0xf66 => steps.push(([80, 0, 0xbf], &[1, 1, 15, 100][..])),
                _ => {}
            }
            steps.push(([4, 0, 0x87], &device));
            assert_eq!(read(&mut link(pid, &steps)).unwrap(), device);
            if matches!(pid, 0x57d | 0xa5b | 0x1021 | 0x5a2) {
                let dock = [1, 5, 2, 1];
                let mut receiver = link(pid, &[([4, 0, 0x93], &dock)]);
                assert_eq!(read_dongle(&mut receiver).unwrap(), dock);
            } else {
                assert!(read_dongle(&mut link(pid, &[])).is_err());
            }
        }
    }

    #[test]
    fn unsupported_offline_or_incomplete_audio_versions_stay_unknown() {
        for pid in [0x577, 0x56c, 0x588] {
            assert!(read(&mut link(pid, &[])).is_err());
        }
        for data in [&[0][..], &[2], &[], &[1, 0]] {
            assert!(read(&mut link(0x57d, &[([1, 0, 0xb8], data)])).is_err());
        }
        for data in [&[0][..], &[1, 0, 15, 100], &[1, 1, 0, 0], &[2, 1, 15, 100]] {
            assert!(read(&mut link(0xf66, &[([80, 0, 0xbf], data)])).is_err());
        }
        for data in [&[0; 4][..], &[0xff; 4], &[1, 2, 3], &[1, 2, 3, 4, 5]] {
            assert!(read(&mut link(0x55a, &[([4, 0, 0x87], data)])).is_err());
            assert!(read_dongle(&mut link(0x57d, &[([4, 0, 0x93], data)])).is_err());
        }
    }

    #[test]
    fn audio_version_allowlist_rejects_probes_writes_and_extra_arguments() {
        let mut packet = [0; 90];
        packet[1] = 31;
        for header in [[0, 0, 0x87], [4, 0, 7], [4, 0, 0x13], [4, 0, 0x93]] {
            packet[5..8].copy_from_slice(&header);
            assert!(layout(0x57c).unwrap().encode(&packet).is_err());
        }
        packet[5..8].copy_from_slice(&[4, 0, 0x87]);
        assert!(layout(0x577).unwrap().encode(&packet).is_err());
        packet[8] = 1;
        assert!(layout(0x57c).unwrap().encode(&packet).is_err());
        packet[7] = 0x93;
        assert!(layout(0x57d).unwrap().encode(&packet).is_err());
    }
}
