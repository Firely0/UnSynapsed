//! Project the visible LEDs back to the v1 file canvas. Derive the
//! mapping from the game renderer itself so key layout, mouse strips,
//! single-zone averages and the Link base color use the same rules.
use super::*;

const LIVE: &str = "Disable live input, audio, screen and battery layers before exporting.";
const CONFLICT: &str =
    "This layout needs more independent lights than the Chroma animation supports.";
const FAST: &str = "Space color changes at least 33 ms apart for Chroma export.";

impl Device {
    fn dimensions(&self) -> (usize, usize) {
        match self.kind {
            Class::Keyboard if self.map.visible().any(|c| c.groups & (1 << 8) != 0) => (8, 24),
            Class::Keyboard => (6, 22),
            Class::Keypad => (4, 5),
            Class::Mouse => (9, 7),
            Class::Mousepad => (1, 15),
            Class::Headset | Class::Link => (1, 5),
        }
    }

    fn channels(&self, lights: &[Light]) -> Result<Vec<Vec<usize>>> {
        let (rows, cols) = self.dimensions();
        let count = rows * cols;
        let probes = Animation::from_frames(
            self.kind,
            rows,
            cols,
            (0..count).map(|i| {
                let mut data = vec![[0; 3]; count];
                data[i] = [255; 3];
                (Duration::from_millis(100), data)
            }),
        )?;
        let mut channels = vec![vec![]; lights.len()];
        for i in 0..count {
            let frame = probes.frame(i).context(MISMATCH)?;
            for (light, slots) in lights.iter().zip(&mut channels) {
                if self.color(&frame, light, lights.len()) != [0; 3] {
                    slots.push(i);
                }
            }
        }
        if self.kind == Class::Link {
            // CL1 is a fallback on section LEDs. Only an actual base
            // light should assign its color when sections differ.
            for slots in &mut channels {
                if slots.len() > 1 {
                    slots.retain(|i| *i != 0);
                }
            }
        }
        Ok(channels)
    }

    /// The file limit depends on the color plane. Warn before the user
    /// starts a long export that will need a lower sampling rate.
    pub fn reduced_rate(&self, t: &Timeline) -> bool {
        let (rows, cols) = self.dimensions();
        let Some(limit) = Animation::frame_limit(self.kind, rows, cols) else {
            return false;
        };
        t.length > 300_000
            && t.validate().is_ok()
            && boundaries(&t.selected(self.output))
                .is_ok_and(|(cuts, dynamic)| dynamic && needs_reduction(&cuts, limit))
    }

    /// Sample one chosen output with no hardware brightness baked into RGB.
    pub fn render(&self, timeline: &Timeline) -> Result<Animation> {
        timeline.validate()?;
        let t = timeline.selected(self.output);
        let lights = self.lights();
        ensure!(
            lights.iter().any(|l| t.uses(l.zone))
                && t.matrix_layout().is_none_or(|id| id == self.edition),
            MISMATCH
        );
        let (cuts, dynamic) = boundaries(&t)?;
        let (rows, cols) = self.dimensions();
        let cap = Animation::frame_limit(self.kind, rows, cols).context(MISMATCH)?;
        let reduce = dynamic && needs_reduction(&cuts, cap);
        // Reserve one frame at every exact boundary, then distribute
        // the remaining budget proportionally. Bound work before sampling.
        let budget = cap.checked_sub(cuts.len() - 1).context(COMPLEX)? as u64;
        let channels = self.channels(&lights)?;
        let mut frames: Vec<(Duration, Vec<Rgb>)> = Vec::new();
        let mut sample = |ms: u32, hold: u32| -> Result<()> {
            let mut plane = vec![None; rows * cols];
            for (light, slots) in lights.iter().zip(&channels) {
                let rgb = if let Some(cell) = light.cell {
                    t.pixel(ms, light.zone, self.map, cell, 0.)?
                } else {
                    t.sample(ms, light.zone, light.index, None, 0.)?
                };
                ensure!(!slots.is_empty() || rgb == [0; 3], CONFLICT);
                for &i in slots {
                    ensure!(plane[i].replace(rgb).is_none_or(|old| old == rgb), CONFLICT);
                }
            }
            if self.kind == Class::Link && plane[0].is_some_and(|v| v != [0; 3]) {
                ensure!(!plane[1..].contains(&Some([0; 3])), CONFLICT);
            }
            let colors: Vec<Rgb> = plane.into_iter().map(Option::unwrap_or_default).collect();
            let duration = Duration::from_millis(u64::from(hold));
            if let Some((last, prev)) = frames.last_mut()
                && *prev == colors
            {
                *last += duration;
            } else {
                frames.push((duration, colors));
            }
            Ok(())
        };
        for times in cuts.windows(2) {
            let span = times[1] - times[0];
            let mut count = if dynamic { samples(span) } else { 1 };
            if reduce {
                count = count.min(1 + (u64::from(span) * budget / u64::from(t.length)) as u32);
            }
            // Distribute fractional milliseconds across the interval and
            // preserve its final boundary, including at the loop seam.
            let point = |n: u32| (u64::from(span) * u64::from(n) / u64::from(count)) as u32;
            for i in 0..count {
                let start = point(i);
                sample(times[0] + start, point(i + 1) - start)?;
            }
        }
        ensure!(
            frames
                .iter()
                .all(|(d, _)| *d >= crate::chroma::animation::MIN_FRAME_DURATION),
            FAST
        );
        Animation::from_frames(self.kind, rows, cols, frames)
    }
}

fn samples(span: u32) -> u32 {
    ((span * 30 + 500) / 1000).clamp(1, (span / 33).max(1))
}

fn needs_reduction(cuts: &[u32], limit: usize) -> bool {
    cuts.windows(2)
        .map(|w| samples(w[1] - w[0]) as usize)
        .sum::<usize>()
        > limit
}

fn boundaries(t: &Timeline) -> Result<(Vec<u32>, bool)> {
    let mut cuts = BTreeSet::from([0, t.length]);
    let mut dynamic = false;
    for layer in t.layers.iter().filter(|l| l.enabled()) {
        ensure!(
            !matches!(layer.kind, Kind::Reactive | Kind::Audio | Kind::Battery)
                && !layer.motion.toggle_on_keys
                && layer.motion.trigger.is_none()
                && layer.quick.is_none()
                && layer.projection.is_none()
                && layer.ambient_average.is_none(),
            LIVE
        );
        // The last repeat can finish between sample ticks, long before
        // the clip ends. Preserve the actual transition even at a reduced rate.
        let period = layer.period();
        let end = layer
            .motion
            .finite_duration(period)
            .map_or(layer.end, |span| (layer.start + span).min(layer.end));
        cuts.extend([layer.start, end]);
        if layer.kind == Kind::Static {
            continue;
        }
        // A gradient with adjacent holds, as emitted by the importer,
        // has exact millisecond transitions. Keep even off-grid holds.
        let stops = layer.stops.iter().collect::<Vec<_>>();
        if layer.kind == Kind::Gradient
            && !layer.reverse
            && period == 1000
            && end - layer.start <= 1000
            && stops
                .windows(2)
                .all(|p| p[0].1 == p[1].1 || p[1].0 - p[0].0 == 1)
        {
            for pair in stops.windows(2) {
                let time = layer.start + u32::from(*pair[1].0);
                if time < end && pair[0].1 != pair[1].1 {
                    cuts.insert(time);
                }
            }
        } else {
            dynamic = true
        }
    }
    Ok((cuts.into_iter().collect(), dynamic))
}
