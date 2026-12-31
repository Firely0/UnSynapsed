//! Leviathan and Nommo report the dormant Custom registers alongside
//! every preset. A selector is resolved against fresh registers, while
//! an explicitly edited curve retains its verified hardware precision.
use super::{Control, Result, Saved, SpeakerEq, Target, Value, setting_key};
use crate::catalog::speakers::{Curve, leviathan, presets::Bank, v2};
use anyhow::{bail, ensure};

pub(super) fn confirmed(pid: u16, previous: Value, next: Value) -> Target {
    let (preset, changed) = match (previous, next) {
        (Value::SoundbarEq(mut old), Value::SoundbarEq(new)) => {
            old.preset = new.preset;
            (new.preset, old != new)
        }
        (Value::NommoEq(old), Value::NommoEq(new)) => {
            // Only the Pro can recall Custom. V2 and V2 X require an
            // actual upload even when the dormant bank already matches.
            (new.preset, pid != v2::PRO || old.bands != new.bands)
        }
        _ => return Target::Setting(next),
    };
    if preset == Bank::Custom && changed {
        Target::Speaker(SpeakerEq::Bands(next))
    } else {
        Target::Speaker(SpeakerEq::Preset(preset))
    }
}

fn valid(pid: u16, value: Value) -> bool {
    match value {
        Value::SoundbarEq(eq) => eq.valid(pid),
        Value::NommoEq(eq) => v2::supported(pid) && eq.bands.iter().all(|n| (-12..=12).contains(n)),
        _ => false,
    }
}

pub(super) fn custom(pid: u16, value: Value) -> bool {
    valid(pid, value)
        && match value {
            Value::SoundbarEq(eq) => eq.preset == Bank::Custom,
            Value::NommoEq(eq) => eq.preset == Bank::Custom,
            _ => false,
        }
}

fn selector(pid: u16, bank: Bank) -> bool {
    leviathan::supported(pid) || v2::selector(pid, bank).is_some()
}

pub(super) fn checked(pid: u16, control: Control, saved: &Saved) -> Option<Target> {
    let eq = control == Control::PlaybackEq;
    let legacy = saved.values.get(&setting_key(control)).copied();
    let target = if eq && let Some(receipt) = saved.speaker_eq {
        // A collision gives no indication of which edit is newer.
        if legacy.is_some() {
            return None;
        }
        Target::Speaker(receipt)
    } else {
        legacy?
    };
    let target = match target {
        Target::Setting(value @ (Value::SoundbarEq(_) | Value::NommoEq(_))) => {
            // Older records contain only the final read. No proof that
            // a gain changed means at most a selector on a recall model.
            if !valid(pid, value) {
                return None;
            }
            confirmed(pid, value, value)
        }
        Target::Setting(Value::SpeakerEq(Curve::RecallCustom)) => return None,
        _ => target,
    };
    match target {
        Target::Speaker(SpeakerEq::Preset(bank)) if !eq || !selector(pid, bank) => None,
        Target::Speaker(SpeakerEq::Bands(value)) if !eq || !custom(pid, value) => None,
        _ => Some(target),
    }
}

pub(super) fn select(pid: u16, control: Control, bank: Bank, current: Value) -> Result<Value> {
    ensure!(
        control == Control::PlaybackEq && selector(pid, bank) && valid(pid, current),
        "Equalizer is unavailable"
    );
    match current {
        Value::SoundbarEq(mut eq) => {
            eq.preset = bank;
            Ok(Value::SoundbarEq(eq))
        }
        Value::NommoEq(mut eq) => {
            // A named selector on the X also clears all ten registers.
            // A newly edited bank must survive automatic activation.
            if pid != v2::X || eq.bands == [0; 10] {
                eq.preset = bank;
            }
            Ok(Value::NommoEq(eq))
        }
        _ => bail!("Equalizer is unavailable"),
    }
}
