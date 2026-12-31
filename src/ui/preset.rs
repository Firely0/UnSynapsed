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

// Shared effect selector, using the native card style on every lighting page.
pub(super) fn effect_combo(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    selected: &str,
    options: impl FnOnce(&mut Ui),
) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.;
        // The stock popup height cuts through the sixth enlarged row.
        // Fit a whole number of rows and keep overflow scrollable.
        let gap = ui.spacing().item_spacing.y;
        let row = ui.spacing().interact_size.y + gap;
        let room = (ui.ctx().content_rect().height() - 64.) * 0.5;
        let rows = ((room + gap) / row).floor().clamp(1., 10.);
        card_combo(ui, id, selected)
            .height(rows * row - gap)
            .show_ui(ui, options);
    });
}

/// Backend-neutral effect menu. Values are supplied by the caller, so a
/// dedicated Light ID is never interpreted as a catalog effect ID.
pub(super) fn effect_choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    current: T,
    selected: &str,
    choices: &[(T, &str)],
) -> Option<T> {
    let mut picked = None;
    effect_combo(ui, id, tr(selected), |ui| {
        for &(value, label) in choices {
            if ui.selectable_label(current == value, tr(label)).clicked() {
                picked = Some(value);
            }
        }
    });
    ui.add_space(6.);
    picked
}

/// Adapt dedicated effect IDs to the shared effect selector.
pub(super) fn profile_effect_choice(
    ui: &mut Ui,
    light: &mut Light,
    allowed: impl Fn(u8) -> bool,
) -> bool {
    let label = |effect: u8| {
        if effect == 3 {
            "Spectrum Cycling"
        } else {
            FX.get(usize::from(effect)).copied().unwrap_or("Select…")
        }
    };
    let choices: Vec<_> = (0..FX.len() as u8)
        .filter(|&id| allowed(id))
        .map(|id| (id, label(id)))
        .collect();
    let selected = choices
        .iter()
        .find(|(id, _)| *id == light.effect)
        .map_or("Select…", |(_, text)| *text);
    let Some(next) = effect_choice(ui, "preset", light.effect, selected, &choices) else {
        return false;
    };
    if next != light.effect {
        light.effect = next;
        light.random = false;
    }
    // Re-selecting the current zone's effect can update the other zones.
    true
}

/// Preserve the dedicated effect parameter encoding; only the fields are shared.
pub(super) fn profile_effect_parameters(ui: &mut Ui, light: &mut Light, show_static: bool) {
    if light.effect == 2 {
        field_switch(ui, &mut light.random, tr("Random colors"));
    }
    if (show_static && light.effect == 1)
        || matches!(light.effect, 5 | 6 | 9 | 10)
        || light.effect == 2 && !light.random
    {
        effect_color(ui, "Color", &mut light.rgb);
    }
    if matches!(light.effect, 6 | 9 | 10) {
        dock_color(ui, "Color 2", &mut light.alt);
    }
    if matches!(light.effect, 4 | 5) {
        expandable_subcard(ui, "Additional effect settings", None, |ui| {
            if light.effect == 4
                && let Some(direction) = effect_direction(
                    ui,
                    if light.reverse { 2 } else { 1 },
                    &[(1, "Left"), (2, "Right")],
                )
            {
                light.reverse = direction == 2;
            }
            ui.label(tr("Speed"));
            preset_choices(ui, &mut light.speed, &[1, 2, 3], |n| n.to_string());
        });
    }
}

/// Shared palette row. Dedicated lights keep their original RGB values.
pub(super) fn effect_color(ui: &mut Ui, label: &str, rgb: &mut [u8; 3]) -> bool {
    ui.push_id(label, |ui| {
        ui.horizontal_wrapped(|ui| {
            if label != "Color 2" {
                ui.label(tr(label));
            }
            palette_button(ui, label, rgb)
        })
        .inner
    })
    .inner
}

pub(super) fn effect_direction(ui: &mut Ui, current: i32, choices: &[(i32, &str)]) -> Option<i32> {
    let mut picked = None;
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
                picked = Some(code);
            }
        }
        if let Some((_, title)) = choices.iter().find(|(v, _)| *v == current) {
            caption(ui, tr(title));
        } else {
            caption(ui, trf!("Device · {0}", current));
        }
    });
    picked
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
            let changed = effect_color(ui, title, &mut rgb);
            if changed || known.is_none() && (choose || command(ui, tr("Use color")).clicked()) {
                self.0.insert(label, Preference::Color(rgb));
            }
        });
    }

    pub(super) fn frame_fps(&mut self, ui: &mut Ui, choices: &[i32]) {
        let key = crate::studio::quick::ARGB_FPS_KEY;
        let current = match self.0.get(key) {
            Some(Preference::Number(n)) => *n,
            _ => 0,
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Frame rate"));
            for &fps in choices {
                let label = if fps == 0 {
                    tr("Auto").to_string()
                } else {
                    fps.to_string()
                };
                if ui.selectable_label(current == fps, label).clicked() {
                    self.0.insert(key, Preference::Number(fps));
                }
            }
        });
    }

    fn number_value(&self, key: &str, default: i32) -> i32 {
        match self.0.get(key) {
            Some(Preference::Number(n)) => *n,
            _ => default,
        }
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
            ui.label(tr(if label == crate::studio::quick::FIRE_SPEED_KEY {
                "Speed"
            } else {
                label
            }));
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
        if let Some(code) = effect_direction(ui, current, choices) {
            self.0.insert(key, Preference::Number(code));
        }
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        field: Option<&Field>,
        mask: Option<u16>,
        zone: bool,
    ) -> bool {
        self.edit(
            ui,
            field,
            mask,
            zone,
            false,
            false,
            false,
            &[],
            None,
            None,
            false,
        )
    }
    pub(super) fn show_port(
        &mut self,
        ui: &mut Ui,
        field: Option<&Field>,
        pid: u16,
        monitor: Option<crate::catalog::scenes::Monitor>,
        native_mask: Option<u16>,
    ) -> bool {
        self.edit(
            ui,
            field,
            None,
            false,
            false,
            true,
            pid == crate::catalog::strips::USB,
            &[],
            native_mask.map(|mask| (pid, mask, None)),
            monitor,
            crate::catalog::strips::spec(pid).is_some(),
        )
    }
    pub(super) fn show_frame(
        &mut self,
        ui: &mut Ui,
        field: Option<&Field>,
        mask: Option<u16>,
        pid: u16,
        current: Option<Value>,
    ) -> bool {
        let extra: &[&str] = if crate::meter::AVAILABLE {
            &[
                "Static",
                "Breathing",
                "Spectrum Cycling",
                "Wave",
                "Starlight",
                "Fire",
                "Tidal",
                "Wheel",
                "Audio Meter",
            ]
        } else {
            &[
                "Static",
                "Breathing",
                "Spectrum Cycling",
                "Wave",
                "Starlight",
                "Fire",
                "Tidal",
                "Wheel",
            ]
        };
        self.edit(
            ui,
            field,
            mask,
            false,
            false,
            false,
            false,
            extra,
            Some((pid, mask.unwrap_or(0), current)),
            None,
            false,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn edit(
        &mut self,
        ui: &mut Ui,
        field: Option<&Field>,
        mask: Option<u16>,
        zone: bool,
        fast: bool,
        port: bool,
        argb: bool,
        extra: &[&str],
        native: Option<(u16, u16, Option<Value>)>,
        monitor: Option<crate::catalog::scenes::Monitor>,
        strips: bool,
    ) -> bool {
        let choices = field
            .filter(|_| !zone)
            .map_or(&[][..], |f| f.options.as_slice());
        let dirs = field
            .filter(|f| !f.directions.is_empty())
            .map_or(&[1, 2][..], |f| f.directions.as_slice());
        let dirs = if zone {
            presets::direct_wave_directions(dirs)
        } else {
            dirs
        };
        let prior = self.clone();
        let mut options = choices.iter().map(String::as_str).collect::<Vec<_>>();
        if let Some(mask) = mask {
            for name in presets::names(mask) {
                if !options.contains(&name) {
                    options.push(name);
                }
            }
        }
        for &name in extra {
            if !options.contains(&name) {
                options.push(name);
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
        let choices: Vec<_> = options
            .iter()
            .enumerate()
            .map(|(i, &name)| (i, name))
            .collect();
        let current = options
            .iter()
            .position(|&name| name == text)
            .unwrap_or(usize::MAX);
        let picked = effect_choice(ui, "preset", current, text, &choices).map(|i| options[i]);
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
                    if field_switch(ui, &mut two, tr("Color 2")).changed() {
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
            if field_switch(ui, &mut random, tr("Random color")).changed() {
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
        if name == "Tidal" {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| self.color(ui, "Color", [0, 255, 255], fill));
                ui.vertical(|ui| self.color(ui, "Second Color", [0, 0, 255], fill));
            });
        } else if name == "Audio Meter" {
            caption(ui, tr("Choose a playback output in Settings > Lighting."));
            self.color(ui, "Color", [0, 255, 0], fill);
        }
        // Initialize a newly chosen direction even if the settings card is closed.
        let choices = dirs
            .iter()
            .map(|&code| (i32::from(code), direction_name(code)))
            .collect::<Vec<_>>();
        let default = if dirs.contains(&2) {
            2
        } else {
            choices.first().map_or(2, |q| q.0)
        };
        let mut direction = match self.0.get("Wave Direction") {
            Some(Preference::Number(code)) => presets::wave_option(*code, dirs),
            _ => default,
        };
        if name == "Wave" && dirs.is_empty() {
            caption(ui, tr("This preset lets you change Wave speed only."));
        } else if name == "Wave" && picked.is_some() {
            if !choices.iter().any(|(code, _)| *code == direction) {
                direction = default;
            }
            self.0
                .insert("Wave Direction", Preference::Number(direction));
        }
        let is_native = native.is_some_and(|(pid, mask, current)| {
            presets::from_preferences(|k| self.0.get(k))
                .ok()
                .flatten()
                .is_some_and(|v| presets::supported_on(pid, mask, v, current))
        });
        let argb_fps = argb
            && cfg!(windows)
            && !is_native
            && matches!(
                name.as_str(),
                "Wave" | "Wheel" | "Starlight" | "Tidal" | "Breathing" | "Spectrum Cycling"
            );
        let frame_fps = !port && !extra.is_empty() && !is_native && !name.is_empty();
        let speed = match name.as_str() {
            "Breathing" => "Breathing Speed",
            "Fire" => crate::studio::quick::FIRE_SPEED_KEY,
            _ => "Spectrum Speed",
        };
        let has_speed = if name == "Fire" {
            frame_fps
        } else {
            matches!(name.as_str(), "Breathing" | "Spectrum Cycling")
                && (!extra.is_empty()
                    || field.is_some_and(|f| f.effect_speed)
                    || matches!(self.0.get(speed), Some(Preference::Number(1..=3))))
        };
        if has_speed
            || argb_fps
            || frame_fps
            || matches!(
                name.as_str(),
                "Reactive" | "Starlight" | "Wave" | "Wheel" | "Audio Meter" | "Ambient"
            )
        {
            expandable_subcard(ui, "Additional effect settings", None, |ui| {
                if has_speed {
                    self.number(
                        ui,
                        speed,
                        0,
                        &[(0, "Default"), (3, "Slow"), (2, "Medium"), (1, "Fast")],
                    );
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
                        if !choices.is_empty() {
                            self.direction(ui, "Wave Direction", direction, &choices);
                        }
                        if argb_fps
                            || !fast
                            || self.0.get("Wave Rate") != Some(&Preference::Number(16))
                        {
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
                            );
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
                    "Audio Meter" => {
                        let mut gain = self.number_value("Color boost", 100);
                        if ui
                            .add(
                                Slider::new(
                                    &mut gain,
                                    1..=i32::from(crate::studio::MAX_AUDIO_GAIN),
                                )
                                .text(tr("Color boost"))
                                .suffix("%"),
                            )
                            .changed()
                        {
                            self.0.insert("Color boost", Preference::Number(gain));
                        }
                    }
                    "Ambient" => {
                        use crate::studio::{ambient::Rate, quick};
                        if strips {
                            let mut mapped =
                                self.0.get(quick::MAP_KEY) == Some(&Preference::Toggle(true));
                            if field_switch(ui, &mut mapped, tr("Map colors to LEDs")).changed() {
                                self.0.insert(quick::MAP_KEY, Preference::Toggle(mapped));
                            }
                        }
                        let current = match self.0.get(quick::FPS_KEY) {
                            None => Some(Rate::default()),
                            Some(Preference::Number(n)) => Rate::from_fps(*n).ok(),
                            _ => None,
                        };
                        if let Some(rate) =
                            crate::ui::studio::ambient_rate(ui, quick::FPS_KEY, current)
                        {
                            self.0
                                .insert(quick::FPS_KEY, Preference::Number(rate.fps() as i32));
                        }
                        let mut rect = std::array::from_fn::<_, 4, _>(|i| {
                            self.number_value(quick::SIZE_KEYS[i], if i < 2 { 0 } else { 100 })
                                .clamp(0, 100)
                        });
                        let before = rect;
                        crate::ui::studio::screen_region(ui, &mut rect, monitor);
                        if rect != before {
                            for (k, v) in quick::SIZE_KEYS.into_iter().zip(rect) {
                                self.0.insert(k, Preference::Number(v));
                            }
                        }
                    }
                    _ => {}
                }
                if argb_fps {
                    self.frame_fps(ui, &[0, 30, 45, 60]);
                }
                if frame_fps {
                    self.frame_fps(ui, &[0, 10, 15, 20, 30]);
                }
            });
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

pub(super) fn direction_name(code: u8) -> &'static str {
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
    let rejected = ui.make_persistent_id(("rejected-effect", pid, mask));
    if edit.edit(
        ui,
        field,
        Some(mask),
        true,
        fast,
        false,
        false,
        &[],
        None,
        None,
        false,
    ) {
        if let Ok(Some(new)) = presets::from_preferences(|key| edit.0.get(key))
            && presets::supported_on(pid, mask, new, Some(*value))
        {
            *value = new;
            ui.data_mut(|d| d.remove::<Value>(rejected));
        } else {
            ui.data_mut(|d| d.insert_temp(rejected, *value));
        }
    }
    if ui.data(|d| d.get_temp::<Value>(rejected)) == Some(*value) {
        caption(
            ui,
            tr("This light does not offer the selected effect or speed"),
        );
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

#[cfg(test)]
mod wave_tests {
    use super::*;
    use presets::Preset;

    // Both Wi-Fi editors use the same picker, reconstructed from the last
    // reading each frame. Exercise that path including its popup and rate card.
    fn click(ctx: &Context, pid: u16, value: &mut Value, label: &str) -> FullOutput {
        let mut frame = |events| {
            offscreen_frame(
                ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500., 550.))),
                    events,
                    ..Default::default()
                },
                |ui| zone(ui, pid, (1 << 3) | (1 << 4), value),
            )
        };
        frame(vec![]);
        let out = frame(vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == tr(label) => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label} on {pid:04X}"));
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        frame(vec![])
    }

    #[test]
    fn wifi_wave_picker_commits_new_effect_and_preserves_a_reported_direction() {
        for (pid, direction) in [(0x30c, 1), (0x30d, 1), (0x310, 1), (0x316, 1), (0x317, 2)] {
            let ctx = Context::default();
            let mut value = Value::Effect(3, [0; 3]);
            click(&ctx, pid, &mut value, "Spectrum Cycling");
            let out = click(&ctx, pid, &mut value, "Wave");
            assert_eq!(
                value,
                Value::Preset(Preset::Wave {
                    direction,
                    rate: 33
                })
            );
            assert_eq!(out.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == tr("This preset lets you change Wave speed only."))),
                matches!(pid, 0x30c | 0x30d));
            let direction = 3 - direction;
            value = Value::Preset(Preset::Wave {
                direction,
                rate: 40,
            });
            let settings = click(&ctx, pid, &mut value, "Additional effect settings");
            let has = |s: &str| {
                settings
                    .shapes
                    .iter()
                    .any(|sh| matches!(&sh.shape, Shape::Text(t) if t.galley.text() == s))
            };
            assert_eq!(has("←"), matches!(pid, 0x310 | 0x316));
            assert_eq!(has("↑"), pid == 0x317);
            assert!(!has("↻"));
            click(&ctx, pid, &mut value, "2");
            assert_eq!(
                value,
                Value::Preset(Preset::Wave {
                    direction,
                    rate: 55
                })
            );
        }
    }
}
