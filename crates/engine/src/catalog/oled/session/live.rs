//! Feed live readings through the same queue as the other USB controls.
//! No background writer is started by a read, import or profile change.
use super::*;
use crate::catalog::oled::stats::{Program, Readings};
use crate::catalog::units::{self, Scope, Unit};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub(super) type Ids = [[u8; 20]; 3];

pub(super) fn ids(port: &mut impl Port) -> Result<Ids> {
    Ok([
        identifier_at(port, [8, 0])?,
        identifier_at(port, [8, 1])?,
        identifier_at(port, [8, 2])?,
    ])
}
fn background(
    port: &mut impl Port,
    pid: u16,
    images: &[Picture; 3],
    expected: &Ids,
    progress: &Progress,
) -> Result<Ids> {
    let mut next = *expected;
    for (i, art) in images.iter().enumerate() {
        let key = [8, i as u8];
        let id = art.identifier();
        if id != expected[i] {
            let transfer = Upload::slide(pid, i as u8, art)?;
            ensure!(
                identifier_at(port, key)? == expected[i],
                "Slide {} changed. Read the display again.",
                i + 1
            );
            transfer.send(
                |p| port.packet(p),
                |v| progress.step((i as u16 * 1000 + v) / 3),
            )?;
        }
        verify_at(port, key, art).with_context(|| format!("Slide {} was not verified", i + 1))?;
        next[i] = id;
        progress.step(((i + 1) * 1000 / 3) as u16);
    }
    Ok(next)
}
fn update(port: &mut impl Port, state: &Readings, layout: bool) -> Result<()> {
    if layout {
        port.control(2, 19, &state.parameters)?;
    }
    port.control(9, 40, &state.values)?;
    Ok(())
}
pub(super) fn install(
    port: &mut impl Port,
    pid: u16,
    plan: &Program,
    before: &View,
    progress: &Progress,
) -> Result<Ids> {
    let original = before
        .slides
        .as_ref()
        .context("Check the slides on the display first")?;
    let mut frame = plan.frame()?;
    let images = plan.pages(pid, frame.time)?;
    let pages = background(port, pid, &images, original, progress)?;
    let updated = plan.frame()?;
    ensure!(
        updated.time[..3] == frame.time[..3],
        "The calendar changed. Refresh the preview before applying."
    );
    frame = updated;
    update(port, &frame, true)?;
    activate(port, pid, 6)?;
    Ok(pages)
}

struct Feed {
    pid: u16,
    plan: Program,
    checked: Ids,
    parameters: Option<[u8; 19]>,
    day: Option<[i32; 3]>,
    port: Option<Screen>,
    next: Instant,
    check: Instant,
}
impl Feed {
    fn tick(&mut self, now: Instant) -> Result<()> {
        if now < self.next {
            return Ok(());
        }
        let frame = self.plan.frame()?;
        let opened = self.port.is_none();
        if opened {
            self.port = Some(Screen::open(self.pid)?);
        }
        let port = self.port.as_mut().context("No screen")?;
        ensure!(
            current(port, self.pid)? == 6,
            "A different screen is now active."
        );
        let day = [frame.time[0], frame.time[1], frame.time[2]];
        let refresh = self.plan.date() && self.day != Some(day);
        if opened || refresh || now >= self.check {
            ensure!(ids(port)? == self.checked, "The display layout changed.");
            self.check = now + Duration::from_secs(10);
        }
        if refresh {
            let images = self.plan.pages(self.pid, frame.time)?;
            self.checked =
                background(port, self.pid, &images, &self.checked, &Progress::default())?;
        }
        update(port, &frame, self.parameters != Some(frame.parameters))?;
        self.parameters = Some(frame.parameters);
        self.day = Some(day);
        self.next = Instant::now() + Duration::from_secs(1);
        Ok(())
    }
}
#[derive(Default)]
pub struct Shows {
    systems: BTreeMap<Unit, Feed>,
    meters: BTreeMap<Unit, visualizer::Stream>,
}

// An inspection releases the stream's port. Reopening must use the same
// physical arrival, even if another display has identical content.
fn tick_display(
    unit: Unit,
    arrivals: &BTreeMap<u16, Unit>,
    tick: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    if arrivals.get(&unit.pid) != Some(&unit) {
        return Ok(false);
    }
    Scope::Device(unit).run(tick)?;
    Ok(true)
}

impl Shows {
    pub fn status(&self) -> Vec<u16> {
        self.systems
            .keys()
            .chain(self.meters.keys())
            .map(|unit| unit.pid)
            .collect()
    }
    pub fn stop(&mut self, pid: u16) {
        self.systems.retain(|unit, _| unit.pid != pid);
        self.meters.retain(|unit, _| unit.pid != pid);
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.systems
            .values()
            .map(|f| f.next)
            .chain(self.meters.values().map(|f| f.next))
            .min()
    }
    pub fn tick(
        &mut self,
        now: Instant,
        arrivals: &BTreeMap<u16, Unit>,
        mut error: impl FnMut(String),
    ) {
        self.meters.retain(|&unit, f| {
            tick_display(unit, arrivals, || f.tick(now)).unwrap_or_else(|e| {
                error(format!("Live Audio Meter stopped. {e:#}"));
                false
            })
        });
        self.systems.retain(|&unit, f| {
            tick_display(unit, arrivals, || f.tick(now)).unwrap_or_else(|e| {
                error(format!("Live system information stopped. {e:#}"));
                false
            })
        });
    }
    pub fn run(&mut self, request: Request) -> Result<View> {
        let pid = request.pid;
        let unit = units::selected()
            .filter(|unit| unit.pid == pid && !unit.bluetooth)
            .context("The display is disconnected.")?;
        let meter = match &request.edit {
            Some((_, Edit::Audio(plan))) => Some(plan.clone()),
            _ => None,
        };
        if let Some(feed) = self.meters.get_mut(&unit) {
            feed.port = None;
        }
        let play = match &request.edit {
            Some((_, Edit::System(plan))) => Some(plan.clone()),
            _ => None,
        };
        if let Some(feed) = self.systems.get_mut(&unit) {
            feed.port = None;
        }
        let mut port = Screen::open(pid)?;
        let result = request.execute(&mut port)?;
        if let Some(plan) = meter {
            self.stop(pid);
            if plan.live() {
                let state = result.audio.context("Could not verify the audio display")?;
                self.meters
                    .insert(unit, visualizer::Stream::start(plan, state, port));
            }
        } else if let Some(plan) = play {
            self.stop(pid);
            let checked = result.slides.context("Could not confirm the live slides")?;
            let now = Instant::now();
            let feed = Feed {
                pid,
                plan,
                checked,
                port: Some(port),
                day: None,
                parameters: None,
                next: now + Duration::from_secs(1),
                check: now,
            };
            self.systems.insert(unit, feed);
        } else {
            if result.active != 6 {
                self.systems.remove(&unit);
            }
            if result.active != 5 {
                self.meters.remove(&unit);
            }
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests;
