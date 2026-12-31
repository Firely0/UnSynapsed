//! A session-local comparison against the listener's usual playback level.
//! Only aggregate levels from the chosen output reach this detector. It
//! cannot tell speech, music, games or other playback apart.
use super::{Reading, Session, State, Status};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const CALIBRATION: Duration = Duration::from_secs(2);
const CLIP_HOLD: Duration = Duration::from_secs(1);
const REFRACTORY: Duration = Duration::from_millis(900);
const FRESH: Duration = Duration::from_millis(160);
pub(super) const UI_LIMIT: Duration = Duration::from_millis(500);
const LIMIT: Duration = Duration::from_secs(15 * 60);

/// A separate, time-limited permission for one seat. Players never use
/// the process-wide lighting selection or open a replacement monitor.
pub(crate) struct ImpactSource {
    run: Weak<State>,
    approved: Instant,
    interruption: Option<Instant>,
}

impl Session {
    pub(crate) fn impact_source(&self) -> Result<ImpactSource> {
        let approved = Instant::now();
        let (energy, _) = fresh(&self.0, approved, approved, true)?;
        Ok(ImpactSource {
            run: Arc::downgrade(&self.0),
            approved,
            interruption: energy.interruption,
        })
    }

    pub fn accepts_impacts(&self) -> bool {
        self.impact_source().is_ok()
    }
}

fn fresh(run: &State, now: Instant, approved: Instant, starting: bool) -> Result<(Energy, bool)> {
    let mut state = run.lock().map_err(|_| anyhow::anyhow!(super::STOPPED))?;
    let status = state.check(now);
    let energy = status.frame(starting)?.energy().context(super::SELECT)?;
    ensure!(energy.calibrated(), super::CALIBRATING);
    ensure!(!energy.too_loud(), super::LOUD);
    ensure!(
        approved >= state.impacts_from
            && now.saturating_duration_since(state.heartbeat) < UI_LIMIT
            && now.saturating_duration_since(energy.at) <= FRESH,
        "Haptic request expired."
    );
    Ok((
        energy,
        matches!(status, Status::Live { sounding: true, .. }),
    ))
}

impl ImpactSource {
    pub(crate) fn start(&self) -> Result<()> {
        self.current(Instant::now(), true).map(drop)
    }

    pub(crate) fn latest(&self, now: Instant) -> Result<Option<Instant>> {
        self.current(now, false)
    }

    fn current(&self, now: Instant, starting: bool) -> Result<Option<Instant>> {
        ensure!(
            now >= self.approved && now.duration_since(self.approved) < LIMIT,
            "Haptic request expired."
        );
        let run = self.run.upgrade().context(super::STOPPED)?;
        let (energy, sounding) = fresh(&run, now, self.approved, starting)?;
        ensure!(
            energy.interruption == self.interruption,
            "Haptic request expired."
        );
        if !sounding {
            return Ok(None);
        }
        Ok(energy.hit.filter(|&hit| {
            hit > self.approved
                && hit <= energy.at
                && hit <= now
                && now.duration_since(hit) <= FRESH
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Energy {
    at: Instant,
    progress: u8,
    amount: u8,
    loud: bool,
    hit: Option<Instant>,
    /// A stalled source or a clipped block revokes earlier pulse approvals
    /// even if the seat worker is busy and misses that particular frame.
    interruption: Option<Instant>,
}

impl Energy {
    fn pending(at: Instant) -> Self {
        Self {
            at,
            progress: 0,
            amount: 0,
            loud: false,
            hit: None,
            interruption: None,
        }
    }

    pub fn progress(self) -> u8 {
        self.progress
    }
    pub fn calibrated(self) -> bool {
        self.progress == 100
    }
    pub fn amount(self) -> u8 {
        self.amount
    }
    pub fn too_loud(self) -> bool {
        self.loud
    }
    pub fn impact(self) -> bool {
        self.hit.is_some_and(|hit| hit.elapsed() <= FRESH)
    }

    pub(super) fn level(self) -> f32 {
        (f32::from(self.amount) / 100.).powi(2)
    }

    /// Hue follows the calibrated average. The layer can still change
    /// brightness and the height of a keyboard meter with its gain.
    pub fn color(self, level: f32) -> [u8; 3] {
        const BLUE: [u8; 3] = [38, 74, 255];
        const TURQUOISE: [u8; 3] = [10, 206, 177];
        const AMBER: [u8; 3] = [255, 122, 10];
        let (a, b, step) = if self.amount < 50 {
            (BLUE, TURQUOISE, self.amount)
        } else {
            (TURQUOISE, AMBER, self.amount - 50)
        };
        let t = f32::from(step) / 50.;
        let brightness = level.clamp(0., 1.).sqrt();
        std::array::from_fn(|i| {
            let color = f32::from(a[i]) * (1. - t) + f32::from(b[i]) * t;
            (color * brightness).round() as u8
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(progress: u8, amount: u8, loud: bool, hit: Option<Instant>) -> Self {
        assert!(progress <= 100 && amount <= 100);
        let at = hit.unwrap_or_else(Instant::now);
        Self {
            progress,
            amount,
            loud,
            hit,
            interruption: loud.then_some(at),
            ..Self::pending(at)
        }
    }
}

#[derive(Default)]
pub(super) struct Detector {
    current: Option<Energy>,
    measured: Duration,
    squares: f32,
    average: f32,
    smooth: f32,
    quiet_until: Option<Instant>,
    attacks: Attacks,
}

impl Detector {
    pub(super) fn sample(&mut self, frame: Reading) -> Energy {
        let mut next = self.current.unwrap_or_else(|| Energy::pending(frame.at));
        // Readers and endpoint callbacks may tick at different cadences.
        // Never count the same audio twice or infer an onset across a gap.
        if self.current.is_some() && frame.at <= next.at {
            return next;
        }
        let elapsed = frame.at.saturating_duration_since(next.at);
        next.at = frame.at;
        let overload = frame.peak >= 0.97 || frame.rms >= 0.45;
        if overload {
            self.quiet_until = Some(frame.at + CLIP_HOLD);
        }
        if overload || elapsed > FRESH {
            next.interruption = Some(frame.at);
        }
        next.loud = self.quiet_until.is_some_and(|until| frame.at < until);
        let calibrated = next.calibrated();
        if !calibrated && !next.loud && frame.rms >= 0.004 {
            // A few isolated samples cannot represent a long stretch of audio.
            let weight = elapsed
                .min(Duration::from_millis(60))
                .min(CALIBRATION - self.measured);
            self.measured += weight;
            self.squares += frame.rms.powi(2) * weight.as_secs_f32();
            next.progress = (100 * self.measured.as_micros() / CALIBRATION.as_micros()) as u8;
            if next.calibrated() {
                self.average = (self.squares / CALIBRATION.as_secs_f32())
                    .sqrt()
                    .clamp(0.015, 0.32);
            }
        }
        let armed = calibrated && !next.loud && elapsed <= FRESH;
        if self.attacks.sample(frame, elapsed, self.average, armed) {
            next.hit = Some(frame.at);
        }
        if !armed
            || !frame.sounding()
            || next
                .hit
                .is_some_and(|at| frame.at.duration_since(at) > FRESH)
        {
            next.hit = None;
        }
        if next.calibrated() {
            // Project +/-18 dB around the reference into a smooth color
            // scale. Let actual silence fade quickly, independent of fps.
            let relative = frame.rms / self.average;
            let target = (0.5 + 20. * relative.log10() / 36.).clamp(0., 1.);
            let tau = if !frame.sounding() {
                0.09
            } else if target > self.smooth {
                0.23
            } else {
                0.7
            };
            let weight = 1. - (-elapsed.as_secs_f32() / tau).exp();
            self.smooth += (target - self.smooth) * weight;
            next.amount = (100. * self.smooth).round() as u8;
        }
        self.current = Some(next);
        next
    }
}

/// Require a new low-frequency attack, a simultaneous rise across the
/// spectrum and a sudden increase in level. A single loud note or a
/// sustained bass sound alone is insufficient.
#[derive(Default)]
struct Attacks {
    peak: [f32; 32],
    rms: f32,
    until: Option<Instant>,
}

impl Attacks {
    fn sample(&mut self, frame: Reading, elapsed: Duration, average: f32, armed: bool) -> bool {
        let low = frame.bands[..3].iter().copied().max().unwrap();
        let prior = self.peak[..3].iter().copied().fold(0., f32::max);
        let mut broad = 0;
        let mut high = 0;
        let dt = elapsed.as_secs_f32();
        for (i, (&band, held)) in frame.bands.iter().zip(&mut self.peak).enumerate() {
            if i >= 9 && band >= 22 && f32::from(band) >= *held + 8. {
                broad += 1;
                high += usize::from(i >= 17);
            }
            *held = f32::from(band).max(*held - 70. * dt);
        }
        let hit = armed
            && self.until.is_none_or(|until| frame.at >= until)
            && low >= 35
            && f32::from(low) >= prior + 8.
            && broad >= 5
            && high >= 2
            && frame.peak >= 0.24
            && frame.peak >= frame.rms * 2.1
            && frame.rms >= 0.07
            && frame.rms >= average * 1.6
            && frame.rms >= self.rms * 2.4;
        self.rms = frame.rms.max(self.rms * (-dt / 0.32).exp());
        if hit {
            self.until = Some(frame.at + REFRACTORY);
        }
        hit
    }
}
