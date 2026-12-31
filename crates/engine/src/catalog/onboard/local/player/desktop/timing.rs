//! Requested intervals only. Inspect the bounded, validated timeline once,
//! without running a player, sampling random delays or following repeat modes.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DraftTiming {
    /// Includes section markers and waits, which also count toward the cap.
    pub rows: usize,
    pub delays: Delays,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delays {
    PerPass(u64, u64),
    PerPress(u64, u64),
    /// Press, one Hold iteration and Release have separate lifetimes.
    Phases([(u64, u64); 3]),
}

impl Delays {
    /// Compare only a single pass, command or phase. Even a short timeline
    /// can expire for other reasons, such as repeating a Hold indefinitely.
    pub fn reaches_shortcut_limit(self) -> bool {
        let high = match self {
            Self::PerPass(_, high) | Self::PerPress(_, high) => high,
            Self::Phases(parts) => parts.into_iter().map(|(_, high)| high).max().unwrap_or(0),
        };
        Duration::from_millis(high) >= SESSION_LIMIT
    }
}

pub fn shortcut_timing(draft: &Sequence, library: &[Sequence]) -> Result<DraftTiming> {
    let steps = draft.local_steps(library, validate_steps)?;
    Ok(summarize(&steps))
}

pub fn mapping_timing(draft: &Sequence, library: &[Sequence]) -> Result<DraftTiming> {
    Ok(summarize(&mapping_steps(draft, library)?))
}

fn interval(steps: &[Step]) -> (u64, u64) {
    let (mut low, mut high) = (0, 0);
    for step in steps {
        let (a, b) = match *step {
            Step::Delay(ms) => (ms, ms),
            Step::RandomDelay(a, b) => (a, b),
            _ => continue,
        };
        low += u64::from(a);
        high += u64::from(b);
    }
    (low, high)
}

fn summarize(steps: &[Step]) -> DraftTiming {
    debug_assert!(steps.len() <= Sequence::MAX_PLAYBACK_EVENTS);
    let delays = match steps.split_first() {
        Some((Step::Part(first), rest)) => {
            let mut sections = rest.split(|s| matches!(s, Step::Part(_))).map(interval);
            if *first == MacroPart::Sequence {
                // Each press advances one command. Adding all their delays
                // would imply the entire sequence runs on the first press.
                let (low, high) = sections
                    .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
                    .unwrap_or_default();
                Delays::PerPress(low, high)
            } else {
                Delays::Phases(std::array::from_fn(|_| sections.next().unwrap_or_default()))
            }
        }
        _ => {
            let (low, high) = interval(steps);
            Delays::PerPass(low, high)
        }
    };
    DraftTiming {
        rows: steps.len(),
        delays,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::motion::{Sample, Space, Stroke};
    use Step::*;

    fn draft(steps: Vec<Step>) -> Sequence {
        Sequence {
            name: "Timing".into(),
            steps,
        }
    }

    #[test]
    fn count_expanded_text_and_requested_waits_from_calls_paths_and_double_clicks() -> Result<()> {
        let child = Sequence {
            name: "Child".into(),
            steps: vec![
                DoubleClick(true),
                DoubleClick(false),
                RandomDelay(1, 5),
                Path(
                    Stroke {
                        space: Space::Start,
                        samples: vec![
                            Sample {
                                x: -5,
                                y: 1,
                                wait: 3,
                            },
                            Sample {
                                x: 4,
                                y: 8,
                                wait: 7,
                            },
                        ],
                    }
                    .into(),
                ),
            ],
        };
        let root = draft(vec![
            Text("Z".into()),
            LoopStart(2),
            Macro(child.name.clone()),
            LoopEnd,
            Delay(1),
        ]);
        let library = [child];
        let shortcut = shortcut_timing(&root, &library)?;
        let mapping = mapping_timing(&root, &library)?;
        assert_eq!(shortcut.rows, 22);
        assert_eq!(mapping.rows, 25);
        assert_eq!(shortcut.delays, Delays::PerPass(43, 51));
        assert_eq!(mapping.delays, shortcut.delays);
        Ok(())
    }

    #[test]
    fn separate_commands_and_hold_iterations_are_never_added_together() -> Result<()> {
        let marker = Part(MacroPart::Sequence);
        let seq = draft(vec![
            marker.clone(),
            Wheel(false),
            Delay(700),
            marker.clone(),
            RandomDelay(2, 6),
            Wheel(true),
            Delay(300),
            marker,
            Wheel(true),
            Delay(600),
            Delay(200),
        ]);
        let phases = draft(vec![
            Part(MacroPart::Press),
            Down(4),
            Delay(2),
            Part(MacroPart::Hold),
            Wheel(false),
            RandomDelay(15, 20),
            Part(MacroPart::Release),
            Up(4),
        ]);
        for read in [mapping_timing, shortcut_timing] {
            assert_eq!(read(&seq, &[])?.delays, Delays::PerPress(302, 800));
            assert_eq!(
                read(&phases, &[])?.delays,
                Delays::Phases([(2, 2), (15, 20), (0, 0)])
            );
            let empty = draft(vec![
                Part(MacroPart::Press),
                Part(MacroPart::Hold),
                Wheel(true),
                Part(MacroPart::Release),
            ]);
            assert_eq!(read(&empty, &[])?.delays, Delays::Phases([(0, 0); 3]));
        }
        Ok(())
    }

    #[test]
    fn preview_respects_the_compile_budget_and_the_shortcut_limit() -> Result<()> {
        let count = Sequence::MAX_PLAYBACK_EVENTS as u32 / 2;
        let full = draft(vec![LoopStart(count), Wheel(true), Delay(60_000), LoopEnd]);
        for read in [mapping_timing, shortcut_timing] {
            let timing = read(&full, &[])?;
            assert_eq!(timing.rows, Sequence::MAX_PLAYBACK_EVENTS);
            let ms = u64::from(count) * 60_000;
            assert_eq!(timing.delays, Delays::PerPass(ms, ms));
            assert!(timing.delays.reaches_shortcut_limit());
            let mut overflow = full.clone();
            overflow.steps.push(Wheel(false));
            assert!(read(&overflow, &[]).is_err());
            let over = draft(vec![LoopStart(99_999), Wheel(true), LoopEnd]);
            assert!(read(&over, &[]).is_err());
            for (last, limit) in [(4999, false), (5000, true)] {
                let draft = draft(vec![
                    Wheel(true),
                    Delay(60_000),
                    Delay(55_000),
                    RandomDelay(0, last),
                ]);
                assert_eq!(read(&draft, &[])?.delays.reaches_shortcut_limit(), limit);
            }
        }
        Ok(())
    }
}
