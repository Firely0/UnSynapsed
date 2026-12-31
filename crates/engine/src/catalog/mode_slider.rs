//! The physical OS switch is independent of the two stored Gaming Mode masks.
//! Only the Signature Edition registers this GET. Other rz25 keyboards can
//! have those masks without a switch.
use super::Link;
use anyhow::{Context, Result, bail, ensure};

pub(super) const PID: u16 = 0x02d8;
const UNKNOWN: &str =
    "Could not read the Windows / Mac switch. Check the switch and read controls again.";

pub(super) fn windows(link: &mut Link) -> Result<bool> {
    ensure!(link.pid == PID, "Unexpected keyboard mode");
    // rzDevice25.getModeSwitchSliderStatus sends one zero byte. The
    // product page inverts currentStatus to decide if Windows is active.
    // The trailing zero is padding. It must not be matched as an echo
    // because the reply puts the switch position in that byte.
    let reply = link
        .request(crate::link::fresh_transaction(), 2, 0xab, 1, &[])
        .context(UNKNOWN)?;
    match reply.as_slice() {
        [0] => Ok(true),
        [1] => Ok(false),
        _ => bail!(UNKNOWN),
    }
}

pub(crate) fn require_windows(link: &mut Link) -> Result<()> {
    if link.pid == PID {
        ensure!(
            windows(link)?,
            "Set the keyboard switch to Windows and read controls again."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Control, PRODUCTS, Value, restore};
    use crate::link::{EditWrite, Transport, observe_edit};
    use std::{cell::Cell, rc::Rc};

    struct Board {
        switch: Rc<Cell<Option<u8>>>,
        sets: Rc<Cell<usize>>,
        reply: [u8; 90],
    }
    impl Transport for Board {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            self.reply = *data;
            self.reply[0] = 2;
            if data[7] < 128 {
                self.sets.set(self.sets.get() + 1);
            } else {
                assert_eq!(&data[5..9], &[1, 2, 0xab, 0]);
                assert!(data[1] < 31);
                self.reply[5] = u8::from(self.switch.get().is_some());
                self.reply[8] = self.switch.get().unwrap_or(0);
            }
            self.reply[88] = self.reply[2..88].iter().fold(0, |v, b| v ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    #[test]
    fn slider_is_physical_read_only_and_checked_again_at_the_write_boundary() -> Result<()> {
        let mode = Control::KeyboardMode;
        assert_eq!(
            PRODUCTS
                .values()
                .filter(|p| p.controls.contains(&mode))
                .map(|p| p.pid)
                .collect::<Vec<_>>(),
            [PID]
        );
        assert!(mode.read_only() && !restore::eligible(PID, mode));
        let switch = Rc::new(Cell::new(Some(0)));
        let sets = Rc::new(Cell::new(0));
        let mut l = Link {
            pid: PID,
            io: Box::new(Board {
                switch: switch.clone(),
                sets: sets.clone(),
                reply: [0; 90],
            }),
        };
        assert_eq!(mode.read(&mut l)?, Value::WindowsMode(true));
        switch.set(Some(1));
        assert_eq!(mode.read(&mut l)?, Value::WindowsMode(false));
        for state in [Some(1), Some(2), Some(255), None] {
            switch.set(state);
            let (result, progress) = observe_edit(|| l.request(0, 2, 0x31, 7, &[1]));
            assert!(result.is_err() && progress != EditWrite::Attempted);
            assert!(l.request(0, 5, 4, 1, &[1]).is_err());
            assert!(l.request(0x1f, 15, 2, 6, &[0, 0, 8]).is_err());
            assert!(l.show_lighting_rows(0x1f).is_err());
            assert_eq!(sets.get(), 0);
        }
        switch.set(Some(0));
        l.request(0, 2, 0x31, 7, &[1])?;
        assert_eq!(sets.get(), 1);
        switch.set(None);
        l.pid = 0x02e5;
        l.request(0, 2, 0x31, 7, &[1])?;
        assert_eq!(sets.get(), 2);
        Ok(())
    }
}
