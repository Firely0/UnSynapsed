//! Group identical holds and light selections. Independently try exact
//! stepped gradients for fast-changing colors. Both candidates are bounded
//! by the native layer limit, even for very long strip animations.
use super::*;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    start: u32,
    end: u32,
    stops: BTreeMap<u16, Rgb>,
}

#[derive(Default)]
struct Layers(BTreeMap<Span, BTreeSet<u16>>);

impl Layers {
    fn fits(&self) -> bool {
        self.0.len() <= 32
    }

    fn add(&mut self, id: u16, mut changes: &[(u32, Rgb)], length: u32, pack: bool) {
        while let Some(&(start, color)) = changes.first() {
            if !self.fits() {
                return;
            }
            if color == [0; 3] && (start != 0 || changes.len() != 1) {
                changes = &changes[1..];
                continue;
            }
            let mut count = 1;
            let end_of = |n: usize| changes.get(n).map_or(length, |v| v.0);
            if pack {
                // One stop per millisecond in a 1000 ms period. Adjacent
                // stops on either side of a change leave no interpolated
                // samples. At 33 ms per frame there are at most 62 stops.
                while count < changes.len() && end_of(count + 1) - start <= 1000 {
                    count += 1;
                }
            }
            let mut stops = BTreeMap::from([(0, color)]);
            let mut last = color;
            for &(time, next) in &changes[1..count] {
                let t = (time - start) as u16;
                stops.insert(t - 1, last);
                stops.insert(t, next);
                last = next;
            }
            stops.insert(1000, last);
            let span = Span {
                start,
                end: end_of(count),
                stops,
            };
            self.0.entry(span).or_default().insert(id);
            changes = &changes[count..];
        }
    }

    fn build(self, device: &Device) -> Vec<Layer> {
        self.0
            .into_iter()
            .map(|(span, cells)| {
                let stepped = span.stops.len() > 2;
                let mut layer = Layer::new(
                    if stepped {
                        Kind::Gradient
                    } else {
                        Kind::Static
                    },
                    span.end,
                );
                if stepped {
                    layer.motion.period = Some(1000)
                }
                layer.start = span.start;
                layer.stops = span.stops;
                layer.target = Some(device.output);
                if device.pixels() {
                    layer.pixels = Some(layout::Selection {
                        layout: device.edition,
                        cells,
                    });
                } else {
                    layer.mask = cells.into_iter().map(|id| id as u8).collect();
                }
                layer
            })
            .collect()
    }
}

impl Device {
    pub(super) fn timeline(&self, clip: &Animation) -> Result<Timeline> {
        ensure!(self.kind == clip.kind(), MISMATCH);
        ensure!(
            clip.duration() <= Duration::from_millis(u64::from(MAX_LENGTH)),
            COMPLEX
        );
        // Round cumulative positions, never individual holds. Repeat a
        // sub-100 ms loop as a whole to keep the same playback speed.
        let mut elapsed = Duration::ZERO;
        let millis = |d: Duration| (d.as_secs_f64() * 1000.).round() as u32;
        let mut frames = Vec::new();
        let mut colored = false;
        while millis(elapsed) < 100 {
            for index in 0..clip.frame_count() {
                colored |= clip
                    .colors(index)
                    .is_some_and(|c| c.iter().any(|v| *v != [0; 3]));
                frames.push((millis(elapsed), clip.frame(index).context(MISMATCH)?));
                elapsed += clip.frame_duration(index).context(MISMATCH)?;
            }
        }
        let length = millis(elapsed);
        let lights = self.lights();
        let mut visible = false;
        let mut flat = Layers::default();
        let mut packed = Layers::default();
        let mut changes = Vec::new();
        for light in &lights {
            changes.clear();
            for (time, frame) in &frames {
                let rgb = self.color(frame, light, lights.len());
                visible |= rgb != [0; 3];
                if changes.last().is_none_or(|&(_, last)| last != rgb) {
                    changes.push((*time, rgb));
                }
            }
            // A matrix clears unselected cells. Independent effects need
            // an explicit dark layer for any zones that never light up.
            if self.pixels()
                && !crate::catalog::scenes::independent_effects(self.output)
                && colored
                && changes.as_slice() == [(0, [0; 3])]
            {
                continue;
            }
            flat.add(light.id(), &changes, length, false);
            packed.add(light.id(), &changes, length, true);
            ensure!(flat.fits() || packed.fits(), COMPLEX);
        }
        ensure!(!colored || visible, EMPTY);
        let best = if flat.0.len() <= packed.0.len() {
            flat
        } else {
            packed
        };
        let timeline = Timeline {
            length,
            layers: best.build(self),
            ..Default::default()
        };
        timeline.validate()?;
        Ok(timeline)
    }
}
