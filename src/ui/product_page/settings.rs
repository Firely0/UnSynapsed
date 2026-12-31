//! Native device cards. A preference can be edited offline, but only a
//! registered Control with a fresh reading can reach the device worker.
use super::*;
use crate::{
    panels::{self, Field},
    product::{Preference, Preferences},
};
use std::collections::BTreeMap;
mod adaptive;
pub(in crate::ui) use adaptive::{power_description, profile_switch_off_card, switch_off_rows};
mod app_audio;
pub(crate) use app_audio::app_audio_routes;
#[cfg(any(windows, target_os = "macos"))]
pub(in crate::ui) use app_audio::picker::CablePicker;
mod audio;
mod boss;
mod controller_grid;
mod display;
mod equalizer;
mod fans;
pub(in crate::ui) mod game_mode;
mod headphones;
mod indicators;
pub(super) mod instructions;
mod layout;
mod lighting;
pub(in crate::ui) use lighting::draw_still;
pub(in crate::ui) use lighting::profile_brightness;
#[cfg(windows)]
pub(super) mod loupedeck;
mod performance;
mod port_effects;
mod power_sources;
mod rates;
pub(super) mod report;
pub(super) mod setup;
pub(in crate::ui) use layout::{Hit, matches_extra, shared_catalog_card};
mod speakers;
mod surround;
mod voice;
mod wiring;
use crate::catalog::system::screen as screens;

#[derive(Default)]
pub(super) struct Drafts(BTreeMap<(u16, String), Preferences>);

impl App {
    pub(in crate::ui) fn profile_preference_edits(
        &self,
        model: u16,
        name: &str,
    ) -> Option<&Preferences> {
        self.product.local.0.get(&(model, name.to_owned()))
    }
}

impl Drafts {
    pub(super) fn forget_profile(&mut self, model: u16, name: &str) {
        self.0.remove(&(model, name.into()));
    }
    pub(super) fn rename(&mut self, model: u16, old: &str, name: &str) {
        if let Some(draft) = self.0.remove(&(model, old.into())) {
            self.0.insert((model, name.into()), draft);
        }
    }
}

use crate::product::preference_key as key;
fn valid(f: &Field, v: &Preference) -> bool {
    match (f.kind.as_str(), v) {
        ("choice", Preference::Choice(text)) => f.options.contains(text),
        ("range", Preference::Number(n)) => {
            let step = f.input_step.map(i32::from).unwrap_or(f.step);
            (f.min..=f.max).contains(n) && (*n - f.min) % step == 0
        }
        ("toggle", Preference::Toggle(_)) => true,
        _ => false,
    }
}

fn unit(f: &Field) -> String {
    match f.unit.as_str() {
        "" | "%" | "°" => f.unit.clone(),
        other => format!(" {}", tr(other)),
    }
}
// The role is independent of how many subordinate toggles exist. Only a
// unique explicit master (Enabled or the card title) moves into the header.
fn explicit_master_field(g: &Group) -> Option<&'static str> {
    let mut masters = g.fields.iter().filter(|f| {
        f.kind == "toggle" && (f.label == "Enabled" || f.label.eq_ignore_ascii_case(g.name))
    });
    let field = *masters.next()?;
    masters.next().is_none().then_some(field.label.as_str())
}

fn local_header_field(g: &Group) -> Option<&'static str> {
    // Model-only connections can retain a saved sensitivity mode without
    // exposing a live stage table. Use the same dynamic header as native DPI.
    if g.hardware.is_none() && g.name == "Sensitivity" {
        return g.fields.iter().find_map(|&f| {
            (f.kind == "toggle" && f.label == "Sensitivity Stages").then_some(f.label.as_str())
        });
    }
    // Mixer brightness is a verified hardware range, but its accompanying
    // Enabled preference belongs to the local profile. Keep those routes
    // independent while placing the explicit local switch in the header.
    let mixer_lighting = matches!(
        (g.name, g.hardware),
        ("Fader Base", Some("Fader Base")) | ("Bleep Button", Some("Bleep Button"))
    );
    if (g.hardware.is_some() && g.name != "Volume" && !mixer_lighting)
        || matches!(
            g.name,
            "Smart Dimming" | "Switch Off Lighting" | "Effects" | "Audio Enhancement"
        )
    {
        return None;
    }
    explicit_master_field(g)
}
fn edit(
    ui: &mut Ui,
    f: &Field,
    current: Option<&Preference>,
    repeated_title: bool,
) -> Option<Preference> {
    let current = current.filter(|v| valid(f, v));
    let mut change = None;
    match f.kind.as_str() {
        "toggle" => {
            let mut on = matches!(current, Some(Preference::Toggle(true)));
            if field_switch(ui, &mut on, tr(&f.label)).changed() {
                change = Some(Preference::Toggle(on));
            }
        }
        "choice" => {
            if !repeated_title {
                ui.label(tr(&f.label));
            }
            let selected = match current {
                Some(Preference::Choice(s)) => s.as_str(),
                _ => "",
            };
            if f.options.len() <= 6 {
                let choices: Vec<_> = f.options.iter().map(String::as_str).collect();
                let mut choice = selected;
                preset_choices(ui, &mut choice, &choices, |value| tr(value).into());
                if choice != selected {
                    change = Some(Preference::Choice(choice.into()));
                }
            } else {
                card_combo(
                    ui,
                    "setting",
                    if selected.is_empty() {
                        tr("Select…")
                    } else {
                        tr(selected)
                    },
                )
                .show_ui(ui, |ui| {
                    for s in &f.options {
                        if ui.selectable_label(selected == s, tr(s)).clicked() {
                            change = Some(Preference::Choice(s.clone()));
                        }
                    }
                });
            }
        }
        "range" if f.unit == "DPI" => {
            if !repeated_title {
                ui.label(tr(&f.label));
            }
            let before = match current {
                Some(Preference::Number(n)) => *n,
                _ => f.min,
            };
            let mut dpi = before as u16;
            sensitivity::preference(ui, f, &mut dpi);
            if before != i32::from(dpi) {
                change = Some(Preference::Number(dpi.into()));
            }
        }
        "range" => {
            let mut n = match current {
                Some(Preference::Number(n)) => *n,
                _ => f.min,
            };
            if !repeated_title {
                ui.label(tr(&f.label));
            }
            if amount(
                ui,
                "model-level",
                &mut n,
                f.min..=f.max,
                f.step,
                &unit(f),
                true,
            ) {
                change = Some(Preference::Number(n));
            }
        }
        _ => {}
    }
    change
}

/// Generic UI state for the shared full-screen polling editor. The caller
/// owns rule validation, confirmation and persistence.
pub(in crate::ui) struct SmartPollingFields<'a> {
    pub requested: &'a mut bool,
    pub switch_enabled: bool,
    pub disclosure: FeatureDisclosure,
    pub rates: &'a [u16],
    pub limit: u16,
    pub selected: Option<u16>,
    pub rates_enabled: bool,
}

pub(in crate::ui) fn smart_polling_fields(
    ui: &mut Ui,
    fields: SmartPollingFields<'_>,
    notes: impl FnOnce(&mut Ui),
) -> Option<u16> {
    ui.add_space(10.);
    polling_switch_header(
        ui,
        fields.requested,
        fields.switch_enabled,
        fields.disclosure,
    );
    notes(ui);
    ui.add_enabled_ui(fields.rates_enabled, |ui| {
        ui.push_id("fullscreen-polling", |ui| {
            hardware::rate_choices(ui, fields.rates, fields.limit, fields.selected)
        })
        .inner
    })
    .inner
}

fn switcher_rule(
    pid: u16,
    desktop: Option<u16>,
    fullscreen: Option<u16>,
    preview: bool,
) -> Option<crate::catalog::polling::Rule> {
    let (desktop, fullscreen) = (desktop?, fullscreen?);
    (!preview && desktop != fullscreen).then_some(crate::catalog::polling::Rule {
        pid,
        desktop,
        fullscreen,
    })
}

struct Group {
    name: &'static str,
    hardware: Option<&'static str>,
    fields: Vec<&'static Field>,
    model_fields: Vec<(&'static str, &'static Field)>,
}

pub(crate) fn group_name(title: &str) -> &str {
    match title {
        "Wired Polling Rate" => "Polling Rate",
        "Screen Timeout Options" => "Screen Saver",
        "Low Battery Effects" => "Low Power Mode",
        "Mic Volume" => "Microphone",
        "Power Saving" => "Wireless Power Saving",
        other => other,
    }
}
fn argb_port_editor(p: &Product) -> bool {
    crate::catalog::strips::spec(p.pid).is_some()
        && p.controls.contains(&crate::catalog::Control::Ports)
}

fn custom_panel(p: &Product, name: &str) -> bool {
    if p.panel_unavailable(name) {
        return true;
    }
    // The shared port editor owns the geometry and count fields. The old
    // model-level LEDs per Fan choice is not a separate working control.
    if name == "ARGB Port" && crate::catalog::strips::spec(p.model).is_some() {
        return true;
    }
    #[cfg(not(target_os = "macos"))]
    if name == "ARGB Port" && p.controls.contains(&crate::catalog::Control::BoardLeds) {
        return true;
    }
    // Native Smart Dimming owns both fields; never add local duplicates.
    if name == "Smart Dimming" && p.controls.contains(&crate::catalog::Control::SmartDimming) {
        return true;
    }
    // Receiver LEDs have a single hardware control. Do not expose a
    // separate local choice on the cable where the LED is absent.
    if name == "Bass Boost" && p.controls.contains(&crate::catalog::Control::BassBoost) {
        return true;
    }
    if name == "Input Source"
        && p.controls
            .iter()
            .any(|c| matches!(c,crate::catalog::Control::Listening(s) if s.input()))
    {
        return true;
    }
    if name == "LED Indicator" && p.pid == 0xc2 {
        return true;
    }
    if crate::catalog::dsp::supported(p.pid)
        && (matches!(name, "EQ Band" | "EQ Properties" | "EQ Effect")
            || p.controls
                .iter()
                .any(|c| matches!(c, crate::catalog::Control::Processor(s) if s.group()==name)))
    {
        return true;
    }
    use crate::catalog::onboard::actuation::behavior;
    // Bluetooth can still use software Snap Tap. Per-switch firmware tables
    // and the USB travel stream do not follow a model's layout to that link.
    if controller::travel_needs_usb(p)
        && (name == "Wired Polling Rate"
            || !crate::catalog::onboard::actuation::supported(p.pid)
                && matches!(
                    name,
                    "Actuation"
                        | "Rapid Trigger"
                        | "Continuous Rapid Trigger"
                        | "Snap Flex"
                        | "Dual-Keypress Priority"
                        | "Macro & Keystroke Interruption"
                        | "Switch Dead-Zone"
                ))
    {
        return true;
    }
    if name == crate::game_input::quick::INPUT_PANEL
        && crate::game_input::quick::can_toggle_input(p)
    {
        return true;
    }
    if (name == "Dual-Purpose Modifier Keys"
        && crate::catalog::onboard::actuation::modtap::available(p.pid))
        || (name == "Switch Dead-Zone" && behavior::zones(p.pid))
        || (name == "Macro & Keystroke Interruption"
            && (behavior::interrupts(p.pid) || crate::game_keys::interrupt::supported(p.pid)))
        || (matches!(name, "Snap Tap" | "Snap Flex" | "Dual-Keypress Priority")
            && crate::catalog::onboard::actuation::priority_on_customize(p.pid))
    {
        return true;
    }
    if (matches!(name, "Actuation" | "Rapid Trigger")
        && crate::game_keys::response::supported(p.pid))
        || (name == "Actuation" && crate::catalog::onboard::actuation::supported(p.pid))
        || (matches!(
            name,
            "Rapid Trigger"
                | "Continuous Rapid Trigger"
                | "Snap Tap"
                | "Snap Flex"
                | "Dual-Keypress Priority"
        ) && crate::catalog::onboard::actuation::rapid(p.pid))
    {
        return true;
    }
    if matches!(name, "Rotation" | "Dynamic Sensitivity")
        && p.controls.contains(&crate::catalog::Control::Dynamic)
    {
        return true;
    }
    false
}
pub(crate) fn superseded(p: &Product, name: &str, label: &str, fast: bool) -> bool {
    if name == "LED Indicator"
        && p.controls
            .iter()
            .any(|c| matches!(c, crate::catalog::Control::Indicator(_)))
    {
        return true;
    }
    if custom_panel(p, name) {
        return true;
    }
    // Avnera encodes off in the same byte as the volume.
    if name == crate::catalog::valkyrie::SIDE
        && label == "Enabled"
        && crate::catalog::sidetone::avnera_steps(p.pid).is_some()
    {
        return true;
    }
    // A sidetone switch does not replace the separate volume slider, even
    // though the slider's label matches the name of its group.
    if p.controls
        .iter()
        .any(|c| matches!(c, crate::catalog::Control::Sound(s) if s.group() == name))
    {
        return p.controls.iter().any(
            |c| matches!(c, crate::catalog::Control::Sound(s) if s.matches_panel(name, label)),
        );
    }
    if p.controls.iter().any(|c| match c {
        crate::catalog::Control::BluetoothEffect { .. } => {
            name == "Effects" && label == "Quick Effect"
        }
        crate::catalog::Control::NxpLight | crate::catalog::Control::Kraken { rgb: true } => {
            name == "Effects"
        }
        crate::catalog::Control::DischargeCurve => name == "Battery Selection",
        crate::catalog::Control::FluxIndicator(_) => {
            name == "Power Indicator" && label == c.label()
        }
        crate::catalog::Control::SilenceDetection
        | crate::catalog::Control::Sound(crate::catalog::sound::Setting::Power) => {
            name == "Power Saving" && label == "Enabled"
        }
        crate::catalog::Control::SilenceTimeout
        | crate::catalog::Control::Sound(crate::catalog::sound::Setting::Timeout) => {
            name == "Power Saving" && label == "Timeout"
        }
        crate::catalog::Control::HapticProfile => {
            name == "Audio-to-Haptics Profile"
                && matches!(
                    label,
                    "Audio-to-Haptics Profile" | "Upper frequency" | "Gain"
                )
        }
        crate::catalog::Control::Haptics => {
            name == "Haptic Intensity" && matches!(label, "Enabled" | "Haptic Intensity")
        }
        crate::catalog::Control::MicrophoneMute => {
            matches!(name, "Microphone" | "Mic Volume") && label == "Enabled"
        }
        crate::catalog::Control::MicrophoneVolume => {
            matches!(name, "Microphone" | "Mic Volume")
                && matches!(label, "Microphone Volume" | "Mic Volume")
        }
        crate::catalog::Control::SwitchOptimization => {
            name.eq_ignore_ascii_case("Keyswitch Optimization") && label == "Mode"
        }
        crate::catalog::Control::FreeSpin => name == "Scroll Wheel" && label == "Scrolling Mode",
        crate::catalog::Control::Scroll(s) => {
            name == "Scroll Wheel"
                && (s.label() == label
                    || *s == crate::catalog::scroll::Field::Mode
                        && crate::catalog::scroll::DISABLE.contains(&label))
        }
        crate::catalog::Control::Pad(f) => f.covers(name, label),
        crate::catalog::Control::Ports => name == "ARGB Port" && label == "LEDs per Fan",
        crate::catalog::Control::CoolingLights => {
            name == "Brightness" && matches!(label, "Enabled" | "Global Brightness")
        }
        crate::catalog::Control::Cooler(part) => name == part.label() && label == "Mode",
        crate::catalog::Control::Seiren(s) => s.replaces(name, label),
        crate::catalog::Control::MixerEffect(s) => s.name() == name && label == "Enabled",
        crate::catalog::Control::Mixer(_) => matches!(
            (name, label),
            ("Fader Base", "Brightness")
                | ("Bleep Button", "Brightness When Inactive")
                | (
                    "Razer Wordmark" | "Channel Number" | "Channel Mute" | "Microphone Mute",
                    "Enabled"
                )
        ),
        crate::catalog::Control::BluetoothLight => {
            name == "Brightness" && matches!(label, "Enabled" | "Brightness")
        }
        crate::catalog::Control::BluetoothSleep => {
            name == "Wireless Power Saving" && matches!(label, "Enabled" | "Timeout")
        }
        crate::catalog::Control::Valkyrie(s) => s.matches(name, label),
        crate::catalog::Control::Cancellation => {
            name == crate::catalog::noise::GROUP && matches!(label, "Enabled" | "Mode")
        }
        crate::catalog::Control::Sidetone(s) => s.matches(name, label),
        crate::catalog::Control::System(s) => s.matches(name, label),
        crate::catalog::Control::Laptop(f) => f.label() == name,
        crate::catalog::Control::PerformanceMode => {
            (name == "Performance Modes"
                && matches!(label, "Performance Mode" | "Fan Control" | "Fan Speed"))
                || (name == "Fan Control" && label == "Control")
        }
        crate::catalog::Control::GameChat => name == "Volume" && label == "Game/Chat Balance",
        crate::catalog::Control::Listening(s) => s.group() == name && s.label() == label,
        crate::catalog::Control::Prompt(s) => {
            name == crate::catalog::prompts::GROUP && label == s.field()
        }
        crate::catalog::Control::Oled(s) => s.matches(name, label),
        crate::catalog::Control::Gamepad(setting) => setting.matches_panel(name, label),
        crate::catalog::Control::Display(f) => f.group() == name,
        crate::catalog::Control::Camera(prop) => prop.matches(name, label),
        _ => false,
    }) {
        return true;
    }
    if name == "Smart Tracking" && matches!(label, "Asymmetric Cut-Off" | "Tracking Distance") {
        return p.controls.iter().any(|c| {
            matches!(
                c,
                crate::catalog::Control::Tracking | crate::catalog::Control::SurfaceTracking
            )
        });
    }
    if name == "Sensitivity"
        && crate::catalog::two_way_dpi(p.pid)
        && matches!(
            label,
            "Mode" | "Basic Sensitivity" | "Advanced Sensitivity" | "Sensitivity"
        )
    {
        return crate::catalog::can_resize_stages(p.pid);
    }
    if name == "Sensitivity" && label == "Sensitivity Stages" {
        return crate::catalog::can_resize_stages(p.pid) || crate::catalog::local_stages(p.pid);
    }
    // A stored logo or wheel setting is not the overall profile brightness.
    if name == "Brightness"
        && !p.controls.iter().any(|c| {
            matches!(
                c,
                crate::catalog::Control::BladeBrightness
                    | crate::catalog::Control::Brightness { zone: 5 | 0, .. }
            )
        })
    {
        return false;
    }
    if matches!(label, "Enabled" | "Timeout")
        && matches!(name, "Dim Lighting" | "Wireless Power Saving")
        && p.controls.iter().any(|c| {
            matches!(c, crate::catalog::Control::Timer(..)) && hardware::control_group(*c) == name
        })
    {
        return true;
    }
    if label == "Enabled" {
        match name {
            "Gaming Mode" if crate::catalog::gaming::control(p).is_some() => {
                return true;
            }
            "Do Not Disturb" => return p.controls.contains(&crate::catalog::Control::DoNotDisturb),
            "Wireless Power Saving" => {
                return p
                    .controls
                    .contains(&crate::catalog::Control::SilenceDetection)
                    || (crate::catalog::power::zero_disables(p.pid)
                        && p.controls
                            .contains(&crate::catalog::Control::SilenceTimeout));
            }
            _ => {}
        }
    }
    if name == crate::catalog::gaming::TITLE
        && label == crate::catalog::gaming::ONLY
        && crate::catalog::gaming::control(p).is_some()
    {
        return true;
    }
    name.eq_ignore_ascii_case(label)
        || matches!(
            (name, label),
            ("Low Power Mode", "Battery Threshold")
                | ("Wireless Power Saving", "Timeout")
                | ("Brightness" | "Gaming mode", "Enabled")
                | ("Brightness", "Global Brightness")
                | ("Scroll Wheel", "Scroll Acceleration" | "Smart-Reel")
        )
        || fast
            && name == "Polling Rate"
            && matches!(
                label,
                "Smart Polling Rate Switcher" | "Full-Screen Polling Rate"
            )
}

fn matrix_editor(pid: u16, section: &str, name: &str) -> bool {
    section == "Lighting"
        && name == "Effects"
        && crate::catalog::quick_lighting::matrix::supported(pid)
}

fn groups(app: &App, p: &Product, section: &str) -> Vec<Group> {
    registered(Some(app), p, section)
}

/// The catalog uses the same editors and supplements as a device page,
/// before any live readings or temporary editor visibility apply.
fn registered(app: Option<&App>, p: &Product, section: &str) -> Vec<Group> {
    use crate::catalog::{Control, Value, system::panel};
    // Defensive guard for stale navigation or a direct settings-card call.
    if p.bluetooth && crate::catalog::strips::spec(p.model).is_some() && section != "Lighting" {
        return Vec::new();
    }
    let mut groups = Vec::<Group>::new();
    let local_dim = section == "Lighting" && app.is_some_and(|a| a.prefer_local_dimming(p));
    let readings = app
        .filter(|a| a.hardware.selected == Some(p.pid))
        .map_or(&[][..], |a| a.hardware.readings.as_slice());
    let mut include = |c: crate::catalog::Control| {
        if c.original_receiver_only() && app.is_some_and(|a| a.hardware.radios.contains_key(&p.pid))
        {
            return;
        }
        if c.tab_for(p.pid) != section || (local_dim && c == crate::catalog::Control::SmartDimming)
        {
            return;
        }
        // Only a current controller and a successful animation read
        // establish this conditional Lighting card.
        if c == Control::Laptop(panel::Field::Startup)
            && (!p.controls.contains(&c)
                || !readings.iter().any(|(field, value, _)| {
                    *field == c
                        && matches!(value, Ok(Value::Laptop(panel::Setting::Startup { .. })))
                }))
        {
            return;
        }
        let group = hardware::control_group(c);
        if !groups.iter().any(|g| g.hardware == Some(group)) {
            groups.push(Group {
                name: group,
                hardware: Some(group),
                fields: vec![],
                model_fields: vec![],
            });
        }
    };
    let mut battery_error = false;
    if readings.is_empty() {
        for &c in &p.controls {
            include(c);
        }
    } else {
        for (c, value, _) in readings {
            battery_error |= c.is_battery() && value.is_err();
            include(*c);
        }
    }
    // The GATT preset replaces the USB lighting editor. Other sections can
    // still have offline fields and shortcuts shared with the wired layout.
    if p.bluetooth
        && section == "Lighting"
        && (crate::catalog::strips::spec(p.model).is_some() || p.bluetooth_presets().is_some())
    {
        layout::supplement(p, section, &mut groups);
        return groups;
    }
    // Keep the native card registered even before its first successful read.
    if section == "Lighting" && p.controls.contains(&crate::catalog::Control::SmartDimming) {
        include(crate::catalog::Control::SmartDimming);
    }
    if section == "Customize"
        && let Some(c) = crate::catalog::gaming::control(p)
    {
        include(c);
    }
    // A partial or failed settings read must not replace the controller's
    // verified port editor with an inherited model-only choice.
    if section == "Customize" && argb_port_editor(p) {
        include(crate::catalog::Control::Ports);
    }
    #[cfg(not(target_os = "macos"))]
    if section == "Customize" && p.controls.contains(&crate::catalog::Control::BoardLeds) {
        include(crate::catalog::Control::BoardLeds);
    }
    let fast = p.switching();
    // A partial refresh may omit polling while other controls succeed.
    // Keep the read action and any running switcher's Stop action reachable.
    if fast
        && let Some(c) = p
            .controls
            .iter()
            .copied()
            .find(|c| c.switchable_polling(p.pid))
    {
        include(c);
    }
    if section == "Demo"
        && let Some(name) = crate::catalog::levels::surround::demo(p.pid)
    {
        groups.push(Group {
            name,
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    // A discoverable lighting interface owns its common Brightness card
    // even before individual zones have been read. The fields below are
    // subsequently merged into that same card instead of a local duplicate.
    if section == "Lighting"
        && !crate::studio::quick::separate_brightness(p.pid)
        && (p
            .controls
            .iter()
            .any(|c| matches!(c, crate::catalog::Control::Brightness { .. }))
            || crate::catalog::scenes::candidate(p.pid)
                && p.controls
                    .iter()
                    .any(|c| matches!(c, crate::catalog::Control::Chroma(_))))
        && !groups.iter().any(|g| g.hardware == Some("Brightness"))
    {
        groups.push(Group {
            name: "Brightness",
            hardware: Some("Brightness"),
            fields: vec![],
            model_fields: vec![],
        });
    }
    for panel in panels::for_tab(p.model, section) {
        if screens::handles(p.pid, &panel.title)
            || screens::laptop_rate(p.pid) == Some(panel.title.as_str())
        {
            groups.push(Group {
                name: panel.title.as_str(),
                hardware: None,
                fields: vec![],
                model_fields: vec![],
            });
            continue;
        }
        if speakers::handles(p, &panel.title) {
            groups.push(Group {
                name: speakers::TITLE,
                hardware: None,
                fields: vec![],
                model_fields: vec![],
            });
            continue;
        }
        // Informational panels remain in the registry for reference. They
        // have neither preferences nor an independent hardware editor.
        if panel.fields.is_empty() {
            continue;
        }
        let title = panel.title.as_str();
        if custom_panel(p, title) {
            continue;
        }
        // Old camera profiles use Camera / Camera or Customize / Camera
        // keys. Keep those exact fields in the matching live card's saved
        // preferences, including when manual focus has a stored value.
        let mut moved = Vec::new();
        if title == "Camera" && crate::catalog::camera::known(p.pid) {
            use crate::catalog::camera::{Feature, Property};
            for field in &panel.fields {
                let property = match field.label.as_str() {
                    "Auto Focus" | "Manual Focus" => Property::Focus,
                    "Shutter Guard" => Property::Isp(Feature::ExposureLimit),
                    _ => continue,
                };
                if p.controls.contains(&Control::Camera(property))
                    && let Some(g) = groups
                        .iter_mut()
                        .find(|g| g.hardware == Some(property.group()))
                {
                    g.model_fields.push((title, field));
                    moved.push(field.label.as_str());
                }
            }
        }
        let fields = || {
            panel.fields.iter().filter(|field| {
                if crate::catalog::dsp::supported(p.pid)
                    && title == "Microphone"
                    && field.label == "Front Dial"
                {
                    return false;
                }
                if moved.contains(&field.label.as_str()) {
                    return false;
                }
                !(title.eq_ignore_ascii_case(game_mode::TITLE)
                    && game_mode::on_board(p.pid, &field.label))
            })
        };
        if let Some(g) = groups
            .iter_mut()
            .find(|g| g.hardware.is_some() && g.name.eq_ignore_ascii_case(group_name(title)))
        {
            // A live control can replace the widget without representing
            // every saved value (e.g. global vs per-zone brightness).
            let individual_effects = g.name == "Effects"
                && readings.iter().any(|(c, v, _)| {
                    matches!(c, crate::catalog::Control::Effect { .. })
                        && c.live_only_for(p.pid)
                        && v.is_ok()
                });
            for field in fields() {
                if individual_effects || superseded(p, g.name, &field.label, fast) {
                    g.model_fields.push((title, field));
                } else {
                    g.fields.push(field);
                }
            }
        } else if fields().next().is_some() {
            groups.push(Group {
                name: title,
                hardware: None,
                fields: fields().collect(),
                model_fields: vec![],
            });
        }
    }
    if matrix_editor(p.pid, section, "Effects") && !groups.iter().any(|g| g.name == "Effects") {
        groups.push(Group {
            name: "Effects",
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    if section == "Customize" && crate::catalog::gaming::software(p) {
        groups.retain(|g| !g.name.eq_ignore_ascii_case(game_mode::TITLE));
        groups.push(Group {
            name: game_mode::TITLE,
            hardware: None,
            fields: game_mode::software_fields().iter().collect(),
            model_fields: vec![],
        });
    }
    if crate::game_keys::section(p) == Some(section) && !groups.iter().any(|g| g.name == "Snap Tap")
    {
        groups.push(Group {
            name: "Snap Tap",
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    layout::supplement(p, section, &mut groups);
    adaptive::supplement(p, section, &mut groups);
    // Hide only a redundant charge readout. A panel with editable fields,
    // saved values or a different control must survive even on the same card.
    if section == "Customize"
        && App::software_clutch_card_available(p)
        && !groups.iter().any(|g| g.name == "Sensitivity Clutch")
    {
        groups.push(Group {
            name: "Sensitivity Clutch",
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    if section == "Performance"
        && App::software_fly_card_available(p)
        && !groups.iter().any(|g| g.name == "On-the-fly Sensitivity")
    {
        groups.push(Group {
            name: "On-the-fly Sensitivity",
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        });
    }
    if section == "Power"
        && let Some(app) = app
        && !app.stopped
        && !battery_error
        && !crate::catalog::room_lights::supported(p.pid)
        && p.pid != 0x301
        && app.hardware.catalog_charge(p.pid).is_some()
    {
        groups.retain(|g| {
            g.hardware != Some("Battery") || !g.fields.is_empty() || !g.model_fields.is_empty()
        });
    }
    if section == "Customize" {
        let show = app.is_none_or(|a| a.product.shows_controller(p.pid));
        let mut names = if show {
            controller::card_names(p)
        } else {
            Vec::new()
        };
        if crate::catalog::system::indicators::supported(p.pid) {
            names.push(crate::catalog::system::indicators::TITLE);
        }
        if show && controller::inline_switches(p) {
            names.push("Switch Dead-Zone");
        }
        for name in names {
            if !groups.iter().any(|g| g.name == name) {
                groups.push(Group {
                    name,
                    hardware: None,
                    fields: vec![],
                    model_fields: vec![],
                });
            }
        }
    }
    // Keep the device's original panel order as live readings replace
    // the offline controls. Extra controls follow the matching panels.
    let order = panels::for_tab(p.model, section);
    groups.sort_by_key(|g| {
        order
            .iter()
            .position(|panel| {
                group_name(&panel.title).eq_ignore_ascii_case(g.name)
                    || (g.hardware == Some("Focus")
                        && panel.title == "Camera"
                        && g.model_fields.iter().any(|(name, _)| *name == "Camera"))
            })
            .unwrap_or(usize::MAX)
    });
    groups
}

pub(in crate::ui) fn local_keyboard_session() -> bool {
    #[cfg(target_os = "linux")]
    return crate::foreground::LINUX_SESSION.wayland
        || crate::foreground::x11::local_display(&std::env::var("DISPLAY").unwrap_or_default());
    #[cfg(not(target_os = "linux"))]
    cfg!(any(windows, target_os = "macos"))
}

pub(super) fn local_count(app: &App, p: &Product, section: &str) -> usize {
    groups(app, p, section).iter().map(|g| g.fields.len()).sum()
}

#[derive(Default)]
struct Form {
    saved: Preferences,
    draft: Preferences,
    mixed_levels: Vec<(&'static str, u8)>,
    keyboard_effect: Option<crate::catalog::Control>,
    // One support action per page, outside the failed editor's disabled UI.
    report: Option<(&'static str, String)>,
}

// Keep each effect's level beside its own switch without changing keys
// or hiding unpaired ranges on other devices.
fn ordered_fields(group: &Group) -> Vec<&'static Field> {
    if !matches!(
        group.name,
        "Mic Enhancement" | "Mic Enhancements" | "Audio Enhancement" | "Enhancements"
    ) {
        return group.fields.clone();
    }
    let mut result = Vec::with_capacity(group.fields.len());
    for &field in &group.fields {
        if field.kind == "range"
            && let Some(name) = field.label.strip_suffix(" Level")
            && group
                .fields
                .iter()
                .any(|f| f.kind == "toggle" && f.label == name)
        {
            continue;
        }
        result.push(field);
        if field.kind == "toggle" {
            let label = format!("{} Level", field.label);
            if let Some(&level) = group
                .fields
                .iter()
                .find(|f| f.kind == "range" && f.label == label)
            {
                result.push(level);
            }
        }
    }
    result
}

/// One effect switch and its optional strength slider. The callers retain
/// their own native/local state, defaults, legacy conversions and save paths.
fn effect_control(
    ui: &mut Ui,
    header: Option<CardHeaderSwitch>,
    label: &str,
    on: &mut bool,
    level: Option<(&Field, &mut i32)>,
) -> (bool, bool) {
    let switched = master_switch(ui, header, on, label).changed();
    let adjusted = level.is_some_and(|(field, value)| {
        amount(
            ui,
            "effect-level",
            value,
            field.min..=field.max,
            field.step,
            &unit(field),
            *on,
        )
    });
    (switched, adjusted)
}

// Pair only actual local fields that describe one effect. In particular,
// a hardware mute, a microphone volume or an unrelated slider isn't a pair.
fn effect_level_for(section: &str, group: &Group, toggle: &Field) -> Option<&'static Field> {
    if toggle.kind != "toggle"
        || group.hardware.is_some()
        || !matches!(section, "Mic" | "Enhancement" | "Sound")
    {
        return None;
    }
    let named = format!("{} Level", toggle.label);
    let single = toggle.label == "Enabled"
        && matches!(
            group.name,
            "Bass Boost" | "Sound Normalization" | "Voice Clarity"
        );
    if !single
        && !matches!(
            group.name,
            "Audio Enhancement"
                | "Mic Enhancement"
                | "Mic Enhancements"
                | "Enhancements"
                | "Microphone"
        )
    {
        return None;
    }
    let mut matching = group.fields.iter().copied().filter(|field| {
        field.kind == "range" && (field.label == named || (single && field.label == group.name))
    });
    let level = matching.next()?;
    matching.next().is_none().then_some(level)
}

fn power_preference_field(section: &str, group: &Group, f: &Field) -> bool {
    section == "Power"
        && match (f.label.as_str(), f.unit.as_str(), f.kind.as_str()) {
            ("Timeout", "min", "range" | "choice") => matches!(
                group.name,
                "Wireless Power Saving" | "Power Saving" | "Dim Lighting"
            ),
            ("Battery Threshold", "%", "range") => {
                matches!(group.name, "Low Power Mode" | "Low Battery Effects")
            }
            _ => false,
        }
}

fn power_preference(ui: &mut Ui, f: &Field, current: Option<&Preference>) -> Option<Preference> {
    let current = current.filter(|v| valid(f, v));
    ui.label(tr(&f.label));
    if f.kind == "choice" {
        let selected = match current {
            Some(Preference::Choice(s)) => s.as_str(),
            _ => "",
        };
        let choices: Vec<_> = f.options.iter().map(String::as_str).collect();
        let mut next = selected;
        preset_choices(ui, &mut next, &choices, |value| trf!("{0} min", tr(value)));
        return (next != selected).then(|| Preference::Choice(next.into()));
    }
    let mut value = match current {
        Some(Preference::Number(n)) => *n,
        _ => f.min,
    };
    let changed = if f.unit == "min" {
        hardware::power_minutes_fields(ui, "model-level", &mut value, f.min..=f.max, f.step)
    } else {
        hardware::power_percent_fields(ui, "model-level", &mut value, f.min..=f.max, f.step)
    };
    changed.then_some(Preference::Number(value))
}

impl Form {
    fn model_values(&self, section: &str, group: &Group) -> Vec<String> {
        group
            .model_fields
            .iter()
            .filter_map(|&(title, field)| {
                // Some releases stored the normalized hardware group name.
                let value = self
                    .get(&key(section, title, &field.label))
                    .or_else(|| self.get(&key(section, group.name, &field.label)))?;
                let text = match value {
                    Preference::Number(n) => format!("{n}{}", unit(field)),
                    Preference::Choice(choice) => format!("{}{}", tr(choice), unit(field)),
                    Preference::Toggle(on) => if *on { tr("On") } else { tr("Off") }.into(),
                    _ => return None,
                };
                Some(format!("{} · {text}", tr(&field.label)))
            })
            .collect()
    }

    fn get(&self, k: &str) -> Option<&Preference> {
        self.draft.get(k).or_else(|| self.saved.get(k))
    }
    fn set(&mut self, k: String, v: Preference) {
        if self.saved.get(&k) == Some(&v) {
            self.draft.remove(&k);
        } else {
            self.draft.insert(k, v);
        }
    }
    fn fields(
        &mut self,
        ui: &mut Ui,
        section: &str,
        group: &Group,
        header: Option<(&str, CardHeaderSwitch)>,
        pid: Option<u16>,
    ) {
        for f in ordered_fields(group) {
            if f.label == "Quick Effect" {
                continue;
            }
            if group.fields.iter().any(|toggle| {
                effect_level_for(section, group, toggle).is_some_and(|level| level.label == f.label)
            }) {
                continue;
            }
            let k = key(section, group.name, &f.label);
            ui.push_id(&k, |ui| {
                if let Some(level) = effect_level_for(section, group, f) {
                    let level_key = key(section, group.name, &level.label);
                    let mut on = matches!(self.get(&k), Some(Preference::Toggle(true)));
                    let mut value = match self.get(&level_key).filter(|v| valid(level, v)) {
                        Some(Preference::Number(n)) => *n,
                        _ => level.min,
                    };
                    let (switched, adjusted) = effect_control(
                        ui,
                        header
                            .filter(|(label, _)| *label == f.label)
                            .map(|(_, slot)| slot),
                        tr(&f.label),
                        &mut on,
                        Some((level, &mut value)),
                    );
                    if switched {
                        self.set(k.clone(), Preference::Toggle(on));
                    }
                    if adjusted {
                        self.set(level_key, Preference::Number(value));
                    }
                    return;
                }
                if power_preference_field(section, group, f) {
                    if let Some(value) = power_preference(ui, f, self.get(&k)) {
                        self.set(k.clone(), value);
                    }
                    return;
                }
                // Preserve the same saved preference and completed-edit path.
                if let Some((label, slot)) = header
                    && f.label == label
                    && f.kind == "toggle"
                {
                    let mut on = matches!(self.get(&k), Some(Preference::Toggle(true)));
                    let response = if group.name == "Sensitivity" && f.label == "Sensitivity Stages"
                    {
                        slot.dynamic(ui, &mut on, tr("Sensitivity"), tr("Sensitivity Stages"))
                    } else {
                        slot.show(ui, &mut on, tr(&f.label))
                    };
                    if response.changed() {
                        self.set(k.clone(), Preference::Toggle(on));
                    }
                    return;
                }
                if let Some(pid) = pid
                    && section == "Performance"
                    && group.name == "Sensitivity"
                    && group.hardware.is_none()
                    && f.kind == "range"
                    && f.label == "Sensitivity"
                    && f.unit == "DPI"
                {
                    let before = match self.get(&k).filter(|v| valid(f, v)) {
                        Some(Preference::Number(n)) => *n,
                        _ => f.min,
                    };
                    let mut dpi = before as u16;
                    sensitivity::model_sensitivity(ui, f, &mut dpi, pid);
                    if before != i32::from(dpi) {
                        self.set(k.clone(), Preference::Number(dpi.into()));
                    }
                    return;
                }
                let fallback = (group.name == crate::ui::mixer::console::MAPPING).then(|| {
                    Preference::Choice(crate::ui::mixer::console::default_action(&f.label).into())
                });
                if let Some(v) = edit(
                    ui,
                    f,
                    self.get(&k).or(fallback.as_ref()),
                    f.label.eq_ignore_ascii_case(group.name),
                ) {
                    self.set(k.clone(), v);
                }
            });
        }
        if group.fields.iter().any(|f| f.label == "Quick Effect") {
            self.effect_fields(ui, section, group, None);
        }
    }
}

impl Form {
    fn sensor_fields(
        &mut self,
        ui: &mut Ui,
        section: &str,
        group: &Group,
        header: Option<CardHeaderSwitch>,
    ) {
        use crate::catalog::advanced::MODES;
        let enabled_key = key(section, group.name, "Enabled");
        let mut enabled = matches!(self.get(&enabled_key), Some(Preference::Toggle(true)));
        let toggled = if let Some(slot) = header {
            slot.show(ui, &mut enabled, tr("Enabled")).changed()
        } else {
            field_switch(ui, &mut enabled, tr("Enabled")).changed()
        };
        if toggled {
            self.set(enabled_key, Preference::Toggle(enabled));
        }
        if group.name == "Rotation" {
            let k = key(section, group.name, "Rotation");
            let mut degrees = match self.get(&k) {
                Some(Preference::Number(n)) => (*n).clamp(-44, 44) as i8,
                _ => 0,
            };
            let before = degrees;
            hardware::sensor::rotation_body(ui, enabled, &mut degrees);
            if degrees != before {
                self.set(k, Preference::Number(i32::from(degrees)));
            }
        } else {
            let k = key(section, group.name, "Curve");
            let mut mode = match self.get(&k) {
                Some(Preference::Choice(name)) => MODES.iter().position(|m| *m == name.as_str()),
                _ => None,
            }
            .unwrap_or(0);
            let before = mode;
            let labels = MODES.map(tr);
            ui.add_enabled_ui(enabled, |ui| {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
                segments(ui, r, "dynamic-mode", &labels, &mut mode);
            });
            if mode != before {
                self.set(k, Preference::Choice(MODES[mode].into()));
            }
            hardware::sensor::preset_preview(ui, mode, enabled);
        }
    }

    fn mixer_mapping_fields(&mut self, ui: &mut Ui, section: &str, group: &Group) {
        let mut remaining = group.fields.clone();
        let pair = |ui: &mut Ui, form: &mut Form, fields: &[&'static Field]| {
            let mut field = |ui: &mut Ui, f: &'static Field| {
                let row = Group {
                    name: group.name,
                    hardware: group.hardware,
                    fields: vec![f],
                    model_fields: vec![],
                };
                form.fields(ui, section, &row, None, None);
            };
            if fields.len() == 2 && ui.available_width() >= 360. {
                ui.columns(2, |cols| {
                    for (col, &f) in cols.iter_mut().zip(fields) {
                        field(col, f);
                    }
                });
            } else {
                for &f in fields {
                    field(ui, f);
                }
            }
        };
        for channel in 1..=4 {
            let prefix = format!("Channel {channel} ");
            let fields: Vec<_> = group
                .fields
                .iter()
                .copied()
                .filter(|f| f.label.starts_with(prefix.as_str()))
                .collect();
            remaining.retain(|f| !f.label.starts_with(prefix.as_str()));
            if !fields.is_empty() {
                ui.push_id(channel, |ui| pair(ui, self, &fields));
                ui.add_space(6.);
            }
        }
        if !remaining.is_empty() {
            ui.separator();
            overline(ui, tr("Button Mapping"));
            for (i, fields) in remaining.chunks(2).enumerate() {
                ui.push_id(("buttons", i), |ui| pair(ui, self, fields));
            }
        }
    }

    fn completed(&self, keys: &[String]) -> Preferences {
        keys.iter()
            .filter_map(|key| self.draft.get(key).cloned().map(|v| (key.clone(), v)))
            .collect()
    }
}
impl App {
    pub(in crate::ui) fn software_snap_tap_available(p: &Product) -> bool {
        crate::game_keys::software_snap_tap(p) && local_keyboard_session()
    }
    fn brightness_zones_ready(&self, pid: u16) -> bool {
        self.live_brightness_controls(pid).is_some()
    }

    fn brightness_zone_controls(&mut self, ui: &mut Ui, p: &Product) {
        use crate::catalog::Control;
        let targets = self.live_brightness_controls(p.pid);
        // Ports are independently addressable even when only one is
        // occupied. Before discovery, show the disclosure without guessing
        // attached strips or sending a write to an unverified port.
        let ports = crate::catalog::strips::spec(p.pid).is_some_and(|(_, count, _)| count > 1);
        let known_multi = p
            .controls
            .iter()
            .filter(|c| matches!(c, Control::Brightness { zone, .. } if *zone != 0 && *zone != 15))
            .count()
            > 1;
        let waiting = targets.is_none() && known_multi;
        self.individual_brightness_controls(
            ui,
            p.pid,
            targets.as_deref().unwrap_or_default(),
            ports || waiting,
            targets.is_some(),
        );
    }

    // Move only this gesture's fields into the selected profile. An open
    // local settings form may also contain unrelated edits awaiting Save.
    fn save_completed_preferences(
        &mut self,
        p: &Product,
        form: &mut Form,
        keys: &[String],
    ) -> bool {
        let edits = form.completed(keys);
        if edits.is_empty() {
            return true;
        }
        let mut next = self.library.clone();
        let set = next.products.entry(p.model).or_default();
        lighting::merge_edits(p, set, &edits);
        if next != self.library && !self.update_library(next) {
            return false;
        }
        for key in edits.keys() {
            form.draft.remove(key);
        }
        form.saved.extend(edits);
        self.saved_locally(p.pid, false);
        self.lighting_preferences_changed(p, &form.saved, keys);
        self.headphone_adjustments(p, &form.saved);
        true
    }
    fn local_gesture(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        show: impl FnOnce(&mut Ui, &mut Form),
    ) {
        let before = form.draft.clone();
        show(ui, form);
        let selected = self.library.products.get(&p.model).map(|s| &s.selected);
        let id = ui.id().with(("local-fields", p.pid, selected));
        if let Some(start) = hardware::completed_edit(ui, id, before, form.draft.clone()) {
            let changed = form
                .draft
                .iter()
                .filter(|(k, v)| start.get(*k) != Some(*v))
                .map(|(k, _)| k.clone())
                .collect::<Vec<_>>();
            let keep = form.completed(&changed);
            if self.save_completed_preferences(p, form, &changed)
                && crate::catalog::scenes::candidate(p.pid)
            {
                self.product.saved_lighting.include(&keep);
            }
        }
    }
    fn catalog_switcher(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        use crate::catalog::Value;
        if !p.switching() {
            return;
        }
        // The shared UI uses the verified connection's exact list. Native
        // and ordinary polling remain separate engine paths.
        let reading = self
            .hardware
            .readings
            .iter()
            .find(|(c, _, _)| c.polling_control())
            .filter(|_| self.hardware.selected == Some(p.pid))
            .map(|(c, value, _)| (*c, value.as_ref().ok().copied()));
        let Some(c) = reading.map(|(c, _)| c).or_else(|| {
            p.controls
                .iter()
                .copied()
                .find(|c| c.switchable_polling(p.pid))
        }) else {
            return;
        };
        let limit = self.hardware.rate_limit(p.pid);
        let active = self.active_rate(p.pid);
        if active.is_none()
            && self.hardware.connected.contains(&p.pid)
            && !self.controller_cable_ready(p.pid)
        {
            return;
        }
        let preview = self.polling_preview(p.pid);
        if !c.switchable_polling(p.pid) && active.is_none() {
            return;
        }
        if c.rates_for(p.pid).iter().filter(|&&hz| hz <= limit).count() < 2 && active.is_none() {
            return;
        }
        let supported = |hz: u16| hz <= limit && c.rates_for(p.pid).contains(&hz);
        let saved_key = crate::catalog::polling::preference(p.pid);
        let legacy = key("Performance", "Polling Rate", "Full-Screen Polling Rate");
        let saved_rate = match form.get(&saved_key).or_else(|| form.get(&legacy)) {
            Some(Preference::Number(n)) => u16::try_from(*n).ok(),
            _ => None,
        };
        let rate = saved_rate.filter(|&hz| supported(hz));
        let initial = match reading {
            Some((_, Some(Value::Polling(hz))))
                if supported(hz)
                    && c.switchable_polling(p.pid)
                    && self.hardware.connected.contains(&p.pid) =>
            {
                Some(hz)
            }
            _ => None,
        };
        let start_rule = switcher_rule(p.pid, initial, rate, preview);
        let running = active.is_some() && !preview;
        let other_profile = running && active.is_some_and(|s| !self.editing_rate_owner(s));
        let ready = self.pending.is_none()
            && self.confirmation.is_none()
            && !self.polling_profile_pending(p.pid);
        let verified = initial.is_some();
        let editing = self.rate_queued(p.pid);
        let shown = active.filter(|_| !preview).map(|s| self.shown_rule(s));
        let mut requested = running;
        let selected = shown.map(|r| r.fullscreen).or(rate);
        let choice = smart_polling_fields(
            ui,
            SmartPollingFields {
                requested: &mut requested,
                switch_enabled: ready && !editing && (running || start_rule.is_some()),
                disclosure: FeatureDisclosure::polling(p),
                rates: c.rates_for(p.pid),
                limit,
                selected,
                rates_enabled: ready
                    && (preview || !self.hardware.connected.contains(&p.pid) || verified)
                    && !other_profile
                    && (!running || active.is_some_and(|s| s.rate.is_some())),
            },
            |ui| {
                if saved_rate.is_some()
                    && let Some(Preference::Toggle(on)) =
                        form.get(&crate::catalog::polling::imported_switch())
                {
                    caption(
                        ui,
                        trf!(
                            "In-game polling in Synapse · {0}",
                            if *on { tr("On") } else { tr("Off") }
                        ),
                    );
                }
                if let Some(hz) = saved_rate.filter(|&hz| !supported(hz)) {
                    caption(
                        ui,
                        trf!(
                            "Saved full-screen rate · {0} Hz. Unavailable on this connection.",
                            hz
                        ),
                    );
                }
                if other_profile {
                    caption(
                        ui,
                        tr(
                            "Smart Polling is active for a different profile. Stop it before editing rates here.",
                        ),
                    );
                }
            },
        );
        if let Some(hz) = choice {
            if let (Some(status), Some(rule)) = (active.filter(|_| !preview), shown) {
                if hz == rule.fullscreen {
                    return;
                }
                self.queue_active_rate(
                    c,
                    status,
                    crate::catalog::polling::Rule {
                        fullscreen: hz,
                        ..rule
                    },
                    false,
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(300));
            } else {
                // Inactive rules are profile preferences only, never HID writes.
                form.set(saved_key.clone(), Preference::Number(i32::from(hz)));
                self.save_completed_preferences(p, form, std::slice::from_ref(&saved_key));
            }
        }
        if let Some(status) = active.filter(|_| !preview) {
            if other_profile || status.idle() || status.rate.is_none() {
                caption(ui, hardware::rate_status(&status));
            }
            if ready && !editing && !requested {
                self.send(Job::StopRate(p.pid, status.slot));
            }
        } else if ready
            && !editing
            && requested
            && let Some(rule) = start_rule
        {
            // A single confirmation contains the software compatibility
            // disclosure when applicable (native rules need no such notice).
            self.review_rate(rule);
        } else if preview {
            caption(
                ui,
                tr("Local preview. Select the live device profile to start switching."),
            );
        }
    }
    fn local_pairs(&mut self, ui: &mut Ui, p: &Product, section: &str, form: &mut Form) {
        use crate::game_keys::{self, Pairs};
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            let field = game_keys::field(section);
            let enabled = key(section, "Snap Tap", "Enabled");
            let mut rule = Pairs::from_fields(form.get(&field), form.get(&enabled));
            let before = rule.clone();
            let editable = !rule.rows.is_empty();
            super::actuation::pairs::card_header_disclosed(
                ui,
                "Snap Tap",
                &mut rule.enabled,
                editable,
                crate::ui::style::FeatureDisclosure::software_with_origin(
                    game_keys::official_snap_tap(p),
                    true,
                ),
            );
            ui.add_space(3.);
            let gaming_field = game_keys::gaming_only_field();
            let mut gaming_only = matches!(form.get(&gaming_field), Some(Preference::Toggle(true)));
            if super::actuation::pairs::gaming_only_option(ui, &mut gaming_only) {
                form.set(gaming_field.clone(), Preference::Toggle(gaming_only));
                self.save_completed_preferences(p, form, &[gaming_field]);
            }
            // Choose both keys before enabling a previously approved link.
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                self.product.pairs.show(
                    ui,
                    &mut rule,
                    &game_keys::names(),
                    &["Last Input"],
                    4,
                    Some,
                );
            });
            if rule != before {
                form.set(field.clone(), Preference::KeyPairs(Pairs::from_rule(&rule)));
                form.set(enabled.clone(), Preference::Toggle(rule.enabled));
                self.save_completed_preferences(p, form, &[field, enabled]);
            }
            #[cfg(target_os = "linux")]
            if !local_keyboard_session() {
                caption(ui, tr("Local key playback requires a local X11 session"));
                return;
            }
            #[cfg(target_os="linux")]
            if crate::game_input::device_scoped() && !crate::games::wayland::available() {
                caption(ui,tr("Wayland needs a compatible focus provider. On GNOME or KDE, enable UnSynapsed Focus."));
                return;
            }
            if rule.enabled {
                caption(
                    ui,
                    if gaming_only {
                        tr("Requires local playback and active Gaming Mode.")
                    } else {
                        tr("Set up Local key playback for a game.")
                    },
                );
            }
        });
    }
    fn volume_controls(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        section: &str,
        g: &Group,
        form: &mut Form,
        volume_header: Option<CardHeaderSwitch>,
    ) -> Option<Group> {
        use crate::catalog::{
            Control, Value,
            dsp::{Field as Dsp, Setting as Processor},
            levels::{Change, Flow, binding, gain_db, gain_percent},
        };
        if p.bluetooth
            && matches!(
                (section, g.name),
                ("Sound", "Volume") | ("Mic", "Microphone")
            )
        {
            self.bluetooth_levels(ui);
        }
        if !self.system_levels_visible(p) {
            return None;
        }
        let automatic = self.hardware.readings.iter().any(|(control, r, _)| {
            *control == Control::Processor(Dsp::Automatic)
                && matches!(r, Ok(Value::Processor(Processor::Switch(true))))
        });
        let mut filtered = None;
        if section == "Mic"
            && g.fields
                .iter()
                .any(|f| f.label == crate::catalog::levels::rates::TITLE)
            && !crate::catalog::levels::rates::rates(p.pid).is_empty()
        {
            self.sample_rate(ui, p, form);
            filtered = Some(Group {
                name: g.name,
                hardware: g.hardware,
                model_fields: vec![],
                fields: g
                    .fields
                    .iter()
                    .copied()
                    .filter(|f| f.label != crate::catalog::levels::rates::TITLE)
                    .collect(),
            });
        }
        for flow in [Flow::Capture, Flow::Playback] {
            let Some(b) = binding(p, flow).filter(|b| {
                b.tab == section
                    && (b.group == g.name || group_name(b.group) == g.name)
                    && g.fields.iter().any(|f| f.label == b.level)
            }) else {
                continue;
            };
            let group = filtered.get_or_insert_with(|| Group {
                name: g.name,
                hardware: g.hardware,
                model_fields: vec![],
                fields: g.fields.clone(),
            });
            let volume = key(section, b.group, b.level);
            let enabled = key(section, b.group, b.enable_key.unwrap_or("Enabled"));
            let raw = key(section, b.group, "Input Level");
            let number = |k: &str| match form.get(k) {
                Some(Preference::Number(n @ 0..=100)) => Some(*n as u8),
                _ => None,
            };
            // Several fader positions share one displayed dB value. Restore
            // the exact fader when possible, including imported profiles.
            let level = if b.gain() {
                number(&volume)
                    .filter(|db| (4..=40).contains(db))
                    .map(|db| {
                        number(&raw)
                            .filter(|n| gain_db(*n) == db)
                            .unwrap_or_else(|| gain_percent(db))
                    })
            } else {
                number(&volume)
            };
            let on = match form.get(&enabled) {
                Some(Preference::Toggle(n)) => Some(*n),
                _ => None,
            };
            let ready = self.confirmation.is_none() && self.pending.is_none() && ui.is_enabled();
            let shown = ui
                .push_id(("mixer", flow), |ui| {
                    let header = volume_header.filter(|_| b.enable_key == Some("Enabled"));
                    self.hardware
                        .mixer
                        .show(ui, p.pid, b, ready, (level, on), (automatic, header))
                })
                .inner;
            self.channel_report_button(ui, p.pid, flow);
            group.fields.retain(|f| {
                !(f.label == b.level && shown.level
                    || Some(f.label.as_str()) == b.enable_key && shown.enabled)
            });
            if ready && let Some(r) = shown.request {
                if let Some(edit) = &r.edit {
                    let mut changed = Vec::new();
                    let (k, v) = match edit.change {
                        Change::Volume(n) if b.gain() => {
                            form.set(raw.clone(), Preference::Number(n.into()));
                            changed.push(raw);
                            (volume, Preference::Number(gain_db(n).into()))
                        }
                        Change::Volume(n) => (volume, Preference::Number(n.into())),
                        Change::Mute(m) => (enabled, Preference::Toggle(!m)),
                        // Monitor commands have their own explicit review
                        // and must never become endpoint profile settings.
                        #[cfg(windows)]
                        Change::Sidetone(_) => return filtered,
                    };
                    form.set(k.clone(), v);
                    changed.push(k);
                    if !self.save_completed_preferences(p, form, &changed) {
                        return filtered;
                    }
                }
                self.send(Job::SystemAudio(r));
            }
        }
        filtered
    }
    fn render_group(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        section: &str,
        g: &Group,
        form: &mut Form,
        live: bool,
    ) {
        let title = match (p.pid, g.name) {
            (_, "Wireless Power Saving")
                if panels::for_tab(p.model, section)
                    .iter()
                    .any(|panel| panel.title == "Power Saving") =>
            {
                "Power Saving"
            }
            (_, "Low Power Mode") if p.model == 0x62 => "Low Battery Effects",
            (_, "Screen Saver") if section == "OLED" => "Screen Timeout Options",
            _ => g.name,
        };
        if section == "Customize"
            && g.name == "Sensitivity Clutch"
            && Self::software_clutch_card_available(p)
        {
            ui.add_enabled_ui(!self.product.assigning(), |ui| {
                self.software_clutch_card(ui, p);
            });
            return;
        }
        if section == "Performance"
            && g.name == "On-the-fly Sensitivity"
            && Self::software_fly_card_available(p)
        {
            ui.add_enabled_ui(!self.product.assigning(), |ui| {
                self.software_fly_card(ui, p);
            });
            return;
        }
        if section == "Customize" && g.name == crate::catalog::system::indicators::TITLE {
            self.indicator_card(ui, p);
            return;
        }
        if g.name == layout::pairing_name(p) && layout::pairing_card(p, section) {
            heading(ui, tr(g.name));
            self.pairing_details(ui, p);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(40.), Sense::hover());
                self.artwork.symbol(ui, "pair", r.center(), 36.);
                if ui
                    .add_enabled(
                        !self.pair.busy() && self.pending.is_none(),
                        Label::new(
                            RichText::new(tr("Open Pairing Utility"))
                                .color(INK)
                                .underline(),
                        )
                        .sense(Sense::click()),
                    )
                    .clicked()
                {
                    self.pair.open_for_connected(&self.hardware, p.pid);
                }
            });
            return;
        }
        if g.name == screens::report::TITLE {
            self.report_card(ui);
            return;
        }
        if g.name == "Mic Input Source" {
            heading(ui, tr(g.name));
            ui.add_space(12.);
            self.speaker_microphone(ui, p.pid);
            return;
        }
        if let Some(field) = crate::catalog::game_audio::Field::for_title(g.name) {
            self.game_profile_card(ui, p, field);
            if field == crate::catalog::game_audio::Output {
                self.game_audio_controls(ui, p, form);
            }
            return;
        }
        if section == "Performance" && g.name == "Sensitivity Matcher" {
            self.shared_matcher_body(ui, Some(p.pid), layout::unofficial_matcher(p));
            return;
        }
        if g.name == "Snap Tap" && crate::game_keys::section(p) == Some(section) {
            self.local_pairs(ui, p, section, form);
            return;
        }
        if section == "Customize" && g.name.eq_ignore_ascii_case(crate::catalog::gaming::TITLE) {
            self.gaming_card(ui, p, g, form);
            return;
        }
        if section == "Lighting"
            && g.name == "Brightness"
            && g.hardware == Some("Brightness")
            && crate::catalog::strips::spec(p.pid).is_none()
            && !crate::catalog::quick_lighting::fixed_brightness_controls(p.pid).is_empty()
            && (!self.hardware.connected.contains(&p.pid)
                || self.catalog_preview(p.pid)
                || !self.shared_brightness_available(p.pid))
        {
            self.fixed_zone_brightness(ui, p);
            return;
        }
        if section == "Lighting"
            && lighting::local_brightness(g)
            && !crate::catalog::scenes::candidate(p.pid)
            && !power_sources::panel(p.pid, g.name)
            && !crate::studio::quick::separate_brightness(p.pid)
        {
            self.local_gesture(ui, p, form, lighting::local_brightness_fields);
            if live {
                caption(ui, tr("Edits save to this local profile only."));
            }
            return;
        }
        let has_zones = self.live_lighting_zones(p.pid)
            || p.controls.iter().any(|c| {
                matches!(
                    c,
                    crate::catalog::Control::Zone { .. } | crate::catalog::Control::Chroma(_)
                )
            });
        let special_brightness = crate::studio::quick::separate_brightness(p.pid);
        let inline_lighting_heading = section == "Lighting"
            && ((g.name == "Smart Dimming"
                && (g.hardware.is_some()
                    || (adaptive::panel(p.pid, g)
                        && g.fields
                            .iter()
                            .any(|f| f.label == "Enabled" && f.kind == "toggle"))))
                || (g.name == "Brightness"
                    && crate::catalog::scenes::candidate(p.pid)
                    && !power_sources::panel(p.pid, g.name)
                    && !special_brightness
                    && lighting::combined(p.pid, g, has_zones)));
        let field_header = local_header_field(g).filter(|_| {
            g.name != "Brightness" || (!power_sources::panel(p.pid, g.name) && !special_brightness)
        });
        // Spatial uses a shared calibration preference even on the Demo card,
        // which has no model-level Enabled field of its own.
        let spatial_header = headphones::spatial_master(p, section, g.name);
        let mut local_header = None;
        let mut native_header = None;
        if !inline_lighting_heading {
            let software = (section == crate::catalog::scenes::adaptive::display_tab(p.pid)
                && g.name == "Switch Off Lighting"
                && adaptive::panel(p.pid, g))
                || (section == "Sound" && g.hardware.is_none() && headphones::monitored(p, g.name))
                || speakers::handles(p, g.name)
                || (crate::game_input::typing::supported(p.pid)
                    && g.name == crate::game_input::typing::TITLE);
            let software_effects = section == "Lighting"
                && g.name == "Effects"
                && (if crate::studio::quick::handles(p.pid) {
                    self.port_software_selected(p, form)
                } else {
                    self.linked_frame_program(p, form).is_some()
                });
            if software_effects || software {
                if section == "Sound" && headphones::monitored(p, g.name) && field_header.is_some()
                {
                    local_header = Some(CardHeaderSwitch::reserve(ui, tr(title), None));
                    crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
                } else {
                    crate::ui::style::software_heading(ui, tr(title));
                }
            } else if spatial_header || field_header.is_some() {
                let alternate = (g.name == "Sensitivity"
                    && field_header == Some("Sensitivity Stages"))
                .then(|| tr("Sensitivity Stages"));
                local_header = Some(CardHeaderSwitch::reserve(ui, tr(title), alternate));
            } else if let Some(control) = g
                .hardware
                .and_then(|group| hardware::header_control(p, section, group))
                && (g.fields.iter().all(|f| {
                    f.kind != "toggle"
                        || (f.label != "Enabled" && !f.label.eq_ignore_ascii_case(g.name))
                }) || matches!(g.name, "Sensitivity" | "Smart Tracking"))
            {
                let alternate = match g.name {
                    "Sensitivity" => Some(tr("Sensitivity Stages")),
                    "Smart Tracking" => Some(tr("Asymmetric Cut-Off")),
                    "Focus" => Some(tr("Auto Focus")),
                    "Exposure" => Some(tr("Auto Exposure")),
                    _ => None,
                };
                native_header =
                    Some((control, CardHeaderSwitch::reserve(ui, tr(title), alternate)));
            } else if g.hardware == Some("Polling Rate") {
                let saved = self
                    .polling_header_saved(p.pid, section)
                    .map(|(slot, hz)| notice(format!("Slot {slot} saved rate {hz} Hz.")));
                let active = self.active_rate(p.pid).filter(|status| {
                    p.switching()
                        && !self.polling_preview(p.pid)
                        && !self.polling_profile_pending(p.pid)
                        && !self.hardware.pending_read(p.pid)
                        && self.hardware.connected.contains(&p.pid)
                        && self.editing_rate_owner(*status)
                        && !status.idle()
                        && status.rate.is_some()
                });
                if let Some(status) = active
                    && let Some(hz) = status.rate
                {
                    let label = trf!("{0} Hz now", hz);
                    crate::ui::style::heading_with_live_status(
                        ui,
                        tr(title),
                        saved.as_deref(),
                        &label,
                        &hardware::rate_status(&status),
                    );
                } else if let Some(saved) = saved {
                    crate::ui::style::heading_with_status(ui, tr(title), &saved);
                } else {
                    heading(ui, tr(title));
                }
            } else if section == "Power"
                && matches!(g.name, "Dim Lighting" | "Wireless Power Saving")
                && g.hardware.is_some()
                && self.hardware.selected == Some(p.pid)
                && self.hardware.readings.iter().any(|(c, result, next)| {
                    c.tab_for(p.pid) == section
                        && hardware::control_group(*c) == g.name
                        && matches!(result, Ok(crate::catalog::Value::Toggle(_)))
                        && matches!(next, Some(crate::catalog::Value::Toggle(_)))
                })
            {
                hardware::idle_power_heading(ui, tr(title));
            } else {
                heading(ui, tr(title));
            }
        }
        // The compact Power card puts the switch in its header. Keep the
        // timer's trigger visible even before a read or with the switch off.
        if section == "Power"
            && g.name == "Wireless Power Saving"
            && let Some(source) = hardware::seat_sleep_source(p.pid)
        {
            caption(ui, tr(source));
        }
        if p.pid == 0xf36 && section == "Lighting" && g.name == "Effects" {
            caption(
                ui,
                tr("Bluetooth only changes the cushion’s brightness. Effects are saved locally."),
            );
        }
        if section == "OLED" && g.name == "OLED Language" && crate::catalog::oled::supported(p.pid)
        {
            self.oled_controls(ui, p.pid, true);
            return;
        }
        if instructions::handles(p.model, section, g.name) {
            self.device_instructions(ui, p, g.name);
            return;
        }
        if g.name == "In-Call Audio Mix" {
            self.mix_shortcut(ui, p.model);
        }
        if section == "Sound" && g.hardware.is_none() && headphones::monitored(p, g.name) {
            self.playback_effect(ui, p, form, g, local_header);
            return;
        }
        if ((section == "Demo" || g.name == crate::catalog::levels::surround::spatial::CALIBRATION)
            || (section == "Enhancement" && headphones::enhancement(g.name)))
            && crate::catalog::levels::surround::spatial::supported(p.pid)
        {
            self.headphone_card(ui, p, form, g, local_header);
            return;
        }
        if matches!(section, "Demo" | "Surround")
            && crate::catalog::levels::surround::supported(p.pid)
        {
            self.surround_card(ui, p, form, g, field_header.zip(local_header));
            return;
        }
        if g.name == "ARGB Port" && argb_port_editor(p) {
            self.port_card(ui, p, form);
            return;
        }
        #[cfg(not(target_os = "macos"))]
        if section == "Customize"
            && g.name == "ARGB Port"
            && p.pid == crate::catalog::board_ports::PID
        {
            self.board_port_card(ui, p, form);
            return;
        }
        if crate::game_input::typing::supported(p.pid) && g.name == crate::game_input::typing::TITLE
        {
            use crate::game_input::typing;
            let field = typing::field();
            let old = typing::enabled(form.get(&field));
            let mut on = old;
            ui.horizontal_wrapped(|ui| {
                for value in [false, true] {
                    radio_value(ui, &mut on, value, tr(typing::mode(value)));
                }
            });
            if old != on {
                form.set(field.clone(), Preference::Choice(typing::mode(on).into()));
                self.save_completed_preferences(p, form, &[field]);
            }
            caption(
                ui,
                tr(
                    "Typing Mode pauses local assignments and keeps your custom profile. Onboard assignments stay in place.",
                ),
            );
            caption(
                ui,
                tr(
                    "During live switch playback, press Fn + Ctrl + Esc in the linked game to switch modes.",
                ),
            );
            return;
        }
        if screens::handles(p.pid, g.name) {
            self.display_card(ui, p, g.name);
            return;
        }
        if p.model == crate::product::boss::MODEL && g.name == crate::product::boss::TITLE {
            self.boss_card(ui, p, form);
            return;
        }
        if speakers::handles(p, g.name) {
            self.speaker_card(ui, p, form);
            return;
        }
        if let Some(panel) = panels::for_tab(p.model, section)
            .iter()
            .find(|panel| panel.title == g.name && panel.equalizer.is_some())
        {
            self.equalizer_card(ui, p, form, section, panel);
            return;
        }
        if g.name == "Fan Control" && !crate::catalog::vent::ports(p.pid).is_empty() {
            self.fan_card(ui, p, form);
            return;
        }
        if section == "Performance" && performance::panel(p.pid, g.name) {
            self.cooling_card(ui, p, g, form);
            return;
        }
        if section == "Lighting" && power_sources::panel(p.pid, g.name) {
            self.power_source_card(ui, p, g, form);
            return;
        }
        if (section == "Lighting"
            || section == crate::catalog::scenes::adaptive::display_tab(p.pid))
            && adaptive::panel(p.pid, g)
        {
            self.light_rule_card(ui, p, g, form);
            return;
        }
        if section == "Lighting" && adaptive::unavailable(p.pid, g) {
            caption(ui, adaptive::unavailable_note());
            if let Some(note) = adaptive::other_controller(p.pid) {
                caption(ui, note);
            }
            return;
        }
        if section == "Lighting"
            && g.name == "Effects"
            && crate::catalog::quick_lighting::monochrome(p.pid)
        {
            self.edit_fixed_leds(ui, p, form);
            return;
        }
        if section == "Lighting" && crate::studio::quick::handles(p.pid) {
            if g.name == "Effects" {
                self.edit_port_effects(ui, p, form);
                if let Some(group) = g.hardware {
                    ui.collapsing(tr("Individual hardware effects"), |ui| {
                        self.product_controls(ui, p.pid, Some((section, group)))
                    });
                }
                return;
            }
            if g.name == "Brightness" && crate::studio::quick::separate_brightness(p.pid) {
                self.product_controls(ui, p.pid, Some((section, g.name)));
                return;
            }
        }
        if matrix_editor(p.pid, section, g.name)
            || (section == "Lighting"
                && crate::catalog::scenes::candidate(p.pid)
                && lighting::combined(p.pid, g, has_zones))
        {
            if g.name == "Effects" {
                lighting::setup(ui, p.pid);
                if lighting::effect_view(ui, crate::catalog::scenes::candidate(p.pid)) {
                    caption(
                        ui,
                        tr("Create custom lighting effects in UnSynapsed Studio."),
                    );
                    self.device_scene_controls(ui, crate::studio::Output::Product(p.model), p.pid);
                    if primary(ui, tr("Open Studio"), true) {
                        self.open_studio(crate::studio::Output::Product(p.model));
                    }
                    return;
                } else if let Some(keyboard) = form.keyboard_effect {
                    caption(
                        ui,
                        tr("Quick effects change only the keyboard. The lid logo stays unchanged."),
                    );
                    if crate::catalog::system::static_frame::supported(p.pid) {
                        caption(
                            ui,
                            tr(
                                "Static sets the entire keyboard until sleep or reconnect. The keyboard cannot report this color back.",
                            ),
                        );
                    }
                    self.keyboard_effect_control(ui, p.pid, keyboard);
                } else {
                    if crate::catalog::scenes::candidate(p.pid) {
                        caption(ui, tr("Apply a quick effect to the linked zones."));
                    }
                    self.edit_quick_lighting(ui, p, g, form);
                }
            } else {
                self.edit_quick_lighting(ui, p, g, form);
            }
            if g.name == "Brightness" {
                if p.controls.contains(&crate::catalog::Control::Ports) {
                    ui.push_id("adjust-all-ports", |ui| {
                        self.edit_port_brightness_link(ui, p, g, form);
                    });
                }
                self.brightness_zone_controls(ui, p);
            }
            return;
        }
        if section == "Customize" && g.name == "Function Key Primary" && g.hardware.is_none() {
            let current = self.function_row(p, None);
            #[cfg(any(windows, target_os = "linux"))]
            if crate::product::function_row::software_media(p) {
                let labels = hardware::FUNCTION_ROW_OPTIONS;
                let k = key(section, g.name, g.name);
                let choice = hardware::function_row_choice(ui, current.multimedia);
                let external = p.family == "Keyboard";
                if external {
                    caption(
                        ui,
                        tr(
                            "Use Fn + Esc on the keyboard to switch rows if supported. Match the editor to the active row.",
                        ),
                    );
                    if current.multimedia {
                        caption(
                            ui,
                            tr(
                                "Only enable shortcuts if the keyboard sends F1–F10. They apply to all keyboards while UnSynapsed runs and can open apps. Fn, F11 and F12 stay unchanged.",
                            ),
                        );
                    }
                } else {
                    caption(
                        ui,
                        tr(
                            "Multimedia Keys registers F1–F11 without modifiers on all keyboards while UnSynapsed runs. Existing shortcuts take priority. Fn and F12 keep their normal behavior.",
                        ),
                    );
                }
                if let Some(choice) = choice {
                    form.set(k.clone(), Preference::Choice(labels[choice].into()));
                    if self.save_completed_preferences(p, form, &[k])
                        && !self.product.preview
                        && (!external || choice == 0)
                        && (choice == 0 || self.media_connection(p.pid).is_some())
                        && let Some(s) = self.library.products.get(&p.model)
                    {
                        self.approve_media(p.pid, s.selected.clone(), choice == 1);
                    }
                } else if current.multimedia
                    && !self.product.preview
                    && let Some(s) = self.library.products.get(&p.model)
                {
                    let approved = self.media_approved(p.pid, &s.selected);
                    if !approved && self.media_connection(p.pid).is_none() {
                        caption(
                            ui,
                            if external {
                                tr("Connect and wake the keyboard first.")
                            } else {
                                tr(
                                    "Could not identify the built-in controller. Refresh the device list.",
                                )
                            },
                        );
                        return;
                    }
                    let label = if approved {
                        tr("Pause multimedia shortcuts")
                    } else {
                        tr("Enable multimedia shortcuts")
                    };
                    if command(ui, label).clicked() {
                        self.approve_media(p.pid, s.selected.clone(), !approved);
                    }
                    match self.media_unavailable(p.pid) {
                        None if approved => caption(ui, tr("Multimedia shortcut unavailable.")),
                        Some(unavailable) if !unavailable.is_empty() => caption(
                            ui,
                            trf!("Unavailable shortcuts · {0}", unavailable.join(", ")),
                        ),
                        _ => {}
                    }
                }
                return;
            }
            self.local_gesture(ui, p, form, |ui, form| {
                let labels = hardware::FUNCTION_ROW_OPTIONS;
                let k = key(section, g.name, g.name);
                let multimedia = match form.get(&k) {
                    Some(Preference::Choice(name)) => name == labels[1],
                    _ => current.multimedia,
                };
                if let Some(choice) = hardware::function_row_choice(ui, multimedia) {
                    form.set(k, Preference::Choice(labels[choice].into()))
                }
            });
            caption(
                ui,
                if p.model == 0x0277 {
                    tr(
                        "Use Fn + Esc on the keyboard to switch rows if supported. Match the editor to the active row.",
                    )
                } else {
                    tr("This changes the editor layout only. Both layers keep their assignments.")
                },
            );
            return;
        }
        if section == "Lighting"
            && g.name == "Effects"
            && (g.fields.iter().any(|f| f.label == "Quick Effect")
                || p.controls
                    .iter()
                    .any(|c| matches!(c, crate::catalog::Control::Effect { .. })))
        {
            lighting::effect_view(ui, false);
        }
        if let Some(group) = g.hardware {
            if group == "Polling Rate"
                && (self.polling_profile_pending(p.pid) || self.hardware.pending_read(p.pid))
            {
                loading_row(ui, tr("Loading polling settings…"));
                return;
            }
            self.controller_meter(ui, p, group);
            self.product_controls_with_header(ui, p.pid, Some((section, group)), native_header);
            if section == "Thumbsticks" && group == "Sensitivity Clutch" {
                self.controller_clutch_menu(ui, p);
            }
            if section == "Camera" && group == "Pan & Tilt" {
                self.camera_view_shortcuts(ui, p.pid);
            }
            if group == "Home Screen Display" && crate::catalog::oled::supported(p.pid) {
                self.oled_controls(ui, p.pid, false);
            }
            if group == "Polling Rate" {
                self.catalog_switcher(ui, p, form);
            }
            let values = form.model_values(section, g);
            if !values.is_empty() && !hardware::card_model_values(ui, values.clone()) {
                ui.menu_button(tr("Saved model preferences"), |ui| {
                    caption(
                        ui,
                        tr("Shared across connections. Connection-specific settings take precedence."),
                    );
                    for value in values {
                        ui.label(value);
                    }
                });
            }
        }
        let volume_header = local_header.filter(|_| field_header == Some("Enabled"));
        let filtered = self.volume_controls(ui, p, section, g, form, volume_header);
        let g = filtered.as_ref().unwrap_or(g);
        if section == "Mic" && voice::has_preview(p) {
            if g.name == "Microphone"
                && self.hardware.selected == Some(p.pid)
                && self.hardware.connected.contains(&p.pid)
                && !self.catalog_preview(p.pid)
            {
                self.mic_preview(ui, p, form);
            }
            if g.name == crate::catalog::valkyrie::SIDE
                && crate::catalog::levels::surround::voice::local_sidetone(p.pid)
            {
                self.local_sidetone(ui, p, form);
                return;
            }
            if voice::enhancements(g) {
                self.local_gesture(ui, p, form, |ui, form| {
                    voice::settings(ui, form, g, field_header.zip(local_header))
                });
                return;
            }
        }
        if section == "Performance" && g.name == "Sensitivity" && g.hardware.is_none() {
            ui.label(tr("The number of dots-per-inch (DPI) of mouse movement."));
        }
        if !g.fields.is_empty() {
            if g.hardware.is_some() {
                ui.separator();
            }
            if section == "Customize"
                && crate::catalog::onboard::analog::fields(p.pid).any(|(title, _)| title == g.name)
            {
                caption(
                    ui,
                    tr(
                        "Edits save to this profile. Choose Onboard profiles to review and store them in a slot.",
                    ),
                );
            } else if section == "Customize"
                && g.name == "Thumbstick Input Mode"
                && p.pid == crate::catalog::onboard::joystick::PID
            {
                caption(
                    ui,
                    tr(
                        "This profile preference selects the initial digital layout. Use Local playback to read and change the device mode.",
                    ),
                );
            } else if g.name == crate::ui::mixer::console::MAPPING {
                caption(
                    ui,
                    tr(
                        "Select Follow physical faders and buttons on the Mixer tab, then start mixing to use these controls.",
                    ),
                );
            } else if live {
                caption(ui, tr("Edits save to this local profile only."));
            }
            self.local_gesture(ui, p, form, |ui, form| {
                if section == "Customize" && g.name == crate::ui::mixer::console::MAPPING {
                    form.mixer_mapping_fields(ui, section, g);
                } else if section == "Advanced"
                    && g.hardware.is_none()
                    && matches!(g.name, "Rotation" | "Dynamic Sensitivity")
                    && field_header == Some("Enabled")
                {
                    form.sensor_fields(ui, section, g, local_header);
                } else {
                    form.fields(ui, section, g, field_header.zip(local_header), Some(p.pid));
                }
            });
        }
    }
}

impl App {
    // Transient menus can apply on the next frame. Scope them and their
    // drafts to this connection, profile and slot, even when values match.
    pub(in crate::ui) fn card_scope(&self, p: &Product) -> Id {
        Id::new((
            p.pid,
            self.hardware.arrival(p.pid),
            self.library
                .products
                .get(&p.model)
                .map_or("Default", |s| s.selected.as_str()),
            self.active_catalog_slot(p.pid),
            self.switching
                .identities
                .get(&p.pid)
                .and_then(|s| s.identity),
            self.catalog_preview(p.pid),
        ))
    }

    fn live_lighting_zones(&self, pid: u16) -> bool {
        self.hardware.selected == Some(pid)
            && self
                .hardware
                .readings
                .iter()
                .any(|(c, _, _)| matches!(c, crate::catalog::Control::Zone { .. }))
    }

    pub(super) fn settings_page_width(&self, p: &Product, section: &str, available: f32) -> f32 {
        layout::page_width(p, section, &groups(self, p, section), available)
    }

    pub(super) fn setting_cards(&mut self, ui: &mut Ui, p: &Product, section: &str, mapping: bool) {
        // Keep the entire live ARGB page hidden until the existing inspect
        // request has delivered a port snapshot. Refreshes retain valid data.
        if argb_port_editor(p)
            && matches!(section, "Customize" | "Lighting")
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid)
            && self.hardware.pending_read(p.pid)
            && !(self.hardware.selected == Some(p.pid)
                && self
                    .hardware
                    .readings
                    .iter()
                    .any(|(control, value, draft)| {
                        matches!((control, value, draft),
                        (crate::catalog::Control::Ports,
                         Ok(crate::catalog::Value::Ports(live)),
                         Some(crate::catalog::Value::Ports(edit)))
                        if live.limits(p.pid).is_ok() && live.physical == edit.physical)
                    }))
        {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.spinner();
                    caption(ui, tr("Looking for ports…"));
                });
            });
            return;
        }
        if p.bluetooth && crate::catalog::strips::spec(p.model).is_some() && section != "Lighting" {
            hardware::connection_guide(ui, p);
            return;
        }
        if p.pid == crate::catalog::levels::surround::broadcast::console::PID
            && matches!(section, "Mic" | "Effects")
        {
            self.console_processing(ui, section);
            return;
        }
        if section.eq_ignore_ascii_case("Mixer")
            && p.pid == crate::catalog::levels::surround::broadcast::console::PID
        {
            self.audio_console(ui);
            return;
        }
        if section.eq_ignore_ascii_case(crate::catalog::levels::surround::broadcast::TAB)
            && crate::catalog::levels::surround::broadcast::supported(p.pid)
        {
            self.stream_mixer(ui, p.pid);
            return;
        }
        #[cfg(windows)]
        if section == "Lighting"
            && (self.windows_settings_only(p.pid)
                || !self.hardware.lighting_paused(p.pid)
                    && self.hardware.owners.contains_key(&p.pid))
        {
            let lighting_groups = groups(self, p, section);
            if self.aligned_lighting_owner(ui, p, &lighting_groups) {
                return;
            }
        }
        if section == "Lighting" && self.hardware.lighting_paused(p.pid) {
            self.lighting_paused(ui);
            return;
        }
        if section == crate::catalog::Control::Dynamic.tab_for(p.pid)
            && p.controls.contains(&crate::catalog::Control::Dynamic)
        {
            self.offer_tutorial(guides::Topic::Dynamic, ui);
        }
        if section == "OLED" && matches!(p.pid, 0x567 | 0x572) {
            let width = self.settings_page_width(p, section, ui.available_width());
            let mut opened = false;
            ui.add_space(16.);
            centered_card_grid(ui, width, |ui| opened = self.hub_link(ui));
            if opened {
                return;
            }
        }
        self.controller_tuning_test(ui, p, section);
        if section == "Customize" {
            self.v3_controller_modes(ui, p, true);
            self.controller_pulse_card(ui, p);
        }
        if section == "Lighting" && p.pid == crate::catalog::gamepad::lighting::PID {
            self.controller_led_card(ui);
        }
        if crate::catalog::camera::known(p.pid) {
            #[cfg(any(windows, target_os = "linux"))]
            if self.preview_camera(ui, p.pid) {
                return;
            }
            self.camera_companion(ui, p.pid);
            if self.camera_defaults(ui, p, section) {
                return;
            }
        }
        let mut groups = groups(self, p, section);
        // On some receivers charge is the whole Power page. A partial read
        // can omit that row, and we normally move it into the page header.
        if section == "Power" && groups.is_empty() && p.battery_control().is_some() {
            ui.add_space(20.);
            centered_card_grid(ui, (ui.available_width() - 32.).clamp(1., 520.), |ui| {
                card(ui, |ui| {
                    heading(ui, tr("Battery level"));
                    if self.stopped || !self.hardware.connected.contains(&p.pid) {
                        caption(ui, tr("Connect the device to read the charge level."));
                    } else if let Some(power) = self.hardware.catalog_charge(p.pid) {
                        ui.horizontal_wrapped(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(70., 30.), Sense::hover());
                            Self::draw_charge(ui, r.right_center() - vec2(8., 0.), Some(power));
                            if let Some(status) = power.1.label() {
                                caption(ui, tr(status));
                            }
                        });
                    } else {
                        caption(ui, tr("Battery temporarily unavailable"));
                    }
                });
            });
            return;
        }
        let has_zones = self.live_lighting_zones(p.pid)
            || p.controls.iter().any(|c| {
                matches!(
                    c,
                    crate::catalog::Control::Zone { .. } | crate::catalog::Control::Chroma(_)
                )
            });
        let studio_in_card = section == "Lighting"
            && crate::catalog::scenes::candidate(p.pid)
            && !crate::studio::quick::handles(p.pid)
            && !crate::catalog::quick_lighting::monochrome(p.pid)
            && groups.iter().any(|g| {
                g.name == "Effects"
                    && !power_sources::panel(p.pid, g.name)
                    && (matrix_editor(p.pid, section, g.name)
                        || lighting::combined(p.pid, g, has_zones))
            });
        let studio_action =
            section == "Lighting" && crate::catalog::scenes::candidate(p.pid) && !studio_in_card;
        let still_action = section == "Lighting"
            && crate::catalog::quick_lighting::matrix::still::supported(p.pid)
            && self.hardware.allows_lighting(p.pid);
        let headset_action = section == "Lighting" && self.headset_unit(p.pid).is_some();
        let quick_lighting = (crate::catalog::scenes::candidate(p.pid)
            || crate::catalog::quick_lighting::matrix::supported(p.pid))
            && section == "Lighting"
            && !crate::studio::quick::separate_brightness(p.pid);
        let live = groups
            .iter()
            .any(|g| g.hardware.is_some() || screens::handles(p.pid, g.name))
            || (mapping
                && p.layout()
                    .buttons
                    .iter()
                    .any(|b| b.editable(p) && buttons::physical(p, &b.input, &b.view).is_some()));
        let selected = self.library.products.get(&p.model);
        let name = selected
            .map_or("Default", |v| v.selected.as_str())
            .to_owned();
        let id = (p.model, name.clone());
        let saved = selected
            .and_then(|v| v.preferences.get(&name))
            .cloned()
            .unwrap_or_default();
        let mut form = Form {
            saved,
            draft: self.product.local.0.remove(&id).unwrap_or_default(),
            ..Default::default()
        };
        let has_local = groups.iter().any(|g| !g.fields.is_empty())
            || (p.switching() && groups.iter().any(|g| g.hardware == Some("Polling Rate")));
        let width = ui.available_width();
        let full = layout::page_width(p, section, &groups, width);
        let left = ((width - full) / 2.).max(0.);
        ui.add_space(20.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(left);
            ui.vertical(|ui| {
                ui.set_width(full);
                ui.spacing_mut().item_spacing.x = 10.;
                if matches!(p.pid, 0x0d06 | 0x0d09) && section == "Home" {
                    card(ui, |ui| {
                        heading(ui, tr("Loupedeck Profiles"));
                        caption(ui, tr("Loupedeck switches profiles by app. Stream Mixer presets are separate."));
                        #[cfg(windows)]
                        self.controller_profiles(ui, p);
                        #[cfg(not(windows))]
                        caption(ui, tr("The optional Loupedeck connection requires Windows."));
                    });
                }
                let tutorial = p.controls.contains(&crate::catalog::Control::Dynamic)
                    && section == crate::catalog::Control::Dynamic.tab_for(p.pid);
                let preview = self.catalog_preview(p.pid);
                // A single failed row (for example EQ or haptic gain) is
                // still worth retrying when the rest of the panel worked.
                let mut unread = None;
                if live && self.hardware.selected == Some(p.pid) {
                    unread = self.hardware.readings.iter().find_map(|(control, value, _)| {
                        (value.is_err() && control.tab_for(p.pid) == section
                            && groups.iter().any(|g| g.hardware == Some(hardware::control_group(*control))))
                            .then_some(*control)
                    });
                }
                let needs_read = live && (self.hardware.selected != Some(p.pid)
                    || self.hardware.readings.is_empty() || unread.is_some());
                let review = section == "Mic" && !crate::catalog::levels::rates::rates(p.pid).is_empty();
                if !preview && self.hardware.selected == Some(p.pid) && self.hardware.connected.contains(&p.pid) {
                    if !self.product.preview && let Some(links) = self.hardware.display_links.as_ref().filter(|links| links.pid == p.pid) {
                        display::connections(ui, links);
                    }
                    self.app_audio_card(ui, p, section, &form);
                    if section=="Mic" {
                        self.mic_check_card(ui,p);
                    }
                    if p.pid == crate::catalog::hanbo::PID && section == "Performance" && !self.product.preview {
                        card(ui, |ui| {
                            self.system_temperatures(ui, p.pid);
                        });
                    }
                }
                let lighting_profile = if quick_lighting {
                    self.prepare_quick_lighting(p.pid, &mut form)
                } else { None };
                let compact_keyboard = super::oled_keyboard(p) && section == "Customize";
                if !compact_keyboard && matches!(section, "Customize" | "Actuation")
                    && (section == "Customize"
                        || crate::game_keys::section(p) == Some(section)
                        || crate::game_keys::response::supported(p.pid))
                {
                    self.key_session_card(ui, p);
                }
                if section == "Customize" && p.pid == crate::catalog::onboard::pod::PID {
                    self.offer_tutorial(guides::Topic::Pod, ui);
                    self.pod_modes(ui);
                }
                self.audio_default(ui, p, section);
                // Both ARGB controllers use the shared responsive port layout.
                // Do not nest it in the generic 600-point single-group card.
                if section == "Customize" && argb_port_editor(p)
                    && groups.iter().any(|g| g.name == "ARGB Port")
                {
                    ui.push_id((self.card_scope(p), section, "ARGB Port"), |ui| {
                        self.port_card(ui, p, &mut form);
                    });
                    groups.retain(|g| g.name != "ARGB Port");
                }
                if p.pid == crate::catalog::vent::PAD && section == "Performance"
                    && groups.iter().any(|g| g.name == "Fan Control") {
                    ui.push_id((self.card_scope(p), section, "Fan Control"), |ui| {
                        card(ui, |ui| self.fan_card(ui, p, &mut form));
                    });
                    groups.retain(|g| g.name != "Fan Control");
                }
                if section == "Customize" && p.pid == crate::pairing::HYPERPOLLING
                    && groups.iter().any(|g| g.hardware == Some("LED Indicator"))
                {
                    ui.vertical_centered(|ui| {
                        let (bounds, _) = ui.allocate_exact_size(
                            vec2(ui.available_width().min(150.), 116.),
                            Sense::hover(),
                        );
                        if !self.photos.draw(ui, p.model, bounds.shrink(4.)) {
                            self.artwork.symbol(ui, "usb", bounds.center(), 52.);
                        }
                    });
                    ui.add_space(4.);
                }
                if !groups.is_empty() {
                    if live && !preview && self.hardware.selected == Some(p.pid)
                        && self.hardware.reading != Some(p.pid)
                    {
                        let changed = self.failed_report_control(p.pid)
                            .filter(|c| c.tab_for(p.pid) == section);
                        if let Some(control) = changed.or(unread)
                            && let Some(card) = groups.iter()
                                .find(|g| g.hardware == Some(hardware::control_group(control)))
                        {
                            let problem = if changed.is_some() {
                                self.failed_edit_label(p.pid, control)
                            } else {
                                let label = if p.family == "Laptop" {
                                    p.diagnostic_label(control).unwrap_or_else(|| control.label())
                                } else {
                                    control.label()
                                };
                                trf!("Could not read {0}", tr(label))
                            };
                            form.report = Some((card.name, problem));
                        }
                    }
                    self.render_columns(ui, p, section, &groups, &mut form, live);
                }
                if studio_in_card
                    && form.keyboard_effect.is_none()
                    && let Some(group) = groups.iter().find(|g| g.name == "Effects").and_then(|g| g.hardware)
                {
                    ui.push_id((self.card_scope(p), "individual-effects"), |ui| {
                        expandable_card(ui, tr("Individual hardware effects"), "lighting-zones", |ui| {
                            self.product_controls(ui, p.pid, Some((section, group)));
                        });
                    });
                }
                self.render_property_cards(ui, p, section, &groups, &mut form, live);
                if !compact_keyboard && mapping && !self.playback.contains_key(&p.pid) {
                    self.special_inputs(ui, p);
                }
                let retry_in_footer = needs_read && form.report.is_none();
                let live_notice = live && (preview || retry_in_footer || tutorial
                    || self.hardware.reading == Some(p.pid)
                    || p.bluetooth && !self.hardware.connected.contains(&p.pid) && !p.controls.is_empty());
                let local_notice = !live && has_local && !self.has_system_levels(p,section)
                    && (section != "Customize" || crate::catalog::onboard::analog::fields(p.pid).next().is_none());
                // Keep both actions mounted for the entire press/release.
                // A failed automatic save can leave this as the only retry.
                let draft_actions = !form.draft.is_empty();
                let general_controls = live_notice || live && review
                    || local_notice || draft_actions;
                let lighting_controls = quick_lighting && self.quick_lighting_controls_visible(p.pid, &form, lighting_profile);
                let effects_here = section == "Lighting" || (section == "Customize"
                    && groups.iter().any(|g| g.name == "Effects" && g.fields.iter().any(|f| f.label == "Quick Effect")));
                let ambient=if effects_here && !crate::studio::quick::handles(p.pid){
                    self.ambient_entry(crate::studio::Output::Product(p.model),p.pid)
                } else {None};
                let shortcuts = instructions::has_shortcut_links(p, section);
                // Only actual controls need a titled panel. Keep notices,
                // errors and profile safety text visible in a compact footer.
                let online = self.hardware.connected.contains(&p.pid);
                let has_device_actions = live && (
                    (p.bluetooth && !online && !p.controls.is_empty())
                    || (retry_in_footer && online && self.hardware.reading != Some(p.pid))
                    || tutorial
                );
                let has_actions = compact_keyboard || draft_actions || has_device_actions
                    || studio_action || still_action || headset_action || ambient.is_some() || lighting_controls || shortcuts;
                if has_actions || general_controls || !self.hardware.message.is_empty() {
                    let mut controls = |ui: &mut Ui| {
                        if has_actions {
                            heading(ui, tr("Device controls"));
                        }
                        let report_action = form.report.is_none() && self.hardware.reading != Some(p.pid)
                            && (needs_read || !self.hardware.message.is_empty());
                        if general_controls || report_action {
                            ui.horizontal_wrapped(|ui| {
                                if general_controls {
                                    if live {
                                        let online = self.hardware.connected.contains(&p.pid);
                                        if p.bluetooth && !online && !p.controls.is_empty() {
                                            self.bluetooth_scan_button(ui);
                                        }
                                        if retry_in_footer
                                            && online
                                            && self.hardware.reading != Some(p.pid)
                                            && primary(ui, tr("Read controls"), self.pending.is_none())
                                        {
                                            self.send(Job::Inspect(p.pid));
                                        }
                                        if tutorial && command(ui, tr("Dynamic sensitivity tutorial")).clicked() {
                                            self.open_tutorial(guides::Topic::Dynamic);
                                        }
                                        if preview {
                                            caption(
                                                ui,
                                                tr("Preview · Changes stay in the local profile. Select its onboard slot to edit the device."),
                                            );
                                        } else if self.hardware.reading == Some(p.pid) {
                                            ui.spinner();
                                        } else if self.hardware.readings.is_empty() {
                                            caption(
                                                ui,
                                                if online {
                                                    tr("Read the device to check its current settings.")
                                                } else {
                                                    tr("Offline · Changes stay in this profile until you reconnect and review them.")
                                                },
                                            );
                                        } else {
                                            if section == "Mic" && !crate::catalog::levels::rates::rates(p.pid).is_empty() {
                                                caption(ui, tr("Changing the sampling rate requires confirmation."));
                                            }
                                        }
                                    }
                                    if has_local || draft_actions {
                                        if draft_actions {
                                            let fields = form.draft.keys().cloned().collect::<Vec<_>>();
                                            caption(ui, trf!("Unsaved settings in this profile · {0}", fields.len()));
                                            if command(ui, tr("Save local edits")).clicked() {
                                                let keep = form.draft.clone();
                                                if self.save_completed_preferences(p, &mut form, &fields)
                                                    && crate::catalog::scenes::candidate(p.pid)
                                                {
                                                    self.product.saved_lighting.include(&keep);
                                                }
                                            }
                                            if command(ui, tr("Discard edits")).clicked() {
                                                form.draft.clear();
                                            }
                                        }
                                        if local_notice
                                        {
                                            caption(ui, tr("Edits save to this local profile only."));
                                        }
                                    }
                                }
                                if report_action {
                                    self.device_report_button(ui, Some(p.pid));
                                }
                            });
                            if has_actions {
                                ui.add_space(6.);
                            }
                        }
                        if !self.hardware.message.is_empty() {
                            ui.label(notice(&self.hardware.message));
                            if has_actions {
                                ui.add_space(6.);
                            }
                        }
                        if studio_action {
                            let target = crate::studio::Output::Product(p.model);
                            self.device_scene_controls(ui, target, p.pid);
                        }
                        if studio_action || ambient.is_some() {
                            ui.horizontal_wrapped(|ui| {
                                if studio_action && command(ui, tr("Open Studio")).clicked() {
                                    self.open_studio(crate::studio::Output::Product(p.model));
                                }
                                if let Some(entry)=ambient && entry.clicked(ui){
                                    self.follow_ambient_entry(entry);
                                }
                            });
                        }
                        if lighting_controls {
                            self.quick_lighting_apply(ui, p.pid, &mut form, lighting_profile);
                        }
                        if still_action {
                            self.still_lighting(ui, p.pid);
                        }
                        if headset_action {
                            self.headset_controls(ui,p.pid);
                        }
                        if shortcuts { self.shortcut_links(ui, p, section); }
                        if compact_keyboard {
                            ui.separator();
                            self.key_session_card(ui, p);
                            if mapping { self.special_inputs(ui, p); }
                        }
                    };
                    if has_actions {
                        card(ui, controls);
                    } else {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.;
                            controls(ui);
                        });
                    }
                }

            });
        });
        if !form.draft.is_empty() {
            self.product.local.0.insert(id, form.draft);
        }
        self.shortcuts_window(ui.ctx(), p);
    }
}

// Keep the read-only preview consistent with the live device cards.
pub(in crate::ui) const EXPERIMENTAL_NATIVE_DIMMING: &str = "Native firmware dimming observed over Mouse Dock Pro. USB configuration verified; physical dimming not observed over USB.";
pub(in crate::ui) const POINTER_DIMMING: &str =
    "Local fallback uses pointer movement while UnSynapsed is running.";
pub(in crate::ui) const AUTO_GAMING_MODE: &str = "Prevent accidental shortcuts. Automatic mode activates for linked games or fullscreen applications; fullscreen detection can include non-game apps.";

// Welcome is a read-only inventory. Use the same predicates as the cards,
// including the actual radio route and any active software dimming rule.
pub(in crate::ui) fn experimental(
    app: &App,
    p: &Product,
) -> Vec<(&'static str, crate::ui::style::FeatureDisclosure)> {
    use crate::catalog::{gaming, scenes, smart_dimming};
    use crate::ui::style::FeatureDisclosure as Badge;
    let mut rows = Vec::new();
    let pid = p.pid;
    if p.dedicated() || !app.local_endpoints().any(|id| id == pid) {
        return rows;
    }
    if p.software_switching() {
        rows.push(("Smart Polling Rate Switcher", Badge::polling(p)));
    }
    if App::software_fly_card_available(p) {
        rows.push(("On-the-fly Sensitivity", Badge::fly()));
    }
    if App::software_clutch_card_available(p) {
        rows.push(("Sensitivity Clutch", Badge::UNOFFICIAL_SOFTWARE_BETA));
    }
    if crate::catalog::local_stages(pid) {
        rows.push(("Sensitivity Stages", Badge::stages(pid)));
    }
    if layout::unofficial_matcher(p) {
        rows.push(("Sensitivity Matcher", Badge::UNOFFICIAL_SOFTWARE_BETA));
    }
    if App::software_snap_tap_available(p) {
        rows.push((
            "Snap Tap",
            Badge::software_with_origin(crate::game_keys::official_snap_tap(p), true),
        ));
    }
    if gaming::software(p) && local_keyboard_session() {
        let official = crate::panels::for_tab(p.model, "Customize")
            .iter()
            .any(|panel| panel.title == gaming::TITLE);
        rows.push((gaming::TITLE, Badge::software_with_origin(official, true)));
    }
    if cfg!(windows)
        && gaming::hybrid::test_connection(pid)
        && !app.catalog_preview(pid)
        && app
            .hardware
            .arrival(pid)
            .is_some_and(|unit| unit.pid == pid && !unit.bluetooth)
    {
        rows.push(("Advanced Shortcut Control", Badge::hybrid_gaming()));
    }
    if app.hardware.allows_lighting(pid) {
        if crate::catalog::quick_lighting::matrix::still::supported(pid) {
            rows.push(("Still picture from Studio", Badge::UNOFFICIAL_NATIVE_BETA));
        }
        if app.headset_unit(pid).is_some() {
            rows.push((
                crate::ui::studio::HEADSET_TITLE,
                Badge::UNOFFICIAL_SOFTWARE_BETA,
            ));
        }
        for g in groups(app, p, scenes::adaptive::display_tab(pid)) {
            if g.name == "Smart Dimming" {
                if adaptive::panel(pid, &g) {
                    rows.push((g.name, Badge::software_dimming(p.model)));
                } else if smart_dimming::unofficial_native(pid)
                    && smart_dimming::available(pid, app.hardware.radios.get(&pid).copied())
                {
                    rows.push((g.name, Badge::UNOFFICIAL_NATIVE_BETA));
                }
            } else if adaptive::panel(pid, &g) {
                let temporary =
                    scenes::adaptive::playback_only(pid) || scenes::adaptive::headset_effect(pid);
                if temporary {
                    rows.push((
                        "When display is turned off",
                        Badge::software_with_origin(true, true),
                    ));
                }
                if adaptive::hidden_idle(pid)
                    || scenes::adaptive::idle_fallback(pid)
                    || (temporary && scenes::adaptive::idle_range(pid).is_some())
                {
                    rows.push((
                        "Dim lighting when idle",
                        Badge::software_with_origin(!adaptive::hidden_idle(pid), true),
                    ));
                }
                if let Some(label) = app.power_event_label(pid) {
                    rows.push((label, Badge::software_with_origin(true, true)));
                }
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enhancement_levels_follow_their_switch_without_losing_fields() {
        let panel = panels::for_tab(1398, "Mic")
            .iter()
            .find(|panel| panel.title == "Mic Enhancement")
            .unwrap();
        let group = Group {
            name: "Mic Enhancement",
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        };
        let ordered = ordered_fields(&group);
        assert_eq!(ordered.len(), group.fields.len());
        assert_eq!(
            ordered.iter().map(|f| f.label.as_str()).collect::<Vec<_>>(),
            [
                "Volume Normalization",
                "Volume Normalization Level",
                "Vocal Clarity",
                "Vocal Clarity Level",
                "Mic Noise Cancellation",
                "Mic Noise Cancellation Level",
                "Voice Gate",
                "Voice Gate Level",
            ]
        );
    }

    #[test]
    fn shared_enhancement_fields_keep_native_and_local_pairs_separate() {
        for (model, section, title, switch, strength) in [
            (
                1398,
                "Mic",
                "Mic Enhancement",
                "Voice Gate",
                "Voice Gate Level",
            ),
            (
                1383,
                "Enhancement",
                "Audio Enhancement",
                "Bass Boost",
                "Bass Boost Level",
            ),
            (1306, "Enhancement", "Bass Boost", "Enabled", "Bass Boost"),
        ] {
            let panel = panels::for_tab(model, section)
                .iter()
                .find(|p| p.title == title)
                .unwrap();
            let mut group = Group {
                name: title,
                hardware: None,
                fields: panel.fields.iter().collect(),
                model_fields: vec![],
            };
            let toggle = *group.fields.iter().find(|f| f.label == switch).unwrap();
            let level = effect_level_for(section, &group, toggle).unwrap();
            assert_eq!(level.label, strength);
            let switch_key = key(section, title, switch);
            let level_key = key(section, title, strength);
            let saved = Preferences::from([
                (switch_key.clone(), Preference::Toggle(true)),
                (level_key.clone(), Preference::Number(level.max)),
            ]);
            let mut form = Form {
                saved: saved.clone(),
                ..Default::default()
            };
            let ctx = Context::default();
            style::configure(&ctx);
            {
                let mut draw = |events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 960.))),
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_width(520.);
                            form.fields(ui, section, &group, None, None);
                        },
                    )
                };
                draw(vec![]);
                click_label(&mut draw, tr(switch));
            }
            assert_eq!(form.saved, saved);
            assert_eq!(
                form.draft,
                Preferences::from([(switch_key, Preference::Toggle(false))])
            );
            assert_eq!(form.get(&level_key), Some(&Preference::Number(level.max)));
            group.hardware = Some(title);
            assert!(effect_level_for(section, &group, toggle).is_none());
            group.hardware = None;
            group.fields.retain(|f| f.label != strength);
            assert!(effect_level_for(section, &group, toggle).is_none());
        }
    }

    #[test]
    fn shared_power_preference_fields_keep_model_ranges_and_saved_keys() {
        let ctx = Context::default();
        style::configure(&ctx);
        for (model, title, label) in [
            (98, "Low Battery Effects", "Battery Threshold"),
            (89, "Wireless Power Saving", "Timeout"),
            (1352, "Power Saving", "Timeout"),
        ] {
            let panel = panels::for_tab(model, "Power")
                .iter()
                .find(|p| p.title == title)
                .unwrap();
            let group = Group {
                name: title,
                hardware: None,
                fields: panel.fields.iter().collect(),
                model_fields: vec![],
            };
            let field = *group.fields.iter().find(|f| f.label == label).unwrap();
            assert!(power_preference_field("Power", &group, field));
            assert!(!power_preference_field("Lighting", &group, field));
            let saved_value = if field.kind == "choice" {
                Preference::Choice(field.options.last().unwrap().clone())
            } else {
                Preference::Number(field.max)
            };
            let saved = Preferences::from([(key("Power", title, label), saved_value)]);
            let mut form = Form {
                saved: saved.clone(),
                ..Default::default()
            };
            for width in [240., 520.] {
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    form.fields(ui, "Power", &group, None, None);
                });
                assert_eq!(form.saved, saved);
                assert!(form.draft.is_empty());
            }
        }
    }

    #[test]
    fn legacy_sensitivity_profiles_use_the_same_header_without_native_duplicates() {
        let p = &PRODUCTS[&0x62];
        assert!(matches!(
            hardware::header_control(p, "Performance", "Sensitivity"),
            Some(crate::catalog::Control::Stages { .. })
        ));
        let panel = panels::for_tab(p.model, "Performance")
            .iter()
            .find(|panel| panel.title == "Sensitivity")
            .unwrap();
        let mut group = Group {
            name: "Sensitivity",
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        };
        assert_eq!(local_header_field(&group), Some("Sensitivity Stages"));
        group.hardware = Some("Sensitivity");
        assert_eq!(local_header_field(&group), None);
        group.hardware = None;
        group.fields.retain(|f| f.kind != "toggle");
        assert_eq!(local_header_field(&group), None);
    }

    #[test]
    fn microphone_master_stays_in_header_with_voice_gate() {
        let panel = panels::for_tab(1306, "Mic")
            .iter()
            .find(|panel| {
                panel.title == "Microphone" && panel.fields.iter().any(|f| f.label == "Voice Gate")
            })
            .expect("microphone + voice gate fixture");
        let mut group = Group {
            name: "Microphone",
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        };
        assert_eq!(local_header_field(&group), Some("Enabled"));
        group.fields.retain(|f| f.label != "Enabled");
        assert_eq!(local_header_field(&group), None);
        assert!(group.fields.iter().any(|f| f.label == "Voice Gate"));
    }

    #[test]
    fn local_brightness_master_keeps_global_brightness_as_a_separate_field() {
        let panel = panels::for_tab(778, "Lighting")
            .iter()
            .find(|panel| panel.title == "Brightness")
            .expect("local brightness fixture with linked ports");
        let mut group = Group {
            name: "Brightness",
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        };
        assert_eq!(local_header_field(&group), Some("Enabled"));
        assert!(group.fields.iter().any(|f| f.label == "Global Brightness"));
        group.fields.retain(|f| f.label != "Enabled");
        assert_eq!(local_header_field(&group), None);
        group.fields = panel.fields.iter().collect();
        group.hardware = Some("Brightness");
        assert_eq!(local_header_field(&group), None);
    }

    #[test]
    fn local_sensor_cards_show_graphs_without_changing_saved_preferences() {
        let ctx = Context::default();
        for name in ["Rotation", "Dynamic Sensitivity"] {
            let panel = panels::for_tab(0xe2, "Advanced")
                .iter()
                .find(|panel| panel.title == name)
                .unwrap();
            let group = Group {
                name,
                hardware: None,
                fields: panel.fields.iter().collect(),
                model_fields: vec![],
            };
            let mut form = Form::default();
            form.saved
                .insert(key("Advanced", name, "Enabled"), Preference::Toggle(false));
            if name == "Rotation" {
                form.saved
                    .insert(key("Advanced", name, "Rotation"), Preference::Number(-13));
            } else {
                form.saved.insert(
                    key("Advanced", name, "Curve"),
                    Preference::Choice("Natural".into()),
                );
            }
            let saved = form.saved.clone();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                form.sensor_fields(ui, "Advanced", &group, None);
            });
            assert!(shows(
                &frame,
                if name == "Rotation" { "-13°" } else { "1.00" }
            ));
            assert_eq!(form.saved, saved);
            assert!(form.draft.is_empty());
        }
    }

    #[test]
    fn mixer_mapping_fields_keep_every_original_profile_key() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        let pid = crate::catalog::levels::surround::broadcast::console::PID;
        let p = &PRODUCTS[&pid];
        let mapping = groups(&app, p, "Customize");
        let g = mapping
            .iter()
            .find(|group| group.name == crate::ui::mixer::console::MAPPING)
            .unwrap();
        assert_eq!(g.fields.len(), 10);
        let mut form = Form::default();
        for f in &g.fields {
            form.saved.insert(
                key("Customize", g.name, &f.label),
                Preference::Choice(crate::ui::mixer::console::default_action(&f.label).into()),
            );
        }
        let saved = form.saved.clone();
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 800.))),
                ..Default::default()
            },
            |ui| form.mixer_mapping_fields(ui, "Customize", g),
        );
        for field in &g.fields {
            assert!(shows(&frame, tr(&field.label)));
        }
        assert_eq!(form.saved, saved);
        assert!(form.draft.is_empty());
    }

    #[test]
    fn mixer_lighting_local_master_does_not_replace_native_brightness() {
        let app = App::workspace(&Context::default());
        let pid = crate::catalog::levels::surround::broadcast::console::PID;
        let p = &PRODUCTS[&pid];
        let lighting = groups(&app, p, "Lighting");
        for name in ["Fader Base", "Bleep Button"] {
            let group = lighting.iter().find(|group| group.name == name).unwrap();
            assert_eq!(group.hardware, Some(name));
            assert_eq!(local_header_field(group), Some("Enabled"));
            assert!(group.fields.iter().any(|field| field.label == "Enabled"));
        }
    }

    #[test]
    fn volume_card_uses_header_switch_and_keeps_slider() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (p, group) = PRODUCTS
            .values()
            .find_map(|p| {
                groups(&app, p, "Sound")
                    .into_iter()
                    .find(|g| {
                        g.name == "Volume"
                            && g.hardware.is_none()
                            && g.fields
                                .iter()
                                .any(|f| f.label == "Enabled" && f.kind == "toggle")
                            && g.fields
                                .iter()
                                .any(|f| f.label == "Volume" && f.kind == "range")
                    })
                    .map(|g| (p, g))
            })
            .expect("shared Volume card");
        let mut form = Form::default();
        let enabled = key("Sound", "Volume", "Enabled");
        form.saved.insert(enabled.clone(), Preference::Toggle(true));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            app.render_group(ui, p, "Sound", &group, &mut form, false);
        });
        assert!(shows(&frame, &crate::i18n::uppercase(tr("Volume"))));
        assert!(!shows(&frame, tr("Enabled")));
        assert!(shows(&frame, "100%"));
        assert_eq!(form.get(&enabled), Some(&Preference::Toggle(true)));
        assert!(form.draft.is_empty());
        assert!(app.pending.is_none());
    }

    #[test]
    fn every_keyboard_has_one_snap_tap_path_and_local_pairs_compile_without_a_layout()
    -> anyhow::Result<()> {
        use crate::catalog::onboard::actuation::{self, priority::Feature};
        use crate::game_keys::{self, assignments};
        use crate::product::Profiles;
        let app = App::workspace(&Context::default());
        let mut checked = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| game_keys::software_keyboard(p))
        {
            checked += 1;
            let tabs = p.tabs();
            let native = Feature::Tap.available(p.pid);
            let tab = game_keys::section(p);
            let hardware = native
                && ((actuation::supported(p.pid) && tabs.contains(&"Actuation"))
                    || (actuation::priority_on_customize(p.pid) && tabs.contains(&"Customize")));
            let count = tabs
                .iter()
                .flat_map(|tab| groups(&app, p, tab))
                .filter(|group| group.name == game_keys::PANEL)
                .count();
            let generic = assignments::linkable(p, false);
            assert_eq!(usize::from(hardware) + count, 1, "{:04X}", p.pid);
            assert_eq!(hardware, native, "{:04X}", p.pid);
            if native {
                assert!(tab.is_none());
                continue;
            }
            let tab = tab.expect("keyboard editor");
            let mut set = Profiles::default();
            let name = set.selected.clone();
            let prefs = set.preferences.entry(name.clone()).or_default();
            prefs.insert(
                key(tab, game_keys::PANEL, "Enabled"),
                Preference::Toggle(true),
            );
            assert!(
                assignments::linkable_profile(p, false, &set, &name),
                "{:04X}",
                p.pid
            );
            assert!(!assignments::linkable_profile(p, true, &set, &name));
            let config = crate::game_input::Config::linked(p, &set, &[], Default::default())?;
            assert_eq!(config.pairs, [[4, 7]], "{:04X}", p.pid);
            assert!(config.travel.is_none() && config.legacy_macros().is_none());
            assert!(config.assigned().is_empty());
            assert!(config.includes(p.pid));
            if !generic {
                set.preferences.clear();
                assert!(!assignments::linkable_profile(p, false, &set, &name));
            }
        }
        assert!(checked > 0);
        Ok(())
    }
    #[test]
    fn software_clutch_card_stays_in_customize_online_and_offline() {
        let mut app = App::workspace(&Context::default());
        for pid in [0x67, 0x91] {
            let p = &PRODUCTS[&pid];
            for online in [false, true] {
                if online {
                    app.hardware.connected.push(pid);
                } else {
                    app.hardware.connected.retain(|&connected| connected != pid);
                }
                assert_eq!(
                    groups(&app, p, "Customize")
                        .iter()
                        .filter(|g| g.name == "Sensitivity Clutch")
                        .count(),
                    1,
                );
                assert!(
                    !groups(&app, p, "Performance")
                        .iter()
                        .any(|g| g.name == "Sensitivity Clutch")
                );
            }
        }
        for pid in [0x62, 0x2b3] {
            assert!(
                !groups(&app, &PRODUCTS[&pid], "Customize")
                    .iter()
                    .any(|g| g.name == "Sensitivity Clutch")
            );
        }
        assert!(app.pending.is_none());
    }

    #[test]
    fn software_fly_card_is_performance_only() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x67];
        for online in [false, true] {
            if online {
                app.hardware.connected.push(p.pid);
            }
            assert_eq!(
                groups(&app, p, "Performance")
                    .iter()
                    .filter(|g| g.name == "On-the-fly Sensitivity")
                    .count(),
                1,
            );
            assert!(
                !groups(&app, p, "Customize")
                    .iter()
                    .any(|g| g.name == "On-the-fly Sensitivity")
            );
        }
        assert!(app.pending.is_none());
    }

    #[test]
    fn imported_in_game_switch_is_an_inert_hint_even_with_distinct_rates() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0xcc];
        for on in [false, true] {
            let mut form = Form::default();
            form.saved.insert(
                crate::catalog::polling::preference(p.pid),
                Preference::Number(500),
            );
            form.saved.insert(
                crate::catalog::polling::imported_switch(),
                Preference::Toggle(on),
            );
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.catalog_switcher(ui, p, &mut form);
            });
            let text = trf!(
                "In-game polling in Synapse · {0}",
                if on { tr("On") } else { tr("Off") }
            );
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==text))
            );
            assert!(app.active_rate(p.pid).is_none());
            assert!(app.pending.is_none() && app.confirmation.is_none() && form.draft.is_empty());
        }
    }

    #[test]
    fn smart_polling_header_stays_compact_in_tall_viewport() {
        let ctx = Context::default();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 1400.))),
            ..Default::default()
        };
        crate::ui::offscreen_frame(&ctx, input, |ui| {
            ui.set_width(520.);
            for p in PRODUCTS.values().filter(|p| p.switching()).take(8) {
                let start = ui.cursor().top();
                let mut requested = true;
                polling_switch_header(ui, &mut requested, true, FeatureDisclosure::polling(p));
                assert!(ui.cursor().top() - start < 90.);
            }
        });
    }

    #[test]
    fn smart_polling_uses_the_existing_card_on_new_connections() {
        let mut app = App::workspace(&Context::default());
        for p in PRODUCTS
            .values()
            .filter(|p| p.switching() && !p.dedicated())
        {
            let pid = p.pid;
            let tab = p
                .polling_tab()
                .unwrap_or_else(|| panic!("No polling control for {pid:04x}"));
            let check = |app: &App| {
                assert_eq!(
                    groups(app, p, tab)
                        .iter()
                        .filter(|g| g.hardware == Some("Polling Rate"))
                        .count(),
                    1,
                    "{pid:04x}: {tab}"
                );
            };
            check(&app);
            if let Some(&other) = p.controls.iter().find(|c| !c.polling_control()) {
                app.hardware.selected = Some(pid);
                app.hardware.readings = vec![(other, Err("unavailable".into()), None)];
                check(&app);
                app.hardware.readings.clear();
                app.hardware.selected = None;
            }
        }
        // Controller connections use the same card, but keep their own
        // advertised rate lists (including lists without a 500 Hz option).
        let gamepads: &[(u16, &[u16])] = &[
            (0xa45, &[250, 1000]),
            (0xa4c, &[250, 1000]),
            (0x1013, &[250, 1000]),
            (0x1025, &[250, 500, 1000, 2000]),
            (0x1027, &[250, 500]),
            (0x1030, &[250, 500, 1000, 2000]),
            (0x1032, &[250, 500]),
        ];
        for &(pid, rates) in gamepads {
            let p = &PRODUCTS[&pid];
            assert!(p.software_switching(), "{pid:04x}");
            assert!(!p.native_switching(), "{pid:04x}");
            let c = p
                .controls
                .iter()
                .find(|c| c.switchable_polling(pid))
                .unwrap();
            assert_eq!(c.rates_for(pid), rates, "{pid:04x}");
            let cards = groups(&app, p, p.polling_tab().unwrap());
            assert_eq!(
                cards
                    .iter()
                    .filter(|g| g.hardware == Some("Polling Rate"))
                    .count(),
                1,
                "{pid:04x}"
            );
        }
        assert!(app.pending.is_none());
        assert!(app.confirmation.is_none());
    }

    #[test]
    fn controller_receivers_keep_battery_without_unavailable_local_cards() {
        let app = App::workspace(&Context::default());
        for pid in [0xa59, 0xa78, 0xa79, 0x1027, 0x1032] {
            let p = &PRODUCTS[&pid];
            let power = groups(&app, p, "Power");
            assert_eq!(power.len(), 1, "{pid:04X}");
            assert_eq!(power[0].hardware, Some("Battery"));
            let custom = groups(&app, p, "Customize");
            assert!(!custom.iter().any(|g| g.name == "Controller Modes"));
            assert!(custom.iter().any(|g| g.hardware == Some("Polling Rate")));
            assert!(
                groups(&app, &PRODUCTS[&p.model], "Power")
                    .iter()
                    .any(|g| g.hardware == Some("Wireless Power Saving"))
            );
        }
    }

    #[test]
    fn smart_polling_toggle_requires_distinct_rates_and_a_live_profile() {
        let pid = 0xcd;
        for (desktop, fullscreen, preview) in [
            (None, Some(4000), false),
            (Some(1000), None, false),
            (Some(1000), Some(1000), false),
            (Some(1000), Some(4000), true),
        ] {
            assert!(switcher_rule(pid, desktop, fullscreen, preview).is_none());
        }
        let rule = switcher_rule(pid, Some(1000), Some(4000), false).unwrap();
        assert_eq!((rule.pid, rule.desktop, rule.fullscreen), (pid, 1000, 4000));
    }

    #[test]
    fn pairing_uses_supported_radios_and_reference_layouts() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        for pid in [0xcc, 0xcd, 0xd6, 0xd7, 0xb00a, 0xb00b] {
            let p = &PRODUCTS[&pid];
            let cards = groups(&app, p, "Customize");
            assert_eq!(
                cards.iter().filter(|g| g.name == layout::PAIRING).count(),
                1
            );
            assert!(cards.iter().any(|g| g.hardware == Some("Scroll Wheel")));
        }
        for pid in [
            0x9c, 0xb4, 0xb8, 0x2d5, 0x2d7, 0x2f5, 0x2f4, 0x277, 0x27b, 0x9a, 0x2cd, 0x2da,
        ] {
            let p = &PRODUCTS[&pid];
            let cards = groups(&app, p, "Customize");
            assert_eq!(
                cards
                    .iter()
                    .filter(|g| g.name == layout::pairing_name(p))
                    .count(),
                1,
                "{pid:04X}"
            );
            assert!(layout::matches_extra(p, "multi-device pairing"));
            assert!(!layout::pairing_card(p, "Power"));
        }
        for pid in [0xce, 0xd8, 0xb00c, 0x2d6, 203, 0x278, 0x2ce, 0x2f6] {
            assert!(
                !groups(&app, &PRODUCTS[&pid], "Customize")
                    .iter()
                    .any(|g| g.name == layout::pairing_name(&PRODUCTS[&pid]))
            );
        }
        assert!(app.pending.is_none());
    }

    #[test]
    fn a_fresh_charge_in_the_header_cannot_hide_a_failed_receiver_restore() {
        use crate::catalog::{Control, Value, sound};
        use crate::worker::Inventory;
        let mut app = App::workspace(&Context::default());
        let pid = 0x53a;
        let p = &PRODUCTS[&pid];
        let scan = || Inventory {
            usb: vec![pid],
            battery: [(pid, (80, crate::catalog::Charge::Known(true)))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        app.hardware.refresh(Ok(scan()), true);
        app.hardware.select(pid);
        let c = Control::Battery(0);
        app.hardware
            .received(pid, Ok(vec![(c, Err(sound::RESTORE_FAILED.to_owned()))]));
        app.hardware.refresh(Ok(scan()), false);
        let card = |app: &App| {
            groups(app, p, "Power")
                .iter()
                .any(|g| g.hardware == Some("Battery"))
        };
        assert_eq!(
            app.hardware.catalog_charge(pid),
            Some((80, crate::catalog::Charge::Known(true)))
        );
        assert!(card(&app));
        app.hardware.received(
            pid,
            Ok(vec![(
                c,
                Ok(Value::Battery(80, crate::catalog::Charge::Known(true))),
            )]),
        );
        assert!(!card(&app));
    }

    #[test]
    fn a_battery_only_power_tab_stays_useful_after_partial_reads_and_header_updates() {
        use crate::catalog::{Charge, Value};
        let ctx = Context::default();
        for pid in [0xc9, 0xd2, 0xa59, 0xa78, 0xa79, 0x1027, 0x1032] {
            let p = &PRODUCTS[&pid];
            let mut app = App::workspace(&ctx);
            app.hardware.connected.push(pid);
            app.hardware.select(pid);
            app.stopped = false;
            let (&other, other_value) = p
                .controls
                .iter()
                .find_map(|c| {
                    (c.tab_for(pid) != "Power")
                        .then(|| crate::catalog::saved::starting_value(pid, *c).map(|v| (c, v)))?
                })
                .unwrap();
            for available in [false, true] {
                let mut reads = vec![(other, Ok(other_value))];
                if available {
                    reads.push((
                        *p.battery_control().unwrap(),
                        Ok(Value::Battery(73, Charge::Known(true))),
                    ));
                }
                app.hardware.received(pid, Ok(reads));
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    app.setting_cards(ui, p, "Power", false);
                });
                let expected = if available {
                    "73%"
                } else {
                    tr("Battery temporarily unavailable")
                };
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t)
                    if t.galley.text().contains(expected))),
                    "{pid:04X} {expected}"
                );
                assert!(app.pending.is_none());
                assert!(app.confirmation.is_none());
            }
        }
    }

    #[test]
    fn a_header_charge_can_only_replace_the_read_only_battery_card() {
        use crate::catalog::Value;
        let mut app = App::workspace(&Context::default());
        let mut checked = 0;
        for p in PRODUCTS.values() {
            let Some(&battery) = p
                .controls
                .iter()
                .find(|c| c.is_battery() && c.tab_for(p.pid) == "Power")
            else {
                continue;
            };
            app.hardware.connected.push(p.pid);
            let identify = |g: &Group| (g.name, g.hardware, g.fields.len(), g.model_fields.len());
            let before = groups(&app, p, "Power");
            assert!(before.iter().any(|g| g.hardware == Some("Battery")));
            app.hardware.received(
                p.pid,
                Ok(vec![(
                    battery,
                    Ok(Value::Battery(77, crate::catalog::Charge::Known(true))),
                )]),
            );
            let after = groups(&app, p, "Power");
            let expected: Vec<_> = before
                .iter()
                .map(identify)
                .filter(|&key| key != ("Battery", Some("Battery"), 0, 0))
                .collect();
            assert_eq!(
                after.iter().map(identify).collect::<Vec<_>>(),
                expected,
                "{:04x}",
                p.pid
            );
            checked += 1;
        }
        assert!(checked > 0);
    }

    #[test]
    fn card_actions_expire_on_profile_slot_or_connection_change() {
        use crate::catalog::units::Unit;
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x2d5];
        app.hardware
            .arrivals
            .insert(p.pid, Unit::new(p.pid, b"test", 1));
        let before = app.card_scope(p);
        app.hardware
            .arrivals
            .insert(p.pid, Unit::new(p.pid, b"test", 2));
        let reconnected = app.card_scope(p);
        assert_ne!(before, reconnected);
        app.library.products.entry(p.model).or_default().selected = "Default".into();
        assert_eq!(app.card_scope(p), reconnected);
        app.library.products.entry(p.model).or_default().selected = "Other".into();
        let profile = app.card_scope(p);
        assert_ne!(profile, reconnected);
        app.switching.observed.insert(p.pid, 1);
        let first = app.card_scope(p);
        app.switching.observed.insert(p.pid, 2);
        assert_ne!(first, app.card_scope(p));
        assert_ne!(first, profile);
    }

    fn shows(frame: &FullOutput, text: &str) -> bool {
        frame
            .shapes
            .iter()
            .any(|paint| matches!(&paint.shape, Shape::Text(t) if t.galley.text().contains(text)))
    }
    pub(super) fn click_label(draw: &mut impl FnMut(Vec<Event>) -> FullOutput, label: &str) {
        let at = |frame: &FullOutput| {
            frame.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
        };
        let pos = at(&draw(vec![])).unwrap_or_else(|| panic!("Missing {label}"));
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // Pressed labels can move by one pixel with the button face.
        assert!(
            at(&draw(vec![Event::PointerMoved(pos), button(true)]))
                .is_some_and(|next| next.distance(pos) <= 2.)
        );
        draw(vec![button(false)]);
    }

    #[test]
    fn hyperboost_reviews_the_verified_pad_and_setting_only_after_an_explicit_click() {
        use crate::catalog::{
            Control, Value,
            system::{
                banks::{Source, Supply},
                cooling::{Setting, session::Policy},
            },
            units::Unit,
            vent::PAD,
        };
        use std::time::Instant;
        const PID: u16 = 0x02b7;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&PID];
        app.hardware.selected = Some(PID);
        app.hardware.connected = vec![PID, PAD];
        app.hardware
            .arrivals
            .insert(PID, Unit::new(PID, b"blade", 1));
        app.hardware.inventory_current = true;
        let pad = Unit::new(PAD, b"pad", 2);
        let cards = groups(&app, p, "Performance");
        let group = cards
            .iter()
            .find(|g| g.name == "Performance Modes")
            .unwrap();
        let reading = |max_fan: Option<bool>| -> Setting {
            serde_json::from_value(serde_json::json!({
                "pid": PID, "battery": false, "adapter": [17,17], "code": 0, "max_fan": max_fan,
                "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
                "limits": {"min":33,"default":43,"max":54}, "levels": null
            })).unwrap()
        };
        let mut form = Form::default();
        let mut draw = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.data_mut(|d| {
                        d.insert_temp(
                            Id::new("current system supply"),
                            (
                                Instant::now(),
                                Supply {
                                    source: Some(Source::Plugged),
                                    percent: None,
                                },
                            ),
                        )
                    });
                    ui.set_width(360.);
                    app.cooling_card(ui, p, group, &mut form);
                },
            )
        };
        let start = tr("Start HyperBoost…");
        let ready = reading(Some(false));
        app.hardware.readings = vec![(
            Control::PerformanceMode,
            Ok(Value::PerformanceMode(ready)),
            None,
        )];
        let prompt = "Connect one Razer Laptop Cooling Pad";
        let unverified = draw(&mut app, vec![]);
        assert!(shows(&unverified, tr(Source::Plugged.label())));
        if !cfg!(any(windows, target_os = "linux")) {
            // Hosts without a GPU probe should never offer a session,
            // even when both USB devices have been identified.
            assert!(!shows(&unverified, start) && !shows(&unverified, prompt));
            app.hardware.arrivals.insert(PAD, pad);
            let paired = draw(&mut app, vec![]);
            assert!(shows(&paired, tr(Source::Plugged.label())));
            assert!(!shows(&paired, start) && !shows(&paired, prompt));
            assert!(app.confirmation.is_none() && app.pending.is_none());
            return;
        }
        assert!(shows(&unverified, prompt));
        assert!(shows(&unverified, tr("HyperBoost checks")));
        click_label(&mut |events| draw(&mut app, events), start);
        assert!(app.confirmation.is_none());
        app.hardware.arrivals.insert(PAD, pad);
        app.hardware.readings[0].1 = Ok(Value::PerformanceMode(reading(None)));
        let blocked = draw(&mut app, vec![]);
        assert!(shows(&blocked, "Could not read Max fan status"));
        assert!(!shows(&blocked, "Stop other fan rules first"));
        click_label(&mut |events| draw(&mut app, events), start);
        assert!(app.confirmation.is_none());
        app.hardware.readings[0].1 = Ok(Value::PerformanceMode(ready));
        click_label(&mut |events| draw(&mut app, events), start);
        let Some(Job::Cooling(request)) = app.confirmation else {
            panic!("missing review")
        };
        assert_eq!(request.pid, PID);
        assert!(
            matches!(request.plan, Some((Policy::HyperBoost { blade, pad: unit },before))
                if blade == Unit::new(PID, b"blade", 1) && unit == pad && before == ready)
        );
        assert!(app.pending.is_none());
    }
    #[test]
    fn saved_studio_playback_is_available_once_on_the_keyboard_and_port_controller() {
        use crate::catalog::{Control, Value, scenes::Panel, strips, units::Unit};
        for pid in [0x28d, strips::USB] {
            let ctx = Context::default();
            let dir = tempfile::tempdir().unwrap();
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            app.hardware.connected = vec![pid];
            let unit = Unit::new(pid, b"studio-test", 1);
            app.hardware.arrivals.insert(pid, unit);
            app.open_product(pid);
            let p = &PRODUCTS[&pid];
            let mut timeline = crate::studio::Timeline::default();
            let panel = if pid == strips::USB {
                let ports = strips::Ports {
                    physical: [12, 0, 0, 0, 0, 0],
                    configured: [0; 6],
                };
                app.hardware.started(pid);
                app.hardware
                    .received(pid, Ok(vec![(Control::Ports, Ok(Value::Ports(ports)))]));
                let panel = Panel::argb_sample(ports);
                // Shared ARGB needs a live frame layout, even for a saved scene.
                assert!(!panel.supports(&crate::ui::studio::saved_playback(&timeline)));
                timeline.layers[0].target = Some(crate::studio::Output::Product(p.model));
                timeline.layers[0].pixels = Some(crate::studio::layout::Selection {
                    layout: panel.lighting_map().unwrap().0,
                    cells: panel.port_map().unwrap().all(),
                });
                panel
            } else {
                Panel::static_sample(pid, 5).with_sample_slot(Slot::named(1, "Default"))
            };
            app.studio.test_panel(pid, unit, panel);
            app.save_test_timeline("Studio Layers", timeline);
            let mut frame = |events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1800.))),
                        events,
                        ..Default::default()
                    },
                    |ui| app.setting_cards(ui, p, "Lighting", false),
                )
            };
            if pid == 0x28d {
                click_label(&mut frame, tr("Advanced Effects"));
            }
            let out = frame(vec![]);
            for name in ["Studio Layers", tr("Open Studio")] {
                assert_eq!(
                    out.shapes
                        .iter()
                        .filter(|s| matches!(&s.shape, Shape::Text(t)
                    if t.galley.text() == name))
                        .count(),
                    1,
                    "{pid:04x} {name}"
                );
            }
            assert!(app.pending.is_none());
            assert!(app.startup_lighting().is_empty());
        }
    }

    #[test]
    fn an_eq_click_while_reading_cannot_become_a_local_edit() {
        use crate::catalog::{Control, Value, bands::Bank};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.load_error = Some("offline test".into());
        let p = &PRODUCTS[&0x568];
        app.hardware.select(p.pid);
        app.hardware.connected = vec![p.pid];
        let mut form = Form::default();
        let panel = panels::for_tab(p.model, "Sound")
            .iter()
            .find(|g| g.title == Control::PlaybackEq.label())
            .unwrap();
        let old = Value::BandEq(Bank {
            index: 8,
            enabled: Some(true),
            gains: Some([2; 10]),
        });
        for loaded in [false, true] {
            if loaded {
                app.hardware
                    .received(p.pid, Ok(vec![(Control::PlaybackEq, Ok(old))]));
                // Reuse an idle worker's no-op request ID to model the period
                // between changing a preset and receiving the refreshed bands.
                app.pending = Some(app.worker.submit(Job::StopPairing).unwrap());
            } else {
                app.hardware.started(p.pid);
            }
            let pending = app.pending;
            let mut draw = |events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(520.);
                        app.equalizer_card(ui, p, &mut form, "Sound", panel);
                    },
                )
            };
            let status = draw(vec![]);
            assert!(shows(&status, "Waiting for the device…"));
            assert!(
                !shows(&status, "Use device curve") && !shows(&status, "Write preview to device")
            );
            click_label(&mut draw, "Movie");
            assert!(form.draft.is_empty() && app.desk.message.is_none());
            assert_eq!(app.pending, pending);
        }
    }

    #[test]
    fn a_single_unreadable_control_can_be_retried_from_its_tab() {
        use crate::catalog::{Control, Value};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0x568];
        app.hardware.select(p.pid);
        app.hardware.connected = vec![p.pid];
        for bad in [true, false] {
            let result = if bad {
                Err("Unexpected haptic response (8C/89 [01, 00, D8, 00, 13])".into())
            } else {
                Ok(Value::Monitor(67))
            };
            app.hardware.received(
                p.pid,
                Ok(vec![
                    (
                        Control::Haptics,
                        Ok(Value::Haptics {
                            enabled: true,
                            level: 3,
                        }),
                    ),
                    (Control::HapticGain, result),
                ]),
            );
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(1280.);
                app.setting_cards(ui, p, "Haptics", false);
            });
            assert_eq!(shows(&output, "Read controls"), bad);
            assert_eq!(shows(&output, "8C/89"), bad);
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn an_unsaved_draft_can_be_retried_or_discarded_with_the_mouse() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        // Deliberately refuse saves before any profile file can be opened.
        app.load_error = Some("offline test".into());
        let p = &PRODUCTS[&0xd03];
        let id = (p.model, String::from("Default"));
        let field = key("Setting", "Audio Monitoring", "Mic");
        app.product.local.0.insert(
            id.clone(),
            Preferences::from([(field, Preference::Number(55))]),
        );
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1400.))),
                    ..Default::default()
                },
                |ui| app.setting_cards(ui, p, "Setting", false),
            )
        };
        for label in ["Save local edits", "Discard edits"] {
            click_label(&mut draw, label);
        }
        assert!(
            app.desk
                .message
                .as_deref()
                .is_some_and(|s| s.contains("Could not save profiles"))
        );
        assert!(!app.product.local.0.contains_key(&id));
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn shared_brightness_targets_exclude_overlapping_stored_controls() {
        use crate::catalog::{Control, Value};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for pid in [0xcc, 0xcd] {
            let p = &PRODUCTS[&pid];
            app.product.select(p);
            app.hardware.selected = Some(pid);
            app.hardware.connected.push(pid);
            let targets = [1, 4, 10].map(|zone| Control::Zone { tx: 0x1f, zone });
            let mut rows: Vec<_> = p
                .controls
                .iter()
                .filter_map(|&c| {
                    matches!(c, Control::Brightness { .. })
                        .then_some((c, Ok(Value::Brightness(200))))
                })
                .collect();
            rows.extend(targets.map(|c| (c, Ok(Value::Brightness(128)))));
            app.hardware.received(pid, Ok(rows));
            assert_eq!(app.live_brightness_controls(pid), Some(targets.to_vec()));
            app.hardware.reading = Some(pid);
            assert!(app.live_brightness_controls(pid).is_none());
            app.hardware.reading = None;
        }
    }

    #[test]
    fn wireless_argb_brightness_uses_only_verified_port_editors() {
        use crate::catalog::{Control, Value, strips};
        let ctx = Context::default();
        Language::English.activate();
        let mut app = App::workspace(&ctx);
        let pid = strips::WIRELESS;
        let p = &PRODUCTS[&pid];
        app.product.select(p);
        app.hardware.selected = Some(pid);
        app.hardware.connected.push(pid);
        let port = Control::Zone { tx: 0x1f, zone: 26 };
        let ports = strips::Ports {
            physical: [12, 0, 0, 0, 0, 0],
            configured: [12, 0, 0, 0, 0, 0],
        };
        app.hardware.received(
            pid,
            Ok(vec![
                (Control::Ports, Ok(Value::Ports(ports))),
                (port, Ok(Value::Brightness(128))),
            ]),
        );
        assert_eq!(app.live_brightness_controls(pid), Some(vec![port]));
        let g = groups(&app, p, "Lighting")
            .into_iter()
            .find(|g| g.name == "Brightness")
            .unwrap();
        assert_eq!(g.hardware, Some("Brightness"));
        // Keep old imported preferences intact without exposing an inert slider.
        let mut form = Form::default();
        let saved = key("Lighting", "Brightness", "Port Brightness");
        form.saved.insert(saved.clone(), Preference::Number(37));
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(520.);
                    app.render_group(ui, p, "Lighting", &g, &mut form, true);
                },
            )
        };
        let frame = draw(vec![]);
        assert!(shows(&frame, "Adjust All Ports"));
        click_label(&mut draw, "Individual zone controls");
        let frame = draw(vec![]);
        assert!(shows(&frame, port.label()));
        assert!(!shows(&frame, "Port Brightness"));
        assert_eq!(form.saved.get(&saved), Some(&Preference::Number(37)));
        assert!(form.draft.is_empty());
        assert!(app.pending.is_none() && app.confirmation.is_none());

        // The shared disclosure must not expose stale controls during a read.
        app.hardware.reading = Some(pid);
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            app.render_group(ui, p, "Lighting", &g, &mut form, true);
        });
        assert!(shows(&frame, "Adjust All Ports"));
        assert!(!shows(&frame, port.label()));
        assert!(!shows(&frame, "Port Brightness"));
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn only_usb_can_configure_argb_ports_and_bluetooth_has_a_separate_preset_card() {
        use crate::catalog::{Control, strips};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for pid in [strips::USB, strips::WIRELESS] {
            let p = &PRODUCTS[&pid];
            for partial in [false, true] {
                app.hardware.selected = Some(pid);
                app.hardware.readings.clear();
                if partial {
                    let other = p
                        .controls
                        .iter()
                        .copied()
                        .find(|c| *c != Control::Ports)
                        .unwrap();
                    app.hardware
                        .readings
                        .push((other, Err("test incomplete read".into()), None));
                }
                let cards = groups(&app, p, "Customize");
                let ports: Vec<_> = cards.iter().filter(|g| g.name == "ARGB Port").collect();
                assert_eq!(ports.len(), 1, "{pid:04X}");
                assert_eq!(ports[0].hardware, Some("ARGB Port"));
                assert!(ports[0].fields.is_empty() && ports[0].model_fields.is_empty());
            }
        }
        let bluetooth = &PRODUCTS[&0x0f2d];
        assert!(!argb_port_editor(bluetooth));
        assert!(groups(&app, bluetooth, "Customize").is_empty());
        let lights = groups(&app, bluetooth, "Lighting");
        assert_eq!(lights.len(), 1);
        assert_eq!(lights[0].hardware, Some("Effects"));
        assert!(lights[0].fields.is_empty() && lights[0].model_fields.is_empty());
    }

    #[test]
    fn bluetooth_mouse_cards_use_the_registered_transport_and_show_once() {
        use crate::catalog::{Charge, Control, Value};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut tested = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&Control::BluetoothMouseSleep))
        {
            let pid = p.pid;
            let critical = p.controls.contains(&Control::BluetoothThreshold);
            app.product.select(p);
            app.hardware.connected = vec![pid];
            app.hardware.selected = Some(pid);
            app.hardware
                .arrivals
                .insert(pid, crate::catalog::units::Unit::paired(pid, b"test"));
            let mut readings = vec![
                (
                    Control::BluetoothBattery,
                    Ok(Value::Battery(75, Charge::LevelOnly)),
                ),
                (Control::BluetoothMouseSleep, Ok(Value::Sleep(300))),
            ];
            if critical {
                readings.push((Control::BluetoothThreshold, Ok(Value::Threshold(13))));
            }
            readings.push((
                Control::BluetoothStages {
                    editable: pid != 0xba,
                },
                Ok(Value::Stages {
                    active: 2,
                    count: 5,
                    dpi: [[400; 2], [800; 2], [1600; 2], [3200; 2], [6400; 2]],
                }),
            ));
            app.hardware.received(pid, Ok(readings));
            for tab in ["Power", "Performance"] {
                let cards = groups(&app, p, tab);
                let count = |title| cards.iter().filter(|g| g.hardware == Some(title)).count();
                assert_eq!(
                    count("Wireless Power Saving"),
                    usize::from(tab == Control::BluetoothMouseSleep.tab_for(pid)),
                    "{pid:04X} {tab}"
                );
                assert_eq!(
                    count("Low Power Mode"),
                    usize::from(tab == "Power" && critical),
                    "{pid:04X} {tab}"
                );
                assert_eq!(count("Polling Rate"), 0);
                if tab == "Performance" {
                    assert_eq!(count("Sensitivity"), 1);
                    let sensitivity = cards.iter().find(|g| g.name == "Sensitivity").unwrap();
                    assert!(
                        sensitivity.fields.is_empty() && sensitivity.model_fields.is_empty(),
                        "{pid:04X}"
                    );
                }
                let out = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    app.setting_cards(ui, p, tab, false)
                });
                if tab == "Performance" {
                    let text = out
                        .shapes
                        .iter()
                        .filter_map(|s| match &s.shape {
                            Shape::Text(t) => Some(t.galley.text().to_lowercase()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    assert!(text.contains("bluetooth dpi"), "{pid:04X} {text}");
                    assert_eq!(text.contains("read only."), pid == 0xba, "{pid:04X} {text}");
                }
                assert!(app.pending.is_none());
            }
            tested += 1;
        }
        assert_eq!(tested, 26);
    }

    #[test]
    fn bluetooth_keyboard_lighting_follows_the_active_mask_and_preserves_header_charge() {
        use crate::catalog::{Charge, Control, Value};
        for pid in [0x0248, 0x025b, 0x02f6] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let p = &PRODUCTS[&pid];
            app.product.select(p);
            app.hardware.connected.push(pid);
            app.hardware.selected = Some(pid);
            app.hardware
                .arrivals
                .insert(pid, crate::catalog::units::Unit::paired(pid, b"keys"));
            app.hardware.received(
                pid,
                Ok(vec![
                    (
                        Control::BluetoothBattery,
                        Ok(Value::Battery(75, Charge::Known(false))),
                    ),
                    (
                        Control::BluetoothEffect { zone: 0, mask: 6 },
                        Ok(Value::Effect(1, [255; 3])),
                    ),
                ]),
            );
            assert_eq!(
                app.hardware.catalog_charge(pid),
                Some((75, Charge::Known(false)))
            );
            assert!(
                !groups(&app, p, "Power")
                    .iter()
                    .any(|g| g.hardware == Some("Battery"))
            );
            let effects = groups(&app, p, "Lighting");
            assert_eq!(effects.len(), 1);
            assert_eq!(effects[0].hardware, Some("Effects"));
            assert!(effects[0].fields.is_empty() && effects[0].model_fields.is_empty());
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.setting_cards(ui, p, "Lighting", false)
            });
            let labels = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(
                labels.iter().any(|s| s.to_lowercase().contains("static")),
                "{pid:04X} {labels:?}"
            );
            assert!(
                !labels
                    .iter()
                    .any(|s| matches!(*s, "Advanced Effects" | "Open Studio" | "Brightness"))
            );
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn partial_port_reads_hide_live_layouts_and_offer_a_retry() {
        use crate::catalog::{Control, Value, strips};
        for pid in [strips::USB, strips::WIRELESS] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let p = &PRODUCTS[&pid];
            app.product.select(p);
            app.hardware.selected = Some(pid);
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, crate::catalog::units::Unit::new(pid, b"controller", 1));
            let other = *p.controls.iter().find(|c| **c != Control::Ports).unwrap();
            let empty = strips::Ports {
                physical: [0; 6],
                configured: [0; 6],
            };
            app.hardware.queue_read(pid);
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.setting_cards(ui, p, "Customize", false)
            });
            let has = |key: &str| {
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(key)))
            };
            assert!(has("Looking for ports…"));
            assert!(!has("Device type") && !has("Open Studio"));
            app.hardware.started(pid);
            app.hardware.discard_read(pid);
            for (read, failed, known) in [
                ((other, Err("unrelated failure".to_owned())), false, false),
                (
                    (Control::Ports, Err("LED query failed".into())),
                    true,
                    false,
                ),
                ((Control::Ports, Ok(Value::Ports(empty))), false, true),
            ] {
                app.hardware.received(pid, Ok(vec![read]));
                let mut form = Form::default();
                let output = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 3200.))),
                        ..Default::default()
                    },
                    |ui| app.port_card(ui, p, &mut form),
                );
                let has = |key: &str| {
                    output
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(key)))
                };
                assert_eq!(has("No connected LED ports detected."), known);
                assert!(has("Read controls"));
                assert!(!has("LOCAL ONLY"));
                assert!(!has("Device type"));
                assert_eq!(has("LED query failed"), failed);
                assert!(!has("Review LED counts") && !has("Use layout count"));
                assert!(
                    form.draft.is_empty() && app.confirmation.is_none() && app.pending.is_none()
                );
            }
        }
    }

    #[test]
    fn layout_counts_only_change_the_draft_until_review_on_both_controllers() {
        use crate::catalog::{
            Change, Control, Value,
            strips::{self, KEY, Wiring},
        };
        for pid in [strips::USB, strips::WIRELESS] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.load_error = Some("offline test".into());
            let p = &PRODUCTS[&pid];
            app.product.select(p);
            app.hardware.selected = Some(pid);
            app.hardware.connected.push(pid);
            let replug = |app: &mut App, id| {
                app.hardware.arrivals.insert(
                    pid,
                    crate::catalog::units::Unit::new(pid, b"controller", id),
                );
            };
            replug(&mut app, 1);
            let ports = strips::Ports {
                physical: [6, 0, 0, 0, 0, 0],
                configured: [0; 6],
            };
            app.hardware
                .received(pid, Ok(vec![(Control::Ports, Ok(Value::Ports(ports)))]));
            let mut form = Form::default();
            let mut wiring = Wiring::default();
            wiring.0[0].lengths = vec![12];
            form.saved
                .insert(KEY.into(), Preference::Wiring(Box::new(wiring)));
            let mut draw = |app: &mut App, events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 1600.))),
                        ..Default::default()
                    },
                    |ui| app.port_card(ui, p, &mut form),
                )
            };
            click_label(&mut |events| draw(&mut app, events), "Use layout count");
            let mut expected = ports;
            expected.configured[0] = 12;
            assert_eq!(app.hardware.readings[0].2, Some(Value::Ports(expected)));
            assert!(app.pending.is_none() && app.confirmation.is_none());
            draw(&mut app, vec![]);
            // The replacement reports exactly the same counts. Releasing the
            // old button must not open a review on that new connection.
            click_label(
                &mut |events| {
                    if matches!(
                        events.first(),
                        Some(Event::PointerButton { pressed: false, .. })
                    ) {
                        replug(&mut app, 2);
                    }
                    draw(&mut app, events)
                },
                "Review LED counts",
            );
            assert!(app.confirmation.is_none() && app.pending.is_none());
            click_label(&mut |events| draw(&mut app, events), "Review LED counts");
            assert!(matches!(app.confirmation,
                Some(Job::Change(Change {
                    pid: target,
                    control: Control::Ports,
                    previous: Value::Ports(before),
                    next: Value::Ports(after),
                })) if target == pid && before == ports && after == expected
            ));
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn rgb_krakens_have_one_effects_card_and_old_profile_colors_are_previewable() {
        use crate::catalog::{Control, Value};
        let app = App::workspace(&Context::default());
        let prefs = Preferences::from([
            (
                key("Lighting", "Effects", "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                key("Lighting", "Effects", "Color"),
                Preference::Color([20, 30, 40]),
            ),
        ]);
        for p in PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&Control::Kraken { rgb: true }))
        {
            let cards = groups(&app, p, "Lighting");
            let mut fx = cards.iter().filter(|g| g.name == "Effects");
            let card = fx.next().expect("Missing USB lighting control");
            assert_eq!(card.hardware, Some("Effects"));
            assert!(card.fields.iter().all(|f| f.label != "Quick Effect"));
            assert!(fx.next().is_none());
            assert!(
                p.profile_values(&prefs)
                    .any(|(_, v)| v == Value::Effect(1, [20, 30, 40]))
            );
        }
        assert!(
            !PRODUCTS[&0x501]
                .profile_values(&prefs)
                .any(|(_, v)| matches!(v, Value::Effect(..)))
        );
    }

    #[test]
    fn tournament_controller_keeps_sidetone_and_system_playback_separate_from_lighting() {
        use crate::catalog::{
            Value,
            kraken::INLINE,
            levels::{Flow, binding},
            valkyrie::SIDE,
        };
        let app = App::workspace(&Context::default());
        let p = &PRODUCTS[&INLINE];
        let playback = binding(p, Flow::Playback).unwrap();
        assert!(instructions::handles(p.model, playback.tab, playback.group));
        assert!(
            groups(&app, p, playback.tab)
                .iter()
                .any(|g| g.name == playback.group)
        );
        let mic = groups(&app, p, "Mic");
        let monitor = mic.iter().find(|card| card.hardware == Some(SIDE)).unwrap();
        assert!(monitor.fields.is_empty());
        assert_eq!(monitor.model_fields.len(), 2);
        assert!(groups(&app, p, "Lighting").is_empty());
        let mut prefs = Preferences::from([
            (
                key("Lighting", "Effects", "Quick Effect"),
                Preference::Choice("Static".into()),
            ),
            (
                key("Lighting", "Effects", "Color"),
                Preference::Color([2, 3, 4]),
            ),
            (key("Mic", SIDE, SIDE), Preference::Number(50)),
        ]);
        assert!(p.profile_values(&prefs).next().is_none());
        for (enabled, level) in [(true, 8), (false, 0)] {
            prefs.insert(key("Mic", SIDE, "Enabled"), Preference::Toggle(enabled));
            assert!(
                p.profile_values(&prefs)
                    .eq([("Sidetone level", Value::MonitorLevel(level))])
            );
        }
    }

    #[test]
    fn tournament_controller_instructions_fit_without_a_connected_device() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&crate::catalog::kraken::INLINE];
        for width in [220., 300., 405., 550.] {
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                app.device_instructions(ui, p, "Volume Level");
                assert!(ui.min_rect().width() <= width + 1.);
            });
            assert!(app.pending.is_none());
        }
    }

    #[test]
    fn replacing_the_widget_keeps_the_model_preference_visible() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        let p = &PRODUCTS[&0xd03];
        let cards = groups(&app, p, "Setting");
        let card = cards.iter().find(|g| g.name == "Audio Monitoring").unwrap();
        assert!(card.fields.is_empty());
        let mut form = Form::default();
        let mic = key("Setting", "Audio Monitoring", "Mic");
        form.saved.insert(mic, Preference::Number(55));
        assert_eq!(form.model_values("Setting", card), ["Mic · 55%"]);
        assert!(form.model_values("Mic", card).is_empty());
    }

    #[test]
    fn receiver_keeps_the_saved_wired_polling_preference_visible() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0x00a8];
        let cards = groups(&app, p, "Performance");
        let card = cards
            .iter()
            .find(|g| g.hardware == Some("Polling Rate"))
            .unwrap();
        let mut form = Form::default();
        form.saved.insert(
            key("Performance", "Wired Polling Rate", "Polling Rate"),
            Preference::Choice("500".into()),
        );
        let values = form.model_values("Performance", card);
        assert!(values.iter().any(|v| v.contains("500")), "{values:?}");
        // Outside a grouped card, the same values are accessible via a menu.
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.render_group(ui, p, "Performance", card, &mut form, false);
        });
        assert!(output.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "Saved model preferences")
        ));
        assert!(app.pending.is_none() && form.draft.is_empty());
    }

    #[test]
    fn wireless_switch_panels_keep_only_the_current_routes() {
        let app = App::workspace(&Context::default());
        for pid in [0x02f5, 0x02f6] {
            let p = &PRODUCTS[&pid];
            assert!(controller::travel_needs_usb(p));
            assert!(!controller::available(p));
            let customize = groups(&app, p, "Customize");
            for name in [
                "Quick Remapping",
                "Gamepad Tester",
                "Gamepad Input Customization",
                "Wired Polling Rate",
            ] {
                assert!(
                    !customize.iter().any(|g| g.name == name),
                    "{pid:04X} {name}"
                );
            }
        }
        let bt = groups(&app, &PRODUCTS[&0x02f6], "Actuation");
        assert_eq!(bt.iter().map(|g| g.name).collect::<Vec<_>>(), ["Snap Tap"]);
        assert!(controller::available(&PRODUCTS[&0x02f4]));
        assert!(!controller::travel_needs_usb(&PRODUCTS[&0x02f4]));
    }
    #[test]
    fn every_visible_settings_card_has_an_editor_or_an_os_action() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        for p in PRODUCTS.values() {
            for section in p.tabs() {
                if section == "Overview" || super::DevicePanel::resolve(p, section).is_some() {
                    continue;
                }
                let cards = groups(&app, p, section);
                if section == "Actuation" && crate::catalog::onboard::actuation::supported(p.pid) {
                    assert!(
                        p.layout()
                            .buttons
                            .iter()
                            .any(|b| crate::catalog::onboard::actuation::address(p, b).is_some())
                    );
                    assert!(cards.iter().all(|card| !custom_panel(p, card.name)));
                    continue;
                }
                assert!(
                    !cards.is_empty() || (section == "Customize" && p.can_assign()),
                    "{:04X} {section}",
                    p.pid
                );
                for card in cards {
                    assert!(
                        card.hardware.is_some()
                            || !card.fields.is_empty()
                            || (section == "Customize"
                                && card.name == "Sensitivity Clutch"
                                && App::software_clutch_card_available(p))
                            || (section == "Performance"
                                && card.name == "On-the-fly Sensitivity"
                                && App::software_fly_card_available(p))
                            || (card.name == crate::game_keys::PANEL
                                && crate::game_keys::section(p) == Some(section))
                            || matrix_editor(p.pid, section, card.name)
                            || layout::has_pane(p.model, section, card.name)
                            || (card.name == layout::pairing_name(p)
                                && layout::pairing_card(p, section))
                            || (section == "Customize"
                                && card.name == crate::catalog::system::indicators::TITLE
                                && crate::catalog::system::indicators::supported(p.pid))
                            || (section == "Performance"
                                && card.name == "Sensitivity Matcher"
                                && (p.controls.iter().any(|c| matches!(
                                    c,
                                    crate::catalog::Control::Dpi { .. }
                                        | crate::catalog::Control::Stages { .. }
                                )) || p.bluetooth
                                    && crate::panels::sensitivity(p.model).is_some()))
                            || instructions::handles(p.model, section, card.name)
                            || (section == "Display"
                                && card.name == screens::report::TITLE
                                && layout::plan(p.model, section)
                                    .is_some_and(|v| v.names().any(|n| n == card.name)))
                            || speakers::handles(p, card.name)
                            || (card.name == "Mic Input Source"
                                && crate::catalog::listening::Field::Source.supported(p.pid))
                            || crate::catalog::game_audio::Field::for_title(card.name)
                                .is_some_and(|f| f.available(p.model))
                            || (section == "Demo"
                                && Some(card.name)
                                    == crate::catalog::levels::surround::demo(p.pid))
                            || screens::handles(p.pid, card.name),
                        "{:04X} {section} {}",
                        p.pid,
                        card.name
                    );
                }
            }
        }
        for (pid, title) in [
            (1392, "speaker configurations"),
            (3942, "speaker configurations"),
            (1398, "spatial audio"),
        ] {
            let p = &PRODUCTS[&pid];
            assert!(p.tabs().contains(&"Demo"));
            assert!(p.matches_setting(title));
            assert_eq!(groups(&app, p, "Demo").len(), 1);
        }
        let naga = &PRODUCTS[&167];
        assert!(!naga.matches_setting("scroll wheel stages"));
        assert!(naga.matches_setting("scroll tension"));
    }

    #[test]
    fn startup_animation_is_hidden_until_confirmed_on_the_selected_controller() {
        use crate::catalog::{Control, Value, system::panel};
        let mut app = App::workspace(&Context::default());
        let control = Control::Laptop(panel::Field::Startup);
        let shown = |app: &App, pid| {
            groups(app, &PRODUCTS[&pid], "Lighting")
                .iter()
                .filter(|g| g.hardware == Some("Startup animation"))
                .count()
        };
        for pid in [0x02c5, 0x02c6, 0x02c7, 0x02e0, 0x02e1] {
            app.hardware.selected = Some(pid);
            app.hardware.readings.clear();
            assert_eq!(shown(&app, pid), 0);
            app.hardware.readings = vec![(control, Err("missing".into()), None)];
            assert_eq!(shown(&app, pid), 0);
            app.hardware.readings[0].1 = Ok(Value::Laptop(panel::Setting::StartupUnavailable));
            assert_eq!(shown(&app, pid), 0);
            app.hardware.readings[0].1 = Ok(Value::Laptop(panel::Setting::Startup {
                firmware: [1, 8, 0, 0],
                selector: false,
                enabled: false,
            }));
            assert_eq!(shown(&app, pid), 1);
            app.hardware.selected = Some(0x02b8);
            assert_eq!(shown(&app, pid), 0);
            assert_eq!(shown(&app, 0x02b8), 0);
        }
    }

    #[test]
    fn each_performance_laptop_has_one_fan_editor_and_one_screen_rate_selector() {
        use crate::catalog::system::cooling;
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        for p in PRODUCTS
            .values()
            .filter(|p| !cooling::modes(p.pid).is_empty())
        {
            let tabs = p.tabs();
            assert!(tabs.contains(&"Performance"));
            let cards = groups(&app, p, "Performance");
            let has_graph = cooling::profile::graph(p.pid);
            assert_eq!(
                cards
                    .iter()
                    .filter(|g| g.name == "Performance Modes")
                    .count(),
                1
            );
            assert_eq!(
                cards.iter().filter(|g| g.name == "Fan Control").count(),
                usize::from(has_graph)
            );
            assert!(
                cooling::modes(p.pid)
                    .iter()
                    .any(|m| m.fixed && m.shown(false) && !m.pad)
            );
            let rates = tabs
                .iter()
                .flat_map(|tab| {
                    groups(&app, p, tab)
                        .into_iter()
                        .map(move |g| (*tab, g.name))
                })
                .filter(|(_, name)| matches!(*name, screens::RATE | screens::DISPLAY))
                .collect::<Vec<_>>();
            let expected = if tabs.contains(&"Display") {
                ("Display", screens::DISPLAY)
            } else {
                ("Performance", screens::RATE)
            };
            assert_eq!(rates, [expected], "{:04X}", p.pid);
            assert!(p.matches_setting("refresh rate"));
            let dimming = matches!(p.pid, 0x02b7 | 0x02b8 | 0x02c5 | 0x02c6 | 0x02e0);
            let display = groups(&app, p, "Display");
            let switches = display.iter().filter(|g| g.name == "Local Dimming");
            assert_eq!(switches.count(), usize::from(dimming), "{:04X}", p.pid);
            if dimming {
                let card = display.iter().find(|g| g.name == "Local Dimming").unwrap();
                assert_eq!(card.hardware, Some("Local Dimming"));
                assert!(card.fields.is_empty() && card.model_fields.is_empty());
            }
        }
    }

    #[test]
    fn hyperpolling_indicator_keeps_profile_notice_without_duplicate_headings() {
        use crate::catalog::{Control, Value};
        let ctx = Context::default();
        Language::English.activate();
        configure_fonts(&ctx);
        let mut app = App::workspace(&ctx);
        app.load_error = Some("offline test".into());
        let pid = crate::pairing::HYPERPOLLING;
        let p = &PRODUCTS[&pid];
        app.product.select(p);
        app.hardware.selected = Some(pid);
        app.hardware.connected.push(pid);
        let control = p
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Indicator(_)))
            .unwrap();
        app.hardware
            .received(pid, Ok(vec![(control, Ok(Value::Indicator(2)))]));
        app.hardware.message = "Read the device to check its current settings.".into();
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 900.))),
                ..Default::default()
            },
            |ui| app.setting_cards(ui, p, "Customize", false),
        );
        let shown = |label: &str| {
            frame.shapes.iter().any(|s| {
            matches!(&s.shape, Shape::Text(t) if t.galley.text().eq_ignore_ascii_case(label))
        })
        };
        assert!(shown("LED Indicator"));
        for label in ["Connection status", "Battery level", "Low battery warning"] {
            assert!(shown(label), "{label}");
        }
        assert!(!shown("Receiver indicator") && !shown("Device controls"));
        assert!(shown("Read the device to check its current settings."));
        assert_eq!(app.hardware.readings[0].2, Some(Value::Indicator(2)));
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn receiver_and_manual_sensor_have_only_one_editor() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        for (pid, tab, name) in [
            (0xb9, "Calibration", "Smart Tracking"),
            (0xb3, "Customize", "LED Indicator"),
            (0xc3, "Customize", "LED Indicator"),
        ] {
            let cards = groups(&app, &PRODUCTS[&pid], tab);
            let mut found = cards.iter().filter(|g| g.name == name);
            let card = found.next().unwrap();
            assert!(found.next().is_none());
            assert_eq!(card.hardware, Some(name));
            assert!(card.fields.is_empty());
            assert_eq!(card.model_fields.len(), 1);
        }
        assert!(
            !groups(&app, &PRODUCTS[&0xc2], "Customize")
                .iter()
                .any(|g| g.name == "LED Indicator")
        );
    }

    #[test]
    fn seat_power_names_the_real_trigger_even_with_a_disabled_timer() {
        use crate::catalog::{Control, Value, power};
        let before = Language::current();
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        let mut app = App::workspace(&ctx);
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            for pid in [0xf64, 0xf6d, 0xf66] {
                let p = &PRODUCTS[&pid];
                app.product.select(p);
                app.hardware.selected = Some(pid);
                let (trigger, duration) = if pid == 0xf66 {
                    (
                        "Sleep when no audio is playing",
                        "Time without audio playback",
                    )
                } else {
                    ("Sleep when the computer is idle", "Computer idle time")
                };
                assert_eq!(
                    hardware::control_title(pid, Control::SilenceDetection),
                    trigger
                );
                assert_eq!(
                    hardware::control_title(pid, Control::SilenceTimeout),
                    duration
                );
                assert_eq!(
                    power::silence_presets(pid).unwrap(),
                    [1200, 1800, 2400, 3000, 3600]
                );
                for enabled in [None, Some(false), Some(true)] {
                    app.hardware.readings.clear();
                    if let Some(on) = enabled {
                        for (control, value) in [
                            (Control::SilenceDetection, Value::Toggle(on)),
                            (Control::SilenceTimeout, Value::Sleep(1200)),
                        ] {
                            app.hardware
                                .readings
                                .push((control, Ok(value), Some(value)));
                        }
                    }
                    let output = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(430., 1600.))),
                            ..Default::default()
                        },
                        |ui| app.setting_cards(ui, p, "Power", false),
                    );
                    assert!(
                        output.shapes.iter().any(
                            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr(trigger))
                        ),
                        "{lang:?} {pid:04X}, {enabled:?}"
                    );
                    assert!(app.pending.is_none() && app.confirmation.is_none());
                }
            }
        }
        before.activate();
        for pid in [0xf45, 0xf6e, 0x570, 0x5a2] {
            assert_eq!(hardware::seat_sleep_source(pid), None);
        }
    }

    #[test]
    fn cushion_exposes_only_brightness_and_marks_effects_local() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0xf36];
        app.product.select(p);
        let cards = groups(&app, p, "Lighting");
        let effects = cards.iter().find(|g| g.name == "Effects").unwrap();
        assert!(effects.hardware.is_none() && !effects.fields.is_empty());
        let before = Language::current();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let output = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(430., 2400.))),
                    ..Default::default()
                },
                |ui| app.setting_cards(ui, p, "Lighting", false),
            );
            let note =
                tr("Bluetooth only changes the cushion’s brightness. Effects are saved locally.");
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == note)),
                "{lang:?}"
            );
            assert!(app.pending.is_none() && app.confirmation.is_none());
        }
        before.activate();
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn one_focus_editor_owns_both_legacy_and_current_camera_keys() {
        use crate::catalog::{Control, Value, camera::Property};
        use crate::product::{Profiles, preference_key};
        let app = Box::new(App::workspace(&Context::default()));
        for pid in [0xe03, 0xe05, 0xe06, 0xe08, 0xe0a, 0xe0b, 0xe0c] {
            let p = &PRODUCTS[&pid];
            let tab = Control::Camera(Property::Focus).tab_for(pid);
            let old = if tab == "Customize" {
                "Camera"
            } else {
                "Focus"
            };
            let cards = groups(&app, p, tab);
            let focus: Vec<_> = cards
                .iter()
                .filter(|g| g.hardware == Some("Focus"))
                .collect();
            assert_eq!(focus.len(), 1);
            assert!(cards.iter().all(|g| {
                g.fields
                    .iter()
                    .all(|f| !matches!(f.label.as_str(), "Auto Focus" | "Manual Focus"))
            }));
            for key in ["Auto Focus", "Manual Focus"] {
                assert!(
                    focus[0]
                        .model_fields
                        .iter()
                        .any(|(name, f)| *name == old && f.label == key)
                );
            }
            let mut profiles = Profiles::default();
            profiles.preferences.insert(
                profiles.selected.clone(),
                std::collections::BTreeMap::from([
                    (
                        preference_key(tab, old, "Auto Focus"),
                        Preference::Toggle(false),
                    ),
                    (
                        preference_key(tab, old, "Manual Focus"),
                        Preference::Number(56),
                    ),
                ]),
            );
            let before = profiles.clone();
            let saved = hardware::editor_settings(&profiles, p);
            assert!(
                matches!(saved.get("Focus"),Some(Value::Optics(d)) if d.auto == Some(false) && d.value == 56)
            );
            assert_eq!(profiles, before);
        }
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn shutter_guard_is_one_camera_exposure_control_with_the_old_profile_key() {
        let ctx = Context::default();
        let app = Box::new(App::workspace(&ctx));
        let pid = 0xe0a;
        let entries = groups(&app, &PRODUCTS[&pid], "Camera");
        assert!(!entries.iter().any(|g| g.name == "Camera"));
        let exposure = entries
            .iter()
            .find(|g| g.hardware == Some("Exposure"))
            .unwrap();
        assert!(
            exposure
                .model_fields
                .iter()
                .any(|(name, f)| *name == "Camera" && f.label == "Shutter Guard")
        );
        assert!(exposure.fields.iter().all(|f| f.label != "Shutter Guard"));
    }

    #[test]
    fn speaker_sleep_uses_its_own_power_panel_and_choices() {
        for pid in [0x570, 0x5a2] {
            let p = &PRODUCTS[&pid];
            let panel = &panels::for_tab(p.model, "Power")[0];
            let group = group_name(&panel.title);
            assert_eq!(
                group,
                hardware::control_group(crate::catalog::Control::SilenceTimeout)
            );
            assert!(
                panel
                    .fields
                    .iter()
                    .all(|f| superseded(p, group, &f.label, false))
            );
            let timer = panel.fields.iter().find(|f| f.label == "Timeout").unwrap();
            for minutes in 1..=65 {
                let valid = if timer.kind == "choice" {
                    timer.options.contains(&minutes.to_string())
                } else {
                    (timer.min..=timer.max).contains(&i32::from(minutes))
                };
                assert_eq!(
                    valid,
                    crate::catalog::power::valid_silence_timeout(pid, minutes * 60)
                );
            }
        }
    }
    #[test]
    fn blackshark_hardware_replaces_only_its_own_profile_fields() {
        let p = &PRODUCTS[&0x57d];
        for group in ["Wireless Power Saving", "Do Not Disturb"] {
            assert!(superseded(p, group, "Enabled", false));
            assert!(!superseded(&PRODUCTS[&0xa7], group, "Enabled", false));
        }
        assert!(superseded(p, "Wireless Power Saving", "Timeout", false));
    }

    #[test]
    fn headset_and_earbud_controls_replace_the_correct_panel() {
        for (pid, section, title, field) in [
            (0x56b, "Enhancement", "Do Not Disturb", "Enabled"),
            (0x565, "Enhancement", "Do Not Disturb", "Enabled"),
            (0xa61, "Enhancement", "Do Not Disturb", "Enabled"),
            (0x57d, "Sound", "Do Not Disturb", "Enabled"),
            (0x576, "Power", "Indicator LED", "Indicator LED"),
            (0x577, "Power", "Indicator LED", "Indicator LED"),
        ] {
            let p = &PRODUCTS[&pid];
            assert!(panels::for_tab(p.model, section).iter().any(|panel| {
                panel.title == title && panel.fields.iter().any(|f| f.label == field)
            }));
            assert!(
                p.controls
                    .iter()
                    .any(|&c| { c.tab_for(pid) == section && hardware::control_group(c) == title })
            );
            assert!(superseded(p, title, field, false));
        }
        assert!(!PRODUCTS[&0x576].tabs().contains(&"Lighting"));
        assert_eq!(
            crate::catalog::Control::Indicator(31).tab_for(0x9f),
            "Lighting"
        );
    }

    #[test]
    fn legacy_sidetone_uses_one_native_card_and_respects_an_imported_off_switch() {
        use crate::catalog::{Value, valkyrie::SIDE};
        let app = App::workspace(&Context::default());
        for pid in [0x51a, 0x51c, 0x51e, 0x528, 0x533, 0x549] {
            let p = &PRODUCTS[&pid];
            let cards = groups(&app, p, "Mic");
            let card = cards.iter().find(|g| g.hardware == Some(SIDE)).unwrap();
            assert!(card.fields.is_empty());
            assert_eq!(card.model_fields.len(), 2);
            let mut prefs = Preferences::from([(key("Mic", SIDE, SIDE), Preference::Number(50))]);
            for on in [true, false] {
                prefs.insert(key("Mic", SIDE, "Enabled"), Preference::Toggle(on));
                let expected = match pid {
                    0x533 | 0x549 => 50,
                    _ if !on => 0,
                    0x528 => 23,
                    _ => 22,
                };
                let values = p.profile_values(&prefs).collect::<Vec<_>>();
                assert!(
                    values.contains(&("Sidetone level", Value::MonitorLevel(expected))),
                    "{pid:x} {values:?}"
                );
                if matches!(pid, 0x533 | 0x549) {
                    assert!(values.contains(&("Mic monitoring (sidetone)", Value::Toggle(on))));
                } else {
                    assert_eq!(values.len(), 1);
                }
            }
        }
    }

    #[test]
    fn both_mxic_controls_supersede_the_matching_profile_fields() {
        let group = "Mic Monitoring (Sidetone)";
        for pid in [0x539, 0x53a, 0x53b, 0x53c, 0x555, 0x583, 0x584] {
            let p = &PRODUCTS[&pid];
            assert!(superseded(p, group, "Enabled", false));
            assert!(superseded(p, group, group, false));
        }
    }

    #[test]
    fn draft_changes_never_replace_other_fields_or_the_saved_value() {
        let brightness = key("Lighting", "Brightness", "Brightness");
        let enabled = key("Lighting", "Brightness", "Enabled");
        let mut form = Form {
            saved: Preferences::from([(brightness.clone(), Preference::Number(42))]),
            ..Default::default()
        };
        form.set(brightness.clone(), Preference::Number(76));
        form.set(enabled.clone(), Preference::Toggle(true));
        assert_eq!(form.get(&brightness), Some(&Preference::Number(76)));
        assert_eq!(form.saved[&brightness], Preference::Number(42));
        form.set(brightness, Preference::Number(42));
        assert_eq!(form.draft.len(), 1);
        assert_eq!(form.get(&enabled), Some(&Preference::Toggle(true)));
        let mut drafts = Drafts::default();
        drafts.0.insert((167, "A".into()), form.draft);
        drafts.rename(167, "A", "B");
        assert!(drafts.0.contains_key(&(167, "B".into())));
        assert!(!drafts.0.contains_key(&(167, "A".into())));
    }

    #[test]
    fn search_matches_option_names_and_uses_primary_model_on_receivers() {
        for pid in [167, 168] {
            let p = &PRODUCTS[&pid];
            assert!(p.matches_setting("scroll tension"));
            assert!(p.matches_setting("spectrum cycling"));
            assert!(!superseded(p, "Brightness", "Brightness", false));
            assert!(superseded(p, "Polling Rate", "Polling Rate", false));
            assert!(!superseded(
                p,
                "Polling Rate",
                "Full-Screen Polling Rate",
                false
            ));
        }
        assert!(!PRODUCTS[&680].matches_setting("brightness"));
    }
}
