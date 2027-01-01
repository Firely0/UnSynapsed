//! The intensity slider sets four independent motor gains. Keep each step
//! during backup, verification and recovery, even for an asymmetric preset.
use super::{Link, Setting, Value, WriteGuard};
use anyhow::{Context, Result, bail, ensure};
use std::cell::Cell;

pub(super) const GAINS: [u8; 7] = [0, 17, 33, 50, 67, 83, 100];
const MOTOR: [u8; 4] = [5, 6, 7, 8]; // High right, high left, low right, low left.

fn get(link: &mut Link, slot: u8, id: u8) -> Result<u8> {
    let [s, m, pct] = link.request(0, 12, 0x86, 3, &[slot, id])?[..] else {
        bail!("Incomplete controller vibration reply")
    };
    ensure!(s == slot && m == id, "Wrong vibration motor or profile");
    GAINS
        .iter()
        .position(|&v| v == pct)
        .map(|i| i as u8)
        .context("Unknown vibration motor gain")
}
pub(super) fn read(link: &mut Link, slot: u8) -> Result<[u8; 4]> {
    let mut result = [0; 4];
    for (v, id) in result.iter_mut().zip(MOTOR) {
        *v = get(link, slot, id)?;
    }
    Ok(result)
}
fn put(
    link: &mut Link,
    slot: u8,
    id: u8,
    step: u8,
    guard: WriteGuard,
    sent: &Cell<bool>,
) -> Result<()> {
    let v = GAINS
        .get(usize::from(step))
        .context("Invalid motor intensity")?;
    guard.check(link)?;
    link.set_controller_report(6, &[slot, id, *v], sent)?;
    ensure!(
        get(link, slot, id)? == step,
        "Controller motor {id} did not confirm"
    );
    guard.check(link)
}
fn restore(
    link: &mut Link,
    slot: u8,
    id: u8,
    old: u8,
    attempted: u8,
    guard: WriteGuard,
) -> Result<()> {
    guard.check(link)?;
    let found = get(link, slot, id)?;
    if found == old {
        return Ok(());
    }
    ensure!(found == attempted, "Motor setting changed again");
    put(link, slot, id, old, guard, &Cell::default())
}
fn patch(
    link: &mut Link,
    slot: u8,
    before: [u8; 4],
    after: [u8; 4],
    guard: WriteGuard,
) -> Result<()> {
    ensure!(after.iter().all(|&v| v <= 6), "Invalid motor intensity");
    let sent = [const { Cell::new(false) }; MOTOR.len()];
    let edit = (|| -> Result<()> {
        for (i, id) in MOTOR.into_iter().enumerate() {
            if before[i] == after[i] {
                continue;
            }
            ensure!(
                get(link, slot, id)? == before[i],
                "Motor {id} changed. Refresh controls"
            );
            put(link, slot, id, after[i], guard, &sent[i])?;
        }
        ensure!(
            read(link, slot)? == after,
            "The controller returned different motor strengths"
        );
        Ok(())
    })();
    if let Err(e) = edit {
        let mut failed = Vec::new();
        for (i, id) in MOTOR.into_iter().enumerate().rev() {
            if sent[i].get() && restore(link, slot, id, before[i], after[i], guard).is_err() {
                failed.push(id);
            }
        }
        if !failed.is_empty() {
            return Err(e.context(format!(
                "Check vibration motors {failed:?} in profile {slot}. Recovery could not be verified"
            )));
        }
        return Err(e);
    }
    Ok(())
}
pub(super) fn write_profile(
    link: &mut Link,
    slot: u8,
    after: [u8; 4],
    guard: WriteGuard,
) -> Result<()> {
    let before = read(link, slot)?;
    patch(link, slot, before, after, guard)
}
impl Setting {
    pub(in crate::catalog) fn change_motors(
        self,
        link: &mut Link,
        old: Value,
        new: Value,
    ) -> Result<()> {
        let (super::Field::Motors, Value::Motors(before), Value::Motors(after)) =
            (self.field, old, new)
        else {
            bail!("Expected a vibration setting")
        };
        let slot = self.check_route(link)?;
        ensure!(
            read(link, slot)? == before,
            "Controller vibration changed. Refresh controls"
        );
        patch(
            link,
            slot,
            before,
            after,
            WriteGuard {
                slot,
                active: slot,
                peer: self.peer,
            },
        )
    }
}
