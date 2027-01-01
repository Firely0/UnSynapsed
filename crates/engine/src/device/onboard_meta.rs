//! Naga V3 onboard profile inventory, labels and operating mode.
use super::*;
use ring::rand::{SecureRandom, SystemRandom};

const HEADER_LEN: usize = 250;
const CHUNK: usize = 64;
const NAME_START: usize = 16;
const NAME_END: usize = NAME_START + 100;
const KEY_LEN: usize = NAME_END.next_multiple_of(CHUNK);

fn profile_ids(max: u8, count: u8, data: &[u8]) -> Result<Vec<u8>> {
    // This firmware reports [capacity, id, ...] even with a single profile.
    // Only 05/80 reports the number of occupied slots. Never infer occupancy
    // from settings reads, which also succeed for unallocated slots.
    ensure!(
        max == 5 && (1..=max).contains(&count) && data.first() == Some(&max),
        "Unexpected onboard profile inventory"
    );
    let end = usize::from(count) + 1;
    let mut ids = data
        .get(1..end)
        .context("Short onboard profile list")?
        .to_vec();
    ids.sort_unstable();
    ensure!(
        ids[0] == 1
            && ids.iter().all(|&id| id <= max)
            && ids.windows(2).all(|pair| pair[0] != pair[1])
            && data[end..].iter().all(|&b| b == 0),
        "Inconsistent onboard profile IDs"
    );
    Ok(ids)
}

pub(crate) fn new_header(name: &str) -> Result<[u8; HEADER_LEN]> {
    ensure!(
        !name.trim().is_empty()
            && !name.chars().any(char::is_control)
            && name.len() < NAME_END - NAME_START,
        "Use an onboard profile name of 1–99 UTF-8 bytes without control characters"
    );
    // A fresh UUIDv4 in Windows GUID byte order. The 100-byte UTF-8 name
    // includes its terminator. Leave the owner and mapping cache hash empty.
    let mut data = [0; HEADER_LEN];
    SystemRandom::new()
        .fill(&mut data[..16])
        .map_err(|_| anyhow::anyhow!("Could not generate a profile ID"))?;
    data[7] = (data[7] & 0x0f) | 0x40;
    data[8] = (data[8] & 0x3f) | 0x80;
    data[NAME_START..NAME_START + name.len()].copy_from_slice(name.as_bytes());
    Ok(data)
}

pub(crate) fn profile_name(header: &[u8]) -> Result<String> {
    let bytes = header
        .get(NAME_START..NAME_END)
        .context("Short onboard profile metadata")?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let name = std::str::from_utf8(&bytes[..end]).context("Invalid onboard profile name")?;
    ensure!(
        !name.trim().is_empty() && !name.chars().any(char::is_control),
        "Missing or invalid onboard profile name"
    );
    Ok(name.to_owned())
}

fn header_key(id: u8, data: &[u8]) -> Result<Slot> {
    Ok(Slot {
        id,
        label: profile_name(data)?,
        identity: Some(data[..16].try_into()?),
    })
}

impl Link {
    pub fn mouse_key(&mut self, id: u8) -> Result<Slot> {
        if id == 1 {
            return Ok(Slot::named(id, "Default"));
        }
        ensure!((2..=5).contains(&id), "Invalid named profile slot");
        header_key(id, &self.read_profile_identity(MOUSE, id)?)
    }

    pub(super) fn verify_mouse_key(&mut self, key: &Slot) -> Result<()> {
        ensure!(
            self.mouse_key(key.id)? == *key,
            "Onboard profile was replaced. Refresh the mouse"
        );
        Ok(())
    }

    pub fn onboard_ids(&mut self) -> Result<Vec<u8>> {
        let [max] = self.get(5, 10, 1, &[])?[..] else {
            bail!("Missing onboard profile capacity");
        };
        let [count] = self.get(5, 0, 1, &[])?[..] else {
            bail!("Missing onboard profile count");
        };
        profile_ids(max, count, &self.get(5, 1, 80, &[])?)
    }

    // The GUID and the entire UTF-8 name fit in the first two pages.
    // Always request both full pages, even for a short name.
    pub(crate) fn read_profile_identity(&mut self, tx: u8, slot: u8) -> Result<[u8; KEY_LEN]> {
        self.read_profile_pages(tx, slot)
    }

    // Installation must verify the owner and mapping cache bytes too.
    pub(crate) fn read_profile_header(&mut self, tx: u8, slot: u8) -> Result<[u8; HEADER_LEN]> {
        self.read_profile_pages(tx, slot)
    }

    fn read_profile_pages<const N: usize>(&mut self, tx: u8, slot: u8) -> Result<[u8; N]> {
        let mut header = [0; N];
        for (i, bytes) in header.chunks_mut(CHUNK).enumerate() {
            let [hi, lo] = ((i * CHUNK) as u16).to_be_bytes();
            let len = 5 + bytes.len();
            // The slot and offset must echo. The length field is zero on
            // requests and may be filled by the mouse on replies.
            let reply = self.request(tx, 5, 0x88, len as u8, &[slot, hi, lo])?;
            bytes.copy_from_slice(
                reply
                    .get(5..len)
                    .context("Short onboard profile metadata")?,
            );
        }
        Ok(header)
    }

    pub(crate) fn onboard_name(&mut self, slot: u8) -> Result<String> {
        Ok(self.mouse_key(slot)?.label)
    }

    fn check_profile_target(&mut self, active: u8) -> Result<()> {
        self.verify()?;
        ensure!(self.slot()? == active, "The active onboard profile changed");
        Ok(())
    }

    pub(crate) fn create_onboard(&mut self, slot: u8, name: &str, active: u8) -> Result<Slot> {
        ensure!((2..=5).contains(&slot), "Choose an empty slot from 2 to 5");
        let header = new_header(name)?;
        self.check_profile_target(active)?;
        let mut ids = self.onboard_ids()?;
        ensure!(
            ids.contains(&active) && !ids.contains(&slot),
            "Slot {slot} is occupied or the active profile is unavailable"
        );
        ensure!(
            self.onboard_ids()? == ids,
            "Onboard profiles changed before creation"
        );
        self.check_profile_target(active)?;
        // A missing ACK does not prove that allocation failed. Never repeat
        // a create, write through an ambiguous result or delete on failure.
        self.set(5, 2, 1, &[slot]).with_context(|| {
            format!("Could not confirm creation. Inspect onboard slot {slot} before retrying")
        })?;
        ids.push(slot);
        ids.sort_unstable();
        let write = (|| -> Result<Slot> {
            self.confirm(
                |link| Ok(link.onboard_ids()? == ids),
                "Onboard profile allocation",
            )?;
            for (i, bytes) in header.chunks(CHUNK).enumerate() {
                if i != 0 {
                    ensure!(
                        self.onboard_ids()? == ids,
                        "Onboard profile inventory changed"
                    );
                }
                self.check_profile_target(active)?;
                let mut packet = vec![slot];
                packet.extend(((i * CHUNK) as u16).to_be_bytes());
                packet.extend((HEADER_LEN as u16).to_be_bytes());
                packet.extend(bytes);
                self.set(5, 8, packet.len() as u8, &packet)?;
            }
            self.check_profile_target(active)?;
            ensure!(
                self.onboard_ids()? == ids,
                "Onboard profile inventory changed"
            );
            ensure!(
                self.read_profile_header(MOUSE, slot)? == header,
                "Onboard profile metadata did not match"
            );
            header_key(slot, &header)
        })();
        write.with_context(|| {
            format!("Onboard slot {slot} may be incomplete. Inspect it before retrying")
        })
    }

    pub fn onboard_mode(&mut self) -> Result<u8> {
        let [mode @ (0 | 3), 0] = self.get(0, 4, 2, &[])?[..] else {
            bail!("Expected normal or driver mode on the mouse");
        };
        Ok(mode)
    }

    pub(super) fn set_onboard_mode(&mut self, mode: u8, active: u8, key: &Slot) -> Result<()> {
        ensure!(matches!(mode, 0 | 3), "Unsupported mouse mode");
        self.check_profile_target(active)?;
        if self.onboard_mode()? == mode {
            return Ok(());
        }
        self.verify_mouse_key(key)?;
        self.check_profile_target(active)?;
        self.set(0, 4, 2, &[mode, 0])?;
        self.confirm(|link| Ok(link.onboard_mode()? == mode), "Mouse mode")?;
        self.verify()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;

    #[test]
    fn capacity_is_not_the_number_of_saved_profiles() {
        assert_eq!(profile_ids(5, 1, &[5, 1]).unwrap(), [1]);
        assert_eq!(profile_ids(5, 3, &[5, 1, 5, 2, 0, 0]).unwrap(), [1, 2, 5]);
        for data in [
            &[5, 1][..],
            &[5, 1, 1],
            &[5, 1, 6],
            &[5, 0, 1],
            &[5, 2, 3],
            &[5, 1, 2, 3],
            &[2, 1, 2],
        ] {
            assert!(profile_ids(5, 2, data).is_err(), "{data:?}");
        }
    }

    #[test]
    fn names_use_terminated_utf8_and_leave_owner_and_cache_empty() {
        let name = format!("{}猫", "a".repeat(96));
        let header = new_header(&name).unwrap();
        assert_eq!(profile_name(&header).unwrap(), name);
        assert_eq!(header[7] >> 4, 4);
        assert_eq!(header[8] >> 6, 2);
        assert!(header[115..].iter().all(|&v| v == 0));
        assert!(new_header(&format!("{name}a")).is_err());
        assert!(new_header("a\0b").is_err());
        assert!(new_header(" ").is_err());
    }

    struct Mouse<F> {
        reply: [u8; 90],
        mode: u8,
        lose_ack: bool,
        metadata: Option<Vec<u8>>,
        page: F,
    }

    impl<F: FnMut(&mut [u8; 90])> Transport for Mouse<F> {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            let body = &data[8..8 + usize::from(data[5])];
            let response = match (data[6], data[7]) {
                (4, 0x85) => vec![0, 6, 64, 6, 64, 0, 0],
                (5, 0x84) => vec![1],
                (5, 0x8a) => vec![5],
                (5, 0x80) => vec![if self.metadata.is_some() { 2 } else { 1 }],
                (5, 0x81) if self.metadata.is_some() => vec![5, 1, 3],
                (5, 0x81) => vec![5, 1],
                (5, 2) => {
                    assert_eq!(body, [3]);
                    assert!(
                        self.metadata.replace(Vec::new()).is_none(),
                        "Duplicate allocation"
                    );
                    ensure!(!self.lose_ack, "Lost allocation ACK");
                    body.to_vec()
                }
                (5, 8 | 0x88) => {
                    assert!(!self.lose_ack, "Continued after ambiguous allocation");
                    let metadata = self.metadata.as_mut().unwrap();
                    assert_eq!(body[0], 3);
                    let offset = usize::from(word(body, 1)?);
                    assert!(matches!(offset, 0 | 64 | 128 | 192));
                    assert_eq!(body.len(), if offset == 192 { 63 } else { 69 });
                    if data[7] == 8 {
                        assert_eq!(word(body, 3)?, 250);
                        assert_eq!(offset, metadata.len());
                        metadata.extend_from_slice(&body[5..]);
                    } else {
                        assert_eq!(word(body, 3)?, 0);
                    }
                    let mut reply = body.to_vec();
                    reply[5..].copy_from_slice(&metadata[offset..offset + body.len() - 5]);
                    reply
                }
                (0, 0x84) => vec![self.mode, 0],
                (0, 4) => {
                    assert_eq!(body, [0, 0]);
                    assert_eq!(self.mode, 3);
                    self.mode = 0;
                    body.to_vec()
                }
                _ => panic!("Unexpected command {:?}", &data[5..8]),
            };
            self.reply = *data;
            self.reply[0] = 2;
            self.reply[5] = response.len() as u8;
            self.reply[8..8 + response.len()].copy_from_slice(&response);
            if data[6..8] == [5, 0x88] {
                (self.page)(&mut self.reply);
            }
            self.reply[88] = self.reply[2..88].iter().fold(0, |x, y| x ^ y);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    fn mouse(lose_ack: bool) -> Link {
        scripted(lose_ack, None, |_| {})
    }

    fn scripted(
        lose_ack: bool,
        metadata: Option<Vec<u8>>,
        page: impl FnMut(&mut [u8; 90]) + 'static,
    ) -> Link {
        Link {
            pid: WIRED,
            io: Box::new(Mouse {
                reply: [0; 90],
                mode: 3,
                lose_ack,
                metadata,
                page,
            }),
        }
    }

    #[test]
    fn identity_reads_two_complete_pages_even_when_the_name_crosses_the_boundary() -> Result<()> {
        use std::{cell::RefCell, rc::Rc};
        let name = format!("{}猫{}猫", "a".repeat(47), "b".repeat(46));
        let header = new_header(&name)?;
        let pages = Rc::<RefCell<Vec<_>>>::default();
        let log = pages.clone();
        let mut link = scripted(false, Some(header.to_vec()), move |r| {
            log.borrow_mut().push((r[10], r[5]));
        });
        assert_eq!(link.mouse_key(1)?, Slot::named(1, "Default"));
        assert!(link.mouse_key(0).is_err());
        assert!(link.mouse_key(6).is_err());
        assert!(pages.borrow().is_empty());
        let mut key = link.mouse_key(3)?;
        assert_eq!(key.label, name);
        assert_eq!(key.identity.unwrap(), header[..16]);
        assert_eq!(*pages.borrow(), [(0, 69), (64, 69)]);
        key.label.replace_range(96.., "犬");
        assert!(link.verify_mouse_key(&key).is_err());
        assert_eq!(&pages.borrow()[2..], [(0, 69), (64, 69)]);
        Ok(())
    }

    #[test]
    fn neither_identity_page_can_be_short_misdirected_or_refused() -> Result<()> {
        let header = new_header("Work")?;
        for offset in [0, 64] {
            for field in [0, 5, 8, 9, 10] {
                let mut link = scripted(false, Some(header.to_vec()), move |r| {
                    if r[10] == offset {
                        // Status 3, one missing byte, wrong slot or wrong offset.
                        r[field] ^= 1;
                    }
                });
                assert!(link.mouse_key(3).is_err(), "{offset} {field}");
            }
        }
        assert!(profile_name(&header[..NAME_END - 1]).is_err());
        let mut bad = new_header(&"x".repeat(99))?;
        bad[NAME_END - 2] = 0xff;
        assert!(
            scripted(false, Some(bad.to_vec()), |_| {})
                .mouse_key(3)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn installation_rejects_a_mismatch_in_the_last_metadata_byte() {
        let mut link = scripted(false, None, |r| {
            if r[10] == 192 {
                r[8 + usize::from(r[5]) - 1] ^= 1;
            }
        });
        let error = link.create_onboard(3, "Work", 1).unwrap_err();
        assert!(format!("{error:#}").contains("metadata did not match"));
    }

    #[test]
    fn creation_checks_the_active_slot_and_verifies_the_entire_header() {
        let mut link = mouse(false);
        assert!(link.create_onboard(1, "No", 1).is_err());
        assert!(link.create_onboard(3, "No", 2).is_err());
        assert_eq!(link.onboard_name(1).unwrap(), "Default");
        let key = link.create_onboard(3, "Été", 1).unwrap();
        assert!(key.identifies_bank());
        assert_eq!(link.mouse_key(3).unwrap(), key);
        assert_eq!(link.onboard_name(3).unwrap(), "Été");
        assert!(link.create_onboard(3, "Replace", 1).is_err());
        assert_eq!(link.onboard_name(3).unwrap(), "Été");
    }

    #[test]
    fn ambiguous_creation_never_retries_or_deletes_and_mode_changes_are_bounded() {
        let mut link = mouse(true);
        assert!(link.create_onboard(3, "New", 1).is_err());
        assert_eq!(link.onboard_ids().unwrap(), [1, 3]);
        let default = Slot::named(1, "Default");
        assert!(link.set_onboard_mode(1, 1, &default).is_err());
        link.set_onboard_mode(0, 1, &default).unwrap();
        link.set_onboard_mode(0, 1, &default).unwrap();
        assert_eq!(link.onboard_mode().unwrap(), 0);
    }
}
