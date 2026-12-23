//! One editor for a quick effect, shared by the profile and individual zones.
//! Build companion fields only after an explicit selection or color edit.
use super::*;
use crate::panels::Field;
use crate::{
    catalog::{Value, presets},
    product::Preference,
};
use std::collections::BTreeMap;
mod colors;
pub(super) use colors::static_color;

const NAMES: &[(u16, &str)] = &[
    (0, "None"),
    (1, "Static"),
    (2, "Breathing"),
    (3, "Spectrum Cycling"),
    (4, "Wave"),
    (5, "Reactive"),
    (6, "Ripple"),
    (7, "Starlight"),
    (9, "Fire"),
    (12, "Wheel"),
];

#[derive(Default, PartialEq, Clone)]
pub(super) struct Editor(pub BTreeMap<&'static str, Preference>);
impl Editor {
    pub fn read<'a>(get: impl Fn(&str) -> Option<&'a Preference>) -> Self {
        Self(
            presets::FIELDS
                .into_iter()
                .filter_map(|k| get(k).cloned().map(|v| (k, v)))
                .collect(),
        )
    }
    pub(super) fn name(&self) -> &str {
        match self.0.get("Quick Effect") {
            Some(Preference::Choice(v)) => v,
            _ => "",
        }
    }
    fn mode(&self) -> &str {
        match self.0.get("Color Mode") {
            Some(Preference::Choice(v)) => v,
            _ if self.0.contains_key("Second Color")
                && self.0.get("Color") != self.0.get("Second Color") =>
            {
                "Two colors"
            }
            _ => "One color",
        }
    }
    pub(super) fn color(
        &mut self,
        ui: &mut Ui,
        label: &'static str,
        default: [u8; 3],
        choose: bool,
    ) {
        let known = match self.0.get(label) {
            Some(Preference::Color(c)) => Some(*c),
            _ => None,
        };
        let mut rgb = known.unwrap_or(default);
        ui.push_id(label, |ui| {
            ui.label(if label == "Second Color" {
                "Color 2"
            } else if label == "Color" && matches!(self.name(), "Breathing" | "Starlight" | "Tidal")
            {
                "Color 1"
            } else {
                label
            });
            let mut changed = ui.color_edit_button_srgb(&mut rgb).changed();
            ui.menu_button("▾", |ui| {
                if let Some(next) = static_color(ui, Some(rgb)) {
                    rgb = next;
                    changed = true;
                }
            });
            if changed || known.is_none() && (choose || command(ui, "Use color").clicked()) {
                self.0.insert(label, Preference::Color(rgb));
            }
        });
    }

    fn number(&mut self, ui: &mut Ui, label: &'static str, default: i32, choices: &[(i32, &str)]) {
        let current = match self.0.get(label) {
            Some(Preference::Number(v)) => *v,
            _ => default,
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            for &(value, title) in choices {
                if ui.selectable_label(current == value, title).clicked() {
                    self.0.insert(label, Preference::Number(value));
                }
            }
            if !choices.iter().any(|&(v, _)| v == current) {
                caption(ui, format!("Device · {current}"));
            }
        });
    }
    fn direction(&mut self, ui: &mut Ui, key: &'static str, default: i32, choices: &[(i32, &str)]) {
        let current = match self.0.get(key) {
            Some(Preference::Number(v)) => *v,
            _ => default,
        };
        ui.label("Direction");
        let icons = choices
            .iter()
            .map(|(_, name)| match *name {
                "Left" => "←",
                "Right" => "→",
                "Up" => "↑",
                "Down" => "↓",
                "Outward" => "←→",
                "Inward" => "→←",
                "Clockwise" => "↻",
                "Counterclockwise" => "↺",
                _ => *name,
            })
            .collect::<Vec<_>>();
        let index = choices
            .iter()
            .position(|(v, _)| *v == current)
            .unwrap_or(usize::MAX);
        let mut next = index;
        let (rect, response) = ui.allocate_exact_size(
            vec2(
                ui.available_width().min(choices.len() as f32 * 52. + 12.),
                36.,
            ),
            Sense::hover(),
        );
        segments(
            ui,
            rect,
            &format!("direction-{}", response.id.value()),
            &icons,
            &mut next,
        );
        if next != index && next < choices.len() {
            self.0.insert(key, Preference::Number(choices[next].0));
        }
        if index == usize::MAX {
            caption(ui, "Select a supported direction.");
        }
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        field: Option<&Field>,
        mask: Option<u16>,
        zone: bool,
    ) -> bool {
        self.edit(ui, field, mask, zone, false, false)
    }
    pub(super) fn show_port(&mut self, ui: &mut Ui, field: Option<&Field>) -> bool {
        self.edit(ui, field, None, false, false, true)
    }
    fn edit(
        &mut self,
        ui: &mut Ui,
        field: Option<&Field>,
        mask: Option<u16>,
        zone: bool,
        fast: bool,
        port: bool,
    ) -> bool {
        let choices = field
            .filter(|_| !zone)
            .map_or(&[][..], |f| f.options.as_slice());
        let prior = self.clone();
        let mut options = choices.iter().map(String::as_str).collect::<Vec<_>>();
        if let Some(mask) = mask {
            for &(id, name) in NAMES {
                if mask & (1 << id) != 0 && !options.contains(&name) {
                    options.push(name);
                }
            }
        }
        if options.is_empty() {
            caption(ui, "No supported quick effects available.");
            return false;
        }
        if fast && options.contains(&"Wave") {
            options.push("Fast Wave");
        }
        let fast_selected = fast
            && self.name() == "Wave"
            && self.0.get("Wave Rate") == Some(&Preference::Number(16));
        let text = if fast_selected {
            "Fast Wave"
        } else if self.name().is_empty() {
            "Select…"
        } else {
            self.name()
        };
        let mut picked = None;
        ComboBox::from_id_salt("preset")
            .selected_text(text)
            .width(ui.available_width().min(150.))
            .truncate()
            .show_ui(ui, |ui| {
                for option in options {
                    if ui.selectable_label(text == option, option).clicked() {
                        picked = Some(option);
                    }
                }
            });
        if let Some(mut name) = picked {
            if fast && matches!(name, "Fast Wave" | "Wave") {
                self.0.insert(
                    "Wave Rate",
                    Preference::Number(if name == "Fast Wave" { 16 } else { 33 }),
                );
                name = "Wave";
            }
            self.0
                .insert("Quick Effect", Preference::Choice(name.into()));
            if name == "Static" {
                self.0
                    .entry("Color")
                    .or_insert(Preference::Color([0, 255, 0]));
            }
        }
        let name = self.name().to_owned();
        let palette = matches!(name.as_str(), "Breathing" | "Starlight");
        let mut fill = picked.is_some();
        if palette {
            ui.horizontal_wrapped(|ui| {
                if self.mode() != "Random" {
                    ui.vertical(|ui| self.color(ui, "Color", [0, 255, 0], fill));
                    ui.vertical(|ui| {
                        let mut two = self.mode() == "Two colors";
                        if ui.checkbox(&mut two, "Color 2").changed() {
                            self.0.insert(
                                "Color Mode",
                                Preference::Choice(
                                    if two { "Two colors" } else { "One color" }.into(),
                                ),
                            );
                            fill = true;
                        }
                        if two {
                            self.color(ui, "Second Color", [0, 0, 255], fill);
                        }
                    });
                }
                let mut random = self.mode() == "Random";
                if ui.checkbox(&mut random, "Random color").changed() {
                    self.0.insert(
                        "Color Mode",
                        Preference::Choice(if random { "Random" } else { "One color" }.into()),
                    );
                    if !random {
                        self.0
                            .entry("Color")
                            .or_insert(Preference::Color([0, 255, 0]));
                    }
                }
            });
        } else if matches!(name.as_str(), "Static" | "Reactive" | "Ripple") {
            self.color(ui, "Color", [0, 255, 0], fill);
        }
        if matches!(name.as_str(), "Breathing" | "Spectrum Cycling") {
            let speed = if name == "Breathing" {
                "Breathing Speed"
            } else {
                "Spectrum Speed"
            };
            if field.is_some_and(|f| f.effect_speed)
                || matches!(self.0.get(speed), Some(Preference::Number(1..=3)))
            {
                ui.collapsing("Additional effect settings", |ui| {
                    self.number(
                        ui,
                        speed,
                        0,
                        &[(0, "Default"), (3, "Slow"), (2, "Medium"), (1, "Fast")],
                    )
                });
            }
        }
        match name.as_str() {
            "Reactive" | "Starlight" => {
                ui.label("Duration");
                let mut duration = match self.0.get("Duration") {
                    Some(Preference::Number(v)) => *v,
                    _ => 2,
                };
                if ui
                    .add(Slider::new(&mut duration, 1..=3).show_value(false))
                    .changed()
                {
                    self.0.insert("Duration", Preference::Number(duration));
                }
                caption(ui, "SHORT                 MEDIUM                 LONG");
            }
            "Wave" => {
                let dirs = field
                    .filter(|f| !zone && !f.directions.is_empty())
                    .map_or(&[1, 2][..], |f| f.directions.as_slice());
                let choices = dirs
                    .iter()
                    .map(|&code| {
                        (
                            i32::from(code),
                            match code {
                                1 => "Left",
                                2 => "Right",
                                3 => "Up",
                                4 => "Down",
                                5 => "Outward",
                                6 => "Inward",
                                8 | 11 => "Clockwise",
                                7 | 12 => "Counterclockwise",
                                _ => "Device",
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                let default = if dirs.contains(&2) { 2 } else { choices[0].0 };
                if picked.is_some()
                    && !matches!(self.0.get("Wave Direction"), Some(Preference::Number(v)) if choices.iter().any(|(code, _)| code == v))
                {
                    self.0.insert("Wave Direction", Preference::Number(default));
                }
                self.direction(ui, "Wave Direction", default, &choices);
                if !fast || self.0.get("Wave Rate") != Some(&Preference::Number(16)) {
                    ui.collapsing("Additional effect settings", |ui| {
                        self.number(
                            ui,
                            "Wave Rate",
                            33,
                            &[
                                (33, "Default"),
                                (75, "1"),
                                (55, "2"),
                                (40, "3"),
                                (25, "4"),
                                (15, "5"),
                            ],
                        )
                    });
                }
            }
            "Wheel" => self.direction(
                ui,
                "Wheel Direction",
                1,
                &[(1, "Clockwise"), (2, "Counterclockwise")],
            ),
            _ => {}
        }
        if *self != prior {
            // Write explicit palette mode and rate alongside the selection.
            // Otherwise a previous two-color profile can undo a one-color edit.
            if palette && !self.0.contains_key("Color Mode") {
                self.0
                    .insert("Color Mode", Preference::Choice(self.mode().into()));
            }
            if !port && let Ok(Some(value)) = presets::from_preferences(|k| self.0.get(k)) {
                presets::show_effect(value, |k, v| {
                    self.0.insert(k, v);
                });
            }
        }
        *self != prior
    }
}

pub(super) fn zone(ui: &mut Ui, pid: u16, mask: u16, value: &mut Value) {
    effect_editor(ui, pid, mask, value, false);
}
pub(super) fn effect_editor(ui: &mut Ui, pid: u16, mask: u16, value: &mut Value, fast: bool) {
    let field = presets::quick_field(pid);
    let mut edit = Editor::default();
    presets::show_effect(*value, |k, v| {
        edit.0.insert(k, v);
    });
    if edit.edit(ui, field, Some(mask), true, fast, false)
        && let Ok(Some(new)) = presets::from_preferences(|key| edit.0.get(key))
        && presets::supported_on(pid, mask, new, Some(*value))
    {
        *value = new;
    }
}

pub(super) fn headset(ui: &mut Ui, v: &mut crate::catalog::nxp::Effect) {
    use crate::catalog::{nxp::Effect::*, presets::Palette};
    let (a, b) = match *v {
        Static(c) => (Some(c), None),
        Breathing(p) => p.colors(),
        Frame(a, b) => (Some(a), Some(b)),
        _ => (None, None),
    };
    let first = a.unwrap_or([0, 255, 0]);
    let second = b.unwrap_or([0, 138, 255]);
    eframe::egui::ComboBox::from_id_salt("headset-effect")
        .selected_text(v.label())
        .show_ui(ui, |ui| {
            for fx in [
                Off,
                Static(first),
                Breathing(Palette::Single(first)),
                Spectrum,
                Meter(1),
                Frame(first, second),
            ] {
                let selected = v.label() == fx.label();
                if ui.selectable_label(selected, fx.label()).clicked() && !selected {
                    *v = fx;
                }
            }
        });
    if let Some(rgb) = static_color(ui, if let Static(c) = *v { Some(c) } else { None }) {
        *v = Static(rgb);
    }
    if let Breathing(p) = v {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(p, Palette::Random, "Random");
            ui.selectable_value(p, Palette::Single(first), "One color");
            ui.selectable_value(p, Palette::Pair(first, second), "Two colors");
        });
    }
    let split = matches!(*v, Frame(..));
    ui.horizontal_wrapped(|ui| match v {
        Breathing(Palette::Single(c)) => {
            ui.color_edit_button_srgb(c);
        }
        Frame(a, b) | Breathing(Palette::Pair(a, b)) => {
            if split {
                ui.label("Left");
            }
            ui.color_edit_button_srgb(a);
            if split {
                ui.label("Right");
            }
            ui.color_edit_button_srgb(b);
        }
        _ => (),
    });
}

// The legacy dock stores RGB directly; use the same compact picker and palette.
pub(super) fn dock_color(ui: &mut Ui, label: &str, rgb: &mut [u8; 3]) {
    ui.push_id(label, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.color_edit_button_srgb(rgb);
            ui.menu_button("▾", |ui| {
                if let Some(next) = static_color(ui, Some(*rgb)) {
                    *rgb = next;
                }
            });
        });
    });
}
