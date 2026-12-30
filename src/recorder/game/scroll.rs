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
    pub fn take(&mut self) -> Result<Vec<Pulse>> {
        self.0.take()
    }
}

const LIMIT: usize = 256;
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Pulse {
    pub step: Step,
    pub age: u64,
}

#[derive(Default, Debug)]
pub(super) struct Turns {
    residual: [i64; 2],
    queued: Vec<(Step, u32)>,
    overflow: bool,
}
impl Turns {
    // Convert high-resolution fractions into complete detents on each axis.
    pub(super) fn add(&mut self, horizontal: bool, amount: i64, unit: i64, posted: u32) {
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
            (
                if horizontal {
                    Step::HorizontalWheel(count > 0)
                } else {
                    Step::Wheel(count > 0)
                },
                posted,
            ),
            n as usize,
        ));
    }
    pub(super) fn take(&mut self, now: Option<u32>) -> Result<Vec<Pulse>> {
        ensure!(
            !self.overflow,
            "Too many wheel turns to record reliably. Try a slower take."
        );
        // On a different clock (such as an X server), align the latest
        // complete detent with this poll. Keep intervals within the batch.
        let Some(&(_, last)) = self.queued.last() else {
            return Ok(Vec::new());
        };
        let now = now.unwrap_or(last);
        Ok(self
            .queued
            .drain(..)
            .map(|(step, posted)| Pulse {
                step,
                age: crate::recorder::age_ms(now, posted),
            })
            .collect())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractions_survive_frames_without_mixing_axes_or_reordering_steps() -> Result<()> {
        let mut turns = Turns::default();
        turns.add(false, 90, 120, 0);
        turns.add(true, -90, 120, 1);
        assert!(turns.take(None)?.is_empty());
        turns.add(false, -30, 120, 2);
        turns.add(true, -30, 120, 3);
        turns.add(false, 180, 120, 13);
        turns.add(true, 1, 1, 33);
        let pulses = turns.take(None)?;
        assert_eq!(
            pulses.iter().map(|p| p.age).collect::<Vec<_>>(),
            [30, 20, 20, 0]
        );
        assert_eq!(
            pulses.into_iter().map(|p| p.step).collect::<Vec<_>>(),
            [
                Step::HorizontalWheel(false),
                Step::Wheel(true),
                Step::Wheel(true),
                Step::HorizontalWheel(true)
            ]
        );
        turns.add(false, i64::MIN, 1, 34);
        assert!(turns.take(None).is_err());
        assert!(turns.queued.is_empty());
        Ok(())
    }

    #[test]
    fn posted_detents_span_tick_wrap_and_future_stamps_do_not_jump_back() -> Result<()> {
        let mut turns = Turns::default();
        for at in [u32::MAX - 9, 3, 11] {
            turns.add(false, 1, 1, at);
        }
        let pulses = turns.take(Some(10))?;
        assert_eq!(pulses.iter().map(|p| p.age).collect::<Vec<_>>(), [20, 7, 0]);
        Ok(())
    }
}
