//! The original AudioAWKittyBLE headsets expose two independent EQs. The
//! selector and ten levels have different commands for each. Changing a
//! selector never grants permission to replace a newly revealed curve.
use super::{Change, Channel, Control, Readings, Value, kitty_id, kitty_packet};
use crate::catalog::{Readback, WriteEvidence, readback::reading};
use anyhow::{Context, Result, ensure};
use std::collections::VecDeque;

const CUSTOM: u8 = 0xff;
const INVALID: &str = "Invalid headset equalizer command";
const STALE: &str = "Headset equalizer changed. Read again.";
const UNCONFIRMED: &str = "Headset did not confirm EQ changes";

pub fn supported(pid: u16) -> bool {
    matches!(pid, 0x0309 | 0x0530 | 0x0534)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Playback,
    Mic,
}

impl Side {
    pub const ALL: [Self; 2] = [Self::Playback, Self::Mic];

    pub fn control(self) -> Control {
        Control::BluetoothEq(self)
    }

    fn other(self) -> Self {
        match self {
            Self::Playback => Self::Mic,
            Self::Mic => Self::Playback,
        }
    }

    pub(in crate::catalog) fn tab(self) -> &'static str {
        match self {
            Self::Playback => "Sound",
            Self::Mic => "Mic",
        }
    }

    pub(in crate::catalog) fn label(self) -> &'static str {
        // These titles are part of the existing local preference keys.
        match self {
            Self::Playback => "Equalizer",
            Self::Mic => "Mic Equalizer",
        }
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            Self::Playback => &[
                "Default",
                "Amplified",
                "Vocals",
                "Bass Boost",
                "Enhanced Clarity",
            ],
            Self::Mic => &["Default", "Mic Boost", "Broadcast", "Conference"],
        }
    }

    fn name(self, index: u8) -> Option<&'static str> {
        if index == CUSTOM {
            Some("Custom")
        } else {
            self.names().get(usize::from(index)).copied()
        }
    }

    fn commands(self) -> [u8; 4] {
        // GET selector, GET levels, SET selector, SET levels.
        match self {
            Self::Playback => [0x13, 0x15, 0x93, 0x95],
            Self::Mic => [0x16, 0x17, 0x96, 0x97],
        }
    }

    fn read(self, io: &dyn Channel) -> Result<Setting> {
        let [selector, bands, ..] = self.commands();
        let preset = kitty_packet(io, selector, &[], 1)?[0];
        ensure!(
            self.name(preset).is_some(),
            "Invalid equalizer preset or switch"
        );
        let raw: [u8; 10] = kitty_packet(io, bands, &[], 10)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Expected ten equalizer bands"))?;
        ensure!(raw.iter().all(|&v| v <= 10), "Invalid equalizer gain");
        ensure!(kitty_packet(io, selector, &[], 1)? == [preset], STALE);
        Ok(Setting {
            preset,
            levels: Some(raw.map(|v| v as i8 - 5)),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Setting {
    preset: u8,
    // A device read always has all ten levels. None is a selection request.
    levels: Option<[i8; 10]>,
}

/// Keep the companion state in the reviewed value. A new read of the other
/// side must invalidate queued changes even if this side looks identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Curve {
    side: Side,
    active: Setting,
    companion: Setting,
}

impl Curve {
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(side: Side, settings: [(u8, [i8; 10]); 2]) -> Self {
        let [active, companion] = settings.map(|(preset, levels)| Setting {
            preset,
            levels: Some(levels),
        });
        let curve = Self {
            side: Side::Playback,
            active,
            companion,
        };
        assert!(curve.complete());
        curve.for_side(side)
    }

    pub(super) fn for_side(self, side: Side) -> Self {
        if self.side == side {
            self
        } else {
            self.other()
        }
    }

    pub fn side(self) -> Side {
        self.side
    }

    pub fn name(self) -> &'static str {
        self.side.name(self.active.preset).unwrap_or("Unknown")
    }

    pub fn paired_with(self, other: Self) -> bool {
        self.complete() && self.other() == other
    }

    pub fn custom(self) -> bool {
        self.active.preset == CUSTOM
    }

    pub fn levels(self) -> Option<[i8; 10]> {
        self.active.levels
    }

    pub(in crate::catalog) fn display(self) -> String {
        if self.custom()
            && let Some(bands) = self.levels()
        {
            let levels = bands.map(|n| format!("{n:+}")).join(" ");
            return format!("{} · {levels} dB", self.name());
        }
        self.name().into()
    }

    fn other(self) -> Self {
        Self {
            side: self.side.other(),
            active: self.companion,
            companion: self.active,
        }
    }

    /// A modified named preset is a local draft. It can only be written
    /// to Custom, after the user has recalled and reviewed that bank.
    pub fn target(self, title: &str, edited: bool, gains: &[i32]) -> Option<Self> {
        let gains: [i32; 10] = gains.try_into().ok()?;
        if !gains.iter().all(|n| (-5..=5).contains(n)) {
            return None;
        }
        let selected = if title == "Custom" {
            CUSTOM
        } else {
            self.side.names().iter().position(|&n| n == title)? as u8
        };
        let preset = if edited { CUSTOM } else { selected };
        let levels = if preset == self.active.preset {
            if preset != CUSTOM {
                return None;
            }
            Some(gains.map(|n| n as i8))
        } else {
            None
        };
        let active = Setting { preset, levels };
        (active != self.active).then_some(Self { active, ..self })
    }

    fn complete(self) -> bool {
        [self, self.other()].into_iter().all(|c| {
            c.side.name(c.active.preset).is_some()
                && c.levels()
                    .is_some_and(|g| g.iter().all(|n| (-5..=5).contains(n)))
        })
    }

    fn accepts(self, target: Self) -> bool {
        self.complete()
            && target.side == self.side
            && target.companion == self.companion
            && self.side.name(target.active.preset).is_some()
            && (target.levels().is_none() || target.complete())
            && (self.active.preset != target.active.preset
                || self.custom() && target.levels().is_some() && self.levels() != target.levels())
    }

    fn compare(self, target: Self) -> Readback {
        if !self.complete() || self.side != target.side || self.companion != target.companion {
            return Readback::Unavailable;
        }
        if self.active.preset == target.active.preset {
            if target.levels().is_none() || self.levels() == target.levels() {
                return Readback::Confirmed;
            }
            // The editor only promises a preset name in this mode. If a
            // restore reveals different levels, never claim verification
            // or show the same preset name as both sides of a difference.
            if !self.custom() {
                return Readback::Unavailable;
            }
        }
        Readback::Different {
            actual: Value::BluetoothEq(self),
            saved_rate: None,
        }
    }
}

pub(super) fn read(io: &dyn Channel, pid: u16) -> Result<Curve> {
    ensure!(supported(pid), "Unsupported Bluetooth control");
    ensure!(kitty_id(io)? == pid, "Bluetooth product changed");
    let active = Side::Playback.read(io)?;
    let companion = Side::Mic.read(io)?;
    Ok(Curve {
        side: Side::Playback,
        active,
        companion,
    })
}

fn edit(change: Change) -> Option<(Curve, Curve)> {
    let (Value::BluetoothEq(before), Value::BluetoothEq(target)) = (change.previous, change.next)
    else {
        return None;
    };
    (supported(change.pid) && change.control == before.side.control() && before.accepts(target))
        .then_some((before, target))
}

pub(super) fn apply(
    io: &dyn Channel,
    change: Change,
    evidence: &mut Option<WriteEvidence>,
    current: impl Fn() -> Result<()>,
) -> Result<()> {
    *evidence = Some(WriteEvidence::NotSent);
    let (before, target) = edit(change).context(INVALID)?;
    current()?;
    ensure!(read(io, change.pid)?.for_side(before.side) == before, STALE);
    current()?;
    ensure!(kitty_id(io)? == change.pid, "Bluetooth product changed");
    let [_, _, select, bands] = before.side.commands();
    // One explicit edit, one SET. Even when restoring an earlier Custom
    // selection, only recall it. Never overwrite an unseen bank.
    *evidence = None;
    let reply = if before.active.preset != target.active.preset {
        kitty_packet(io, select, &[target.active.preset], 1)?
    } else {
        let levels = target.levels().context(INVALID)?.map(|n| (n + 5) as u8);
        kitty_packet(io, bands, &levels, 1)?
    };
    ensure!(reply == [0], UNCONFIRMED);
    *evidence = Some(WriteEvidence::Sent);
    current()?;
    let actual = read(io, change.pid)?.for_side(before.side);
    current()?;
    match actual.compare(target) {
        Readback::Confirmed => Ok(()),
        Readback::Different { actual, .. } => {
            *evidence = Some(WriteEvidence::Different(actual));
            anyhow::bail!(UNCONFIRMED);
        }
        _ => anyhow::bail!(STALE),
    }
}

// The worker's follow-up read must independently contain both complete,
// reciprocal rows. A single row cannot prove the other EQ was preserved.
fn refreshed(change: Change, rows: &Readings) -> Option<(Curve, Curve, Curve)> {
    let (before, target) = edit(change)?;
    let (_, Value::BluetoothEq(actual)) = reading(rows, change.control)? else {
        return None;
    };
    let (_, Value::BluetoothEq(companion)) = reading(rows, before.side.other().control())? else {
        return None;
    };
    (actual.side == before.side && actual.paired_with(companion))
        .then_some((before, target, actual))
}

pub(in crate::catalog) fn readback(change: Change, rows: &Readings) -> Readback {
    refreshed(change, rows).map_or(Readback::Unavailable, |(_, target, actual)| {
        actual.compare(target)
    })
}

/// Per-connection undo. The caller clears this on disconnect and scopes it
/// to the reviewed profile. Each side has its own bounded history so that
/// restoring a Custom edit can be followed by restoring its prior selector.
#[derive(Default)]
pub struct History {
    entries: [VecDeque<(Setting, Setting)>; 2],
}

impl History {
    pub fn record(&mut self, change: Change, rows: &Readings) {
        let Some((before, target, actual)) = refreshed(change, rows) else {
            return;
        };
        if actual.compare(target) != Readback::Confirmed {
            return;
        }
        let stack = &mut self.entries[before.side as usize];
        if let Some(&(prior, after)) = stack.back() {
            if after != before.active {
                stack.clear();
            } else if prior == actual.active {
                stack.pop_back();
                return;
            }
        }
        if stack.len() == 8 {
            stack.pop_front();
        }
        stack.push_back((before.active, actual.active));
    }

    pub fn restore(&self, live: Curve) -> Option<Curve> {
        let &(active, expected) = self.entries[live.side as usize].back()?;
        let target = Curve { active, ..live };
        (live.active == expected && live.accepts(target)).then_some(target)
    }
}

#[cfg(test)]
mod tests;
