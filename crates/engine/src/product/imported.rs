//! Older imports can have only model preferences. Project exact equivalents
//! into the registered controls on this connection. Hardware reads and
//! confirmation still take place separately, even for an exact match.
use super::{Preference, Preferences, Product, preference_key};
use crate::catalog::{Control, Value, gamepad, sound};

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
            let tab = control.tab_for(self.pid);
            let get = |group, label| prefs.get(&preference_key(tab, group, label));
            let number = |group, label| match get(group, label)? {
                Preference::Number(n) => u8::try_from(*n).ok(),
                _ => None,
            };
            let toggle = |group| match get(group, "Enabled")? {
                Preference::Toggle(on) => Some(*on),
                _ => None,
            };
            let choice = |group, label| match get(group, label)? {
                Preference::Choice(s) => Some(s.as_str()),
                _ => None,
            };
            let timeout = |group| {
                let minutes = match get(group, "Timeout")? {
                    Preference::Number(n) => u16::try_from(*n).ok()?,
                    Preference::Choice(s) => s.parse::<u16>().ok()?,
                    _ => return None,
                };
                minutes.checked_mul(60)
            };
            if matches!(control, Control::BladeBrightness | Control::System(_))
                && let Some(Preference::SystemLighting(banks)) =
                    prefs.get(&crate::catalog::system::banks::key())
                && banks.validate(self.pid).is_ok()
            {
                let bank = if banks.linked {
                    banks.shared
                } else {
                    banks.plugged
                };
                return Some((control.label(), bank.lights.value(control, false)?));
            }
            let value = match control {
                Control::Handedness(_) => match choice("Mouse Use", "Mouse Use")? {
                    "Left-Handed" => Value::Toggle(true),
                    "Right-Handed" => Value::Toggle(false),
                    _ => return None,
                },
                Control::Sidetone(crate::catalog::sidetone::Field::Enabled) => {
                    Value::Toggle(toggle(crate::catalog::valkyrie::SIDE)?)
                }
                Control::Sidetone(crate::catalog::sidetone::Field::Inline) => {
                    use crate::catalog::{sidetone, valkyrie::SIDE};
                    Value::MonitorLevel(if toggle(SIDE)? {
                        sidetone::raw(self.pid, number(SIDE, SIDE)?)?
                    } else {
                        0
                    })
                }
                Control::Sidetone(crate::catalog::sidetone::Field::Level) => {
                    use crate::catalog::{sidetone, valkyrie::SIDE};
                    Value::MonitorLevel(sidetone::raw(self.pid, number(SIDE, SIDE)?)?)
                }
                Control::System(s) => {
                    use crate::catalog::system::{Field, Logo};
                    match s {
                        Field::Lid => Value::Logo(match choice(s.group(), s.label())? {
                            "Off" => Logo::Off,
                            "Static" => Logo::Static,
                            "Breathing" => Logo::Breathing,
                            _ => return None,
                        }),
                        Field::Vapor => match get(s.group(), s.label())? {
                            Preference::Toggle(on) => Value::Toggle(*on),
                            _ => return None,
                        },
                        _ => return None,
                    }
                }
                Control::GameChat => Value::MonitorLevel(number("Volume", "Game/Chat Balance")?),
                Control::Listening(s) => {
                    s.base()?;
                    if s.choices().is_empty() {
                        Value::Toggle(toggle(s.group())?)
                    } else {
                        let name = choice(s.group(), s.label())?;
                        Value::AudioMode(*s.choices().iter().find(|mode| mode.label() == name)?)
                    }
                }
                Control::Prompt(s) => {
                    use crate::catalog::prompts::{GROUP, Setting};
                    let value = match s {
                        Setting::Volume => Value::MonitorLevel(number(GROUP, s.field())?),
                        _ => match get(GROUP, s.field())? {
                            Preference::Toggle(on) => Value::Toggle(*on),
                            _ => return None,
                        },
                    };
                    s.accepts(value).then_some(value)?
                }
                Control::Timer(which, _) => {
                    use crate::catalog::timers::Field;
                    let value = match which {
                        Field::GlobalDim => return None,
                        Field::Dim => Value::Toggle(toggle("Dim Lighting")?),
                        Field::DimTime(_) => Value::Sleep(timeout("Dim Lighting")?),
                        Field::Automatic => Value::Toggle(
                            toggle("Wireless Power Saving").or_else(|| toggle("Power Saving"))?,
                        ),
                        Field::SleepTime(_) => Value::Sleep(
                            timeout("Wireless Power Saving").or_else(|| timeout("Power Saving"))?,
                        ),
                    };
                    which.accepts(value).then_some(value)?
                }
                Control::SwitchOptimization => match choice("Keyswitch Optimization", "Mode")? {
                    "Typing" => Value::SwitchOptimization(false),
                    "Gaming" => Value::SwitchOptimization(true),
                    _ => return None,
                },
                Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. }
                    if self.variant == "Main" =>
                {
                    let rate = choice("Wired Polling Rate", "Polling Rate")
                        .or_else(|| choice("Polling Rate", "Polling Rate"))?
                        .parse()
                        .ok()?;
                    control
                        .rates_for(self.pid)
                        .contains(&rate)
                        .then_some(Value::Polling(rate))?
                }
                Control::Scroll(field) => field.preference(prefs)?,
                Control::FreeSpin => match get("Scroll Wheel", "Scrolling Mode")? {
                    Preference::Choice(s) if s == "Tactile" || s == "Free-Spin" => {
                        Value::Toggle(s == "Free-Spin")
                    }
                    _ => return None,
                },
                Control::SmartReel | Control::Acceleration => match get(
                    "Scroll Wheel",
                    if control == Control::SmartReel {
                        "Smart-Reel"
                    } else {
                        "Scroll Acceleration"
                    },
                )? {
                    Preference::Toggle(on) => Value::Toggle(*on),
                    _ => return None,
                },
                Control::Display(f) => Value::Panel(f.preference(self.pid, prefs)?),
                Control::Camera(prop) => {
                    use crate::catalog::camera::{Picture, Property};
                    let pic = Picture::draft(self.pid)?;
                    let index = choice("Image", "Image Preset")
                        .or_else(|| choice("Image", "Preset"))
                        .and_then(|v| crate::catalog::camera::STYLES.iter().position(|s| *s == v));
                    let preset = index.and_then(|i| pic.preset(self.pid, i));
                    match prop {
                        Property::Pan | Property::Tilt | Property::Zoom => {
                            use crate::catalog::camera::{Framing, Views};
                            let pos = Views::get(self.pid, Some(prefs))
                                .active(Framing::draft(self.pid)?)?;
                            Value::Optics(pos.parts().find(|(p, _)| *p == prop)?.1)
                        }
                        Property::Focus => {
                            let Value::Optics(mut d) = prop.draft(self.pid)? else {
                                return None;
                            };
                            let group = if tab == "Customize" {
                                "Camera"
                            } else {
                                "Focus"
                            };
                            let auto = get(group, "Auto Focus");
                            let manual = get(group, "Manual Focus");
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
                            use crate::catalog::camera::Feature;
                            let Value::Optics(mut dial) = prop.draft(self.pid)? else {
                                return None;
                            };
                            let group = if tab == "Customize"
                                || prop == Property::Isp(Feature::ExposureLimit)
                            {
                                "Camera"
                            } else {
                                prop.group()
                            };
                            let key = match prop {
                                Property::Isp(Feature::Hdr) if tab != "Customize" => "Enabled",
                                Property::Isp(Feature::HdrMode | Feature::FocusMode) => "Mode",
                                Property::Isp(Feature::Lighting) => "Lighting",
                                Property::Isp(Feature::ExposureLimit) => "Shutter Guard",
                                Property::Isp(Feature::Compression) => match get(group, "Auto")? {
                                    Preference::Toggle(false) => "Quality",
                                    Preference::Toggle(true) => "Mode",
                                    _ => return None,
                                },
                                _ => prop.label(),
                            };
                            dial.value = match (prop, get(group, key)?) {
                                (Property::Flicker, Preference::Choice(s)) => match s.as_str() {
                                    "50" => 1,
                                    "60" => 2,
                                    _ => return None,
                                },
                                (Property::LowLight, Preference::Toggle(v)) => i32::from(*v),
                                (
                                    Property::Isp(Feature::Compression),
                                    Preference::Number(v @ 10..=90),
                                ) => *v,
                                (Property::Isp(f), Preference::Toggle(v)) if f.toggle() => {
                                    i32::from(*v)
                                }
                                (
                                    Property::Isp(f @ Feature::Compensation),
                                    Preference::Choice(s),
                                ) => {
                                    let n = s.parse::<f64>().ok()? * 10.;
                                    if !n.is_finite()
                                        || n < f64::from(dial.min)
                                        || n > f64::from(dial.max)
                                    {
                                        return None;
                                    }
                                    dial.value = n.round() as i32;
                                    f.normalize(&mut dial);
                                    dial.value
                                }
                                (Property::Isp(f), Preference::Choice(s)) if !f.toggle() => {
                                    f.options(dial).into_iter().find(|&n| {
                                        f.display(crate::catalog::camera::Dial { value: n, ..dial })
                                            == *s
                                    })?
                                }
                                _ => return None,
                            };
                            dial.valid(prop).then_some(Value::Optics(dial))?
                        }
                        Property::Brightness | Property::Contrast | Property::Saturation => {
                            Value::Camera(number("Image", prop.label()).or_else(|| {
                                preset?
                                    .parts()
                                    .find(|(p, _)| *p == prop)
                                    .map(|(_, d)| d.value as u8)
                            })?)
                        }
                        Property::Balance => {
                            let mut d = preset.unwrap_or(pic).balance;
                            let auto = get("Image", "Auto White Balance");
                            let n = get("Image", "White Balance");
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
                    }
                }
                Control::Seiren(s) => {
                    use crate::catalog::seiren::Field;
                    let index = match s {
                        Field::Tap | Field::Dial => {
                            let value = choice(s.group(), "Function")?;
                            s.options().iter().position(|&v| v == value)? as u8
                        }
                        Field::Radio | Field::Gate | Field::Gain | Field::HighPass => {
                            match get(s.group(), s.label())? {
                                Preference::Toggle(false) => 0,
                                Preference::Toggle(true) if s != Field::Gain => 1,
                                // Older profiles only stored a boolean. A true
                                // value cannot identify which processor to use.
                                Preference::Choice(v) if s == Field::Gain => {
                                    s.options().iter().position(|x| *x == v)? as u8
                                }
                                _ => return None,
                            }
                        }
                        _ => u8::from(toggle(s.group())?),
                    };
                    s.value(index)
                }
                Control::MixerEffect(s) => Value::Toggle(toggle(s.name())?),
                Control::BassBoost => {
                    Value::Monitor(number(control.label(), control.label()).filter(|n| *n <= 100)?)
                }
                Control::Subwoofer => Value::Subwoofer(
                    number(control.label(), control.label()).filter(|n| (1..=7).contains(n))?,
                ),
                Control::Sound(s) => match s {
                    sound::Setting::Master
                    | sound::Setting::Mic
                    | sound::Setting::Pc
                    | sound::Setting::Hdmi => {
                        let level = number(s.group(), s.label())?;
                        (level <= 100).then_some(Value::Monitor(level))?
                    }
                    sound::Setting::Mute(_) => match get(s.group(), s.label())? {
                        Preference::Toggle(muted) => Value::Toggle(*muted),
                        _ => return None,
                    },
                    sound::Setting::Power => {
                        Value::Toggle(toggle("Power Saving").or_else(|| toggle(s.group()))?)
                    }
                    sound::Setting::Timeout => {
                        let seconds = timeout("Power Saving").or_else(|| timeout(s.group()))?;
                        sound::valid_time(seconds).then_some(Value::Sleep(seconds))?
                    }
                    sound::Setting::Cancellation => {
                        use crate::catalog::noise::{GROUP, from_legacy};
                        let raw = if !toggle(GROUP)? {
                            0
                        } else {
                            match choice(GROUP, "Mode")? {
                                "ANC" => number(GROUP, "Level").filter(|v| (1..=10).contains(v))?,
                                "Ambient" => 255,
                                _ => return None,
                            }
                        };
                        from_legacy(raw).ok()?
                    }
                    sound::Setting::Idle => {
                        let off =
                            toggle("Power Saving").or_else(|| toggle(s.group())) == Some(false);
                        let seconds = if off {
                            0
                        } else {
                            timeout("Power Saving").or_else(|| timeout(s.group()))?
                        };
                        crate::catalog::power::valid_silence_timeout(self.pid, seconds)
                            .then_some(Value::Sleep(seconds))?
                    }
                    sound::Setting::SideLevel => {
                        use crate::catalog::sidetone;
                        Value::MonitorLevel(
                            if sidetone::avnera_steps(self.pid).is_some() && !toggle(s.group())? {
                                0
                            } else {
                                sidetone::raw(self.pid, number(s.group(), s.group())?)?
                            },
                        )
                    }
                    sound::Setting::Haptic => {
                        let enabled = toggle(s.group())?;
                        let level = number(s.group(), s.group())?;
                        match self.pid {
                            0x51a if (20..=100).contains(&level) => {
                                Value::Haptics { enabled, level }
                            }
                            0x52c | 0x52d | 0x533 if (1..=3).contains(&level) => {
                                Value::Haptics { enabled, level }
                            }
                            _ => return None,
                        }
                    }
                    sound::Setting::Sidetone | sound::Setting::DoNotDisturb => {
                        Value::Toggle(toggle(s.group())?)
                    }
                    // An overall percentage is not a specific lighting region.
                    sound::Setting::Light if crate::catalog::nxp::known(self.pid) => {
                        let n = number("Brightness", "Brightness")?;
                        if n > 100 {
                            return None;
                        }
                        Value::Brightness(if toggle("Brightness") == Some(false) {
                            0
                        } else {
                            (u16::from(n) * 255 / 100) as u8
                        })
                    }
                    sound::Setting::Light | sound::Setting::Cosplay => return None,
                },
                // Mic volume preferences name the system capture endpoint.
                // A separate USB gain or mute can only come from this
                // connection's saved hardware settings.
                Control::MicrophoneVolume | Control::MicrophoneMute => return None,
                Control::Gamepad(s) => match s.group() {
                    "Haptic Intensity" => {
                        let n = if toggle(s.group())? {
                            number(s.group(), s.group()).filter(|n| (1..=6).contains(n))?
                        } else {
                            0
                        };
                        Value::Motors([n; 4])
                    }
                    group @ ("Left Trigger Mode" | "Right Trigger Mode") => {
                        let trigger = match choice(group, "Mode")? {
                            "Analog" => gamepad::Trigger::Analog {
                                start: number(group, "Range Start")?,
                                end: number(group, "Range End")?,
                            },
                            "Digital" => gamepad::Trigger::Digital {
                                point: number(group, "Actuation Point")?,
                                rapid: match get(group, "Rapid Trigger")? {
                                    Preference::Toggle(on) => *on,
                                    _ => return None,
                                },
                            },
                            _ => return None,
                        };
                        trigger.valid().then_some(Value::Trigger(trigger))?
                    }
                    "SOCD Settings" => {
                        let label = choice(s.group(), s.group())?;
                        let mode = gamepad::socd_options(self.pid)
                            .iter()
                            .find(|m| m.label() == label)?;
                        Value::Socd(*mode)
                    }
                    "Deadzone" => {
                        let value = number(s.group(), s.side_label()?)?;
                        gamepad::DEADZONES
                            .contains(&value)
                            .then_some(Value::Deadzone(value))?
                    }
                    "Sensitivity Clutch" => {
                        // The original local profile field is in tenths. The
                        // controller and the dedicated editor use percentages.
                        let pct = number(s.group(), s.side_label()?)?.checked_mul(10)?;
                        gamepad::CLUTCH
                            .contains(&pct)
                            .then_some(Value::Clutch(pct))?
                    }
                    "Prevent Double Deadzones" => Value::Toggle(toggle(s.group())?),
                    "Mode Switcher" => match choice(s.group(), "Mode")? {
                        "Instant Switch" => Value::Toggle(true),
                        "Reconnect Required" => Value::Toggle(false),
                        _ => return None,
                    },
                    "Polling Rate" => {
                        let hz = choice("Wired Polling Rate", "Polling Rate")?.parse().ok()?;
                        control
                            .rates_for(self.pid)
                            .contains(&hz)
                            .then_some(Value::Polling(hz))?
                    }
                    "D-pad Directions" => match choice(s.group(), "Directions")? {
                        "4-Way" => Value::Toggle(true),
                        "8-Way" => Value::Toggle(false),
                        _ => return None,
                    },
                    "Circularity Mode" => match choice(s.group(), "Mode")? {
                        "Circular" => Value::Toggle(true),
                        "Standard" => Value::Toggle(false),
                        _ => return None,
                    },
                    "Wireless Power Saving" => {
                        let seconds = timeout(s.group())?;
                        gamepad::TIMEOUTS
                            .contains(&seconds)
                            .then_some(Value::Sleep(seconds))?
                    }
                    _ => return None,
                },
                Control::Kraken { rgb: true } => {
                    // Old Effects cards saved only a local Quick Effect.
                    // Project only modes with an exact USB equivalent.
                    match crate::catalog::presets::from_preferences(|key| {
                        prefs.get(&preference_key(tab, "Effects", key))
                    })
                    .ok()??
                    {
                        effect @ Value::Effect(0..=3, _) => effect,
                        _ => return None,
                    }
                }
                Control::NxpLight => {
                    use crate::catalog::nxp::Effect;
                    let fx = if choice("Effects", "Quick Effect") == Some("Audio Meter") {
                        Effect::Meter(1)
                    } else {
                        Effect::imported(
                            crate::catalog::presets::from_preferences(|key| {
                                prefs.get(&preference_key(tab, "Effects", key))
                            })
                            .ok()??,
                        )?
                    };
                    Value::NxpLight(fx)
                }
                Control::HapticProfile => {
                    use crate::catalog::vibration::Profile;
                    let group = control.label();
                    let profile = match choice(group, group)? {
                        "Controlled" => Profile::Controlled,
                        "Balanced" => Profile::Balanced,
                        "Dynamic" => Profile::Dynamic,
                        "Custom" if self.pid == 0x59f => Profile::StoredCustom,
                        "Custom" => Profile::Custom {
                            upper: number(group, "Upper frequency")?,
                            gain: number(group, "Gain")?,
                        },
                        _ => return None,
                    };
                    profile
                        .valid(self.pid)
                        .then_some(Value::HapticProfile(profile))?
                }
                Control::Haptics => {
                    let enabled = toggle("Haptic Intensity")?;
                    let level = number("Haptic Intensity", "Haptic Intensity")?;
                    let zero_off = matches!(self.pid, 0xf45 | 0x567 | 0x568 | 0x59f) && !enabled;
                    let level = if zero_off { 0 } else { level };
                    (zero_off || (1..=6).contains(&level))
                        .then_some(Value::Haptics { enabled, level })?
                }
                _ => return None,
            };
            Some((control.label(), value))
        })
    }
}
