//! One explicit playback monitor owned by the visible window. Browsing
//! outputs, editing effects and connecting games cannot start it.
use super::*;
mod impact;
use crate::{
    catalog::levels::outputs::{Key, List},
    meter::{self, Mode, Session, Signal, Status},
    ui::units::LightingPreference,
};

#[cfg(test)]
mod tests;

const CONSENT: &str = "Analyze the selected playback output for new Audio Meter effects. No microphone or saved audio.";
const VISIBLE: &str =
    "Keep the window visible. Once playback starts, five seconds of silence ends this run.";
const NETWORK: &str = "Share colors with Aether and Hue lights";
const CALIBRATE: &str = "Play two seconds of typical audio to calibrate. Energy colors replace the Audio Meter palette for this run.";
const BEGIN: &str = "Start Audio Meter";
const END: &str = "Stop Audio Meter";

fn label(mode: Mode) -> &'static str {
    tr(match mode {
        Mode::Peak => "Peak level",
        Mode::Spectrum => "Spectrum on each device",
        Mode::Desk => "Spectrum across Studio",
        Mode::Energy => "Energy colors",
    })
}

struct Run {
    label: String,
    session: Session,
    status: Status,
    zone: Option<crate::catalog::freyja::ImpactTarget>,
}

#[derive(Default)]
pub(super) struct Meter {
    key: Option<Key>,
    mode: Mode,
    network: bool,
    running: Option<Run>,
    ended: Option<&'static str>,
}

impl App {
    fn meter_visible(&self, ctx: &Context) -> bool {
        !self.closing
            && !self.exit_after_io
            && !self.stopped
            && !self.hardware.lighting_disabled
            && self.devices.lighting_retry != Some(LightingPreference::Management)
            && self.devices.lighting_request != Some((LightingPreference::Management, false))
            && ctx.input(|i| {
                i.viewport().minimized != Some(true)
                    && i.viewport().visible() != Some(false)
                    && !i.viewport().close_requested()
            })
    }

    pub(in crate::ui) fn meter_active(&self) -> bool {
        self.game_lights.meter.running.is_some()
    }

    pub(in crate::ui) fn stop_meter(&mut self) {
        if self.freyja.impact_active().is_some() {
            self.freyja.stop();
            self.hardware.message = "Audio pulses stopped.".into();
        }
        let meter = &mut self.game_lights.meter;
        meter.network = false;
        if meter.running.is_some() {
            meter.end(meter::STOPPED);
        }
    }

    pub(in crate::ui) fn poll_meter(&mut self, ctx: &Context) {
        if !self.meter_active() && !self.game_lights.meter.network {
            return;
        }
        let visible = self.meter_visible(ctx);
        let meter = &mut self.game_lights.meter;
        if !visible {
            meter.network = false;
        }
        let Some(run) = &mut meter.running else {
            return;
        };
        run.status = run.session.update(visible);
        if let Some(target) = self.freyja.impact_active() {
            let reason = if let Status::Ended(reason) = run.status {
                Some(reason)
            } else if self.hardware.seat_arrival(target.unit.pid) != Some(target.unit) {
                Some("Haptic device disconnected.")
            } else if let Status::Live { signal, .. } = run.status
                && signal.energy().is_some_and(|e| e.too_loud())
            {
                Some(meter::LOUD)
            } else {
                None
            };
            if let Some(reason) = reason {
                self.freyja.stop();
                self.hardware.message = format!("Audio pulses stopped. {reason}");
            }
        }
        if let Status::Ended(reason) = run.status {
            meter.end(reason);
        } else {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    pub(in crate::ui) fn meter_card(&mut self, ui: &mut Ui) {
        self.meter_options(ui, Session::start);
    }

    fn meter_options(
        &mut self,
        ui: &mut Ui,
        start: impl FnOnce(Key, Mode, bool) -> anyhow::Result<Session>,
    ) {
        if !meter::AVAILABLE {
            return;
        }
        compact_card(ui, |ui| {
            heading(ui, tr("Audio Meter"));
            if self.meter_active() {
                if self.game_lights.meter.show_run(ui) {
                    self.stop_meter();
                }
                return;
            }
            if self.hardware.lighting_disabled {
                caption(
                    ui,
                    tr("Manage device lighting is off in Settings → Lighting."),
                );
                return;
            }
            caption(ui, tr(CONSENT));
            caption(
                ui,
                tr("Other apps and users on this output can affect the lights."),
            );
            caption(ui, tr(VISIBLE));
            #[cfg(windows)]
            caption(
                ui,
                tr("Without this monitor, Windows uses the default output level."),
            );
            let ready = self.page == Screen::LightingSettings
                && self.meter_visible(ui.ctx())
                && ui.input(|i| i.focused && i.viewport().focused != Some(false))
                && self.devices.lighting_request.is_none()
                && self.pending.is_none()
                && !self.writes.in_progress();
            let list = self.output_list().cloned();
            let meter = &mut self.game_lights.meter;
            if let Some(reason) = meter.ended {
                if reason == meter::STOPPED {
                    caption(ui, tr(reason));
                } else {
                    caption(ui, trf!("Live Audio Meter stopped. {0}", tr(reason)));
                }
            }
            let outputs = match &list {
                Some(Ok(list)) => Some(list.as_ref()),
                Some(Err(e)) => {
                    caption(ui, notice(e));
                    None
                }
                None => None,
            };
            if ui
                .add_enabled(ready, Button::new(tr("Refresh outputs")))
                .clicked()
            {
                meter.choose(None);
                self.refresh_speakers();
                return;
            }
            if let Some(outputs) = outputs {
                meter.pick(ui, outputs, ready, start);
            }
        });
    }
}

impl Meter {
    fn end(&mut self, reason: &'static str) {
        self.running = None;
        self.network = false;
        self.ended = Some(reason);
        if reason == meter::MISSING {
            self.key = None;
        }
    }

    fn choose(&mut self, key: Option<Key>) {
        self.key = key;
        self.network = false;
        self.ended = None;
    }

    fn output<'a>(&self, list: &'a List) -> Option<(Key, &'a str)> {
        let key = self.key.filter(|k| *k != [0; 32])?;
        let mut matching = list.available.iter().filter(|o| o.key == key);
        let output = matching.next()?;
        (matching.next().is_none() && !output.label.trim().is_empty())
            .then_some((key, output.label.as_str()))
    }

    fn pick(
        &mut self,
        ui: &mut Ui,
        list: &List,
        ready: bool,
        start: impl FnOnce(Key, Mode, bool) -> anyhow::Result<Session>,
    ) {
        let selected = self.output(list);
        if self.key.is_some() && selected.is_none() {
            self.end(meter::MISSING);
        }
        ui.label(tr("Playback output"));
        let name = selected.map_or(tr("Select device"), |(_, name)| name);
        let mut key = self.key;
        card_combo(ui, "lighting-output", name)
            .show_ui(ui, |ui| {
                for item in &list.available {
                    ui.selectable_value(&mut key, Some(item.key), item.label.as_str());
                }
            })
            .response
            .on_hover_text(name);
        if key != self.key {
            self.choose(key);
        }
        let output = self.output(list);
        if let Some((_, name)) = output {
            caption(ui, name);
        }
        ui.label(tr("Layout"));
        for mode in [Mode::Peak, Mode::Spectrum, Mode::Desk, Mode::Energy] {
            ui.radio_value(&mut self.mode, mode, label(mode));
        }
        if self.mode == Mode::Energy {
            FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show(ui);
            caption(ui, tr(CALIBRATE));
        }
        ui.add_enabled(
            output.is_some(),
            Checkbox::new(&mut self.network, tr(NETWORK)),
        );
        if primary(ui, tr(BEGIN), ready && output.is_some())
            && let Some((key, name)) = output
        {
            match start(key, self.mode, self.network) {
                Ok(session) => {
                    self.running = Some(Run {
                        session,
                        status: Status::Opening,
                        label: name.to_owned(),
                        zone: None,
                    });
                    self.ended = None;
                    ui.ctx().request_repaint();
                }
                Err(_) => self.end(meter::MISSING),
            }
        }
    }

    fn show_run(&self, ui: &mut Ui) -> bool {
        let Some(run) = &self.running else {
            return false;
        };
        ui.strong(&run.label);
        caption(ui, label(self.mode));
        if self.network {
            caption(ui, tr(NETWORK));
        }
        match run.status {
            Status::Opening => loading_row(ui, tr("Opening playback monitor")),
            Status::Live { signal, sounding } => {
                bars(ui, signal);
                if let Some(energy) = signal.energy() {
                    if energy.calibrated() {
                        ui.horizontal_wrapped(|ui| {
                            let [r, g, b] = energy.color(signal.level());
                            let (rect, _) = ui.allocate_exact_size(vec2(48., 18.), Sense::hover());
                            ui.painter()
                                .rect_filled(rect, 3., Color32::from_rgb(r, g, b));
                            if energy.impact() {
                                ui.label(tr("Possible impact"));
                            } else {
                                ui.label(format!("{}%", energy.amount()));
                            }
                        });
                    } else {
                        caption(
                            ui,
                            format!("{} · {}%", tr(meter::CALIBRATING), energy.progress()),
                        );
                        caption(ui, tr(CALIBRATE));
                    }
                    if energy.too_loud() {
                        ui.colored_label(ui.visuals().warn_fg_color, tr(meter::LOUD));
                    }
                }
                if !sounding {
                    caption(ui, tr(meter::QUIET));
                } else if signal
                    .energy()
                    .is_none_or(|e| e.calibrated() && !e.too_loud())
                {
                    caption(ui, tr("Now play an Audio Meter effect."));
                }
            }
            Status::Ended(reason) => caption(ui, tr(reason)),
        }
        caption(ui, tr(VISIBLE));
        primary(ui, tr(END), true)
    }
}

fn bars(ui: &mut Ui, signal: Signal) {
    let data = signal.bars();
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width().min(490.), 60.), Sense::hover());
    let width = rect.width() / data.len() as f32;
    for (i, height) in data.into_iter().enumerate() {
        let x = rect.left() + width * (i as f32 + 0.5);
        let rail =
            Rect::from_center_size(pos2(x, rect.center().y), vec2(width * 0.75, rect.height()));
        ui.painter().rect_filled(rail, 1., Color32::from_gray(50));
        if height != 0 {
            let mut lit = rail;
            lit.min.y = lit.max.y - f32::from(height);
            ui.painter().rect_filled(lit, 1., GREEN);
        }
    }
    caption(
        ui,
        format!("{} · {:.0}%", label(Mode::Peak), signal.peak() * 100.),
    );
}
