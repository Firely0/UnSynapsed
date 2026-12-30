//! Software effects run only after Start on the selected, owned light.
//! A draft belongs to the visible unit. It is not a hardware preset.
use super::*;
use crate::wifi::{
    room::live::{Effect, RATES, directions},
    scenes::Track,
};

#[derive(Default, PartialEq, Eq, Clone, Copy)]
pub(super) enum RoomTab {
    #[default]
    Quick,
    Live,
    Studio,
    Ambient,
}

pub(super) struct Draft {
    light: Light,
    effect: Effect,
    level: u8,
}

fn wave(pid: u16) -> Option<Effect> {
    directions(pid).first().map(|&first| Effect::Wave {
        direction: if first == 1 { 2 } else { first },
        rate: 33,
    })
}

const AUDIO: Effect = Effect::Audio {
    color: [0, 255, 0],
    gain: 100,
};
const TIDAL: Effect = Effect::Tidal {
    colors: [[0, 255, 255], [0, 0, 255]],
};

impl Draft {
    fn new(light: Light, playing: Option<&Track>) -> Self {
        let live = playing.filter(|t| t.effect().is_some());
        Self {
            light,
            effect: live
                .and_then(Track::effect)
                .or_else(|| wave(light.pid))
                .unwrap_or(AUDIO),
            level: live.map_or(35, Track::level),
        }
    }

    fn picker(&mut self, ui: &mut Ui) {
        let pid = self.light.pid;
        ui.horizontal_wrapped(|ui| {
            for choice in wave(pid).into_iter().chain([TIDAL, AUDIO]) {
                let allowed = choice.allowed(pid);
                if !allowed && choice != AUDIO {
                    continue;
                }
                let selected = choice.label() == self.effect.label();
                if ui
                    .add_enabled_ui(allowed, |ui| {
                        ui.selectable_label(selected, tr(choice.label())).clicked()
                    })
                    .inner
                    && !selected
                {
                    self.effect = choice;
                }
            }
        });
        ui.separator();
        match &mut self.effect {
            Effect::Wave { direction, rate } => {
                ui.label(tr("Direction"));
                ui.horizontal_wrapped(|ui| {
                    for &code in directions(pid) {
                        ui.selectable_value(
                            direction,
                            code,
                            tr(crate::ui::preset::direction_name(code)),
                        );
                    }
                });
                ui.label(tr("Wave Rate"));
                ui.horizontal_wrapped(|ui| {
                    for (speed, label) in RATES {
                        ui.selectable_value(rate, speed, tr(label));
                    }
                });
            }
            Effect::Tidal { colors: [a, b] } => {
                crate::ui::preset::dock_color(ui, "Color", a);
                crate::ui::preset::dock_color(ui, "Second Color", b);
            }
            Effect::Audio { color, gain } => {
                if !crate::meter::AVAILABLE {
                    caption(ui, tr("Audio Meter needs a compatible system audio meter."));
                    return;
                }
                caption(
                    ui,
                    tr("Audio Meter uses local playback levels and fixed decay."),
                );
                caption(ui, tr("Choose a playback output in Settings > Lighting."));
                crate::ui::preset::dock_color(ui, "Color", color);
                ui.label(tr("Color boost"));
                amount(
                    ui,
                    "boost",
                    gain,
                    1..=crate::studio::MAX_AUDIO_GAIN,
                    1,
                    "%",
                    true,
                );
            }
        }
        ui.label(tr("Effect brightness"));
        amount(ui, "live-level", &mut self.level, 1..=100, 1, "%", true);
    }
}

impl Room {
    pub(super) fn live_panel(
        &mut self,
        ui: &mut Ui,
        light: Light,
        current: Option<&Track>,
        owns: bool,
        job: &mut Option<Action>,
    ) {
        caption(
            ui,
            tr(
                "Live effects stream from this computer during override. The light’s saved effect stays unchanged.",
            ),
        );
        if self.live.as_ref().is_none_or(|draft| draft.light != light) {
            self.live = Some(Draft::new(light, current));
        }
        let Some(draft) = &mut self.live else { return };
        draft.picker(ui);
        ui.horizontal_wrapped(|ui| {
            if primary(
                ui,
                tr("Start streaming"),
                owns && draft.effect.allowed(light.pid),
            ) {
                match draft.effect.show(light.pid, draft.level) {
                    Ok(show) => *job = Some(Action::Play(show)),
                    Err(e) => caption(ui, notice(e.to_string())),
                }
            }
            if owns && current.is_some() && command(ui, tr("Stop effect")).clicked() {
                *job = Some(Action::Quick);
            }
        });
    }
}

#[cfg(test)]
mod tests;

pub(in crate::ui::wireless) fn wave_hint(ui: &mut Ui, pid: u16) {
    let choices = directions(pid);
    if choices.len() > 2 {
        let names = choices
            .iter()
            .map(|&d| tr(crate::ui::preset::direction_name(d)))
            .collect::<Vec<_>>();
        caption(
            ui,
            format!(
                "{} · {} · {}",
                tr("Live effects"),
                tr("Wave"),
                names.join(", ")
            ),
        );
    }
}
