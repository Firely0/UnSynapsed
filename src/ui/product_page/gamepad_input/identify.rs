//! Optional, session-only labels for an unknown driver layout. The user
//! demonstrates each control, releases it and reviews a live preview.
//! No assignment, calibration, profile or device data is changed.
use super::{Mapped, Reading, Target};
use crate::{i18n::tr, ui::style::*};
use eframe::egui::Ui;

#[cfg(test)]
mod tests;

const STABLE: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Movement {
    Axis(usize, bool),
    Button(usize),
    Hat(usize),
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    #[default]
    Rest,
    Move,
    Release,
    Conflict,
    Review,
    Confirmed,
}
#[derive(Default)]
pub(super) struct Guide {
    phase: Phase,
    rest: Vec<f32>,
    stable: u8,
    movement: Option<Movement>,
    hits: Vec<Movement>,
}

impl Target {
    fn prompts(self) -> &'static [&'static str] {
        match self {
            Self::Overview => &[],
            Self::Dpad => &["D-pad up", "D-pad down", "D-pad left", "D-pad right"],
            Self::Triggers => &[
                "Left trigger",
                "Right trigger",
                "Left trigger",
                "Right trigger",
            ],
            Self::Sticks => &[
                "Left stick right",
                "Left stick left",
                "Left stick up",
                "Left stick down",
                "Right stick right",
                "Right stick left",
                "Right stick up",
                "Right stick down",
            ],
        }
    }

    pub(super) fn can_identify(self, sample: &Reading) -> bool {
        match self {
            Self::Dpad => sample.buttons.len() >= 4 || !sample.hats.is_empty(),
            Self::Sticks => sample.axes.len() >= 4,
            Self::Triggers => sample.axes.len() >= 2,
            Self::Overview => false,
        }
    }
}

fn released(sample: &Reading) -> bool {
    !sample.buttons.contains(&true) && sample.hats.iter().all(|&h| h == 0)
}

impl Guide {
    fn centered(&self, sample: &Reading) -> bool {
        self.rest.len() == sample.axes.len()
            && self
                .rest
                .iter()
                .zip(&sample.axes)
                .all(|(a, b)| (a - b).abs() < 0.1)
    }

    // Separate analog axes only. In particular, a shared Z axis for two
    // triggers cannot identify both pressures when pressed together.
    fn isolate(&self, target: Target, s: &Reading) -> Result<Option<Movement>, ()> {
        use Movement::*;
        let mut axes = self
            .rest
            .iter()
            .zip(&s.axes)
            .enumerate()
            .filter(|(_, (rest, now))| (*rest - *now).abs() >= 0.17);
        let first = axes.next();
        if axes.next().is_some() {
            return Err(());
        }
        if target == Target::Dpad {
            if first.is_some() {
                return Err(());
            }
            let mut buttons = s.buttons.iter().enumerate().filter(|(_, down)| **down);
            let mut hats = s.hats.iter().enumerate().filter(|(_, value)| **value != 0);
            let hit = match (buttons.next(), hats.next()) {
                (Some((i, _)), None) => Some(Button(i)),
                (None, Some((i, &value))) if value == [1, 5, 7, 3][self.hits.len()] => Some(Hat(i)),
                (None, None) => None,
                _ => return Err(()),
            };
            if buttons.next().is_some() || hats.next().is_some() {
                return Err(());
            }
            return Ok(hit);
        }
        if !released(s) {
            return Err(());
        }
        let Some((index, (&rest, &now))) = first else {
            return Ok(None);
        };
        let min_travel = match target {
            Target::Sticks if (0.35..=0.65).contains(&rest) => 0.33,
            Target::Triggers if !(0.15..=0.85).contains(&rest) => 0.7,
            _ => return Err(()),
        };
        Ok(((now - rest).abs() >= min_travel).then_some(Axis(index, now > rest)))
    }

    fn accepts(&self, target: Target, hit: Movement) -> bool {
        use Movement::*;
        let n = self.hits.len();
        match (target, hit) {
            (Target::Sticks, Axis(i, positive)) if n % 2 == 1 => {
                self.hits.last() == Some(&Axis(i, !positive))
            }
            (Target::Triggers, _) if n >= 2 => self.hits[n - 2] == hit,
            (Target::Triggers | Target::Sticks, Axis(i, _)) => !self
                .hits
                .iter()
                .any(|h| matches!(h, Axis(other, _) if *other == i)),
            (Target::Dpad, Hat(_)) => self.hits.iter().all(|h| *h == hit),
            (Target::Dpad, Button(_)) => self
                .hits
                .iter()
                .all(|h| matches!(h, Button(_)) && *h != hit),
            _ => false,
        }
    }

    /// Called once per fresh OS snapshot. Rendering the same reading any
    /// number of times cannot satisfy a hold or a return to rest.
    pub(super) fn sample(&mut self, target: Target, s: &Reading) {
        let next = match self.phase {
            Phase::Rest => {
                if !released(s) {
                    self.stable = 0;
                    return;
                }
                if self.stable == 0 || !self.centered(s) {
                    self.rest.clone_from(&s.axes);
                    self.stable = 0;
                }
                Phase::Move
            }
            Phase::Move => {
                let Ok(hit) = self.isolate(target, s) else {
                    self.phase = Phase::Conflict;
                    return;
                };
                if hit.is_none() || hit != self.movement {
                    self.stable = 0;
                    self.movement = hit;
                    if hit.is_none() {
                        return;
                    }
                }
                Phase::Release
            }
            Phase::Release => {
                if !released(s) || !self.centered(s) {
                    self.stable = 0;
                    return;
                }
                if self.hits.len() == target.prompts().len() {
                    Phase::Review
                } else {
                    Phase::Move
                }
            }
            _ => return,
        };
        self.stable += 1;
        if self.stable < STABLE {
            return;
        }
        if let Some(hit) = self.movement.take() {
            if !self.accepts(target, hit) {
                self.phase = Phase::Conflict;
                return;
            }
            self.hits.push(hit);
        }
        self.stable = 0;
        self.phase = next;
    }

    fn mapping(&self, target: Target, sample: &Reading) -> Option<Mapped> {
        use Movement::*;
        let mut output = Mapped::default();
        let axis = |step| {
            let &Axis(index, positive) = self.hits.get(step)? else {
                return None;
            };
            let value = *sample.axes.get(index)?;
            Some(if positive { value } else { 1. - value })
        };
        match target {
            Target::Sticks => {
                let signed = |i| axis(i).map(|value| 2. * value - 1.);
                output.sticks = Some([[signed(0)?, signed(2)?], [signed(4)?, signed(6)?]]);
            }
            Target::Triggers => output.triggers = Some([axis(0)?, axis(1)?]),
            Target::Dpad => {
                output.dpad = Some(match *self.hits.as_slice() {
                    [Button(u), Button(d), Button(l), Button(r)] => [
                        *sample.buttons.get(u)?,
                        *sample.buttons.get(d)?,
                        *sample.buttons.get(l)?,
                        *sample.buttons.get(r)?,
                    ],
                    [Hat(i), Hat(_), Hat(_), Hat(_)] => {
                        let h = *sample.hats.get(i)?;
                        [
                            matches!(h, 8 | 1 | 2),
                            matches!(h, 4..=6),
                            matches!(h, 6..=8),
                            matches!(h, 2..=4),
                        ]
                    }
                    _ => return None,
                });
            }
            Target::Overview => return None,
        }
        Some(output)
    }

    pub(super) fn confirmed(&self, target: Target, sample: &Reading) -> Option<Mapped> {
        if self.phase != Phase::Confirmed {
            return None;
        }
        self.mapping(target, sample)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, target: Target, sample: &Reading) -> bool {
        let prompts = target.prompts();
        match self.phase {
            Phase::Rest => caption(ui, tr("Release all controls before testing.")),
            Phase::Release => caption(ui, tr("Release")),
            Phase::Move => {
                let n = self.hits.len();
                caption(ui, tr("Move only the control shown and hold it briefly."));
                ui.strong(format!(
                    "{} / {} · {}",
                    n + 1,
                    prompts.len(),
                    tr(prompts[n])
                ));
            }
            Phase::Review => {
                caption(
                    ui,
                    tr("Check the labels before confirming. They apply only to this test."),
                );
                if let Some(mapped) = self.mapping(target, sample) {
                    super::meters::preview(ui, mapped);
                    if primary(ui, tr("Confirm"), true) {
                        self.phase = Phase::Confirmed;
                    }
                }
            }
            Phase::Confirmed => {
                caption(ui, tr("Using your labels for this test only."));
                return !command(ui, tr("Reset")).clicked();
            }
            Phase::Conflict => {
                caption(
                    ui,
                    tr("Could not identify a single control. Release all controls and try again."),
                );
                if command(ui, tr("Start over")).clicked() {
                    *self = Self::default();
                }
            }
        }
        !command(ui, tr("Cancel")).clicked()
    }
}
