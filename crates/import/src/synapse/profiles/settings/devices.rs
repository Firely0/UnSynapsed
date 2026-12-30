//! Additional Synapse profile schemas. Resolve each property against this
//! model's panel definition. A catalog entry alone never authorizes a write.
use super::*;

pub(crate) fn supported(p: &Product) -> bool {
    let Some(main) = PRODUCTS
        .get(&p.model)
        .filter(|m| m.variant == "Main" && !m.dedicated())
    else {
        return false;
    };
    let uses_light = panels::for_tab(main.model, "Lighting")
        .iter()
        .any(|g| g.title == "Effects" && g.fields.iter().any(|f| f.label == "Quick Effect"));
    uses_light
        || main.pid == crate::product::hue::MODEL
        || main.pid == crate::catalog::emote::PID
        || crate::catalog::dsp::supported(main.pid)
        || main.pid == crate::catalog::seiren::PID
        || match main.family {
            "Audio" => !matches!(main.model, 1404 | 4130), // V3 X keeps only GUID and name.
            "Mouse" | "Keyboard" | "Laptop" | "Keypad" | "Speaker" | "Earbuds" | "Camera"
            | "Audio earphones" | "Game capture card" | "Mixer" => true,
            _ => {
                matches!(
                    main.model,
                    1346 | 1347 | 1386 | 3878 | 3949 | crate::catalog::hanbo::PID
                ) || !crate::catalog::vent::ports(main.model).is_empty()
            }
        }
}

impl Settings {
    // Choice names are persisted exactly as displayed. Never treat an enum
    // code as a list index unless that conversion is part of the schema.
    pub(super) fn property(&mut self, section: &str, title: &str, label: &str, source: &Value) {
        if source.is_null() {
            return;
        }
        let Some(field) = self.descriptor(section, title, label) else {
            return;
        };
        let value = match field.kind.as_str() {
            "toggle" => source.as_bool().map(Preference::Toggle),
            "range" => source
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .map(Preference::Number),
            "choice" => {
                let name = match source {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return,
                };
                field
                    .options
                    .iter()
                    .find(|item| {
                        item.eq_ignore_ascii_case(&name)
                            || source
                                .as_f64()
                                .is_some_and(|n| item.parse::<f64>().ok() == Some(n))
                    })
                    .cloned()
                    .map(Preference::Choice)
            }
            _ => None,
        };
        if let Some(value) = value {
            self.field(section, title, label, value);
        } else {
            self.skipped += 1;
        }
    }

    pub(super) fn speakers(&mut self, v: &Value) {
        if let Some(on) = v["isEnabled"].as_bool() {
            self.field(
                "Surround",
                "Speaker Mode",
                "Speaker Mode",
                Preference::Choice(if on { "Surround" } else { "Primary" }.into()),
            );
        }
        self.property(
            "Surround",
            "Speaker Mode",
            "Replicate Front Stereo",
            &v["replicateFrontStereo"],
        );
        self.property("Surround", "Time Alignment", "Time Alignment", &v["delay"]);
        self.copy_fields(
            v,
            "Surround",
            "Volume Mixer",
            &[
                ("Front Speakers", "/volume/front"),
                ("Rear Speakers", "/volume/rear"),
                ("Master", "/volume/master"),
            ],
        );
        for (speaker, prefix) in [("front", "Front"), ("rear", "Rear")] {
            if let Some(values) = v["equalizer"][speaker].as_array().filter(|a| a.len() == 3) {
                for (label, amount) in ["Low", "Mid", "High"].into_iter().zip(values) {
                    self.property(
                        "Surround",
                        "Equalizer Adjustments",
                        &format!("{prefix} {label}"),
                        amount,
                    );
                }
            }
        }
    }
    pub(super) fn copy_fields(
        &mut self,
        source: &Value,
        section: &str,
        title: &str,
        fields: &[(&str, &str)],
    ) {
        for &(label, path) in fields {
            if let Some(v) = source.pointer(path) {
                self.property(section, title, label, v);
            }
        }
    }

    pub(super) fn other(&mut self, product: &Product, d: &Value) {
        self.fan_plans(d);
        // Laptop battery and AC settings are independent. Only use a shared
        // record when the profile explicitly combines them.
        if product.family == "Laptop" {
            let mut lighting = Value::Object(Default::default());
            for field in ["switchOffLighting", "brightness"] {
                let source = if d[field]["isTwoMode"] == true {
                    "twoMode"
                } else {
                    "plugged"
                };
                if let Some(record) = d[field].get(source) {
                    lighting[field] = record.clone();
                }
            }
            if crate::catalog::system::dual_power(self.model) {
                self.system_lighting(d);
                self.system_performance(&d["performance"]);
            }
            self.common(&lighting);
        } else {
            self.common(d);
        }
        self.effects(d);
        match product.family {
            "Keyboard" | "Keypad" | "Laptop" => self.keys(d),
            "Accessory" if self.model == 3929 => {
                self.copy_fields(
                    d,
                    "Customize",
                    "Brightness",
                    &[
                        ("Enabled", "/brightness/isEnabled"),
                        ("Brightness", "/brightness/value"),
                    ],
                );
                self.copy_fields(
                    d,
                    "Customize",
                    "Switch Off Lighting",
                    &[("Display Off", "/switchOffLighting/isDisplayOn")],
                );
            }
            "Camera" => self.camera(d),
            "Gamepad" | "Arcade controller" => self.controller(d),
            "Mixer" => self.mixer(d),
            "Game capture card" if product.pid == 0xd03 => {
                use crate::catalog::sound::{Channel, Setting as Audio};
                for (name, level, channel) in [
                    ("masterVolume", Audio::Master, Channel::Master),
                    ("pcVolume", Audio::Pc, Channel::Pc),
                    ("hdmiVolume", Audio::Hdmi, Channel::Hdmi),
                    ("micVolume", Audio::Mic, Channel::Mic),
                ] {
                    if let Some(value) = d[name].get("value") {
                        self.property(level.tab(), level.group(), level.label(), value);
                    }
                    if let Some(on) = d[name]["isEnabled"].as_bool() {
                        let mute = Audio::Mute(channel);
                        self.property(mute.tab(), mute.group(), mute.label(), &Value::Bool(!on));
                    }
                }
            }
            "Chair" => self.seat_haptics(d),
            "Microphone" => {
                self.copy_fields(
                    d,
                    "Mic",
                    "Microphone",
                    &[
                        ("Analog Gain Limiter", "/isAnalogGainLimiterEnabled"),
                        ("High Pass Filter", "/isHighPassFilterEnabled"),
                        ("Radio Voice EQ", "/radioVoiceEQ"),
                        ("Noise Gate", "/noiseGate"),
                    ],
                );
                if product.pid == crate::catalog::seiren::PID {
                    self.broadcaster(d);
                } else {
                    self.copy_fields(
                        d,
                        "Mic",
                        "Mute Button",
                        &[("Multi-Function", "/isMultiFunctionEnabled")],
                    );
                }
                for (group, path) in [
                    ("Peaking Indicator", "/indicatorEffect/peaking/isEnabled"),
                    (
                        "Microphone Volume Adjustment Indicator",
                        "/indicatorEffect/microphoneAdjustment",
                    ),
                    (
                        "Headphone Volume Adjustment Indicator",
                        "/indicatorEffect/headphoneAdjustment",
                    ),
                ] {
                    self.copy_fields(d, "Lighting", group, &[("Enabled", path)]);
                }
            }
            _ => {}
        }
        if matches!(
            product.family,
            "Audio" | "Audio earphones" | "Speaker" | "Earbuds" | "Laptop" | "Microphone" | "Chair"
        ) {
            self.audio(d);
        }
        if product.family.starts_with("Iot ") {
            self.copy_fields(
                d,
                "Lighting",
                "Panel Light",
                &[
                    ("Enabled", "/panelBrightness/isEnabled"),
                    ("Brightness", "/panelBrightness/value"),
                    ("Warmth", "/panelBrightness/warmthLevel"),
                    ("Block Chroma Connect Overrides", "/preventPanelLighting"),
                ],
            );
            self.copy_fields(
                d,
                "Lighting",
                "Chroma Brightness",
                &[
                    ("Enabled", "/brightness/isEnabled"),
                    ("Brightness", "/brightness/value"),
                ],
            );
            self.copy_fields(
                d,
                "Lighting",
                "Brightness",
                &[
                    ("White Light Enabled", "/panelBrightness/isEnabled"),
                    ("White Light", "/panelBrightness/value"),
                    ("Chroma Enabled", "/brightness/isEnabled"),
                    ("Chroma", "/brightness/value"),
                ],
            );
            self.copy_fields(
                d,
                "Lighting",
                "White Light",
                &[("Color Temperature", "/panelBrightness/warmthLevel")],
            );
            self.copy_fields(
                d,
                "Lighting",
                "Effects",
                &[(
                    "Block Chroma Connect Overrides",
                    "/preventChromaConnectLighting",
                )],
            );
        }
        if self.model == crate::catalog::pad::PID {
            self.charging_pad(d);
            self.copy_fields(
                d,
                "Lighting",
                "Idle Effect",
                &[
                    ("Enabled", "/brightness/isEnabled"),
                    ("Brightness", "/brightness/value"),
                ],
            );
            self.copy_fields(
                d,
                "Lighting",
                "Charging Effect",
                &[
                    ("Enabled", "/chargingBrightness/isEnabled"),
                    ("Brightness", "/chargingBrightness/value"),
                ],
            );
        }
    }

    fn local_key_pairs(&mut self, tap: &Value) {
        use crate::game_keys::{self, Pairs};
        let Some(tab) = game_keys::section(&PRODUCTS[&self.model]) else {
            return;
        };
        let Some(rows) = tap.get("keyList") else {
            return;
        };
        let read = || -> Option<Pairs> {
            let list = match rows {
                Value::Array(v) => v.as_slice(),
                Value::Object(_) => std::slice::from_ref(rows),
                _ => return None,
            };
            if list.len() > 4 || (list.is_empty() && tap["isEnabled"].as_bool() == Some(true)) {
                return None;
            }
            let mut entries = Vec::new();
            for row in list {
                if !matches!(
                    row.get("mode").map(Value::as_str),
                    None | Some(Some("LAST_INPUT"))
                ) {
                    return None;
                }
                let switch =
                    |key: &str| crate::bindings::keycodes::keyboard_usage(row[key].as_str()?).ok();
                entries.push([switch("key1")?, switch("key2")?]);
            }
            let pairs = Pairs(entries);
            pairs.validate().ok()?;
            Some(pairs)
        };
        if let Some(pairs) = read() {
            self.local
                .insert(game_keys::field(tab), Preference::KeyPairs(pairs));
        } else {
            self.local.insert(
                game_keys::field(tab),
                Preference::KeyPairs(Pairs(Vec::new())),
            );
            self.field(tab, "Snap Tap", "Enabled", Preference::Toggle(false));
            self.skipped += 1;
        }
    }
    fn keys(&mut self, d: &Value) {
        if PRODUCTS[&self.model]
            .controls
            .contains(&Control::SwitchOptimization)
        {
            let name = if matches!(self.model, 0x26b | 0x26c) {
                "keySwitchMode"
            } else {
                "debounceMode"
            };
            if let Some(n) = d.get(name) {
                if let Some(index @ 0..=1) = n.as_u64() {
                    self.field(
                        "Customize",
                        "Keyswitch Optimization",
                        "Mode",
                        Preference::Choice(if index == 1 { "Gaming" } else { "Typing" }.into()),
                    );
                } else {
                    self.skipped += 1;
                }
            }
        }
        let mode = &d["gamingMode"];
        if let Some(n @ 0..=2) = mode["state"].as_u64() {
            self.field(
                "Customize",
                "Gaming Mode",
                "Enabled",
                Preference::Toggle(n != 0),
            );
        }
        let only = mode["enableInGame"]
            .as_bool()
            .or_else(|| {
                mode["enableInGame"]
                    .as_u64()
                    .filter(|n| *n <= 2)
                    .map(|n| n == 2)
            })
            .or_else(|| mode["state"].as_u64().filter(|n| *n <= 2).map(|n| n == 2));
        if let Some(only) = only {
            self.field(
                "Customize",
                "Gaming Mode",
                "Apply In-Game Only",
                Preference::Toggle(only),
            );
        }
        self.copy_fields(
            mode,
            "Customize",
            "Gaming Mode",
            &[
                ("Disable Windows Key", "/isWindowsKeyDisabled"),
                ("Disable Alt + Tab", "/isAltTabDisabled"),
                ("Disable Alt + F4", "/isAltF4Disabled"),
                ("Disable Alt + Space", "/isAltSpaceDisabled"),
                ("Disable FN + Z", "/isFnZDisabled"),
                ("Disable FN + U", "/isFnUDisabled"),
                ("Disable Menu Key", "/isMenuKeyDisabled"),
            ],
        );
        if let Some(on) = mode["isFnSleepEnabled"].as_bool() {
            for label in ["Disable FN + Z", "Disable FN + U"] {
                self.property("Customize", "Gaming Mode", label, &Value::Bool(on));
            }
        }
        for section in ["Customize", "Actuation"] {
            self.copy_fields(d, section, "Snap Tap", &[("Enabled", "/snapTap/isEnabled")]);
        }
        self.local_key_pairs(&d["snapTap"]);
        for (group, path) in [
            ("Continuous Rapid Trigger", "/continuousRapidTrigger"),
            ("Dual-Keypress Priority", "/dualKeypressPriority/isEnabled"),
        ] {
            self.copy_fields(d, "Actuation", group, &[("Enabled", path)]);
        }
        self.copy_fields(
            d,
            "Customize",
            "Gamepad Input Customization",
            &[
                ("Keyboard Input Passthrough", "/isEnableKeyboardKeys"),
                ("Gamepad Override", "/isGamepadOverride"),
            ],
        );
        self.copy_fields(
            d,
            "Customize",
            "Switch Dead-Zone",
            &[("Response", "/bottomDeadzone/value")],
        );
        if !crate::game_keys::interrupt::supported(self.model) {
            self.copy_fields(
                d,
                "Customize",
                "Macro & Keystroke Interruption",
                &[("Enabled", "/interruptKey/isEnabled")],
            );
            if let Some(list) = d["interruptKey"]["interrupts"]
                .as_array()
                .filter(|v| !v.is_empty())
            {
                if list.len() == 1 && list[0] == "KEY_ANY" {
                    self.field(
                        "Customize",
                        "Macro & Keystroke Interruption",
                        "Interruption",
                        Preference::Choice("Any".into()),
                    );
                } else if !crate::catalog::onboard::actuation::behavior::interrupts(self.model) {
                    self.skipped += 1;
                }
            }
        }
        if let Some(keys) = d["functionKeyPrimary"].as_str() {
            let label = match keys {
                "func" => "Function Keys",
                "multi" => "Multimedia Keys",
                _ => "",
            };
            self.field(
                "Customize",
                "Function Key Primary",
                "Function Key Primary",
                Preference::Choice(label.into()),
            );
        }
        // Optical Gen 1 stores raw steps, not millimeters. Only convert
        // millimeter records where both layers share one supported value.
        if let Some(point) = d["actuationPoint"].get("0").and_then(Value::as_f64)
            && d["actuationPoint"]["1"].as_f64() == Some(point)
            && (0.1..=4.).contains(&point)
            && (point * 10.).fract().abs() < 1e-6
        {
            self.field(
                "Actuation",
                "Actuation",
                "Actuation Point",
                Preference::Choice(format!("{point:.1} mm")),
            );
        }
        for p in PRODUCTS
            .values()
            .filter(|p| p.model == self.model && matches!(p.variant, "Main" | "Receiver"))
        {
            let key = if p.variant == "Receiver" {
                "pollingRateWireless"
            } else {
                "pollingRate"
            };
            for &c in &p.controls {
                let value = match c {
                    Control::FunctionRow { .. } if d.get("functionKeyPrimary").is_some() => {
                        match d["functionKeyPrimary"].as_str() {
                            Some("func") => Some(Setting::Toggle(true)),
                            Some("multi") => Some(Setting::Toggle(false)),
                            _ => None,
                        }
                    }
                    Control::BladeGame if !mode["state"].is_null() => {
                        match mode["state"].as_u64() {
                            Some(0) => Some(Setting::Toggle(false)),
                            Some(2) => Some(Setting::GameOnly),
                            Some(1) if only == Some(true) => Some(Setting::GameOnly),
                            Some(1) => Some(Setting::Toggle(true)),
                            _ => None,
                        }
                    }
                    Control::Polling(_)
                    | Control::ProfilePolling(_)
                    | Control::FastPolling { .. }
                        if !d[key].is_null() =>
                    {
                        num::<u16>(&d[key])
                            .ok()
                            .filter(|n| c.rates_for(p.pid).contains(n))
                            .map(Setting::Polling)
                    }
                    _ => continue,
                };
                if let Some(v) = value {
                    self.connections
                        .entry(p.pid)
                        .or_default()
                        .insert(c.label().into(), v);
                } else {
                    self.skipped += 1;
                }
            }
        }
        self.copy_fields(
            d,
            "Customize",
            "Wired Polling Rate",
            &[("Polling Rate", "/pollingRate")],
        );
    }

    fn seat_haptics(&mut self, d: &Value) {
        self.copy_fields(
            d,
            "Haptics",
            "Haptic Intensity",
            &[
                ("Enabled", "/audioHapticIntensity/isEnabled"),
                ("Haptic Intensity", "/audioHapticIntensity/value"),
            ],
        );
        // Soma stores individual regions in each profile. Match the region
        // ID since the saved leg order differs from the editor's order.
        let Some(rows) = d["audioHapticIntensity"]["regions"].as_array() else {
            return;
        };
        for &control in &PRODUCTS[&self.model].controls {
            let Control::HapticZone(zone) = control else {
                continue;
            };
            let mut matches = rows.iter().filter(|row| row["id"] == zone.region_id());
            let Some(row) = matches.next() else {
                continue;
            };
            let gain = match (
                row["isEnabled"].as_bool(),
                row["percentage"].as_u64(),
                matches.next(),
            ) {
                (Some(false), _, None) => 0,
                (Some(true), Some(n @ 0..=100), None) => n as u8,
                _ => {
                    self.skipped += 1;
                    continue;
                }
            };
            self.connections
                .entry(self.model)
                .or_default()
                .insert(control.label().into(), Setting::Monitor(gain));
        }
    }

    fn controller(&mut self, d: &Value) {
        if let Some(mode) = d
            .pointer("/controllerModeSwitch/mode")
            .and_then(Value::as_str)
        {
            let choice = match mode {
                "safe" => "Reconnect Required",
                "standard" => "Instant Switch",
                _ => "",
            };
            self.field(
                "Customize",
                "Mode Switcher",
                "Mode",
                Preference::Choice(choice.into()),
            );
        }
        self.copy_fields(
            d,
            "Customize",
            "Wired Polling Rate",
            &[("Polling Rate", "/pollingRate")],
        );
        self.copy_fields(
            d,
            "Customize",
            "Haptic Intensity",
            &[
                ("Enabled", "/hapticIntensity/isEnabled"),
                ("Haptic Intensity", "/hapticIntensity/value"),
            ],
        );
        self.copy_fields(
            d,
            "Thumbsticks",
            "Circularity Mode",
            &[("Mode", "/controllerAnalogCircularity")],
        );
        self.copy_fields(
            d,
            "Thumbsticks",
            "Prevent Double Deadzones",
            &[("Enabled", "/controllerDeadzone/preventDoubleDeadzone")],
        );
        if let Some(ignore) = d["controllerDPadIgnoreDiagonals"].as_bool() {
            let directions = if ignore { "4-Way" } else { "8-Way" };
            self.field(
                "Customize",
                "D-pad Directions",
                "Directions",
                Preference::Choice(directions.into()),
            );
        }
        if let Some(socd) = d["controllerDPadSOCD"].as_str() {
            let name = match socd {
                "neutral" => "Neutral",
                "first" => "First Input Priority",
                "last" => "Last Input Priority",
                "none" => "No SOCD Cleaning",
                "absoluteUp" => "Absolute Up Priority",
                _ => "",
            };
            self.field(
                "Customize",
                "SOCD Settings",
                "SOCD Settings",
                Preference::Choice(name.into()),
            );
        }
        // Both digital and analog lists are indexed by controllerId, not
        // by array position. A dual-mode trigger must have one active mode.
        for (id, stick, trigger) in [
            (1, "Left Thumbstick", "Left Trigger Mode"),
            (2, "Right Thumbstick", "Right Trigger Mode"),
        ] {
            let side = |path: &str| {
                let mut rows = d
                    .pointer(path)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|r| r["controllerId"] == id);
                let first = rows.next();
                (first, rows.next().is_some())
            };
            let (zone, duplicate) = side("/controllerDeadzone/deadzones");
            if duplicate {
                self.skipped += 1;
            } else if let Some(entry) = zone {
                self.property("Thumbsticks", "Deadzone", stick, &entry["value"]);
            }
            let (clutch, duplicate) = side("/controllerSensitivity/sensitivityValues");
            if duplicate {
                self.skipped += 1;
            } else if let Some(entry) = clutch {
                match entry["value"].as_u64() {
                    Some(n) if n <= 100 && n % 10 == 0 => self.field(
                        "Thumbsticks",
                        "Sensitivity Clutch",
                        stick,
                        Preference::Number((n / 10) as i32),
                    ),
                    _ => self.skipped += 1,
                }
            }
            let (analog, dup_a) = side("/controllerAnalogActuation/analogActuations");
            let (digital, dup_d) = side("/controllerDigitalActuation/digitalActuations");
            if dup_a
                || dup_d
                || [analog, digital]
                    .into_iter()
                    .flatten()
                    .any(|r| !r["isActive"].is_boolean())
            {
                self.skipped += 1;
                continue;
            }
            let active = |entry: &Value| entry["isActive"] == true;
            match (analog.filter(|v| active(v)), digital.filter(|v| active(v))) {
                (Some(row), None) => {
                    if !matches!((row["startRange"].as_u64(),row["endRange"].as_u64()),
                        (Some(start),Some(end)) if start<end && end<=100)
                    {
                        self.skipped += 1;
                        continue;
                    }
                    self.field(
                        "Triggers",
                        trigger,
                        "Mode",
                        Preference::Choice("Analog".into()),
                    );
                    self.copy_fields(
                        row,
                        "Triggers",
                        trigger,
                        &[("Range Start", "/startRange"), ("Range End", "/endRange")],
                    );
                }
                (None, Some(row)) => {
                    let rapid = match (&row["isRapidTrigger"], row["actuationPoint"].as_u64()) {
                        (v, Some(1..=100)) if v.is_boolean() => v == true,
                        (v, Some(1..=100)) if matches!(v.as_u64(), Some(0 | 1)) => v == 1,
                        _ => {
                            self.skipped += 1;
                            continue;
                        }
                    };
                    self.field(
                        "Triggers",
                        trigger,
                        "Mode",
                        Preference::Choice("Digital".into()),
                    );
                    self.field(
                        "Triggers",
                        trigger,
                        "Rapid Trigger",
                        Preference::Toggle(rapid),
                    );
                    self.property(
                        "Triggers",
                        trigger,
                        "Actuation Point",
                        &row["actuationPoint"],
                    );
                }
                (Some(_), Some(_)) => self.skipped += 1,
                _ => {}
            }
        }
    }

    fn mixer(&mut self, d: &Value) {
        for (title, path) in [
            ("Playback Mix", "playbackMix"),
            ("Stream Mix", "streamMix"),
            ("Line Out", "lineOut"),
        ] {
            for (name, channel) in [
                ("Mic", "mic"),
                ("Chat", "chat"),
                ("Music", "music"),
                ("Game", "game"),
                ("Optical", "optical"),
                ("Line In", "lineIn"),
                ("System", "system"),
            ] {
                self.property(
                    "Mixer",
                    title,
                    &format!("Route {name}"),
                    &d[path][channel]["isEnabled"],
                );
            }
        }
    }

    fn camera_views(&mut self, view: &Value) {
        use crate::catalog::camera::{Framing, Views};
        let Some(base) = Framing::draft(self.model) else {
            return;
        };
        let Some(data) = view["data"].as_array() else {
            return;
        };
        let mut slots = [None; 5];
        for v in data {
            let valid = || {
                let preset = u8::try_from(v["mode"].as_u64()?)
                    .ok()
                    .filter(|i| (1..=5).contains(i))?;
                let mut pos = base;
                pos.preset = preset;
                for (axis, field, factor) in [(0, "zoom", 100.), (1, "pan", 1.), (2, "tilt", 1.)] {
                    let n = v[field]
                        .as_f64()
                        .or_else(|| v[field].as_str()?.parse::<f64>().ok())?
                        * factor;
                    if !n.is_finite() || (n.round() - n).abs() > 0.00001 {
                        return None;
                    }
                    pos.axes[axis].value = n.round() as i32;
                }
                pos.valid(self.model).then_some(pos)
            };
            if let Some(v) = valid()
                && slots[usize::from(v.preset - 1)].is_none()
            {
                slots[usize::from(v.preset - 1)] = Some(v);
            } else {
                self.skipped += 1;
            }
        }
        // Store the selected position last, without letting input list order
        // decide which view opens after migration.
        let active = view["viewMode"].as_u64().unwrap_or(1);
        for selected in [false, true] {
            for v in slots
                .iter()
                .flatten()
                .filter(|v| (u64::from(v.preset) == active) == selected)
            {
                Views::save(self.model, &mut self.local, *v);
            }
        }
    }
    fn camera_options(&mut self, d: &Value) {
        let c = &d["camera"];
        self.camera_views(&c["viewPresets"]);
        // The V2 Pro stores a mode under auto exposure. It says nothing
        // about whether the physical lens cover is open.
        if self.model == 0xe0a
            && let Some(value) = c.pointer("/autoExposure/shutterLimitControl")
        {
            match value.as_str() {
                Some(mode @ ("normal" | "bright")) => self.field(
                    "Camera",
                    "Camera",
                    "Shutter Guard",
                    Preference::Toggle(mode == "bright"),
                ),
                _ => self.skipped += 1,
            }
        }
        self.copy_fields(c, "Customize", "Camera", &[("HDR", "/hdrActive")]);
        self.copy_fields(
            c,
            "Image",
            "Image",
            &[
                ("Mirror Video", "/mirrorVideo"),
                ("Watermark", "/watermark/isEnabled"),
            ],
        );
        if self.model == 0xe08
            && let Some(position) = c.pointer("/watermark/position")
        {
            let label = match position.as_str() {
                Some("left-top") => "Top Left",
                Some("center-top") => "Top Center",
                Some("right-top") => "Top Right",
                Some("left-bottom") => "Bottom Left",
                Some("center-bottom") => "Bottom Center",
                Some("right-bottom") => "Bottom Right",
                _ => {
                    self.skipped += 1;
                    ""
                }
            };
            if !label.is_empty() {
                self.property(
                    "Image",
                    "Image",
                    "Watermark Position",
                    &Value::String(label.into()),
                );
            }
        }
        for section in [d, &d["mic"], &d["microphone"], c] {
            self.copy_fields(
                section,
                "Mic",
                "Microphone",
                &[
                    ("Adaptive Noise Reduction", "/adaptiveNoiseReduction"),
                    ("Crystal Clear Voice", "/crystalClearVoice"),
                ],
            );
        }
        for (path, tab, group, key, opts) in [
            (
                "/autoFocus/mode",
                "Camera",
                "Focus",
                "Mode",
                &[(0, "Standard"), (1, "Face")][..],
            ),
            (
                "/autoFocus/tracking",
                "Camera",
                "Focus",
                "Tracking",
                &[(0, "Responsive"), (1, "Passive")],
            ),
            (
                "/autoFocus/lightingType",
                "Camera",
                "Focus",
                "Lighting",
                &[(0, "Standard"), (1, "Stylized")],
            ),
            (
                "/autoExposure/metering",
                "Camera",
                "Exposure",
                "Metering",
                &[(0, "Average"), (1, "Center"), (5, "Face")],
            ),
            (
                "/antiFlicker",
                "Image",
                "Image",
                "Anti-Flicker",
                &[(1, "50"), (2, "60")],
            ),
            (
                "/hdr/mode",
                "Processing",
                "HDR",
                "Mode",
                &[(0, "Dark Room"), (1, "Bright Room")],
            ),
            (
                "/fieldOfViewActive",
                "Customize",
                "Camera",
                "Field of View",
                &[(0, "Wide"), (1, "Medium"), (2, "Narrow")],
            ),
            (
                "/mjpegQuality/mode",
                "Processing",
                "MJPEG Quality",
                "Mode",
                &[(5, "Performance"), (7, "Quality")],
            ),
        ] {
            if let Some(v) = c.pointer(path).and_then(Value::as_i64)
                && self.descriptor(tab, group, key).is_some()
            {
                if let Some((_, name)) = opts.iter().find(|(i, _)| *i == v) {
                    self.field(tab, group, key, Preference::Choice((*name).into()));
                } else {
                    self.skipped += 1;
                }
            }
        }
        if let Some(v) = c["autoExposure"]["compensation"].as_f64() {
            self.field(
                "Camera",
                "Exposure",
                "Compensation",
                Preference::Choice(format!("{v:.1}")),
            );
        }
    }
    fn camera(&mut self, d: &Value) {
        self.camera_options(d);
        let c = &d["camera"];
        let focus = if c["autoFocus"]["manualFocus"].is_null() {
            &c["cameraValue"]
        } else {
            &c["autoFocus"]["manualFocus"]
        };
        for (tab, group) in [("Customize", "Camera"), ("Camera", "Focus")] {
            if self.descriptor(tab, group, "Manual Focus").is_some() && !focus.is_null() {
                self.property(tab, group, "Manual Focus", focus);
            }
        }
        if let Some(mode @ ("auto" | "manual")) = c["cameraMode"].as_str() {
            self.field(
                "Customize",
                "Camera",
                "Auto Focus",
                Preference::Toggle(mode == "auto"),
            );
            if c["autoFocus"]["isEnabled"].is_null() {
                self.field(
                    "Camera",
                    "Focus",
                    "Auto Focus",
                    Preference::Toggle(mode == "auto"),
                );
            }
        }
        if c["cameraMode"].is_null()
            && self
                .descriptor("Customize", "Camera", "Auto Focus")
                .is_some()
        {
            self.copy_fields(
                c,
                "Customize",
                "Camera",
                &[("Auto Focus", "/autoFocus/isEnabled")],
            );
        }
        self.copy_fields(
            c,
            "Camera",
            "Focus",
            &[("Auto Focus", "/autoFocus/isEnabled")],
        );
        self.copy_fields(
            c,
            "Camera",
            "Exposure",
            &[("Auto Exposure", "/autoExposure/isEnabled")],
        );
        self.copy_fields(
            c,
            "Camera",
            "Pan & Tilt",
            &[("Preset", "/viewPresets/viewMode")],
        );
        self.copy_fields(
            c,
            "Processing",
            "Processing",
            &[
                ("Lens Distortion Compensation", "/ldc"),
                ("Low Light Compensation", "/lowLightCompensation"),
                ("2D Noise Reduction", "/dynamicNoiseReduction/state2D"),
                ("3D Noise Reduction", "/dynamicNoiseReduction/state3D"),
            ],
        );
        self.copy_fields(
            c,
            "Processing",
            "MJPEG Quality",
            &[
                ("Auto", "/mjpegQuality/autoQuality"),
                ("Quality", "/mjpegQuality/manualQuality"),
            ],
        );
        self.copy_fields(c, "Processing", "HDR", &[("Enabled", "/hdr/isEnabled")]);
        if let Some(index) = d["imageMode"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            && let Some(image) = d["image"].get(index)
        {
            for (section, label) in [("Image", "Preset"), ("Customize", "Image Preset")] {
                self.property(section, "Image", label, &image["name"]);
                self.copy_fields(
                    &image["dataSet"],
                    section,
                    "Image",
                    &[
                        ("Brightness", "/brightness"),
                        ("Contrast", "/contrast"),
                        ("Saturation", "/saturation"),
                        ("Auto White Balance", "/whiteBalance/isAuto"),
                        ("White Balance", "/whiteBalance/value"),
                    ],
                );
            }
        }
    }
}

impl Settings {
    fn system_lighting(&mut self, d: &Value) {
        use crate::catalog::system::{Field, Logo, banks::*};
        let mut banks = Banks {
            linked: d["brightness"]["isTwoMode"] == true,
            off_linked: d["switchOffLighting"]["isTwoMode"] == true,
            ..Default::default()
        };
        let n = |v: &Value| num::<u8>(v).ok();
        let mut found = false;
        for (source, tag) in [
            (Source::Shared, "twoMode"),
            (Source::Plugged, "plugged"),
            (Source::Battery, "battery"),
        ] {
            let bank = banks.at(source);
            let b = &d["brightness"][tag];
            if let Some(level @ 0..=100) = n(&b["value"]) {
                bank.lights.keyboard = Some(Brightness {
                    enabled: b["isEnabled"].as_bool().unwrap_or(true),
                    level,
                });
            } else if !b["value"].is_null() {
                self.skipped += 1;
            }
            if Field::Lid.supported(self.model) {
                let effect = &d["logoLighting"][tag]["effectId"];
                bank.lights.lid = n(effect).and_then(Logo::from_id);
                if !effect.is_null() && bank.lights.lid.is_none() {
                    self.skipped += 1;
                }
            }
            if Field::Vapor.supported(self.model) {
                let v = &d["vcLighting"][tag];
                bank.lights.vapor = v["isEnabled"].as_bool();
                if let Some(enabled) = v["isEnabledOnSleep"].as_bool() {
                    bank.lights.sleep = if source == Source::Plugged {
                        Some(Sleep {
                            mode: 1,
                            minutes: 0,
                        })
                    } else if enabled && v["isSleepDurationEnabled"] == true {
                        n(&v["enabledOnSleepDuration"])
                            .filter(|m| (1..=60).contains(m))
                            .map(|minutes| Sleep { mode: 2, minutes })
                    } else {
                        Some(Sleep {
                            mode: u8::from(enabled),
                            minutes: 0,
                        })
                    };
                    if bank.lights.sleep.is_none() {
                        self.skipped += 1;
                    }
                }
            }
            let off = &d["switchOffLighting"][tag];
            bank.off.display = off["isDisplayOn"] == true;
            if off["isIdleEnabled"] == true {
                bank.off.idle = n(&off["idleMinutes"]).filter(|m| (1..=60).contains(m));
                if bank.off.idle.is_none() {
                    self.skipped += 1;
                }
            }
            if off["isLowBatteryPercent"] == true && source != Source::Plugged {
                bank.off.low = n(&off["lowBatteryPercent"]).filter(|m| (10..=50).contains(m));
                if bank.off.low.is_none() {
                    self.skipped += 1;
                }
            }
            found |= *bank != Bank::default() || off.is_object();
        }
        if found && banks.validate(self.model).is_ok() {
            self.local
                .insert(key(), Preference::SystemLighting(Box::new(banks)));
        }
    }
}

impl Settings {
    fn system_performance(&mut self, d: &Value) {
        use crate::catalog::system::cooling::{
            modes,
            profile::{Control, Curve, Plan, Point, Sensor, Tuning, factory, key},
        };
        fn points(data: &Value) -> Option<Vec<Point>> {
            let data = data.as_array().filter(|a| (2..=20).contains(&a.len()))?;
            data.iter()
                .map(|v| {
                    Some(Point {
                        c: num(&v["temperature"]).ok()?,
                        cpu: num(&v["cpuFanSpeedValue"]).ok()?,
                        gpu: num(&v["gpuFanSpeedValue"]).ok()?,
                    })
                })
                .collect()
        }
        fn curve(v: &Value) -> Option<Curve> {
            let source = if v["useBothTemperatures"] == true {
                Sensor::Both
            } else {
                match v["activeTemperatureMode"].as_str()? {
                    "cpu" => Sensor::Cpu,
                    "gpu" => Sensor::Gpu,
                    _ => return None,
                }
            };
            let c = Curve {
                source,
                cpu: points(&v["cpu"])?,
                gpu: points(&v["gpu"])?,
            };
            c.validate().ok()?;
            Some(c)
        }
        let mut plan = Plan::default();
        let mut valid = false;
        for (battery, name) in [(false, "plugged"), (true, "battery")] {
            let values = &d[name];
            let Some(selected) = values["mode"].as_str() else {
                continue;
            };
            let bank = plan.at(battery);
            let mut found = false;
            for m in modes(self.model)
                .iter()
                .filter(|m| m.shown(battery) && !m.pad)
            {
                let field = match m.name {
                    "Balanced" => "balanced",
                    "Gaming" => "gaming",
                    "Creator" => "creator",
                    "Low Power" => "lowPower",
                    "Battery Saver" => "batterySaver",
                    "Performance" => "maximumPower",
                    "Custom" => "custom",
                    "Silent" => "silent",
                    "Turbo" => "turbo",
                    _ => continue,
                };
                let code = m.code(false);
                if field == selected {
                    bank.mode = code;
                    found = true;
                    valid = true;
                }
                let v = &values[field];
                if !v.is_object() {
                    continue;
                }
                let mut t = Tuning::default();
                if m.levels && (v["cpu"].is_number() || v["gpu"].is_number()) {
                    if let (Ok(a), Ok(b)) = (num::<u8>(&v["cpu"]), num::<u8>(&v["gpu"]))
                        && m.allows_levels([a, b])
                    {
                        t.levels = Some([a, b]);
                    } else {
                        self.skipped += 1;
                    }
                }
                if !battery && m.fixed {
                    t.fixed = num::<u16>(&v["manualFanSpeed"])
                        .ok()
                        .filter(|&n| (100..=25400).contains(&n) && n % 100 == 0);
                    if factory(self.model, code).is_some() && v["smartFanCurve"].is_object() {
                        t.curve = curve(&v["smartFanCurve"]);
                        if t.curve.is_none() {
                            self.skipped += 1;
                        }
                    }
                    match v["active"].as_str() {
                        Some("auto") | None => {}
                        Some("manual") if t.fixed.is_some() => t.control = Control::Fixed,
                        Some("smartFanCurve") if t.curve.is_some() => t.control = Control::Curve,
                        _ => self.skipped += 1,
                    }
                }
                if t != Tuning::default() {
                    bank.settings.insert(code, t);
                }
            }
            if !found {
                self.skipped += 1;
            }
        }
        if valid && plan.validate(self.model).is_ok() {
            self.local
                .insert(key(), Preference::Cooling(Box::new(plan)));
        }
    }
}
