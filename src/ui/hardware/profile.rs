//! Resolve the selected profile against this connection. Offline examples
//! seed local drafts only. The device reading stays separate from the edit.
use super::*;
use crate::catalog::Product;
use std::collections::BTreeMap;

pub(super) struct ControlProfile {
    pid: u16,
    pub(super) name: String,
    pub(super) settings: BTreeMap<String, Value>,
    pub(super) editor: EditorOptions,
    stages: Option<StageOptions>,
    imported_off: bool,
}

impl App {
    pub(super) fn control_profile(&self, p: &Product) -> ControlProfile {
        let pid = p.pid;
        let fallback = crate::product::Profiles::default();
        let profiles = self.library.products.get(&p.model).unwrap_or(&fallback);
        let name = &profiles.selected;
        let prefs = profiles.preferences.get(name);
        let tracking_modes = [false, true].map(|mode| {
            let family = crate::catalog::calibration::Family::for_pid(pid)?;
            saved_tracking(prefs?, mode).filter(|v| family.supports(*v))
        });
        let editor = EditorOptions {
            tracking_modes,
            rate_limit: self.hardware.rate_limit(pid),
            views: crate::catalog::camera::Views::get(pid, prefs),
            curves: crate::catalog::dsp::Presets::get(pid, prefs),
            ..Default::default()
        };
        let mut stages = profiles
            .stage_options
            .get(name)
            .and_then(|s| s.get(&pid))
            .cloned();
        if crate::catalog::two_way_dpi(pid)
            && let Some(Preference::Choice(mode)) =
                prefs.and_then(|s| s.get(&sensitivity::mode_key()))
            && matches!(mode.as_str(), "Basic" | "Advanced")
        {
            stages.get_or_insert_with(StageOptions::default).basic = Some(mode == "Basic");
        }
        let imported_off = prefs.is_some_and(|s| {
            s.get(&preference_key(
                "Performance",
                "Sensitivity",
                "Sensitivity Stages",
            )) == Some(&Preference::Toggle(false))
        });
        let mut settings = editor_settings(profiles, p);
        if crate::catalog::camera::known(pid) {
            camera::merge_profile(pid, &mut settings, editor.views, &self.hardware.readings);
        }
        ControlProfile {
            pid,
            name: name.clone(),
            settings,
            editor,
            stages,
            imported_off,
        }
    }
}

impl ControlProfile {
    // An offline profile can legitimately have been saved through a faster
    // receiver. Keep that rate in a draft, but never offer it as a live edit.
    pub(super) fn saved_for_reading(
        &self,
        c: Control,
        key: &str,
        reading: Value,
    ) -> (Option<Value>, Option<u16>) {
        let saved = self.settings.get(key).copied();
        let unavailable = unavailable_rate(self.pid, c, saved, self.editor.rate_limit);
        let stored =
            saved.filter(|v| unavailable.is_none() && compatible(self.pid, *v, reading, c));
        (stored, unavailable)
    }

    pub(super) fn live_stages(&self, edit: Value, stored: Option<Value>) -> StageOptions {
        if stored == Some(edit)
            || crate::catalog::local_stages(self.pid) && matches!(edit, Value::Dpi(..))
        {
            self.stages.clone().unwrap_or_default()
        } else {
            StageOptions::default()
        }
    }

    fn example(
        &self,
        c: Control,
        saved: Option<Value>,
        drafts: &BTreeMap<String, Value>,
    ) -> Option<Value> {
        let pid = self.pid;
        match c {
            Control::Camera(crate::catalog::camera::Property::Picture) => {
                crate::catalog::camera::Picture::draft(pid).map(Value::Picture)
            }
            Control::Camera(prop) => saved
                .filter(|v| compatible(pid, *v, *v, c))
                .or_else(|| prop.draft(pid)),
            Control::Stages { .. } if crate::catalog::can_resize_stages(pid) => {
                let mut dpi = [[0; 2]; 5];
                dpi[0] = match drafts.get("DPI").or_else(|| self.settings.get("DPI")) {
                    Some(Value::Dpi(x, y)) => [*x, *y],
                    _ => [800; 2],
                };
                Some(Value::Stages {
                    active: 1,
                    count: 1,
                    dpi,
                })
            }
            _ => starting_value(pid, c),
        }
    }
}

impl App {
    // A missing example leaves a read hint, never an editable fallback.
    pub(super) fn draft_control(
        &mut self,
        ui: &mut Ui,
        profile: &ControlProfile,
        c: Control,
        card: ControlCard,
        header: Option<(Control, CardHeaderSwitch)>,
        dependencies: &mut DependentControls,
    ) -> Option<(String, Value, StageOptions)> {
        let pid = profile.pid;
        if self.hardware.lighting_paused(pid) && c.device_lighting() {
            caption(
                ui,
                trf!(
                    "{0} · Manage device lighting is off in Settings.",
                    tr(c.label())
                ),
            );
            return None;
        }
        if c.label() == "Polling" && card != ControlCard::Performance {
            ui.label(tr("The frequency (Hz) of data updates in a second."));
        }
        let group = control_group(c);
        let editor = profile.editor.for_control(c, header);
        let show_name = editor.header.is_none()
            && c.label() != "Polling"
            && !group.eq_ignore_ascii_case(c.label())
            && !(group == "LED Indicator" && matches!(c, Control::Indicator(_)));
        let key = setting_key(c);
        let saved = profile.settings.get(&key).copied();
        let Some(example) = profile.example(c, saved, &self.hardware.drafts) else {
            if show_name {
                ui.label(tr(control_title(pid, c)));
            }
            if let Some(saved) = saved {
                caption(ui, trf!("Saved · {0}", reading(pid, c, saved)));
            }
            caption(ui, read_hint(c));
            return None;
        };
        let unavailable = unavailable_rate(pid, c, saved, editor.rate_limit);
        let stored = saved.filter(|v| unavailable.is_some() || compatible(pid, *v, example, c));
        let draft = self
            .hardware
            .drafts
            .entry(key.clone())
            .or_insert(stored.unwrap_or(example));
        self.hardware
            .draft_seeds
            .entry(key.clone())
            .or_insert(*draft);
        let mut options = profile.stages.clone().unwrap_or_default();
        if profile.stages.is_none()
            && profile.imported_off
            && stored.is_none()
            && let Some(Value::Dpi(x, y)) = selected_dpi(*draft)
        {
            options.disabled.push([x, y]);
        }
        if card == ControlCard::Wheel && c == Control::SmartReel {
            ui.separator();
        }
        let choice = profile_menu(ui, pid, c, *draft, stored, None, (show_name, false));
        if choice == Choice::Load
            && let Some(value) = stored
        {
            *draft = value;
        }
        let gesture = RowGesture::begin(ui, draft, &mut options, &self.hardware.stage_draft, None);
        dependencies.gate(ui, c, *draft);
        if let Value::Oled(crate::catalog::oled::Setting::Active, n) = draft {
            self.product.oled.select(ui, pid, n, editor.header);
        } else if card != ControlCard::Wheel || !wheel_editor(ui, c, draft) {
            value_editor(ui, pid, c, draft, &mut options, editor);
        }
        if card != ControlCard::Power
            && matches!(c, Control::Threshold(_) | Control::BluetoothThreshold)
        {
            caption(ui, threshold_status(pid, None, stored));
        }
        if let Some(hz) = unavailable {
            caption(
                ui,
                trf!(
                    "Saved in this profile · {0} Hz. Connect a compatible receiver to use this rate.",
                    hz
                ),
            );
        }
        let (committed, metadata) = gesture.finish(ui, draft, &mut options, false);
        if has_stage_options(pid, *draft) {
            self.hardware.stage_draft = Some((*draft, options.clone()));
        }
        let save = committed || metadata || choice == Choice::Save;
        ui.add_space(if matches!(card, ControlCard::Wheel | ControlCard::Power) {
            2.
        } else {
            6.
        });
        save.then_some((key, *draft, options))
    }
}

fn read_hint(c: Control) -> &'static str {
    match c {
        Control::Gamepad(s) if s.switches_usb() => tr(
            "Connect the controller to change modes. To leave Xbox mode, press Function + Menu + A for XInput or Function + Menu + Y for HID.",
        ),
        Control::Ports => tr("Read the controller to see connected strips and their LED counts."),
        Control::Pump | Control::Radiator => {
            tr("Read the cooler to check temperatures and fan speed.")
        }
        Control::Fan(_) | Control::SystemFans => tr("Read the controller to see measured RPM."),
        Control::PerformanceMode => {
            tr("Connect power and read the system to change its performance mode and fan controls.")
        }
        Control::Battery(_) | Control::EarbudLevels => {
            tr("Connect the device to read the charge level.")
        }
        Control::Laptop(f) => tr(f.hint()),
        Control::Timer(crate::catalog::timers::Field::GlobalDim, _) => {
            tr("Connect the device to change idle dimming across all profiles.")
        }
        Control::System(crate::catalog::system::Field::AutoPair) => tr(
            "Connect the receiver to change automatic pairing. This setting applies across profiles.",
        ),
        Control::System(crate::catalog::system::Field::Charge) => {
            tr("Connect the device to change the charging limit. It applies across profiles.")
        }
        Control::Listening(
            crate::catalog::listening::Field::BluetoothSwitch
            | crate::catalog::listening::Field::NommoSource,
        ) => tr("Connect the device to switch its active input."),
        Control::Listening(crate::catalog::listening::Field::Source) => tr(
            "Connect the speakers to select USB, AUX or Bluetooth. This choice stays out of profiles.",
        ),
        Control::Stages { .. } | Control::BluetoothStages { .. } => {
            tr("Read the device to edit its current DPI stages.")
        }
        #[cfg(not(target_os = "macos"))]
        Control::BoardLeds => tr("Read the mainboard to check configured LED counts."),
        #[cfg(not(target_os = "macos"))]
        Control::BoardColor(_) => tr(
            "Read the mainboard. Only independent ARGB headers already set to Static can change color.",
        ),
        Control::StreamFirmware | Control::StreamBrightness => {
            tr("Close Loupedeck and read the controller to check the firmware and set brightness.")
        }
        Control::PodBattery
        | Control::BluetoothBattery
        | Control::BluetoothLight
        | Control::BluetoothEffect { .. }
        | Control::BluetoothMouseSleep
        | Control::BluetoothThreshold
        | Control::BluetoothSleep
        | Control::BluetoothEq(_) => {
            tr("Scan paired Bluetooth devices and read the current settings.")
        }
        Control::Sound(_)
        | Control::MicMute
        | Control::MicrophoneMute
        | Control::MicrophoneVolume
        | Control::Camera(_) => tr("Read the device to check which settings are available."),
        _ => tr("Read the device to discover its active zones and supported effects."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_profile_keeps_a_rate_the_live_receiver_cannot_offer() {
        let ctx = Context::default();
        let (mut app, script) = App::scripted(&ctx);
        let pid = 0xb7;
        let p = &PRODUCTS[&pid];
        let c = *p.controls.iter().find(|c| c.polling_control()).unwrap();
        let key = setting_key(c);
        let fast = Value::Polling(8000);
        let profiles = app.library.products.entry(p.model).or_default();
        profiles.settings.insert(
            profiles.selected.clone(),
            [(pid, [(key.clone(), fast)].into())].into(),
        );
        app.hardware.select(pid);
        let before = app.library.clone();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.product_controls(ui, pid, Some(("Performance", "Polling Rate")));
        });
        assert_eq!(app.hardware.drafts[&key], fast);
        assert_eq!(app.hardware.draft_seeds[&key], fast);

        let live = Value::Polling(1000);
        app.hardware.connected.push(pid);
        app.hardware.received(pid, Ok(vec![(c, Ok(live))]));
        assert_eq!(
            app.control_profile(p).saved_for_reading(c, &key, live),
            (None, Some(8000))
        );
        assert_eq!(app.library, before);
        assert!(script.next_request().is_none());
    }
}
