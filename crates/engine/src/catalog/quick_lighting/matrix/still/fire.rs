//! Manual Fire for controllers without an effect reader. Only the built-in
//! preset can start this player. Stopping drops the handle, without guessing
//! what color was there before. See docs/catalog-audit.md.
use super::*;
use crate::{model::Light, studio::Playback};
use std::time::Instant;

pub fn supported(pid: u16) -> bool {
    matches!(route(pid), Some(Route::Keys(_) | Route::Bar(..)))
}

/// Pinned at Review. No serialization, profile slot, screen or input source.
pub struct Review {
    unit: Unit,
    before: Vec<(Control, Value)>,
    speed: u8,
    generation: u64,
    approved: bool,
}

impl Review {
    pub fn new(
        unit: Unit,
        actual: &[(Control, Value)],
        speed: u8,
        generation: u64,
    ) -> Result<Self> {
        ensure!(
            supported(unit.pid) && !unit.bluetooth && unit != unit.persistent(),
            "Wrong lighting connection"
        );
        ensure!((1..=3).contains(&speed), "Invalid lighting scene");
        Ok(Self {
            unit,
            before: levels(unit.pid, actual)?,
            speed,
            generation,
            approved: false,
        })
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }
    pub fn matches_levels(&self, actual: &[(Control, Value)]) -> bool {
        guard(self.unit.pid, actual).as_ref() == Some(&self.before)
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn approve(&mut self) {
        self.approved = true;
    }
    pub fn preset(&self) -> Light {
        Light {
            effect: 8,
            level: 100,
            playback: Playback {
                speed: self.speed,
                fps: 10,
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

pub(in crate::catalog) struct Player {
    link: Link,
    picture: Frame,
    timeline: Timeline,
    started: Instant,
    pub(in crate::catalog) generation: u64,
    pub(in crate::catalog) token: u64,
}

impl Player {
    pub(in crate::catalog) fn start(
        request: Review,
        token: u64,
        evidence: &mut Option<WriteEvidence>,
    ) -> Result<Self> {
        let unit = request.unit;
        let pid = unit.pid;
        ensure!(
            request.approved && token != 0,
            "Live lighting changed. Refresh and review again."
        );
        ensure!(
            units::selected() == Some(unit) && scenes::lighting_arrival(pid) == Some(unit),
            "Lighting connection changed"
        );
        scenes::require_device_management(pid)?;
        let timeline = request
            .preset()
            .preset_timeline()
            .context("Invalid lighting scene")?;
        timeline.validate()?;
        let mut link = PRODUCTS[&pid].open_controls()?;
        ensure!(
            link.pid == pid && link.io.paired_receiver().is_none(),
            "Lighting connection changed"
        );
        let (id, edition) = match route(pid) {
            Some(Route::Keys(tx)) => {
                let (layout, edition) = keyboard_layout(&mut link, tx)?;
                (layout, Some(edition))
            }
            Some(Route::Bar(..)) if MAPS.contains_key(&(pid, 0)) => (0, None),
            _ => bail!("Missing lighting layout"),
        };
        let mut picture = Frame::new(unit, id, request.before);
        picture.edition = edition;
        picture.render(&timeline, 0)?;
        picture.send(&mut link, evidence)?;
        *evidence = Some(WriteEvidence::Sent);
        Ok(Self {
            link,
            picture,
            timeline,
            started: Instant::now(),
            generation: request.generation,
            token,
        })
    }

    pub(in crate::catalog) fn frame(&mut self) -> Result<()> {
        // Drop missed frames instead of queuing writes. The renderer's
        // phase follows elapsed time, independently of the USB budget.
        let ms = (self.started.elapsed().as_millis() % u128::from(self.timeline.length)) as u32;
        self.picture.render(&self.timeline, ms)?;
        self.picture.send(&mut self.link, &mut None)
    }
}
