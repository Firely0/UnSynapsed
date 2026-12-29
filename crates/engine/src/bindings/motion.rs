//! The editor shows one stroke. Playback expands the original ordered
//! coordinates with their own waits, independent of inter-action timing.
use super::Step;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum Space {
    Screen,
    Window,
    Start,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub x: i32,
    pub y: i32,
    pub wait: u32,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub space: Space,
    pub samples: Vec<Sample>,
}

fn position(step: &Step) -> Option<(Space, Sample)> {
    let (mode, x, y) = match *step {
        Step::Cursor(x, y) => (Space::Screen, x as i32, y as i32),
        Step::Foreground(x, y) => (Space::Window, x as i32, y as i32),
        Step::Offset(x, y) => (Space::Start, x, y),
        _ => return None,
    };
    Some((mode, Sample { x, y, wait: 0 }))
}
pub fn parallel(a: &Step, b: &Step) -> bool {
    matches!((position(a),position(b)),(Some((l,_)),Some((r,_))) if l==r)
}

impl Stroke {
    pub fn validate(&self) -> Result<usize> {
        ensure!(
            self.samples.len() >= 2,
            "A mouse path needs at least two positions"
        );
        if self.space != Space::Start {
            ensure!(
                self.samples
                    .iter()
                    .all(|p| u16::try_from(p.x).is_ok() && u16::try_from(p.y).is_ok()),
                "Invalid mouse path coordinates"
            );
        }
        Ok(self.samples.len() + self.samples.iter().filter(|p| p.wait != 0).count())
    }
    pub fn duration(&self) -> u64 {
        self.samples.iter().map(|p| u64::from(p.wait)).sum()
    }
    pub fn events(&self) -> impl Iterator<Item = Step> + '_ {
        self.samples.iter().flat_map(|&Sample { x, y, wait }| {
            let action = match self.space {
                Space::Screen => Step::Cursor(x as u16, y as u16),
                Space::Window => Step::Foreground(x as u16, y as u16),
                Space::Start => Step::Offset(x, y),
            };
            std::iter::once(action).chain((wait != 0).then_some(Step::Delay(wait)))
        })
    }
    /// Round the cumulative time, not each interval. Even a one
    /// millisecond gesture ends at exactly the requested time.
    pub fn retimed(&self, ms: u32) -> Self {
        let mut next = self.clone();
        let old = self.duration();
        let span = if old == 0 {
            self.samples.len().saturating_sub(1).max(1) as u64
        } else {
            old
        };
        let mut elapsed = 0;
        let mut last = 0;
        for (i, p) in next.samples.iter_mut().enumerate() {
            elapsed += if old == 0 {
                u64::from(i + 1 < self.samples.len())
            } else {
                u64::from(p.wait)
            };
            let at = ((u128::from(elapsed) * u128::from(ms) + u128::from(span / 2))
                / u128::from(span)) as u32;
            p.wait = at - last;
            last = at;
        }
        next
    }
}

/// Use only with a new recording or the decoded samples of a single
/// imported movement row. Never absorb hand-edited cursor rows or pauses.
pub fn collect(steps: &mut Vec<Step>, start: usize, buffer: bool) {
    let tail = steps.split_off(start);
    let mut i = 0;
    while i < tail.len() {
        let Some((space, p)) = position(&tail[i]) else {
            steps.push(tail[i].clone());
            i += 1;
            continue;
        };
        let begin = i;
        let mut points = vec![p];
        i += 1;
        loop {
            let wait = match tail.get(i) {
                Some(&Step::Delay(n)) if n > 0 => Some(n),
                _ => None,
            };
            let next = i + usize::from(wait.is_some());
            let Some((_, p)) = tail
                .get(next)
                .and_then(position)
                .filter(|(s, _)| *s == space)
            else {
                if buffer && next == tail.len() && points.len() > 1 {
                    points.last_mut().unwrap().wait = wait.unwrap_or_default();
                    i = next;
                }
                break;
            };
            points.last_mut().unwrap().wait = wait.unwrap_or_default();
            points.push(p);
            i = next + 1;
        }
        steps.push(if points.len() == 1 {
            tail[begin].clone()
        } else {
            Step::Path(
                Stroke {
                    space,
                    samples: points,
                }
                .into(),
            )
        });
    }
}

impl super::Sequence {
    /// An older import may have stored the same points as separate
    /// cursor/delay rows. Reuse that entry and all its existing bindings.
    pub(crate) fn same_import(&self, other: &Self) -> bool {
        self.name == other.name && self.same_actions(other)
    }

    /// Compare editor actions, including exact waits and verified call names.
    /// Encoding would flatten loops and reject valid desktop-only actions.
    pub(crate) fn same_actions(&self, other: &Self) -> bool {
        fn events(s: &[Step]) -> impl Iterator<Item = Step> + '_ {
            s.iter().flat_map(|step| {
                let path = if let Step::Path(path) = step {
                    Some(path.as_ref())
                } else {
                    None
                };
                path.into_iter()
                    .flat_map(Stroke::events)
                    .chain(path.is_none().then(|| step.clone()))
            })
        }
        self.steps == other.steps
            || (self
                .steps
                .iter()
                .chain(&other.steps)
                .any(|s| matches!(s, Step::Path(_)))
                && events(&self.steps).eq(events(&other.steps)))
    }
}

pub fn size(steps: &[Step]) -> usize {
    steps
        .iter()
        .map(|s| {
            if let Step::Path(p) = s {
                p.samples.len() + p.samples.iter().filter(|p| p.wait > 0).count()
            } else {
                1
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::{Sequence, Step::*};
    fn seq(steps: Vec<Step>) -> Sequence {
        Sequence {
            name: "Draw".into(),
            steps,
        }
    }
    #[test]
    fn group_keeps_timing_button_order_and_existing_import_identity() -> Result<()> {
        let raw = seq(vec![
            LoopStart(2),
            Buttons(1),
            Delay(80),
            Cursor(1, 2),
            Delay(12),
            Cursor(3, 4),
            Cursor(6, 7),
            Delay(20),
            Buttons(0),
            LoopEnd,
        ]);
        let mut grouped = raw.clone();
        collect(&mut grouped.steps, 0, false);
        assert!(matches!(
            &grouped.steps[..],
            [
                LoopStart(2),
                Buttons(1),
                Delay(80),
                Path(_),
                Delay(20),
                Buttons(0),
                LoopEnd
            ]
        ));
        assert_eq!(grouped.duration_ms(), 224);
        assert_eq!(
            grouped.expand_with(&Default::default(), true)?,
            raw.expand_with(&Default::default(), true)?
        );
        assert!(grouped.encode().is_err() && raw.encode().is_err());
        assert!(grouped.same_import(&raw));
        assert!(!grouped.same_import(&seq(vec![Cursor(1, 2)])));
        assert_eq!(size(&grouped.steps), raw.steps.len());
        Ok(())
    }

    #[test]
    fn local_paths_retain_final_wait_and_exact_retiming() -> Result<()> {
        let mut raw = vec![
            Offset(-2, 4),
            Delay(18),
            Offset(20, 101),
            Delay(20),
            Offset(4, -8),
            Delay(3),
        ];
        let flat = raw.clone();
        collect(&mut raw, 0, true);
        let [Path(stroke)] = raw.as_slice() else {
            panic!()
        };
        assert_eq!(stroke.duration(), 41);
        let p = stroke.retimed(23);
        assert_eq!(p.duration(), 23);
        assert_eq!(p.samples[0].wait, 10);
        assert_eq!(p.retimed(0).retimed(1).duration(), 1);
        let s = seq(raw);
        assert!(s.expanded_steps().is_err());
        assert_eq!(s.expand_with(&Default::default(), true)?, flat);
        let roundtrip: Sequence = serde_json::from_slice(&serde_json::to_vec(&s)?)?;
        assert_eq!(s, roundtrip);
        Ok(())
    }

    #[test]
    fn stop_at_spaces_and_nonnumeric_waits_and_bound_all_expansion() {
        let mut raw = vec![
            Cursor(2, 5),
            RandomDelay(10, 30),
            Cursor(7, 8),
            Foreground(6, 3),
            Delay(0),
            Foreground(7, 9),
            Offset(2, 5),
        ];
        let before = raw.clone();
        collect(&mut raw, 0, false);
        assert_eq!(raw, before);
        let mut p = Stroke {
            space: Space::Window,
            samples: vec![
                Sample {
                    x: -1,
                    y: 0,
                    wait: 0
                };
                2
            ],
        };
        assert!(p.validate().is_err());
        p.space = Space::Start;
        p.samples.resize(8200, p.samples[0]);
        let s = seq(vec![Path(p.into())]);
        assert!(s.validate_structure().is_ok());
        assert!(s.expand_with(&Default::default(), true).is_err());
        assert!(
            seq(vec![s.steps[0].clone(); 13])
                .validate_structure()
                .is_err()
        );
    }
}
