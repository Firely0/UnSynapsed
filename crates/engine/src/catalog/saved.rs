//! Shared by the profile editor and portable file reader. Actual device
//! writes additionally require a fresh matching hardware reading.
use super::{Control, Value, power};

// Name each dynamic Chroma zone independently, even when there is also a
// persistent brightness control for the same location.
pub fn setting_key(c: Control) -> String {
    match c {
        // Keep profiles saved before the live LED label was clarified.
        Control::GameMode { .. } => "Gaming mode".into(),
        Control::Zone { zone, .. } => format!("zone-{zone}"),
        Control::Effect { zone, .. } => format!("effect-{zone}"),
        Control::BluetoothEffect { zone, .. } => format!("ble-effect-{zone}"),
        Control::BluetoothStages { .. } => "ble-stages".into(),
        Control::BluetoothMouseSleep => "ble-sleep".into(),
        Control::BluetoothThreshold => "ble-threshold".into(),
        _ => c.label().into(),
    }
}
pub fn starting_value(pid: u16, c: Control) -> Option<Value> {
    Some(match c {
        Control::CoolingLights if pid == super::hanbo::PID => Value::CoolingLights(100, 100),
        Control::Cooler(p) if pid == super::hanbo::PID => {
            Value::Cooler(super::hanbo::Setting::new(p, super::hanbo::Mode::Normal))
        }
        Control::Display(s) => Value::Panel(s.initial(pid)),
        Control::Processor(s) if s.available(pid) => Value::Processor(s.initial(pid)),
        Control::Pad(f) if pid == super::pad::PID => f.draft(),
        Control::Mixer(5 | 33) => Value::Brightness(255),
        Control::Mixer(_) => Value::Toggle(true),
        Control::Seiren(f) if pid == super::seiren::PID => f.initial(),
        Control::MixerEffect(_) => Value::Toggle(false),
        Control::Sound(super::sound::Setting::Cosplay) => Value::Effect(3, [0; 3]),
        Control::Sound(super::sound::Setting::Haptic) => Value::Haptics {
            enabled: true,
            level: if pid == 0x51a { 50 } else { 2 },
        },
        Control::HapticProfile => Value::HapticProfile(super::vibration::Profile::Controlled),
        Control::HapticZone(_) if super::freyja::supported(pid) => Value::Monitor(100),
        Control::HapticGain if matches!(pid, 0x567 | 0x568) => Value::Monitor(67),
        Control::Haptics => Value::Haptics {
            enabled: true,
            level: 4,
        },
        Control::Gamepad(s) if !s.switches_usb() => s.starting_value_for(pid),
        Control::SmartDimming => Value::SmartDimming(false, 25),
        Control::Scroll(s) => s.initial(),
        Control::Valkyrie(s) => s.base(),
        Control::Cancellation | Control::Sound(super::sound::Setting::Cancellation) => {
            super::noise::draft(pid)
        }
        Control::NxpLight => Value::NxpLight(super::nxp::Effect::Off),
        Control::Sound(super::sound::Setting::Power) if super::nxp::known(pid) => {
            Value::Toggle(true)
        }
        Control::Sound(super::sound::Setting::Light) if super::nxp::known(pid) => {
            Value::Brightness(255)
        }
        Control::Sound(super::sound::Setting::Timeout) if super::nxp::known(pid) => {
            Value::Sleep(900)
        }
        Control::Sound(super::sound::Setting::Idle) => Value::Sleep(0),
        Control::Sound(super::sound::Setting::Sidetone | super::sound::Setting::DoNotDisturb) => {
            Value::Toggle(false)
        }
        Control::Sidetone(s) => s.base(),
        Control::GameChat => Value::MonitorLevel(10),
        Control::Listening(s) => s.base()?,
        Control::System(s) => s.base()?,
        Control::Sound(super::sound::Setting::SideLevel) => Value::MonitorLevel(0),
        Control::Prompt(s) => s.base(),
        Control::Oled(s) => s.base(),
        Control::Subwoofer => Value::Subwoofer(4),
        Control::BassBoost if pid == super::speakers::nommo::PID => Value::Monitor(10),
        Control::AudioEnhancement if pid == super::speakers::nommo::PID => {
            Value::AudioEnhancement(Default::default())
        }
        Control::Headset(s) => s.initial(),
        Control::Dpi { max, .. } => Value::Dpi(800.min(max), 800.min(max)),
        Control::Polling(_) | Control::ProfilePolling(_) | Control::FastPolling { .. } => {
            Value::Polling(1000)
        }
        Control::FunctionRow { selector, .. } => Value::Toggle(selector.is_some()),
        Control::Handedness(_)
        | Control::GameMode { .. }
        | Control::BladeGame
        | Control::SilenceDetection
        | Control::DoNotDisturb
        | Control::ProfileLed { .. }
        | Control::Kraken { rgb: false }
        | Control::FreeSpin
        | Control::Acceleration
        | Control::SmartReel
        | Control::BladeLogo { .. } => Value::Toggle(false),
        Control::Brightness { .. } | Control::BladeBrightness => Value::Brightness(128),
        Control::Timer(super::timers::Field::GlobalDim, _) => return None,
        Control::Timer(which, _) => which.base(),
        Control::Sleep(_) | Control::BluetoothMouseSleep => Value::Sleep(300),
        Control::SilenceTimeout => Value::Sleep(match pid {
            0x565 | 0x56e => 0,
            _ => power::silence_presets(pid).unwrap_or(&super::HEADSET_TIMEOUTS)[0],
        }),
        Control::Threshold(_) | Control::BluetoothThreshold => Value::Threshold(13),
        Control::DischargeCurve => Value::Chemistry(super::power::Chemistry::Alkaline),
        Control::FluxIndicator(22 | 23) => Value::Toggle(true),
        Control::FluxColor => Value::Effect(1, [0, 255, 0]),
        Control::Indicator(_) | Control::HeadsetIndicator(_) => Value::Indicator(1),
        Control::Rotation => Value::Rotation(false, 0),
        Control::Dynamic => Value::Dynamic(Default::default()),
        Control::Surface => Value::Mat(super::calibration::surfaces::Setting::Automatic),
        Control::SurfaceTracking => Value::SurfaceTracking(None),
        Control::Tracking => {
            Value::Tracking(super::calibration::Family::for_pid(pid)?.fallback(false))
        }
        Control::SwitchOptimization => Value::SwitchOptimization(false),
        Control::ReceiverLeds => Value::ReceiverLeds([2, 1, 3]),
        Control::Kraken { rgb: true } => Value::Effect(0, [0; 3]),
        _ => return None,
    })
}
pub fn compatible(pid: u16, saved: Value, base: Value, c: Control) -> bool {
    match (saved, base, c) {
        (v, _, Control::Sound(super::sound::Setting::Cosplay)) => super::sound::cosplay::valid(v),
        (
            Value::GameOnly | Value::FullscreenOnly | Value::Toggle(_),
            Value::GameOnly | Value::FullscreenOnly | Value::Toggle(_),
            Control::BladeGame | Control::GameMode { .. },
        ) => true,
        (Value::CoolingLights(a, b), Value::CoolingLights(..), Control::CoolingLights) => {
            pid == super::hanbo::PID && a <= 100 && b <= 100
        }
        (Value::Cooler(s), Value::Cooler(_), Control::Cooler(p)) => {
            pid == super::hanbo::PID && s.valid(p)
        }
        (v, _, Control::Seiren(f)) => pid == super::seiren::PID && f.index(v).is_some(),
        (v, _, Control::Pad(f)) => pid == super::pad::PID && f.accepts(v),
        (Value::Panel(v), Value::Panel(_), Control::Display(f)) => f.accepts(pid, v),
        (Value::Processor(v), Value::Processor(_), Control::Processor(f)) => f.accepts(pid, v),
        (v, base, Control::Camera(p)) => p.accepts(pid, base, v),
        (v, _, Control::Valkyrie(s)) => s.accepts(v),
        (v, _, Control::Cancellation | Control::Sound(super::sound::Setting::Cancellation)) => {
            super::noise::accepts(pid, v)
        }
        (v, _, Control::System(s)) => s.supported(pid) && s.accepts(v),
        (v, _, Control::Sidetone(s)) => s.accepts(v),
        (v, Value::MonitorLevel(_), Control::GameChat) => {
            matches!(v, Value::MonitorLevel(0..=20))
                && super::PRODUCTS
                    .get(&pid)
                    .is_some_and(|p| p.controls.contains(&c))
        }
        (v, _, Control::Listening(s)) => s.supported(pid) && s.base().is_some() && s.accepts(v),
        (v, _, Control::Sound(super::sound::Setting::SideLevel)) => {
            let max = if super::nxp::known(pid) {
                4
            } else if super::sidetone::krystal(pid) {
                100
            } else {
                super::sidetone::avnera_steps(pid).unwrap_or(15)
            };
            matches!(v, Value::MonitorLevel(n) if n <= max)
        }
        (v, _, Control::Prompt(s)) => s.accepts(v),
        (v, Value::Oled(key, _), Control::Oled(s)) => key == s && s.accepts(pid, v),
        (Value::AudioEnhancement(eq), Value::AudioEnhancement(_), Control::AudioEnhancement) => {
            pid == super::speakers::nommo::PID && eq.valid()
        }
        (Value::Monitor(n), _, Control::BassBoost) => {
            pid == super::speakers::nommo::PID && n <= 100
        }
        (Value::Subwoofer(1..=7), Value::Subwoofer(_), Control::Subwoofer) => {
            super::speakers::controls(pid) == Some(c)
        }
        (Value::SmartDimming(_, 0 | 25 | 50), _, Control::SmartDimming) => {
            super::smart_dimming::supported(pid)
        }
        (v, _, Control::Scroll(s)) => s.accepts(v),
        (Value::Dpi(x, y), Value::Dpi(..), Control::Dpi { max, .. }) => {
            [x, y].iter().all(|v| (100..=max).contains(v))
        }
        (Value::StreamLevel(n), Value::StreamLevel(_), Control::StreamBrightness) => {
            n.is_some_and(|n| (1..=10).contains(&n))
        }
        (v, _, Control::FluxColor) => matches!(v, Value::Effect(1, _)),
        (Value::Indicator(m), Value::Indicator(_), _) => (1..=3).contains(&m),
        (Value::Rotation(_, d), Value::Rotation(..), Control::Rotation) => (-44..=44).contains(&d),
        (Value::Dynamic(a), Value::Dynamic(b), Control::Dynamic) => {
            a.validate().is_ok()
                && (matches!(a.custom, crate::catalog::advanced::Curve::Points(_))
                    || a.custom == b.custom)
        }
        (Value::Mat(m), _, Control::Surface) => m.accepts(pid),
        (v, _, Control::SurfaceTracking) => {
            matches!(v, Value::SurfaceTracking(None | Some(1..=10))) && pid == 0xb9
        }
        (Value::Tracking(v), Value::Tracking(_), Control::Tracking) => v.accepts(pid),
        (Value::LimitedBrightness(n), Value::LimitedBrightness(_), _) => n <= 153,
        (Value::PowerMinutes(n), Value::PowerMinutes(_), _) => {
            matches!(n, 0 | 5 | 15 | 30 | 45 | 60)
        }
        (
            Value::Haptics { level, .. },
            Value::Haptics { .. },
            Control::Sound(super::sound::Setting::Haptic),
        ) => match pid {
            0x51a => (20..=100).contains(&level),
            0x52c | 0x52d | 0x533 => (1..=3).contains(&level),
            _ => false,
        },
        (Value::HapticProfile(v), Value::HapticProfile(_), Control::HapticProfile) => v.valid(pid),
        (Value::Monitor(n), Value::Monitor(_), Control::HapticZone(_)) => {
            super::freyja::supported(pid) && n <= 100
        }
        (Value::Monitor(n), Value::Monitor(_), Control::HapticGain) => {
            matches!(pid, 0x567 | 0x568) && super::accessory::GAIN.contains(&n)
        }
        (Value::Haptics { enabled, level }, Value::Haptics { .. }, Control::Haptics) => {
            if !enabled && matches!(pid, 0xf45 | 0x567 | 0x568 | 0x59f) {
                level == 0
            } else {
                (1..=6).contains(&level)
            }
        }
        (Value::MicrophoneVolume(n), Value::MicrophoneVolume(_), _)
        | (Value::Monitor(n), Value::Monitor(_), _) => n <= 100,
        (
            Value::Sleep(seconds),
            Value::Sleep(_),
            Control::SilenceTimeout | Control::Sound(super::sound::Setting::Idle),
        ) => power::valid_silence_timeout(pid, seconds),
        (Value::Sleep(seconds), Value::Sleep(_), Control::Sound(_)) => {
            crate::catalog::sound::valid_time(seconds)
        }
        (Value::Sleep(seconds), Value::Sleep(_), Control::Gamepad(_)) => {
            crate::catalog::gamepad::TIMEOUTS.contains(&seconds)
        }
        (v, _, Control::Timer(which, _)) => !c.live_only() && which.accepts(v),
        (
            Value::Sleep(seconds),
            Value::Sleep(_),
            Control::Sleep(_) | Control::BluetoothMouseSleep,
        ) => power::valid_timeout(pid, seconds),
        (
            Value::Threshold(level),
            Value::Threshold(_),
            Control::Threshold(_) | Control::BluetoothThreshold,
        ) => power::writable_threshold(pid, level),
        (
            Value::Stages { count, active, dpi },
            Value::Stages { count: n, .. },
            Control::Stages { max, .. },
        ) => {
            (count == n || crate::catalog::can_resize_stages(pid))
                && (1..=5).contains(&count)
                && (1..=count).contains(&active)
                && dpi[..count as usize]
                    .iter()
                    .flatten()
                    .all(|v| (100..=max).contains(v))
        }
        (Value::ReceiverLeds(modes), Value::ReceiverLeds(_), _) => modes.iter().all(|&m| m <= 4),
        (Value::Effect(i, rgb), Value::Effect(..), Control::Kraken { rgb: true }) => {
            matches!(i, 1 | 2) || (matches!(i, 0 | 3) && rgb == [0; 3])
        }
        (v, Value::Effect(..) | Value::Preset(_), Control::Effect { mask, .. }) => {
            !c.live_only_for(pid) && super::presets::supported_on(pid, mask, v, Some(base))
        }
        (v, Value::Effect(..) | Value::Preset(_), Control::BluetoothEffect { mask, .. }) => {
            super::ble::lighting::supports(pid, mask, v)
                && super::PRODUCTS[&pid].diagnostic_label(c).is_some()
        }
        (Value::UsbMode(_), _, _) => false,
        (Value::Socd(mode), Value::Socd(_), Control::Gamepad(_)) => {
            crate::catalog::gamepad::socd_options(pid).contains(&mode)
        }
        (Value::Headset(field, n), Value::Headset(f, _), Control::Headset(s)) => {
            field == s && s == f && s.accepts(n)
        }
        (Value::Deadzone(n), Value::Deadzone(_), Control::Gamepad(_)) => {
            crate::catalog::gamepad::DEADZONES.contains(&n)
        }
        (Value::Motors(steps), Value::Motors(_), Control::Gamepad(_)) => {
            steps.iter().all(|&v| v <= 6)
        }
        (Value::Clutch(n), Value::Clutch(_), Control::Gamepad(_)) => {
            crate::catalog::gamepad::CLUTCH.contains(&n)
        }
        (Value::Trigger(t), Value::Trigger(_), Control::Gamepad(_)) => t.valid(),
        (Value::Polling(hz), Value::Polling(_), _) => c.rates_for(pid).contains(&hz),
        _ => std::mem::discriminant(&saved) == std::mem::discriminant(&base),
    }
}

/// Recognize only settings that another platform can save. A portable
/// preview may count and skip these if the current build lacks the control.
/// This is never a source of device capabilities or permission to write.
pub fn platform_setting(pid: u16, key: &str, value: Value) -> bool {
    use super::{camera, display, microphone};
    let valid = |c: Control, base| {
        !c.read_only() && setting_key(c) == key && compatible(pid, value, base, c)
    };
    if pid == 0x030a {
        return matches!(key, "ARGB 1 static color" | "ARGB 2 static color")
            && matches!(value, Value::BoardColor(_));
    }
    if camera::known(pid) {
        return camera::controls(pid).into_iter().any(|c| valid(c, value));
    }
    if microphone::known(pid) && microphone::usb_family(pid).is_none() {
        return microphone::fields(pid).any(|c| match c {
            Control::MicrophoneMute => valid(c, Value::Toggle(false)),
            Control::MicrophoneVolume => valid(c, Value::MicrophoneVolume(0)),
            _ => false,
        });
    }
    display::profile_controls(pid)
        .any(|c| starting_value(pid, c).is_some_and(|base| valid(c, base)))
}

/// A file may include values normally available only after reading a live
/// device. Validate the data without probing the hardware or inferring what
/// it supports from an imported file.
pub fn accepts(pid: u16, key: &str, saved: Value) -> bool {
    let Some(p) = super::PRODUCTS.get(&pid) else {
        return false;
    };
    // Older exports could contain these two fields under the Emote display
    // model. Preserve the file without projecting them onto the audio PID.
    if pid == super::emote::PID {
        return matches!(
            (key, saved),
            ("Mute microphone", Value::Toggle(_))
                | ("Microphone Volume", Value::MicrophoneVolume(0..=100))
        );
    }
    if super::microphone::usb_family(pid).is_some() {
        return false;
    }
    if key == "Lid logo" && super::system::has_logo(pid) {
        return matches!(saved, Value::Toggle(_));
    }
    let key = if key == "Saved polling (profile 1)" {
        "Polling"
    } else {
        key
    };
    if key == "Polling"
        && let Value::Polling(rate) = saved
        && super::polling::saved_rate(pid, rate)
    {
        return true;
    }
    if super::scenes::candidate(pid) {
        if key
            .strip_prefix("zone-")
            .is_some_and(|s| s.parse::<u8>().is_ok())
        {
            return matches!(saved, Value::Brightness(_));
        }
        if key
            .strip_prefix("effect-")
            .is_some_and(|s| s.parse::<u8>().is_ok())
        {
            return super::presets::supported(u16::MAX, saved);
        }
    }
    p.controls
        .iter()
        .copied()
        .filter(|c| !c.read_only() && setting_key(*c) == key)
        .any(|c| {
            use super::sound::Setting as Audio;
            let base = match c {
                Control::Stages { .. } => {
                    if matches!(saved, Value::Stages { .. }) {
                        saved
                    } else {
                        return false;
                    }
                }
                Control::Sound(Audio::Cosplay) => Value::Effect(3, [0; 3]),
                Control::Sound(Audio::Light) | Control::Zone { .. } => Value::Brightness(0),
                Control::Sound(
                    Audio::Power | Audio::Sidetone | Audio::DoNotDisturb | Audio::Mute(_),
                )
                | Control::MicMute
                | Control::MicrophoneMute => Value::Toggle(false),
                Control::Sound(Audio::SideLevel) => Value::MonitorLevel(0),
                Control::Sound(Audio::Haptic) => Value::Haptics {
                    enabled: false,
                    level: 0,
                },
                Control::Sound(Audio::Cancellation) => Value::Cancellation { state: 0, level: 0 },
                Control::Sound(Audio::Timeout | Audio::Idle) => Value::Sleep(0),
                Control::Sound(_) => Value::Monitor(0),
                Control::Camera(_) => saved,
                Control::MicrophoneVolume => Value::MicrophoneVolume(0),
                Control::Effect { .. } | Control::BluetoothEffect { .. } => {
                    Value::Effect(0, [0; 3])
                }
                Control::StreamBrightness => Value::StreamLevel(None),
                #[cfg(not(target_os = "macos"))]
                Control::BoardColor(_) => Value::BoardColor([0; 3]),
                Control::BluetoothSleep => Value::PowerMinutes(0),
                // The cushion and most Kitty editions use the full byte.
                // Only two editions of 0562 report the limited scale.
                // The actual edition is checked again on the live read.
                Control::BluetoothLight => match (pid, saved) {
                    (0x562, Value::LimitedBrightness(_)) => Value::LimitedBrightness(0),
                    _ => Value::Brightness(0),
                },
                _ => {
                    if let Some(value) = starting_value(pid, c) {
                        value
                    } else {
                        return false;
                    }
                }
            };
            // A custom curve only readable as an opaque hardware tag cannot
            // become a new custom curve on import. Live reads must still match.
            let base = if matches!((base, saved), (Value::Dynamic(_), Value::Dynamic(_))) {
                saved
            } else {
                base
            };
            compatible(pid, saved, base, c)
        })
}
