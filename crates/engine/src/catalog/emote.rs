//! Local frames for the microphone display. The effect is volatile, has
//! no read-back and must never be treated as a saved onboard profile.
mod files;
pub mod reference;
use crate::chroma::GameLink;
use crate::link::{Link, open_interface};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

pub const PID: u16 = 0xf1b;
// Two independent USB captures show a single HID interface numbered zero.
// Keep the original middleware's interface 5 only on this display PID.
pub(crate) const INTERFACE: i32 = 0;
pub(crate) fn interface(requested: i32, found: i32) -> bool {
    requested == INTERFACE && matches!(found, INTERFACE | 5)
}
pub const KEY: &str = "Lighting\u{1f}Emote\u{1f}Frames";
pub const MAX: usize = 96;
pub type Color = [u8; 3];
pub type Picture = [[Color; 8]; 8];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Frame {
    pub pixels: Picture,
    pub ms: u16,
}
impl Default for Frame {
    fn default() -> Self {
        Self {
            pixels: [[[0; 3]; 8]; 8],
            ms: 200,
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub struct Animation {
    pub frames: Vec<Frame>,
    pub brightness: u8,
}
impl Default for Animation {
    fn default() -> Self {
        Self {
            frames: vec![Frame::default()],
            brightness: 100,
        }
    }
}
impl Animation {
    pub fn validate(&self, model: u16) -> Result<()> {
        ensure!(
            model == PID
                && (1..=MAX).contains(&self.frames.len())
                && self.brightness <= 100
                && self.frames.iter().all(|f| (50..=10000).contains(&f.ms)),
            "Invalid microphone display animation"
        );
        Ok(())
    }
    pub fn still(&self, i: usize) -> Self {
        Self {
            frames: vec![self.frames[i].clone()],
            brightness: self.brightness,
        }
    }
    fn show(&self, i: usize, link: &mut Link) -> Result<()> {
        self.draw(self.frames[i].pixels, link)
    }
    fn draw(&self, pixels: Picture, link: &mut Link) -> Result<()> {
        let pixels = pixels.map(|r| {
            r.map(|c| c.map(|v| ((u16::from(v) * u16::from(self.brightness) + 50) / 100) as u8))
        });
        link.emote_pixels(&pixels)
    }
}
struct Playback {
    link: Link,
    clip: Animation,
    index: usize,
    due: Instant,
    game: Arc<GameLink>,
    sample: Instant,
    earliest: Instant,
    overlay: Option<[Color; 8]>,
}

const SAMPLE: Duration = Duration::from_millis(50);
const AFTER_WRITE: Duration = Duration::from_millis(5);

// Respect both the display's frame rate and recovery time after a slow transfer.
fn next_write(started: Instant, finished: Instant) -> Instant {
    (started + SAMPLE).max(finished + AFTER_WRITE)
}

impl Playback {
    fn deadline(&self) -> Instant {
        if self.overlay.is_some() || self.game.enabled() {
            self.sample.min(self.due)
        } else {
            self.due
        }
        .max(self.earliest)
    }

    fn tick(&mut self, now: Instant) -> Result<()> {
        // Keep the clip advancing under the game. Reuse the display's
        // 20 fps limit even when the game updates much more often.
        let advanced = now >= self.due;
        if advanced {
            self.index = (self.index + 1) % self.clip.frames.len();
            self.due = now + Duration::from_millis(self.clip.frames[self.index].ms.into());
        }
        self.sample = now + SAMPLE;
        // Seiren Emote uses Link channels 2..5 for the eight columns
        // in pairs from the left. A cleared pair inherits channel 1.
        let next = self
            .game
            .frame()
            .map(|f| std::array::from_fn(|x| f.zone(0, x, 8)));
        if let Some(row) = next {
            if next != self.overlay {
                self.clip.draw([row; 8], &mut self.link)?;
                self.earliest = next_write(now, Instant::now());
            }
        } else if self.overlay.is_some() || advanced {
            self.clip.show(self.index, &mut self.link)?;
            self.earliest = next_write(now, Instant::now());
        }
        self.overlay = next;
        Ok(())
    }
}
#[derive(Default)]
pub struct Display(Option<Playback>);
impl Display {
    pub fn deadline(&self) -> Option<Instant> {
        self.0.as_ref().map(Playback::deadline)
    }
    /// A new push always replaces playback. Avoid opening the same device a
    /// second time. A failed frame stops the session, even on a reconnect.
    pub fn set(&mut self, clip: Option<Animation>) -> Result<Weak<GameLink>> {
        let Some(clip) = clip else {
            self.stop()?;
            return Ok(Weak::new());
        };
        clip.validate(PID)?;
        let link = match self.0.take() {
            Some(s) => s.link,
            None => Link {
                pid: PID,
                io: open_interface(PID, INTERFACE, Some((12, 1)))?,
            },
        };
        self.start(clip, link, Instant::now)?;
        Ok(self.grant())
    }
    fn grant(&self) -> Weak<GameLink> {
        self.0
            .as_ref()
            .map(|s| Arc::downgrade(&s.game))
            .unwrap_or_default()
    }
    /// Explicit stop with the same owner only. On disconnect, suspend or
    /// lighting opt-out, drop the entire Display without touching hardware.
    pub fn stop(&mut self) -> Result<()> {
        if let Some(mut s) = self.0.take()
            && s.overlay.is_some()
        {
            s.clip.show(s.index, &mut s.link)?;
        }
        Ok(())
    }
    pub fn showing_game(&self) -> bool {
        self.0.as_ref().is_some_and(|s| s.overlay.is_some())
    }
    fn start(
        &mut self,
        clip: Animation,
        mut link: Link,
        mut clock: impl FnMut() -> Instant,
    ) -> Result<bool> {
        let start = clock();
        let due = start + Duration::from_millis(clip.frames[0].ms.into());
        clip.show(0, &mut link)?;
        if clip.frames.len() > 1 {
            self.0 = Some(Playback {
                link,
                clip,
                index: 0,
                game: Arc::default(),
                sample: start + SAMPLE,
                earliest: next_write(start, clock()),
                overlay: None,
                due,
            });
        }
        Ok(self.0.is_some())
    }
    pub fn tick(&mut self, now: Instant) -> Result<()> {
        if self.deadline().is_some_and(|due| now >= due)
            && let Some(mut s) = self.0.take()
        {
            s.tick(now)?;
            self.0 = Some(s);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests;
