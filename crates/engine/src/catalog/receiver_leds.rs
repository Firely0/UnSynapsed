//! USB receiver indicators. A mouse tunneled through a dock has the same
//! logical product ID as its own dongle, but does not own the dock's lights.

use super::{Control, Link, PRODUCTS, Session};
use crate::model::MOUSE;
use anyhow::{Result, bail, ensure};

pub(super) fn supported(pid: u16) -> bool {
    matches!(pid, 0xbf | 0xe6 | 0xf0 | 0xb005)
}

impl Control {
    pub fn original_receiver_only(self) -> bool {
        matches!(
            self,
            Self::ReceiverLeds | Self::ReceiverQuality | Self::Indicator(_)
        )
    }
}

pub(super) fn check(l: &Link, control: Control) -> Result<()> {
    ensure!(
        l.io.paired_receiver().is_none()
            && PRODUCTS
                .get(&l.pid)
                .is_some_and(|p| p.controls.contains(&control)),
        "Connect the original USB receiver to use its indicators."
    );
    Ok(())
}

pub(super) fn read(l: &mut Link) -> Result<[u8; 3]> {
    let modes: [u8; 3] = l.request(MOUSE, 7, 0x95, 3, &[])?.as_slice().try_into()?;
    ensure!(modes.iter().all(|&m| m <= 4), "Unknown receiver indicator");
    Ok(modes)
}

pub(super) fn quality(l: &mut Link) -> Result<u8> {
    match l.request(MOUSE, 7, 0x96, 1, &[])?.as_slice() {
        &[q @ 1..=4] => Ok(q),
        _ => bail!("Connection quality unavailable"),
    }
}

impl Session {
    /// Refresh only an already open receiver with the inventory scan.
    pub fn receiver_quality(&mut self, pid: u16) -> Option<u8> {
        let (link, _) = self.0.as_mut()?;
        if link.pid != pid || !supported(pid) || link.io.paired_receiver().is_some() {
            return None;
        }
        quality(link).ok()
    }
}
