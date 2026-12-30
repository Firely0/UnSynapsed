//! Read-only macro usage. A deleted allocation can remain recyclable
//! until the firmware reclaims it. Never budget that space or compact it.
use super::*;
use crate::catalog::onboard;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacroMemory {
    pub limit: u16,
    pub total: Option<usize>,
    pub available: usize,
    pub recyclable: Option<usize>,
}

impl MacroMemory {
    fn parse(data: &[u8]) -> Result<Self> {
        // Class 06, GET 8E. The RZ25 controller reports a big-endian
        // maximum ID followed by total, available and recyclable bytes.
        let count =
            |offset| -> Result<usize> { Ok(u32::from_be_bytes(number(data, offset)?) as usize) };
        let limit = word(data, 0)?;
        let total = count(2)?;
        let available = count(6)?;
        ensure!(
            total == 0 || available <= total,
            "Invalid macro storage report"
        );
        // An older or short reply can still report free space. Do not
        // infer a second counter or treat an invalid tail as a promise.
        let total = (total != 0).then_some(total);
        let recyclable = total.and_then(|max| {
            count(10)
                .ok()
                .filter(|&value| data.len() == 14 && value <= max - available)
        });
        Ok(Self {
            limit,
            total,
            available,
            recyclable,
        })
    }

    /// One 256-byte header and the body rounded up to full pages.
    pub fn allocation(payload: usize) -> usize {
        payload.div_ceil(256).saturating_add(1).saturating_mul(256)
    }

    pub(crate) fn require(self, bytes: usize) -> Result<()> {
        ensure!(
            bytes <= self.available,
            "Not enough free macro memory · {bytes} bytes needed, {} available",
            self.available
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroStorage {
    pub memory: MacroMemory,
    pub ids: BTreeSet<u16>,
    /// Includes transient observations and dangling IDs. Slot 0 is live.
    /// An incomplete scan cannot establish that any ID is safe to use.
    pub references: Result<BTreeMap<u16, BTreeSet<u8>>, String>,
}

impl MacroStorage {
    pub fn supported(pid: u16) -> bool {
        matches!(pid, WIRED | DONGLE | DOCK) || onboard::macro_bank(pid)
    }

    pub fn free_ids(&self) -> Option<usize> {
        let reserved = self.references.as_ref().ok()?;
        let capacity = usize::from(self.memory.limit)
            .min(MAX_MACROS)
            .saturating_sub(self.ids.len());
        Some(
            (1..=self.memory.limit)
                .filter(|id| !self.ids.contains(id) && !reserved.contains_key(id))
                .take(capacity)
                .count(),
        )
    }
}

impl Link {
    pub(crate) fn flash_space(&mut self) -> Result<MacroMemory> {
        MacroMemory::parse(&cmd::FLASH_SPACE.read(self, 14, &[])?)
    }

    pub fn macro_storage(&mut self) -> Result<MacroStorage> {
        if !matches!(self.pid, WIRED | DONGLE | DOCK) {
            return onboard::storage(self);
        }
        self.verify()?;
        ensure!(
            self.onboard_mode()? == 0,
            "Macro storage checks require standalone mode."
        );
        let active = self.slot()?;
        let report = self.storage_snapshot(Self::macro_references)?;
        self.verify()?;
        ensure!(
            active == self.slot()? && self.onboard_mode()? == 0,
            "Profile or buttons changed during the macro scan"
        );
        Ok(report)
    }

    pub(crate) fn storage_snapshot(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<BTreeMap<u16, BTreeSet<u8>>>,
    ) -> Result<MacroStorage> {
        let memory = self.flash_space()?;
        let ids = self.macro_ids()?.into_iter().collect::<BTreeSet<_>>();
        let references = read(self).map_err(|e| format!("{e:#}"));
        ensure!(
            self.flash_space()? == memory
                && self.macro_ids()?.into_iter().collect::<BTreeSet<_>>() == ids,
            "Macro inventory changed during scan"
        );
        Ok(MacroStorage {
            memory,
            ids,
            references,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reply(available: u32, recyclable: u32) -> Vec<u8> {
        let mut bytes = 4u16.to_be_bytes().to_vec();
        for n in [65536, available, recyclable] {
            bytes.extend(n.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn only_real_free_bytes_can_cover_a_new_header_and_body() -> Result<()> {
        let m = MacroMemory::parse(&reply(512, 1024))?;
        assert_eq!(m.total, Some(65536));
        assert_eq!(m.recyclable, Some(1024));
        assert_eq!(m.limit, 4);
        m.require(MacroMemory::allocation(256))?;
        assert_eq!(MacroMemory::allocation(257), 768);
        assert!(
            m.require(768)
                .unwrap_err()
                .to_string()
                .contains("768 bytes needed, 512 available")
        );
        assert_eq!(MacroMemory::parse(&reply(512, 65536))?.recyclable, None);
        assert!(MacroMemory::parse(&reply(65537, 0)).is_err());
        assert_eq!(
            MacroMemory::parse(&reply(512, 1024)[..10])?.recyclable,
            None
        );
        assert!(MacroMemory::parse(&[0; 9]).is_err());
        Ok(())
    }

    #[test]
    fn live_and_saved_references_reserve_dangling_ids() -> Result<()> {
        let mut s = MacroStorage {
            memory: MacroMemory::parse(&reply(512, 1024))?,
            ids: [1, 2].into(),
            references: Ok([(2, [0, 1].into()), (3, [2].into())].into()),
        };
        assert_eq!(s.free_ids(), Some(1));
        s.references = Err("Unknown".into());
        assert_eq!(s.free_ids(), None);
        Ok(())
    }
}
