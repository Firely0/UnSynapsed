//! Controller class 0C. The two zone packets each carry a copy of the
//! double-deadzone switch and additional calibration data. Even a one-bit
//! change must preserve all of those neighboring fields.
use super::{Link, Value, WriteGuard};
use anyhow::{Context, Result, bail, ensure};
use std::cell::Cell;

pub const DEADZONES: [u8; 8] = [0, 3, 5, 7, 9, 11, 13, 15];
pub const CLUTCH: [u8; 11] = [0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum Side {
    Left = 1,
    Right = 2,
}
impl Side {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Left => "Left Thumbstick",
            Self::Right => "Right Thumbstick",
        }
    }
}

pub(super) fn clutch(link: &mut Link, slot: u8, side: Side) -> Result<Value> {
    let side = side as u8;
    let reply = link.request(0, 12, 0x82, 3, &[slot, side])?;
    match reply.as_slice() {
        [s, id, v] if *s == slot && *id == side && CLUTCH.contains(v) => Ok(Value::Clutch(*v)),
        _ => bail!("Unexpected thumbstick sensitivity"),
    }
}

type Report = [u8; 9];
fn zones(link: &mut Link, slot: u8, side: Side) -> Result<Report> {
    let selector = [slot, side as u8];
    let report: Report = link
        .request(0, 12, 0x85, 9, &selector)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid thumbstick response length"))?;
    ensure!(
        report[..2] == selector
            && report[8] <= 1
            && report[2] == 0
            && DEADZONES.contains(&report[3]),
        "Unexpected zone settings for {}",
        side.label()
    );
    Ok(report)
}

pub(super) fn deadzone(link: &mut Link, slot: u8, side: Side) -> Result<Value> {
    Ok(Value::Deadzone(zones(link, slot, side)?[3]))
}
pub(super) fn prevent(link: &mut Link, slot: u8) -> Result<Value> {
    let left = zones(link, slot, Side::Left)?;
    let right = zones(link, slot, Side::Right)?;
    ensure!(
        left[8] == right[8],
        "The sticks have different double-deadzone settings"
    );
    Ok(Value::Toggle(left[8] != 0))
}

fn send(
    link: &mut Link,
    side: Side,
    report: Report,
    guard: WriteGuard,
    sent: &Cell<bool>,
) -> Result<()> {
    guard.check(link)?;
    link.set_controller_report(5, &report, sent)?;
    link.confirm(|l| Ok(zones(l, report[0], side)? == report), side.label())?;
    guard.check(link)
}

pub(super) fn set_deadzone(
    link: &mut Link,
    slot: u8,
    side: Side,
    value: u8,
    guard: WriteGuard,
) -> Result<()> {
    ensure!(DEADZONES.contains(&value), "Unsupported deadzone");
    let mut report = zones(link, slot, side)?;
    if report[3] != value {
        report[3] = value;
        send(link, side, report, guard, &Cell::default())?;
    }
    Ok(())
}

pub(super) fn set_prevent(
    link: &mut Link,
    slot: u8,
    enabled: bool,
    guard: WriteGuard,
) -> Result<()> {
    let sides = [Side::Left, Side::Right];
    let before = [zones(link, slot, sides[0])?, zones(link, slot, sides[1])?];
    ensure!(
        before[0][8] == before[1][8],
        "The sticks have different double-deadzone settings"
    );
    let target = before.map(|mut r| {
        r[8] = u8::from(enabled);
        r
    });
    if target == before {
        return Ok(());
    }
    let sent = [const { Cell::new(false) }; 2];
    let change = (|| -> Result<()> {
        for i in 0..2 {
            ensure!(
                zones(link, slot, sides[i])? == before[i],
                "Thumbstick settings changed"
            );
            send(link, sides[i], target[i], guard, &sent[i])?;
        }
        Ok(())
    })();
    if let Err(e) = change {
        let mut errors = Vec::new();
        for i in (0..sides.len()).rev().filter(|&i| sent[i].get()) {
            let mut restore = || -> Result<()> {
                guard.check(link)?;
                let now = zones(link, slot, sides[i])?;
                if now == before[i] {
                    return Ok(());
                }
                ensure!(
                    now == target[i],
                    "Another controller changed the zone settings"
                );
                send(link, sides[i], before[i], guard, &Cell::default())
            };
            if let Err(err) = restore().with_context(|| sides[i].label()) {
                errors.push(format!("{err:#}"));
            }
        }
        if !errors.is_empty() {
            return Err(e.context(format!(
                "Could not restore both thumbsticks. {}",
                errors.join("\n")
            )));
        }
        return Err(e);
    }
    Ok(())
}
