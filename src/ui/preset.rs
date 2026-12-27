//! One editor for a quick effect, shared by the profile and individual zones.
//! Build companion fields only after an explicit selection or color edit.
use super::*;
use crate::panels::Field;
use crate::{
    catalog::{Value, presets},
    product::Preference,
};
use std::collections::BTreeMap;
pub(in crate::ui) mod colors;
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

// Shared effect selector, using the native card style on every lighting page.
pub(super) fn effect_combo(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    selected: &str,
    options: impl FnOnce(&mut Ui),
) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.;
        ComboBox::from_id_salt(id)
            .selected_text(selected)
            .width(ui.available_width().min(240.))
            .truncate()
            .show_ui(ui, options);
    });
}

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
        let title =
            if label == "Color" && matches!(self.name(), "Breathing" | "Starlight" | "Tidal") {
                "Color 1"
            } else if label == "Second Color" {
                "Color 2"
            } else {
                label
            };
        ui.push_id(label, |ui| {
            ui.horizontal_wrapped(|ui| {
                if title != "Color 2" {
                    ui.label(tr(title));
                }
                let changed = palette_button(ui, title, &mut rgb);
                if changed || known.is_none() && (choose || command(ui, tr("Use color")).clicked())
                {
                    self.0.insert(label, Preference::Color(rgb));
                }
            });
        });
    }

    fn number(&mut self, ui: &mut Ui, label: &'static str, default: i32, choices: &[(i32, &str)]) {
        let current = match self.0.get(label) {
            Some(Preference::Number(v)) => *v,
            _ => default,
        };
        self.number_choices(ui, label, current, choices);
    }
    fn number_choices(
        &mut self,
        ui: &mut Ui,
        label: &'static str,
        current: i32,
        choices: &[(i32, &str)],
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(label));
            for &(value, title) in choices {
                if ui.selectable_label(current == value, tr(title)).clicked() {
                    self.0.insert(label, Preference::Number(value));
                }
            }
            if !choices.iter().any(|&(v, _)| v == current) {
                caption(ui, trf!("Device · {0}", current));
            }
        });
    }
    fn direction(&mut self, ui: &mut Ui, key: &'static str, current: i32, choices: &[(i32, &str)]) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Direction"));
            for &(code, name) in choices {
                let icon = match name {
                    "Left" => "←",
                    "Right" => "→",
                    "Up" => "↑",
                    "Down" => "↓",
                    "Outward" => "←→",
                    "Inward" => "→←",
                    "Clockwise" => "↻",
                    "Counterclockwise" => "↺",
                    _ => name,
                };
                let button = ui
                    .selectable_label(current == code, icon)
                    .on_hover_text(tr(name));
                button.widget_info(|| {
                    WidgetInfo::selected(
                        WidgetType::SelectableLabel,
                        ui.is_enabled(),
                        current == code,
                        tr(name),
                    )
                });
                if button.clicked() {
                    self.0.insert(key, Preference::Number(code));
                }
            }
            if let Some((_, title)) = choices.iter().find(|(v, _)| *v == current) {
                caption(ui, tr(title));
            } else {
                caption(ui, trf!("Device · {0}", current));
            }
        });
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
        let dirs = field
            .filter(|f| !f.directions.is_empty() && (!zone || f.directions.len() == 2))
            .map_or(&[1, 2][..], |f| f.directions.as_slice());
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
            caption(ui, tr("No supported quick effects available."));
            return false;
        }
        let can_select_static = mask.map_or_else(|| options.contains(&"Static"), |m| m & 2 != 0);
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
        effect_combo(ui, "preset", tr(text), |ui| {
            for option in options {
                if ui.selectable_label(text == option, tr(option)).clicked() {
                    picked = Some(option);
                }
            }
        });
        ui.add_space(6.);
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
        if can_select_static {
            let current = match (self.name(), self.0.get("Color")) {
                ("Static", Some(Preference::Color(c))) => Some(*c),
                _ => None,
            };
            // Keep the one-click solid color and hex shortcut from every effect.
            if let Some(rgb) = static_color(ui, current) {
                self.0
                    .insert("Quick Effect", Preference::Choice("Static".into()));
                self.0.insert("Color", Preference::Color(rgb));
            }
        }
        let name = self.name().to_owned();
        let palette = matches!(name.as_str(), "Breathing" | "Starlight");
        let mut fill = picked.is_some();
        if palette {
            // One row per choice, so Color 2 lines up under Color 1.
            if self.mode() != "Random" {
                self.color(ui, "Color", [0, 255, 0], fill);
                ui.horizontal_wrapped(|ui| {
                    let mut two = self.mode() == "Two colors";
                    if ui.checkbox(&mut two, tr("Color 2")).changed() {
                        self.0.insert(
                            "Color Mode",
                            Preference::Choice(if two { "Two colors" } else { "One color" }.into()),
                        );
                        fill = true;
                    }
                    if two {
                        self.color(ui, "Second Color", [0, 0, 255], fill);
                    }
                });
            }
            let mut random = self.mode() == "Random";
            if ui.checkbox(&mut random, tr("Random color")).changed() {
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
        } else if matches!(name.as_str(), "Reactive" | "Ripple")
            || name == "Static" && (!can_select_static || !self.0.contains_key("Color"))
        {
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
                expandable_subcard(ui, "Additional effect settings", None, |ui| {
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
                ui.label(tr("Duration"));
                let mut duration = match self.0.get("Duration") {
                    Some(Preference::Number(v @ 1..=3)) => *v as u8,
                    _ => 2,
                };
                if labeled_level(
                    ui,
                    "effect-duration",
                    &mut duration,
                    3,
                    [tr("Short"), tr("Medium"), tr("Long")],
                ) {
                    self.0
                        .insert("Duration", Preference::Number(i32::from(duration)));
                }
            }
            "Wave" => {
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
                // Display two-way firmware values using the equivalent panel
                // direction. Keep an unedited legacy preference intact.
                let current = match self.0.get("Wave Direction") {
                    Some(Preference::Number(code)) => presets::wave_option(*code, dirs),
                    _ => default,
                };
                let current = if picked.is_some() {
                    let selected = if choices.iter().any(|(code, _)| *code == current) {
                        current
                    } else {
                        default
                    };
                    self.0
                        .insert("Wave Direction", Preference::Number(selected));
                    selected
                } else {
                    current
                };
                self.direction(ui, "Wave Direction", current, &choices);
                if !fast || self.0.get("Wave Rate") != Some(&Preference::Number(16)) {
                    expandable_subcard(ui, "Additional effect settings", None, |ui| {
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
                match self.0.get("Wheel Direction") {
                    Some(Preference::Number(v)) => *v,
                    _ => 1,
                },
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
                presets::show_effect(value, dirs, |k, v| {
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
    presets::show_effect(*value, &[], |k, v| {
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
    effect_combo(ui, "headset-effect", tr(v.label()), |ui| {
        for fx in [
            Off,
            Static(first),
            Breathing(Palette::Single(first)),
            Spectrum,
            Meter(1),
            Frame(first, second),
        ] {
            let selected = v.label() == fx.label();
            if ui.selectable_label(selected, tr(fx.label())).clicked() && !selected {
                *v = fx;
            }
        }
    });
    ui.add_space(6.);
    if let Some(rgb) = static_color(ui, if let Static(c) = *v { Some(c) } else { None }) {
        *v = Static(rgb);
    }
    if let Breathing(p) = v {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(p, Palette::Random, tr("Random"));
            ui.selectable_value(p, Palette::Single(first), tr("One color"));
            ui.selectable_value(p, Palette::Pair(first, second), tr("Two colors"));
        });
    }
    let split = matches!(*v, Frame(..));
    ui.horizontal_wrapped(|ui| match v {
        Breathing(Palette::Single(c)) => {
            ui.color_edit_button_srgb(c);
        }
        Frame(a, b) | Breathing(Palette::Pair(a, b)) => {
            if split {
                ui.label(tr("Left"));
            }
            ui.color_edit_button_srgb(a);
            if split {
                ui.label(tr("Right"));
            }
            ui.color_edit_button_srgb(b);
        }
        _ => (),
    });
}

fn palette_button(ui: &mut Ui, label: &str, rgb: &mut [u8; 3]) -> bool {
    let before = *rgb;
    let picker = ui.color_edit_button_srgb(rgb);
    let [r, g, b] = *rgb;
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    // The bundled fonts don't all include a drop-down arrow. Make the
    // value itself the keyboard-accessible menu for swatches and hex input.
    let palette = editable_menu(ui, &hex, |ui| {
        if let Some(next) = colors::swatches(ui, Some(*rgb), label) {
            *rgb = next;
            ui.close();
        }
    });
    for (response, popup) in [
        (picker, accesskit::HasPopup::Dialog),
        (palette, accesskit::HasPopup::Menu),
    ] {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(tr(label));
            node.set_value(hex.as_str());
            node.set_has_popup(popup);
        });
        response.on_hover_text(tr("Choose a color."));
    }
    *rgb != before
}

pub(super) fn dock_color(ui: &mut Ui, label: &str, rgb: &mut [u8; 3]) {
    ui.push_id(label, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(label));
            palette_button(ui, label, rgb);
        });
    });
}
