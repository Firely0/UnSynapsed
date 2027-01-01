//! Each trigger has two banks and one active mode. Changes select the
//! requested mode before setting the relevant bank, as in the Sage client.
//! The inactive setting stays on the controller.
use super::{Link, Side, WriteGuard};
use anyhow::{Result, bail, ensure};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Trigger {
    Analog { start: u8, end: u8 },
    Digital { point: u8, rapid: bool },
}

impl Trigger {
    pub fn valid(self) -> bool {
        match self {
            Self::Analog { start, end } => start < end && end <= 100,
            Self::Digital { point, .. } => (1..=100).contains(&point),
        }
    }

    pub fn describe(self) -> String {
        match self {
            Self::Analog { start, end } => format!("Analog · {start}–{end}%"),
            Self::Digital { point, rapid } => format!(
                "Digital · {point}%{}",
                if rapid { " · Rapid Trigger" } else { "" }
            ),
        }
    }

    pub fn digital(self) -> bool {
        matches!(self, Self::Digital { .. })
    }

    fn data(self) -> [u8; 2] {
        match self {
            Self::Analog { start, end } => [start, end],
            Self::Digital { point, rapid } => [point, u8::from(rapid)],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Selector {
    pub slot: u8,
    pub side: Side,
}

impl Selector {
    fn mode(self, link: &mut Link) -> Result<bool> {
        let addr = [self.slot, self.side as u8];
        let data = link.request(0, 12, 0x95, 3, &addr)?;
        match data.as_slice() {
            [s, i, m @ 0..=1] if [*s, *i] == addr => Ok(*m == 1),
            _ => bail!("Mismatched trigger mode reply"),
        }
    }

    pub(super) fn bank(self, link: &mut Link, digital: bool) -> Result<Trigger> {
        let addr = [self.slot, self.side as u8];
        let reply = link.request(0, 12, if digital { 0x96 } else { 0x93 }, 4, &addr)?;
        let [s, i, x, y] = reply[..] else {
            bail!("Incomplete trigger reply")
        };
        ensure!([s, i] == addr, "Wrong trigger or controller profile");
        if digital {
            ensure!(y <= 1 && x <= 100, "Invalid digital trigger setting");
            Ok(Trigger::Digital {
                point: x,
                rapid: y == 1,
            })
        } else {
            ensure!(x < y && y <= 100, "Invalid analog trigger range");
            Ok(Trigger::Analog { start: x, end: y })
        }
    }

    pub(super) fn read(self, link: &mut Link) -> Result<Trigger> {
        let digital = self.mode(link)?;
        let value = self.bank(link, digital)?;
        ensure!(
            value.valid() && self.mode(link)? == digital,
            "Trigger changed or returned invalid settings"
        );
        Ok(value)
    }

    fn select(
        self,
        link: &mut Link,
        digital: bool,
        guard: WriteGuard,
        sent: &Cell<bool>,
    ) -> Result<()> {
        guard.check(link)?;
        link.set_controller_report(0x15, &[self.slot, self.side as u8, u8::from(digital)], sent)?;
        link.confirm(|l| Ok(self.mode(l)? == digital), "Trigger mode")?;
        guard.check(link)
    }

    fn set(
        self,
        link: &mut Link,
        target: Trigger,
        guard: WriteGuard,
        sent: &Cell<bool>,
    ) -> Result<()> {
        let [x, y] = target.data();
        let op = if target.digital() { 0x16 } else { 0x13 };
        guard.check(link)?;
        link.set_controller_report(op, &[self.slot, self.side as u8, x, y], sent)?;
        link.confirm(|l| Ok(self.read(l)? == target), "Trigger settings")?;
        guard.check(link)
    }

    pub(super) fn write(
        self,
        link: &mut Link,
        target: Trigger,
        alternate: Option<Trigger>,
        guard: WriteGuard,
    ) -> Result<()> {
        ensure!(target.valid(), "Check the trigger range or actuation point");
        let before = self.read(link)?;
        if target == before {
            return Ok(());
        }
        let change_mode = before.digital() != target.digital();
        let previous = if change_mode {
            self.bank(link, target.digital())?
        } else {
            before
        };
        ensure!(
            !change_mode || alternate.is_none_or(|old| previous == old),
            "The inactive trigger mode changed. Read controls again."
        );
        // A concurrent editor can set our target during the preflight reads.
        // Matching the target alone is never evidence that we wrote it.
        let mode_sent = Cell::new(false);
        let bank_sent = Cell::new(false);
        let change = (|| -> Result<()> {
            if change_mode {
                // Reading the inactive bank can outlast an edit to the
                // active one. Do not hide that edit behind a mode switch.
                ensure!(self.read(link)? == before, "Trigger settings changed");
                self.select(link, target.digital(), guard, &mode_sent)?;
            }
            let current = self.bank(link, target.digital())?;
            ensure!(
                current == previous && self.mode(link)? == target.digital(),
                "Trigger settings changed"
            );
            if current != target {
                self.set(link, target, guard, &bank_sent)?;
            }
            Ok(())
        })();
        if let Err(err) = change {
            if !mode_sent.get() && !bank_sent.get() {
                return Err(err);
            }
            let rollback = (|| -> Result<()> {
                guard.check(link)?;
                if self.mode(link)? == target.digital() {
                    let now = self.bank(link, target.digital())?;
                    ensure!(
                        now == previous || (bank_sent.get() && now == target),
                        "Trigger was edited by another controller"
                    );
                    // A factory digital bank can report zero until first use.
                    // Never issue an out-of-range restoration write for it.
                    if now != previous && previous.valid() {
                        self.set(link, previous, guard, &Cell::default())?;
                    }
                    if mode_sent.get() {
                        self.select(link, before.digital(), guard, &Cell::default())?;
                    }
                    if now != previous && !previous.valid() {
                        bail!("The inactive digital bank was uninitialized and could not be reset");
                    }
                }
                ensure!(
                    self.read(link)? == before,
                    "The original trigger setting could not be confirmed"
                );
                Ok(())
            })();
            if let Err(restore) = rollback {
                return Err(err.context(format!("Trigger recovery incomplete. {restore:#}")));
            }
            return Err(err);
        }
        Ok(())
    }
}
