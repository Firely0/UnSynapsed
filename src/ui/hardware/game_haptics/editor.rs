//! Build a short list of existing zone tests. The draft is independent of
//! saved patterns and a stopped session never re-arms after a save.
use super::*;
use crate::chroma::haptics::{MAX_GAIN, MAX_GAP_MS, MAX_PULSES, MIN_GAP_MS};

pub(super) struct Draft {
    index: Option<usize>,
    initial: Cue,
    current: Cue,
    discard: bool,
}

pub(super) enum Outcome {
    Keep,
    Cancel,
    Save(Vec<Cue>),
}

impl Draft {
    pub(super) fn new(index: Option<usize>, initial: Cue) -> Self {
        Self {
            index,
            current: initial.clone(),
            initial,
            discard: false,
        }
    }

    pub(super) fn dirty(&self) -> bool {
        self.current != self.initial
    }

    fn next(&self, cues: &[Cue]) -> Option<Vec<Cue>> {
        let mut next = cues.to_vec();
        if let Some(i) = self.index {
            let slot = next.get_mut(i)?;
            if slot != &self.initial {
                return None;
            }
            *slot = self.current.clone();
        } else {
            next.push(self.current.clone());
        }
        valid_cues(&next).then_some(next)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, cues: &[Cue]) -> Outcome {
        if self.discard {
            ui.label(tr("Discard changes to this game event?"));
            if command(ui, tr("Cancel")).clicked() {
                self.discard = false;
            }
            if command(ui, tr("Discard")).clicked() {
                return Outcome::Cancel;
            }
            return Outcome::Keep;
        }
        let cue = &mut self.current;
        ui.label(tr("Game title"));
        ui.add(
            TextEdit::singleline(&mut cue.title)
                .char_limit(64)
                .desired_width(f32::INFINITY),
        );
        ui.label(tr("Event name"));
        ui.add(
            TextEdit::singleline(&mut cue.event)
                .char_limit(128)
                .desired_width(f32::INFINITY),
        );
        caption(
            ui,
            tr("Match the exact event, including _Haptic if present."),
        );
        let mut stop = cue.zones.is_empty();
        if ui
            .checkbox(&mut stop, tr("Stop this game’s pattern"))
            .changed()
        {
            if stop {
                cue.zones.clear();
            } else {
                cue.zones.push(Zone::UpperBack);
            }
        }
        if !stop {
            zones(ui, cue);
            limits(ui, cue);
        }
        let next = self.next(cues);
        if next.is_none() {
            caption(ui, tr("Use a unique game title and event pair."));
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(next.is_some(), Button::new(tr("Save")))
                .clicked()
                && let Some(next) = next
            {
                return Outcome::Save(next);
            }
            if command(ui, tr("Cancel")).clicked() {
                if self.dirty() {
                    self.discard = true;
                } else {
                    return Outcome::Cancel;
                }
            }
            Outcome::Keep
        })
        .inner
    }
}

fn zones(ui: &mut Ui, cue: &mut Cue) {
    ui.label(tr("Haptic zones"));
    let mut remove = None;
    let multiple = cue.zones.len() > 1;
    for (i, zone) in cue.zones.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label((i + 1).to_string());
                ComboBox::from_id_salt("seat-zone")
                    .width(145.)
                    .selected_text(tr(zone.name()))
                    .show_ui(ui, |ui| {
                        for choice in Zone::ALL {
                            ui.selectable_value(zone, choice, tr(choice.name()));
                        }
                    });
                if multiple && ui.link(tr("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        cue.zones.remove(i);
    }
    if cue.zones.len() < MAX_PULSES && command(ui, tr("Add pulse")).clicked() {
        cue.zones.push(Zone::ALL[cue.zones.len()]);
    }
    if cue.zones.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Time between pulses (ms)"));
            ui.add(numeric_drag(
                &mut cue.gap_ms,
                MIN_GAP_MS..=MAX_GAP_MS,
                |field| field,
            ));
        });
    }
}

fn limits(ui: &mut Ui, cue: &mut Cue) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Priority"));
        ui.add(numeric_drag(&mut cue.priority, 0..=9, |field| field));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Maximum device level"));
        ui.add(numeric_drag(&mut cue.max_level, 1..=MAX_GAIN, |field| {
            field
        }));
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Maximum zone intensity (%)"));
        ui.add(numeric_drag(&mut cue.max_region, 1..=100, |field| field));
    });
    caption(
        ui,
        tr("Above either limit, the pattern is skipped. Your device settings stay unchanged."),
    );
}

pub(super) fn summary(ui: &mut Ui, cue: &Cue) {
    ui.label(format!("{} · {}", cue.title, cue.event));
    if cue.zones.is_empty() {
        caption(ui, tr("Stop this game’s pattern"));
        return;
    }
    let labels = cue
        .zones
        .iter()
        .map(|z| tr(z.name()))
        .collect::<Vec<_>>()
        .join(" → ");
    caption(ui, labels);
    if cue.zones.len() > 1 {
        caption(ui, format!("{} {}", cue.gap_ms, tr("ms")));
    }
    caption(
        ui,
        format!(
            "{} {} · {} {} · {} {}",
            tr("Priority"),
            cue.priority,
            tr("Maximum device level"),
            cue.max_level,
            tr("Maximum zone intensity (%)"),
            cue.max_region
        ),
    );
}
