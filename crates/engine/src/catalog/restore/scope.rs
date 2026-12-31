//! What comes from the active profile, what is shared by the device on
//! this computer, and which features initialize from firmware instead.
use crate::catalog::{self, Control, PRODUCTS, listening, sound};

pub fn headset(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        matches!(p.family, "Audio" | "Earbuds" | "Audio earphones")
            && p.controls.iter().copied().any(audio_setting)
    })
}

// Keep the legacy headset preference scope distinct from newer controls.
pub fn audio_setting(c: Control) -> bool {
    use listening::Field as L;
    use sound::Setting as S;
    matches!(
        c,
        Control::Sound(
            S::Haptic
                | S::Sidetone
                | S::SideLevel
                | S::Cancellation
                | S::Idle
                | S::Power
                | S::Timeout
                | S::DoNotDisturb
        ) | Control::Haptics
            | Control::HapticGain
            | Control::HapticProfile
            | Control::PlaybackEq
            | Control::MicEq
            | Control::Headset(_)
            | Control::Valkyrie(_)
            | Control::Sidetone(_)
            | Control::Cancellation
            | Control::BluetoothSleep
            | Control::SilenceTimeout
            | Control::SilenceDetection
            | Control::DoNotDisturb
            | Control::Prompt(_)
            | Control::GameChat
            | Control::Listening(
                L::AutoPause | L::Gestures | L::Call | L::Spatial | L::Normalize | L::Latency
            )
    )
}

pub fn supported(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        !p.dedicated() && (p.switching() || p.controls.iter().any(|&c| eligible(pid, c)))
    })
}

/// loadProfileDataFromDevice selects the active slot and reads the entire
/// controller bank before the UI appears, even when local profiles exist.
pub fn firmware_profiles(model: u16) -> bool {
    matches!(
        model,
        0xa45 | 0xa4c | 0xa57 | 0xa5a | 0xa74 | 0xa7c | 0x1025 | 0x1030
    )
}

fn headset_bank(model: u16) -> bool {
    matches!(model, 0x576 | 0x579 | 0xa4e | 0xa51 | 0x101c | 0x101e)
}

/// initFromDevice is per feature. An EQ that lives in firmware does not
/// imply that the same speaker's lighting or playback timer does too.
pub fn firmware_setting(model: u16, c: Control) -> bool {
    use Control::*;
    use catalog::listening::Field as L;
    if firmware_profiles(model) {
        // This includes the global power-saving timer as well as the
        // controller's profile fields. USB mode changes are always explicit.
        return matches!(c, Gamepad(s) if !s.switches_usb());
    }
    let bank = headset_bank(model);
    match c {
        // These Blades load all three fields from the persistent bank at
        // startup. Gaming mode on the same keyboard still follows the PC.
        BladeBrightness | FunctionRow { .. } | System(catalog::system::Field::Lid) => {
            matches!(model, 0x2e0 | 0x2e1)
        }
        Sleep(_) | BluetoothMouseSleep | Timer(catalog::timers::Field::SleepTime(_), _) => {
            catalog::power::device_sleep_timer(model)
        }
        SilenceDetection | SilenceTimeout | MicEq | Listening(L::Call) => bank || model == 0x593,
        // Includes the global hardware EQ initialized from the headset.
        // The related software presets which skip the firmware read are
        // independent, even when they use the same editor.
        PlaybackEq => bank || matches!(model, 0x574 | 0x57c | 0x5ab | 0x5ad | 0xa54 | 0x1022),
        Sidetone(_) | Cancellation => bank || matches!(model, 0x593 | 0x5b9),
        Headset(_) => bank || model == 0x593,
        Prompt(_) => bank || matches!(model, 0x57c | 0xa54 | 0x1022 | 0x593),
        GameChat => bank || model == 0x587,
        Listening(L::Latency) | HeadsetIndicator(_) => bank,
        Valkyrie(catalog::valkyrie::Setting::NoiseAi) => matches!(model, 0x593 | 0x5b3 | 0x5b9),
        Processor(_) => matches!(model, 0x58e | 0x5a6),
        _ => false,
    }
}

/// Only settings with a comparable read-back can be restored. The editor
/// can also save drafts for actions which require a separate review or have
/// no reliable state query. Those must never become reconnect operations.
pub fn eligible(pid: u16, c: Control) -> bool {
    use Control::*;
    let Some(product) = PRODUCTS.get(&pid) else {
        return false;
    };
    if product.dedicated() || c.read_only() {
        return false;
    }
    if c.live_only_for(pid) {
        // This toggle has no profile draft. Only the device-wide
        // dimLighting setting is replayable, never other live actions.
        return product.model == 0xf66 && matches!(c, Timer(catalog::timers::Field::GlobalDim, _));
    }
    if firmware_setting(product.model, c) {
        // The automatic latency rule runs on this computer. Manual modes
        // must not override the firmware's current setting on arrival.
        return matches!(c, Listening(listening::Field::Latency));
    }
    match c {
        PlaybackEq | MicEq | Valkyrie(_) | Prompt(_) | Sidetone(_) | Listening(_) | GameChat
        | Cancellation | Headset(_) | Sound(_) | Haptics | HapticGain | HapticProfile
        | BluetoothSleep | SilenceDetection | SilenceTimeout | DoNotDisturb => {
            audio_setting(c) || matches!(c, Sound(sound::Setting::Light | sound::Setting::Cosplay))
        }
        Display(f) => !f.interrupting(),
        Camera(property) => {
            use catalog::camera::{Feature, Property::*};
            // Image processing uses control requests without starting video.
            // Never move the camera, widen its field of view or enable tracking.
            cfg!(any(windows, target_os = "linux"))
                && !matches!(
                    property,
                    View | Pan
                        | Tilt
                        | Zoom
                        | Isp(Feature::Tracking
                            | Feature::ViewAngle
                            | Feature::Lens
                            | Feature::ExposureLimit)
                )
        }
        // Smart Tracking on Orca sends a sensor command from the user's
        // control, not from the mat preset loaded at startup.
        Tracking => matches!(
            catalog::calibration::Family::for_pid(pid),
            Some(catalog::calibration::Family::Pixart | catalog::calibration::Family::PixartHeight)
        ),
        Seiren(f) => !matches!(
            f,
            catalog::seiren::Field::Gain
                | catalog::seiren::Field::Tap
                | catalog::seiren::Field::HighPass
        ),
        Processor(f) => !matches!(
            f,
            catalog::dsp::Field::Input | catalog::dsp::Field::Automatic
        ),
        System(
            catalog::system::Field::Lid
            | catalog::system::Field::Vapor
            | catalog::system::Field::Sleep,
        )
        | Subwoofer
        | BassBoost
        | AudioEnhancement
        | NxpLight
        | Oled(_)
        | Mixer(_)
        | MixerEffect(_)
        | Pad(_)
        | Dynamic
        | SurfaceTracking
        | Surface
        | HapticZone(_)
        | Dpi { .. }
        | Stages { .. }
        | Polling(_)
        | ProfilePolling(_)
        | FastPolling { .. }
        | GameMode { .. }
        | FunctionRow { .. }
        | BladeGame
        | CoolingLights
        | Scroll(_)
        | FreeSpin
        | Acceleration
        | SmartReel
        | Sleep(_)
        | BluetoothMouseSleep
        | Timer(..)
        | Handedness(_)
        | BluetoothThreshold
        | Threshold(_)
        | BluetoothLight
        | BluetoothEffect { .. }
        | Indicator(_)
        | FluxIndicator(_)
        | FluxColor
        | HeadsetIndicator(_)
        | ReceiverLeds
        | ProfileLed { .. }
        | Rotation
        | SwitchOptimization
        | BladeBrightness
        | BladeLogo { .. }
        | Chroma(_)
        | Kraken { .. }
        | Zone { .. }
        | Effect { .. }
        | Brightness { .. } => true,
        // A gamepad profile is safe only for the controls declared as
        // profile settings, never protocol or host mode switches.
        Gamepad(s) => s.profile_supported(),
        #[cfg(not(target_os = "macos"))]
        BoardColor(_) => true,
        #[cfg(not(target_os = "macos"))]
        BoardLeds => false,
        // Keep explicit confirmation for fan/performance modes, source
        // changes, privacy, host mixer controls and write-only commands.
        System(_)
        | Laptop(_)
        | PerformanceMode
        | SystemFans
        | MicMute
        | KeyboardMode
        | ReceiverQuality
        | StreamFirmware
        | SmartDimming
        | StreamBrightness
        | PodBattery
        | EarbudLevels
        | MicrophoneMute
        | MicrophoneVolume
        | Pump
        | Ports
        | Radiator
        | Cooler(_)
        | Fan(_)
        | Vent(_)
        | DischargeCurve
        | BluetoothBattery
        | BluetoothStages { .. }
        | BluetoothEq(_)
        | Battery(_) => false,
    }
}

pub fn multi_slot(pid: u16) -> bool {
    catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1) || catalog::onboard::bluetooth(pid)
}

/// The middleware loads device-level data separately from the active
/// profile. A connection ID selects a protocol. Its model selects the scope.
pub fn device_setting(pid: u16, c: Control) -> bool {
    use Control::*;
    use listening::Field as L;
    use sound::Setting as S;
    let Some(p) = PRODUCTS.get(&pid) else {
        return false;
    };
    let model = p.model;
    // ProtocolAudio models with a device-wide EQ bank and shared controls
    // for PC, console and Bluetooth playback.
    let shared_audio = headset_bank(model);
    match c {
        Tracking | Surface | SurfaceTracking | Oled(_) => true,
        // dimLighting, powerSaving and powerSavingValue are read from the
        // outer object. Device-owned sleep timers are excluded by eligible.
        Sleep(_) | BluetoothMouseSleep | Timer(..) | BluetoothSleep => true,
        Threshold(_) | BluetoothThreshold => {
            matches!(model, 0x59 | 0x70 | 0xaa | 0xcc | 0xd6 | 0xb00a)
        }
        Sound(S::Power | S::Timeout) => model == 0x52d,
        Sound(S::Idle) | SilenceDetection | SilenceTimeout => {
            !matches!(model, 0x548 | 0x54a | 0x57c | 0x1022)
        }
        // Some devices copy the active profile's audioHapticIntensity into
        // the root on selection (isProfileBased), including regional levels.
        Haptics | HapticProfile | HapticGain | HapticZone(_) => {
            matches!(model, 0x567 | 0x59f | 0xf45)
        }
        MicEq => shared_audio || model == 0x593,
        PlaybackEq => shared_audio || model == 0x574,
        HeadsetIndicator(_) | Listening(L::Latency) => shared_audio,
        Listening(L::Call) => shared_audio || model == 0x593,
        Headset(_) => shared_audio || matches!(model, 0x593 | 0x5b9),
        Cancellation => matches!(model, 0x576 | 0x593 | 0xa4e | 0x101c),
        Prompt(_) => shared_audio || matches!(model, 0x593 | 0x5b3 | 0xa54),
        Sidetone(_) | Sound(S::Sidetone | S::SideLevel) => shared_audio || model == 0x5b3,
        Valkyrie(
            catalog::valkyrie::Setting::Monitoring | catalog::valkyrie::Setting::Sidetone(_),
        ) => model == 0x5b3,
        _ => false,
    }
}
