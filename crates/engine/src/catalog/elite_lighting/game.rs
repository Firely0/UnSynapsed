//! The wired DeathAdder Elite can apply and read back two independent
//! volatile presets. Keep game ownership separate from Studio and from
//! reconnect/profile replay. Never enter matrix mode or set a level.
//! https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_92_0.json
use super::*;
use crate::{
    catalog::{
        scenes,
        units::{self, Unit},
    },
    chroma::{Frame, Kind},
};
use std::time::{Duration, Instant};

const CHANGED: &str = "Lighting connection changed";
const COOLDOWN: Duration = Duration::from_millis(250);

fn authorize(unit: Unit) -> Result<()> {
    scenes::require_device_management(PID)?;
    ensure!(
        unit.pid == PID
            && !unit.bluetooth
            && scenes::same_arrival(PID, Some(unit))
            && scenes::device_lighting_allowed(unit),
        CHANGED
    );
    Ok(())
}

fn lit(value: Value) -> bool {
    use presets::{Palette, Preset};
    match value {
        Value::Effect(1 | 2, rgb) | Value::Preset(Preset::Reactive { color: rgb, .. }) => {
            rgb != [0; 3]
        }
        Value::Effect(3, _) | Value::Preset(Preset::Spectrum(_)) => true,
        Value::Preset(Preset::Breathing(palette) | Preset::Pulse { palette, .. }) => {
            match palette {
                Palette::Random => true,
                Palette::Single(rgb) => rgb != [0; 3],
                Palette::Pair(a, b) => a != [0; 3] || b != [0; 3],
            }
        }
        _ => false,
    }
}

pub(in crate::catalog) struct Game {
    unit: Unit,
    saved: [Value; 2],
    // Wheel, logo, wheel level, logo level. Includes the verified masks.
    current: [(Control, Value); 4],
    updated: Option<Instant>,
    released: bool,
}

impl Game {
    pub(in crate::catalog) fn open(link: &mut Link) -> Result<Self> {
        let unit = units::selected().context(CHANGED)?;
        authorize(unit)?;
        let current = snapshot(link)?;
        authorize(unit)?;
        ensure!(
            current[2..]
                .iter()
                .all(|(_, v)| matches!(v, Value::Brightness(1..)))
                && current[..2].iter().all(|&(c, v)| {
                    matches!(c, Control::Effect {mask, ..} if mask & 2 != 0) && lit(v)
                }),
            "This device cannot display game colors on the active zones"
        );
        Ok(Self {
            unit,
            saved: [current[0].1, current[1].1],
            current,
            updated: None,
            released: false,
        })
    }

    pub(in crate::catalog) fn original(&self, control: Control, value: &mut Value) {
        // An editor opened mid-game should retain the effect it will see
        // after yielding. Never hide an unexpected external change.
        if let Some(index) = self.current[..2]
            .iter()
            .position(|&row| row == (control, *value))
        {
            *value = self.saved[index];
        }
    }

    fn write(&mut self, link: &mut Link, target: [Value; 2]) -> Result<()> {
        for (i, next) in target.into_iter().enumerate() {
            let (control, previous) = self.current[i];
            if next == previous {
                continue;
            }
            authorize(self.unit)?;
            ensure!(
                matches!(control, Control::Effect {mask, ..}
                if presets::supported_on(PID, mask, next, Some(previous))),
                "Unsupported effect options for this device"
            );
            // Each edit checks both effects and levels before and after.
            // Recheck levels and the physical lease immediately before
            // each SET, even between two zones of the same game frame.
            let change = Change {
                pid: PID,
                control,
                previous,
                next,
            };
            apply_checked(link, &self.current, change, |l| {
                check_levels(l, &self.current)?;
                ensure!(l.pid == PID && l.io.paired_receiver().is_none(), CHANGED);
                authorize(self.unit)
            })?;
            self.current[i].1 = next;
        }
        Ok(())
    }

    pub(in crate::catalog) fn show(
        &mut self,
        link: &mut Link,
        frame: &Frame,
        now: Instant,
    ) -> Result<()> {
        ensure!(!self.released && frame.kind == Kind::Mouse, CHANGED);
        authorize(self.unit)?;
        let elapsed = self.updated.map(|last| now.saturating_duration_since(last));
        if elapsed.is_some_and(|d| d < COOLDOWN) {
            return Ok(());
        }
        let target = [
            Value::Effect(1, frame.zone(1, 0, 2)),
            Value::Effect(1, frame.zone(4, 1, 2)),
        ];
        let same = target == [self.current[0].1, self.current[1].1];
        if same && elapsed.is_some_and(|d| d < Duration::from_secs(1)) {
            return Ok(());
        }
        // A failed or ambiguous readback relinquishes this receipt. Even
        // a later Stop must not retry a write over the new owner.
        self.released = true;
        if same {
            ensure!(
                snapshot(link)? == self.current,
                "Lighting changed since the last read"
            );
        } else {
            self.write(link, target)?;
        }
        self.updated = Some(Instant::now().max(now));
        self.released = false;
        Ok(())
    }

    pub(in crate::catalog) fn stop(mut self, link: &mut Link) -> Result<()> {
        if !self.released {
            self.write(link, self.saved)?;
        }
        Ok(())
    }
}
