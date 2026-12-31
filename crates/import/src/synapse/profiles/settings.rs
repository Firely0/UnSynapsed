//! Import settings only for observed catalog profile schemas. These are local
//! drafts. The usual controls still require a fresh device read and confirmation.
use super::*;
use crate::{
    catalog::{Control, PRODUCTS, Value as Setting},
    panels,
    product::{Preference, Preferences, Profiles, StageOptions, preference_key},
};

#[cfg(test)]
const RECEIVER: u16 = 0x00a8;
mod audio;
mod headset;
pub(super) use headset::audio_mapping;
mod devices;
mod dsp;
mod emote;
pub(super) use emote::emote_reference;
mod fans;
mod hue;
mod lighting_ports;
mod pad;
mod power;
pub(super) use power::{ON as POLLING_ON, polling_state};
mod surfaces;
mod switches;
pub(super) use switches::dynamic;
#[cfg(test)]
mod tests;
pub(super) use devices::supported;

#[derive(Default)]
pub(super) struct Settings {
    connections: BTreeMap<u16, BTreeMap<String, Setting>>,
    model: u16,
    axes: BTreeMap<u16, StageOptions>,
    pub(super) local: Preferences,
    pub(super) skipped: usize,
    pub(super) empty_headset_gestures: bool,
}

impl Settings {
    // Shared by the actual import and the read-only explanation. Assignment
    // resolution, macro dependencies and library merging happen separately.
    pub(super) fn draft(
        p: &Product,
        data: &Value,
        map: Option<&Value>,
    ) -> (Self, Option<crate::product::boss::Action>, bool) {
        use crate::product::boss;
        let mut settings = Self::read(p, data);
        let boss_action = (p.model == boss::MODEL)
            .then(|| boss::Action::from_id(data["bossKey"].as_u64().unwrap_or(0)))
            .flatten();
        if let Some(act) = boss_action
            && data.get("bossKey").is_some()
        {
            settings
                .local
                .insert(boss::Action::key(), Preference::Choice(act.label().into()));
        }
        let switches = settings.switches(p, data, map);
        let customized = (p.family == "Keypad" && settings.keypad(data, map)) || switches;
        (settings, boss_action, customized)
    }

    pub(super) fn retains_more_than(&self, reduced: &Self) -> bool {
        self.connections.iter().any(|(pid, fields)| {
            fields.iter().any(|(key, value)| {
                reduced.connections.get(pid).and_then(|f| f.get(key)) != Some(value)
            })
        }) || self
            .local
            .iter()
            .any(|(k, v)| reduced.local.get(k) != Some(v))
            || self
                .axes
                .iter()
                .any(|(pid, value)| reduced.axes.get(pid) != Some(value))
    }

    // Preserve a chosen game, never import Synapse's transient isEnabled.
    pub(super) fn turn(
        &mut self,
        p: &crate::catalog::Product,
        id: &str,
        shift: bool,
        data: &Value,
    ) -> Option<crate::product::Assignment> {
        use crate::catalog::turn::{self, Game, Program};
        if !turn::eligible(p, id, shift) {
            return None;
        }
        let mut binding = Binding::new(ActionKind::Perfect180);
        binding.mods = match data["direction"].as_str()? {
            "right" => 0,
            "left" => 1,
            _ => return None,
        };
        binding.value = num::<u16>(&data["reportCount"]).ok()?;
        binding.encode().ok()?;
        let program = data["gameId"].as_str()?;
        let program = match data.get("isCustom") {
            Some(Value::Bool(true)) => {
                let path = std::path::PathBuf::from(program);
                if path.is_absolute() {
                    Program::File(path)
                } else {
                    Program::Name(program.rsplit(['\\', '/']).next()?.to_owned())
                }
            }
            None | Some(Value::Bool(false)) => Program::Preset(program.into()),
            _ => return None,
        };
        let game = Game {
            program,
            approved_for: None,
        };
        if !game.valid() {
            return None;
        }
        self.local
            .insert(Game::field(id, shift), Preference::Turn(game));
        Some(crate::product::Assignment {
            binding,
            name: None,
        })
    }
}
fn pair(d: &Value, model: u16, max: u16) -> Option<[u16; 2]> {
    let axis = |lower: &str, upper: &str| {
        let value = match (d.get(lower), d.get(upper)) {
            (Some(n), None) | (None, Some(n)) => n,
            (Some(n), Some(m)) if n == m => n,
            _ => return None,
        };
        num::<u16>(value).ok().filter(|v| (100..=max).contains(v))
    };
    let xy = [axis("x", "X")?, axis("y", "Y")?];
    let spec = panels::sensitivity(model)?;
    let step = spec.input_step.map(i32::from).unwrap_or(spec.step);
    (step > 0
        && (spec.xy != Some(false) || xy[0] == xy[1])
        && xy
            .into_iter()
            .map(i32::from)
            .all(|n| (spec.min..=spec.max).contains(&n) && (n - spec.min) % step == 0))
    .then_some(xy)
}

fn stages(table: &Value, model: u16, max: u16) -> Option<(Setting, Setting)> {
    let count = num::<u8>(&table["count"])
        .ok()
        .filter(|v| (1..=5).contains(v))?;
    let active = num::<u8>(&table["active"])
        .ok()
        .filter(|v| (1..=count).contains(v))?;
    let mut dpi = [[0; 2]; 5];
    let rows = table["stages"].as_array()?;
    for (i, slot) in dpi.iter_mut().take(usize::from(count)).enumerate() {
        *slot = pair(rows.get(i)?, model, max)?;
    }
    let [x, y] = dpi[usize::from(active - 1)];
    Some((Setting::Stages { active, count, dpi }, Setting::Dpi(x, y)))
}

impl Settings {
    /// Direction mode belongs to the profile. On the analog keypad output
    /// and orientation belong to each keymap. Older saves put them at root.
    /// Return whether this map has a custom setting of its own.
    pub(super) fn keypad(&mut self, d: &Value, map: Option<&Value>) -> bool {
        use crate::catalog::onboard::{inputs, joystick};
        let analog = self.model == joystick::PID;
        if let Some(value) = d.get("directionMode").filter(|v| !v.is_null()) {
            let mode = match value.as_u64() {
                Some(1) => Some("4-Way"),
                Some(2) => Some("8-Way"),
                Some(3) if analog => Some("True Analog"),
                _ => None,
            };
            if let Some(label) = mode {
                let value = Preference::Choice(label.into());
                if analog {
                    self.field("Customize", "Thumbstick Input Mode", "Mode", value);
                } else {
                    self.local.insert(inputs::direction_key(), value);
                }
            } else {
                self.skipped += 1;
            }
        }
        if !analog {
            return false;
        }
        let mut custom = false;
        for (key, label, normal, alternate, first, second) in [
            (
                "thumbstickOutput",
                "Stick Assignment",
                "right",
                "left",
                "Right Stick",
                "Left Stick",
            ),
            (
                "thumbstickOrientation",
                "Orientation",
                "normal",
                "rotated",
                "Normal",
                "Rotated",
            ),
        ] {
            let own = map.and_then(|m| m.get(key)).filter(|v| !v.is_null());
            let Some(raw) = own.or_else(|| d.get(key)).filter(|v| !v.is_null()) else {
                continue;
            };
            let option = match raw.as_str() {
                Some(s) if s == normal => first,
                Some(s) if s == alternate => second,
                _ => {
                    self.skipped += 1;
                    continue;
                }
            };
            custom |= own.is_some() && raw != d[key].as_str().unwrap_or(normal);
            self.field(
                "Customize",
                "Thumbstick Mapping",
                label,
                Preference::Choice(option.into()),
            );
        }
        custom
    }

    // Preference keys match the native model cards. Confirm the exact field
    // and limits still exist before persisting anything under a UI label.
    fn field(&mut self, section: &str, title: &str, label: &str, value: Preference) {
        let Some(f) = self.descriptor(section, title, label) else {
            return;
        };
        let valid = match (&value, f.kind.as_str()) {
            (Preference::Toggle(_), "toggle") => true,
            (Preference::Choice(s), "choice") => f.options.contains(s),
            (Preference::Number(n), "range") => {
                (f.min..=f.max).contains(n) && f.step > 0 && (*n - f.min) % f.step == 0
            }
            _ => false,
        };
        if valid {
            let title = if title == "Gaming Mode"
                && PRODUCTS[&self.model]
                    .controls
                    .contains(&Control::GameMode { live: false })
            {
                "Gaming mode"
            } else {
                title
            };
            self.local
                .insert(crate::product::preference_key(section, title, label), value);
        } else {
            self.skipped += 1;
        }
    }

    fn descriptor(
        &self,
        section: &str,
        title: &str,
        label: &str,
    ) -> Option<&'static panels::Field> {
        panels::for_tab(self.model, section)
            .iter()
            .find(|p| p.title == title)?
            .fields
            .iter()
            .find(|f| f.label == label)
    }

    pub(super) fn read(p: &Product, d: &Value) -> Self {
        let mut out = Self {
            model: p.model,
            ..Default::default()
        };
        if p.dedicated()
            || !PRODUCTS
                .get(&p.model)
                .is_some_and(|main| main.variant == "Main" && !main.dedicated())
        {
            return out;
        }
        if p.model == crate::product::hue::MODEL {
            out.hue(d);
            return out;
        }
        if p.model == crate::catalog::emote::PID {
            out.emote_references(d);
            return out;
        }
        out.lighting_ports(d);
        if crate::catalog::levels::surround::supported(p.pid)
            && let Some(combo) = d.get("comboMode")
        {
            out.speakers(combo);
        }
        if let Ok(rate) = num::<u32>(&d["samplingRate"])
            && crate::catalog::levels::rates::rates(p.pid).contains(&rate)
        {
            out.field(
                "Mic",
                "Microphone",
                "Sampling Rate",
                Preference::Choice(crate::catalog::levels::rates::choice(p.pid, rate)),
            );
        }
        let timers = PRODUCTS[&p.model]
            .controls
            .iter()
            .any(|c| matches!(c, Control::Timer(..)));
        if timers {
            out.timer_fields(d);
        }
        if p.family == "Mouse" {
            out.common(d);
            out.motion(d);
            out.effects(d);
            out.hardware(d);
        } else {
            out.other(p, d);
            if p.family == "Audio" {
                out.headset_functions(p, d);
            }
        }
        if p.family != "Mouse" || timers {
            // Retain the model fields for other platforms and connections
            // where the corresponding hardware control may be unavailable.
            for device in PRODUCTS.values().filter(|q| q.model == p.model) {
                for (key, value) in device.profile_values(&out.local) {
                    out.connections
                        .entry(device.pid)
                        .or_default()
                        .insert(key.into(), value);
                }
            }
        }
        out.microphone_dsp(d);
        out
    }

    fn common(&mut self, d: &Value) {
        let table = &d["dpiStages"];
        let idle = &d["switchOffLighting"];
        if crate::catalog::two_way_dpi(self.model)
            && let Some(on) = table["enable"].as_bool()
        {
            // Pro Click's legacy Basic/Advanced firmware flag now feeds the
            // shared Sensitivity Stages toggle in the product page.
            self.field(
                "Performance",
                "Sensitivity",
                "Sensitivity Stages",
                Preference::Toggle(on),
            );
        }
        let scroll = &d["scrollWheelStages"];
        if self.model == NAGA_V2 && !scroll["scrollWheelStages"].is_null() {
            if let Some(wheel) = crate::wheel::import(scroll) {
                self.local.insert(crate::wheel::key(), wheel);
            } else {
                self.skipped += 1;
            }
        }
        // A global brightness control does not identify a specific LED zone.
        // Likewise the wheel switches here are preferences, not V3 commands.
        for (section, title, label, v) in [
            (
                "Performance",
                "Sensitivity",
                "Sensitivity Stages",
                &table["enable"],
            ),
            (
                "Lighting",
                "Brightness",
                "Enabled",
                &d["brightness"]["isEnabled"],
            ),
            (
                "Lighting",
                "Switch Off Lighting",
                "Display Off",
                &idle["isDisplayOn"],
            ),
            (
                "Lighting",
                "Switch Off Lighting",
                "Idle",
                &idle["isIdleEnabled"],
            ),
            (
                "Scrolling",
                "Scroll Options",
                "Scroll Acceleration",
                &scroll["scrollAccelerationEnabled"],
            ),
            (
                "Scrolling",
                "Scroll Options",
                "Browser Detection",
                &scroll["browsingModeEnabled"],
            ),
        ] {
            if let Some(on) = v.as_bool() {
                self.field(section, title, label, Preference::Toggle(on));
            } else if !v.is_null() {
                self.skipped += 1;
            }
        }
        for (title, label, v) in [
            ("Brightness", "Brightness", &d["brightness"]["value"]),
            ("Switch Off Lighting", "Idle Timeout", &idle["idleMinutes"]),
        ] {
            if let Ok(n) = num::<i32>(v) {
                self.field("Lighting", title, label, Preference::Number(n));
            } else if !v.is_null() {
                self.skipped += 1;
            }
        }
    }

    fn motion(&mut self, d: &Value) {
        let wheel = &d["scrollWheel"];
        let dim = &d["smartDimming"];
        for (section, title, label, v) in [
            ("Lighting", "Smart Dimming", "Enabled", &dim["isEnabled"]),
            (
                "Customize",
                "Scroll Wheel",
                "Scroll Acceleration",
                &wheel["accelerationEnabled"],
            ),
            (
                "Customize",
                "Scroll Wheel",
                "Smart-Reel",
                &wheel["smartReelEnabled"],
            ),
        ] {
            if let Some(on) = v.as_bool() {
                self.field(section, title, label, Preference::Toggle(on));
            } else if !v.is_null() {
                self.skipped += 1;
            }
        }
        if let Some(value) = dim["value"].as_u64() {
            self.field(
                "Lighting",
                "Smart Dimming",
                "Dimming",
                Preference::Choice(format!("{value}%")),
            );
        }
        for (label, value) in [
            ("Acceleration Level", &wheel["accelerationLevel"]),
            ("Smart-Reel Speed", &wheel["smartReelLevel"]),
        ] {
            if let Ok(n) = num::<i32>(value) {
                self.field("Customize", "Scroll Wheel", label, Preference::Number(n));
            } else if !value.is_null() {
                self.skipped += 1;
            }
        }
        if let Some(m) = wheel["scrollMode"].as_str() {
            let name = match m {
                "Tactile" => "Tactile",
                "FreeSpin" => "Free-Spin",
                "PrecisionTactile" | "MicroTactile" => "Precision Tactile",
                _ => "",
            };
            self.field(
                "Customize",
                "Scroll Wheel",
                "Scrolling Mode",
                Preference::Choice(name.into()),
            );
        }
        if let Some(disabled) = wheel["disabledModes"].as_array() {
            for (mode, label) in [
                ("Tactile", "Disable Tactile"),
                ("FreeSpin", "Disable Free-Spin"),
                ("MicroTactile", "Disable Precision Tactile"),
            ] {
                let off = disabled
                    .iter()
                    .any(|v| v == mode || (mode == "MicroTactile" && v == "PrecisionTactile"));
                self.field("Customize", "Scroll Wheel", label, Preference::Toggle(off));
            }
        }
    }

    fn effects(&mut self, d: &Value) {
        let tab = if self.model == 3929 {
            "Customize"
        } else {
            "Lighting"
        };
        let effect = &d["quickEffects"]["selectedEffectId"];
        let choice = match effect.as_u64() {
            Some(0) => Some("None"),
            Some(1) => Some("Static"),
            Some(2) => Some("Breathing"),
            Some(3) => Some("Spectrum Cycling"),
            Some(4) => Some("Wave"),
            Some(5) => Some("Reactive"),
            Some(6) => Some("Ripple"),
            Some(7) => Some("Starlight"),
            Some(8) => Some("Fire"),
            Some(11) => Some("Ambient"),
            Some(12) => Some("Audio Meter"),
            Some(13) => Some("Wheel"),
            Some(14) => Some("Battery Level"),
            Some(17) => Some("Radiate"),
            Some(19) => Some("Tidal"),
            _ => None,
        };
        if let Some(s) = choice {
            self.field(tab, "Effects", "Quick Effect", Preference::Choice(s.into()));
            if self
                .local
                .contains_key(&preference_key(tab, "Effects", "Quick Effect"))
            {
                let setting = &d["quickEffects"]["selectedEffectSetting"];
                let colors = match s {
                    "Static" | "Reactive" | "Ripple" => 1,
                    "Breathing" | "Starlight" => 2,
                    _ => 0,
                };
                for (label, field) in [("Color", "color1"), ("Second Color", "color2")]
                    .into_iter()
                    .take(colors)
                {
                    let raw = &setting[field];
                    if let Ok(rgb) = effects::color(raw) {
                        self.local.insert(
                            preference_key(tab, "Effects", label),
                            Preference::Color(rgb),
                        );
                    } else if !raw.is_null() && raw != "no-color" {
                        self.skipped += 1;
                    }
                }
                let option = |label: &str| preference_key(tab, "Effects", label);
                if matches!(s, "Breathing" | "Starlight") {
                    let mode = if setting["isRandom"] == true {
                        "Random"
                    } else if self.local.contains_key(&option("Second Color")) {
                        "Two colors"
                    } else {
                        "One color"
                    };
                    self.local
                        .insert(option("Color Mode"), Preference::Choice(mode.into()));
                }
                // Direction is a profile enum. Wave speed uses a numbered
                // step in older exports and a rate in hardware effect pages.
                let mut copy_number = |property: &str, label: &str, parse: fn(u8) -> Option<u8>| {
                    let Some(raw) = setting.get(property).filter(|v| !v.is_null()) else {
                        return;
                    };
                    if let Some(v) = num::<u8>(raw).ok().and_then(parse) {
                        self.local
                            .insert(option(label), Preference::Number(i32::from(v)));
                    } else {
                        self.skipped += 1;
                    }
                };
                match s {
                    "Starlight" | "Reactive" => {
                        copy_number("duration", "Duration", |n| matches!(n, 1..=3).then_some(n))
                    }
                    "Breathing" | "Spectrum Cycling" => copy_number(
                        "speed",
                        if s == "Breathing" {
                            "Breathing Speed"
                        } else {
                            "Spectrum Speed"
                        },
                        |n| (n <= 3).then_some(n),
                    ),
                    "Wave" => {
                        copy_number("direction", "Wave Direction", |n| {
                            matches!(n, 1..=8 | 11 | 12).then_some(n)
                        });
                        copy_number("speed", "Wave Rate", |n| match n {
                            1..=5 => Some([75, 55, 40, 25, 15][n as usize - 1]),
                            15 | 16 | 25 | 33 | 40 | 55 | 75 => Some(n),
                            _ => None,
                        });
                    }
                    "Wheel" => copy_number("direction", "Wheel Direction", |n| {
                        matches!(n, 1 | 2).then_some(n)
                    }),
                    _ => {}
                }
            }
        } else if !effect.is_null() {
            self.skipped += 1;
        }
    }

    // Remember both modes, including the inactive one. Only the explicitly
    // selected and validated mode belongs in the transport's hardware draft.
    fn tracking(&mut self, sensor: &Value) -> Option<Setting> {
        use crate::catalog::calibration::Distances;

        if sensor.is_null() {
            return None;
        }
        use crate::catalog::calibration::Family;
        // These two views encode the toggle in liftOffDistance while
        // trackingDistance stays fixed at two for both UI choices.
        if matches!(self.model, 131 | 185) {
            let choices = if self.model == 131 {
                ["1mm", "2mm"]
            } else {
                ["Low", "High"]
            };
            match num::<u8>(&sensor["liftOffDistance"]) {
                Ok(v @ 2..=3) => self.field(
                    "Calibration",
                    "Smart Tracking",
                    "Tracking Distance",
                    Preference::Choice(choices[usize::from(v - 2)].into()),
                ),
                _ => self.skipped += 1,
            }
            // On the two-position UI the label uses liftOffDistance, but
            // the fixed-height encoder sends trackingDistance in mode 1.
            // Keep the original label and import the actual sensor setting.
            if self.model == 131 && sensor["isAsymmetric"].as_bool() == Some(false) {
                return num::<u8>(&sensor["trackingDistance"])
                    .ok()
                    .filter(|n| (1..=3).contains(n))
                    .map(|n| Setting::Tracking(Distances::Standard(n)));
            }
            return None;
        }
        let family = Family::model(self.model);
        let allow_pair = family.is_some_and(|f| f.maximum().is_some());
        let mode = match sensor["isAsymmetric"].as_bool() {
            Some(on) if allow_pair => {
                self.field(
                    "Calibration",
                    "Smart Tracking",
                    "Asymmetric Cut-Off",
                    Preference::Toggle(on),
                );
                Some(on)
            }
            Some(true) => {
                self.skipped += 1;
                None
            }
            _ if !allow_pair => Some(false),
            _ => {
                self.skipped += 1;
                None
            }
        };
        let labels = family.unwrap_or(Family::Standard).levels();
        let standard = num::<u8>(&sensor["trackingDistance"])
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| labels.get(usize::from(i)))
            .map(|&(level, label)| {
                self.field(
                    "Calibration",
                    "Smart Tracking",
                    "Tracking Distance",
                    Preference::Choice(label.into()),
                );
                level
            });
        let family = family?;
        if standard.is_none() && (mode == Some(false) || !sensor["trackingDistance"].is_null()) {
            self.skipped += 1;
        }
        if !allow_pair {
            return mode.and_then(|_| standard.map(|n| Setting::Tracking(Distances::Standard(n))));
        }
        let lift = &sensor["liftOffDistance"];
        let land = &sensor["landingDistance"];
        let pair = match (num::<u8>(lift), num::<u8>(land)) {
            (Ok(lift), Ok(land)) if family.supports(Distances::Asymmetric { lift, land }) => {
                for (label, value) in [("Lift-Off Distance", lift), ("Landing Distance", land)] {
                    self.local.insert(
                        preference_key("Calibration", "Smart Tracking", label),
                        Preference::Number(i32::from(value)),
                    );
                }
                Some(Distances::Asymmetric { lift, land })
            }
            _ => {
                if mode == Some(true) || !lift.is_null() || !land.is_null() {
                    self.skipped += 1;
                }
                None
            }
        };
        let selected = if mode? {
            pair
        } else {
            standard.map(Distances::Standard)
        };
        selected.map(Setting::Tracking)
    }

    fn hardware(&mut self, d: &Value) {
        let (tracking, surface) = self.calibration(&d["calibration"]);
        let wheel = &d["scrollWheel"];
        let table = &d["dpiStages"];
        // The Atheris edits the low-battery LED percentage. Other mice
        // can have a separate lowBatteryEffects value alongside lowPowerMode.
        let threshold = if self.model == 0x62 && d.get("lowBatteryEffects").is_some() {
            &d["lowBatteryEffects"]
        } else {
            &d["lowPowerMode"]
        };
        // The primary profile carries both rates. Never copy one transport's
        // polling rate to another or manufacture a BLE hardware control.
        let mut game_rate = false;
        for product in PRODUCTS.values().filter(|q| {
            q.model == self.model
                && q.family == "Mouse"
                && !q.dedicated()
                && matches!(q.variant, "Main" | "Receiver")
        }) {
            let pid = product.pid;
            // A radio-only mouse can have both fields in the same record.
            // Older records for its one connection only supplied pollingRate.
            let rate_key = if product.variant == "Receiver"
                || product.mouse_receiver() && d.get("pollingRateWireless").is_some()
            {
                "pollingRateWireless"
            } else {
                "pollingRate"
            };
            let game_key = if product.mouse_receiver() {
                "wireless"
            } else {
                "wired"
            };
            for &c in &product.controls {
                // Keep a HyperPolling rate in the local draft. The worker
                // separately verifies the receiver and firmware before SET.
                let saved_rate = |hz| {
                    c.rates_for(pid).contains(&hz) || crate::catalog::polling::saved_rate(pid, hz)
                };
                let local_levels = crate::catalog::local_stages(pid);
                if let Control::Stages { max, .. } | Control::Dpi { max, .. } = c
                    && (matches!(c, Control::Stages { .. }) || local_levels)
                    && let Some((Setting::Stages { active, count, dpi }, _)) =
                        stages(table, self.model, max)
                {
                    let mut options = StageOptions {
                        split: split_axes(table, usize::from(count)),
                        ..Default::default()
                    };
                    if table["enable"] == false && !crate::catalog::two_way_dpi(pid) {
                        options.active = usize::from(active - 1);
                        options.disabled = dpi[..usize::from(count)].to_vec();
                    } else if local_levels && table["enable"] == true && count > 1 {
                        options.active = usize::from(active - 1);
                        options.local = dpi[..usize::from(count)].to_vec();
                    }
                    if options != StageOptions::default() {
                        self.axes.insert(pid, options);
                    }
                }
                if matches!(
                    c,
                    Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. }
                ) && product.switching()
                    && let Some(rate) = d["inGamePollingRate"].get(game_key)
                {
                    if let Ok(rate) = num::<u16>(rate)
                        && saved_rate(rate)
                    {
                        self.local.insert(
                            crate::catalog::polling::preference(pid),
                            Preference::Number(i32::from(rate)),
                        );
                        game_rate = true;
                    } else {
                        self.skipped += 1;
                    }
                }
                let next = match c {
                    Control::Rotation if !d["rotation"].is_null() => {
                        let r = &d["rotation"];
                        r["isEnabled"]
                            .as_bool()
                            .zip(r["value"].as_i64())
                            .filter(|(_, v)| (-44..=44).contains(v))
                            .map(|(on, v)| Setting::Rotation(on, v as i8))
                    }
                    Control::Dynamic if !d["dynamicSensitivity"].is_null() => {
                        crate::catalog::advanced::imported(&d["dynamicSensitivity"])
                            .map(Setting::Dynamic)
                    }
                    Control::Tracking if tracking.is_some() => tracking,
                    Control::Surface => surface,
                    Control::SurfaceTracking if surface.is_some() => surface,
                    Control::SurfaceTracking
                        if d["calibration"]["calibrationTrackingMode"].is_boolean() =>
                    {
                        let cal = &d["calibration"];
                        if cal["calibrationTrackingMode"] == false
                            || cal["selectedProfile"]["type"] == "default"
                        {
                            Some(Setting::SurfaceTracking(None))
                        } else {
                            num::<u8>(&cal["liftOffRangeValue"])
                                .ok()
                                .filter(|n| (1..=10).contains(n))
                                .map(|n| Setting::SurfaceTracking(Some(n)))
                        }
                    }
                    Control::Dpi { max, .. }
                        if table["enable"] == true
                            || (crate::catalog::two_way_dpi(pid)
                                && table["enable"] == false
                                && table["stages"].is_array()) =>
                    {
                        stages(table, self.model, max).map(|(_, current)| current)
                    }
                    Control::Dpi { max, .. }
                        if (table["enable"] == false || table.is_null()) && !d["dpi"].is_null() =>
                    {
                        pair(&d["dpi"], self.model, max).map(|[x, y]| Setting::Dpi(x, y))
                    }
                    Control::Stages { max, .. }
                        if table["enable"] == true
                            || (crate::catalog::two_way_dpi(pid)
                                && table["enable"] == false
                                && table["stages"].is_array()) =>
                    {
                        stages(table, self.model, max).map(|(stages, _)| stages)
                    }
                    Control::Stages { max, .. }
                        if table["enable"] == false
                            && crate::catalog::can_resize_stages(pid)
                            && !d["dpi"].is_null() =>
                    {
                        pair(&d["dpi"], self.model, max).map(|xy| {
                            let mut dpi = [[0; 2]; 5];
                            dpi[0] = xy;
                            Setting::Stages {
                                active: 1,
                                count: 1,
                                dpi,
                            }
                        })
                    }
                    Control::Scroll(field) => {
                        if let Some(v) = field.preference(&self.local) {
                            Some(v)
                        } else {
                            continue;
                        }
                    }
                    Control::FreeSpin if !wheel["scrollMode"].is_null() => {
                        match wheel["scrollMode"].as_str() {
                            Some("Tactile") => Some(Setting::Toggle(false)),
                            Some("FreeSpin") => Some(Setting::Toggle(true)),
                            _ => None,
                        }
                    }
                    Control::Acceleration if !wheel["accelerationEnabled"].is_null() => {
                        wheel["accelerationEnabled"].as_bool().map(Setting::Toggle)
                    }
                    Control::SmartReel if !wheel["smartReelEnabled"].is_null() => {
                        wheel["smartReelEnabled"].as_bool().map(Setting::Toggle)
                    }
                    Control::Polling(_)
                    | Control::ProfilePolling(_)
                    | Control::FastPolling { .. }
                        if !d[rate_key].is_null() =>
                    {
                        num::<u16>(&d[rate_key])
                            .ok()
                            .filter(|v| saved_rate(*v))
                            .map(Setting::Polling)
                    }
                    Control::Sleep(_) if !d["powerSavingValue"].is_null() => {
                        num::<u16>(&d["powerSavingValue"])
                            .ok()
                            .and_then(|n| crate::catalog::sleep_seconds(pid, n))
                            .map(Setting::Sleep)
                    }
                    Control::DischargeCurve if !d["batteryType"].is_null() => {
                        num::<u8>(&d["batteryType"])
                            .ok()
                            .and_then(crate::catalog::power::Chemistry::from_curve)
                            .map(Setting::Chemistry)
                    }
                    Control::FluxIndicator(zone) if !d["powerIndicator"].is_null() => {
                        let key = if zone == 22 {
                            "isMatIndicatorOn"
                        } else {
                            "isMouseIndicatorOn"
                        };
                        d["powerIndicator"][key].as_bool().map(Setting::Toggle)
                    }
                    Control::FluxColor if !d["powerIndicator"]["color"].is_null() => {
                        effects::color(&d["powerIndicator"]["color"])
                            .ok()
                            .map(|rgb| Setting::Effect(1, rgb))
                    }
                    Control::Indicator(_) if !d["indicatorLedStatus"].is_null() => {
                        num::<u8>(&d["indicatorLedStatus"])
                            .ok()
                            .filter(|n| (1..=3).contains(n))
                            .map(Setting::Indicator)
                    }
                    Control::Threshold(_) if !threshold.is_null() => num::<u16>(threshold)
                        .ok()
                        .and_then(|n| crate::catalog::threshold_raw(pid, n))
                        .map(Setting::Threshold),
                    _ => continue,
                };
                if let Some(value) = next {
                    self.connections
                        .entry(pid)
                        .or_default()
                        .insert(c.label().into(), value);
                } else {
                    self.skipped += 1;
                }
            }
        }
        if game_rate {
            self.retain_polling_state(d);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.local.is_empty() && self.connections.is_empty() && self.axes.is_empty()
    }

    // Backfill a legacy button-only import under its original name. Any edited
    // value is a collision: keep it untouched and find a numbered copy.
    pub(super) fn matches_map(&self, profiles: &Profiles, name: &str) -> bool {
        use crate::product::keymaps::FIELD;
        profiles.settings.get(name).map_or_else(
            || self.connections.is_empty(),
            |values| values == &self.connections,
        ) && profiles
            .stage_options
            .get(name)
            .map_or_else(|| self.axes.is_empty(), |values| values == &self.axes)
            && profiles.preferences.get(name).is_some_and(|values| {
                values.contains_key(FIELD)
                    && values.len() == self.local.len() + 1
                    && self.local.iter().all(|(k, v)| values.get(k) == Some(v))
            })
    }

    #[cfg(test)]
    pub(super) fn merge(
        self,
        profiles: &mut Profiles,
        base: &str,
        layers: Layers,
    ) -> (String, bool, usize, usize) {
        self.merge_with(profiles, base, layers, &Names::default(), |_| true)
    }

    pub(super) fn merge_with(
        self,
        profiles: &mut Profiles,
        base: &str,
        layers: Layers,
        names: &Names,
        compatible: impl Fn(&str) -> bool,
    ) -> (String, bool, usize, usize) {
        let mut candidates = names.candidates(base, base);
        let (name, added) = loop {
            let name = candidates.next().expect("unbounded numbered names");
            let old = profiles.settings.get(&name);
            let local = profiles.preferences.get(&name);
            let axes = profiles.stage_options.get(&name);
            match profiles.entries.get(&name) {
                None if old.is_none() && local.is_none() && axes.is_none() => break (name, true),
                Some(current)
                    if *current == layers
                        && compatible(&name)
                        && self.local.get(crate::product::keymaps::FIELD)
                            == local.and_then(|m| m.get(crate::product::keymaps::FIELD)) =>
                {
                    // New importers can fill fields earlier versions did not know
                    // about, but a change to any saved value creates a new copy.
                    // A portable export can omit shared device fields (e.g.
                    // surface calibration). Missing values are not edits.
                    if self.connections.iter().all(|(pid, values)| {
                        values.iter().all(|(key, v)| {
                            old.and_then(|m| m.get(pid)).and_then(|m| m.get(key)) == Some(v)
                        })
                    }) && self
                        .local
                        .iter()
                        .all(|(key, v)| local.and_then(|m| m.get(key)) == Some(v))
                        && self
                            .axes
                            .iter()
                            .all(|(pid, v)| axes.and_then(|m| m.get(pid)) == Some(v))
                    {
                        return (name, false, 0, 0);
                    }
                    if old.is_none_or(|map| {
                        map.iter().all(|(pid, values)| {
                            self.connections.get(pid).is_some_and(|ours| {
                                values.iter().all(|(key, v)| ours.get(key) == Some(v))
                            })
                        })
                    }) && local
                        .is_none_or(|map| map.iter().all(|(key, v)| self.local.get(key) == Some(v)))
                        && axes.is_none_or(|map| {
                            map.iter().all(|(pid, v)| self.axes.get(pid) == Some(v))
                        })
                    {
                        break (name, false);
                    }
                }
                _ => {}
            }
        };
        if added {
            profiles.entries.insert(name.clone(), layers);
        }
        let hardware = self.connections.values().map(BTreeMap::len).sum::<usize>()
            - profiles
                .settings
                .get(&name)
                .into_iter()
                .flat_map(|map| map.values())
                .map(BTreeMap::len)
                .sum::<usize>();
        let local = self.local.len() + self.axes.len()
            - profiles.preferences.get(&name).map_or(0, BTreeMap::len)
            - profiles.stage_options.get(&name).map_or(0, BTreeMap::len);
        if hardware > 0 {
            profiles.settings.insert(name.clone(), self.connections);
        }
        if local > 0 {
            if !self.local.is_empty() {
                profiles.preferences.insert(name.clone(), self.local);
            }
            if !self.axes.is_empty() {
                profiles.stage_options.insert(name.clone(), self.axes);
            }
        }
        (name, added, hardware, local)
    }
}

#[cfg(test)]
#[test]
fn perfect_180_import_ignores_transient_activation() {
    use crate::catalog::turn::Game;
    let p = &PRODUCTS[&235];
    let mut s = Settings::default();
    let mut data = serde_json::json!({"isEnabled":true,"gameId":"valorant","reportCount":2050,"direction":"right"});
    let a = s.turn(p, "Button4", false, &data).unwrap();
    assert_eq!(a.binding.encode().unwrap(), [22, 4, 0, 8, 2, 0, 0]);
    assert!(
        matches!(&s.local[&Game::field("Button4",false)],Preference::Turn(g) if g.approved_for.is_none()&&g.label()=="Valorant")
    );
    assert!(s.turn(p, "LeftClick", false, &data).is_none());
    data["reportCount"] = serde_json::json!(30);
    assert!(s.turn(p, "Button4", false, &data).is_none());
}

#[test]
fn combo_import_keeps_adjustments_without_routing_or_starting_audio() {
    use crate::product::preference_key as key;
    let d = serde_json::json!({"comboMode":{
       "isEnabled":true,"frontSpeaker":{"name":"Example","id":"xyz"},"replicateFrontStereo":true,
       "volume":{"front":69,"rear":45},"equalizer":{"front":[-2,1,3],"rear":[6,-5,0]},
       "delay":-10,"dealyTestSignal":true
    }});
    for pid in [1392, 1442, 3942] {
        let settings = Settings::read(&PRODUCTS[&pid], &d);
        let get = |k, l| &settings.local[&key("Surround", k, l)];
        assert_eq!(
            get("Speaker Mode", "Speaker Mode"),
            &Preference::Choice("Surround".into())
        );
        assert_eq!(
            get("Speaker Mode", "Replicate Front Stereo"),
            &Preference::Toggle(true)
        );
        assert_eq!(
            get("Volume Mixer", "Rear Speakers"),
            &Preference::Number(45)
        );
        assert_eq!(
            get("Equalizer Adjustments", "Front Low"),
            &Preference::Number(-2)
        );
        assert_eq!(
            get("Time Alignment", "Time Alignment"),
            &Preference::Number(-10)
        );
        assert!(!format!("{:?}", settings.local).contains("xyz"));
    }
}
