//! Effect controls for explicitly started desktop routes. Hardware bypass
//! switches stay in their own section and continue to use USB readback.
use super::*;
use crate::catalog::levels::surround::broadcast::console::fx::{EQ, Effects, HZ, ROOMS, VOICES};

pub(super) fn inherit(c: &mut Console, p: &Preferences) {
    let field = |tab: &str, group: &str, name: &str| p.get(&preference_key(tab, group, name));
    let number = |tab: &str, group: &str, key: &str| match field(tab, group, key) {
        Some(Preference::Number(n)) => Some(*n),
        _ => None,
    };
    if let Some(n) = number("Mic", "Mic Monitor", "Mic Monitor") {
        c.monitor.value = n.clamp(0, 100) as u8;
    }
    if let Some(Preference::Toggle(enabled)) = field("Mic", "Mic Monitor", "Enabled") {
        c.monitor.enabled = *enabled;
    }
    let e = &mut c.effects;
    if let Some(t) = number("Mic", "Noise Gate", "Threshold") {
        e.gate.threshold = t.clamp(-60, 0) as i8;
    }
    if let Some(t) = number("Mic", "Compressor", "Threshold") {
        e.compressor.threshold = t.clamp(-38, 0) as i8;
    }
    if let Some(t) = number("Effects", "Key Shifter", "Key Shifter") {
        e.semitones = t.clamp(-12, 12) as i8;
    }
    if let Some(t) = number("Effects", "Vocal Fading", "Vocal Fading") {
        e.reduction = t.clamp(0, 100) as u8;
    }
    if let Some(Preference::Choice(v)) = field("Effects", "Voice Changer", "Voice")
        && let Some(i) = VOICES.iter().position(|n| n == v)
    {
        e.preset = i as u8;
    }
    if let Some(Preference::Choice(v)) = field("Effects", "Echo & Reverb", "Environment")
        && let Some((_, r)) = ROOMS.iter().find(|(n, _)| n == v)
    {
        e.room = *r;
    }
    if let Some(n) = number("Effects", "Echo & Reverb", "Room Size") {
        e.room.size = n.clamp(0, 100) as u8;
    }
    if let Some(panel) = crate::panels::for_tab(PID, "Mic")
        .iter()
        .find(|p| p.title == "Mic Equalizer")
        && let Some(eq) = crate::equalizer::Editor::open("Mic", panel, |k| p.get(k))
    {
        for (dst, v) in e.eq.iter_mut().zip(eq.gains()) {
            *dst = (*v).clamp(-12, 12) as i8;
        }
    }
}

impl App {
    pub(in crate::ui) fn console_processing(&mut self, ui: &mut Ui, tab: &str) {
        let mut state = std::mem::take(&mut self.mixer);
        state.visit(PID, self.product.scroll_key());
        let (name, saved) = state.current_desk(&self.library);
        let original = state.desk.working(saved);
        let mut c = state
            .desk
            .editing
            .take()
            .filter(|(n, _)| *n == name)
            .map_or(original, |(_, v)| v);
        let mut form = Adjust::default();
        let active = state.session.as_ref().is_some_and(|s| s.pid == PID);
        ui.add_space(14.);
        ui.horizontal_wrapped(|ui| {
            if active && command(ui, tr("Stop mixer")).clicked() {
                state.close_desk();
            }
            if !active {
                caption(ui, tr("Start the desktop mix on the Mixer tab. Device switches control the hardware separately."));
            }
        });
        ui.add_space(8.);
        ui.add_enabled_ui(!state.desk.waiting(), |ui| {
            if tab == "Mic" {
                let mut routes = Vec::new();
                if let Some(session) = &state.session
                    && let Some(Ok(devices)) = &state.devices
                {
                    for (bus, key) in BUSES.into_iter().zip(session.mic_destinations()) {
                        if let Some(key) = key {
                            let name = devices.outputs.label_or(key, tr("Unavailable"));
                            routes.push(format!("{} · {} → {}", tr("Mixer live"), tr(bus), name));
                        }
                    }
                }
                if ui.available_width() >= 975. {
                    ui.columns(2, |cols| {
                        form.mic(&mut cols[0], self, &mut state.desk, &mut c, &routes);
                        form.speech(&mut cols[1], self, &mut c.effects);
                    });
                } else {
                    form.mic(ui, self, &mut state.desk, &mut c, &routes);
                    form.speech(ui, self, &mut c.effects);
                }
            } else if ui.available_width() >= 975. {
                ui.columns(2, |cols| {
                    form.voice(&mut cols[0], self, &mut c.effects);
                    form.line(&mut cols[1], self, &mut c.effects);
                });
            } else {
                form.voice(ui, self, &mut c.effects);
                form.line(ui, self, &mut c.effects);
            }
        });
        state.finish(self, name, original, c, form.dragging);
        self.mixer = state;
    }
}

#[derive(Default)]
struct Adjust {
    dragging: bool,
}
impl Adjust {
    fn slider<N: eframe::emath::Numeric>(
        &mut self,
        ui: &mut Ui,
        label: &str,
        value: &mut N,
        range: std::ops::RangeInclusive<N>,
        unit: &str,
    ) {
        let track = (ui.available_width() - 224.).clamp(80., 445.);
        ui.push_id(label, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_sized([116., 25.], Label::new(label).wrap());
                ui.spacing_mut().slider_width = track;
                let r = ui.add(Slider::new(value, range).suffix(unit));
                self.dragging |=
                    r.dragged() || r.has_focus() && ui.ctx().input(|i| i.pointer.any_down());
            });
        });
    }
    fn device(ui: &mut Ui, app: &mut App, tab: &str, group: &str) {
        if app.hardware.connected.contains(&PID) && !app.catalog_preview(PID) {
            ui.separator();
            overline(ui, tr("DEVICE"));
            app.product_controls(ui, PID, Some((tab, group)));
        }
    }
    fn mic(
        &mut self,
        ui: &mut Ui,
        app: &mut App,
        desk: &mut Desk,
        c: &mut Console,
        routes: &[String],
    ) {
        card(ui, |ui| {
            heading(ui, tr("Mic Setup"));
            if let Some(s) = desk.mic_status(ui, app) {
                ui.label(if s.mic_jack {
                    tr("Mic In connected")
                } else {
                    tr("Mic In unplugged")
                });
                ui.label(if s.phantom {
                    tr("Phantom Power (48V) on")
                } else {
                    tr("Phantom Power (48V) off")
                });
            }
            caption(
                ui,
                tr(
                    "Select the input on the Mixer tab. Set the physical input gain and phantom power on your audio equipment.",
                ),
            );
            let pane = crate::launcher::properties::Pane::Sound;
            if ui.link(tr(pane.label())).clicked()
                && let Err(e) = pane.open()
            {
                app.info(e.to_string());
            }
            self.slider(
                ui,
                tr("Mic level · local mix"),
                &mut c.inputs[0].value,
                0..=100,
                "%",
            );
        });
        card(ui, |ui| {
            heading(ui, tr("Mic Monitor"));
            field_switch(ui, &mut c.monitor.enabled, tr("Monitor in Playback Mix"));
            self.slider(ui, tr("Mic Monitor"), &mut c.monitor.value, 0..=100, "%");
            caption(
                ui,
                tr(
                    "Route Mic to Playback Mix to hear your voice. This level affects that mix only.",
                ),
            );
        });
        card(ui, |ui| {
            heading(ui, tr("Mic Equalizer"));
            if !app.hardware.connected.contains(&PID) {
                caption(ui, tr("Connect the Audio Mixer to start mixing."));
            } else if routes.is_empty() {
                caption(
                    ui,
                    tr(
                        "To hear this EQ, route Mic to an output in the desktop mixer and check the levels.",
                    ),
                );
            } else {
                for route in routes {
                    caption(ui, route);
                }
            }
            if command(ui, tr("Mixer")).clicked()
                && let Some(index) = crate::catalog::PRODUCTS[&PID]
                    .tabs()
                    .iter()
                    .position(|t| *t == "Mixer")
            {
                app.open_section(index);
            }
            let eq = &mut c.effects.eq;
            ui.horizontal_wrapped(|ui| {
                for (name, curve) in EQ {
                    if ui.selectable_label(*eq == curve, tr(name)).clicked() {
                        *eq = curve;
                    }
                }
                if !EQ.iter().any(|(_, v)| v == eq) {
                    ui.label(tr("Custom"));
                }
            });
            for (value, hz) in eq.iter_mut().zip(HZ) {
                self.slider(ui, &format!("{hz} Hz"), value, -12..=12, " dB");
            }
        });
    }
    fn speech(&mut self, ui: &mut Ui, app: &mut App, e: &mut Effects) {
        card(ui, |ui| {
            heading(ui, tr("Noise Gate"));
            let g = &mut e.gate;
            field_switch(ui, &mut g.enabled, tr("Local noise gate"));
            self.slider(ui, tr("Threshold"), &mut g.threshold, -60..=0, " dB");
            self.slider(ui, tr("Target gain"), &mut g.attenuation, -60..=0, " dB");
            self.slider(ui, tr("Attack"), &mut g.attack, 1..=128, " ms");
            self.slider(ui, tr("Release time"), &mut g.release, 1..=128, " ms");
            Self::device(ui, app, "Mic", "Noise Gate");
        });
        card(ui, |ui| {
            heading(ui, tr("Compressor"));
            let c = &mut e.compressor;
            field_switch(ui, &mut c.enabled, tr("Local compressor"));
            self.slider(ui, tr("Threshold"), &mut c.threshold, -38..=0, " dB");
            self.slider(ui, tr("Soft knee"), &mut c.knee, 0..=76, " dB");
            self.slider(ui, tr("Ratio"), &mut c.ratio, 1..=10, ":1");
            self.slider(ui, tr("Makeup gain"), &mut c.makeup, 0..=22, " dB");
            self.slider(ui, tr("Attack"), &mut c.attack, 1..=50, " ms");
            self.slider(ui, tr("Release time"), &mut c.release, 1..=200, " ms");
            Self::device(ui, app, "Mic", "Compressor");
        });
    }
    fn voice(&mut self, ui: &mut Ui, app: &mut App, e: &mut Effects) {
        card(ui, |ui| {
            heading(ui, tr("Voice Changer"));
            field_switch(ui, &mut e.voice, tr("Local voice changer"));
            ui.horizontal_wrapped(|ui| {
                for (i, name) in VOICES.into_iter().enumerate() {
                    ui.selectable_value(&mut e.preset, i as u8, tr(name));
                }
            });
            Self::device(ui, app, "Effects", "Voice Changer");
        });
        card(ui, |ui| {
            heading(ui, tr("Echo & Reverb"));
            field_switch(ui, &mut e.reverb, tr("Local echo and reverb"));
            let room = &mut e.room;
            ui.horizontal_wrapped(|ui| {
                for (name, preset) in ROOMS {
                    ui.selectable_value(room, preset, tr(name));
                }
                if !ROOMS.iter().any(|(_, v)| v == room) {
                    ui.label(tr("Custom"));
                }
            });
            self.slider(ui, tr("Room size"), &mut room.size, 0..=100, "%");
            let mut seconds = f32::from(room.decay) / 10.;
            self.slider(ui, tr("Decay time"), &mut seconds, 0.1..=5., " s");
            room.decay = (seconds * 10.).round() as u8;
            self.slider(ui, tr("Gain"), &mut room.gain, 0..=100, "%");
            self.slider(ui, tr("Delay"), &mut room.delay, 1..=500, " ms");
            Self::device(ui, app, "Effects", "Echo & Reverb");
        });
    }
    fn line(&mut self, ui: &mut Ui, app: &mut App, e: &mut Effects) {
        card(ui, |ui| {
            heading(ui, tr("Key Shifter"));
            field_switch(ui, &mut e.shift, tr("Shift pitch on Line In"));
            self.slider(ui, tr("Semitones"), &mut e.semitones, -12..=12, "");
        });
        card(ui, |ui| {
            heading(ui, tr("Vocal Fading"));
            field_switch(ui, &mut e.fade, tr("Reduce centered vocals on Line In"));
            self.slider(ui, tr("Reduction"), &mut e.reduction, 0..=100, "%");
            caption(
                ui,
                tr(
                    "Center reduction also affects other sounds shared by the left and right channels.",
                ),
            );
            Self::device(ui, app, "Effects", "Vocal Fading");
        });
    }
}
