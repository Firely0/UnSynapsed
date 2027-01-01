//! Preview two independently latched outputs with the same state machine
//! as the local playback session. Never write a remap or send preview events.
use super::*;
use crate::game_keys::{
    depth::stages::{self, Output, Pair, Stage},
    pad::{self, Control, Destination, Port},
};

pub(super) struct Editor {
    pub rule: Pair,
    preview: u16,
    held: [bool; 4],
}

#[cfg(test)]
#[test]
fn reading_and_previewing_saved_values_preserves_native_precision() {
    use crate::catalog::PRODUCTS;
    for pid in [0x244, 0x266, 0x2cf, 0x2eb] {
        let p = &PRODUCTS[&pid];
        let mut pair = Pair::new(pid, 27);
        pair.stages[1].output = Output::Keyboard { key: 28, mods: 4 };
        if stages::byte_sensor(pid) {
            pair.stages[0].press = 4;
            pair.stages[0].release = 12;
        } else {
            pair.stages[0].press = 19791;
            pair.stages[0].release = 256;
        }
        let input = p
            .layout()
            .buttons
            .iter()
            .find(|b| pair.available(p, b))
            .unwrap();
        let mut edit = Editor::new(p, input, Some(&pair)).unwrap();
        let ctx = Context::default();
        for level in [0, u16::MAX, 0] {
            edit.preview = level;
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(620.);
                edit.body(ui, p, input);
            });
            assert_eq!(edit.rule, pair);
            assert_eq!(&edit.held[..2], &[level != 0; 2]);
        }
    }
}

#[test]
fn focusing_a_preview_keeps_the_unrounded_sample_and_rejects_invalid_distances() {
    for model in [0x244, 0x266, 0x2cf, 0x2eb] {
        for v in [0, 1, 24, 257, 19791, 46620, u16::MAX] {
            let text = preview_label(model, v);
            assert_eq!(preview_sample(model, v, &text), Some(f64::from(v)));
        }
        for invalid in ["", "NaN", "inf", "-inf", "1e200"] {
            assert_eq!(preview_sample(model, 42, invalid), None);
        }
    }
}

#[test]
fn typed_preview_distances_use_the_displayed_unit_without_changing_the_stages() {
    use crate::ui::test_input::{drag, frame, key, label};
    for pid in [0x244, 0x266, 0x2cf, 0x2eb] {
        let p = &PRODUCTS[&pid];
        let pair = Pair::new(pid, 27);
        let input = p
            .layout()
            .buttons
            .iter()
            .find(|b| pair.available(p, b))
            .unwrap();
        let mut edit = Editor::new(p, input, Some(&pair)).unwrap();
        let ctx = Context::default();
        let mut draw = |events| frame(&ctx, 620., events, |ui| edit.body(ui, p, input));
        let at = label(&draw(vec![]), "0.00 mm");
        for event in drag(at, at, PointerButton::Primary) {
            draw(vec![event]);
        }
        draw(vec![]);
        draw(vec![Event::Text("2.25".into())]);
        draw(vec![key(Key::Enter)]);
        draw(vec![]);
        assert_eq!(
            crate::game_keys::pad::physical(p.model, edit.preview),
            22500,
            "{pid:04X}"
        );
        assert_eq!(edit.rule, pair);
    }
}

/// Invert the live sample scale for a typed distance. A focus change
/// re-parses the rounded label, so retain its exact underlying sample.
fn preview_sample(model: u16, current: u16, text: &str) -> Option<f64> {
    let distance = numeric_input(text.trim().trim_end_matches(" mm"), 4)?;
    let mm = f64::from(distance);
    if text.trim() == preview_label(model, current) {
        return Some(f64::from(current));
    }
    if distance <= 0 {
        return Some(0.);
    }
    let raw = if stages::byte_sensor(model) {
        // Zero reports a released key. The first pressed sample starts at 1.5 mm.
        let (min, max) = pad::limits(model);
        ((mm - f64::from(min)) * f64::from(u16::MAX) / f64::from(max - min)).max(1.)
    } else {
        mm * f64::from(TENTH) / 1000.
    };
    Some(raw.round())
}

fn preview_label(model: u16, raw: u16) -> String {
    format!("{:.2} mm", f64::from(pad::physical(model, raw)) / 10000.)
}

impl Editor {
    pub fn new(p: &Product, b: &Input, saved: Option<&Pair>) -> Option<Self> {
        if !stages::available(p, b) {
            return None;
        }
        let key = depth::original(p, b).ok()?;
        Some(Self {
            rule: saved.cloned().unwrap_or_else(|| Pair::new(p.model, key)),
            preview: 0,
            held: [false; 4],
        })
    }

    pub fn body(&mut self, ui: &mut Ui, p: &Product, input: &Input) {
        let before = self.rule.clone();
        for (i, s) in self.rule.stages.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{} {}", tr("Stage"), i + 1));
                    choose(ui, p, input, &mut s.output);
                });
                ui.columns(2, |cols| {
                    point(&mut cols[0], p.model, s, true);
                    point(&mut cols[1], p.model, s, false);
                });
                ui.separator();
            });
        }
        if before != self.rule {
            self.held.fill(false);
            self.preview = 0;
        }
        let model = p.model;
        let range = match maximum(model) {
            28 => 28 * TENTH,
            _ => u16::MAX,
        };
        ui.label(tr("Preview"));
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 110.).max(96.);
            let sample = self.preview;
            ui.add(numeric_slider(&mut self.preview, 0..=range, |field| {
                field
                    .custom_formatter(move |v, _| preview_label(model, v as u16))
                    .custom_parser(move |s| preview_sample(model, sample, s))
            }));
        });
        self.rule
            .update(p.model, &mut self.held, self.preview, |_, _| {});
        ui.horizontal_wrapped(|ui| {
            for (s, down) in self.rule.stages.iter().zip(self.held) {
                let label = notice(s.output.summary());
                ui.colored_label(if down { GREEN } else { SOFT }, label);
            }
        });
        caption(
            ui,
            tr("Drag the preview slider to test the stroke without sending any keys."),
        );
        for port in [Port::Controller, Port::Joystick] {
            if self.rule.targets().any(|t| t.port() == port) {
                caption(ui, tr(port.backend()));
            }
        }
    }
}

// Resting on a slider must never quantize a value from an import.
fn point(ui: &mut Ui, model: u16, stage: &mut Stage, press: bool) {
    let original = if press { stage.press } else { stage.release };
    let min = if stages::byte_sensor(model) { 15 } else { 1 };
    let max = if press {
        maximum(model)
    } else {
        stages::tenths(model, stage.press).max(min)
    };
    let mut level = stages::tenths(model, original).clamp(min, max);
    ui.label(if press { tr("Press") } else { tr("Release") });
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 96.).max(96.);
        if ui
            .add(numeric_slider(&mut level, min..=max, |field| {
                field
                    .custom_formatter(|v, _| format!("{:.1} mm", v / 10.))
                    .custom_parser(|v| {
                        numeric_input(v.trim().trim_end_matches(" mm"), 1).map(f64::from)
                    })
            }))
            .changed()
        {
            let raw = stages::raw(model, level);
            if press {
                stage.press = raw;
                stage.release = stage.release.min(raw);
            } else {
                stage.release = raw.min(stage.press);
            }
        }
    });
}

fn choose(ui: &mut Ui, p: &Product, input: &Input, output: &mut Output) {
    let mut port = output.target().map(Destination::port);
    let old = port;
    ComboBox::from_id_salt("kind")
        .selected_text(tr(port.map_or("Keyboard", Port::title)))
        .width(146.)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut port, None, tr("Keyboard"));
            for kind in [Port::Controller, Port::Joystick] {
                if kind.available(p, input) {
                    ui.selectable_value(&mut port, Some(kind), tr(kind.title()));
                }
            }
        });
    if old != port {
        *output = match port {
            None => Output::Keyboard { key: 0, mods: 0 },
            Some(Port::Controller) => Output::Button(Destination::Controller(Control::A)),
            Some(Port::Joystick) => Output::Button(Destination::Button(1)),
        };
    }
    if let Some(row) = output.row() {
        let mut binding = row.binding();
        if let Some((key, mods)) =
            keyboard::field(ui, &notice(row.label()), |key, _| key_name(key) != "?")
        {
            *output = Output::Keyboard { key, mods };
        }
        ui.menu_button("▼", |ui| {
            ui.set_width(250.);
            keyboard::assignment(ui, &mut binding, |key| key_name(key) != "?");
            if binding != row.binding() {
                *output = Output::Keyboard {
                    key: binding.value as u8,
                    mods: binding.mods,
                };
            }
        })
        .response
        .on_hover_text(tr("Choose a key or modifier"));
    } else if let Output::Button(d) = output {
        ComboBox::from_id_salt("button")
            .width(226.)
            .selected_text(notice(d.name()))
            .show_ui(ui, |ui| {
                let mut pick = |t: Destination| {
                    if !t.analog() {
                        ui.selectable_value(d, t, notice(t.name()));
                    }
                };
                if port == Some(Port::Joystick) {
                    for i in 1..=24 {
                        pick(Destination::Button(i));
                    }
                } else {
                    for &control in Control::ALL {
                        pick(Destination::Controller(control));
                    }
                }
            });
    }
}
