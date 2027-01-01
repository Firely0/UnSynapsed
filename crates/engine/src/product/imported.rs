//! Older imports can have only model preferences. Project exact equivalents
//! into the registered controls on this connection. Hardware reads and
//! confirmation still take place separately, even for an exact match.
use super::{Preference, Preferences, Product, preference_key};
use crate::catalog::{Control, Value, camera, gamepad, seiren, sound, timers};

impl Product {
    pub fn profile_values<'a>(
        &'a self,
        prefs: &'a Preferences,
    ) -> impl Iterator<Item = (&'static str, Value)> + 'a {
        self.controls.iter().filter_map(move |&control| {
            if matches!(control, Control::GameMode { .. } | Control::BladeGame) {
                return Some((
                    if matches!(control, Control::GameMode { .. }) {
                        "Gaming mode"
                    } else {
                        "Gaming Mode"
                    },
                    crate::catalog::gaming::local(prefs)?,
                ));
            }
            let tab = ProfileTab {
                product: self,
                prefs,
                tab: control.tab_for(self.pid),
            };
            let value = tab.value(control)?;
            Some((control.label(), value))
        })
    }
}

// The same control can live on different tabs on different connections.
// Use its original tab, group and label to look up the saved preference.
struct ProfileTab<'a> {
    product: &'a Product,
    prefs: &'a Preferences,
    tab: &'static str,
}

impl ProfileTab<'_> {
    fn get(&self, group: &str, label: &str) -> Option<&Preference> {
        self.prefs.get(&preference_key(self.tab, group, label))
    }

    fn number(&self, group: &str, label: &str) -> Option<u8> {
        match self.get(group, label)? {
            Preference::Number(n) => u8::try_from(*n).ok(),
            _ => None,
        }
    }

    fn enabled(&self, group: &str) -> Option<bool> {
        self.toggle(group, "Enabled")
    }

    fn toggle(&self, group: &str, label: &str) -> Option<bool> {
        match self.get(group, label)? {
            Preference::Toggle(on) => Some(*on),
            _ => None,
        }
    }

    fn choice(&self, group: &str, label: &str) -> Option<&str> {
        match self.get(group, label)? {
            Preference::Choice(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn timeout(&self, group: &str) -> Option<u16> {
        let minutes = match self.get(group, "Timeout")? {
            Preference::Number(n) => u16::try_from(*n).ok()?,
            Preference::Choice(s) => s.parse::<u16>().ok()?,
            _ => return None,
        };
        minutes.checked_mul(60)
    }

    fn quick_effect(&self) -> Option<Value> {
        crate::catalog::presets::from_preferences(|key| self.get("Effects", key))
            .ok()
            .flatten()
    }

    fn value(&self, control: Control) -> Option<Value> {
        let pid = self.product.pid;
        if matches!(control, Control::BladeBrightness | Control::System(_))
            && let Some(Preference::SystemLighting(banks)) =
                self.prefs.get(&crate::catalog::system::banks::key())
            && banks.validate(pid).is_ok()
        {
            let bank = if banks.linked {
                banks.shared
            } else {
                banks.plugged
            };
            return bank.lights.value(control, false);
        }
        Some(match control {
            Control::Handedness(_) => match self.choice("Mouse Use", "Mouse Use")? {
                "Left-Handed" => Value::Toggle(true),
                "Right-Handed" => Value::Toggle(false),
                _ => return None,
            },
            Control::Sidetone(field) => {
                use crate::catalog::{
                    sidetone::{self, Field},
                    valkyrie::SIDE,
                };
                match field {
                    Field::Enabled => Value::Toggle(self.enabled(SIDE)?),
                    Field::Inline if !self.enabled(SIDE)? => Value::MonitorLevel(0),
                    Field::Inline | Field::Level => {
                        Value::MonitorLevel(sidetone::raw(pid, self.number(SIDE, SIDE)?)?)
                    }
                }
            }
            Control::System(s) => {
                use crate::catalog::system::{Field, Logo};
                match s {
                    Field::Lid => Value::Logo(match self.choice(s.group(), s.label())? {
                        "Off" => Logo::Off,
                        "Static" => Logo::Static,
                        "Breathing" => Logo::Breathing,
                        _ => return None,
                    }),
                    Field::Vapor => Value::Toggle(self.toggle(s.group(), s.label())?),
                    _ => return None,
                }
            }
            Control::GameChat => Value::MonitorLevel(self.number("Volume", "Game/Chat Balance")?),
            Control::Listening(s) => {
                s.base()?;
                if s.choices().is_empty() {
                    Value::Toggle(self.enabled(s.group())?)
                } else {
                    let name = self.choice(s.group(), s.label())?;
                    Value::AudioMode(*s.choices().iter().find(|mode| mode.label() == name)?)
                }
            }
            Control::Prompt(s) => {
                use crate::catalog::prompts::{GROUP, Setting};
                let value = match s {
                    Setting::Volume => Value::MonitorLevel(self.number(GROUP, s.field())?),
                    _ => Value::Toggle(self.toggle(GROUP, s.field())?),
                };
                s.accepts(value).then_some(value)?
            }
            Control::Timer(which, _) => self.timer(which)?,
            Control::SwitchOptimization => match self.choice("Keyswitch Optimization", "Mode")? {
                "Typing" => Value::SwitchOptimization(false),
                "Gaming" => Value::SwitchOptimization(true),
                _ => return None,
            },
            Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. }
                if self.product.variant == "Main" =>
            {
                let rate = self
                    .choice("Wired Polling Rate", "Polling Rate")
                    .or_else(|| self.choice("Polling Rate", "Polling Rate"))?
                    .parse()
                    .ok()?;
                control
                    .rates_for(pid)
                    .contains(&rate)
                    .then_some(Value::Polling(rate))?
            }
            Control::Scroll(field) => field.preference(self.prefs)?,
            Control::FreeSpin => match self.choice("Scroll Wheel", "Scrolling Mode")? {
                "Tactile" => Value::Toggle(false),
                "Free-Spin" => Value::Toggle(true),
                _ => return None,
            },
            Control::SmartReel => Value::Toggle(self.toggle("Scroll Wheel", "Smart-Reel")?),
            Control::Acceleration => {
                Value::Toggle(self.toggle("Scroll Wheel", "Scroll Acceleration")?)
            }
            Control::Display(f) => Value::Panel(f.preference(pid, self.prefs)?),
            Control::Camera(prop) => self.camera(prop)?,
            Control::Seiren(s) => self.seiren(s)?,
            Control::MixerEffect(s) => Value::Toggle(self.enabled(s.name())?),
            Control::BassBoost => Value::Monitor(
                self.number(control.label(), control.label())
                    .filter(|n| *n <= 100)?,
            ),
            Control::Subwoofer => Value::Subwoofer(
                self.number(control.label(), control.label())
                    .filter(|n| (1..=7).contains(n))?,
            ),
            Control::Sound(s) => self.sound(s)?,
            // Mic volume preferences name the system capture endpoint.
            // A separate USB gain or mute can only come from this
            // connection's saved hardware settings.
            Control::MicrophoneVolume | Control::MicrophoneMute => return None,
            Control::Gamepad(s) => self.gamepad(s)?,
            Control::Kraken { rgb: true } => {
                // Old Effects cards saved only a local Quick Effect.
                // Project only modes with an exact USB equivalent.
                match self.quick_effect()? {
                    effect @ Value::Effect(0..=3, _) => effect,
                    _ => return None,
                }
            }
            Control::NxpLight => {
                use crate::catalog::nxp::Effect;
                let fx = if self.choice("Effects", "Quick Effect") == Some("Audio Meter") {
                    Effect::Meter(1)
                } else {
                    Effect::imported(self.quick_effect()?)?
                };
                Value::NxpLight(fx)
            }
            Control::HapticProfile => {
                use crate::catalog::vibration::Profile;
                let group = control.label();
                let profile = match self.choice(group, group)? {
                    "Controlled" => Profile::Controlled,
                    "Balanced" => Profile::Balanced,
                    "Dynamic" => Profile::Dynamic,
                    "Custom" if pid == 0x59f => Profile::StoredCustom,
                    "Custom" => Profile::Custom {
                        upper: self.number(group, "Upper frequency")?,
                        gain: self.number(group, "Gain")?,
                    },
                    _ => return None,
                };
                profile
                    .valid(pid)
                    .then_some(Value::HapticProfile(profile))?
            }
            Control::Haptics => {
                let enabled = self.enabled("Haptic Intensity")?;
                let level = self.number("Haptic Intensity", "Haptic Intensity")?;
                let zero_off = matches!(pid, 0xf45 | 0x567 | 0x568 | 0x59f) && !enabled;
                let level = if zero_off { 0 } else { level };
                (zero_off || (1..=6).contains(&level))
                    .then_some(Value::Haptics { enabled, level })?
            }
            _ => return None,
        })
    }

    fn timer(&self, which: timers::Field) -> Option<Value> {
        use timers::Field;
        let value = match which {
            Field::GlobalDim => return None,
            Field::Dim => Value::Toggle(self.enabled("Dim Lighting")?),
            Field::DimTime(_) => Value::Sleep(self.timeout("Dim Lighting")?),
            Field::Automatic => Value::Toggle(
                self.enabled("Wireless Power Saving")
                    .or_else(|| self.enabled("Power Saving"))?,
            ),
            Field::SleepTime(_) => Value::Sleep(
                self.timeout("Wireless Power Saving")
                    .or_else(|| self.timeout("Power Saving"))?,
            ),
        };
        which.accepts(value).then_some(value)
    }

    fn camera(&self, prop: camera::Property) -> Option<Value> {
        use camera::{Picture, Property};
        let pid = self.product.pid;
        let pic = Picture::draft(pid)?;
        let index = self
            .choice("Image", "Image Preset")
            .or_else(|| self.choice("Image", "Preset"))
            .and_then(|v| camera::STYLES.iter().position(|s| *s == v));
        let preset = index.and_then(|i| pic.preset(pid, i));
        Some(match prop {
            Property::Pan | Property::Tilt | Property::Zoom => {
                use camera::{Framing, Views};
                let pos = Views::get(pid, Some(self.prefs)).active(Framing::draft(pid)?)?;
                Value::Optics(pos.parts().find(|(p, _)| *p == prop)?.1)
            }
            Property::Focus => {
                let Value::Optics(mut d) = prop.draft(pid)? else {
                    return None;
                };
                let group = if self.tab == "Customize" {
                    "Camera"
                } else {
                    "Focus"
                };
                let auto = self.get(group, "Auto Focus");
                let manual = self.get(group, "Manual Focus");
                if let Some(Preference::Number(n)) = manual {
                    d.value = *n;
                }
                if let Some(Preference::Toggle(enabled)) = auto {
                    d.auto = Some(*enabled);
                }
                if auto.is_none() && manual.is_none() || !d.valid(prop) {
                    return None;
                }
                Value::Optics(d)
            }
            Property::Flicker | Property::LowLight | Property::Isp(_) => {
                self.camera_feature(prop)?
            }
            Property::Brightness | Property::Contrast | Property::Saturation => {
                Value::Camera(self.number("Image", prop.label()).or_else(|| {
                    preset?
                        .parts()
                        .find(|(p, _)| *p == prop)
                        .map(|(_, d)| d.value as u8)
                })?)
            }
            Property::Balance => {
                let mut d = preset.unwrap_or(pic).balance;
                let auto = self.get("Image", "Auto White Balance");
                let n = self.get("Image", "White Balance");
                if let Some(Preference::Number(k)) = n {
                    d.value = *k;
                }
                if let Some(Preference::Toggle(on)) = auto {
                    d.auto = Some(*on);
                }
                if auto.is_none() && n.is_none() && preset.is_none() {
                    return None;
                }
                d.valid(prop).then_some(Value::Optics(d))?
            }
            _ => return None,
        })
    }

    fn camera_feature(&self, prop: camera::Property) -> Option<Value> {
        use camera::{Feature, Property};
        let pid = self.product.pid;
        let Value::Optics(mut dial) = prop.draft(pid)? else {
            return None;
        };
        let group = if self.tab == "Customize" || prop == Property::Isp(Feature::ExposureLimit) {
            "Camera"
        } else {
            prop.group()
        };
        let key = match prop {
            Property::Isp(Feature::Hdr) if self.tab != "Customize" => "Enabled",
            Property::Isp(Feature::HdrMode | Feature::FocusMode) => "Mode",
            Property::Isp(Feature::Lighting) => "Lighting",
            Property::Isp(Feature::ExposureLimit) => "Shutter Guard",
            Property::Isp(Feature::Compression) => {
                if self.toggle(group, "Auto")? {
                    "Mode"
                } else {
                    "Quality"
                }
            }
            _ => prop.label(),
        };
        dial.value = match (prop, self.get(group, key)?) {
            (Property::Flicker, Preference::Choice(s)) => match s.as_str() {
                "50" => 1,
                "60" => 2,
                _ => return None,
            },
            (Property::LowLight, Preference::Toggle(v)) => i32::from(*v),
            (Property::Isp(Feature::Compression), Preference::Number(v @ 10..=90)) => *v,
            (Property::Isp(f), Preference::Toggle(v)) if f.toggle() => i32::from(*v),
            (Property::Isp(f @ Feature::Compensation), Preference::Choice(s)) => {
                let n = s.parse::<f64>().ok()? * 10.;
                if !n.is_finite() || n < f64::from(dial.min) || n > f64::from(dial.max) {
                    return None;
                }
                dial.value = n.round() as i32;
                f.normalize(&mut dial);
                dial.value
            }
            (Property::Isp(f), Preference::Choice(s)) if !f.toggle() => f
                .options(dial)
                .into_iter()
                .find(|&n| f.display(camera::Dial { value: n, ..dial }) == *s)?,
            _ => return None,
        };
        dial.valid(prop).then_some(Value::Optics(dial))
    }

    fn seiren(&self, field: seiren::Field) -> Option<Value> {
        use seiren::Field;
        let index = match field {
            Field::Tap | Field::Dial => {
                let value = self.choice(field.group(), "Function")?;
                field.options().iter().position(|&v| v == value)? as u8
            }
            Field::Radio | Field::Gate | Field::Gain | Field::HighPass => {
                match self.get(field.group(), field.label())? {
                    Preference::Toggle(false) => 0,
                    Preference::Toggle(true) if field != Field::Gain => 1,
                    // Older profiles only stored a boolean. A true
                    // value cannot identify which processor to use.
                    Preference::Choice(v) if field == Field::Gain => {
                        field.options().iter().position(|x| *x == v)? as u8
                    }
                    _ => return None,
                }
            }
            _ => u8::from(self.enabled(field.group())?),
        };
        Some(field.value(index))
    }

    fn sound(&self, setting: sound::Setting) -> Option<Value> {
        let pid = self.product.pid;
        let group = setting.group();
        Some(match setting {
            sound::Setting::Master
            | sound::Setting::Mic
            | sound::Setting::Pc
            | sound::Setting::Hdmi => {
                let level = self.number(group, setting.label())?;
                (level <= 100).then_some(Value::Monitor(level))?
            }
            sound::Setting::Mute(_) => Value::Toggle(self.toggle(group, setting.label())?),
            sound::Setting::Power => Value::Toggle(
                self.enabled("Power Saving")
                    .or_else(|| self.enabled(group))?,
            ),
            sound::Setting::Timeout => {
                let seconds = self
                    .timeout("Power Saving")
                    .or_else(|| self.timeout(group))?;
                sound::valid_time(seconds).then_some(Value::Sleep(seconds))?
            }
            sound::Setting::Cancellation => {
                use crate::catalog::noise::{GROUP, from_legacy};
                let raw = if !self.enabled(GROUP)? {
                    0
                } else {
                    match self.choice(GROUP, "Mode")? {
                        "ANC" => self
                            .number(GROUP, "Level")
                            .filter(|v| (1..=10).contains(v))?,
                        "Ambient" => 255,
                        _ => return None,
                    }
                };
                from_legacy(raw).ok()?
            }
            sound::Setting::Idle => {
                let off =
                    self.enabled("Power Saving").or_else(|| self.enabled(group)) == Some(false);
                let seconds = if off {
                    0
                } else {
                    self.timeout("Power Saving")
                        .or_else(|| self.timeout(group))?
                };
                crate::catalog::power::valid_silence_timeout(pid, seconds)
                    .then_some(Value::Sleep(seconds))?
            }
            sound::Setting::SideLevel => {
                use crate::catalog::sidetone;
                Value::MonitorLevel(
                    if sidetone::avnera_steps(pid).is_some() && !self.enabled(group)? {
                        0
                    } else {
                        sidetone::raw(pid, self.number(group, group)?)?
                    },
                )
            }
            sound::Setting::Haptic => {
                let enabled = self.enabled(group)?;
                let level = self.number(group, group)?;
                match pid {
                    0x51a if (20..=100).contains(&level) => Value::Haptics { enabled, level },
                    0x52c | 0x52d | 0x533 if (1..=3).contains(&level) => {
                        Value::Haptics { enabled, level }
                    }
                    _ => return None,
                }
            }
            sound::Setting::Sidetone | sound::Setting::DoNotDisturb => {
                Value::Toggle(self.enabled(group)?)
            }
            // An overall percentage is not a specific lighting region.
            sound::Setting::Light if crate::catalog::nxp::known(pid) => {
                let n = self.number("Brightness", "Brightness")?;
                if n > 100 {
                    return None;
                }
                Value::Brightness(if self.enabled("Brightness") == Some(false) {
                    0
                } else {
                    (u16::from(n) * 255 / 100) as u8
                })
            }
            sound::Setting::Light | sound::Setting::Cosplay => return None,
        })
    }

    fn gamepad(&self, setting: gamepad::Setting) -> Option<Value> {
        let pid = self.product.pid;
        let group = setting.group();
        Some(match group {
            "Haptic Intensity" => {
                let n = if self.enabled(group)? {
                    self.number(group, group).filter(|n| (1..=6).contains(n))?
                } else {
                    0
                };
                Value::Motors([n; 4])
            }
            "Left Trigger Mode" | "Right Trigger Mode" => {
                let trigger = match self.choice(group, "Mode")? {
                    "Analog" => gamepad::Trigger::Analog {
                        start: self.number(group, "Range Start")?,
                        end: self.number(group, "Range End")?,
                    },
                    "Digital" => gamepad::Trigger::Digital {
                        point: self.number(group, "Actuation Point")?,
                        rapid: self.toggle(group, "Rapid Trigger")?,
                    },
                    _ => return None,
                };
                trigger.valid().then_some(Value::Trigger(trigger))?
            }
            "SOCD Settings" => {
                let label = self.choice(group, group)?;
                let mode = gamepad::socd_options(pid)
                    .iter()
                    .find(|m| m.label() == label)?;
                Value::Socd(*mode)
            }
            "Deadzone" => {
                let value = self.number(group, setting.side_label()?)?;
                gamepad::DEADZONES
                    .contains(&value)
                    .then_some(Value::Deadzone(value))?
            }
            "Sensitivity Clutch" => {
                // The original local profile field is in tenths. The
                // controller and the dedicated editor use percentages.
                let pct = self.number(group, setting.side_label()?)?.checked_mul(10)?;
                gamepad::CLUTCH
                    .contains(&pct)
                    .then_some(Value::Clutch(pct))?
            }
            "Prevent Double Deadzones" => Value::Toggle(self.enabled(group)?),
            "Mode Switcher" => match self.choice(group, "Mode")? {
                "Instant Switch" => Value::Toggle(true),
                "Reconnect Required" => Value::Toggle(false),
                _ => return None,
            },
            "Polling Rate" => {
                let hz = self
                    .choice("Wired Polling Rate", "Polling Rate")?
                    .parse()
                    .ok()?;
                Control::Gamepad(setting)
                    .rates_for(pid)
                    .contains(&hz)
                    .then_some(Value::Polling(hz))?
            }
            "D-pad Directions" => match self.choice(group, "Directions")? {
                "4-Way" => Value::Toggle(true),
                "8-Way" => Value::Toggle(false),
                _ => return None,
            },
            "Circularity Mode" => match self.choice(group, "Mode")? {
                "Circular" => Value::Toggle(true),
                "Standard" => Value::Toggle(false),
                _ => return None,
            },
            "Wireless Power Saving" => {
                let seconds = self.timeout(group)?;
                gamepad::TIMEOUTS
                    .contains(&seconds)
                    .then_some(Value::Sleep(seconds))?
            }
            _ => return None,
        })
    }
}
