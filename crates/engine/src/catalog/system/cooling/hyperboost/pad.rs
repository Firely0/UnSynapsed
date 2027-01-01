//! The cooling pad and the Blade are separate, live USB endpoints.
//! Keep both handles through restoration. Do not change the pad's fixed
//! presets to follow a temperature curve. Fan 1 uses 0D/01 in 50 RPM units.
use super::{Link, PROFILE, THERMAL, TX, settle};
use crate::catalog::vent::{PAD, pad_power};
use anyhow::{Result, bail, ensure};

const FAN: u8 = 5;
const ID: [u8; 2] = PAD.to_be_bytes();

pub(super) struct Pad {
    link: Link,
    tx: u8,
    edition: u8,
    original: u8,
    current: u8,
    pending: Option<u8>,
    registered: bool,
}

impl Pad {
    pub(super) fn inspect(mut link: Link) -> Result<Self> {
        ensure!(
            link.pid == PAD && link.io.paired_receiver().is_none(),
            "Connect one Razer Laptop Cooling Pad directly by USB."
        );
        let tx = pad_power(&mut link, None)?;
        let edition = Self::edition(&mut link, tx)?;
        let original = Self::read(&mut link, tx)?;
        Ok(Self {
            link,
            tx,
            edition,
            original,
            current: original,
            pending: None,
            registered: false,
        })
    }

    pub(super) fn edition(link: &mut Link, tx: u8) -> Result<u8> {
        match *link.request(tx, 0, 0x86, 3, &[])?.as_slice() {
            [_, edition @ 0..=254, _] => Ok(edition),
            _ => bail!("Could not identify the cooling pad edition."),
        }
    }

    fn read(link: &mut Link, tx: u8) -> Result<u8> {
        match *link
            .request(tx, THERMAL, 0x81, 3, &[PROFILE, FAN])?
            .as_slice()
        {
            [PROFILE, FAN, level @ 10..=54] => Ok(level),
            _ => bail!("Check the cooling pad speed before starting HyperBoost."),
        }
    }

    fn observe(&mut self) -> Result<u8> {
        pad_power(&mut self.link, Some(self.tx))?;
        ensure!(
            Self::edition(&mut self.link, self.tx)? == self.edition,
            "The cooling pad changed."
        );
        Self::read(&mut self.link, self.tx)
    }

    pub(super) fn check(&mut self) -> Result<()> {
        ensure!(
            self.observe()? == self.current,
            "Cooling pad speed changed outside UnSynapsed."
        );
        Ok(())
    }

    pub(super) fn target(&self) -> u16 {
        u16::from(self.current) * 50
    }

    pub(super) fn set(&mut self, rpm: u16) -> Result<()> {
        ensure!(
            (500..=2700).contains(&rpm) && rpm.is_multiple_of(50),
            "Invalid fan speed"
        );
        self.check()?;
        let next = (rpm / 50) as u8;
        if self.current == next {
            return Ok(());
        }
        self.link
            .set_tracked(self.tx, (THERMAL, 1), &[PROFILE, FAN, next], || {
                self.pending = Some(next);
            })?;
        for delay in [15, 100, 320] {
            settle(delay);
            let actual = self.observe()?;
            if actual == next {
                self.current = actual;
                self.pending = None;
                return Ok(());
            }
            if actual != self.current {
                break;
            }
        }
        bail!("Could not verify the cooling pad speed.")
    }

    pub(super) fn can_raise(&self) -> bool {
        self.pending.is_none() && self.target() < super::policy::MAX_RPM
    }

    pub(super) fn needs_restore(&self) -> bool {
        self.current != self.original || self.pending.is_some()
    }

    pub(super) fn restore(&mut self) -> Result<()> {
        if self.needs_restore() {
            let mut shown = self.observe()?;
            if self.pending.is_some() && shown == self.current {
                settle(320);
                shown = self.observe()?;
            }
            if shown == self.original {
                return Ok(());
            }
            ensure!(
                shown == self.current || Some(shown) == self.pending,
                "Cooling pad speed changed outside UnSynapsed."
            );
            self.current = shown;
            self.set(u16::from(self.original) * 50)?;
        }
        Ok(())
    }

    // rzDevice25 wired status has a count followed by (connected,
    // product ID big-endian, edition). This is a whole-list SET. Never
    // replace a second accessory or take over another active session.
    pub(super) fn connected(&self, blade: &mut Link) -> Result<bool> {
        Self::listed(blade, self.edition)
    }

    pub(super) fn listed(blade: &mut Link, expected: u8) -> Result<bool> {
        let data = blade.request(TX, 0, 0xd8, 80, &[])?;
        match data.as_slice() {
            [0, rest @ ..] if rest.iter().all(|&b| b == 0) => Ok(false),
            &[1, connected @ 0..=1, hi, lo, edition, ref rest @ ..]
                if [hi, lo] == ID && edition == expected && rest.iter().all(|&b| b == 0) =>
            {
                Ok(connected == 1)
            }
            _ => bail!("Cannot safely change the Blade’s accessory list."),
        }
    }

    fn signal(&self, blade: &mut Link, present: bool) -> Result<()> {
        blade.request(
            TX,
            0,
            0x58,
            80,
            &[1, u8::from(present), ID[0], ID[1], self.edition],
        )?;
        for delay in [15, 100, 320] {
            settle(delay);
            if self.connected(blade)? == present {
                return Ok(());
            }
        }
        bail!("The Blade did not confirm the cooling pad connection.")
    }

    pub(super) fn available(&self, blade: &mut Link) -> Result<()> {
        ensure!(
            !self.connected(blade)?,
            "The cooling pad is already managed by another controller."
        );
        Ok(())
    }

    pub(super) fn attach(&mut self, blade: &mut Link) -> Result<()> {
        self.check()?;
        self.available(blade)?;
        let (result, _, submitted) =
            crate::link::track_edit(blade.pid, || self.signal(blade, true));
        self.registered = submitted;
        result
    }

    pub(super) fn detach(&mut self, blade: &mut Link) -> Result<()> {
        if std::mem::take(&mut self.registered) {
            if !self.connected(blade)? {
                // The attach SET can have timed out while still in flight.
                settle(320);
                if !self.connected(blade)? {
                    return Ok(());
                }
            }
            self.signal(blade, false)?;
        }
        Ok(())
    }
}
