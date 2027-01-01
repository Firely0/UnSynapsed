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
        let available = (ui.available_width() - 32.).max(1.);
        let split = available >= CARD_GRID_BREAKPOINT;
        let width = available.min(if split {
            2. * 520. + CARD_COLUMN_GAP
        } else {
            520.
        });
        centered_card_grid(ui, width, |ui| {
            ui.horizontal_wrapped(|ui| {
                if active && command(ui, tr("Stop mixer")).clicked() {
                    state.close_desk();
                }
                if !active {
                    caption(
                        ui,
                        tr("Start the desktop mix on the Mixer tab. Device switches control the hardware separately."),
                    );
                }
            });
            ui.add_space(8.);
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
            ui.add_enabled_ui(!state.desk.waiting(), |ui| {
                shared_card_columns(ui, 2, split, |ui, column| match (tab, column) {
                    ("Mic", 0) => form.mic(ui, self, &mut state.desk, &mut c, &routes),
                    ("Mic", _) => form.speech(ui, self, &mut c.effects),
                    (_, 0) => form.voice(ui, self, &mut c.effects),
                    (_, _) => form.line(ui, self, &mut c.effects),
                });
            });
        });
        let dragging = form.dragging || c != original && ui.input(|i| i.pointer.primary_down());
        state.finish(self, name, original, c, dragging);
        self.mixer = state;
    }
}

// The shared card frame does not itself assign a semantic ID. Two
// cards in the same column can contain identically named controls.
fn processing_card(ui: &mut Ui, id: &str, body: impl FnOnce(&mut Ui)) {
    ui.push_id(id, |ui| card(ui, body));
}

fn preset_fields<T: Copy + PartialEq, const N: usize>(
    ui: &mut Ui,
    presets: [(&str, T); N],
    value: &mut T,
    fields: impl FnOnce(&mut Ui, &mut T),
) {
    let labels = presets.map(|(name, _)| tr(name));
    let selected = presets.iter().position(|(_, preset)| preset == value);
    let scope = ui.id().with("preset-fields");
    if let Some(index) = numeric_strip_click(ui, &labels, selected) {
        *value = presets[index].1;
        // Retire focused text even when two presets have the same level
        // or AccessKit activates a choice without moving keyboard focus.
        let fresh = scope.with(ui.ctx().cumulative_pass_nr());
        ui.data_mut(|d| d.insert_temp(scope, fresh));
    } else if selected.is_none() {
        caption(ui, tr("Custom"));
    }
    // The Custom caption can appear mid-drag. Keep automatic field IDs
    // independent of the number of widgets above them.
    let id = ui.data(|d| d.get_temp(scope)).unwrap_or(scope);
    ui.scope_builder(UiBuilder::new().id(id), |ui| fields(ui, value));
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
        // A shared rail and a consistently sized numeric editor avoid the
        // old slider's varying value-box widths. Preserve the decimal decay
        // control and release-to-save behavior.
        let min = range.start().to_f64();
        let max = range.end().to_f64();
        let step = if N::INTEGRAL { 1. } else { 0.1 };
        ui.push_id(label, |ui| {
            let label = tr(label);
            let width = ui.available_width();
            let gap = ui.spacing().item_spacing.x;
            let number_width = 88.;
            let label_width = (width * 0.27).clamp(84., 124.);
            let inline = width >= label_width + number_width + gap * 2. + 80.;
            if !inline {
                ui.label(label);
            }
            ui.horizontal(|ui| {
                if inline {
                    ui.add_sized([label_width, 28.], Label::new(label).wrap());
                }
                let track = (ui.available_width() - number_width - gap).max(28.);
                let (bounds, _) = ui.allocate_exact_size(vec2(track, 30.), Sense::hover());
                let mut fraction = ((value.to_f64() - min) / (max - min)) as f32;
                let enabled = ui.is_enabled();
                let changed = rail(
                    ui,
                    bounds,
                    "level",
                    &mut fraction,
                    ((max - min) / step) as f32,
                    enabled,
                );
                if changed {
                    let n = min + f64::from(fraction) * (max - min);
                    *value = N::from_f64((n / step).round() * step);
                    self.dragging |= ui.input(|i| i.pointer.primary_down());
                }
                let edit = ui.add_sized(
                    [number_width, 30.],
                    numeric_drag(value, range, |field| {
                        field
                            .speed(step)
                            .fixed_decimals(if N::INTEGRAL { 0 } else { 1 })
                            .suffix(unit)
                            .update_while_editing(false)
                    }),
                );
                self.dragging |=
                    edit.dragged() || edit.changed() && ui.input(|i| i.pointer.primary_down());
            });
        });
    }
    fn switch(ui: &mut Ui, title: &str, value: &mut bool, detail: &str) {
        leading_header_switch(ui, value, &crate::i18n::uppercase(title)).on_hover_text(detail);
        ui.add_space(6.);
    }
    fn mic_eq(&mut self, ui: &mut Ui, eq: &mut [i8; 10]) {
        let id = ui.id().with("mic-band-entry");
        preset_fields(ui, EQ, eq, |ui, eq| self.mic_bands(ui, id, eq));
    }
    fn mic_bands(&mut self, ui: &mut Ui, id: Id, eq: &mut [i8; 10]) {
        if ui.available_width() < 260. {
            for (value, hz) in eq.iter_mut().zip(HZ) {
                self.slider(ui, &format!("{hz} Hz"), value, -12..=12, " dB");
            }
            return;
        }
        let names = HZ.map(|hz| {
            if hz >= 1000 {
                format!("{}k Hz", hz / 1000)
            } else {
                format!("{hz} Hz")
            }
        });
        let bands = names.each_ref().map(|name| (name.as_str(), -12, 12));
        let mut gains = eq.map(i32::from);
        frequency_chart(ui, &bands, &mut gains);
        if gains != eq.map(i32::from) {
            *eq = gains.map(|n| n as i8);
            self.dragging |= ui.input(|i| i.pointer.primary_down());
        }
        // Keep explicit numeric entry in addition to the shared graph.
        let mut index = ui.data_mut(|d| d.get_temp::<usize>(id)).unwrap_or(0).min(9);
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_id_salt(id)
                .selected_text(names[index].as_str())
                .width(100.)
                .show_ui(ui, |ui| {
                    for (i, name) in names.iter().enumerate() {
                        ui.selectable_value(&mut index, i, name.as_str());
                    }
                });
            ui.push_id(index, |ui| {
                let edit = ui.add_sized(
                    [88., 30.],
                    numeric_drag(&mut eq[index], -12..=12, |field| {
                        field.suffix(" dB").update_while_editing(false)
                    }),
                );
                self.dragging |=
                    edit.dragged() || edit.changed() && ui.input(|i| i.pointer.primary_down());
            });
            if command(ui, tr("Reset bands")).clicked() {
                eq.fill(0);
            }
        });
        ui.data_mut(|d| d.insert_temp(id, index));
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
        processing_card(ui, "mic-setup", |ui| {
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
                "Mic level · local mix",
                &mut c.inputs[0].value,
                0..=100,
                "%",
            );
        });
        processing_card(ui, "mic-monitor", |ui| {
            Self::switch(
                ui,
                tr("Mic Monitor"),
                &mut c.monitor.enabled,
                tr("Monitor in Playback Mix"),
            );
            self.slider(ui, "Mic Monitor", &mut c.monitor.value, 0..=100, "%");
            caption(
                ui,
                tr(
                    "Route Mic to Playback Mix to hear your voice. This level affects that mix only.",
                ),
            );
        });
        processing_card(ui, "mic-equalizer", |ui| {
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
            self.mic_eq(ui, &mut c.effects.eq);
        });
    }
    fn speech(&mut self, ui: &mut Ui, app: &mut App, e: &mut Effects) {
        processing_card(ui, "noise-gate", |ui| {
            let g = &mut e.gate;
            Self::switch(ui, tr("Noise Gate"), &mut g.enabled, tr("Local noise gate"));
            self.slider(ui, "Threshold", &mut g.threshold, -60..=0, " dB");
            self.slider(ui, "Target gain", &mut g.attenuation, -60..=0, " dB");
            self.slider(ui, "Attack", &mut g.attack, 1..=128, " ms");
            self.slider(ui, "Release time", &mut g.release, 1..=128, " ms");
            Self::device(ui, app, "Mic", "Noise Gate");
        });
        processing_card(ui, "compressor", |ui| {
            let c = &mut e.compressor;
            Self::switch(ui, tr("Compressor"), &mut c.enabled, tr("Local compressor"));
            self.slider(ui, "Threshold", &mut c.threshold, -38..=0, " dB");
            self.slider(ui, "Soft knee", &mut c.knee, 0..=76, " dB");
            self.slider(ui, "Ratio", &mut c.ratio, 1..=10, ":1");
            self.slider(ui, "Makeup gain", &mut c.makeup, 0..=22, " dB");
            self.slider(ui, "Attack", &mut c.attack, 1..=50, " ms");
            self.slider(ui, "Release time", &mut c.release, 1..=200, " ms");
            Self::device(ui, app, "Mic", "Compressor");
        });
    }
    fn voice(&mut self, ui: &mut Ui, app: &mut App, e: &mut Effects) {
        processing_card(ui, "voice-changer", |ui| {
            Self::switch(
                ui,
                tr("Voice Changer"),
                &mut e.voice,
                tr("Local voice changer"),
            );
            if let Some(index) = numeric_strip_click(ui, &VOICES.map(tr), Some(e.preset as usize)) {
                e.preset = index as u8;
            }
            Self::device(ui, app, "Effects", "Voice Changer");
        });
        processing_card(ui, "echo-reverb", |ui| {
            Self::switch(
                ui,
                tr("Echo & Reverb"),
                &mut e.reverb,
                tr("Local echo and reverb"),
            );
            preset_fields(ui, ROOMS, &mut e.room, |ui, room| {
                self.slider(ui, "Room size", &mut room.size, 0..=100, "%");
                let mut seconds = f32::from(room.decay) / 10.;
                self.slider(ui, "Decay time", &mut seconds, 0.1..=5., " s");
                room.decay = (seconds * 10.).round() as u8;
                self.slider(ui, "Gain", &mut room.gain, 0..=100, "%");
                self.slider(ui, "Delay", &mut room.delay, 1..=500, " ms");
            });
            Self::device(ui, app, "Effects", "Echo & Reverb");
        });
    }
    fn line(&mut self, ui: &mut Ui, app: &mut App, e: &mut Effects) {
        processing_card(ui, "key-shifter", |ui| {
            Self::switch(
                ui,
                tr("Key Shifter"),
                &mut e.shift,
                tr("Shift pitch on Line In"),
            );
            caption(ui, tr("Shift pitch on Line In"));
            self.slider(ui, "Semitones", &mut e.semitones, -12..=12, "");
        });
        processing_card(ui, "vocal-fading", |ui| {
            Self::switch(
                ui,
                tr("Vocal Fading"),
                &mut e.fade,
                tr("Reduce centered vocals on Line In"),
            );
            caption(ui, tr("Reduce centered vocals on Line In"));
            self.slider(ui, "Reduction", &mut e.reduction, 0..=100, "%");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_drag_continues_when_a_preset_becomes_custom() {
        use crate::ui::test_input::{button, drag, frame, label};
        let ctx = Context::default();
        let mut eq = EQ[0].1;
        let draw = |eq: &mut [i8; 10], events| {
            frame(&ctx, 680., events, |ui| Adjust::default().mic_eq(ui, eq))
        };
        let from = label(&draw(&mut eq, vec![]), "0");
        let end = from + vec2(32., 0.);
        let [hover, press, moved, _] = drag(from, from + vec2(12., 0.), PointerButton::Primary);
        draw(&mut eq, vec![hover, press]);
        draw(&mut eq, vec![moved]);
        let middle = eq[0];
        assert!(middle > 0);
        draw(&mut eq, vec![Event::PointerMoved(end)]);
        draw(&mut eq, vec![button(end, PointerButton::Primary, false)]);
        assert!(eq[0] > middle, "stopped at {middle} dB");
    }

    #[test]
    fn focused_mix_values_cannot_override_a_new_preset_with_the_same_level() {
        use crate::ui::test_input::{button, frame, key, label};
        for (mic, access) in [(true, false), (false, false), (true, true), (false, true)] {
            let ctx = Context::default();
            ctx.enable_accesskit();
            let (mut app, script) = App::scripted(&ctx);
            // Radio Voice and Balanced have the same fourth band.
            // Library and Chapel both have a 150 ms delay.
            let mut effects = Effects {
                eq: EQ[1].1,
                ..Default::default()
            };
            let mut expected = effects;
            let (level, preset) = if mic {
                expected.eq = EQ[2].1;
                ("1", EQ[2].0)
            } else {
                expected.room = ROOMS[1].1;
                ("150", ROOMS[1].0)
            };
            let mut draw = |events| {
                frame(&ctx, 680., events, |ui| {
                    let mut form = Adjust::default();
                    if mic {
                        let id = ui.id().with("mic-band-entry");
                        ui.data_mut(|d| d.insert_temp(id, 3_usize));
                        form.mic_eq(ui, &mut effects.eq);
                    } else {
                        form.voice(ui, &mut app, &mut effects);
                    }
                })
            };
            for text in [level, preset] {
                let frame = draw(vec![]);
                if access && text == preset {
                    let tree = frame.platform_output.accesskit_update.unwrap();
                    let (id, _) = tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(preset))
                        .unwrap();
                    draw(vec![Event::AccessKitActionRequest(
                        accesskit::ActionRequest {
                            action: accesskit::Action::Click,
                            target_node: *id,
                            target_tree: accesskit::TreeId::ROOT,
                            data: None,
                        },
                    )]);
                    draw(vec![]);
                    draw(vec![key(Key::Enter)]);
                    continue;
                }
                let at = label(&frame, text);
                draw(vec![
                    Event::PointerMoved(at),
                    button(at, PointerButton::Primary, true),
                ]);
                draw(vec![button(at, PointerButton::Primary, false)]);
                draw(vec![]);
                if text == level {
                    assert!(ctx.text_edit_focused());
                    draw(vec![Event::Text("7".into())]);
                }
            }
            assert_eq!(effects, expected, "mic={mic} access={access}");
            assert!(script.next_request().is_none());
        }
    }

    #[test]
    fn processing_switch_uses_the_same_title_case_as_other_cards() {
        let ctx = Context::default();
        let mut enabled = false;
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            Adjust::switch(ui, tr("Noise Gate"), &mut enabled, tr("Local noise gate"));
        });
        let title = crate::i18n::uppercase(tr("Noise Gate"));
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape, Shape::Text(text) if text.galley.text() == title.as_str()
        )));
        assert!(!enabled);
    }

    #[test]
    fn processing_cards_keep_repeated_slider_ids_separate_and_stable() {
        let ctx = Context::default();
        let mut previous = None;
        for _ in 0..2 {
            let mut ids = Vec::new();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ids.clear();
                let mut form = Adjust::default();
                let mut gate = -20i8;
                let mut compressor = -10i8;
                processing_card(ui, "noise-gate", |ui| {
                    ids.push(ui.id().with("Threshold"));
                    form.slider(ui, "Threshold", &mut gate, -60..=0, " dB");
                });
                processing_card(ui, "compressor", |ui| {
                    ids.push(ui.id().with("Threshold"));
                    form.slider(ui, "Threshold", &mut compressor, -38..=0, " dB");
                });
                assert_eq!((gate, compressor), (-20, -10));
            });
            assert_eq!(ids.len(), 2);
            assert_ne!(ids[0], ids[1]);
            if let Some(old) = &previous {
                assert_eq!(old, &ids);
            }
            previous = Some(ids);
        }
    }

    #[test]
    fn console_processing_widgets_preserve_values_when_opened() {
        for width in [300., 520.] {
            let ctx = Context::default();
            let mut eq = [0; 10];
            eq[2] = -3;
            let mut effects = Effects {
                eq,
                ..Effects::default()
            };
            let before = effects;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
                    ..Default::default()
                },
                |ui| {
                    let mut form = Adjust::default();
                    form.mic_eq(ui, &mut effects.eq);
                    form.slider(ui, "Threshold", &mut effects.gate.threshold, -60..=0, " dB");
                    let mut seconds = f32::from(effects.room.decay) / 10.;
                    form.slider(ui, "Decay time", &mut seconds, 0.1..=5., " s");
                    assert_eq!((seconds * 10.).round() as u8, effects.room.decay);
                    assert!(!form.dragging);
                },
            );
            assert_eq!(effects, before);
        }
    }
}
