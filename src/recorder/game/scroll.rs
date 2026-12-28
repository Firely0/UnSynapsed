//! Opt-in wheel steps during an active game take. Each listener lives
//! inside one take, starts after the countdown and cannot block an event.
use super::{Step, Target};
use anyhow::{Result, ensure};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

pub(super) struct Input(platform::Wheel);
impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recording wheel")
    }
}
impl Input {
    pub fn open(target: &Target) -> Result<Self> {
        ensure!(target.focused(), "The game window changed.");
        Ok(Self(platform::Wheel::open(target)?))
    }
    pub fn take(&mut self) -> Result<Vec<Step>> {
        self.0.take()
    }
}

const LIMIT: usize = 256;
#[derive(Default, Debug)]
pub(super) struct Turns {
    residual: [i64; 2],
    queued: Vec<Step>,
    overflow: bool,
}
impl Turns {
    // Convert high-resolution fractions into complete detents on each axis.
    pub(super) fn add(&mut self, horizontal: bool, amount: i64, unit: i64) {
        let slot = &mut self.residual[horizontal as usize];
        let delta = slot.saturating_add(amount);
        *slot = delta % unit;
        let count = delta / unit;
        let n = count.unsigned_abs();
        if n > (LIMIT - self.queued.len()) as u64 {
            self.overflow = true;
            return;
        }
        self.queued.extend(std::iter::repeat_n(
            if horizontal {
                Step::HorizontalWheel(count > 0)
            } else {
                Step::Wheel(count > 0)
            },
            n as usize,
        ));
    }
    pub(super) fn take(&mut self) -> Result<Vec<Step>> {
        ensure!(
            !self.overflow,
            "Too many wheel turns to record reliably. Try a slower take."
        );
        Ok(std::mem::take(&mut self.queued))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractions_survive_frames_without_mixing_axes_or_reordering_steps() -> Result<()> {
        let mut turns = Turns::default();
        turns.add(false, 90, 120);
        turns.add(true, -90, 120);
        assert!(turns.take()?.is_empty());
        turns.add(false, -30, 120);
        turns.add(true, -30, 120);
        turns.add(false, 180, 120);
        turns.add(true, 1, 1);
        assert_eq!(
            turns.take()?,
            [
                Step::HorizontalWheel(false),
                Step::Wheel(true),
                Step::Wheel(true),
                Step::HorizontalWheel(true)
            ]
        );
        turns.add(false, i64::MIN, 1);
        assert!(turns.take().is_err());
        assert!(turns.queued.is_empty());
        Ok(())
    }
}
