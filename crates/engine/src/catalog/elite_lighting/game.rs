//! The wired DeathAdder Elite can apply and read back two independent
//! volatile presets. Retain one restoration point across Studio and games.
//! Never enter matrix mode, set a level or arm reconnect/profile replay.
//! <https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_92_0.json>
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

#[derive(Clone)]
pub(in crate::catalog) struct Playback {
    unit: Unit,
    saved: [Value; 2],
    // Wheel, logo, stored wheel and logo levels. Includes verified masks.
    current: [(Control, Value); 4],
    // The dimmer uses selector zero. It must never alter the expected
    // settings on selector one.
    live: [u8; 2],
    updated: Option<Instant>,
    released: bool,
}

impl Playback {
    fn levels(link: &mut Link) -> Result<[u8; 2]> {
        let mut read = |zone| {
            let Value::Brightness(level) = brightness(zone).read_at(link, 0)? else {
                anyhow::bail!("Invalid live brightness")
            };
            Ok(level)
        };
        Ok([read(1)?, read(4)?])
    }

    pub(in crate::catalog) fn open(link: &mut Link) -> Result<Self> {
        Self::acquire(
            link,
            "This device cannot display game colors on the active zones",
        )
    }

    pub(in crate::catalog) fn studio(link: &mut Link) -> Result<Self> {
        Self::acquire(
            link,
            "Turn on color lighting before starting a Studio effect.",
        )
    }

    fn acquire(link: &mut Link, unavailable: &'static str) -> Result<Self> {
        let unit = units::selected().context(CHANGED)?;
        authorize(unit)?;
        let current = snapshot(link)?;
        let live = Self::levels(link)?;
        authorize(unit)?;
        ensure!(
            !live.contains(&0)
                && current[2..]
                    .iter()
                    .all(|(_, v)| matches!(v, Value::Brightness(1..)))
                && current[..2].iter().all(|&(c, v)| {
                    matches!(c, Control::Effect {mask, ..} if mask & 2 != 0) && lit(v)
                }),
            unavailable
        );
        Ok(Self {
            unit,
            saved: [current[0].1, current[1].1],
            current,
            live,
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

    pub(in crate::catalog) fn controls(&self) -> [Control; 2] {
        [self.current[0].0, self.current[1].0]
    }

    pub(in crate::catalog) fn check(&self, link: &mut Link) -> Result<()> {
        authorize(self.unit)?;
        ensure!(
            !self.released && snapshot(link)? == self.current && Self::levels(link)? == self.live,
            "Lighting changed since the last read"
        );
        authorize(self.unit)
    }

    pub(in crate::catalog) fn takeover(&self, link: &mut Link) -> Result<Self> {
        ensure!(units::selected() == Some(self.unit), CHANGED);
        self.check(link)?;
        Ok(self.clone())
    }

    pub(in crate::catalog) fn can_cover(&self, link: &mut Link) -> Result<()> {
        self.check(link)?;
        ensure!(
            !self.live.contains(&0) && self.current[..2].iter().all(|&(_, value)| lit(value)),
            "Some Studio zones are off"
        );
        Ok(())
    }

    pub(in crate::catalog) fn resume_studio(&mut self) {
        // Stop hands control back immediately, even on a static timeline.
        self.updated = None;
    }

    // Only a verified dimmer write or restoration on this same player
    // can change the two expected levels. A manual or external change
    // remains a reason to release the player.
    pub(in crate::catalog) fn live_level(&mut self, control: Control) -> Result<&mut u8> {
        let i = self.current[2..]
            .iter()
            .position(|(c, _)| *c == control)
            .context("Unknown lighting zone")?;
        Ok(&mut self.live[i])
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
                ensure!(
                    Self::levels(l)? == self.live,
                    "Lighting changed since the last read"
                );
                ensure!(l.pid == PID && l.io.paired_receiver().is_none(), CHANGED);
                authorize(self.unit)
            })?;
            ensure!(
                Self::levels(link)? == self.live,
                "Lighting changed since the last read"
            );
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
        ensure!(frame.kind == Kind::Mouse, CHANGED);
        self.present(
            link,
            [Some(frame.zone(1, 0, 2)), Some(frame.zone(4, 1, 2))],
            now,
        )
    }

    pub(in crate::catalog) fn present(
        &mut self,
        link: &mut Link,
        colors: [Option<[u8; 3]>; 2],
        now: Instant,
    ) -> Result<()> {
        ensure!(!self.released, CHANGED);
        authorize(self.unit)?;
        let elapsed = self.updated.map(|last| now.saturating_duration_since(last));
        if elapsed.is_some_and(|d| d < COOLDOWN) {
            return Ok(());
        }
        // A newly excluded light returns to its original effect. Never
        // substitute black for a region that the user did not select.
        let target =
            std::array::from_fn(|i| colors[i].map_or(self.saved[i], |rgb| Value::Effect(1, rgb)));
        let same = target == [self.current[0].1, self.current[1].1];
        if same && elapsed.is_some_and(|d| d < Duration::from_secs(1)) {
            return Ok(());
        }
        // A failed or ambiguous readback relinquishes this receipt. Even
        // a later Stop must not retry a write over the new owner.
        self.released = true;
        if same {
            ensure!(
                snapshot(link)? == self.current && Self::levels(link)? == self.live,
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
