//! Product recognition and narrowly scoped HID capabilities. Only the table
//! compiled into this binary can opt a product into an additional control.
use crate::{link::Link, model::ROUTES};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, sync::LazyLock};

mod accessory;
pub mod advanced;
#[cfg(not(target_os = "macos"))]
pub(crate) mod asrock;
mod audio;
pub mod audio_presence;
pub mod backlight;
pub mod bands;
pub(crate) mod battery;
pub use battery::{Battery, Charge};
pub mod ble;
pub mod board_ports;
pub mod buttons;
pub mod calibration;
pub mod camera;
pub mod components;
mod connection;
pub use connection::AssignmentSupport;
#[cfg(test)]
mod device_files;
#[cfg(windows)]
mod devnode;
pub mod display;
pub mod dsp;
#[cfg(any(windows, test))]
pub mod dynamic_lighting;
mod elite_lighting;
pub mod emote;
pub mod firmware;
pub mod freyja;
pub mod game_audio;
pub mod gamepad;
pub mod gaming;
pub mod hanbo;
pub mod headset;
mod keyswitch;
pub mod kraken;
pub(crate) mod legacy_matrix;
pub mod levels;
pub mod listening;
pub mod microphone;
pub mod mixer;
pub(crate) mod mode_slider;
pub mod noise;
pub mod nxp;
pub mod oled;
pub mod onboard;
mod onboard_settings;
pub mod pad;
mod pictures;
pub mod polling;
pub mod power;
pub mod presets;
pub mod prompts;
pub mod quick_lighting;
mod readback;
mod receiver_leds;
pub use readback::{Readback, WriteEvidence};
pub mod restore;
pub mod room_lights;
pub mod saved;
pub mod scenes;
pub mod scroll;
pub mod seiren;
pub mod sensitivity;
pub mod serial;
pub mod sidetone;
pub mod smart_dimming;
pub mod sound;
pub mod speakers;
pub mod stream;
pub mod strips;
pub mod switchblade;
pub mod system;
pub mod timers;
pub mod turn;
#[cfg(test)]
mod turret_tests;
pub mod units;
#[cfg(windows)]
mod usb_windows;
pub mod valkyrie;
pub mod vent;
pub mod vibration;
#[cfg(windows)]
pub(crate) mod winrt;
pub use power::{sleep_seconds, threshold_percent, threshold_raw};
mod stages;

/// The BlackShark V3 X firmware stores its silence timeout in seconds.
pub const HEADSET_TIMEOUTS: [u16; 4] = [900, 1800, 2700, 3600];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    PlaybackEq,
    MicEq,
    Valkyrie(valkyrie::Setting),
    Prompt(prompts::Setting),
    Sidetone(sidetone::Field),
    Listening(listening::Field),
    Processor(dsp::Field),
    GameChat,
    System(system::Field),
    Laptop(system::panel::Field),
    PerformanceMode,
    SystemFans,
    Cancellation,
    Oled(oled::Setting),
    Subwoofer,
    BassBoost,
    AudioEnhancement,
    Headset(headset::Setting),
    Gamepad(gamepad::Setting),
    Camera(camera::Property),
    Display(display::Field),
    Sound(sound::Setting),
    NxpLight,
    MicMute,
    StreamFirmware,
    StreamBrightness,
    #[cfg(not(target_os = "macos"))]
    BoardLeds,
    #[cfg(not(target_os = "macos"))]
    BoardColor(u8),
    Mixer(u8),
    MixerEffect(mixer::Effect),
    Seiren(seiren::Field),
    Pad(pad::Field),
    PodBattery,
    BluetoothBattery,
    BluetoothMouseSleep,
    BluetoothThreshold,
    BluetoothStages {
        editable: bool,
    },
    BluetoothLight,
    BluetoothEffect {
        zone: u8,
        mask: u16,
    },
    BluetoothSleep,
    BluetoothEq(ble::equalizer::Side),
    MicrophoneMute,
    MicrophoneVolume,
    Haptics,
    HapticZone(freyja::Zone),
    HapticGain,
    HapticProfile,
    Dpi {
        tx: u8,
        max: u16,
    },
    Stages {
        tx: u8,
        max: u16,
    },
    Polling(u8),
    ProfilePolling(polling::Profile),
    FastPolling {
        tx: u8,
        max: u16,
        store_tx: Option<u8>,
        query: polling::Query,
    },
    GameMode {
        live: bool,
    },
    /// A swap changes the primary row. Blade state uses a selector and
    /// can be a function-key indicator on firmware that remaps in software.
    FunctionRow {
        selector: Option<u8>,
        tx: u8,
    },
    BladeGame,
    Pump,
    CoolingLights,
    Ports,
    Radiator,
    Cooler(hanbo::Part),
    Fan(u8),
    Vent(u8),
    Scroll(scroll::Field),
    SmartDimming,
    FreeSpin,
    Acceleration,
    SmartReel,
    Timer(timers::Field, u8),
    Handedness(u8),
    Sleep(u8),
    SilenceDetection,
    SilenceTimeout,
    DoNotDisturb,
    Threshold(u8),
    Indicator(u8),
    DischargeCurve,
    FluxIndicator(u8),
    FluxColor,
    HeadsetIndicator(u8),
    ReceiverLeds,
    ReceiverQuality,
    ProfileLed {
        number: u8,
        led: u8,
    },
    Dynamic,
    Rotation,
    Tracking,
    Surface,
    SurfaceTracking,
    SwitchOptimization,
    KeyboardMode,
    BladeBrightness,
    BladeLogo {
        inverted: bool,
    },
    Chroma(u8),
    Kraken {
        rgb: bool,
    },
    Zone {
        tx: u8,
        zone: u8,
    },
    Effect {
        tx: u8,
        zone: u8,
        mask: u16,
    },
    Battery(u8),
    Brightness {
        tx: u8,
        extended: bool,
        zone: u8,
    },
    EarbudLevels,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Value {
    ChargingLevels([u8; 2]),
    Seiren(seiren::Field, u8),
    Cancellation {
        state: u8,
        level: u8,
    },
    SpeakerEq(speakers::Curve),
    NommoEq(speakers::v2::Equalizer),
    SoundbarEq(speakers::leviathan::Equalizer),
    AudioEnhancement(speakers::nommo::Equalizer),
    HeadphoneEq(valkyrie::Bank),
    BandEq(bands::Bank),
    MicEq(bands::mic::Bank),
    #[serde(skip)]
    BluetoothEq(ble::equalizer::Curve),
    StoredEq(bands::order::Board),
    StoreEq(bands::order::Edit),
    Oled(oled::Setting, u8),
    MonitorLevel(u8),
    AudioMode(listening::Mode),
    /// Local policy. Never encoded as a third state on a binary device control.
    GameOnly,
    Processor(dsp::Setting),
    Optimizer(system::Optimizer),
    Laptop(system::panel::Setting),
    PerformanceMode(system::cooling::Setting),
    SystemFans([u16; 4]),
    Logo(system::Logo),
    VaporSleep {
        mode: u8,
        minutes: u8,
    },
    Subwoofer(u8),
    Headset(headset::Setting, u16),
    Camera(u8),
    Optics(camera::Dial),
    Picture(camera::Picture),
    Framing(camera::Framing),
    Panel(display::Panel),
    Monitor(u8),
    StreamFirmware([u8; 3]),
    StreamLevel(Option<u8>),
    BoardLeds([u8; 2]),
    BoardColor([u8; 3]),
    ChargeLevel(u8),
    LimitedBrightness(u8),
    PowerMinutes(u8),
    MicrophoneVolume(u8),
    HapticProfile(vibration::Profile),
    NxpLight(nxp::Effect),
    Haptics {
        enabled: bool,
        level: u8,
    },
    Pump(u16, u16),
    CoolingLights(u8, u8),
    Ports(strips::Ports),
    Cooler(hanbo::Setting),
    FanSpeed(u16),
    Vent(vent::Reading),
    Dpi(u16, u16),
    Stages {
        active: u8,
        count: u8,
        dpi: [[u16; 2]; 5],
    },
    Toggle(bool),
    Socd(gamepad::Socd),
    Deadzone(u8),
    Clutch(u8),
    Motors([u8; 4]),
    UsbMode(gamepad::UsbMode),
    Trigger(gamepad::Trigger),
    Sleep(u16),
    Threshold(u8),
    Chemistry(power::Chemistry),
    Indicator(u8),
    ReceiverLeds([u8; 3]),
    ReceiverQuality(u8),
    Dynamic(advanced::Dynamic),
    Rotation(bool, i8),
    #[serde(alias = "V2Tracking")]
    Tracking(calibration::Distances),
    Mat(calibration::surfaces::Setting),
    SurfaceTracking(Option<u8>),
    /// Legacy experimental native dimming preference (enabled, percent).
    SmartDimming(bool, u8),
    WheelModes(scroll::Cycle),
    WheelLevel(u8),
    SwitchOptimization(bool),
    Polling(u16),
    Battery(u8, Charge),
    Brightness(u8),
    Effect(u8, [u8; 3]),
    Preset(presets::Preset),
    /// Legacy local fullscreen policy; never sent to the device.
    FullscreenOnly,
    EarbudLevels([Option<u8>; 2]),
    WindowsMode(bool),
}
impl Value {
    pub fn earbud_display(
        levels: [Option<u8>; 2],
        [left, right, unavailable]: [&str; 3],
    ) -> String {
        let [a, b] = levels.map(|n| n.map_or_else(|| unavailable.to_owned(), |n| format!("{n}%")));
        format!("{left} {a} · {right} {b}")
    }

    pub fn receiver_label(mode: u8) -> &'static str {
        match mode {
            0 => "Off",
            1 => "Battery",
            2 => "Connection",
            3 => "Polling rate",
            4 => "DPI",
            _ => "Unknown",
        }
    }

    pub fn display_for(self, pid: u16) -> String {
        if let Self::Threshold(raw) = self {
            return format!("{}% battery", power::threshold_percent_for(pid, raw));
        }
        self.display()
    }

    pub fn display(self) -> String {
        match self {
            Self::SmartDimming(on, level) => {
                format!("{} · {}%", if on { "On" } else { "Off" }, level)
            }
            Self::Seiren(field, index) => field
                .options()
                .get(usize::from(index))
                .copied()
                .unwrap_or("Unknown microphone state")
                .into(),
            Self::Cancellation { state, level } => match state {
                0 => "Off".into(),
                noise::AMBIENT => "Ambient".into(),
                _ if level > 1 && level <= 10 => format!("ANC • {level}"),
                _ => "ANC".into(),
            },
            Self::ChargingLevels([a, b]) => {
                let percent = |v: u8| (u16::from(v) * 100).div_ceil(255);
                if a == b {
                    format!("{}%", percent(a))
                } else {
                    format!("Charging {}% · Fast charging {}%", percent(a), percent(b))
                }
            }
            Self::HapticProfile(profile) => profile.display(),
            Self::NxpLight(fx) => fx.label().into(),
            Self::Haptics { enabled, level } => {
                if enabled {
                    format!("Intensity {level}")
                } else {
                    "Off".into()
                }
            }
            Self::MicrophoneVolume(n) | Self::Monitor(n) => format!("{n}%"),
            Self::BoardLeds(counts) => board_ports::description(counts),
            Self::BoardColor([r, g, b]) => format!("#{r:02X}{g:02X}{b:02X}"),
            Self::StreamLevel(None) => "Brightness unavailable for readback".into(),
            Self::StreamLevel(Some(n)) => format!("{n}/10"),
            Self::StreamFirmware([major, minor, patch]) => format!("{major}.{minor}.{patch}"),
            Self::LimitedBrightness(raw) => {
                format!("{}% brightness", (u16::from(raw) * 100 + 76) / 153)
            }
            Self::ChargeLevel(level) => format!("{level}%"),
            Self::PowerMinutes(n) => {
                if n == 0 {
                    "Off".into()
                } else {
                    format!("{n} min")
                }
            }
            Self::Camera(n) => n.to_string(),
            Self::Panel(v) => v.description(),
            Self::Optics(d) => d.label(),
            Self::Framing(view) => view.label(),
            Self::Picture(pic) => {
                format!("{} · {} · {}", pic.levels[0], pic.levels[1], pic.levels[2])
            }
            Self::Pump(tenths, rpm) => format!("{rpm} RPM · {}.{} °C", tenths / 10, tenths % 10),
            Self::Ports(v) => v.title(),
            Self::CoolingLights(pump, fan) => format!("Pump {pump}% · Fan {fan}%"),
            Self::Cooler(s) => s.mode.label().to_owned(),
            Self::Vent(level) => level.title(),
            Self::FanSpeed(rpm) => format!("{rpm} RPM"),
            Self::Dpi(x, y) => format!("{x} × {y} DPI"),
            Self::Stages { active, count, dpi } => dpi
                .iter()
                .take(usize::from(count))
                .enumerate()
                .map(|(i, &[x, y])| {
                    let pair = if x == y {
                        x.to_string()
                    } else {
                        format!("{x} × {y}")
                    };
                    if i + 1 == usize::from(active) {
                        format!("[{pair}]")
                    } else {
                        pair
                    }
                })
                .collect::<Vec<_>>()
                .join(" · "),
            Self::Toggle(on) => if on { "On" } else { "Off" }.into(),
            Self::Socd(mode) => mode.label().into(),
            Self::Trigger(value) => value.describe(),
            Self::SpeakerEq(c) => c.describe(),
            Self::NommoEq(eq) => eq.describe(),
            Self::SoundbarEq(eq) => eq.describe(),
            Self::AudioEnhancement(c) => c.describe(),
            Self::HeadphoneEq(c) => c.describe(),
            Self::BandEq(c) => c.display(),
            Self::MicEq(c) => c.display(),
            Self::BluetoothEq(c) => c.display(),
            Self::StoredEq(b) => {
                let status = match b.processing {
                    Some(true) => " · Onboard EQ on",
                    Some(false) => " · Onboard EQ off",
                    None => "",
                };
                format!("{} · {} stored{status}", b.title(), b.count())
            }
            Self::StoreEq(action) => action.label().into(),
            Self::MonitorLevel(n) => n.to_string(),
            Self::AudioMode(mode) => mode.label().into(),
            Self::GameOnly => "Enable in-game".into(),
            Self::Processor(v) => v.summary(),
            Self::PerformanceMode(s) => s.display(),
            Self::Laptop(s) => s.label().into(),
            Self::SystemFans(v) => system::cooling::rpms(v),
            Self::Optimizer(s) => s.display(),
            Self::Logo(s) => s.name().into(),
            Self::VaporSleep { mode, minutes } => match mode {
                0 => "Off".into(),
                1 => "On".into(),
                _ => format!("{minutes} min"),
            },
            Self::Subwoofer(n) => n.to_string(),
            Self::Headset(s, raw) => s.describe(raw),
            Self::Oled(s, raw) => s.describe(raw),
            Self::UsbMode(m) => m.label().to_owned(),
            Self::Motors([0, 0, 0, 0]) => "Off".to_owned(),
            Self::Motors(steps) if steps.iter().all(|n| *n == steps[0]) => {
                format!("{} / 6", steps[0])
            }
            Self::Motors([a, b, c, d]) => format!("High R/L {a}/{b} · Low R/L {c}/{d}"),
            Self::Deadzone(pct) | Self::Clutch(pct) => format!("{pct}%"),
            Self::Dynamic(v) => v.label(),
            Self::Rotation(true, angle) => format!("{angle}°"),
            Self::Rotation(false, _) => "Off".into(),
            Self::Tracking(v) => v.label(),
            Self::Mat(m) => m.description().into(),
            Self::SurfaceTracking(None) => "Automatic".into(),
            Self::SurfaceTracking(Some(n)) => format!("Manual · {n}/10"),
            Self::WheelModes(v) => v.label(),
            Self::WheelLevel(v) => format!("{}/5", v.saturating_add(1)),
            Self::SwitchOptimization(gaming) => if gaming { "Gaming" } else { "Typing" }.into(),
            Self::WindowsMode(windows) => if windows { "Windows" } else { "Mac" }.into(),
            Self::ReceiverLeds(modes) => modes.map(Self::receiver_label).join(" · "),
            Self::ReceiverQuality(q) => format!("{q}/4"),
            Self::Sleep(0) => "Off".into(),
            Self::Sleep(seconds) => format!("{} min {} sec", seconds / 60, seconds % 60),
            Self::Threshold(level) => format!("{}% battery", threshold_percent(level)),
            Self::Chemistry(kind) => kind.name().into(),
            Self::Indicator(mode) => match mode {
                1 => "Connection status",
                2 => "Battery level",
                3 => "Low battery warning",
                _ => "Unknown indicator",
            }
            .into(),
            Self::Polling(rate) => format!("{rate} Hz"),
            Self::Battery(level, charge) => charge.label().map_or_else(
                || format!("{level}%"),
                |label| format!("{level}% • {label}"),
            ),
            Self::EarbudLevels(levels) => {
                Self::earbud_display(levels, ["Left", "Right", "Unavailable"])
            }
            Self::Preset(p) => p.summary(),
            Self::Effect(id, [r, g, b]) => match id {
                0 => "Off".into(),
                1 => format!("Static #{r:02X}{g:02X}{b:02X}"),
                2 => format!("Breathing #{r:02X}{g:02X}{b:02X}"),
                3 => "Spectrum".into(),
                8 => "Custom lighting (mode 8)".into(),
                _ => "Unsupported".into(),
            },
            Self::Brightness(level) => format!("{:.1}% brightness", f32::from(level) / 2.55),
            Self::FullscreenOnly => "Fullscreen only".into(),
        }
    }
}

#[derive(Debug)]
pub struct Product {
    pub pid: u16,
    pub model: u16,
    pub variant: &'static str,
    pub family: &'static str,
    pub name: &'static str,
    pub bluetooth: bool,
    interface: Option<i32>,
    pub controls: Vec<Control>,
}
impl Product {
    /// Private diagnostics may name a catalog control or a known child of
    /// an advertised endpoint. Never format device bytes, masks or errors.
    /// A label is not permission to operate the control.
    pub fn diagnostic_label(&self, control: Control) -> Option<&'static str> {
        // On Blades the lid switch and Chroma zone 4 have similar labels
        // but use independent commands. Keep their stored keys unchanged.
        let label = || match control {
            Control::System(system::Field::Lid) => "Lid logo effect",
            Control::Effect { zone: 4, .. } if self.family == "Laptop" => "Chroma logo effect",
            _ => control.label(),
        };
        if let Control::Gamepad(bound) = control {
            // Reads bind the slot, peer and alternate trigger state. Match only
            // the advertised field for diagnostics, never for a device write.
            return self.controls.iter().find_map(|c| match c {
                Control::Gamepad(template) if template.same_field(bound) => Some(template.label()),
                _ => None,
            });
        }
        if self.controls.contains(&control)
            || control.polling_control() && self.controls.iter().any(|c| c.polling_control())
        {
            return Some(label());
        }
        if let Control::BluetoothEffect { zone, mask } = control {
            return self
                .controls
                .iter()
                .any(|candidate| {
                    matches!(*candidate, Control::BluetoothEffect { zone: z, mask: all }
                    if zone == z && mask != 0 && mask & !all == 0)
                })
                .then(label);
        }
        let (Control::Zone { tx, zone } | Control::Effect { tx, zone, .. }) = control else {
            return None;
        };
        if self.controls.contains(&Control::Chroma(tx)) {
            let allowed = if let Some(matrix) = legacy_matrix::find(self.pid) {
                matrix.accepts(tx, zone)
            } else if let Some((expected, _)) = keyboard_backlight(self.pid) {
                expected == tx && zone == 5
            } else {
                supported_region(self.pid, tx, zone)
            };
            return allowed.then(label);
        }
        (matches!(control, Control::Effect { .. })
            && self.controls.iter().any(|&c| {
                quick_lighting::fixed_effect(self.pid, c) == Some(control)
                    || self.pid == elite_lighting::PID
                        && c == Control::Brightness {
                            tx,
                            zone,
                            extended: true,
                        }
            }))
        .then(label)
    }

    pub fn open_controls(&self) -> Result<Link> {
        ensure!(
            kraken::route(self.pid).is_none(),
            "Use the headset output and input reports"
        );
        let interface = self.interface.context("No registered controls")?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(link) = crate::simulation::next_control_link(self.pid) {
            return Ok(link);
        }
        let io = if self.pid == 0x53e {
            mixer::open(self.pid, interface)?
        } else if let Some(layout) = gamepad::layout(self.pid) {
            gamepad::open(self.pid, layout)?
        } else if let Some(layout) = audio::layout(self.pid) {
            audio::open(self.pid, layout)?
        } else {
            crate::link::open_interface(self.pid, interface, None)?
        };
        Ok(Link { pid: self.pid, io })
    }
    pub fn battery_control(&self) -> Option<&Control> {
        self.controls.iter().find(|c| c.is_battery())
    }
    pub fn dedicated(&self) -> bool {
        ROUTES.iter().any(|r| r.pid == self.pid)
    }
    pub fn mouse_receiver(&self) -> bool {
        // Radio-only mice have no separate receiver entry. Their published
        // productId and dongleId match, even though the route is marked Main.
        self.family == "Mouse"
            && (self.variant == "Receiver"
                || matches!(
                    self.pid,
                    0x62 | 0x83
                        | 0x94
                        | 0x9a
                        | 0x9c
                        | 0xb4
                        | 0xb8
                        | 0xb9
                        | 0xdd
                        | 0xe0
                        | 0xb005
                        | 0xb007
                ))
    }
    /// A Bluetooth address label does not imply a usable BLE transport.
    /// 0A65 belongs to both Hammerhead V3 X variants. Never open it as either.
    pub fn bluetooth_address(&self) -> bool {
        self.bluetooth || self.pid == 0x0a65
    }
    // The dashboard also assigns catalog IDs to devices without a
    // corresponding Razer USB endpoint.
    pub fn connection_id(&self) -> String {
        if let Some((_, port)) = display::port(self.pid) {
            return format!("RZR{:04X} · {port}", self.pid);
        }
        match self.pid {
            0x30a => "USB 26CE:01A2".into(),
            0x301 => "Hue Bridge · Local network".into(),
            id if room_lights::supported(id) => format!("Wi-Fi {id:04X}"),
            id if self.bluetooth_address() => format!("Bluetooth {id:04X}"),
            id if display::supported(id) => {
                format!("Display · DDC/CI and USB lighting: 1532:{id:04X}")
            }
            id if self.family == "Other" => format!("Catalog ID {id:04X}"),
            id => format!("USB 1532:{id:04X}"),
        }
    }
    pub fn has_hardware(&self) -> bool {
        !self.controls.is_empty()
            || self.can_write()
            || onboard::bluetooth(self.pid)
            || self.pid == emote::PID
    }
    /// Includes desktop profiles and system mixer settings. A test of
    /// controller inputs alone does not provide adjustable controls.
    pub fn has_controls(&self) -> bool {
        self.has_hardware()
            || crate::catalog::levels::standalone(self.pid)
            || (self.variant == "Other"
                && crate::game_keys::assignments::supported(self)
                && self.can_assign())
    }

    /// These console and Bluetooth IDs name a PC model for identification
    /// only. Its PC layout, editable profiles and inputs do not transfer.
    pub fn controller_mode_only(&self) -> bool {
        matches!(self.family, "Gamepad" | "Arcade controller")
            && matches!(self.variant, "Xbox" | "PS" | "BLE")
            && self.interface.is_none()
            && self.controls.is_empty()
    }

    /// The GATT preset mask bounds what a fresh lighting query may enable.
    pub fn bluetooth_presets(&self) -> Option<u16> {
        self.controls.iter().find_map(|c| match *c {
            Control::BluetoothEffect { mask, .. } => Some(mask),
            _ => None,
        })
    }
    /// Captured cards describe a product. A connection can rule out a
    /// particular editor even when it shares the model's other local fields.
    /// A shared registry can describe controls absent from this connection.
    pub fn panel_unavailable(&self, title: &str) -> bool {
        self.controller_mode_only()
            || self.family == "Gamepad"
                && self.variant == "Receiver"
                && matches!(title, "Wireless Power Saving" | "Controller Modes")
            || self.bluetooth
                && (title == "Wired Polling Rate"
                    || title == "Sensitivity"
                        && self
                            .controls
                            .contains(&Control::BluetoothStages { editable: true })
                    || matches!(title, "Brightness" | "Switch Off Lighting" | "ARGB Port")
                        && self.bluetooth_presets().is_some())
    }

    /// Older controllers offer an optional driver readout, never a
    /// settings editor or assignments inferred from a newer controller.
    pub fn controller_test_only(&self) -> bool {
        self.variant == "Other"
            && self.interface.is_none()
            && gamepad::input::supported(self.pid)
            && self.layout().buttons.is_empty()
            && !self.has_hardware()
    }
    /// Direct editor and onboard commands. Separate sessions own the
    /// lifetime and restoration of fan programs and accessory mode changes.
    pub fn can_write(&self) -> bool {
        self.dedicated()
            || switchblade::supported(self.pid)
            || onboard::spec(self.pid).is_some()
            || (onboard::bluetooth(self.pid) && onboard::MODELS[&self.model].slots > 1)
            || self.pid == 0x301
            || self.controls.iter().any(|c| !c.read_only())
            || room_lights::supported(self.pid)
            || crate::pairing::RECEIVERS.iter().any(|r| r.0 == self.pid)
    }
    pub fn separate_actions(&self) -> &'static [&'static str] {
        if self.pid == emote::PID {
            &["Microphone display"]
        } else if switchblade::supported(self.pid) {
            &["Show key icons", "Show trackpad image"]
        } else if speakers::v2::lighting(self.pid) {
            &["Stream left and right speaker lighting (no color readback)"]
        } else if self.pid == gamepad::lighting::PID {
            &[
                "Switch to Xbox mode (wired)",
                "Active profile lighting",
                #[cfg(any(windows, target_os = "linux"))]
                "Audio-reactive pulses (wired)",
            ]
        } else if gamepad::xbox::route(self.pid).is_some_and(|pair| pair.pc == self.pid) {
            &["Switch to Xbox mode (wired)"]
        } else if freyja::supported(self.pid) {
            &["Test haptic zones", "Audio-reactive pulses"]
        } else if self.controls.contains(&Control::PodBattery) {
            &["Start Bluetooth pairing", "Switch to Audio mode"]
        } else if self.controls.iter().any(|c| matches!(c, Control::Vent(_))) {
            &["Start fan program", "Restore fan settings"]
        } else {
            &[]
        }
    }
    pub fn keyboard_pairing(&self) -> bool {
        crate::pairing::KEYBOARDS
            .iter()
            .any(|&(radio, _)| crate::pairing::supports(self.pid, radio))
    }

    pub fn support(&self) -> String {
        self.support_labels().join(" · ")
    }

    /// Keep each feature intact for translation. Some control names themselves contain " · ".
    pub fn support_labels(&self) -> Vec<String> {
        if self.pid == emote::PID {
            return vec!["Microphone display".into()];
        }
        if switchblade::supported(self.pid) {
            return vec!["10 dynamic keys · Local assignments and macros · Key icons (115×115) · Trackpad LCD (800×480)".into()];
        }
        if self.controls.contains(&Control::PodBattery) {
            return vec!["Bluetooth · Battery · Command mode · Audio mode · Pairing".into()];
        }
        if self.pid == vent::PWM && self.controls.contains(&Control::Vent(1)) {
            return vec!["Fan speed and duty · Manual control · Temperature curves".into()];
        }
        if self.controls.is_empty() && onboard::spec(self.pid).is_some() {
            return vec!["Onboard profiles".into()];
        }
        if self.pid == 0x301 {
            return vec!["Hue Bridge · Local network".into()];
        }
        if room_lights::supported(self.pid) {
            return vec!["Wi-Fi lighting".into()];
        }
        if crate::pairing::RECEIVERS.iter().any(|r| r.0 == self.pid) {
            let mut labels = if self.pid == crate::pairing::HYPERPOLLING {
                vec!["Mouse or keyboard pairing (firmware dependent)"]
            } else if self.keyboard_pairing() {
                vec!["Multi-Device Pairing", "Keyboard + mouse"]
            } else {
                vec!["Mouse pairing"]
            };
            if self.dedicated() {
                labels.push("Dedicated editor");
            }
            labels.extend(self.controls.iter().map(|c| c.label()));
            return labels.into_iter().map(str::to_owned).collect();
        }
        if self.dedicated() {
            return vec!["Dedicated editor".into()];
        }
        if self.controls.is_empty() && levels::standalone(self.pid) {
            return vec![levels::SYSTEM_AUDIO.into()];
        }
        if self.controls.is_empty() && !onboard::bluetooth(self.pid) {
            let inputs = self.assignment_support();
            return vec![
                if self.controller_test_only()
                    || self.controller_mode_only() && gamepad::input::supported(self.pid)
                {
                    "USB ID · Optional input test"
                } else if inputs.local > 0 {
                    "Local assignments only"
                } else if inputs.linked > 0 {
                    "Linked Games"
                } else if inputs.offline > 0 {
                    "Edit assignments offline"
                } else {
                    "Identification only"
                }
                .into(),
            ];
        }
        let mut labels = self
            .controls
            .iter()
            .map(|c| {
                if c.read_only() {
                    format!("{} (read only)", c.label())
                } else {
                    c.label().into()
                }
            })
            .collect::<Vec<_>>();
        if onboard::bluetooth(self.pid) {
            labels.insert(0, "Bluetooth".into());
            labels.insert(
                1,
                if onboard::MODELS[&self.model].slots > 1 {
                    "Profile switching"
                } else {
                    "Profile inventory"
                }
                .to_owned(),
            );
        }
        if levels::standalone(self.pid) {
            labels.push(levels::SYSTEM_AUDIO.into());
        }
        if crate::product::legacy_keyboard_layout(self.model).is_some() {
            labels.push("Local key remapping".into());
            if self.layout().buttons.iter().any(|b| b.id == "DKM_M_01") {
                labels.push("Local macros including M1–M5".into());
            } else {
                labels.push("Local macros".into());
            }
        } else if crate::product::legacy::mouse(self.model) {
            labels.push("Local button playback".into());
            labels.push("Local macros".into());
        }
        labels
    }
}

fn table() -> Result<BTreeMap<u16, Product>> {
    let mut all = BTreeMap::new();
    for row in include_str!("../../../devices/catalog.tsv")
        .lines()
        .filter(|r| !r.starts_with('#'))
    {
        let fields: [&str; 12] = row
            .split('\t')
            .collect::<Vec<_>>()
            .try_into()
            .ok()
            .context("Catalog columns")?;
        let [
            pid,
            model,
            variant,
            family,
            interface,
            max,
            primary,
            poll,
            battery,
            chroma,
            options,
            name,
        ] = fields;
        let pid = u16::from_str_radix(pid, 16)?;
        let model = u16::from_str_radix(model, 16)?;
        let max = max.parse::<u16>()?;
        let interface = if interface == "-" {
            None
        } else {
            // Some keyboard generations expose a different collection to
            // HIDAPI on Windows. Never try other interfaces on failure.
            let endpoint = match interface.split_once('/') {
                Some((unix, windows)) => {
                    if cfg!(windows) {
                        windows
                    } else {
                        unix
                    }
                }
                None => interface,
            };
            Some(endpoint.parse::<i32>()?)
        };
        let tx = |s: &str| -> Result<u8> {
            let id = u8::from_str_radix(s, 16)?;
            ensure!(matches!(id, 0x1f | 0x3f | 0x9f | 0xff), "Unknown address");
            Ok(id)
        };
        let brightness = |code: &str| -> Result<Control> {
            ensure!(
                code.len() == 5 && code.is_ascii() && code.starts_with(['E', 'S']),
                "Invalid lighting definition"
            );
            let zone = u8::from_str_radix(&code[3..], 16)?;
            ensure!(
                matches!(zone, 0 | 1 | 4 | 5 | 16 | 17) || (pid == 0xa4 && code == "EFF0F"),
                "Invalid lighting zone"
            );
            Ok(Control::Brightness {
                tx: tx(&code[1..3])?,
                extended: code.starts_with('E'),
                zone,
            })
        };
        let mut controls = vec![];
        if max != 0 {
            ensure!(
                family == "Mouse" && (100..=50000).contains(&max),
                "Invalid DPI"
            );
            controls.push(Control::Dpi {
                tx: if primary == "00" && matches!(pid, 0x63 | 0x69 | 0x74 | 0x75 | 0x93 | 0xa22) {
                    0
                } else {
                    tx(primary)?
                },
                max,
            });
        } else if primary != "-" {
            ensure!(
                matches!(
                    family,
                    "Keyboard" | "Keypad" | "Accessory" | "Mouse mat" | "eGPU"
                ) || (matches!(
                    pid,
                    0x532 | 0x55a | 0x55c | 0x5a3 | 0x5b6 | 0x5b9 | 0x59f | 0x5ab | 0x5ad
                ) && primary == "E1F00"),
                "Invalid lighting definition"
            );
            controls.push(brightness(primary)?);
        }
        // These direct mouse endpoints use the low transaction range.
        // The first sequence byte is 00. Do not extend that to other controls.
        let polling_tx = |value: &str| match (pid, value) {
            (0x46 | 0x63 | 0x69 | 0x74 | 0x75 | 0x93 | 0xa22, "00") => Ok(0),
            _ => tx(value),
        };
        if let Some(profile) = poll.strip_prefix('P') {
            // These specific USB endpoints use the profile polling
            // command, not the legacy or high-speed polling command.
            ensure!(
                family == "Mouse" || pid == 0x2b3,
                "Invalid profile polling route"
            );
            controls.push(Control::ProfilePolling(polling::Profile::new(
                model,
                polling_tx(profile)?,
            )?));
        } else if poll != "-" {
            let mut parts = poll.split('/');
            let address = polling_tx(parts.next().unwrap())?;
            if let Some(limit) = parts.next() {
                let max = limit.parse()?;
                let store_tx = parts.next().map(tx).transpose()?;
                ensure!(
                    (matches!(max, 1000 | 8000)
                        || max == 4000 && matches!(pid, 0x2c9 | 0x2d2 | 0x2d5 | 0x2b4))
                        && parts.next().is_none()
                        && (matches!(
                            (family, store_tx),
                            ("Keyboard", None) | ("Mouse", Some(0x1f | 0xff))
                        ) || (family == "Keypad" && pid == 0x2eb && store_tx.is_none())),
                    "Invalid extended polling route"
                );
                controls.push(Control::FastPolling {
                    tx: address,
                    max,
                    store_tx,
                    query: polling::Query::Standard,
                });
            } else {
                ensure!(family == "Mouse", "Invalid legacy polling route");
                controls.push(Control::Polling(address));
            }
        }
        if battery != "-" {
            ensure!(
                matches!(family, "Mouse" | "Keyboard")
                    || matches!(pid, 0x570 | 0x5a2)
                    || audio::valkyrie(pid),
                "Invalid power route"
            );
            let address = match battery::address(pid) {
                Some(base) => {
                    ensure!(
                        u8::from_str_radix(battery, 16)? == base,
                        "Invalid power route"
                    );
                    base
                }
                None => tx(battery)?,
            };
            controls.push(Control::Battery(address))
        }
        for opt in options.split(',') {
            let (feature, arg) = opt.split_once('=').unwrap_or((opt, ""));
            ensure!(
                matches!(
                    feature,
                    "hand" | "timers" | "stages" | "sleep" | "threshold" | "indicator" | "led"
                ) || opt == feature,
                "Unexpected argument on {pid:04X}"
            );
            match feature {
                "-" if options == "-" => (),
                "auto-sleep"
                    if matches!((pid, family), (0x55e, "Speaker") | (0xf64 | 0xf66, "Chair")) =>
                {
                    controls.extend([Control::SilenceDetection, Control::SilenceTimeout]);
                }
                "haptics"
                    if interface == Some(0)
                        && matches!((pid, family), (0xf45, "Accessory") | (0xf6d, "Chair")) =>
                {
                    controls.push(Control::Haptics);
                    if pid == 0xf6d {
                        controls.extend([Control::SilenceDetection, Control::SilenceTimeout]);
                    }
                }
                "asrock" if pid == 0x30a && family == "Mainboard" && variant == "Main" => {
                    #[cfg(not(target_os = "macos"))]
                    controls.extend([
                        Control::BoardLeds,
                        Control::BoardColor(2),
                        Control::BoardColor(3),
                    ]);
                }
                "stream"
                    if stream::known(pid) && family == "Stream controller" && variant == "Main" =>
                {
                    controls.extend([Control::StreamFirmware, Control::StreamBrightness]);
                }
                "ble-accessory"
                    if family == "Accessory"
                        && variant == "Main"
                        && matches!(pid, 0xf36 | 0x566) =>
                {
                    controls.push(if pid == 0x566 {
                        Control::PodBattery
                    } else {
                        Control::BluetoothLight
                    });
                }
                "ble-battery" if variant == "BLE" && matches!(family, "Mouse" | "Keyboard") => {
                    controls.push(Control::BluetoothBattery);
                }
                "ble-sleep" if variant == "BLE" && family == "Mouse" => {
                    controls.push(Control::BluetoothMouseSleep);
                }
                "ble-threshold" if variant == "BLE" && family == "Mouse" => {
                    controls.push(Control::BluetoothThreshold);
                }
                "ble-stages" if variant == "BLE" && family == "Mouse" => {
                    controls.push(Control::BluetoothStages { editable: true });
                }
                "ble-presets"
                    if variant == "BLE" && matches!(family, "Keyboard" | "Argb controller") =>
                {
                    ble::lighting::register(pid, model, &mut controls)?;
                }
                "kitty-v3-ble"
                    if (pid, model, family, variant) == (ble::KITTY_V3, 0x05a4, "Audio", "BLE") =>
                {
                    controls.push(Control::BluetoothBattery);
                }
                "kitty-ble"
                    if family == "Audio"
                        && variant == "Main"
                        && matches!(pid, 0x309 | 0x530 | 0x534 | 0x562 | 0x57e | 0x57f) =>
                {
                    controls.extend([Control::BluetoothLight, Control::BluetoothSleep]);
                    if pid == model && ble::equalizer::supported(pid) {
                        controls
                            .extend(ble::equalizer::Side::ALL.map(ble::equalizer::Side::control));
                    }
                }
                "mixer" if pid == 0x53e && family == "Mixer" && interface == Some(6) => {
                    controls.extend(mixer::controls())
                }
                "nxp"
                    if nxp::known(pid)
                        && family == "Audio"
                        && model == 0x52d
                        && variant == if pid == 0x52c { "Receiver" } else { "Main" } =>
                {
                    controls.extend(nxp::controls(pid))
                }
                "microphone"
                    if microphone::known(pid)
                        && model == pid
                        && interface.is_none()
                        && match microphone::usb_family(pid) {
                            Some(expected) => variant == "Other" && family == expected,
                            None => variant == "Main" && matches!(family, "Audio" | "Microphone"),
                        } =>
                {
                    if microphone::supported(pid) {
                        controls.extend(microphone::fields(pid));
                    }
                }
                "fiver" if pid == 0xf51 && family == "eGPU" && interface == Some(0) => controls
                    .push(Control::Brightness {
                        tx: 0,
                        extended: false,
                        zone: 0,
                    }),
                "seiren-controls"
                    if pid == seiren::PID
                        && family == "Microphone"
                        && interface == Some(3)
                        && variant == "Main"
                        && model == pid =>
                {
                    controls.extend(seiren::controls());
                }
                "mic-mute" if pid == 0x56a && family == "Microphone" => {
                    controls.push(Control::MicMute)
                }
                "sound"
                    if family == "Audio" && sound::audio_route(pid, model, variant)
                        || family == "Game capture card" && variant == "Main" =>
                {
                    controls.extend(sound::controls(pid, interface)?)
                }
                "gamepad" => {
                    controls.extend(gamepad::controls(pid, model, family, variant, interface)?)
                }
                "headset" if family == "Audio" => {
                    controls.extend(audio::headset_controls(pid, variant)?)
                }
                "earbuds" if audio::earbuds(pid) => {
                    controls.extend([Control::DoNotDisturb, Control::EarbudLevels])
                }
                "camera" if family == "Camera" && variant == "Main" && camera::known(pid) => {
                    if camera::supported(pid) {
                        controls.extend(camera::controls(pid));
                    }
                }
                "kraken" if family == "Audio" && model == pid => {
                    let (_, control) = kraken::route(pid).context("Unknown Kraken connection")?;
                    controls.push(control);
                }
                "hanbo"
                    if pid == 0xf35 && interface == Some(0) && family == "Liquid controller" =>
                {
                    controls.extend(hanbo::controls());
                }
                "pwm-rpm" if pid == 0xf3c && interface == Some(0) && family == "Fan controller" => {
                    controls.extend((1..=8).map(Control::Fan));
                }
                "stages" if max != 0 => controls.push(Control::Stages {
                    tx: if arg == "00" && stages::middleware_table(pid) {
                        0
                    } else {
                        tx(arg)?
                    },
                    max,
                }),
                "hand" if family == "Mouse" && matches!(variant, "Main" | "Receiver") => {
                    controls.push(Control::Handedness(tx(arg)?));
                }
                "timers" if matches!(family, "Keyboard" | "Mouse") => {
                    let address = if arg == "00" && matches!(pid, 0x75 | 0xa22) {
                        0
                    } else {
                        tx(arg)?
                    };
                    timers::add(&mut controls, model, address)?
                }
                "sleep" if family == "Mouse" => controls.push(Control::Sleep(tx(arg)?)),
                "carol" if power::clio(pid) => {
                    controls.extend([Control::SilenceDetection, Control::SilenceTimeout])
                }
                "valkyrie" if matches!(pid, 0x5a4 | 0x5b2 | 0x5b3) => {
                    controls.extend([Control::SilenceDetection, Control::SilenceTimeout])
                }
                "valkyrie" if audio::valkyrie(pid) => controls.extend([
                    Control::DoNotDisturb,
                    Control::SilenceDetection,
                    Control::SilenceTimeout,
                ]),
                "threshold" if matches!(pid, 0x75 | 0xa22) && arg == "00" => {
                    controls.push(Control::Threshold(0))
                }
                "cell" if matches!(pid, 0xb8 | 0xe0) => controls.push(Control::DischargeCurve),
                "flux" if matches!(pid, 0x68 | 0x69) => controls.extend([
                    Control::FluxIndicator(23),
                    Control::FluxIndicator(22),
                    Control::FluxColor,
                ]),
                "threshold" if matches!(family, "Mouse" | "Keyboard") => {
                    controls.push(Control::Threshold(tx(arg)?))
                }
                "indicator" if matches!(pid, 0x9f | 0xb3 | 0xc1 | 0xc3) => {
                    controls.push(Control::Indicator(tx(arg)?))
                }
                "receiver-leds" if receiver_leds::supported(pid) => {
                    controls.extend([Control::ReceiverLeds, Control::ReceiverQuality]);
                }
                "switches" if keyswitch::Timings::for_pid(pid).is_some() => {
                    controls.push(Control::SwitchOptimization)
                }
                "profile-leds" if matches!(pid, 0x111 | 0x113 | 0x201 | 0x207 | 0x208 | 0x22b) => {
                    // Orbweaver Chroma and Tartarus Chroma use a different
                    // order for the same three profile indicators.
                    let ids = if matches!(pid, 0x207 | 0x208) {
                        [14, 12, 13]
                    } else {
                        [12, 13, 14]
                    };
                    controls.extend(
                        (1..=3)
                            .zip(ids)
                            .map(|(number, led)| Control::ProfileLed { number, led }),
                    );
                }
                "led" if family == "Mouse" => controls.push(brightness(arg)?),
                "fn-swap" if family == "Keyboard" && matches!(variant, "Main" | "Receiver") => {
                    controls.push(Control::FunctionRow {
                        selector: None,
                        tx: if variant == "Receiver" { 0x9f } else { 0x1f },
                    });
                }
                "fn-state" | "fn-stored" if family == "Laptop" => {
                    controls.push(Control::FunctionRow {
                        selector: Some(u8::from(opt == "fn-stored")),
                        tx: 0xff,
                    });
                }
                "blade-game" if family == "Laptop" => controls.push(Control::BladeGame),
                "game" | "game-live" if matches!(family, "Keyboard" | "Keypad") => {
                    controls.push(Control::GameMode {
                        live: opt == "game-live",
                    })
                }
                "scroll" if family == "Mouse" => scroll::register(model, &mut controls),
                "blade" if matches!(family, "Laptop" | "Keyboard") => {
                    controls.push(Control::BladeBrightness)
                }
                "logo" | "logo-inverted" if controls.contains(&Control::BladeBrightness) => {
                    if !system::has_logo(pid) {
                        controls.push(Control::BladeLogo {
                            inverted: opt == "logo-inverted",
                        })
                    }
                }
                "argb" if pid == 0x0f1f => {
                    controls.extend((0x1a..=0x1f).map(|zone| Control::Brightness {
                        tx: 0x3f,
                        extended: true,
                        zone,
                    }));
                }
                "smart-dim"
                    if family == "Mouse"
                        && matches!(variant, "Main" | "Receiver")
                        && interface.is_some()
                        && primary == "1F" =>
                {
                    controls.push(Control::SmartDimming);
                }
                _ => bail!("Unknown option {opt} on {pid:04X}"),
            }
        }
        if calibration::Family::model(model).is_some() && matches!(variant, "Main" | "Receiver") {
            ensure!(
                family == "Mouse" && controls.iter().any(|c| matches!(c, Control::Dpi { .. })),
                "Invalid calibration route {pid:04X}"
            );
            controls.push(Control::Tracking);
        }
        if calibration::surfaces::spec(model).is_some_and(|s| !s.focus())
            && matches!(variant, "Main" | "Receiver")
        {
            ensure!(
                family == "Mouse" && controls.iter().any(|c| matches!(c, Control::Dpi { .. })),
                "Invalid mat sensor route {pid:04X}"
            );
            controls.push(calibration::surfaces::control(model));
        }
        if advanced::supported(pid) {
            ensure!(
                family == "Mouse" && matches!(variant, "Main" | "Receiver"),
                "Invalid sensor route"
            );
            controls.extend([Control::Dynamic, Control::Rotation]);
        }
        if !vent::ports(pid).is_empty() {
            ensure!(
                pid == model
                    && interface == Some(0)
                    && match pid {
                        vent::PAD => family == "Accessory" && tx(chroma)? == 31,
                        vent::CORE => family == "eGPU",
                        vent::PWM => family == "Fan controller",
                        _ => false,
                    },
                "Invalid fan controller route"
            );
            controls.extend(vent::ports(pid).map(Control::Vent));
        }
        if pid == pad::PID {
            ensure!(
                family == "Accessory" && interface == Some(0) && tx(chroma)? == 0x1f,
                "Unexpected charging pad route"
            );
            controls.extend(pad::FIELDS.map(Control::Pad));
        }
        if strips::spec(pid).is_some() {
            controls.push(Control::Ports);
        }
        if chroma != "-" {
            controls.push(Control::Chroma(tx(chroma)?))
        }
        if let Some((expected, control)) = kraken::route(pid) {
            ensure!(
                options == "kraken"
                    && interface == Some(expected)
                    && controls == [control]
                    && (pid != kraken::INLINE || variant == "Main"),
                "Incorrect Kraken route for {pid:04X}"
            );
        }
        if let Some(layout) = audio::layout(pid) {
            let valid = if matches!(pid, 0x55e | 0xf66) {
                options == "auto-sleep"
                    && variant == "Main"
                    && controls == [Control::SilenceDetection, Control::SilenceTimeout]
            } else if power::clio(pid) {
                family == "Speaker" && options == "carol" && battery == "1F" && variant == "Main"
            } else if options == "headset" {
                family == "Audio" && controls == audio::headset_controls(pid, variant)?
            } else if audio::earbuds(pid) {
                family == "Earbuds"
                    && variant == "Main"
                    && options == "earbuds"
                    && controls == [Control::DoNotDisturb, Control::EarbudLevels]
            } else if matches!(pid, 0x5b6 | 0x5b9 | 0x59f) {
                variant == "Main" && primary == "E1F00" && options == "-"
            } else if audio::valkyrie(pid) {
                family == "Audio"
                    && options == "valkyrie"
                    && battery == "1F"
                    && variant
                        == if audio::headset_receiver(pid) {
                            "Receiver"
                        } else {
                            "Main"
                        }
            } else {
                matches!(family, "Speaker" | "Microphone") && variant == "Main"
            };
            ensure!(
                interface == Some(layout.interface) && valid,
                "Incorrect numbered audio interface for {pid:04X}"
            );
        }
        if matches!(pid, 0xf64 | 0xf66) {
            controls.push(Control::Timer(timers::Field::GlobalDim, 0x1f));
        }
        if pid == 0xf66 {
            controls.extend([Control::Haptics, Control::Chroma(0x1f)]);
        } else if pid == 0x59f {
            controls.extend([Control::Haptics, Control::HapticProfile]);
        }
        if freyja::supported(pid) {
            controls.extend(freyja::Zone::ALL.map(Control::HapticZone));
        }
        controls.extend(speakers::controls(pid));
        if pid == speakers::nommo::PID {
            controls.extend([Control::BassBoost, Control::AudioEnhancement]);
        }
        if bands::v4::supports(pid)
            || speakers::v2::supported(pid)
            || speakers::leviathan::supported(pid)
        {
            controls.push(Control::PlaybackEq);
        }
        controls.extend(valkyrie::controls(pid));
        if pid == 0x5b6 {
            controls.push(Control::Sound(sound::Setting::Cosplay));
        }
        controls.extend(oled::controls(pid));
        controls.extend(prompts::controls(pid));
        controls.extend(sidetone::controls(pid));
        controls.extend(listening::controls(pid));
        controls.extend(dsp::controls(pid));
        controls.extend(system::controls(pid));
        if family == "Laptop" && variant == "Main" {
            use system::panel::Field::*;
            controls.extend(
                [Gpu, Resolution, LocalDimming, Trackpad, Startup]
                    .into_iter()
                    .filter(|s| s.available(pid))
                    .map(Control::Laptop),
            );
        }
        controls.extend(display::controls(pid));
        if !system::cooling::modes(pid).is_empty() {
            ensure!(
                family == "Laptop" && variant == "Main",
                "Invalid cooling interface"
            );
            controls.extend([Control::PerformanceMode, Control::SystemFans]);
        }
        if audio::earbuds(pid) || matches!(pid, 0x548 | 0x54a | 0x55a | 0x55c | 0x5ab | 0x5ad) {
            if pid != 0x54a {
                controls.push(Control::SilenceDetection);
            }
            controls.push(Control::SilenceTimeout);
        }
        if noise::modern(pid) {
            controls.push(Control::Cancellation);
        }
        if pid == mode_slider::PID {
            controls.insert(0, Control::KeyboardMode);
        }
        let p = Product {
            pid,
            model,
            name,
            variant,
            family,
            bluetooth: matches!(variant, "Bluetooth" | "BLE")
                || matches!(options, "kitty-ble" | "ble-accessory"),
            interface,
            controls,
        };
        if variant == "Monitor" || display::port(pid).is_some() {
            ensure!(
                family == "Monitor"
                    && variant == "Monitor"
                    && display::port(pid).is_some_and(|(owner, _)| owner == model)
                    && interface.is_none()
                    && p.controls.is_empty(),
                "Invalid display identifier {pid:04X}"
            );
        }
        // Some transports find an endpoint by usage, class or service ID.
        // They never fall through to the generic numbered HID interface.
        let custom_endpoint = match options {
            "asrock" => !cfg!(target_os = "macos"),
            "stream" => stream::known(pid),
            "kitty-ble"
            | "kitty-v3-ble"
            | "ble-accessory"
            | "ble-battery"
            | "ble-presets"
            | "ble-battery,ble-sleep"
            | "ble-battery,ble-sleep,ble-threshold"
            | "ble-battery,ble-sleep,ble-stages"
            | "ble-battery,ble-sleep,ble-threshold,ble-stages"
            | "ble-battery,ble-presets" => true,
            "microphone" => microphone::supported(pid),
            "nxp" => nxp::known(pid),
            "camera" => camera::supported(pid),
            "sound" => pid == 0xd03,
            _ => false,
        };
        let valid_interface = interface.is_none_or(|i| {
            let allowed = (0..=3).contains(&i)
                || (pid == 0x548 && i == 4)
                || (pid == 0x53e && i == 6)
                || (pid == kraken::INLINE && i == 5)
                || (options == "sound" && i == 5)
                || (options == "headset" && audio::layout(pid).is_some() && matches!(i, 4 | 5));
            allowed && !p.dedicated() && !p.bluetooth && variant != "Shared" && !custom_endpoint
        });
        ensure!(
            (interface.is_some() || custom_endpoint) != p.controls.is_empty() && valid_interface,
            "Conflicting route {pid:04X}"
        );
        ensure!(all.insert(pid, p).is_none(), "Duplicate PID");
    }
    Ok(all)
}
pub static PRODUCTS: LazyLock<BTreeMap<u16, Product>> =
    LazyLock::new(|| table().expect("Invalid compiled-in catalog"));

/// This device lets us send only the current DPI. The editable list and
/// stage shortcuts live in the selected local profile.
/// Only devices with a known single-stage command belong here. Panel
/// slider ranges do not establish a safe live selector.
pub fn local_stages(pid: u16) -> bool {
    matches!(
        pid,
        0x46 | 0x50 | 0x53 | 0x5c | 0x63 | 0x6a | 0x6b | 0x6e | 0x71 | 0x74
    )
}

pub fn valid_stage(pid: u16, xy: [u16; 2]) -> bool {
    stages::check_pair(pid, xy).is_ok()
}
/// Basic shows the active value only. The firmware continues cycling
/// through all visible rows in both modes.
pub fn two_way_dpi(pid: u16) -> bool {
    matches!(pid, 0xc7 | 0xc8 | 0xd0 | 0xd1)
}
pub fn can_resize_stages(pid: u16) -> bool {
    stages::can_resize(pid)
}

enum EditReview {
    Dimming(smart_dimming::Review),
    Backlight(backlight::Bank),
}

impl Control {
    pub fn live_only_for(self, pid: u16) -> bool {
        self.live_only()
            || (pid == elite_lighting::PID && matches!(self, Self::Effect { .. }))
            || (matches!(self, Self::MicrophoneMute | Self::MicrophoneVolume)
                && microphone::usb_family(pid).is_some())
    }
    pub fn live_only(self) -> bool {
        matches!(self,Self::Gamepad(s) if s.switches_usb())
            || self == Self::Ports
            || matches!(
                self,
                Self::PerformanceMode
                    | Self::BluetoothStages { .. }
                    | Self::BluetoothEq(_)
                    | Self::Listening(
                        listening::Field::Source
                            | listening::Field::NommoSource
                            | listening::Field::BluetoothSwitch
                    )
                    | Self::System(system::Field::Charge | system::Field::AutoPair)
                    | Self::Timer(timers::Field::GlobalDim, _)
                    | Self::Laptop(_)
            )
    }
    pub fn is_battery(self) -> bool {
        matches!(self, Self::Battery(_) | Self::BluetoothBattery)
    }

    pub fn read_only(self) -> bool {
        match self {
            Self::Battery(_)
            | Self::BluetoothBattery
            | Self::ReceiverQuality
            | Self::BluetoothStages { editable: false }
            | Self::KeyboardMode
            // A failed Chroma effect list has no writable capabilities.
            | Self::Effect { mask: 0, .. }
            | Self::StreamFirmware
            | Self::Fan(_)
            | Self::Vent(_)
            | Self::SystemFans
            | Self::Pump
            | Self::Radiator => true,
            #[cfg(not(target_os = "macos"))]
            Self::BoardLeds => true,
            Self::PodBattery | Self::EarbudLevels => true,
            _ => false,
        }
    }
    // These switches use either a storage selector and LED ID, or a single
    // storage selector. The final byte is always the current switch state.
    fn toggle(self, slot: &[u8; 1]) -> Result<(u8, u8, u8, &[u8], bool)> {
        Ok(match self {
            Self::GameMode { live: true } => (0x1f, 3, 0, &[0, 8], false),
            Self::GameMode { live: false } => (0xff, 3, 0, &[1, 8], false),
            Self::BladeLogo { inverted } => (0xff, 3, 0, &[1, 4], inverted),
            Self::ProfileLed { led: 12, .. } => (0xff, 3, 0, &[1, 12], false),
            Self::ProfileLed { led: 13, .. } => (0xff, 3, 0, &[1, 13], false),
            Self::ProfileLed { led: 14, .. } => (0xff, 3, 0, &[1, 14], false),
            Self::FreeSpin => (0x1f, 2, 0x14, slot, false),
            Self::Acceleration => (0x1f, 2, 0x16, slot, false),
            Self::SmartReel => (0x1f, 2, 0x17, slot, false),
            Self::SilenceDetection => (0x1f, 7, 8, &[0], false),
            Self::MicMute => (0x1f, 8, 8, &[1], false),
            Self::DoNotDisturb => (0x1f, 24, 5, &[1], false),
            _ => bail!("Expected a switch"),
        })
    }
    /// Some lighting controls live on Power or Customize instead of Lighting.
    pub fn device_lighting(self) -> bool {
        match self {
            Self::Timer(field, _) => field.dim(),
            Self::Ports | Self::HeadsetIndicator(_) => true,
            #[cfg(not(target_os = "macos"))]
            Self::BoardLeds => true,
            _ => self.tab() == "Lighting",
        }
    }
    pub fn tab(&self) -> &'static str {
        match self {
            Self::Seiren(s) => s.tab(),
            Self::Sound(s) => s.tab(),
            Self::NxpLight => "Lighting",
            #[cfg(not(target_os = "macos"))]
            Self::BoardLeds => "Customize",
            #[cfg(not(target_os = "macos"))]
            Self::BoardColor(_) => "Lighting",
            Self::StreamFirmware | Self::StreamBrightness => "Home",
            Self::PodBattery | Self::EarbudLevels => "Power",
            Self::BluetoothLight | Self::BluetoothEffect { .. } => "Lighting",
            Self::BluetoothSleep => "Power",
            Self::BluetoothEq(side) => side.tab(),
            Self::Mixer(_) | Self::Pad(_) => "Lighting",
            Self::MixerEffect(mixer::Effect::Gate | mixer::Effect::Compressor) => "Mic",
            Self::MixerEffect(_) => "Effects",
            Self::Haptics | Self::HapticZone(_) | Self::SwitchOptimization | Self::KeyboardMode => {
                "Customize"
            }
            Self::HapticProfile | Self::HapticGain => "Haptics",
            Self::MicMute | Self::MicrophoneMute | Self::MicrophoneVolume => "Mic",
            Self::Gamepad(s) => s.tab(),
            Self::MicEq => "Mic",
            Self::PlaybackEq
            | Self::Subwoofer
            | Self::GameChat
            | Self::BassBoost
            | Self::AudioEnhancement => "Sound",
            Self::Valkyrie(_) => "Mic",
            Self::Cancellation => "Enhancement",
            Self::Sidetone(_) => "Mic",
            Self::Listening(s) => s.tab(),
            Self::Processor(s) => s.tab(0),
            Self::System(system::Field::Charge) => "Battery",
            Self::System(system::Field::AutoPair) => "Customize",
            Self::System(_) => "Lighting",
            Self::Laptop(f) => f.tab(0),
            Self::PerformanceMode | Self::SystemFans => "Performance",
            Self::Prompt(s) => s.tab(),
            Self::Oled(s) => s.tab(),
            Self::Headset(s) => s.tab(),
            Self::Camera(p) => p.tab(),
            Self::Display(s) => s.tab(display::STANDARD),
            Self::Dpi { .. }
            | Self::Stages { .. }
            | Self::BluetoothStages { .. }
            | Self::Polling(_)
            | Self::ProfilePolling(_)
            | Self::FastPolling { .. } => "Performance",
            Self::SmartDimming | Self::Timer(timers::Field::GlobalDim, _) => "Lighting",
            Self::Battery(_)
            | Self::BluetoothBattery
            | Self::Timer(..)
            | Self::Sleep(_)
            | Self::BluetoothMouseSleep
            | Self::Threshold(_)
            | Self::BluetoothThreshold
            | Self::DischargeCurve => "Power",
            Self::Dynamic | Self::Rotation => "Advanced",
            Self::Tracking | Self::SurfaceTracking | Self::Surface => "Calibration",
            Self::SilenceDetection | Self::SilenceTimeout | Self::HeadsetIndicator(_) => "Power",
            Self::DoNotDisturb => "Sound",
            Self::Cooler(_) | Self::Radiator | Self::Pump | Self::Fan(_) | Self::Vent(_) => {
                "Performance"
            }
            Self::CoolingLights => "Lighting",
            Self::Ports => "Customize",
            Self::Handedness(_)
            | Self::GameMode { .. }
            | Self::FunctionRow { .. }
            | Self::BladeGame => "Customize",
            Self::FreeSpin | Self::Acceleration | Self::SmartReel | Self::Scroll(_) => "Customize",
            Self::Brightness { .. }
            | Self::Kraken { .. }
            | Self::Chroma(_)
            | Self::Zone { .. }
            | Self::Effect { .. }
            | Self::Indicator(_)
            | Self::FluxIndicator(_)
            | Self::FluxColor
            | Self::ReceiverLeds
            | Self::ReceiverQuality
            | Self::ProfileLed { .. }
            | Self::BladeBrightness
            | Self::BladeLogo { .. } => "Lighting",
        }
    }
    pub fn tab_for(self, pid: u16) -> &'static str {
        if matches!(self, Self::Vent(_)) {
            return vent::tab(pid);
        }
        if let Self::Laptop(f) = self {
            return f.tab(pid);
        }
        if let Self::Processor(s) = self {
            return s.tab(pid);
        }
        if let Self::Display(s) = self {
            return s.tab(pid);
        }
        if matches!(pid, 0xb3 | 0xc3) && matches!(self, Self::Indicator(_)) {
            return "Customize";
        }
        if pid == 0xcf && self == Self::System(system::Field::Charge) {
            return "Customize";
        }
        if self == Self::PlaybackEq
            && (matches!(
                pid,
                speakers::leviathan::PRO | 0x574 | 0x5ab | 0x5ad | 0x5b9
            ) || speakers::v2::supported(pid))
        {
            return "EQ";
        }
        if self == Self::PlaybackEq && valkyrie::supports(pid) {
            return valkyrie::eq_tab(pid);
        }
        if self == Self::DoNotDisturb
            && PRODUCTS.get(&pid).is_some_and(|p| {
                crate::panels::for_tab(p.model, "Enhancement")
                    .iter()
                    .any(|panel| panel.title == "Do Not Disturb")
            })
        {
            return "Enhancement";
        }
        if matches!(self, Self::Haptics | Self::HapticZone(_))
            && matches!(pid, 0xf66 | 0xf6d | 0x567 | 0x568 | 0x59f)
        {
            return "Haptics";
        }
        if matches!(self, Self::Camera(_)) && matches!(pid, 0xe03 | 0xe05 | 0xe06) {
            return "Customize";
        }
        if matches!(
            self,
            Self::FastPolling { store_tx: None, .. } | Self::ProfilePolling(_)
        ) && PRODUCTS.get(&pid).is_some_and(|p| {
            crate::panels::for_tab(p.model, "Customize")
                .iter()
                .any(|g| g.title == "Wired Polling Rate")
        }) {
            "Customize"
        } else if matches!(self, Self::Sleep(_) | Self::BluetoothMouseSleep)
            && power::short_timeouts(pid)
        {
            "Performance"
        } else {
            self.tab()
        }
    }
    pub fn rates_for(self, pid: u16) -> &'static [u16] {
        if let Self::Gamepad(s) = self {
            return s.rates_for(pid);
        }
        if matches!(self, Self::Polling(_) | Self::ProfilePolling(_)) {
            match pid {
                0x62 => return &[250, 500, 1000],
                0x6e | 0x71 => return &[500, 1000],
                0xc7 | 0xc8 | 0xd0 | 0xd1 | 0x2b3 => return &[125, 250, 500, 1000],
                _ => (),
            }
        }
        self.rates()
    }
    fn rates(self) -> &'static [u16] {
        match self {
            Self::Polling(_)
            | Self::ProfilePolling(_)
            | Self::FastPolling {
                max: 1000,
                store_tx: Some(_),
                ..
            } => &[125, 500, 1000],
            Self::FastPolling {
                max: 2000,
                store_tx: Some(_),
                ..
            } => &[125, 500, 1000, 2000],
            Self::FastPolling {
                max: 4000,
                store_tx: Some(_),
                ..
            } => &[125, 500, 1000, 2000, 4000],
            Self::FastPolling {
                max: 8000,
                store_tx: Some(_),
                ..
            } => &[125, 500, 1000, 2000, 4000, 8000],
            Self::FastPolling {
                max: 4000,
                store_tx: None,
                ..
            } => &[125, 250, 500, 1000, 2000, 4000],
            Self::FastPolling {
                max: 1000,
                store_tx: None,
                ..
            } => &[125, 250, 500, 1000],
            Self::FastPolling {
                max: 8000,
                store_tx: None,
                ..
            } => &[125, 250, 500, 1000, 2000, 4000, 8000],
            _ => &[],
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Sound(s) => s.label(),
            Self::NxpLight => "Headset effect",
            #[cfg(not(target_os = "macos"))]
            Self::BoardLeds => "Configured ARGB LEDs",
            #[cfg(not(target_os = "macos"))]
            Self::BoardColor(2) => "ARGB 1 static color",
            #[cfg(not(target_os = "macos"))]
            Self::BoardColor(_) => "ARGB 2 static color",
            Self::StreamFirmware => "Firmware version",
            Self::StreamBrightness => "Screen brightness",
            Self::PodBattery | Self::EarbudLevels => "Battery level",
            Self::BluetoothLight => "Brightness",
            Self::BluetoothSleep => "Turn off after inactivity",
            Self::BluetoothEq(side) => side.label(),
            Self::Mixer(zone) => mixer::label(zone),
            Self::Pad(f) => f.label(),
            Self::Seiren(s) => s.label(),
            Self::MixerEffect(s) => s.name(),
            Self::Haptics => "Haptic Intensity",
            Self::HapticZone(zone) => zone.label(),
            Self::HapticGain => "Audio-to-Haptics Intensity",
            Self::HapticProfile => "Audio-to-Haptics Profile",
            Self::MicMute | Self::MicrophoneMute => "Mute microphone",
            Self::MicrophoneVolume => "Microphone Volume",
            Self::Gamepad(s) => s.label(),
            Self::PlaybackEq => "Audio Equalizer",
            Self::MicEq => "Mic Equalizer",
            Self::Valkyrie(s) => s.label(),
            Self::Cancellation => noise::GROUP,
            Self::Sidetone(s) => s.label(),
            Self::GameChat => "Game/Chat Balance",
            Self::Listening(s) => s.group(),
            Self::Processor(s) => s.group(),
            Self::System(s) => s.label(),
            Self::Laptop(f) => f.label(),
            Self::PerformanceMode => "Performance Mode",
            Self::SystemFans => "Current Fan Speed",
            Self::Prompt(s) => s.label(),
            Self::Oled(s) => s.group(),
            Self::Subwoofer => "Subwoofer Level",
            Self::BassBoost => "Bass Boost",
            Self::AudioEnhancement => "Audio Enhancement",
            Self::Headset(s) => s.label(),
            Self::Camera(p) => p.label(),
            Self::Display(s) => s.group(),
            Self::Radiator => "Radiator speed",
            Self::Cooler(p) => p.label(),
            Self::Pump => "Pump speed and coolant temperature",
            Self::CoolingLights => "Pump and fan brightness",
            Self::Ports => "ARGB Port",
            Self::Vent(port) => [
                "Fan control",
                "Fan control 1",
                "Fan control 2",
                "Fan control 3",
                "Fan control 4",
                "Fan control 5",
                "Fan control 6",
                "Fan control 7",
                "Fan control 8",
            ]
            .get(usize::from(port))
            .copied()
            .unwrap_or("Fan control"),
            Self::Fan(port) => [
                "Fan", "Fan 1", "Fan 2", "Fan 3", "Fan 4", "Fan 5", "Fan 6", "Fan 7", "Fan 8",
            ]
            .get(port as usize)
            .copied()
            .unwrap_or("Fan"),
            Self::Dpi { .. } => "DPI",
            Self::Stages { .. } => "DPI stages",
            Self::BluetoothStages { .. } => "Bluetooth DPI · Profile 1",
            Self::Polling(_) | Self::ProfilePolling(_) | Self::FastPolling { .. } => "Polling",
            Self::Handedness(_) => "Mouse Use",
            Self::FunctionRow { .. } => "Function Key Primary",
            Self::BladeGame => "Gaming Mode",
            Self::GameMode { live: true } => "Gaming mode LED",
            Self::GameMode { live: false } => "Gaming mode",
            Self::Scroll(s) => s.label(),
            Self::SmartDimming => "Smart Dimming",
            Self::FreeSpin => "Free-spin scrolling",
            Self::Acceleration => "Scroll acceleration",
            Self::SmartReel => "Smart-Reel",
            Self::Timer(which, _) => which.label(),
            Self::Sleep(_) | Self::BluetoothMouseSleep => "Sleep after inactivity",
            Self::SilenceDetection => "Power saving after silence",
            Self::SilenceTimeout => "Silence timeout",
            Self::DoNotDisturb => "Do Not Disturb",
            Self::Threshold(_) | Self::BluetoothThreshold => "Low battery threshold",
            Self::DischargeCurve => "Battery Selection",
            Self::FluxIndicator(23) => "Show Mouse Indicator",
            Self::FluxIndicator(_) => "Show Mouse Mat Indicator",
            Self::FluxColor => "Power indicator color",
            Self::Indicator(_) => "Receiver indicator",
            Self::HeadsetIndicator(_) => "Indicator LED",
            Self::ReceiverLeds => "Receiver indicators",
            Self::ReceiverQuality => "Connection quality",
            Self::Dynamic => "Dynamic Sensitivity",
            Self::Rotation => "Rotation",
            Self::Tracking => "Smart Tracking",
            Self::Surface | Self::SurfaceTracking => "Mouse Mat Surface Calibration",
            Self::SwitchOptimization => "Keyswitch optimization",
            Self::KeyboardMode => "Windows / Mac switch",
            Self::ProfileLed { number: 1, .. } => "Profile LED 1",
            Self::ProfileLed { number: 2, .. } => "Profile LED 2",
            Self::ProfileLed { .. } => "Profile LED 3",
            Self::BladeBrightness => "Keyboard brightness",
            Self::BladeLogo { .. } => "Lid logo",
            Self::Battery(_) | Self::BluetoothBattery => "Battery",
            Self::Brightness { zone, .. } => match zone {
                1 => "Wheel brightness",
                4 => "Logo brightness",
                5 => "Backlight brightness",
                15 => "Docked brightness",
                16 => "Right brightness",
                17 => "Left brightness",
                26 => "Channel 1 brightness",
                27 => "Channel 2 brightness",
                28 => "Channel 3 brightness",
                29 => "Channel 4 brightness",
                30 => "Channel 5 brightness",
                31 => "Channel 6 brightness",
                _ => "Brightness",
            },
            Self::Chroma(_) => "Chroma zones",
            Self::Kraken { rgb: true } => "Headset effect",
            Self::Kraken { rgb: false } => "Headset logo",
            Self::BluetoothEffect { zone: 0, .. } => "Backlight effect",
            Self::Effect { zone, .. } | Self::BluetoothEffect { zone, .. } => match zone {
                1 => "Wheel effect",
                4 => "Logo effect",
                5 => "Backlight effect",
                10 | 15 => "Underglow effect",
                11 => "Stripe effect",
                16 => "Right effect",
                17 => "Left effect",
                18 => "Second logo effect",
                22 => "Mat effect",
                23 => "Mouse effect",
                26 => "Channel 1 effect",
                27 => "Channel 2 effect",
                28 => "Channel 3 effect",
                _ => "Zone effect",
            },
            Self::Zone { zone, .. } => match zone {
                1 => "Live wheel brightness",
                4 => "Live logo brightness",
                5 => "Live backlight brightness",
                10 | 15 => "Underglow brightness",
                11 => "Stripe brightness",
                16 => "Live right brightness",
                17 => "Live left brightness",
                18 => "Second logo brightness",
                22 => "Mat brightness",
                23 => "Mouse brightness",
                26 => "Live channel 1 brightness",
                27 => "Live channel 2 brightness",
                28 => "Live channel 3 brightness",
                29 => "Live channel 4 brightness",
                30 => "Live channel 5 brightness",
                31 => "Live channel 6 brightness",
                _ => "Zone brightness",
            },
        }
    }
    fn read(self, l: &mut Link) -> Result<Value> {
        self.read_checked(l, None)
    }
    fn read_checked(self, l: &mut Link, reviewed: Option<u8>) -> Result<Value> {
        if self.original_receiver_only() {
            receiver_leds::check(l, self)?;
        }
        if audio::headset_receiver(l.pid) {
            ensure!(
                l.request(0x1f, 0, 0xb8, 1, &[])?.as_slice() == [1],
                "No active headset on this receiver"
            );
        }
        Ok(match self {
            #[cfg(not(target_os = "macos"))]
            Self::BoardLeds | Self::BoardColor(_) => bail!("Use the mainboard interface"),
            Self::StreamFirmware | Self::StreamBrightness => {
                bail!("Use the controller USB serial interface")
            }
            Self::PodBattery
            | Self::BluetoothBattery
            | Self::BluetoothLight
            | Self::BluetoothEffect { .. }
            | Self::BluetoothMouseSleep
            | Self::BluetoothStages { .. }
            | Self::BluetoothThreshold
            | Self::BluetoothEq(_)
            | Self::BluetoothSleep => {
                bail!("Read via Bluetooth")
            }
            Self::Mixer(zone) => mixer::read(l, zone)?,
            Self::Pad(f) => f.read(l)?,
            Self::Seiren(s) => s.read(l)?,
            Self::MixerEffect(s) => s.read(l)?,
            Self::Haptics => accessory::read(l)?,
            Self::HapticZone(zone) => Value::Monitor(zone.read(l)?),
            Self::HapticGain => Value::Monitor(vibration::gain(l)?),
            Self::HapticProfile => Value::HapticProfile(vibration::read(l)?),
            Self::Gamepad(s) => s.read(l)?,
            Self::PlaybackEq if bands::order::supports(l.pid) => {
                Value::StoredEq(bands::order::read(l)?)
            }
            Self::MicEq => Value::MicEq(bands::mic::read(l)?),
            Self::PlaybackEq if bands::v4::supports(l.pid) => Value::BandEq(bands::v4::read(l)?),
            Self::PlaybackEq if bands::modern(l.pid) => Value::BandEq(bands::read(l)?),
            Self::PlaybackEq if valkyrie::supports(l.pid) => Value::HeadphoneEq(valkyrie::read(l)?),
            Self::PlaybackEq if speakers::v2::supported(l.pid) => {
                Value::NommoEq(speakers::v2::read(l)?)
            }
            Self::PlaybackEq if speakers::leviathan::supported(l.pid) => {
                Value::SoundbarEq(speakers::leviathan::read(l)?)
            }
            Self::PlaybackEq => Value::SpeakerEq(speakers::curve(l)?),
            Self::Valkyrie(s) => s.read(l)?,
            Self::Cancellation => noise::read(l)?,
            Self::Sidetone(s) => s.read(l)?,
            Self::Listening(s) => s.read(l)?,
            Self::Processor(s) => s.read(l)?,
            Self::GameChat => {
                let r = l.request(31, 24, 228, 1, &[])?;
                let [n @ 0..=20] = r.as_slice() else {
                    bail!("Invalid Game/Chat Balance reply")
                };
                Value::MonitorLevel(20 - *n)
            }
            Self::System(s) => s.read(l)?,
            Self::Laptop(f) => f.read(l)?,
            Self::PerformanceMode => Value::PerformanceMode(system::cooling::read(l)?),
            Self::SystemFans => Value::SystemFans(system::cooling::current_rpm(l)?),
            Self::Prompt(s) => s.read(l)?,
            Self::Oled(s) => s.read(l)?,
            Self::Subwoofer => speakers::subwoofer(l)?,
            Self::BassBoost => speakers::nommo::bass(l)?,
            Self::AudioEnhancement => Value::AudioEnhancement(speakers::nommo::read(l)?),
            Self::Headset(s) => s.read(l)?,
            Self::MicrophoneMute | Self::MicrophoneVolume => {
                bail!("Read through the audio endpoint")
            }
            Self::Sound(sound::Setting::Cosplay) if l.pid == 0x5b6 => {
                sound::cosplay::numbered_read(l)?
            }
            Self::NxpLight | Self::Sound(_) => bail!("Read through the sound interface"),
            Self::Camera(_) => bail!("Read through the camera driver"),
            Self::Display(_) => bail!("Select the video display first"),
            Self::Dynamic | Self::Rotation => advanced::read(l, self)?,
            Self::Tracking => Value::Tracking(calibration::read(l)?),
            Self::Surface => Value::Mat(calibration::surfaces::read(l)?),
            Self::SurfaceTracking => {
                ensure!(l.pid == 0xb9, "Unsupported surface sensor");
                calibration::surfaces::read(l)?
                    .profile_value(l.pid)
                    .context("Invalid surface setting")?
            }
            Self::SmartDimming => smart_dimming::read(l)?,
            Self::Stages { .. }
            | Self::Brightness { extended: true, .. }
            | Self::FreeSpin
            | Self::Scroll(_)
            | Self::Acceleration
            | Self::SmartReel => {
                let slot = self.checked_edit_slot(l, reviewed)?;
                self.read_at(l, slot)?
            }
            // Carol uses the speaker's live selector. The third byte is the
            // current status, distinct from the enable setting in byte one.
            Self::SilenceDetection if power::clio(l.pid) || l.pid == 0xf66 => {
                match l.request(0x1f, 7, 0x88, 3, &[0])?.as_slice() {
                    &[0, enabled @ 0..=1, 0..=1] => Value::Toggle(enabled == 1),
                    _ => bail!("Invalid speaker sleep response"),
                }
            }
            Self::FunctionRow { selector, tx } => {
                // The swap register is relative to the factory multimedia
                // layout. The Blade function state has the opposite polarity.
                Value::Toggle(match selector {
                    None => match l.request(tx, 2, 0xa8, 1, &[])?.as_slice() {
                        [flag @ 0..=1] => *flag == 1,
                        _ => bail!("Invalid function-row swap"),
                    },
                    Some(slot) => match l.request(tx, 2, 0x86, 2, &[slot])?.as_slice() {
                        [id, flag @ 0..=1] if *id == slot => *flag == 0,
                        _ => bail!("Unexpected function-row selector or state"),
                    },
                })
            }
            Self::Handedness(tx) => match l.request(tx, 0, 0xb3, 1, &[])?.as_slice() {
                [flag @ 0..=1] => Value::Toggle(*flag == 1),
                _ => bail!("Unknown left-handed mode"),
            },
            Self::BladeGame => match l.request(0xff, 0, 0x88, 4, &[])?.as_slice() {
                [flag @ 0..=1, _, _, _] => Value::Toggle(*flag == 1),
                _ => bail!("Invalid Gaming Mode state"),
            },
            Self::GameMode { .. }
            | Self::MicMute
            | Self::DoNotDisturb
            | Self::SilenceDetection
            | Self::BladeLogo { .. }
            | Self::ProfileLed { .. } => {
                let (tx, class, op, selector, inverted) = self.toggle(&[1])?;
                let len = selector.len() + 1;
                let data = l.request(tx, class, op | 0x80, len as u8, selector)?;
                ensure!(
                    data.len() == len
                        && data[len - 1] <= 1
                        && (self != Self::SilenceDetection || data.starts_with(selector)),
                    "Invalid switch state"
                );
                Value::Toggle((data[len - 1] == 1) ^ inverted)
            }
            Self::SilenceTimeout => {
                let seconds =
                    u16::from_be_bytes(l.request(0x1f, 7, 0x83, 2, &[])?.as_slice().try_into()?);
                ensure!(
                    power::valid_silence_timeout(l.pid, seconds)
                        // The Clio X factory profile can report 15 min, but
                        // its selectable presets start at 20 min.
                        || (l.pid == 0x5a2 && seconds == 900),
                    "Unknown silence timeout"
                );
                Value::Sleep(seconds)
            }
            Self::Timer(which, tx) => which.read(l, tx)?,
            Self::Sleep(tx) => power::read_timeout(l, tx)?,
            Self::Threshold(tx) => power::read_threshold(l, tx)?.1,
            Self::DischargeCurve if matches!(l.pid, 0xb8 | 0xe0) => {
                let [index] = <[u8; 1]>::try_from(l.request(31, 7, 0x94, 1, &[])?.as_slice())?;
                Value::Chemistry(
                    power::Chemistry::from_curve(index).context("Unknown battery type")?,
                )
            }
            Self::FluxIndicator(zone @ (22 | 23)) => {
                let tx = flux_tx(l.pid)?;
                match l.request(tx, 15, 0x84, 3, &[1, zone])?.as_slice() {
                    &[1, z, v @ (0 | 255)] if z == zone => Value::Toggle(v == 255),
                    _ => bail!("Unexpected power indicator reply"),
                }
            }
            Self::DischargeCurve | Self::FluxIndicator(_) => bail!("Unknown mouse power control"),
            Self::FluxColor => {
                let tx = flux_tx(l.pid)?;
                presets::decode(&l.request(tx, 15, 0x82, 80, &[0, 22])?, 1 << 1, 0, 22)?
            }
            Self::Indicator(tx) | Self::HeadsetIndicator(tx) => {
                match l.request(tx, 7, 0x90, 1, &[])?.as_slice() {
                    &[mode @ 1..=3] => Value::Indicator(mode),
                    _ => bail!("Unsupported indicator mode"),
                }
            }
            Self::ReceiverLeds => Value::ReceiverLeds(receiver_leds::read(l)?),
            Self::ReceiverQuality => Value::ReceiverQuality(receiver_leds::quality(l)?),
            Self::SwitchOptimization => keyswitch::read(l)?,
            Self::KeyboardMode => Value::WindowsMode(mode_slider::windows(l)?),
            Self::BladeBrightness if system::dual_power(l.pid) => {
                Value::Brightness(system::level(l, 1)?)
            }
            Self::BladeBrightness => match l.request(0xff, 14, 0x84, 2, &[1])?.as_slice() {
                &[1, raw] => Value::Brightness(raw),
                _ => bail!("Invalid keyboard brightness"),
            },
            Self::FastPolling { .. }
                if polling::profile_keyboard(l.pid) || self.profile_polling_slot().is_some() =>
            {
                let slot = self.checked_edit_slot(l, reviewed)?;
                self.read_at(l, slot)?
            }
            Self::Dpi { .. }
            | Self::FastPolling { .. }
            | Self::Effect { .. }
            | Self::Zone { .. } => self.read_at(l, 0)?,
            Self::Polling(tx) => {
                let [divisor] = l.request(tx, 0, 0x85, 1, &[])?[..] else {
                    bail!("Invalid polling response");
                };
                polling::decode(l.pid, self, divisor)?
            }
            Self::ProfilePolling(profile) => profile.read(l)?,
            Self::EarbudLevels => {
                ensure!(audio::earbuds(l.pid), "Unsupported connection");
                let &[left, right] = l.request(31, 7, 0x80, 2, &[])?.as_slice() else {
                    bail!("Invalid headset battery")
                };
                let data = [left, right];
                ensure!(
                    data.iter().all(|&n| n <= 100 || n == 255),
                    "Invalid headset battery percentage"
                );
                ensure!(data != [255; 2], "Battery temporarily unavailable");
                Value::EarbudLevels(data.map(|n| (n != 255).then_some(n)))
            }
            Self::Battery(_) if sound::has_battery(l.pid) || audio::earbuds(l.pid) => {
                bail!("Use the headset output and input reports")
            }
            Self::Battery(_) if gamepad::layout(l.pid).is_some() => gamepad::battery(l)?,
            Self::Battery(tx) if battery::address(l.pid).is_some() || matches!(tx, 0 | 0x80) => {
                battery::read(l, tx)?
            }
            Self::Battery(tx) if audio::valkyrie(l.pid) || audio::headset_power(l.pid) => {
                // Valkyrie reports a percentage directly, unlike Clio.
                let &[0, level @ 0..=100] = l.request(tx, 7, 0x80, 2, &[0])?.as_slice() else {
                    bail!("Invalid headset battery percentage");
                };
                Value::Battery(level, battery::headset_charge(l, tx))
            }
            Self::Battery(tx) => battery::conventional(l, tx)?,
            Self::Kraken { .. } => bail!("Expected the headset interface"),
            Self::Cooler(_) | Self::Radiator | Self::Pump | Self::CoolingLights => {
                bail!("Read the Hanbo controller directly")
            }
            Self::Vent(n) => Value::Vent(vent::read(l, n)?),
            Self::Ports => Value::Ports(strips::Ports::read(l)?),
            Self::Fan(_) => bail!("Read the fan inventory first"),
            Self::Chroma(_) => bail!("Read individual zones"),
            Self::Brightness {
                tx: 0,
                extended: false,
                zone: 0,
            } if l.pid == 0xf51 => accessory::core_brightness(l)?,
            Self::Brightness {
                tx,
                extended: false,
                zone,
            } => {
                let b = l.request(tx, 3, 0x83, 3, &[1, zone])?;
                ensure!(
                    b.len() == 3 && b[..2] == [1, zone],
                    "Invalid brightness response"
                );
                Value::Brightness(b[2])
            }
        })
    }
    fn change(self, l: &mut Link, old: Value, new: Value) -> Result<()> {
        self.change_from(l, old, new, None, None, &mut None)
    }
    fn change_from(
        self,
        l: &mut Link,
        old: Value,
        new: Value,
        reviewed: Option<u8>,
        review: Option<EditReview>,
        evidence: &mut Option<WriteEvidence>,
    ) -> Result<()> {
        // One field per confirmation. Never retry an ambiguous write.
        ensure!(
            old != new
                || self
                    .saved_polling()
                    .is_some_and(|(_, saved)| matches!(new, Value::Polling(hz) if hz != saved)),
            "No change"
        );
        if self == Self::SmartDimming {
            // The editor supplies the original GET. A direct one-shot
            // operation captures and verifies its own current bank.
            let review = match review {
                Some(EditReview::Dimming(review)) => review,
                None => smart_dimming::Review::read(l)?.0,
                Some(EditReview::Backlight(_)) => bail!("Read controls first"),
            };
            return review.change(l, old, new);
        }
        *evidence = Some(WriteEvidence::NotSent);
        let slot = self.checked_edit_slot(l, reviewed)?;
        *evidence = None;
        if self == Self::Ports {
            return strips::Ports::change(l, old, new);
        }
        if let Self::Laptop(f) = self {
            return f.change(l, old, new);
        }
        if self == Self::PerformanceMode {
            let (Value::PerformanceMode(a), Value::PerformanceMode(b)) = (old, new) else {
                bail!("Expected a system performance setting")
            };
            return system::cooling::change(l, a, b);
        }
        if matches!(self, Self::Dynamic | Self::Rotation) {
            return advanced::change(l, self, old, new);
        }
        if self == Self::PlaybackEq && bands::order::supports(l.pid) {
            let (Value::StoredEq(b), Value::StoreEq(cmd)) = (old, new) else {
                bail!("Expected an onboard playback edit")
            };
            return bands::order::change(l, b, cmd, evidence);
        }
        if self == Self::PlaybackEq && speakers::leviathan::supported(l.pid) {
            let (Value::SoundbarEq(a), Value::SoundbarEq(b)) = (old, new) else {
                bail!("Expected speaker equalizer")
            };
            return speakers::leviathan::change(l, a, b, evidence);
        }
        if self == Self::PlaybackEq && speakers::v2::supported(l.pid) {
            let (Value::NommoEq(a), Value::NommoEq(b)) = (old, new) else {
                bail!("Expected a Nommo V2 equalizer")
            };
            return speakers::v2::change(l, a, b);
        }
        if let (Self::Gamepad(s), Value::UsbMode(mode)) = (self, new) {
            return s.enumerate(l, old, mode);
        }
        if let Self::Gamepad(s) = self
            && matches!(new, Value::Motors(_))
        {
            return s.change_motors(l, old, new);
        }
        if let Self::Pad(f) = self {
            return f.change(l, old, new);
        }
        if let Self::Seiren(s) = self {
            return s.change(l, old, new);
        }
        if let Self::MixerEffect(s) = self {
            return s.change(l, old, new);
        }
        if let Self::Processor(s) = self {
            return s.change(l, old, new);
        }
        if self == Self::AudioEnhancement {
            let (Value::AudioEnhancement(a), Value::AudioEnhancement(b)) = (old, new) else {
                bail!("Expected a speaker enhancement")
            };
            return speakers::nommo::change(l, a, b);
        }
        if self == Self::MicEq {
            let (Value::MicEq(a), Value::MicEq(b)) = (old, new) else {
                bail!("Expected microphone equalizer")
            };
            return bands::mic::change(l, a, b);
        }
        if self == Self::PlaybackEq
            && let (Value::BandEq(a), Value::BandEq(b)) = (old, new)
        {
            if bands::v4::supports(l.pid) {
                return bands::v4::change(l, a, b);
            }
            return bands::change(l, a, b);
        }
        if self == Self::PlaybackEq
            && let (Value::HeadphoneEq(a), Value::HeadphoneEq(b)) = (old, new)
        {
            return valkyrie::change(l, a, b);
        }
        if self == Self::PlaybackEq {
            let (Value::SpeakerEq(a), Value::SpeakerEq(b)) = (old, new) else {
                bail!("Expected speaker equalizer")
            };
            return speakers::change(l, a, b);
        }
        if self == Self::Surface {
            let (Value::Mat(before), Value::Mat(after)) = (old, new) else {
                bail!("Expected a surface selection")
            };
            return calibration::surfaces::change(l, before, after);
        }
        if self == Self::SurfaceTracking {
            ensure!(l.pid == 0xb9, "Unsupported surface sensor");
            let (Value::SurfaceTracking(before), Value::SurfaceTracking(after)) = (old, new) else {
                bail!("Expected surface calibration settings")
            };
            use calibration::surfaces::Setting;
            return calibration::surfaces::change(
                l,
                Setting::from_lift(before),
                Setting::from_lift(after),
            );
        }
        if self == Self::Tracking {
            let (Value::Tracking(before), Value::Tracking(after)) = (old, new) else {
                bail!("Expected tracking distances")
            };
            return calibration::change(l, before, after);
        }
        if let Self::Timer(which, tx) = self {
            return which.change(l, tx, old, new);
        }
        if self == Self::HapticProfile {
            let (Value::HapticProfile(a), Value::HapticProfile(b)) = (old, new) else {
                bail!("Expected an Audio-to-Haptics profile");
            };
            return vibration::change(l, a, b);
        }
        // Stages must patch the current report and check it in the same step.
        let mut threshold = None;
        if !matches!(self, Self::Stages { .. }) {
            *evidence = Some(WriteEvidence::NotSent);
            let current = if let Self::Threshold(tx) = self {
                let (route, value) = power::read_threshold(l, tx)?;
                threshold = Some(route);
                value
            } else {
                self.read_checked(l, Some(slot))?
            };
            if current != old && self.lighting_channel() {
                bail!(quick_lighting::StaleLighting);
            }
            ensure!(
                current == old && self.edit_slot(l)? == slot,
                "Device setting changed. Read controls again"
            );
            *evidence = None;
        }
        if self.original_receiver_only() {
            receiver_leds::check(l, self)?;
        }
        let bank = match review {
            Some(EditReview::Backlight(bank)) => Some(bank),
            _ => None,
        };
        // Check the shortcut's bank after the last level read. A reported
        // zone also has a geometry GET inside write_at, so check it there.
        if let Some(bank) = bank
            && !matches!(self, Self::Zone { .. })
        {
            bank.check(l)?;
        }
        match (self, new) {
            (Self::Sound(sound::Setting::Cosplay), v) if l.pid == 0x5b6 => {
                sound::cosplay::numbered_write(l, v)?
            }
            (Self::Mixer(zone), value) => mixer::write(l, zone, value)?,
            (Self::Haptics, value) => accessory::write(l, value)?,
            (Self::HapticZone(zone), Value::Monitor(value)) => zone.write(l, value)?,
            (Self::HapticGain, Value::Monitor(value)) => vibration::set_gain(l, value)?,
            (Self::Gamepad(s), value) => s.write(l, value)?,
            (Self::Valkyrie(s), value) => s.write(l, value)?,
            (Self::Cancellation, value) => noise::write(l, value)?,
            (Self::Sidetone(s), value) => s.write(l, value)?,
            (Self::Listening(s), v) => s.write(l, v)?,
            (Self::GameChat, Value::MonitorLevel(n @ 0..=20)) => {
                l.request(31, 24, 100, 1, &[20 - n])?;
            }
            (Self::System(s), v) => s.write(l, old, v)?,
            (Self::Prompt(s), value) => s.write(l, value)?,
            (Self::Oled(s), value) => s.write(l, value)?,
            (Self::Subwoofer, Value::Subwoofer(n)) => speakers::set_subwoofer(l, n)?,
            (Self::BassBoost, Value::Monitor(n)) => speakers::nommo::set_bass(l, n)?,
            (Self::Headset(s), Value::Headset(field, raw)) if field == s => s.write(l, raw)?,
            (
                Self::Stages { .. }
                | Self::Dpi { .. }
                | Self::Brightness { extended: true, .. }
                | Self::FreeSpin
                | Self::Scroll(_)
                | Self::Acceleration
                | Self::SmartReel,
                _,
            ) => self.write_at(l, slot, old, new)?,
            (Self::SilenceDetection, Value::Toggle(on)) if power::clio(l.pid) || l.pid == 0xf66 => {
                l.request(0x1f, 7, 8, 3, &[0, u8::from(on), 0])?;
            }
            (Self::FunctionRow { selector, tx }, Value::Toggle(function)) => {
                match selector {
                    None => l.request(tx, 2, 0x28, 1, &[u8::from(function)])?,
                    Some(slot) => l.request(tx, 2, 0x06, 2, &[slot, u8::from(!function)])?,
                };
            }
            (Self::Handedness(tx), Value::Toggle(left)) => {
                l.request(tx, 0, 0x33, 1, &[u8::from(left)])?;
            }
            (Self::BladeGame, Value::Toggle(enabled)) => {
                // Key-cover and lift status are read-only parts of the GET.
                l.request(0xff, 0, 0x08, 4, &[u8::from(enabled), 0, 0, 0])?;
            }
            (Self::FluxIndicator(zone @ (22 | 23)), Value::Toggle(on)) => {
                let tx = flux_tx(l.pid)?;
                l.request(tx, 15, 4, 3, &[1, zone, u8::from(on) * 255])?;
            }
            (_, Value::Toggle(enabled)) => {
                let (tx, class, op, selector, inverted) = self.toggle(&[1])?;
                let mut data = selector.to_vec();
                data.push(u8::from(enabled ^ inverted));
                l.request(tx, class, op, data.len() as u8, &data)?;
            }
            (Self::Sleep(tx), Value::Sleep(seconds)) if power::valid_timeout(l.pid, seconds) => {
                l.request(tx, 7, 3, 2, &seconds.to_be_bytes())?;
            }
            (Self::SilenceTimeout, Value::Sleep(seconds))
                if power::valid_silence_timeout(l.pid, seconds) =>
            {
                if l.pid == speakers::v2::X {
                    return speakers::v2::set_timeout(l, seconds);
                }
                l.request(0x1f, 7, 3, 2, &seconds.to_be_bytes())?;
            }
            (Self::Threshold(_), Value::Threshold(level))
                if power::writable_threshold(l.pid, level) =>
            {
                let route = threshold.context("Read controls first")?;
                if let Err(error) = route.write(l, level) {
                    // The device can apply a SET even if its reply was lost.
                    // Verify the exact byte on the same handle, never resend.
                    if settled_value(old, || route.read(l)).is_ok_and(|actual| actual == new) {
                        return Ok(());
                    }
                    return Err(error.context("Could not verify the battery threshold"));
                }
            }
            (Self::DischargeCurve, Value::Chemistry(kind)) if matches!(l.pid, 0xb8 | 0xe0) => {
                l.request(31, 7, 0x14, 1, &[kind as u8])?;
            }
            (Self::FluxColor, value @ Value::Effect(1, _)) => {
                let tx = flux_tx(l.pid)?;
                let data = presets::data(0, 22, value)?;
                l.request(tx, 15, 2, data.len() as u8, &data)?;
            }
            (Self::Indicator(tx) | Self::HeadsetIndicator(tx), Value::Indicator(mode @ 1..=3)) => {
                l.request(tx, 7, 0x10, 1, &[mode])?;
            }
            (Self::ReceiverLeds, Value::ReceiverLeds(modes)) if modes.iter().all(|&m| m <= 4) => {
                l.request(0x1f, 7, 0x15, 3, &modes)?;
            }
            (Self::SwitchOptimization, Value::SwitchOptimization(gaming)) => {
                keyswitch::write(l, slot, gaming)?
            }
            (Self::BladeBrightness, Value::Brightness(raw)) if system::dual_power(l.pid) => {
                if let Err(error) = system::set_level(l, 1, raw) {
                    // A missing acknowledgement can follow a successful
                    // SET. Only accept the exact level on this same bank.
                    if error.is::<crate::link::NoMatchingReply>()
                        && settled_value(old, || self.read_checked(l, Some(slot)))
                            .is_ok_and(|actual| actual == new)
                    {
                        return Ok(());
                    }
                    return Err(error);
                }
            }
            (Self::BladeBrightness, Value::Brightness(raw)) => {
                l.request(0xff, 14, 4, 2, &[1, raw])?;
            }
            (Self::Polling(tx), Value::Polling(hz)) if self.rates_for(l.pid).contains(&hz) => {
                // Basilisk Ultimate uses FF for GET, 1F for SET on either link.
                let tx = if matches!(l.pid, 0x86 | 0x88) {
                    0x1f
                } else {
                    tx
                };
                let ack = l.request(tx, 0, 5, 1, &[(1000 / hz) as u8]);
                polling::check_ack(ack, 0, || self.read(l))?;
            }
            (Self::ProfilePolling(profile), Value::Polling(hz))
                if self.rates_for(l.pid).contains(&hz) =>
            {
                profile.write(l, hz)?;
            }
            (Self::FastPolling { store_tx, .. }, Value::Polling(hz))
                if self.rates_for(l.pid).contains(&hz) =>
            {
                if self.profile_polling_slot().is_some() {
                    // Only this slot replied. Do not issue an unverified live SET.
                    self.write_at(l, slot, old, new)?;
                } else if store_tx.is_some() {
                    polling::change_live_and_stored(l, self, slot, old, hz)?;
                } else {
                    let selector = if polling::profile_keyboard(l.pid) {
                        slot
                    } else {
                        0
                    };
                    self.set_fast(l, selector, hz)?;
                }
            }
            (Self::Effect { .. } | Self::Zone { .. }, _) => {
                self.write_at_reviewed(l, 0, old, new, bank)?
            }
            (
                Self::Brightness {
                    tx,
                    extended: false,
                    zone,
                },
                Value::Brightness(raw),
            ) => {
                l.request(tx, 3, 3, 3, &[1, zone, raw])?;
            }
            _ => bail!("Invalid or read-only setting"),
        }
        // A SET timeout is ambiguous. Only reaching the verification read
        // proves that the command completed, even if the GET then fails.
        *evidence = Some(WriteEvidence::Sent);
        let actual = match self {
            Self::Threshold(_) => {
                let route = threshold.context("Read controls first")?;
                settled_value(old, || route.read(l))
            }
            _ if self.keyboard_backlight(l.pid) => self.backlight_after_write(l, slot, old),
            Self::BladeBrightness if system::dual_power(l.pid) => {
                settled_value(old, || self.read_checked(l, Some(slot)))
            }
            Self::Polling(_)
            | Self::ProfilePolling(_)
            | Self::FastPolling { .. }
            | Self::ReceiverLeds
            | Self::Sleep(_)
            | Self::Brightness { extended: true, .. }
            | Self::Zone { .. } => settled_value(old, || self.read_checked(l, Some(slot))),
            _ => self.read_checked(l, Some(slot)),
        };
        if self == Self::Listening(listening::Field::BluetoothSwitch) && actual.is_err() {
            bail!(
                "Bluetooth switch sent. The USB connection ended before the new source could be verified. Check the input on your device."
            )
        }
        let actual = actual?;
        *evidence = (actual != new).then_some(WriteEvidence::Different(actual));
        if actual != new && matches!(self, Self::Threshold(_) | Self::Sleep(_)) {
            bail!(
                "{} returned {} after requesting {}. Refresh to check the device.",
                self.label(),
                actual.display_for(l.pid),
                new.display_for(l.pid)
            );
        }
        ensure!(actual == new, "Device did not confirm the new value");
        Ok(())
    }
}

/// Acknowledgement and activation need not coincide. Retry only a valid
/// read returning the exact old value, never the write. These are the
/// first two settle intervals from Link::confirm.
fn settled_value(previous: Value, mut read: impl FnMut() -> Result<Value>) -> Result<Value> {
    let mut current = read()?;
    for delay in [15, 100] {
        if current != previous {
            break;
        }
        if !crate::TEST_SUPPORT {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        current = read()?;
    }
    Ok(current)
}

pub type Readings = Vec<(Control, Result<Value, String>)>;

/// A partial inspection still has useful controls. Keep the first unavailable
/// row's typed rejection before its error is rendered for the UI. Neither a
/// later row nor a successful fallback may stand in for that rejection.
#[derive(Default)]
pub struct ReadFailure(Option<(Control, Option<crate::link::DeviceStatus>)>);

impl ReadFailure {
    fn capture<'a>(&mut self, control: Control, error: &'a anyhow::Error) -> &'a anyhow::Error {
        self.0
            .get_or_insert_with(|| (control, error.downcast_ref().copied()));
        error
    }

    fn message(&mut self, control: Control, error: &anyhow::Error) -> String {
        format!("{:#}", self.capture(control, error))
    }

    fn chroma(&mut self, control: Control, phase: &str, error: &anyhow::Error) -> String {
        let message = self.message(control, error);
        if message.contains("0F/") {
            message
        } else {
            // Preserve the stage on parser failures in --read-controls.
            // Transport failures already include the rejected command.
            format!("{phase}: {message}")
        }
    }

    /// Overlays may have removed the unavailable control. Only attach its
    /// status when it still corresponds to the first failure shown.
    pub fn status(self, rows: &Readings) -> Option<crate::link::DeviceStatus> {
        let (control, status) = self.0?;
        let (shown, _) = rows.iter().find(|(_, value)| value.is_err())?;
        if *shown == control { status } else { None }
    }
}

#[derive(Clone, Copy)]
pub struct Change {
    pub pid: u16,
    pub control: Control,
    pub previous: Value,
    pub next: Value,
}
#[derive(Default)]
pub struct Session(
    Option<(Link, Vec<(Control, Value)>)>,
    Option<SpecialSession>,
    Option<u8>,
    // A native dimming edit targets stored memory. Its authority is the
    // identity observed at GET time, not just the visible bank number.
    Option<smart_dimming::Review>,
);

enum SpecialSession {
    Controller(Box<gamepad::calibration::Capture>),
    Hanbo(Box<hanbo::Controller>),
    Stream(stream::Session),
    #[cfg(not(target_os = "macos"))]
    Asrock(asrock::Session),
    Kraken(kraken::Session),
    Camera(camera::Session),
    Display(display::Session),
    Bluetooth(ble::Session),
    Microphone(microphone::Session),
    Sound(sound::Session),
    Nxp(nxp::Session),
}

// Chroma region reports consist of five-byte records. Only expose decorative
// lights, excluding power, charge, macro-recording and other indicators.
fn flux_tx(pid: u16) -> Result<u8> {
    match pid {
        0x68 => Ok(31),
        0x69 => Ok(0),
        _ => bail!("No power indicators on this device"),
    }
}

/// The five-byte records of a Chroma region list. Blade laptops (seen on
/// the Blade 16 029F) declare one more byte than their records and send a
/// zero there. Only zero padding shorter than a record is ignored.
pub(crate) fn region_records(data: &[u8]) -> Result<&[u8]> {
    let end = data.len() - data.len() % 5;
    ensure!(
        end > 0 && data[end..].iter().all(|&b| b == 0),
        "Malformed region list"
    );
    Ok(&data[..end])
}
// Direct USB, one backlight. Sizes are DeviceMaxRow/Col from the
// per-model Chroma definition, not the bounds of the keyboard drawing.
fn keyboard_backlight(pid: u16) -> Option<(u8, [u8; 2])> {
    match pid {
        0x021e => Some((0x3f, [6, 22])),
        0x025d | 0x025e => Some((0x1f, [6, 22])),
        0x02e3 => Some((0x1f, [5, 16])),
        0x02ea => Some((0x1f, [6, 18])),
        _ => None,
    }
}

fn supported_region(pid: u16, tx: u8, zone: u8) -> bool {
    match pid {
        // Indicator brightness uses a stored switch, while its single
        // static color is on live profile zero. Keep it out of RGB scenes.
        0x68 | 0x69 if matches!(zone, 22 | 23) => false,
        // The detachable thumb grid shares the backlight. A receiver's
        // underglow cannot be treated as part of the mouse.
        0xa7 | 0xa8 => tx == 0x1f && matches!(zone, 4 | 5),
        // Only the linker's own underglow. The mouse has another address.
        0xa4 => tx == 0xff && matches!(zone, 10 | 15),
        strips::HDK if matches!(zone, 26..=29) => tx == 0x1f,
        0xf1f => tx == 0x3f && matches!(zone, 26..=31),
        // The wireless controller has three ports. Use only the
        // protocol 2.5 interface, never the separate frame interface.
        0xf2c => tx == 0x1f && matches!(zone, 26..=28),
        _ => matches!(zone, 1 | 4 | 5 | 10 | 11 | 16..=18 | 22 | 23),
    }
}

fn aggregate_argb(pid: u16, tx: u8, data: &[u8]) -> bool {
    pid == strips::USB && tx == 0x3f && data == [0, 0x19, 3, 6, 80]
}

fn regions(l: &mut Link, tx: u8) -> Result<Vec<Control>> {
    if let Some(legacy) = legacy_matrix::find(l.pid) {
        return Ok(vec![legacy.region(l, tx)?.0]);
    }
    let keyboard = keyboard_backlight(l.pid);
    if let Some((expected, _)) = keyboard {
        ensure!(
            l.io.paired_receiver().is_none() && tx == expected,
            "Unknown lighting zone"
        );
    }
    let data = l.request(tx, 15, 0x80, 80, &[])?;
    if keyboard.is_some() && data.is_empty() {
        return Err(crate::link::RegionsUnavailable.into());
    }
    let data = region_records(&data)?;
    // The USB ARGB controller can advertise one aggregate 6 x 80 RGB
    // region instead of individual port records. Resolve only active ports
    // from its independently validated inventory and verify each selector.
    if aggregate_argb(l.pid, tx, data) {
        ensure!(
            l.io.paired_receiver().is_none(),
            "Unexpected ARGB receiver route"
        );
        let ports = strips::Ports::read(l)?;
        ports.limits(l.pid)?;
        let mut found = Vec::new();
        for i in 0..6 {
            if ports.length(i) != 0 {
                found.push(Control::Zone {
                    tx,
                    zone: 26 + i as u8,
                });
            }
        }
        // Callers read every selector separately. Keeping failed ports in
        // the list prevents a partial read from authorizing a linked write.
        ensure!(!found.is_empty(), "No active ARGB lighting zones");
        return Ok(found);
    }
    // These direct keyboard definitions describe only a single RGB
    // backlight. Never activate the all-regions selector on another setup.
    if let Some((_, size)) = keyboard {
        ensure!(
            matches!(data, [5, _, 3, a, b] if [*a, *b] == size || [*b, *a] == size),
            "No compatible lighting zones"
        );
    }
    let mut found = vec![];
    for r in data.chunks_exact(5) {
        let zone = r[0];
        if !supported_region(l.pid, tx, zone) {
            continue;
        }
        let c = Control::Zone { tx, zone };
        ensure!(!found.contains(&c), "Duplicate region");
        found.push(c);
    }
    ensure!(!found.is_empty(), "No compatible lighting zones");
    Ok(found)
}
fn effect_control(l: &mut Link, tx: u8, zone: u8) -> Result<Control> {
    if quick_lighting::monochrome(l.pid) {
        let c = Control::Brightness {
            tx,
            extended: true,
            zone,
        };
        ensure!(
            PRODUCTS[&l.pid].controls.contains(&c),
            "Unknown lighting zone"
        );
        return quick_lighting::fixed_effect(l.pid, c).context("Unknown lighting zone");
    }
    let legacy = legacy_matrix::find(l.pid);
    if let Some(spec) = legacy {
        ensure!(spec.accepts(tx, zone), "Unknown lighting zone");
    }
    let list = l.request(tx, 15, 0x81, 80, &[zone]);
    let mut mask = match list {
        Ok(ids) => effect_mask(&ids, zone)?,
        Err(error)
            if l.pid == strips::USB
                && tx == 0x3f
                && (26..=31).contains(&zone)
                && l.io.paired_receiver().is_none()
                && error
                    .downcast_ref::<crate::link::DeviceStatus>()
                    .and_then(|status| status.code_for(l.pid))
                    == Some(5) =>
        {
            // Firmware reporting one aggregate RGB region may publish its
            // effect catalogue at selector zero rather than each port.
            // Require that exact region record and the individual port's
            // own current effect. Do not copy an aggregate state to a port.
            let raw = l.request(tx, 15, 0x80, 80, &[])?;
            ensure!(
                aggregate_argb(l.pid, tx, region_records(&raw)?),
                "Unexpected ARGB layout"
            );
            let ports = strips::Ports::read(l)?;
            ports.limits(l.pid)?;
            ensure!(
                ports.length(usize::from(zone - 26)) > 0,
                "Inactive ARGB port"
            );
            let ids = l
                .request(tx, 15, 0x81, 80, &[0])
                .context("Aggregate ARGB effect list (selector 0)")?;
            let mask = effect_mask(&ids, 0)?;
            let control = Control::Effect { tx, zone, mask };
            // A matching port-specific 0F/82 readback is indispensable.
            // It also prevents guessing colors owned by OpenRGB.
            control
                .read_at(l, 0)
                .context("Individual ARGB effect readback (0F/82)")?;
            mask
        }
        Err(error) => return Err(error),
    };
    if let Some(spec) = legacy {
        mask &= spec.effects;
    }
    ensure!(mask & !(1 << 8) != 0, "No supported quick effects");
    Ok(Control::Effect { tx, zone, mask })
}
fn effect_mask(ids: &[u8], zone: u8) -> Result<u16> {
    ensure!(ids.len() >= 2 && ids[0] == zone, "Invalid effect list");
    Ok(ids[1..]
        .iter()
        .filter(|&&id| matches!(id, 0..=9 | 12))
        .fold(0, |m, id| m | (1 << id)))
}

// Synapse product 3900 maps UI ports 26..33 to thermal IDs 5..12.
// Only active ports may be queried. No force-probe or fan control writes.
fn fan_ports(link: &mut Link) -> Result<Vec<u8>> {
    ensure!(link.pid == 0xf3c, "Wrong fan controller");
    let info = link.request(0, 0, 0xb5, 80, &[])?;
    ensure!(info.len() >= 2 && info[1] <= 8, "Invalid fan count");
    let ports = info
        .get(2..2 + usize::from(info[1]))
        .context("Truncated fan inventory")?;
    ensure!(ports.iter().all(|v| *v <= 2), "Unknown fan state");
    Ok(ports.to_vec())
}

fn fan_speed(link: &mut Link, port: u8, ports: &[u8]) -> Result<Value> {
    ensure!(
        link.pid == 0xf3c && (1..=8).contains(&port),
        "Unknown fan port"
    );
    match ports.get(usize::from(port - 1)) {
        Some(1) => (),
        Some(2) => bail!("Unsupported fan"),
        _ => bail!("No active fan"),
    }
    let id = port + 4;
    let reply = link.request(port, 13, 0x81, 6, &[1, id])?;
    ensure!(
        reply.len() == 6 && reply[..2] == [1, id],
        "Invalid fan speed report"
    );
    let rpm = u16::from_be_bytes([reply[4], reply[5]]);
    ensure!(rpm != u16::MAX, "Fan speed unavailable");
    Ok(Value::FanSpeed(rpm))
}

#[cfg(test)]
fn read_controls(p: &Product, link: &mut Link) -> Readings {
    read_controls_with(p, link, Control::read)
}

fn verified_controls(
    p: &Product,
    link: &mut Link,
) -> Result<(Option<u8>, Readings, Option<smart_dimming::Review>)> {
    verified_controls_observed(p, link, &mut ReadFailure::default())
}

fn verified_controls_observed(
    p: &Product,
    link: &mut Link,
    failure: &mut ReadFailure,
) -> Result<(Option<u8>, Readings, Option<smart_dimming::Review>)> {
    let receiver = link.io.paired_receiver();
    let slot = onboard::baseline(link)?;
    let mut dimming = None;
    let mut values = read_controls_observed(p, link, failure, |control, link| {
        if control == Control::SmartDimming {
            let (review, value) = smart_dimming::Review::read(link)?;
            ensure!(
                review.slot() == slot.unwrap_or(1),
                "Profile switched during read. Refresh the device."
            );
            dimming = Some(review);
            Ok(value)
        } else {
            // The outer bank checks alone cannot catch a temporary switch
            // between individual GETs. Check each active-slot selector too.
            control.read_checked(link, slot)
        }
    });
    for (control, reading) in &mut values {
        if matches!(reading, Ok(Value::Polling(_))) {
            // A missing stored response does not invalidate a valid live GET.
            *control = control.observe_polling(link).unwrap_or(*control);
        }
        // A profile-only fallback can identify a replacement bank and
        // then fail its GET. Do not admit the rest of that panel either.
        if let (Some(expected), Some(actual)) = (slot, control.observed_polling_bank()) {
            ensure!(
                actual == expected,
                "Profile switched during read. Refresh the device."
            );
        }
    }
    ensure!(
        onboard::baseline(link)? == slot,
        "Profile switched during read. Refresh the device."
    );
    ensure!(
        link.io.paired_receiver() == receiver,
        "Receiver pairing changed during read. Refresh the device."
    );
    Ok((slot, values, dimming))
}

/// CLI diagnostics select one receiver explicitly. Do not discover every
/// dock or fall back to a direct device if the requested child is asleep.
pub fn read_paired_mouse(pid: u16, receiver: u16) -> Result<(Readings, String)> {
    use crate::pairing::{radio, supports};
    let p = PRODUCTS.get(&pid).context("Unknown mouse")?;
    ensure!(
        p.mouse_receiver() && !p.dedicated() && supports(receiver, pid),
        "No catalog mouse route for {pid:04X} via {receiver:04X}"
    );
    let (link, info) = radio::diagnostic(pid, receiver)?;
    let (rows, summary) = paired_readings(p, receiver, link)?;
    Ok((rows, format!("{info}\n{summary}")))
}

pub fn read_fixed_child(pid: u16, receiver: u16) -> Result<(Readings, String)> {
    ensure!(
        crate::pairing::fixed_children(receiver).is_some_and(|ids| ids.contains(&pid)),
        "No fixed device route for {pid:04X} via {receiver:04X}"
    );
    let (mut link, info) = crate::pairing::radio::diagnostic(pid, receiver)?;
    let (_, rows, _) = verified_controls(&PRODUCTS[&pid], &mut link)?;
    Ok((rows, info))
}

pub(crate) fn paired_readings(
    p: &Product,
    receiver: u16,
    link: Link,
) -> Result<(Readings, String)> {
    ensure!(
        link.pid == p.pid
            && link
                .io
                .paired_receiver()
                .is_some_and(|(rx, _)| rx == receiver),
        "Paired device changed"
    );
    polling::diagnostic::read(p, link)
}

#[cfg(test)]
fn read_controls_with(
    p: &Product,
    link: &mut Link,
    read: impl FnMut(Control, &mut Link) -> Result<Value>,
) -> Readings {
    read_controls_observed(p, link, &mut ReadFailure::default(), read)
}

fn basilisk_dock_live_levels(rows: &Readings) -> bool {
    [1, 4, 10].into_iter().all(|zone| {
        rows.iter().any(|(c, value)| {
            *c == (Control::Zone { tx: 0x1f, zone }) && matches!(value, Ok(Value::Brightness(_)))
        })
    })
}

fn read_controls_observed(
    p: &Product,
    link: &mut Link,
    failure: &mut ReadFailure,
    mut read: impl FnMut(Control, &mut Link) -> Result<Value>,
) -> Readings {
    if gamepad::layout(p.pid).is_some() {
        return gamepad::read_controls_observed(p, link, failure);
    }
    if p.pid == 0xf3c {
        let ports = fan_ports(link);
        return p
            .controls
            .iter()
            .map(|&c| {
                let value = match (c, &ports) {
                    (Control::Vent(port), Ok(list)) => vent::pwm(link, port, list)
                        .map(Value::Vent)
                        .map_err(|e| failure.capture(c, &e).to_string()),
                    (Control::Fan(port), Ok(list)) => {
                        fan_speed(link, port, list).map_err(|e| failure.capture(c, &e).to_string())
                    }
                    (_, Err(e)) => Err(failure.capture(c, e).to_string()),
                    _ => Err("Unknown fan controller command".into()),
                };
                (c, value)
            })
            .collect();
    }
    let mut readings = vec![];
    let mut deferred_master = None;
    for &c in &p.controls {
        if c.original_receiver_only() && link.io.paired_receiver().is_some() {
            continue;
        }
        let c = polling::for_link(link, c);
        if matches!(c, Control::Display(_)) {
            continue;
        }
        if let Control::ProfilePolling(profile) = c {
            match profile.bind(link) {
                Ok(bound) => {
                    let c = Control::ProfilePolling(bound);
                    readings.push((c, bound.read(link).map_err(|e| failure.message(c, &e))));
                }
                Err(e) => readings.push((c, Err(failure.message(c, &e)))),
            }
            continue;
        }
        if let Control::Chroma(tx) = c {
            match regions(link, tx) {
                Ok(zones) => {
                    for zone in zones {
                        readings
                            .push((zone, zone.read(link).map_err(|e| failure.message(zone, &e))));
                        if let Control::Zone { tx, zone } = zone {
                            // Keep a failed list visible to diagnostics and
                            // retry. A zero mask is never returned by
                            // effect_control and never enters the allowlist.
                            match effect_control(link, tx, zone) {
                                Ok(c) => readings.push((
                                    c,
                                    c.read(link).map_err(|e| failure.chroma(c, "0F/82", &e)),
                                )),
                                Err(e) => {
                                    let c = Control::Effect { tx, zone, mask: 0 };
                                    readings.push((c, Err(failure.chroma(c, "0F/81", &e))));
                                }
                            }
                        }
                    }
                }
                Err(e) => readings.push((c, Err(failure.message(c, &e)))),
            }
        } else {
            if let Some(effect) = quick_lighting::fixed_effect(p.pid, c) {
                readings.push((
                    effect,
                    read(effect, link).map_err(|e| failure.message(effect, &e)),
                ));
            }
            let result = read(c, link);
            // A dock-connected 35K can reject the stored master and report
            // different per-zone stored levels. The live Lighting editor
            // already drives the three actual live zones. Do not inject
            // a false master value into the writable/profile allowlist.
            if p.pid == 0x00cd
                && link
                    .io
                    .paired_receiver()
                    .is_some_and(|(rx, _)| rx == 0x00a4)
                && matches!(
                    c,
                    Control::Brightness {
                        tx: 0x1f,
                        extended: true,
                        zone: 0
                    }
                )
                && result.as_ref().err().is_some_and(|e| {
                    e.downcast_ref::<onboard_settings::BasiliskMixedStoredBrightness>()
                        .is_some()
                })
            {
                deferred_master = Some((readings.len(), c, result.unwrap_err()));
                continue;
            }
            if result.is_err()
                && let Some((control, value)) = polling::direct_fallback(link, c)
            {
                readings.push((control, Ok(value)));
            } else {
                readings.push((c, result.map_err(|e| failure.message(c, &e))));
            }
        }
    }
    if let Some((at, control, error)) = deferred_master
        && !basilisk_dock_live_levels(&readings)
    {
        readings.insert(at, (control, Err(failure.message(control, &error))));
    }
    if p.pid == elite_lighting::PID {
        elite_lighting::discover(link, &mut readings);
    }
    readings
}
impl Session {
    fn from_controls(link: Link, allowed: Vec<(Control, Value)>, slot: Option<u8>) -> Self {
        Self(Some((link, allowed)), None, slot, None)
    }

    pub fn forget_removed(&mut self, usb: &[u16]) {
        if let Some(other) = &self.1 {
            let id = match other {
                #[cfg(not(target_os = "macos"))]
                SpecialSession::Asrock(_) => 0x30a,
                SpecialSession::Controller(s) => s.pid,
                SpecialSession::Stream(s) => s.pid(),
                SpecialSession::Bluetooth(c) => c.pid,
                SpecialSession::Microphone(c) => c.pid(),
                SpecialSession::Sound(c) => c.pid,
                SpecialSession::Nxp(c) => c.pid,
                SpecialSession::Camera(c) => c.pid(),
                SpecialSession::Display(s) => s.pid,
                SpecialSession::Hanbo(_) => hanbo::PID,
                SpecialSession::Kraken(c) => c.pid,
            };
            if !usb.contains(&id) {
                self.1 = None;
            }
        }
        if self.0.as_ref().is_some_and(|(l, _)| !usb.contains(&l.pid)) {
            self.0 = None;
            self.2 = None;
            self.3 = None;
        }
    }
    /// Status reads must not replace the handle or values used to validate
    /// an edit. Reuse the open device when it is already being configured.
    pub fn battery(&mut self, pid: u16, routes: &crate::pairing::radio::Routes) -> Result<Battery> {
        if nxp::known(pid) {
            return nxp::battery(pid).map(|(n, c)| (n, Charge::Known(c)));
        }
        if sound::has_battery(pid) {
            return sound::battery(
                pid,
                match &mut self.1 {
                    Some(SpecialSession::Sound(session)) => Some(session),
                    _ => None,
                },
            )
            .map(|(n, c)| (n, Charge::Known(c)));
        }
        let model = PRODUCTS.get(&pid).context("Unregistered battery")?;
        let control = model.battery_control().context("No battery control")?;
        if *control == Control::BluetoothBattery {
            ensure!(
                model.bluetooth && !routes.contains_key(&pid),
                "Invalid Bluetooth battery route"
            );
            return ble::battery(pid);
        }
        let mut temporary;
        let link = match &mut self.0 {
            Some((l, _)) if l.pid == pid => l,
            _ => {
                temporary = crate::pairing::radio::controls(pid, routes)?;
                &mut temporary
            }
        };
        match control.read(link)? {
            Value::Battery(level, charging) => Ok((level, charging)),
            _ => bail!("Invalid battery value"),
        }
    }
    pub fn read(&mut self, pid: u16) -> Result<Readings> {
        self.read_via(pid, &Default::default())
    }
    /// Finish a CLI read on the same connection, without reopening or
    /// retaining a writable session for these additional checks.
    pub fn input_diagnostic(self) -> Option<String> {
        if self
            .0
            .as_ref()
            .is_some_and(|(l, _)| onboard::actuation::rapid(l.pid))
        {
            let (link, _) = self.0?;
            return onboard::actuation::summary(link, self.2);
        }
        self.button_layer_diagnostic()
    }
    pub fn cooler_tick(&mut self, stop: bool) -> Result<()> {
        if let Some(SpecialSession::Hanbo(c)) = &mut self.1 {
            if stop { c.stop()? } else { c.tick()? }
        }
        Ok(())
    }
    pub fn read_via(
        &mut self,
        pid: u16,
        routes: &crate::pairing::radio::Routes,
    ) -> Result<Readings> {
        self.read_via_observed(pid, routes, &mut ReadFailure::default())
    }

    pub fn read_via_observed(
        &mut self,
        pid: u16,
        routes: &crate::pairing::radio::Routes,
        failure: &mut ReadFailure,
    ) -> Result<Readings> {
        *failure = ReadFailure::default();
        if pid == hanbo::PID
            && let Some(SpecialSession::Hanbo(c)) = &mut self.1
            && c.reusable()
        {
            return Ok(c.readings());
        }
        *self = Self::default();
        let p = PRODUCTS.get(&pid).context("Unknown product")?;
        if pid == hanbo::PID {
            let mut controller = Box::new(hanbo::Controller::open()?);
            let rows = controller.readings();
            self.1 = Some(SpecialSession::Hanbo(controller));
            return Ok(rows);
        }
        if nxp::known(pid) {
            let (session, values) = nxp::open(pid)?;
            self.1 = Some(SpecialSession::Nxp(session));
            return Ok(values);
        }
        if matches!(p.controls.first(), Some(Control::Sound(_))) {
            let (session, values) = sound::open(p)?;
            self.1 = Some(SpecialSession::Sound(session));
            return Ok(values);
        }
        #[cfg(not(target_os = "macos"))]
        if pid == 0x30a {
            let (session, rows) = asrock::open()?;
            self.1 = Some(SpecialSession::Asrock(session));
            return Ok(rows);
        }
        if stream::known(pid) {
            let (session, rows) = stream::open(pid)?;
            self.1 = Some(SpecialSession::Stream(session));
            return Ok(rows);
        }
        if ble::known(pid) {
            ensure!(!routes.contains_key(&pid), "Invalid Bluetooth route");
            let (session, values) = ble::open(p)?;
            if p.controls != [Control::BluetoothBattery] {
                self.1 = Some(SpecialSession::Bluetooth(session));
            }
            return Ok(values);
        }
        if microphone::supported(pid) {
            let (session, values) = microphone::open(pid)?;
            self.1 = Some(SpecialSession::Microphone(session));
            return Ok(values);
        }
        if display::supported(pid) {
            // The USB stand and the video panel can each be connected
            // without the other. One must never authorize the other's writes.
            let mut rows = match display::open(pid) {
                Ok((s, rows)) => {
                    self.1 = Some(SpecialSession::Display(s));
                    rows
                }
                Err(e) => display::controls(pid)
                    .map(|c| (c, Err(format!("{e:#}"))))
                    .collect(),
            };
            match p.open_controls() {
                Ok(mut link) => {
                    let usb = read_controls_observed(p, &mut link, failure, Control::read);
                    let allowed = usb
                        .iter()
                        .filter_map(|(c, v)| v.as_ref().ok().map(|&v| (*c, v)))
                        .collect();
                    self.0 = Some((link, allowed));
                    rows.extend(usb);
                }
                Err(_) => rows.extend(
                    p.controls
                        .iter()
                        .filter(|c| !matches!(c, Control::Display(_)))
                        .map(|&c| (c, Err("Connect the USB stand for lighting.".into()))),
                ),
            }
            return Ok(rows);
        }
        if camera::supported(pid) {
            let (session, values) = camera::open(pid)?;
            self.1 = Some(SpecialSession::Camera(session));
            return Ok(values);
        }
        if kraken::route(pid).is_some() {
            let (session, rows) = kraken::open(pid)?;
            self.1 = Some(SpecialSession::Kraken(session));
            return Ok(rows);
        }
        let mut link = crate::pairing::radio::controls(pid, routes)?;
        let (slot, values, dimming) = verified_controls_observed(p, &mut link, failure)?;
        self.2 = slot;
        self.3 = dimming;
        let allowed = values
            .iter()
            .filter_map(|(c, v)| v.as_ref().ok().map(|&v| (*c, v)))
            .collect();
        self.0 = Some((link, allowed));
        Ok(values)
    }
    pub fn apply(&mut self, c: Change) -> Result<()> {
        self.apply_observed(c, &mut None)
    }
    /// A failed edit can still have reached the hardware. Preserve the normal
    /// error and its entire source chain independently of any known progress.
    pub fn apply_observed(
        &mut self,
        c: Change,
        evidence: &mut Option<WriteEvidence>,
    ) -> Result<()> {
        self.apply_checked(c, evidence, None)
    }
    fn apply_checked(
        &mut self,
        c: Change,
        evidence: &mut Option<WriteEvidence>,
        slot: Option<&crate::model::Slot>,
    ) -> Result<()> {
        *evidence = None;
        if let Some(key) = slot {
            ensure!(
                self.observed_key().as_ref() == Some(key),
                "Profile changed before restoring settings"
            );
        }
        let _lighting = if c.control.device_lighting() {
            scenes::require_device_management(c.pid)?;
            Some(scenes::device_target(c.pid))
        } else {
            None
        };
        if let Some(SpecialSession::Hanbo(s)) = &mut self.1 {
            return s.apply(c);
        }
        if let Some(SpecialSession::Display(s)) =
            self.1.take_if(|s| matches!(s, SpecialSession::Display(_)))
        {
            if matches!(c.control, Control::Display(_)) {
                self.0 = None;
                return s.apply(c);
            }
            ensure!(s.pid == c.pid, "Refresh the display first");
        }
        self.1
            .take_if(|s| matches!(s, SpecialSession::Controller(_)));
        if let Some(session) = self.1.take() {
            return match session {
                #[cfg(not(target_os = "macos"))]
                SpecialSession::Asrock(s) => s.apply(c),
                SpecialSession::Stream(s) => s.apply(c),
                SpecialSession::Bluetooth(s) => s.apply(c, evidence, slot.map(|key| key.id)),
                SpecialSession::Microphone(s) => s.apply(c),
                SpecialSession::Sound(s) => s.apply(c),
                SpecialSession::Nxp(s) => s.apply(c),
                SpecialSession::Kraken(s) => s.apply(c),
                SpecialSession::Camera(s) => s.apply(c),
                SpecialSession::Controller(_) | SpecialSession::Hanbo(_) => {
                    unreachable!("Handled above")
                }
                SpecialSession::Display(_) => bail!("Read the display again"),
            };
        }
        *evidence = Some(WriteEvidence::NotSent);
        let (mut l, allowed) = self.0.take().context("Read controls first")?;
        let slot = self.2.take();
        onboard::guard(&mut l, slot)?;
        if l.pid == c.pid
            && c.control.lighting_channel()
            && allowed
                .iter()
                .any(|&(control, v)| control == c.control && v != c.previous)
        {
            bail!(quick_lighting::StaleLighting);
        }
        ensure!(
            l.pid == c.pid && allowed.contains(&(c.control, c.previous)),
            "Control not available"
        );
        if matches!(c.control, Control::Threshold(_)) {
            power::check_threshold_rate(&mut l, &allowed)?;
        }
        if let Control::Effect { mask, .. } = c.control {
            ensure!(
                presets::supported_on(c.pid, mask, c.next, Some(c.previous)),
                "Unsupported effect options for this device"
            );
            if c.pid == elite_lighting::PID {
                *evidence = None;
                return elite_lighting::apply(&mut l, &allowed, c);
            }
        }
        let review = self.3.take();
        if c.control == Control::SmartDimming {
            ensure!(
                review
                    .as_ref()
                    .is_some_and(|r| r.slot() == slot.unwrap_or(1)),
                "Read controls first"
            );
        }
        *evidence = None;
        c.control.change_from(
            &mut l,
            c.previous,
            c.next,
            slot,
            review.map(EditReview::Dimming),
            evidence,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Simulated {
        profile_id: Option<[u8; 16]>,
        processor: Option<Link>,
        receiver: Option<(u16, bool)>,
        last: Vec<u8>,
        values: BTreeMap<(u8, u8, u8, u8), Vec<u8>>,
        writes: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>,
        ignore_write: bool,
    }
    fn key(b: &[u8; 90]) -> (u8, u8, u8, u8) {
        let (class, op) = (b[6], b[7] & 127);
        let (store, zone) = match (class, op) {
            (22, 9) if b[5] >= 3 => (b[9], b[10]),
            (13, 1 | 2 | 13) | (3, 0 | 2 | 3 | 33) | (15, 2 | 4) | (24, 3 | 16) => (b[8], b[9]),
            (0, 0x0e | 0x40) | (24, 28) | (2, 0x22 | 0x23 | 0x30) | (21, 11) | (7, 0x13) => {
                (b[8], 0)
            }
            _ => (0, 0),
        };
        (class, op, store, zone)
    }
    impl crate::link::Transport for Simulated {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.receiver
        }
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            self.last = b.to_vec();
            let (class, op) = (b[6], b[7]);
            if op < 128 {
                let mut packet = vec![b[1], class, op];
                packet.extend_from_slice(&b[8..8 + b[5] as usize]);
                self.writes.borrow_mut().push(packet);
                if self.ignore_write {
                    return Ok(());
                }
                match (class, op) {
                    (8, 2 | 4 | 7 | 10 | 12 | 16..=18)
                    | (4, 5 | 6)
                    | (0, 5 | 8 | 0x0e | 0x33 | 0x40 | 0x55)
                    | (2, 2 | 6 | 0x14..=0x17 | 0x22 | 0x23 | 0x28 | 0x30)
                    | (21, 11)
                    | (22, 9 | 12 | 35..=37)
                    | (3, 0 | 2 | 3 | 33)
                    | (15, 2 | 4 | 8)
                    | (14, 4)
                    | (11, 3 | 5 | 11 | 16 | 17 | 19 | 20)
                    | (23, 3 | 4 | 6 | 13 | 18 | 22)
                    | (24, 0 | 1 | 3 | 4 | 5 | 11 | 14 | 15 | 16 | 18 | 28 | 30 | 34 | 100)
                    | (7, 1 | 3 | 8 | 11 | 15 | 16 | 18 | 0x14 | 0x15) => (),
                    (7, 0x13)
                        if b[5] == 3 && (1..=5).contains(&b[8]) && b[9] <= 1 && b[10] <= 2 => {}
                    (24, 19) if b[5] == 1 && matches!(b[8], 7..=9 | 255) => (),
                    _ => bail!("Unexpected write"),
                }
                let mut stored = b[8..8 + b[5] as usize].to_vec();
                if (b[1], class, op, b[9]) == (0x3f, 15, 4, 0) {
                    // The Trinity's all-region SET changes each stored LED.
                    for id in [1, 4, 17] {
                        self.values.insert((15, 4, b[8], id), vec![b[8], id, b[10]]);
                    }
                }
                if (class, op) == (4, 5) {
                    assert_eq!(stored[0], 1);
                    stored[0] = 0;
                }
                if (class, op, b[9]) == (3, 0, 38) {
                    stored[0] = 0;
                    self.values.insert((3, 0, 0, 38), stored);
                } else {
                    self.values.insert(key(b), stored);
                }
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut b: [u8; 90] = self.last.as_slice().try_into()?;
            if let Some(mic) = &mut self.processor
                && (dsp::allowed(mic.pid, &b) || seiren::allowed(mic.pid, &b))
            {
                mic.io.send(&b)?;
                return mic.io.recv();
            }
            b[0] = 2;
            let key = key(&b);
            if b[7] >= 128 {
                let v =
                    self.values
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| match (key.0, key.1, key.3) {
                            (13, 0, _) => vec![2, 1, 2],
                            (13, 2, _) => vec![1, b[9], 0, 0],
                            (13, 3, _) => vec![0, 0, 0, 0, 0, 0, 22, 0, 35, 0, 48, 0],
                            (13, 8, _) => vec![1, b[9], 31],
                            (13, 9, _) => vec![2, 0],
                            (13, 10, _) => vec![2, 3],
                            (13, 11, _) => vec![2, 0x50],
                            (13, 14, _) => vec![0],
                            (13, 15, _) => vec![2],
                            (13, 16, _) if b[5] == 3 => vec![0, 1, 44],
                            (7, 12, _) => vec![18, 18],
                            (23, 3, _) => vec![70],
                            (23, 4 | 6, _) => vec![2],
                            (23, 18, _) => vec![20],
                            (23, 13 | 22, _) => vec![0; b[5] as usize],
                            (24, 0, _) if b[8..10] == [1, 2] => vec![1, 2, 0, 32],
                            (24, 1, _) if b[8..10] == [1, 1] => {
                                vec![1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
                            }
                            (24, 1, _) if b[8..10] == [1, 2] => {
                                vec![1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
                            }
                            (24, 22, 0) if b[5] == 1 => vec![32],
                            (24, 23, 0) if b[5] == 10 => vec![0; 10],
                            (24, 0, _) if b[8] == 1 => vec![1, 1, 0, 1],
                            (24, 0, 0) => vec![0, 1, 0, 1],
                            (24, 1, 0) => {
                                let mut gains = vec![0; 12];
                                gains[1] = 1;
                                gains
                            }
                            (24, 3, 3) => vec![b[8], 3, 5],
                            (24, 3, 4) => vec![0, 4, 10],
                            (24, 6, _) => vec![1, 1, 4],
                            (24, 100, _) if b[5] == 1 => vec![10],
                            (24, 96, _) if b[5] == 1 => vec![
                                b[8],
                                b[8],
                                1,
                                u8::from(b[8] == 0),
                                if b[8] < 4 { b[8] } else { b[8] + 6 },
                                0,
                            ],
                            (24, 21, _) if b[5] == 1 => vec![b[8], 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                            (24, 19, 0) if b[5] == 1 => vec![7],
                            (24, 21, 0) if b[5] == 10 => vec![0; 10],
                            (24, 30, 0) if b[5] == 1 => vec![1],
                            (24, 11 | 14 | 30 | 34, _) => vec![1, 1],
                            (24, 18, _) => vec![1, 4],
                            (24, 16, 0 | 255) => vec![1, b[9], 0],
                            (24, 4, 0) => vec![b[8], 3, 1],
                            (24, 15, 0) => vec![0, 0],
                            (24, 28, 0) => {
                                let Value::Headset(_, v) =
                                    headset::Setting::ALL[b[8] as usize].initial()
                                else {
                                    unreachable!()
                                };
                                let [hi, lo] = v.to_be_bytes();
                                vec![b[8], hi, lo]
                            }
                            (0, 7, 0) => vec![1, 10, 1, 0],
                            (0, 0x33 | 0x55, 0) => vec![0],
                            (0, 0x37 | 0x57, 0) if b[5] == 1 => vec![1],
                            (0, 8, 0) => vec![0, 1, 1, 0],
                            (2, 6, 0) => vec![b[8], 0],
                            (2, 0x28, 0) => vec![0],
                            (11, 16 | 17, 0) => vec![1, 0],
                            (11, 20, 0) => vec![1, 0, 0],
                            (11, 0, 0) => vec![1, 4],
                            (11, 3, 0) if b[8] == 1 => vec![1, 4, 0],
                            (11, 5, 0) if b[8] == 1 => vec![1, 4, 3, 0, 0, 0, 0, 0, 0, 0],
                            (11, 3, 0) => vec![0, 4, 1],
                            (11, 11, 0) => vec![0, 4, 1, 1],
                            (11, 5, 0) => vec![0, 4, 1, 12, 11, 0, 0, 0, 0, 0],
                            (4, 5, 0) => vec![0, 3, 32, 3, 32, 0, 0],
                            (4, 6, 0) => {
                                vec![1, 1, 2, 0, 3, 32, 3, 32, 0, 0, 1, 6, 64, 6, 64, 0, 0]
                            }
                            (0, 5, 0) => vec![1],
                            (0, 0x0e, 0) => vec![b[8], 1],
                            (5, 4, 0) => vec![1],
                            (5, 8, 0) if b[8] > 1 => {
                                let mut header = b[8..8 + b[5] as usize].to_vec();
                                if b[9..11] == [0, 0] {
                                    if let Some(id) = self.profile_id {
                                        header[5..21].copy_from_slice(&id);
                                    } else {
                                        header[5] = 1;
                                    }
                                    header[21..25].copy_from_slice(b"Work");
                                }
                                header
                            }
                            (0, 0x40, 0) => vec![b[8], 8],
                            (2, 0x14 | 0x16 | 0x17, 0) => vec![1, 0],
                            (2, 0x22 | 0x23, 0) => vec![b[8], 2],
                            (2, 0x30, 0) => vec![b[8], 0],
                            (21, 11, 0) => vec![b[8], 7],
                            (22, 9, 0) if b[5] == 0 => vec![67],
                            (22, 9, _) if b[5] == 3 => vec![0, b[9], b[10], 0, 80],
                            (22, 37, 0) => vec![1, 4],
                            (22, 36, 0) => vec![1],
                            (22, 35, 0) => vec![110],
                            (22, 12, 0) => vec![100],
                            (2, 2, 0) => vec![0, 20, 0, 40],
                            (3, 0, 4 | 8 | 12..=14 | 38) => vec![b[8], b[9], 0],
                            (8, 8, 0) => vec![1, 0],
                            (8, 2, 0) => vec![0, 1],
                            (8, 4, 0) => vec![0; usize::from(b[5])],
                            (8, 12, 0) => vec![0; 11],
                            (8, 7, 0) => vec![b[8], 4],
                            (8, 16..=18, 0) if b[5] == 2 => vec![b[8], 0],
                            (8, 10, _) => vec![b[8], 4],
                            (7, 0, 0) => vec![0, 255],
                            (7, 15, 0) => vec![0],
                            (7, 18, 0) => vec![80],
                            (3, 2, 4) => vec![b[8], 4, 0],
                            (3, 33, 38) => vec![0, 38, 0, 0],
                            (7, 1, 0) => vec![38],
                            (7, 3, 0) => vec![1, 44],
                            (7, 8, 0) => vec![0, 1],
                            (7, 11, 0) => vec![0, 1, 1, 44, 20],
                            (7, 4, 0) => vec![0, 1],
                            (7, 0x10, 0) => vec![1],
                            (7, 0x13, 0) if b[5] == 3 && (1..=5).contains(&b[8]) => {
                                vec![b[8], 1, 1]
                            }
                            (7, 0x14, 0) => vec![0],
                            (15, 4, 22 | 23) if b[8] == 1 => vec![1, b[9], 0],
                            (7, 0x15, 0) => vec![1, 2, 3],
                            (7, 0x16, 0) => vec![4],
                            (14, 4, 0) => vec![1, 127],
                            (0, 0x35, 0) if b[8] == 3 => {
                                let n = b[9];
                                [3, n]
                                    .into_iter()
                                    .chain((0..n).flat_map(|_| [0, 12]))
                                    .collect()
                            }
                            (15, 8, 0) => std::iter::once(b[8])
                                .chain((0..b[8]).flat_map(|i| [26 + i, 12]))
                                .collect(),
                            (15, 0, 0) => [3, 4, 5, 10, 26, 28, 29]
                                .into_iter()
                                .flat_map(|id| [id, 1, 1, 1, 1])
                                .collect(),
                            (15, 1, _) => vec![b[8], 0, 1, 3, 8],
                            (15, 2, 4) => vec![0, 4, 8, 0, 0, 0],
                            (15, 2, _) => vec![b[8], b[9], 1, 0, 0, 1, 0, 255, 0],
                            (15, 0x10, 0) if b[5] == 1 => vec![0],
                            (3, 3, _) | (15, 4, _) => vec![b[8], b[9], 127],
                            (2, 0x2b, 0) if b[5] == 1 => vec![0],
                            _ => panic!("Unknown simulated read {key:?}"),
                        });
                b[5] = v.len() as u8;
                b[8..8 + v.len()].copy_from_slice(&v);
            }
            b[88] = b[2..88].iter().fold(0, |a, x| a ^ x);
            Ok(b)
        }
    }
    #[test]
    fn keyboard_brightness_rechecks_only_the_same_slot_after_one_acknowledged_write() {
        struct Backlight {
            sim: Simulated,
            reads: usize,
            case: &'static str,
        }
        impl crate::link::Transport for Backlight {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                if !self.sim.writes.borrow().is_empty() && b[7] == 0x84 {
                    self.reads += 1;
                    match (self.case, self.reads, b[6]) {
                        ("timeout", 1, 5) | ("timeout", 3, 15) | ("offline", _, _) => {
                            bail!("USB timeout")
                        }
                        ("stale", 2 | 5 | 8, 15) => {
                            self.sim.values.insert(key(b), vec![1, 5, 127]);
                        }
                        ("stale", 11, 15) => {
                            self.sim.values.insert(key(b), vec![1, 5, 0]);
                        }
                        ("switch", 3, 5) => {
                            self.sim.values.insert(key(b), vec![2]);
                        }
                        ("external", 2, 15) => {
                            self.sim.values.insert(key(b), vec![1, 5, 64]);
                        }
                        ("switch" | "external", 4.., _) => panic!("must stop after a conflict"),
                        _ => (),
                    }
                }
                self.sim.send(b)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.sim.recv()
            }
        }
        let pid = 0x0228;
        let control = Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 5,
        };
        let previous = Value::Brightness(127);
        for case in ["timeout", "stale", "switch", "external", "offline"] {
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![1]);
            let writes = sim.writes.clone();
            let io = Box::new(Backlight {
                sim,
                case,
                reads: 0,
            });
            let mut session =
                Session::from_controls(Link { pid, io }, vec![(control, previous)], Some(1));
            let mut evidence = None;
            let result = session.apply_observed(
                Change {
                    pid,
                    control,
                    previous,
                    next: Value::Brightness(0),
                },
                &mut evidence,
            );
            assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, 1, 5, 0]], "{case}");
            assert_eq!(
                result.is_ok(),
                matches!(case, "timeout" | "stale"),
                "{case}: {result:?}"
            );
            assert_eq!(
                evidence,
                match case {
                    "external" => Some(WriteEvidence::Different(Value::Brightness(64))),
                    "offline" | "switch" => Some(WriteEvidence::Sent),
                    _ => None,
                }
            );
        }
    }

    #[test]
    fn fixed_brightness_rolls_back_only_zones_this_gesture_attempted() -> Result<()> {
        struct Zones {
            sim: Simulated,
            external: bool,
            reject: bool,
            second: u8,
        }
        impl crate::link::Transport for Zones {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                if b[9] == self.second && self.sim.writes.borrow().len() == 1 {
                    if self.external && matches!((b[6], b[7]), (3, 0x83) | (15, 0x84)) {
                        // A different app has just selected the same level.
                        // The GET fails our precondition before any second SET.
                        self.sim.values.insert(key(b), vec![b[8], b[9], 65]);
                    }
                    self.sim.ignore_write = self.reject;
                } else {
                    self.sim.ignore_write = false;
                }
                self.sim.send(b)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.sim.recv()
            }
        }
        for &pid in PRODUCTS.keys() {
            let controls = quick_lighting::fixed_brightness_controls(pid);
            if controls.is_empty() || strips::spec(pid).is_some() {
                continue;
            }
            let zone = |c| match c {
                Control::Brightness { zone, .. } => zone,
                _ => unreachable!(),
            };
            let allowed: Vec<_> = controls
                .iter()
                .map(|&c| (c, Value::Brightness(127)))
                .collect();
            let slot = onboard::spec(pid).is_some_and(|s| s.slots > 1).then_some(1);
            for (external, reject) in [(false, false), (true, false), (false, true)] {
                let mut sim = Simulated::default();
                sim.values.insert((5, 4, 0, 0), vec![1]);
                let writes = sim.writes.clone();
                let io = Box::new(Zones {
                    sim,
                    external,
                    reject,
                    second: zone(controls[1]),
                });
                let mut session = Session::from_controls(Link { pid, io }, allowed.clone(), slot);
                let plan = quick_lighting::Plan::fixed_brightness(pid, &allowed, 65)?;
                let result = session.apply_quick_lighting(plan);
                assert_eq!(
                    result.is_ok(),
                    !external && !reject,
                    "{pid:04x}: {result:?}"
                );
                let sent = writes
                    .borrow()
                    .iter()
                    .map(|request| (request[4], request[5]))
                    .collect::<Vec<_>>();
                let first = zone(controls[0]);
                let expected = if external {
                    vec![(first, 65), (first, 127)]
                } else if reject {
                    vec![(first, 65), (zone(controls[1]), 65), (first, 127)]
                } else {
                    controls.iter().map(|&c| (zone(c), 65)).collect()
                };
                assert_eq!(
                    sent, expected,
                    "{pid:04x}, external={external}, rejected={reject}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn keyboard_brightness_targets_the_reviewed_backlight_instead_of_live_zero() -> Result<()> {
        // 0228 can ACK 0F/04 on selector zero and continue to report 100%.
        // The physical backlight and the live effect have separate routes.
        for (pid, tx, chroma) in [
            (0x0228, 0x1f, 0x1f),
            (0x024e, 0x3f, 0x1f),
            (0x0271, 0x9f, 0x9f),
        ] {
            let fixed = Control::Brightness {
                tx,
                extended: true,
                zone: 5,
            };
            let live = Control::Zone {
                tx: chroma,
                zone: 5,
            };
            let active = |slot| {
                onboard::spec(pid)
                    .is_some_and(|s| s.slots > 1)
                    .then_some(slot)
            };
            let allowed = [
                (fixed, Value::Brightness(127)),
                (live, Value::Brightness(255)),
            ];
            let build = |v| quick_lighting::Plan::build(pid, &allowed, Some(v), None);
            for (slot, level) in [(1, 56), (2, 0), (1, 255)] {
                let mut sim = Simulated::default();
                sim.values.insert((5, 4, 0, 0), vec![slot]);
                sim.values.insert((15, 0, 0, 0), vec![5, 0, 3, 6, 22]);
                sim.values.insert((15, 4, 0, 5), vec![0, 5, 255]);
                let writes = sim.writes.clone();
                let plan = build(level)?;
                assert!(plan.confirmation().contains("keyboard’s active profile"));
                assert!(
                    !plan
                        .confirmation()
                        .contains("Onboard profile settings stay unchanged")
                );
                let link = Link {
                    pid,
                    io: Box::new(sim),
                };
                let mut session = Session::from_controls(link, allowed.to_vec(), active(slot));
                session.apply_quick_lighting(plan)?;
                assert_eq!(
                    *writes.borrow(),
                    [vec![tx, 15, 4, active(slot).unwrap_or(1), 5, level]]
                );
            }
            assert!(quick_lighting::Plan::build(pid, &allowed[1..], Some(56), None).is_err());
            assert!(
                quick_lighting::Plan::build(
                    pid,
                    &[allowed[0], allowed[0], allowed[1]],
                    Some(56),
                    None
                )
                .is_err()
            );
            for changed in ["slot", "zones", "level"] {
                let mut sim = Simulated::default();
                sim.values
                    .insert((5, 4, 0, 0), vec![if changed == "slot" { 2 } else { 1 }]);
                let mut zones = vec![5, 0, 3, 6, 22];
                if changed == "zones" {
                    zones.extend([4, 0, 3, 1, 1]);
                }
                if changed == "level" {
                    sim.values.insert((15, 4, 1, 5), vec![1, 5, 67]);
                }
                sim.values.insert((15, 0, 0, 0), zones);
                let writes = sim.writes.clone();
                let link = Link {
                    pid,
                    io: Box::new(sim),
                };
                let mut session = Session::from_controls(link, allowed.to_vec(), active(1));
                assert!(
                    session.apply_quick_lighting(build(56)?).is_err(),
                    "{pid:04X}: {changed}"
                );
                assert!(writes.borrow().is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn system_battery_follow_projects_only_the_reviewed_control_and_restores_volatile_idle()
    -> Result<()> {
        use crate::activity::Activity;
        use system::{banks::*, follow::*};
        let pid = 0x2c7;
        let c = Control::BladeBrightness;
        let io = Simulated::default();
        let recorded = io.writes.clone();
        let mut editor = Session::default();
        let mut l = Link {
            pid,
            io: Box::new(io),
        };
        let old = c.read(&mut l)?;
        editor.0 = Some((l, vec![(c, old)]));
        let mut b = Banks {
            linked: false,
            ..Default::default()
        };
        b.plugged.lights.keyboard = Some(Brightness {
            level: 100,
            enabled: true,
        });
        b.battery.lights.keyboard = Some(Brightness {
            level: 10,
            enabled: true,
        });
        b.battery.lights.lid = Some(system::Logo::Breathing);
        b.shared.off.low = Some(20);
        let power = |source| Supply {
            source: Some(source),
            percent: Some(50),
        };
        let battery = power(Source::Battery);
        let ac = power(Source::Plugged);
        let a = Activity::default();
        let mut r = Request {
            pid,
            profile: "Travel".into(),
            banks: b,
            action: Action::Edit(c, Source::Battery),
            expected: vec![(c, old)],
        };
        let mut rule = Rule::change(None, &mut editor, r.clone(), ac, a)?.unwrap();
        assert!(
            recorded.borrow().is_empty(),
            "editing the inactive bank only arms it"
        );
        assert_eq!(
            rule.tick(&mut editor, battery, a)?,
            [(c, Value::Brightness(26))]
        );
        assert!(rule.tick(&mut editor, battery, a)?.is_empty());
        assert_eq!(
            rule.tick(&mut editor, ac, a)?,
            [(c, Value::Brightness(255))]
        );
        assert_eq!(
            recorded.borrow().as_slice(),
            [vec![31, 3, 3, 1, 5, 26], vec![31, 3, 3, 1, 5, 255]]
        );
        r.action = Action::Off;
        let mut rule = Rule::change(Some(rule), &mut editor, r, ac, a)?.unwrap();
        let low = Supply {
            percent: Some(15),
            ..battery
        };
        rule.tick(&mut editor, low, a)?;
        rule.tick(&mut editor, low, a)?;
        rule.restore(&mut editor)?;
        assert_eq!(
            recorded.borrow()[2..],
            [
                vec![31, 3, 3, 1, 5, 26],
                vec![31, 3, 3, 0, 5, 0],
                vec![31, 3, 3, 0, 5, 127]
            ]
        );
        // Simulate an out-of-band edit between source changes.
        system::set_level(&mut editor.0.as_mut().unwrap().0, 1, 22)?;
        assert!(rule.tick(&mut editor, ac, a).is_err());
        assert_eq!(recorded.borrow().len(), 6);
        Ok(())
    }

    #[test]
    fn auto_pair_is_a_verified_receiver_switch_only() -> Result<()> {
        let pid = 0xcf;
        let c = Control::System(system::Field::AutoPair);
        assert_eq!(
            PRODUCTS
                .values()
                .filter(|p| p.controls.contains(&c))
                .map(|p| p.pid)
                .collect::<Vec<_>>(),
            [pid]
        );
        assert!(c.live_only());
        assert_eq!(c.tab_for(pid), "Customize");
        assert_eq!(saved::starting_value(pid, c), None);
        let (off, on) = (Value::Toggle(false), Value::Toggle(true));
        assert!(!saved::accepts(pid, c.label(), on));
        let io = Simulated::default();
        let log = io.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(io),
        };
        assert_eq!(c.read(&mut l)?, off);
        assert!(log.borrow().is_empty());
        c.change(&mut l, off, on)?;
        c.change(&mut l, on, off)?;
        assert_eq!(*log.borrow(), [vec![31, 0, 0x55, 1], vec![31, 0, 0x55, 0]]);
        l.pid = 0x9f;
        assert!(c.read(&mut l).is_err());
        assert!(c.change(&mut l, off, on).is_err());
        assert_eq!(log.borrow().len(), 2);
        l.pid = pid;
        let mut io = Simulated {
            ignore_write: true,
            ..Default::default()
        };
        io.values.insert((0, 0x55, 0, 0), vec![2]);
        l.io = Box::new(io);
        assert!(c.read(&mut l).is_err());
        l.io = Box::new(Simulated {
            ignore_write: true,
            ..Default::default()
        });
        assert!(c.change(&mut l, off, on).is_err());
        Ok(())
    }
    #[test]
    fn incomplete_charge_read_preserves_the_limit_but_never_enables_writes() -> Result<()> {
        let c = Control::System(system::Field::Charge);
        let mut partial = 0;
        for p in PRODUCTS.values().filter(|p| p.controls.contains(&c)) {
            let mut transport = Simulated::default();
            let writes = transport.writes.clone();
            transport.values.insert((7, 18, 0, 0), vec![0xc1]);
            transport.values.insert((7, 15, 0, 0), vec![]);
            let mut l = Link {
                pid: p.pid,
                io: Box::new(transport),
            };
            let old = c.read(&mut l)?;
            let Value::Optimizer(mut charge) = old else {
                unreachable!()
            };
            assert_eq!(charge.display(), "65%");
            assert_eq!(charge.full, None);
            let unavailable = charge.missing_override(p.pid);
            charge.limit = 70;
            let edit = c.change(&mut l, old, Value::Optimizer(charge));
            if unavailable {
                partial += 1;
                assert!(edit.is_err());
                charge.full = Some(false);
                assert!(c.change(&mut l, old, Value::Optimizer(charge)).is_err());
                assert!(writes.borrow().is_empty());
            } else {
                edit?;
                assert_eq!(*writes.borrow(), [vec![31, 7, 18, 0xc6]]);
            }
        }
        assert_eq!(partial, 8);
        for invalid in [vec![], vec![0x80], vec![0xff], vec![52], vec![80, 0]] {
            let mut sim = Simulated::default();
            sim.values.insert((7, 18, 0, 0), invalid);
            let mut l = Link {
                pid: 0x02b7,
                io: Box::new(sim),
            };
            assert!(c.read(&mut l).is_err());
        }
        Ok(())
    }

    #[test]
    fn charge_advisory_needs_an_exact_controller_and_a_recognized_sku_byte() -> Result<()> {
        let c = Control::System(system::Field::Charge);
        let mut warnings = 0;
        for p in PRODUCTS.values().filter(|p| p.controls.contains(&c)) {
            for sku in (0..=u8::MAX)
                .map(|byte| vec![byte])
                .chain([vec![], vec![4, 0]])
            {
                let expected = matches!(p.pid, 671 | 672 | 694..=696 | 709..=711 | 736 | 737)
                    && matches!(sku.as_slice(), [4..=7]);
                let mut sim = Simulated::default();
                let writes = sim.writes.clone();
                sim.values.insert((13, 15, 0, 0), sku);
                sim.values.insert((7, 18, 0, 0), vec![0xc1]);
                sim.values.insert((7, 15, 0, 0), vec![4]);
                let mut l = Link {
                    pid: p.pid,
                    io: Box::new(sim),
                };
                let old = c.read(&mut l)?;
                let Value::Optimizer(mut rule) = old else {
                    unreachable!()
                };
                assert_eq!(rule.battery_warning, expected);
                assert_eq!(rule.limit, 65);
                assert_eq!(rule.full, system::one_full_charge(p.pid).then_some(true));
                assert!(!serde_json::to_string(&rule)?.contains("warning"));
                warnings += usize::from(rule.battery_warning);
                rule.battery_warning = !expected;
                assert!(c.change(&mut l, old, Value::Optimizer(rule)).is_err());
                assert!(writes.borrow().is_empty());
                if expected {
                    rule.battery_warning = true;
                    rule.limit = 70;
                    c.change(&mut l, old, Value::Optimizer(rule))?;
                    assert_eq!(*writes.borrow(), [vec![31, 7, 18, 0xc6]]);
                }
            }
        }
        assert_eq!(warnings, 40);
        Ok(())
    }

    #[test]
    fn system_charge_is_global_and_never_replaces_other_power_bits() -> Result<()> {
        use system::Field;
        let c = Control::System(Field::Charge);
        let mut count = 0;
        let mut overrides = 0;
        for p in PRODUCTS.values().filter(|p| p.controls.contains(&c)) {
            count += 1;
            assert!(c.live_only());
            assert_eq!(saved::starting_value(p.pid, c), None);
            let mut transport = Simulated::default();
            let written = transport.writes.clone();
            transport.values.insert((7, 15, 0, 0), vec![0b1011_1011]);
            let mut l = Link {
                pid: p.pid,
                io: Box::new(transport),
            };
            let old = c.read(&mut l)?;
            let Value::Optimizer(mut charge) = old else {
                unreachable!()
            };
            assert!(!charge.enabled);
            charge.enabled = true;
            charge.limit = 52;
            assert!(
                c.change(&mut l, old, Value::Optimizer(charge)).is_err()
                    && written.borrow().is_empty()
            );
            charge.limit = 65;
            let active = Value::Optimizer(charge);
            assert!(!saved::accepts(p.pid, c.label(), active));
            c.change(&mut l, old, active)?;
            assert_eq!(*written.borrow(), [vec![31, 7, 18, 0xc1]]);
            if charge.full == Some(false) {
                overrides += 1;
                charge.full = Some(true);
                let once = Value::Optimizer(charge);
                c.change(&mut l, active, once)?;
                assert_eq!(written.borrow().last(), Some(&vec![31, 7, 15, 0xbf]));
                charge.full = Some(false);
                charge.enabled = false;
                c.change(&mut l, once, Value::Optimizer(charge))?;
                assert_eq!(
                    &written.borrow()[2..],
                    [vec![31, 7, 18, 65], vec![31, 7, 15, 0xbb]]
                );
            }
        }
        assert_eq!((count, overrides), (16, 8));
        Ok(())
    }
    #[test]
    fn blade_keyboard_effect_checks_its_own_live_mask_and_never_writes_the_lid() -> Result<()> {
        let pid = system::static_frame::PID;
        let tx = 0x1f;
        let previous = Value::Effect(3, [0; 3]);
        let allowed = [
            (Control::Zone { tx, zone: 4 }, Value::Brightness(127)),
            (Control::Zone { tx, zone: 5 }, Value::Brightness(127)),
            (
                Control::Effect {
                    tx,
                    zone: 5,
                    mask: 0x10d,
                },
                previous,
            ),
        ];
        let control = quick_lighting::Zone::separate_keyboard_effect(pid, &allowed).unwrap();
        for case in ["ok", "stale", "mask", "region", "no echo"] {
            let mut sim = Simulated::default();
            let mut regions = vec![4, 25, 5, 1, 1];
            if case != "region" {
                regions.extend([5, 25, 3, 6, 16]);
            }
            sim.values.insert((15, 0, 0, 0), regions);
            let ids = if case == "mask" {
                vec![5, 0, 3, 8]
            } else {
                vec![5, 0, 2, 3, 8]
            };
            sim.values.insert((15, 1, 0, 0), ids);
            sim.values.insert((15, 2, 0, 4), vec![0, 4]);
            let mode = if case == "stale" { 0 } else { 3 };
            sim.values.insert((15, 2, 0, 5), vec![0, 5, mode, 0, 0, 0]);
            sim.ignore_write = case == "no echo";
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let lid = Control::Effect {
                tx,
                zone: 4,
                mask: 0x10d,
            };
            assert!(lid.read(&mut link).is_err());
            let mut session = Session::from_controls(link, allowed.to_vec(), None);
            let result = session.apply(Change {
                pid,
                control,
                previous,
                next: Value::Effect(2, [3, 9, 4]),
            });
            assert_eq!(result.is_ok(), case == "ok", "{case}: {result:?}");
            if matches!(case, "ok" | "no echo") {
                assert_eq!(
                    *writes.borrow(),
                    [vec![tx, 15, 2, 0, 5, 2, 1, 0, 1, 3, 9, 4]]
                );
            } else {
                assert!(writes.borrow().is_empty(), "{case}");
            }
        }
        Ok(())
    }

    #[test]
    fn an_off_lid_can_be_read_without_a_style_but_cannot_be_changed_blindly() -> Result<()> {
        use system::{Field, Logo};
        let control = Control::System(Field::Lid);
        for product in PRODUCTS.values().filter(|p| p.controls.contains(&control)) {
            let profile = u8::from(matches!(product.pid, 0x2e0 | 0x2e1));
            for bad in [
                vec![profile, 4],
                vec![profile ^ 1, 4, 0],
                vec![profile, 5, 0],
                vec![profile, 4, 3],
            ] {
                for state in [0, 1] {
                    let mut sim = Simulated::default();
                    sim.values
                        .insert((3, 0, profile, 4), vec![profile, 4, state]);
                    sim.values.insert((3, 2, profile, 4), bad.clone());
                    let writes = sim.writes.clone();
                    let mut link = Link {
                        pid: product.pid,
                        io: Box::new(sim),
                    };
                    if state == 0 {
                        let old = control.read(&mut link)?;
                        assert_eq!(old, Value::Logo(Logo::Off));
                        assert!(
                            control
                                .change(&mut link, old, Value::Logo(Logo::Breathing))
                                .is_err()
                        );
                    } else {
                        assert!(control.read(&mut link).is_err());
                    }
                    assert!(writes.borrow().is_empty());
                }
                let mut sim = Simulated::default();
                sim.values.insert((3, 0, profile, 4), bad);
                let mut link = Link {
                    pid: product.pid,
                    io: Box::new(sim),
                };
                assert!(control.read(&mut link).is_err());
            }
        }
        Ok(())
    }
    #[test]
    fn grouped_blade_lighting_checks_an_off_lid_before_writing_the_keyboard() {
        use system::{Field, Logo, banks::*, follow::*};
        let pid = system::static_frame::PID;
        let keyboard = Control::BladeBrightness;
        let lid = Control::System(Field::Lid);
        for (style, target) in [
            (vec![0, 4], Logo::Breathing),
            (vec![0, 4], Logo::Off),
            (vec![0, 4, 0], Logo::Breathing),
        ] {
            let mut io = Simulated::default();
            let writes = io.writes.clone();
            let blocked = target != Logo::Off && style.len() < 3;
            io.values.insert((3, 2, 0, 4), style);
            let link = Link {
                pid,
                io: Box::new(io),
            };
            let expected = vec![
                (keyboard, Value::Brightness(127)),
                (lid, Value::Logo(Logo::Off)),
            ];
            let mut session = Session::from_controls(link, expected.clone(), None);
            let mut banks = Banks::default();
            banks.shared.lights.keyboard = Some(Brightness {
                enabled: true,
                level: 100,
            });
            banks.shared.lights.lid = Some(target);
            let request = Request {
                pid,
                profile: "Lighting".into(),
                banks,
                action: Action::Follow,
                expected,
            };
            let result = Rule::change(
                None,
                &mut session,
                request,
                Supply::default(),
                Default::default(),
            );
            assert_eq!(result.is_err(), blocked);
            let mut packets = Vec::new();
            if !blocked {
                packets.push(vec![31, 3, 3, 1, 5, 255]);
                if target != Logo::Off {
                    packets.extend([vec![31, 3, 2, 0, 4, 2], vec![31, 3, 0, 0, 4, 1]]);
                }
            }
            assert_eq!(*writes.borrow(), packets);
        }
    }

    #[test]
    fn system_lighting_validates_location_and_preserves_old_profiles() -> Result<()> {
        use system::{Field, Logo};
        let c = Control::System(Field::Lid);
        let owners = PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&c))
            .collect::<Vec<_>>();
        assert_eq!(owners.len(), 28);
        for p in owners {
            assert!(saved::accepts(p.pid, "Lid logo", Value::Toggle(false)));
            assert!(saved::accepts(
                p.pid,
                c.label(),
                Value::Logo(Logo::Breathing)
            ));
            assert!(
                p.family == "Laptop"
                    && !p
                        .controls
                        .iter()
                        .any(|c| matches!(c, Control::BladeLogo { .. }))
            );
            let sim = Simulated::default();
            let writes = sim.writes.clone();
            let mut l = Link {
                pid: p.pid,
                io: Box::new(sim),
            };
            let p = u8::from(matches!(p.pid, 0x2e0 | 0x2e1));
            c.change(&mut l, Value::Logo(Logo::Off), Value::Logo(Logo::Breathing))?;
            assert_eq!(
                *writes.borrow(),
                [vec![31, 3, 2, p, 4, 2], vec![31, 3, 0, p, 4, 1]]
            );
            assert!(
                c.change(&mut l, Value::Logo(Logo::Off), Value::Logo(Logo::Static))
                    .is_err()
            );
            assert_eq!(writes.borrow().len(), 2);
        }
        let mut l = fake(0x2c7);
        for (c, next) in [
            (Control::System(Field::Vapor), Value::Toggle(true)),
            (
                Control::System(Field::Sleep),
                Value::VaporSleep {
                    mode: 2,
                    minutes: 30,
                },
            ),
        ] {
            let old = c.read(&mut l)?;
            c.change(&mut l, old, next)?;
            assert_eq!(c.read(&mut l)?, next);
        }
        Ok(())
    }
    #[test]
    fn oled_settings_follow_physical_route_and_confirm_changes() -> Result<()> {
        use oled::Setting::*;
        for pid in [0x2b3, 0x2b4, 0x568] {
            let mut sim = Simulated::default();
            sim.values.insert((23, Saver.op(), 0, 0), vec![0, 1]);
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let rx = pid == 0x568;
            assert_eq!(oled::controls(pid).count(), if rx { 5 } else { 6 });
            for (s, v) in [
                (Active, 3),
                (Brightness, 30),
                (Dim, 0),
                (Home, 4),
                (Saver, 3),
                (Warning, 0),
            ] {
                let c = Control::Oled(s);
                if rx && s == Warning {
                    assert!(c.read(&mut l).is_err());
                    continue;
                }
                let before_read = writes.borrow().len();
                let old = c.read(&mut l)?;
                assert_eq!(writes.borrow().len(), before_read);
                if s == Saver {
                    assert_eq!(old, Value::Oled(Saver, 0));
                }
                let next = Value::Oled(s, v);
                assert!(saved::compatible(pid, next, old, c));
                assert!(c.change(&mut l, old, Value::Oled(s, 144)).is_err());
                c.change(&mut l, old, next)?;
                assert_eq!(c.read(&mut l)?, next);
                assert!(c.change(&mut l, old, next).is_err());
                assert_eq!(writes.borrow().len(), before_read + 1);
                let bytes = writes.borrow()[before_read].clone();
                assert_eq!(&bytes[..3], &[31, 23, s.op()]);
                match s {
                    Active if !rx => assert_eq!(&bytes[3..], &[3, 3]),
                    Saver => assert_eq!(&bytes[3..], &[1, 2]),
                    _ => assert_eq!(&bytes[3..], &[v]),
                }
            }
        }
        for pid in [0x2b5, 0x567, 0x56c] {
            assert_eq!(oled::controls(pid).count(), 0);
        }
        assert!(Active.decode(0x2b4, &[2, 1]).is_err());
        assert!(Active.decode(0x2b4, &[1]).is_err());
        assert!(Brightness.decode(0x2b4, &[20]).is_ok());
        assert!(Brightness.decode(0x568, &[20]).is_err());
        Ok(())
    }

    #[test]
    fn reviewed_settings_use_only_the_selected_slot_and_skip_global_keys() {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values
            .insert((4, 6, 0, 0), vec![2, 1, 1, 1, 3, 32, 3, 32, 0, 0]);
        sim.values.insert((15, 2, 2, 4), vec![2, 4, 8, 0, 0, 0]);
        let mut link = Link {
            pid: 0xa7,
            io: Box::new(sim),
        };
        let settings = BTreeMap::from([
            (
                "DPI stages".into(),
                Value::Stages {
                    active: 1,
                    count: 1,
                    dpi: [[1600, 1600], [0; 2], [0; 2], [0; 2], [0; 2]],
                },
            ),
            ("Polling".into(), Value::Polling(500)),
            ("Logo brightness".into(), Value::Brightness(26)),
            ("zone-4".into(), Value::Brightness(26)),
            ("effect-4".into(), Value::Effect(1, [0, 255, 0])),
            ("Sleep after inactivity".into(), Value::Sleep(300)),
        ]);
        let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
        assert_eq!(plan.len(), 4);
        assert_eq!(plan.skipped, ["Sleep after inactivity"]);
        assert!(writes.borrow().is_empty());
        onboard_settings::store(&mut link, &plan, |_| Ok(())).unwrap();
        assert_eq!(writes.borrow().len(), 4);
        assert!(writes.borrow().iter().all(|packet| packet[3] == 2));
        let now = onboard_settings::review(&mut link, 2, &settings).unwrap();
        assert!(plan.same_scope(&now));
        assert_ne!(plan, now);
        onboard_settings::store(&mut link, &now, |_| Ok(())).unwrap();
        assert!(onboard_settings::store(&mut link, &plan, |_| Ok(())).is_err());
        assert_eq!(writes.borrow().len(), 4);
    }

    #[test]
    fn stored_high_speed_polling_never_writes_the_live_selector() {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((0, 0x40, 2, 0), vec![2, 8]);
        let mut link = Link {
            pid: 0x91,
            io: Box::new(sim),
        };
        let settings = BTreeMap::from([("Polling".into(), Value::Polling(4000))]);
        let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
        assert!(writes.borrow().is_empty());
        onboard_settings::store(&mut link, &plan, |_| Ok(())).unwrap();
        assert_eq!(*writes.borrow(), [vec![0xff, 0, 0x40, 2, 2]]);
    }

    #[test]
    fn trinity_brightness_reads_each_real_region_and_confirms_the_selected_slot() -> Result<()> {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert(
            (15, 0, 0, 0),
            vec![4, 1, 1, 1, 1, 1, 1, 1, 1, 1, 17, 1, 1, 1, 1, 0],
        );
        // Region zero cannot answer GET, and the other slots have a different level.
        sim.values.insert((15, 4, 2, 0), vec![]);
        for zone in [1, 4, 17] {
            sim.values.insert((15, 4, 2, zone), vec![2, zone, 60]);
        }
        let mut link = Link {
            pid: 0x67,
            io: Box::new(sim),
        };
        let master = Control::Brightness {
            tx: 0x3f,
            extended: true,
            zone: 0,
        };
        assert!(PRODUCTS[&link.pid].controls.contains(&master));
        assert_eq!(master.read_at(&mut link, 2)?, Value::Brightness(60));
        let mut settings = BTreeMap::from([("Brightness".into(), Value::Brightness(20))]);
        let plan = onboard_settings::review(&mut link, 2, &settings)?;
        settings.insert("zone-4".into(), Value::Brightness(90));
        assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
        assert!(writes.borrow().is_empty());
        onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
        assert_eq!(*writes.borrow(), [vec![0x3f, 15, 4, 2, 0, 20]]);
        assert_eq!(master.read_at(&mut link, 2)?, Value::Brightness(20));
        assert_eq!(master.read_at(&mut link, 1)?, Value::Brightness(127));
        Ok(())
    }

    #[test]
    fn trinity_brightness_rejects_missing_extra_duplicate_or_mixed_regions() {
        for zones in [&[1, 4][..], &[1, 4, 17, 3], &[1, 4, 4], &[1, 4, 17]] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert(
                (15, 0, 0, 0),
                zones.iter().flat_map(|&id| [id, 1, 1, 1, 1]).collect(),
            );
            if zones == [1, 4, 17] {
                sim.values.insert((15, 4, 2, 17), vec![2, 17, 60]);
            }
            let mut link = Link {
                pid: 0x67,
                io: Box::new(sim),
            };
            let settings = BTreeMap::from([("Brightness".into(), Value::Brightness(20))]);
            assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
            assert!(writes.borrow().is_empty());
        }
    }

    #[test]
    fn trinity_effect_reads_keep_unknown_palettes_out_of_live_edits() {
        let pid = 0x67;
        let tx = 0x1f;
        for standard in [true, false] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            let zones = [1, 4, 17];
            sim.values.insert(
                (15, 0, 0, 0),
                zones.into_iter().flat_map(|id| [id, 1, 1, 1, 1]).collect(),
            );
            for zone in zones {
                // Synthetic counterexample for #17. The dock's startup
                // variant has never been confirmed on the Trinity.
                let report = if standard {
                    vec![0, zone, 3, 0, 0, 0]
                } else {
                    vec![0, zone, 3, 0, 4, 1, 255, 0, 0]
                };
                sim.values.insert((15, 2, 0, zone), report);
                sim.values.insert((15, 4, 0, zone), vec![0, zone, 255]);
            }
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let rows = read_controls(&PRODUCTS[&pid], &mut link);
            for zone in zones {
                assert!(rows.contains(&(Control::Zone { tx, zone }, Ok(Value::Brightness(255)))));
                let (_, effect) = rows.iter().find(|(c, _)| {
                    matches!(*c, Control::Effect { tx: t, zone: z, .. } if t == tx && z == zone)
                }).unwrap();
                if standard {
                    assert_eq!(effect, &Ok(Value::Effect(3, [0; 3])));
                } else {
                    assert_eq!(
                        effect.as_ref().unwrap_err(),
                        &format!(
                            "Spectrum reported with an unsupported palette (0F/82 slot 0, zone {zone}, ID 3, flags 00, rate 4, colors 1, 9 bytes)"
                        )
                    );
                }
            }
            let allowed: Vec<_> = rows
                .into_iter()
                .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
                .collect();
            let next = Value::Effect(1, [1, 2, 3]);
            assert_eq!(
                quick_lighting::Plan::build(pid, &allowed, None, Some(next)).is_ok(),
                standard
            );
            assert!(writes.borrow().is_empty());
        }
    }

    #[test]
    fn unverified_quick_effect_does_not_block_other_profile_settings() -> Result<()> {
        // #17: the device lists live effects but won't confirm a matching
        // stored effect. Exercise each possible header mismatch separately.
        for (report, rejected) in [
            (vec![0, 4, 3, 0, 0, 0], false),
            (vec![2, 1, 3, 0, 0, 0], true), // link rejects the wrong zone
            (vec![2, 4, 31, 0, 0, 0], false),
            (vec![2, 4, 3, 0, 4, 1, 255, 0, 0], false),
            (vec![2, 4, 1, 0, 0, 1], true),
        ] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert(
                (15, 0, 0, 0),
                [1, 4, 17]
                    .into_iter()
                    .flat_map(|id| [id, 1, 1, 1, 1])
                    .collect(),
            );
            sim.values.insert((15, 2, 2, 4), report);
            let mut link = Link {
                pid: 0x67,
                io: Box::new(sim),
            };
            let target = Value::Effect(1, [1, 2, 3]);
            let mut settings = BTreeMap::from([
                ("Brightness".into(), Value::Brightness(20)),
                ("Quick effect".into(), target),
            ]);
            let review = onboard_settings::review(&mut link, 2, &settings);
            assert!(writes.borrow().is_empty());
            if rejected {
                assert!(review.is_err());
                continue;
            }
            let plan = review?;
            assert_eq!(plan.len(), 1);
            assert!(
                matches!(&plan.skipped[..], [note] if note.contains("Quick effect · slot 2") && note.contains("0F/82"))
            );
            settings.insert("effect-4".into(), target);
            assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
            assert!(writes.borrow().is_empty());
            onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
            assert_eq!(*writes.borrow(), [vec![0x3f, 15, 4, 2, 0, 20]]);
        }
        Ok(())
    }

    #[test]
    fn unified_lighting_resolves_only_advertised_decorative_profile_zones() {
        use crate::product::{Preference, Profiles, preference_key};
        let mut profiles = Profiles::default();
        profiles.preferences.insert(
            profiles.selected.clone(),
            BTreeMap::from([
                (
                    preference_key("Lighting", "Brightness", "Brightness"),
                    Preference::Number(10),
                ),
                (
                    preference_key("Lighting", "Effects", "Quick Effect"),
                    Preference::Choice("Static".into()),
                ),
                (
                    preference_key("Lighting", "Effects", "Color"),
                    Preference::Color([1, 2, 3]),
                ),
            ]),
        );
        let edits = BTreeMap::from([
            ("Logo brightness".into(), Value::Brightness(42)),
            ("effect-5".into(), Value::Effect(3, [0; 3])),
        ]);
        let settings = onboard_settings::project(&PRODUCTS[&0xa7], &profiles, edits);
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert(
            (15, 0, 0, 0),
            vec![3, 1, 1, 1, 1, 4, 1, 1, 1, 1, 5, 1, 1, 1, 1],
        );
        for zone in [4, 5] {
            sim.values
                .insert((15, 2, 2, zone), vec![2, zone, 8, 0, 0, 0]);
        }
        let mut link = Link {
            pid: 0xa7,
            io: Box::new(sim),
        };
        let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
        assert_eq!(plan.len(), 4);
        assert!(writes.borrow().is_empty());
        onboard_settings::store(&mut link, &plan, |_| Ok(())).unwrap();
        let packets = writes.borrow();
        assert_eq!(packets.len(), 4);
        assert!(packets.contains(&vec![0x1f, 15, 4, 2, 4, 42]));
        assert!(packets.contains(&vec![0x1f, 15, 4, 2, 5, 26]));
        assert!(packets.contains(&vec![0x1f, 15, 2, 2, 4, 1, 0, 0, 1, 1, 2, 3]));
        assert!(packets.contains(&vec![0x1f, 15, 2, 2, 5, 3, 0, 0, 0]));
    }

    #[test]
    fn lancehead_te_only_repairs_stages_on_the_matching_direct_route() -> Result<()> {
        let mut bytes = vec![4, 1, 1, 1, 3, 32, 3, 32, 3, 32];
        bytes.resize(38, 0);
        for (pid, tx, slot, receiver, valid) in [
            (0x0060, 0xff, 4, None, true),
            (0x0062, 0xff, 4, None, false),
            (0x0060, 0x3f, 4, None, false),
            (0x0060, 0xff, 3, None, false),
            (0x0060, 0xff, 4, Some((crate::model::DOCK, false)), false),
        ] {
            let mut sim = Simulated {
                receiver,
                ..Default::default()
            };
            sim.values.insert((4, 6, 0, 0), bytes.clone());
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let data = stages::fetch_slot(&mut link, tx, slot);
            if slot != 4 {
                assert!(data.is_err(), "a different profile replied");
                continue;
            }
            let data = data?;
            if !valid {
                assert_eq!(data, bytes);
            }
            assert_eq!(stages::decode_slot(&data, 16_000, slot).is_ok(), valid);
        }
        Ok(())
    }

    #[test]
    fn lancehead_te_keeps_slot_zero_echoes_scoped_to_the_reviewed_effect() -> Result<()> {
        let effect = Control::Effect {
            tx: 0x1f,
            zone: 4,
            mask: 0x10b,
        };
        let red = Value::Effect(1, [255, 0, 0]);
        let blue = Value::Effect(1, [0, 0, 255]);
        let settings = BTreeMap::from([("effect-4".into(), blue)]);
        let sim = |previous, ignored| {
            let mut transport = Simulated {
                ignore_write: ignored,
                ..Default::default()
            };
            for (slot, value) in [(1, red), (4, previous)] {
                let mut echo = presets::data(0, 4, value).unwrap();
                echo.resize(12, 0);
                transport.values.insert((15, 2, slot, 4), echo);
            }
            let writes = transport.writes.clone();
            (
                Link {
                    pid: 0x0060,
                    io: after_reply(transport, |state| {
                        // The SET contains the slot. The following GET, even
                        // after a successful write, clears it and pads to 12.
                        if state.last[6..8] == [15, 2] {
                            let echo = state.values.get_mut(&(15, 2, 4, 4)).unwrap();
                            echo.resize(12, 0);
                            echo[0] = 0;
                        }
                    }),
                },
                writes,
            )
        };
        let spectrum = Value::Effect(3, [0; 3]);
        let (mut link, writes) = sim(spectrum, false);
        let plan = onboard_settings::review(&mut link, 4, &settings)?;
        assert_eq!(plan.len(), 1);
        assert!(writes.borrow().is_empty());
        // A newer value or a SET that never took effect must not pass.
        for (previous, ignored, attempts) in [(red, false, 0), (spectrum, true, 1)] {
            let (mut other, sent) = sim(previous, ignored);
            assert!(onboard_settings::store(&mut other, &plan, |_| Ok(())).is_err());
            assert_eq!(sent.borrow().len(), attempts);
        }
        onboard_settings::store(&mut link, &plan, |_| Ok(()))?;
        assert_eq!(
            *writes.borrow(),
            [vec![0x1f, 15, 2, 4, 4, 1, 0, 0, 1, 0, 0, 255]]
        );
        assert_eq!(effect.read_at(&mut link, 1)?, red);
        assert_eq!(effect.read_at(&mut link, 4)?, blue);
        Ok(())
    }

    #[test]
    fn profile_review_refuses_wrong_echo_conflicting_lights_and_stale_guard() {
        let sim = Simulated::default();
        let writes = sim.writes.clone();
        let mut link = Link {
            pid: 0xa7,
            io: Box::new(sim),
        };
        let mut settings = BTreeMap::new();
        assert_eq!(
            onboard_settings::review(&mut link, 2, &settings)
                .unwrap()
                .len(),
            0
        );
        settings.insert("Logo brightness".into(), Value::Brightness(20));
        for slot in [0, 6] {
            assert!(onboard_settings::review(&mut link, slot, &settings).is_err());
        }
        let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
        let mut guard = 0;
        assert!(
            onboard_settings::store(&mut link, &plan, |_| {
                guard += 1;
                ensure!(guard == 1, "Active slot changed");
                Ok(())
            })
            .is_err()
        );
        settings.insert("zone-4".into(), Value::Brightness(30));
        assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
        settings.remove("zone-4");
        // Link accepts an effect echo with slot zero on some devices.
        // Never use that as confirmation for another profile.
        settings.insert("effect-4".into(), Value::Effect(1, [255, 0, 0]));
        assert!(onboard_settings::review(&mut link, 2, &settings).is_err());
        assert!(writes.borrow().is_empty());
    }

    #[test]
    fn basilisk_x_static_save_requires_a_reviewed_stable_echo_and_never_retries() -> Result<()> {
        use super::quick_lighting::StaticColor;
        use crate::link::Transport;

        struct Mouse(Simulated, bool);
        impl Transport for Mouse {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                self.0.send(b)?;
                if self.1 && b[6..11] == [15, 2, 1, 1, 1] {
                    bail!("Lost wheel acknowledgement")
                }
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.0.recv()
            }
        }
        let pid = 0xb9;
        let color = [1, 2, 3];
        let request = StaticColor {
            pid,
            slot: crate::model::Slot::named(1, "Default"),
            profile: "Local".into(),
            color,
        };
        for scenario in [
            "stored",
            "ack",
            "lost",
            "live",
            "slot",
            "twin",
            "wrong-zone",
            "short",
            "palette",
            "stream",
        ] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            let live = Value::Effect(1, color);
            let control = Control::Effect {
                tx: 0x1f,
                zone: 1,
                mask: 0x10b,
            };
            let report = match scenario {
                "stored" => vec![1, 1, 3, 0, 0, 0],
                "short" => vec![0, 1, 3],
                "palette" => vec![0, 1, 1, 0, 0, 1],
                "wrong-zone" => vec![0, 4, 3, 0, 0, 0],
                "stream" => vec![0, 1, 8, 0, 0, 0],
                "ack" => vec![0, 1, 3, 1, 40, 1, 10, 20, 30, 0, 0, 0],
                _ => presets::data(0, 1, live)?,
            };
            sim.values.insert((0, 4, 0, 0), vec![0, 0]);
            sim.values.insert((15, 0, 0, 0), vec![1, 1, 1, 1, 1]);
            sim.values.insert((15, 2, 0, 1), presets::data(0, 1, live)?);
            sim.values.insert((15, 2, 1, 1), report);
            let allowed = vec![
                (Control::Zone { tx: 0x1f, zone: 1 }, Value::Brightness(127)),
                (control, live),
            ];
            let mut session = Session::from_controls(
                Link {
                    pid,
                    io: Box::new(Mouse(sim, scenario == "lost")),
                },
                allowed,
                None,
            );
            let review = session.review_static_color(request.clone());
            assert!(writes.borrow().is_empty());
            if matches!(scenario, "wrong-zone" | "short" | "palette" | "stream") {
                assert!(review.is_err(), "{scenario}");
                continue;
            }
            let mut plan = review.with_context(|| scenario)?;
            let unverified = scenario != "stored";
            assert_eq!(plan.write_only(), unverified);
            assert_eq!(
                plan.confirmation()
                    .contains("cannot read, verify or restore"),
                unverified
            );
            assert!(plan.live_edits().is_empty() && plan.observed_edits().is_empty());
            assert!(plan.matches_preferences(None, Some(live)));
            assert!(!plan.matches_preferences(None, Some(Value::Effect(1, [4; 3]))));
            // No amount of successful probing authorizes the write.
            assert!(session.apply_quick_lighting(plan).is_err());
            assert!(writes.borrow().is_empty());
            plan = session.review_static_color(request.clone())?;
            plan.approve_storage();
            if matches!(scenario, "live" | "slot") {
                let (l, _) = session.0.as_mut().unwrap();
                let selector = u8::from(scenario == "slot");
                l.request(0x1f, 15, 2, 6, &[selector, 1, 3, 0, 0, 0])?;
                writes.borrow_mut().clear();
            }
            let mut evidence = None;
            let run = || session.apply_quick_lighting_observed(plan, &mut evidence);
            let result = if scenario == "twin" {
                units::Scope::Device(units::Unit::new(pid, b"twin", 1)).run(run)
            } else {
                run()
            };
            if matches!(scenario, "twin" | "live" | "slot") {
                assert!(result.is_err() && writes.borrow().is_empty(), "{scenario}");
                assert!(matches!(evidence, Some(WriteEvidence::NotSent)));
                continue;
            }
            if scenario == "lost" {
                assert!(result.is_err() && evidence.is_none());
            } else {
                result?;
                if unverified {
                    assert!(matches!(evidence, Some(WriteEvidence::Sent)));
                }
            }
            assert_eq!(
                *writes.borrow(),
                [vec![0x1f, 15, 2, 1, 1, 1, 0, 0, 1, 1, 2, 3]]
            );
        }
        Ok(())
    }

    #[test]
    fn static_color_review_only_changes_restorable_effects_on_the_reviewed_slot() -> Result<()> {
        use super::quick_lighting::StaticColor;
        use crate::link::Transport;

        struct Mouse(Simulated, bool);
        impl Transport for Mouse {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                if self.1 && b[6..11] == [15, 2, 1, 4, 1] {
                    bail!("Second zone rejected the color")
                }
                self.0.send(b)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.0.recv()
            }
        }
        let color = [1, 2, 3];
        for (pid, stored, stale, fail) in [
            (0xaa, vec![1, 4, 3, 0, 0, 0], false, false),
            (0xab, vec![1, 4, 3, 0, 0, 0], false, false),
            (0xcc, vec![1, 4, 3, 0, 0, 0], true, false),
            (0xcd, vec![1, 4, 3, 0, 0, 0], true, false),
            (0xcd, vec![1, 4, 3, 0, 0, 0], false, true),
            (0x67, vec![0, 4, 3, 0, 0, 0], false, false),
            (0xaa, vec![1, 4, 8, 0, 0, 0], false, false),
        ] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert((0, 4, 0, 0), vec![0, 0]);
            sim.values
                .insert((15, 0, 0, 0), vec![1, 1, 1, 1, 1, 4, 1, 1, 1, 1]);
            let mut allowed = vec![];
            for zone in [1, 4] {
                let live = if pid == 0xab {
                    Value::Effect(3, [0; 3])
                } else {
                    Value::Effect(1, color)
                };
                sim.values
                    .insert((15, 2, 0, zone), presets::data(0, zone, live)?);
                sim.values
                    .insert((15, 2, 1, zone), vec![1, zone, 3, 0, 0, 0]);
                allowed.push((Control::Zone { tx: 0x1f, zone }, Value::Brightness(127)));
                allowed.push((
                    Control::Effect {
                        tx: 0x1f,
                        zone,
                        mask: 0x10b,
                    },
                    live,
                ));
            }
            let unsupported = stored[0] != 1 || stored[2] == 8;
            sim.values.insert((15, 2, 1, 4), stored);
            let mut session = Session::from_controls(
                Link {
                    pid,
                    io: Box::new(Mouse(sim, fail)),
                },
                allowed,
                Some(1),
            );
            let request = StaticColor {
                pid,
                slot: crate::model::Slot::named(1, "Default"),
                profile: "Local".into(),
                color,
            };
            let review = session.review_static_color(request.clone());
            assert!(writes.borrow().is_empty());
            if unsupported {
                assert!(review.is_err());
                continue;
            }
            let mut plan = review?;
            assert_eq!(plan.storage(), Some(&request));
            assert!(plan.confirmation().contains("onboard slot 1"));
            if pid == 0xaa {
                assert!(session.apply_quick_lighting(plan).is_err());
                assert!(writes.borrow().is_empty());
                plan = session.review_static_color(request)?;
            }
            plan.approve_storage();
            if stale && pid == 0xcd {
                let twin = units::Scope::Device(units::Unit::new(pid, b"twin", 1));
                let result = twin.run(|| session.apply_quick_lighting(plan));
                assert!(result.is_err() && writes.borrow().is_empty());
                continue;
            }
            if stale {
                let (l, _) = session.0.as_mut().unwrap();
                l.request(0x1f, 15, 2, 6, &[1, 4, 0, 0, 0, 0])?;
                writes.borrow_mut().clear();
            }
            let result = session.apply_quick_lighting(plan);
            let sent = writes.borrow();
            if stale {
                assert!(result.is_err() && sent.is_empty());
            } else {
                assert_eq!(sent[0], [0x1f, 15, 2, 1, 1, 1, 0, 0, 1, 1, 2, 3]);
                assert_eq!(sent.len(), 2);
                if fail {
                    assert!(result.is_err());
                    assert_eq!(sent[1], [0x1f, 15, 2, 1, 1, 3, 0, 0, 0]);
                } else {
                    result?;
                    assert_eq!(sent[1], [0x1f, 15, 2, 1, 4, 1, 0, 0, 1, 1, 2, 3]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn fixed_led_effects_reuse_edition_colors_and_write_only_live_zones() {
        use quick_lighting::Plan;
        // Fixed endpoints per Synapse's non-Chroma mouse definitions and
        // OpenRazer's extended logo/scroll breathing reports (#31).
        for pid in [0x6e, 0x71, 0x98] {
            assert!(!scenes::candidate(pid));
            let mut sim = Simulated::default();
            for (zone, rgb) in [(4, [250, 211, 228]), (1, [255; 3])] {
                let mut data = vec![0, zone, 1, 0, 0, 1];
                data.extend(rgb);
                sim.values.insert((15, 2, 0, zone), data);
            }
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let allowed: Vec<_> = read_controls(&PRODUCTS[&pid], &mut link)
                .into_iter()
                .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
                .collect();
            assert!(Plan::fixed(pid, &[], "Static").is_err());
            let mut custom = allowed.clone();
            for (c, value) in &mut custom {
                if matches!(c, Control::Effect { zone: 4, .. }) {
                    *value = Value::Effect(8, [0; 3]);
                }
            }
            assert!(Plan::fixed(pid, &custom, "Breathing").is_err());
            assert!(Plan::fixed(pid, &allowed, "Spectrum Cycling").is_err());
            assert!(Plan::fixed(0xa7, &allowed, "Static").is_err());
            assert!(Plan::fixed(pid, &[allowed.as_slice(), &allowed].concat(), "Static").is_err());
            let plan = Plan::fixed(pid, &allowed, "Breathing").unwrap();
            let first = plan.live_edits()[0];
            assert!(
                first
                    .control
                    .write_at(&mut link, 1, first.previous, first.next)
                    .is_err()
            );
            assert!(
                first
                    .control
                    .write_at(&mut link, 0, first.previous, Value::Effect(2, [0; 3]))
                    .is_err()
            );
            let mut session = Session::from_controls(link, allowed, None);
            session.apply_quick_lighting(plan).unwrap();
            let mut expected = vec![vec![0x3f, 15, 2, 0, 4, 2, 1, 0, 1, 250, 211, 228]];
            if pid != 0x98 {
                expected.push(vec![0x3f, 15, 2, 0, 1, 2, 1, 0, 1, 255, 255, 255]);
            }
            assert_eq!(*writes.borrow(), expected);
        }
    }

    #[test]
    fn fixed_led_edits_require_both_previous_effects_and_recheck_their_color() {
        use quick_lighting::Plan;
        let pid = 0x71;
        for stale in [false, true] {
            let mut sim = Simulated::default();
            sim.values
                .insert((15, 2, 0, 4), vec![0, 4, 2, 1, 0, 1, 255, 255, 255]);
            sim.values.insert(
                (15, 2, 0, 1),
                vec![0, if stale { 1 } else { 4 }, 2, 1, 0, 1, 255, 255, 255],
            );
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let mut allowed: Vec<_> = read_controls(&PRODUCTS[&pid], &mut link)
                .into_iter()
                .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
                .collect();
            if stale {
                for (c, v) in &mut allowed {
                    if matches!(c, Control::Effect { zone: 1, .. }) {
                        *v = Value::Effect(2, [1; 3]);
                    }
                }
                let plan = Plan::fixed(pid, &allowed, "Static").unwrap();
                let mut session = Session::from_controls(link, allowed, None);
                assert!(session.apply_quick_lighting(plan).is_err());
            } else {
                assert!(Plan::fixed(pid, &allowed, "Static").is_err());
            }
            assert!(writes.borrow().is_empty());
        }
    }

    #[test]
    fn quick_lighting_preflights_both_zones_and_writes_live_profile_only() {
        for stale in [true, false] {
            let mut sim = Simulated::default();
            for zone in [4u8, 5] {
                sim.values
                    .insert((15, 2, 0, zone), vec![0, zone, 8, 0, 0, 0]);
                sim.values.insert((15, 4, 0, zone), vec![0, zone, 2]);
            }
            let writes = sim.writes.clone();
            let mut link = Link {
                pid: 0xa7,
                io: Box::new(sim),
            };
            let mut allowed: Vec<_> = read_controls(&PRODUCTS[&0xa7], &mut link)
                .into_iter()
                .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
                .collect();
            if stale {
                let (_, v) = allowed
                    .iter_mut()
                    .find(|(c, _)| matches!(c, Control::Zone { zone: 5, .. }))
                    .unwrap();
                *v = Value::Brightness(4);
            }
            let plan = quick_lighting::Plan::build(
                0xa7,
                &allowed,
                Some(23),
                Some(Value::Effect(1, [1, 2, 3])),
            )
            .unwrap();
            let mut session = Session::from_controls(link, allowed, Some(1));
            let mut write = None;
            let result = session.apply_quick_lighting_observed(plan, &mut write);
            if stale {
                assert!(result.unwrap_err().is::<quick_lighting::StaleLighting>());
                assert_eq!(write, Some(WriteEvidence::NotSent));
            } else {
                result.unwrap();
            }
            let rows = writes.borrow();
            assert_eq!(rows.len(), if stale { 0 } else { 4 });
            assert!(rows.iter().all(|packet| packet[0] == 0x1f
                && packet[1] == 15
                && packet[3] == 0
                && matches!(packet[4], 4 | 5)));
        }
    }
    fn headset() -> Simulated {
        let mut sim = Simulated::default();
        sim.values.insert((0, 0x38, 0, 0), vec![1]);
        sim.values.insert((7, 0, 0, 0), vec![0, 63]);
        sim.values.insert((7, 4, 0, 0), vec![0, 4]);
        sim.values
            .insert((7, 3, 0, 0), 900_u16.to_be_bytes().to_vec());
        sim.values.insert((7, 8, 0, 0), vec![0, 1]);
        sim.values.insert((24, 5, 0, 0), vec![1, 0]);
        sim
    }
    fn speaker() -> Simulated {
        let mut sim = Simulated::default();
        sim.values
            .insert((7, 3, 0, 0), 1200_u16.to_be_bytes().to_vec());
        sim.values.insert((7, 8, 0, 0), vec![0, 1, 0]);
        sim
    }
    pub(super) fn fake(pid: u16) -> Link {
        let mut sim = if pid == 0xf3c {
            fans()
        } else if pid == seiren::PID {
            Simulated {
                processor: Some(seiren::tests::simulated()),
                ..Default::default()
            }
        } else if dsp::supported(pid) {
            Simulated {
                processor: Some(dsp::tests::microphone(pid)),
                ..Default::default()
            }
        } else if audio::valkyrie(pid)
            || audio::headset_power(pid)
            || audio::earbuds(pid)
            || matches!(pid, 0x548 | 0x54a | 0x55a | 0x55c | 0x55e | 0x5ab | 0x5ad)
        {
            let mut sim = headset();
            if speakers::leviathan::supported(pid) {
                let x = pid == speakers::leviathan::X;
                let mut bands = vec![if x { 5 } else { 50 }; 11];
                bands[0] = u8::from(x);
                sim.values.insert((8, 4, 0, 0), bands);
            }
            if speakers::v2::supported(pid) {
                let mut bands = vec![12; 11];
                bands[0] = 0;
                sim.values.insert((8, 4, 0, 0), bands);
            }
            if matches!(pid, 0x567 | 0x568) {
                // Kraken V4 Pro uses preset 1 for Mic Boost, not BlackShark index 32.
                sim.values.insert((24, 22, 0, 0), vec![1]);
            }
            sim
        } else if pid == 0xf64 {
            let mut sim = headset();
            sim.values
                .insert((7, 3, 0, 0), 1200_u16.to_be_bytes().to_vec());
            sim
        } else if power::clio(pid) || pid == 0xf66 {
            speaker()
        } else if let Some(s) = PRODUCTS
            .get(&pid)
            .and_then(|p| calibration::surfaces::spec(p.model))
            .filter(|s| !s.focus())
        {
            // An unused surface register is empty. The generic proximity
            // fixture contains an active Orca asymmetric configuration.
            let class = u8::from(s.direct_lift());
            let id = if s.laser() { 5 } else { 4 };
            let mut sim = Simulated::default();
            sim.values.insert((11, 0, 0, 0), vec![1, id]);
            sim.values.insert((11, 3, 0, 0), vec![class, id, 0]);
            sim.values
                .insert((11, 5, 0, 0), vec![class, id, 0, 0, 0, 0, 0, 0, 0, 0]);
            if pid == 0x62 {
                sim.values.insert((7, 1, 0, 0), vec![13]);
            }
            if pid == 0x67 {
                sim.values.insert(
                    (15, 0, 0, 0),
                    [1, 4, 17]
                        .into_iter()
                        .flat_map(|id| [id, 1, 1, 1, 1])
                        .collect(),
                );
            }
            sim
        } else {
            Simulated::default()
        };
        // The original V3 Pro wireless dimming route requires a paired dock.
        if pid == 0xab {
            sim.receiver = Some((0xa4, false));
        }
        if quick_lighting::monochrome(pid) {
            // The generic logo fixture is a custom RGB frame, which
            // fixed-color editions cannot display or replace safely.
            sim.values
                .insert((15, 2, 0, 4), vec![0, 4, 1, 0, 0, 1, 0, 255, 0]);
        }
        if system::panel::Field::Startup.available(pid) {
            sim.values.insert((0, 7, 0, 0), vec![1, 8, 0, 0]);
            sim.values.insert((15, 24, 0, 0), vec![0]);
        }
        if let Some(spec) = legacy_matrix::find(pid) {
            let (rows, cols) = spec.size;
            sim.values.insert((15, 0, 0, 0), vec![5, 10, 3, cols, rows]);
        }
        if let Some((_, [rows, cols])) = keyboard_backlight(pid) {
            sim.values.insert((15, 0, 0, 0), vec![5, 10, 3, cols, rows]);
        }
        Link {
            pid,
            io: Box::new(sim),
        }
    }

    pub(super) fn without_region_list(pid: u16) -> Link {
        let mut sim = Simulated::default();
        sim.values.insert((15, 0, 0, 0), vec![]);
        Link {
            pid,
            io: Box::new(sim),
        }
    }

    #[test]
    fn kitty_and_barracuda_opt_in_only_to_supported_controls() {
        for pid in [0x5a4, 0x5b2, 0x5b3] {
            let product = &PRODUCTS[&pid];
            for s in [prompts::Setting::Microphone, prompts::Setting::Volume] {
                assert_eq!(product.controls.contains(&Control::Prompt(s)), pid != 0x5a4);
            }
            assert_eq!(
                product
                    .controls
                    .iter()
                    .copied()
                    .filter(|c| !matches!(
                        c,
                        Control::Valkyrie(_) | Control::PlaybackEq | Control::Prompt(_)
                    ))
                    .collect::<Vec<_>>(),
                [
                    Control::Battery(31),
                    Control::SilenceDetection,
                    Control::SilenceTimeout
                ]
            );
            let mut l = fake(pid);
            assert_eq!(
                Control::Battery(31).read(&mut l).unwrap(),
                Value::Battery(63, crate::catalog::Charge::Known(true))
            );
            Control::SilenceTimeout
                .change(&mut l, Value::Sleep(900), Value::Sleep(1800))
                .unwrap();
        }
        assert!(audio::layout(0x5aa).is_none());
        assert!(matches!(
            &PRODUCTS[&0x5b6].controls[..],
            [
                Control::Brightness { zone: 0, .. },
                Control::PlaybackEq,
                Control::Valkyrie(valkyrie::Setting::NoiseKitty),
                Control::Sound(sound::Setting::Cosplay)
            ]
        ));
    }
    #[test]
    fn clio_power_uses_speaker_reports_and_product_timeouts() {
        for (pid, timer) in [(0x570, 960u16), (0x5a2, 2400u16)] {
            let product = &PRODUCTS[&pid];
            let sim = speaker();
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let rows = read_controls(product, &mut link);
            assert_eq!(rows.len(), if pid == 0x570 { 5 } else { 4 });
            assert_eq!(
                rows.contains(&(
                    Control::Listening(listening::Field::BluetoothSwitch),
                    Ok(Value::AudioMode(listening::Mode::Usb))
                )),
                pid == 0x570
            );
            assert!(rows.contains(&(
                Control::PlaybackEq,
                Ok(Value::SpeakerEq(speakers::Curve::Game))
            )));
            assert!(rows.contains(&(
                Control::Battery(31),
                Ok(Value::Battery(100, crate::catalog::Charge::Known(true)))
            )));
            assert!(rows.contains(&(Control::SilenceDetection, Ok(Value::Toggle(true)))));
            assert!(rows.contains(&(Control::SilenceTimeout, Ok(Value::Sleep(1200)))));
            assert!(writes.borrow().is_empty());
            Control::SilenceDetection
                .change(&mut link, Value::Toggle(true), Value::Toggle(false))
                .unwrap();
            Control::SilenceTimeout
                .change(&mut link, Value::Sleep(1200), Value::Sleep(timer))
                .unwrap();
            let [hi, lo] = timer.to_be_bytes();
            assert_eq!(
                *writes.borrow(),
                [vec![31, 7, 8, 0, 0, 0], vec![31, 7, 3, hi, lo]]
            );
            for invalid in [899, 901, 3601, 3660] {
                assert!(
                    Control::SilenceTimeout
                        .change(&mut link, Value::Sleep(timer), Value::Sleep(invalid))
                        .is_err()
                );
            }
            if pid == 0x5a2 {
                assert!(
                    Control::SilenceTimeout
                        .change(&mut link, Value::Sleep(timer), Value::Sleep(960))
                        .is_err()
                );
            }
            assert_eq!(writes.borrow().len(), 2);
            for reply in [vec![0, 1], vec![1, 1, 0], vec![0, 2, 0], vec![0, 0, 7]] {
                let mut sim = speaker();
                sim.values.insert((7, 8, 0, 0), reply);
                let writes = sim.writes.clone();
                link.io = Box::new(sim);
                assert!(
                    Control::SilenceDetection
                        .change(&mut link, Value::Toggle(true), Value::Toggle(false))
                        .is_err()
                );
                assert!(writes.borrow().is_empty());
            }
        }
    }
    #[test]
    fn blackshark_usb_variants_check_state_and_use_exact_selectors() {
        for pid in [0x57c, 0x57d, 0xa54, 0xa5b, 0x1022, 0x1021] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.interface, Some(0));
            let sim = headset();
            let log = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let rows = read_controls(p, &mut link);
            assert_eq!(rows.len(), 8);
            assert!(rows.iter().all(|(_, r)| r.is_ok()), "{rows:?}");
            assert!(rows.contains(&(
                Control::Battery(31),
                Ok(Value::Battery(63, crate::catalog::Charge::Known(true)))
            )));
            assert!(log.borrow().is_empty());
            for (c, old, new) in [
                (
                    Control::Prompt(prompts::Setting::Microphone),
                    Value::Toggle(false),
                    Value::Toggle(true),
                ),
                (
                    Control::DoNotDisturb,
                    Value::Toggle(false),
                    Value::Toggle(true),
                ),
                (
                    Control::SilenceDetection,
                    Value::Toggle(true),
                    Value::Toggle(false),
                ),
                (
                    Control::SilenceTimeout,
                    Value::Sleep(900),
                    Value::Sleep(2700),
                ),
            ] {
                assert!(rows.contains(&(c, Ok(old))));
                c.change(&mut link, old, new).unwrap();
                assert!(c.change(&mut link, old, new).is_err());
            }
            assert_eq!(
                *log.borrow(),
                [
                    vec![31, 24, 16, 1, 0, 1],
                    vec![31, 24, 5, 1, 1],
                    vec![31, 7, 8, 0, 0],
                    vec![31, 7, 3, 10, 140],
                ]
            );
        }
        for pid in [0x57b, 0xa53, 0xa56, 0x1023] {
            assert!(audio::layout(pid).is_none());
            assert!(PRODUCTS[&pid].interface.is_none());
        }
    }

    #[test]
    fn blackshark_rejects_absent_reconnect_and_invalid_values_before_writing() {
        let mut sim = headset();
        sim.values.insert((0, 0x38, 0, 0), vec![0]);
        sim.values.insert((7, 0, 0, 0), vec![0, 101]);
        sim.values.insert((7, 8, 0, 0), vec![0, 2]);
        let log = sim.writes.clone();
        let mut link = Link {
            pid: 0x57d,
            io: Box::new(sim),
        };
        assert!(
            Control::DoNotDisturb
                .change(&mut link, Value::Toggle(false), Value::Toggle(true))
                .is_err()
        );
        link.pid = 0x57c;
        assert!(Control::Battery(31).read(&mut link).is_err());
        assert!(Control::SilenceDetection.read(&mut link).is_err());
        assert!(
            Control::SilenceTimeout
                .change(&mut link, Value::Sleep(900), Value::Sleep(901))
                .is_err()
        );
        assert!(log.borrow().is_empty());
    }
    #[test]
    fn keyboard_interface_follows_the_device_manifest_even_without_chroma_zones() {
        // Synapse products 542, 565, 567 and 606 specify claimInterface 2
        // for rzDevice25. Only the first and last have LED manifests.
        let interface = if cfg!(windows) { 2 } else { 1 };
        for pid in [0x21e, 0x235, 0x237, 0x25e] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.interface, Some(interface));
            assert_eq!(
                p.controls.iter().any(|c| matches!(c, Control::Chroma(_))),
                matches!(pid, 0x21e | 0x25e)
            );
        }
    }
    #[test]
    fn protocol_25_routes_follow_the_usb_variant() {
        // Product-specific Synapse middleware declares interface numbers
        // independently for some keyboards. The dual-link keyboard address
        // belongs only to the receiver. BLE IDs never inherit either route.
        for (pid, interface, tx) in [
            (0x277, 2, 0x1f),
            (0x27b, 2, 0x9f),
            (0x2c4, 3, 0x1f),
            (0x2c2, 2, 0x9f),
            (0x2f4, 3, 0x1f),
            (0x2f5, 3, 0x9f),
        ] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.interface, Some(interface));
            assert!(p.controls.contains(&Control::Battery(tx)));
            assert!(
                p.controls.contains(&Control::Chroma(tx))
                    || p.controls.contains(&Control::Brightness {
                        tx,
                        extended: true,
                        zone: 5
                    })
            );
        }
        for pid in [0xe4, 0xec, 0x2c3, 0x2f6, 0xb006, 0xb008, 0xb00c] {
            assert!(PRODUCTS[&pid].interface.is_none());
        }
        for (pid, max) in [
            (0xdd, 45000),
            (0xe2, 50000),
            (0xe3, 50000),
            (0xea, 33000),
            (0xeb, 33000),
            (0xef, 50000),
            (0xf0, 50000),
            (0xb005, 33000),
            (0xb007, 33000),
        ] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.interface, Some(3));
            assert!(p.controls.contains(&Control::Dpi { tx: 0x1f, max }));
            assert!(p.controls.contains(&Control::Stages { tx: 0x1f, max }));
            assert_eq!(
                p.controls.iter().any(|c| c.rates().contains(&8000)),
                pid != 0xea
            );
        }
    }

    #[test]
    fn reviewed_strip_lengths_reject_another_table_or_an_empty_port() -> Result<()> {
        for pid in [strips::USB, strips::WIRELESS] {
            let mut link = fake(pid);
            let field = Control::Ports;
            let old = field.read(&mut link)?;
            let Value::Ports(mut p) = old else { panic!() };
            p.configured[2] = 30;
            let next = Value::Ports(p);
            field.change(&mut link, old, next)?;
            assert_eq!(field.read(&mut link)?, next);
            p.configured[1] = 18;
            assert!(field.change(&mut link, old, Value::Ports(p)).is_err());
            assert_eq!(field.read(&mut link)?, next);
            field.change(&mut link, next, old)?;
        }
        Ok(())
    }
    #[test]
    fn basilisk_dock_live_levels_require_all_three_successful_reads() {
        let mut rows = [1, 4, 10]
            .map(|zone| (Control::Zone { tx: 0x1f, zone }, Ok(Value::Brightness(255))))
            .to_vec();
        assert!(basilisk_dock_live_levels(&rows));
        rows[2].1 = Err("Unreadable underglow".into());
        assert!(!basilisk_dock_live_levels(&rows));
        rows.pop();
        assert!(!basilisk_dock_live_levels(&rows));
    }

    #[test]
    fn argb_live_channel_names_keep_stored_profile_keys_distinct() {
        for zone in 26..=31 {
            let live = Control::Zone { tx: 0x3f, zone };
            let stored = Control::Brightness {
                tx: 0x3f,
                extended: true,
                zone,
            };
            assert_eq!(
                live.label(),
                format!("Live channel {} brightness", zone - 25)
            );
            assert_eq!(stored.label(), format!("Channel {} brightness", zone - 25));
            assert_eq!(saved::setting_key(live), format!("zone-{zone}"));
            assert_ne!(saved::setting_key(live), saved::setting_key(stored));
        }
    }

    #[test]
    fn usb_argb_aggregate_requires_individual_effect_readback() -> Result<()> {
        struct Aggregate {
            reply: [u8; 90],
            wrong_zone: bool,
            geometry: [u8; 5],
        }
        impl crate::link::Transport for Aggregate {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                assert_eq!(b[1], 0x3f);
                let mut response = *b;
                response[0] = 2;
                let bytes = match (b[6], b[7]) {
                    (15, 0x80) => self.geometry.to_vec(),
                    (0, 0xb5) => vec![3, 6, 0, 3, 0, 0, 0, 0, 0, 8, 0, 6, 0, 74],
                    (15, 0x88) => vec![6, 26, 6, 27, 12, 28, 12, 29, 8, 30, 6, 31, 24],
                    (15, 0x81) if b[8] == 0 => vec![0, 0, 1, 3, 8],
                    (15, 0x81) => {
                        response[0] = 5;
                        vec![]
                    }
                    (15, 0x82) => vec![0, if self.wrong_zone { 0 } else { b[9] }, 3, 0, 0, 0],
                    _ => panic!("Unexpected request: {:02x}/{:02x}", b[6], b[7]),
                };
                response[5] = bytes.len() as u8;
                response[8..8 + bytes.len()].copy_from_slice(&bytes);
                response[88] = response[2..88].iter().fold(0, |a, b| a ^ b);
                self.reply = response;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.reply)
            }
        }
        let open = |wrong_zone, geometry| Link {
            pid: strips::USB,
            io: Box::new(Aggregate {
                reply: [0; 90],
                wrong_zone,
                geometry,
            }),
        };
        let geometry = [0, 0x19, 3, 6, 80];
        let mut link = open(false, geometry);
        assert_eq!(
            regions(&mut link, 0x3f)?,
            [26, 29, 30, 31].map(|zone| Control::Zone { tx: 0x3f, zone })
        );
        let control = effect_control(&mut link, 0x3f, 29)?;
        assert_eq!(control.read_at(&mut link, 0)?, Value::Effect(3, [0; 3]));
        assert!(effect_control(&mut link, 0x3f, 27).is_err());
        assert!(effect_control(&mut open(true, geometry), 0x3f, 29).is_err());
        assert!(effect_control(&mut open(false, [0, 0x19, 3, 3, 80]), 0x3f, 29).is_err());
        Ok(())
    }

    #[test]
    fn wireless_argb_uses_only_advertised_physical_ports() {
        let mut link = fake(0xf2c);
        assert!(regions(&mut link, 0x3f).is_err());
        assert_eq!(
            regions(&mut link, 0x1f).unwrap(),
            [26, 28].map(|zone| Control::Zone { tx: 0x1f, zone })
        );
    }

    #[test]
    fn physical_dock_region_fifteen_is_local_to_the_receiver() {
        let mut sim = Simulated::default();
        sim.values.insert((15, 0, 0, 0), vec![15, 25, 3, 1, 1]);
        let mut link = Link {
            pid: 0xa4,
            io: Box::new(sim),
        };
        assert!(regions(&mut link, 0x1f).is_err());
        assert_eq!(
            regions(&mut link, 0xff).unwrap(),
            [Control::Zone { tx: 0xff, zone: 15 }]
        );
    }

    #[test]
    fn blackwidow_short_mode_is_scoped_to_matching_routes() {
        for (pid, tx) in [(0x028d, 0x1f), (0x02b4, 0xff), (0x0258, 0), (0x0295, 0)] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert((0, 4, 0, 0), vec![3]);
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            assert!(onboard::driver_mode(&mut link, tx).is_err());
            assert!(writes.borrow().is_empty());
        }
    }

    #[test]
    fn chroma_list_rejections_keep_their_typed_status_and_skip_the_active_read() {
        struct Denied(Simulated);
        impl crate::link::Transport for Denied {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                assert_eq!(b[6], 15);
                assert!(matches!(b[7], 0x80 | 0x81 | 0x84));
                self.0.send(b)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let mut b = self.0.recv()?;
                if b[7] == 0x81 {
                    b[0] = 5;
                }
                Ok(b)
            }
        }
        let mut connections = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| p.family == "Keyboard" && legacy_matrix::find(p.pid).is_none())
        {
            let Some(tx) = p.controls.iter().find_map(|c| match c {
                Control::Chroma(tx) => Some(*tx),
                _ => None,
            }) else {
                continue;
            };
            let [h, w] = keyboard_backlight(p.pid).map_or([6, 22], |(_, size)| size);
            let mut sim = Simulated::default();
            sim.values.insert((15, 0, 0, 0), vec![5, 1, 3, h, w]);
            let mut link = Link {
                pid: p.pid,
                io: Box::new(Denied(sim)),
            };
            let mut first = ReadFailure::default();
            // Restrict this probe to the Chroma endpoint.
            let keyboard = Product {
                pid: p.pid,
                model: p.model,
                variant: p.variant,
                family: p.family,
                name: p.name,
                bluetooth: p.bluetooth,
                interface: p.interface,
                controls: vec![Control::Chroma(tx)],
            };
            let rows = read_controls_observed(&keyboard, &mut link, &mut first, Control::read);
            let effect = Control::Effect {
                tx,
                zone: 5,
                mask: 0,
            };
            assert!(
                rows.contains(&(effect, Err("0F/81 unsupported".to_owned()))),
                "{:04X}",
                p.pid
            );
            assert_eq!(first.status(&rows).and_then(|s| s.code_for(p.pid)), Some(5));
            assert_eq!(p.diagnostic_label(effect), Some("Backlight effect"));
            connections += 1;
        }
        assert!(connections > 40);
    }

    #[test]
    fn tkl_effect_discovery_retains_the_failed_stage_without_authorizing_a_color() -> Result<()> {
        // Simulated negative cases, not reports from this keyboard. Keep
        // the cable and its own receiver separate even on the same model.
        for (pid, tx) in [
            (0x02d7, 0x1f),
            (0x02d5, 0x9f),
            (0x02d4, 0x1f),
            (0x02d2, 0x9f),
        ] {
            let p = &PRODUCTS[&pid];
            assert!(p.controls.contains(&Control::Chroma(tx)));
            let level = Control::Zone { tx, zone: 5 };
            for (list, effect, phase) in [
                (vec![5], None, "0F/81"),
                (vec![5, 8], None, "0F/81"),
                (vec![4, 1], None, "0F/81"),
                (vec![5, 1], Some(vec![0, 5, 3, 0, 0, 0]), "0F/82"),
                (vec![5, 1], Some(vec![1, 5, 1, 0, 0, 1, 7, 1, 9]), "0F/82"),
                (vec![5, 1], Some(vec![0, 5, 1, 0, 0, 1]), "0F/82"),
                (
                    vec![5, 1, 3],
                    Some(vec![0, 5, 3, 0, 0, 1, 7, 1, 9]),
                    "0F/82",
                ),
            ] {
                let mut sim = Simulated::default();
                let writes = sim.writes.clone();
                sim.values.insert((15, 0, 0, 0), vec![5, 1, 3, 6, 22]);
                sim.values.insert((15, 4, 0, 5), vec![0, 5, 102]);
                sim.values.insert((15, 1, 0, 0), list);
                if let Some(bytes) = effect {
                    sim.values.insert((15, 2, 0, 5), bytes);
                }
                let mut link = Link {
                    pid,
                    io: Box::new(sim),
                };
                let (slot, rows, _) = verified_controls(p, &mut link)?;
                assert!(rows.contains(&(level, Ok(Value::Brightness(102)))));
                let (unread, error) = rows
                    .iter()
                    .find(|(c, _)| matches!(*c, Control::Effect { tx: t, zone: 5, .. } if t == tx))
                    .unwrap();
                assert_eq!(unread.read_only(), phase == "0F/81");
                let reason = error.as_ref().unwrap_err();
                assert!(reason.contains(phase), "{pid:04X} {reason}");
                let allowed: Vec<_> = rows
                    .iter()
                    .filter_map(|(c, v)| v.as_ref().ok().map(|&v| (*c, v)))
                    .collect();
                let next = Value::Effect(1, [9, 4, 3]);
                assert!(quick_lighting::Plan::build(pid, &allowed, None, Some(next)).is_err());
                assert!(quick_lighting::Plan::build(pid, &allowed, Some(50), None).is_ok());
                let mut session = Session::from_controls(link, allowed, slot);
                assert!(
                    session
                        .apply(Change {
                            pid,
                            control: *unread,
                            previous: Value::Effect(3, [0; 3]),
                            next,
                        })
                        .is_err()
                );
                assert!(writes.borrow().is_empty());
            }
        }
        for pid in [0x02d6, 0x02d3] {
            assert!(PRODUCTS[&pid].bluetooth && !scenes::candidate(pid));
        }
        Ok(())
    }

    #[test]
    fn tkl_static_reread_permits_only_the_verified_live_effect() -> Result<()> {
        for (pid, tx) in [
            (0x02d7, 0x1f),
            (0x02d5, 0x9f),
            (0x02d4, 0x1f),
            (0x02d2, 0x9f),
        ] {
            let mut sim = Simulated::default();
            let writes = sim.writes.clone();
            sim.values.insert((15, 0, 0, 0), vec![5, 1, 3, 6, 22]);
            sim.values.insert((15, 4, 0, 5), vec![0, 5, 102]);
            sim.values
                .insert((15, 2, 0, 5), vec![0, 5, 1, 0, 0, 1, 16, 8, 2]);
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let (slot, rows, _) = verified_controls(&PRODUCTS[&pid], &mut link)?;
            let allowed: Vec<_> = rows
                .into_iter()
                .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
                .collect();
            let color = Value::Effect(1, [9, 4, 3]);
            let plan = quick_lighting::Plan::build(pid, &allowed, None, Some(color))?;
            assert!(writes.borrow().is_empty());
            let mut session = Session::from_controls(link, allowed, slot);
            session.apply_quick_lighting(plan)?;
            assert_eq!(
                *writes.borrow(),
                [vec![tx, 15, 2, 0, 5, 1, 0, 0, 1, 9, 4, 3]]
            );
        }
        Ok(())
    }

    #[test]
    fn keyboard_spectrum_ignores_only_the_unused_live_backlight_palette() -> Result<()> {
        let effect = |tx, mask| Control::Effect { tx, zone: 5, mask };
        let spectrum = effect(0x1f, 1 << 3);
        let report = vec![0, 5, 3, 0, 0, 1, 17, 22, 254];
        let device = |pid, slot, bytes| {
            let mut sim = Simulated::default();
            sim.values.insert((15, 2, slot, 5), bytes);
            Link {
                pid,
                io: Box::new(sim),
            }
        };
        let mut link = device(0x028d, 0, report.clone());
        assert_eq!(spectrum.read(&mut link)?, Value::Effect(3, [0; 3]));
        assert!(effect(0x1f, 1 << 1).read(&mut link).is_err());
        assert!(effect(0x3f, 1 << 3).read(&mut link).is_err());
        // A shared keyboard protocol alone is not evidence that another
        // device can restore this effect with the unused palette removed.
        for p in PRODUCTS.values().filter(|p| {
            p.pid != 0x028d && p.family == "Keyboard" && p.controls.contains(&Control::Chroma(0x1f))
        }) {
            assert!(
                spectrum
                    .read(&mut device(p.pid, 0, report.clone()))
                    .is_err()
            );
        }
        for bytes in [
            vec![0, 5, 3, 0, 0, 1, 0, 0],
            vec![0, 5, 3, 0, 0, 2, 0, 0, 1],
            vec![0, 5, 3, 1, 0, 1, 0, 0, 1],
            vec![0, 5, 3, 0, 4, 1, 255, 0, 0],
            vec![0, 4, 3, 0, 0, 1, 0, 0, 1],
            vec![1, 5, 3, 0, 0, 1, 0, 0, 1],
        ] {
            assert!(spectrum.read(&mut device(0x028d, 0, bytes)).is_err());
        }
        let mut stored = report.clone();
        stored[0] = 1;
        assert!(spectrum.read_at(&mut device(0x028d, 1, stored), 1).is_err());
        assert!(spectrum.read(&mut device(0x0f52, 0, report)).is_err());
        Ok(())
    }

    #[test]
    fn blackwidow_can_change_startup_spectrum_to_static_without_touching_brightness() -> Result<()>
    {
        let pid = 0x028d;
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((15, 0, 0, 0), vec![5, 1, 1, 1, 18]);
        sim.values
            .insert((15, 2, 0, 5), vec![0, 5, 3, 0, 0, 1, 255, 0, 0]);
        sim.values.insert((15, 4, 0, 5), vec![0, 5, 102]);
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let allowed: Vec<_> = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        assert!(allowed.iter().any(|(_, v)| *v == Value::Effect(3, [0; 3])));
        assert!(writes.borrow().is_empty());
        let plan = quick_lighting::Plan::build(
            pid,
            &allowed,
            None,
            Some(Value::Effect(1, [0, 192, 192])),
        )?;
        let mut session = Session::from_controls(link, allowed, Some(1));
        session.apply_quick_lighting(plan)?;
        assert_eq!(
            *writes.borrow(),
            [vec![0x1f, 15, 2, 0, 5, 1, 0, 0, 1, 0, 192, 192]]
        );
        Ok(())
    }

    #[test]
    fn thunderbolt_5_startup_spectrum_is_scoped_to_the_dock() {
        let mut sim = Simulated::default();
        sim.values
            .insert((15, 2, 0, 5), vec![0, 5, 3, 0, 4, 1, 255, 0, 0]);
        let mut link = Link {
            pid: 0xf52,
            io: Box::new(sim),
        };
        let effect = |tx, mask| Control::Effect { tx, zone: 5, mask };
        let spectrum = effect(0x1f, 1 << 3);
        assert_eq!(spectrum.read(&mut link).unwrap(), Value::Effect(3, [0; 3]));
        assert!(effect(0x1f, 1 << 1).read(&mut link).is_err());
        assert!(effect(0x3f, 1 << 3).read(&mut link).is_err());
        link.pid = display::FAST;
        assert!(spectrum.read(&mut link).is_err());
    }

    #[test]
    fn thunderbolt_5_can_change_the_startup_effect_to_static() -> Result<()> {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((15, 0, 0, 0), vec![5, 1, 1, 1, 18]);
        sim.values
            .insert((15, 2, 0, 5), vec![0, 5, 3, 0, 4, 1, 255, 0, 0]);
        let mut link = Link {
            pid: 0xf52,
            io: Box::new(sim),
        };
        let allowed: Vec<_> = read_controls(&PRODUCTS[&0xf52], &mut link)
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        let plan =
            quick_lighting::Plan::build(0xf52, &allowed, None, Some(Value::Effect(1, [1, 2, 3])))?;
        let mut session = Session::from_controls(link, allowed, None);
        session.apply_quick_lighting(plan)?;
        assert_eq!(
            *writes.borrow(),
            [vec![0x1f, 15, 2, 0, 5, 1, 0, 0, 1, 1, 2, 3]]
        );
        Ok(())
    }

    #[test]
    fn physical_raptor_short_spectrum_is_scoped_to_backlight() {
        let mut sim = Simulated::default();
        sim.values.insert((15, 2, 0, 5), vec![0, 5, 3]);
        let mut link = Link {
            pid: display::FAST,
            io: Box::new(sim),
        };
        let effect = Control::Effect {
            tx: 31,
            zone: 5,
            mask: 8,
        };
        assert_eq!(effect.read(&mut link).unwrap(), Value::Effect(3, [0; 3]));
        link.pid = 0xa4;
        assert!(effect.read(&mut link).is_err());
    }

    #[test]
    fn blade_16_region_list_with_trailing_zero() {
        // Captured read-only from a Blade 16 (029F): 0F:80 declares 11 bytes,
        // the keyboard (zone 5, 6 x 16) and the lid logo (zone 4), then 00.
        let real = [
            0x05, 0x19, 0x03, 0x06, 0x10, 0x04, 0x19, 0x05, 0x01, 0x01, 0x00,
        ];
        assert_eq!(region_records(&real).unwrap(), &real[..10]);
        for padding in 1..=4 {
            let mut padded = real[..10].to_vec();
            padded.resize(10 + padding, 0);
            assert_eq!(region_records(&padded).unwrap(), &real[..10]);
            padded[9 + padding] = 1;
            assert!(region_records(&padded).is_err());
        }
        let mut sim = Simulated::default();
        sim.values.insert((15, 0, 0, 0), real.to_vec());
        let mut link = Link {
            pid: 0x29f,
            io: Box::new(sim),
        };
        assert_eq!(
            regions(&mut link, 0x1f).unwrap(),
            [5, 4].map(|zone| Control::Zone { tx: 0x1f, zone })
        );
        // Anything other than short zero padding is still rejected.
        assert!(region_records(&real[..9]).is_err());
        assert!(region_records(&[0x05, 0x19, 0x03, 0x06, 0x10, 0x04]).is_err());
        assert!(region_records(&[0; 4]).is_err());
        assert!(region_records(&[]).is_err());
    }

    #[test]
    fn dock_lighting_is_limited_to_its_own_address_and_region() {
        let mut link = fake(0xa4);
        assert!(regions(&mut link, 0x1f).is_err());
        assert_eq!(
            regions(&mut link, 0xff).unwrap(),
            [Control::Zone { tx: 0xff, zone: 10 }]
        );
        let c = Control::Brightness {
            tx: 0xff,
            extended: true,
            zone: 15,
        };
        assert!(PRODUCTS[&0xa4].controls.contains(&c));
        let mut sim = Simulated::default();
        let log = sim.writes.clone();
        // A plausible brightness value echoed from the wrong selector
        // must not authorize a saved write.
        sim.values.insert((15, 4, 1, 15), vec![0, 15, 127]);
        link.io = Box::new(sim);
        assert!(
            c.change(&mut link, Value::Brightness(127), Value::Brightness(73))
                .is_err()
        );
        assert!(log.borrow().is_empty());
    }

    #[test]
    fn battery_reports_preserve_the_keyboard_endpoint_and_validate_both_selectors() {
        struct Meter {
            tx: u8,
            receiver: Option<(u16, bool)>,
            reads: u8,
            moved: Option<u8>,
            sim: Simulated,
        }
        impl crate::link::Transport for Meter {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                self.receiver
            }
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                // Link retries an identical GET if the selector did not echo.
                if self.sim.last.as_slice() == b && self.sim.values[&key(b)].first() != Some(&0) {
                    return self.sim.send(b);
                }
                let op = [0x84, 0x80][usize::from(self.reads)];
                assert_eq!(b[1], self.tx + self.reads);
                assert_eq!(b[5..10], [2, 7, op, 0, 0]);
                self.reads += 1;
                self.sim.send(b)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                if self.moved == Some(self.reads) {
                    self.receiver = Some((crate::model::DOCK, false));
                }
                self.sim.recv()
            }
        }
        let meter = |pid, tx, receiver, moved, status, level| {
            let mut sim = Simulated::default();
            sim.values.insert((7, 4, 0, 0), status);
            sim.values.insert((7, 0, 0, 0), level);
            Link {
                pid,
                io: Box::new(Meter {
                    tx,
                    receiver,
                    reads: 0,
                    moved,
                    sim,
                }),
            }
        };
        let charging = [
            Charge::Known(false),
            Charge::Known(true),
            Charge::Failed,
            Charge::ForeignObject,
            Charge::Fast,
            Charge::FullCurrent,
            Charge::Limited,
        ];
        for (pid, interface, tx) in [
            (0x75, 0, 0),
            (0xa22, 0, 0),
            (0x23e, 2, 0),
            (0xa23, 2, 0),
            (0x2cc, 3, 0),
            (0x2c9, 2, 0x80),
            (0x2da, 2, 0x80),
        ] {
            let p = &PRODUCTS[&pid];
            let control = *p.battery_control().unwrap();
            assert_eq!(p.interface, Some(interface));
            assert_eq!(control, Control::Battery(tx));
            assert!(control.read_only());
            let link = meter(pid, tx, None, None, vec![0, 1], vec![0, 127]);
            let mut session = Session::from_controls(link, vec![], None);
            assert_eq!(
                session.battery(pid, &Default::default()).unwrap(),
                (49, Charge::Known(true))
            );
            assert!(Control::Battery(tx ^ 0x80).read(&mut fake(pid)).is_err());
            for (status, charge) in charging.into_iter().enumerate() {
                let mut link = meter(pid, tx, None, None, vec![0, status as u8], vec![0, 127]);
                assert_eq!(control.read(&mut link).unwrap(), Value::Battery(49, charge));
            }
        }
        for pid in [0x904, 0xa21, 0x2ca, 0x2ce] {
            assert_eq!(
                PRODUCTS[&pid].battery_control().copied(),
                matches!(pid, 0x2ca | 0x2ce).then_some(Control::BluetoothBattery)
            );
            assert!(Control::Battery(0).read(&mut fake(pid)).is_err());
        }
        let via = Some((crate::model::DOCK, true));
        let control = Control::Battery(0x80);
        for (status, charge) in charging.into_iter().enumerate() {
            let mut valid = meter(0x2da, 0x80, via, None, vec![0, status as u8], vec![0, 255]);
            assert_eq!(
                control.read(&mut valid).unwrap(),
                Value::Battery(100, charge)
            );
        }
        for (pid, tx, route) in [
            (0x2cc, 0, via),
            (0x2c9, 0x80, Some((crate::pairing::DOCK_PRO, false))),
        ] {
            let mut invalid = meter(pid, tx, route, None, vec![0, 0], vec![0, 255]);
            assert!(Control::Battery(tx).read(&mut invalid).is_err());
        }
        // Link rejects mismatched selectors before decoding. The level
        // still needs its own complete, correctly addressed reply.
        for status in [vec![1, 0], vec![1, 2], vec![1, 3], vec![0, 7], vec![0]] {
            let mut partial = meter(0x2c9, 0x80, via, None, status, vec![0, 80]);
            assert_eq!(
                control.read(&mut partial).unwrap(),
                Value::Battery(31, Charge::Unavailable)
            );
        }
        for (status, level, moved) in [
            (vec![0, 1], vec![1, 80], None),
            (vec![0, 1], vec![0], None),
            (vec![0, 1], vec![0, 80], Some(1)),
            (vec![0, 1], vec![0, 80], Some(2)),
        ] {
            let mut invalid = meter(0x2c9, 0x80, via, moved, status, level);
            assert!(control.read(&mut invalid).is_err());
        }
    }

    #[test]
    fn level_only_mice_never_request_charging_status() {
        struct LevelOnly {
            expected_tx: u8,
            device: Simulated,
        }
        impl crate::link::Transport for LevelOnly {
            fn send(&mut self, b: &[u8; 90]) -> Result<()> {
                assert_eq!(b[1], self.expected_tx);
                assert_eq!(b[5..8], [2, 7, 0x80]);
                self.device.send(b)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.device.recv()
            }
        }
        for pid in [0x62, 0x83, 0x94, 0x9c, 0xb4, 0xb8, 0xb9, 0xd3, 0xd4, 0xe0] {
            let expected_tx = if pid == 0x83 { 0xff } else { 0x1f };
            let c = Control::Battery(expected_tx);
            assert!(PRODUCTS[&pid].controls.contains(&c));
            let mut link = Link {
                pid,
                io: Box::new(LevelOnly {
                    expected_tx,
                    device: Simulated::default(),
                }),
            };
            assert_eq!(
                c.read(&mut link).unwrap(),
                Value::Battery(100, Charge::LevelOnly)
            );
        }
    }

    #[test]
    fn polling_choices_match_the_captured_mouse_panels() {
        for p in PRODUCTS
            .values()
            .filter(|p| p.family == "Mouse" && p.variant == "Main")
        {
            let Some(control) = p.controls.iter().find(|c| !c.rates_for(p.pid).is_empty()) else {
                continue;
            };
            let fields = crate::panels::for_tab(p.model, "Performance")
                .iter()
                .flat_map(|panel| &panel.fields);
            for field in fields {
                if field.label == "Smart Polling Rate Switcher" {
                    assert!(p.switching(), "{:04x}", p.pid);
                }
                if field.label == "Polling Rate" && field.kind == "choice" {
                    let expected = field
                        .options
                        .iter()
                        .map(|s| s.parse::<u16>().unwrap())
                        .collect::<Vec<_>>();
                    assert_eq!(control.rates_for(p.pid), expected, "{:04x}", p.pid);
                }
            }
        }
        for pid in [0x62, 0xc7, 0xc8, 0xd0, 0xd1] {
            let mut link = fake(pid);
            let control = Control::Polling(0x1f);
            assert!(PRODUCTS[&pid].controls.contains(&control));
            control
                .change(&mut link, Value::Polling(1000), Value::Polling(250))
                .unwrap();
            assert_eq!(control.read(&mut link).unwrap(), Value::Polling(250));
        }
        for pid in [0x6e, 0x71, 0x62] {
            let mut link = fake(pid);
            let control = PRODUCTS[&pid]
                .controls
                .iter()
                .find(|c| matches!(c, Control::Polling(_)))
                .unwrap();
            assert!(
                control
                    .change(&mut link, Value::Polling(1000), Value::Polling(125))
                    .is_err()
            );
        }
    }
    #[test]
    fn profile_polling_binds_the_onboard_slot_and_rejects_changes() {
        for (pid, address) in [(0xa7, 0x1f), (0xa8, 0x1f), (0x75, 0)] {
            let product = &PRODUCTS[&pid];
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![3]);
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let (control, old) = read_controls(product, &mut link)
                .into_iter()
                .find(|(c, _)| matches!(c, Control::ProfilePolling(_)))
                .unwrap();
            let old = old.unwrap();
            control.change(&mut link, old, Value::Polling(500)).unwrap();
            assert_eq!(*writes.borrow(), [vec![address, 0, 0x0e, 3, 2]]);
            // Same starting rate but a different active slot must not pass.
            let changed = Simulated::default();
            let writes = changed.writes.clone();
            link.io = Box::new(changed);
            assert!(control.change(&mut link, old, Value::Polling(500)).is_err());
            assert!(writes.borrow().is_empty());
        }
    }
    #[test]
    fn changing_connection_or_profile_cannot_redirect_a_switch() {
        let pid = 0xcc;
        let mut link = fake(pid);
        let readings = read_controls(&PRODUCTS[&pid], &mut link)
            .into_iter()
            .filter_map(|(c, r)| r.ok().map(|v| (c, v)))
            .collect();
        let slot = onboard::baseline(&mut link).unwrap();
        let mut session = Session::from_controls(link, readings, slot);
        let rule = polling::Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let mut policy = polling::Switcher::start(&mut session, rule).unwrap();
        for (new_pid, slot) in [(0xcd, 1), (pid, 3)] {
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![slot]);
            let log = sim.writes.clone();
            session.0.as_mut().unwrap().0 = Link {
                pid: new_pid,
                io: Box::new(sim),
            };
            assert!(policy.update(&mut session, Some(true)).is_err());
            assert!(log.borrow().is_empty());
        }
        assert_ne!(polling::preference(0xcc), polling::preference(0xcd));
    }
    #[test]
    fn standard_switcher_restores_only_the_original_profile() {
        for pid in [0xc0, 0xcc, 0xcd, 0xd6, 0xd7, 0xde, 0xdf, 0xb00a, 0xb00b] {
            let p = &PRODUCTS[&pid];
            let mut link = fake(pid);
            let readings = read_controls(p, &mut link)
                .into_iter()
                .filter_map(|(c, value)| value.ok().map(|v| (c, v)))
                .collect();
            let slot = onboard::baseline(&mut link).unwrap();
            let mut session = Session::from_controls(link, readings, slot);
            let rule = polling::Rule {
                pid,
                desktop: 1000,
                fullscreen: 500,
            };
            let mut policy = polling::Switcher::start(&mut session, rule).unwrap();
            assert_eq!(policy.update(&mut session, Some(true)).unwrap(), Some(500));
            assert_eq!(policy.update(&mut session, None).unwrap(), Some(1000));
        }
    }
    #[test]
    fn identical_live_values_do_not_authorize_a_different_slot() {
        // Neither of these uses the slot number in its SET report. Changing
        // the physical slot must invalidate a prior read even at equal rates.
        let mut link = fake(0x91);
        let control = PRODUCTS[&link.pid]
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::FastPolling { .. }))
            .unwrap();
        let slot = onboard::baseline(&mut link).unwrap();
        assert_eq!(slot, Some(1));
        let mut session = Session::from_controls(link, vec![(control, Value::Polling(1000))], slot);
        let mut policy = polling::Switcher::start(
            &mut session,
            polling::Rule {
                pid: 0x91,
                desktop: 1000,
                fullscreen: 500,
            },
        )
        .unwrap();
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![2]);
        let writes = sim.writes.clone();
        session.0.as_mut().unwrap().0.io = Box::new(sim);
        assert!(policy.update(&mut session, Some(true)).is_err());
        assert!(writes.borrow().is_empty());

        let actual = vec![
            (Control::Zone { tx: 0x1f, zone: 4 }, Value::Brightness(127)),
            (Control::Zone { tx: 0x1f, zone: 5 }, Value::Brightness(127)),
        ];
        let plan = quick_lighting::Plan::build(0xa7, &actual, Some(40), None).unwrap();
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![2]);
        let writes = sim.writes.clone();
        let link = Link {
            pid: 0xa7,
            io: Box::new(sim),
        };
        let mut session = Session::from_controls(link, actual, Some(1));
        assert!(session.apply_quick_lighting(plan).is_err());
        assert!(writes.borrow().is_empty());
    }
    #[test]
    fn smart_polling_uses_selector_zero_and_yields_to_external_changes() {
        let (p, c) = PRODUCTS
            .values()
            .filter(|p| p.native_switching())
            .find_map(|p| {
                p.controls
                    .iter()
                    .copied()
                    .find(|c| {
                        matches!(
                            c,
                            Control::FastPolling {
                                store_tx: Some(_),
                                ..
                            }
                        )
                    })
                    .map(|c| (p, c))
            })
            .unwrap();
        let fake = Simulated::default();
        let log = fake.writes.clone();
        let mut session = Session::from_controls(
            Link {
                pid: p.pid,
                io: Box::new(fake),
            },
            vec![(c, Value::Polling(1000))],
            onboard::spec(p.pid).filter(|s| s.slots > 1).map(|_| 1),
        );
        let rule = polling::Rule {
            pid: p.pid,
            desktop: 1000,
            fullscreen: 500,
        };
        for invalid in [
            polling::Rule { pid: 0, ..rule },
            polling::Rule {
                desktop: 125,
                ..rule
            },
            polling::Rule {
                fullscreen: 42,
                ..rule
            },
        ] {
            assert!(polling::Switcher::start(&mut session, invalid).is_err());
        }
        let mut policy = polling::Switcher::start(&mut session, rule).unwrap();
        assert_eq!(policy.update(&mut session, Some(false)).unwrap(), None);
        assert_eq!(policy.update(&mut session, Some(true)).unwrap(), Some(500));
        assert_eq!(policy.update(&mut session, Some(true)).unwrap(), None);
        assert_eq!(policy.update(&mut session, None).unwrap(), Some(1000));
        assert_eq!(policy.update(&mut session, None).unwrap(), None);
        assert_eq!(policy.update(&mut session, Some(true)).unwrap(), Some(500));
        assert_eq!(
            policy.update(&mut session, Some(false)).unwrap(),
            Some(1000)
        );
        assert_eq!(log.borrow().len(), 4);
        assert!(log.borrow().iter().all(|p| p[1..4] == [0, 0x40, 0]));
        session
            .0
            .as_mut()
            .unwrap()
            .0
            .request(0x1f, 0, 0x40, 2, &[0, 64])
            .unwrap();
        assert!(policy.update(&mut session, Some(true)).is_err());
        assert_eq!(log.borrow().len(), 5);
    }
    #[test]
    fn manual_mat_level_preserves_automatic_mode_and_rejects_foreign_calibrations() -> Result<()> {
        let sim = Simulated::default();
        let log = sim.writes.clone();
        let mut l = Link {
            pid: 0xb9,
            io: Box::new(sim),
        };
        let c = Control::SurfaceTracking;
        let state = Value::SurfaceTracking;
        assert_eq!(c.read(&mut l)?, state(None));
        assert!(c.change(&mut l, state(None), state(Some(11))).is_err());
        c.change(&mut l, state(None), state(Some(4)))?;
        c.change(&mut l, state(Some(4)), state(Some(1)))?;
        c.change(&mut l, state(Some(1)), state(None))?;
        assert_eq!(
            log.borrow().as_slice(),
            &[
                vec![31, 11, 3, 1, 4, 1],
                vec![31, 11, 5, 1, 4, 4, 0, 0, 0, 0, 0, 0, 0],
                vec![31, 11, 5, 1, 4, 1, 0, 0, 0, 0, 0, 0, 0],
                vec![31, 11, 3, 1, 4, 0]
            ]
        );
        for data in [
            vec![0, 4, 1, 0, 0, 0, 0, 0, 0, 0],
            vec![1, 4, 3, 1, 0, 0, 0, 0, 0, 0],
            vec![1, 4, 11, 0, 0, 0, 0, 0, 0, 0],
        ] {
            let mut sim = Simulated::default();
            let log = sim.writes.clone();
            sim.values.insert((11, 5, 0, 0), data);
            let mut l = Link {
                pid: 0xb9,
                io: Box::new(sim),
            };
            assert!(c.change(&mut l, state(None), state(Some(1))).is_err());
            assert!(log.borrow().is_empty());
        }
        Ok(())
    }

    #[test]
    fn receiver_indicators_and_link_quality_belong_to_the_original_radio() -> Result<()> {
        use Control::{ReceiverLeds as Leds, ReceiverQuality as Quality};
        for (&pid, product) in &*PRODUCTS {
            let triple = matches!(pid, 0xbf | 0xe6 | 0xf0 | 0xb005);
            assert_eq!(product.controls.contains(&Leds), triple);
            assert_eq!(product.controls.contains(&Quality), triple);
            for &c in product
                .controls
                .iter()
                .filter(|c| c.original_receiver_only())
            {
                let sim = Simulated {
                    receiver: Some((crate::model::DOCK, false)),
                    ..Default::default()
                };
                let writes = sim.writes.clone();
                let mut l = Link {
                    pid,
                    io: Box::new(sim),
                };
                let _ = read_controls_with(product, &mut l, |field, _| {
                    assert!(!field.original_receiver_only());
                    bail!("skip unrelated control")
                });
                assert!(c.read(&mut l).is_err());
                assert!(
                    c.change(
                        &mut l,
                        Value::ReceiverLeds([1, 2, 3]),
                        Value::ReceiverLeds([0, 2, 3])
                    )
                    .is_err()
                );
                assert!(writes.borrow().is_empty());
            }
            if !triple {
                continue;
            }
            let sim = Simulated::default();
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let mut modes = [1, 2, 3];
            for i in 0..3 {
                let old = Value::ReceiverLeds(modes);
                assert_eq!(Leds.read(&mut l)?, old);
                modes[i] = [2, 0, 4][i];
                Leds.change(&mut l, old, Value::ReceiverLeds(modes))?;
                assert_eq!(
                    writes.borrow()[i],
                    [0x1f, 7, 0x15, modes[0], modes[1], modes[2]]
                );
            }
            assert!(
                Leds.change(
                    &mut l,
                    Value::ReceiverLeds([1, 2, 3]),
                    Value::ReceiverLeds([0; 3])
                )
                .is_err()
            );
            assert_eq!(Quality.read(&mut l)?, Value::ReceiverQuality(4));
            assert!(Quality.read_only());
            assert!(
                Quality
                    .change(&mut l, Value::ReceiverQuality(4), Value::ReceiverQuality(2))
                    .is_err()
            );
            assert_eq!(writes.borrow().len(), 3);
        }
        for q in [0, 1, 2, 3, 4, 5, 255] {
            let mut sim = Simulated::default();
            sim.values.insert((7, 0x16, 0, 0), vec![q]);
            let mut session = Session(
                Some((
                    Link {
                        pid: 0xe6,
                        io: Box::new(sim),
                    },
                    vec![],
                )),
                None,
                None,
                None,
            );
            assert_eq!(session.receiver_quality(0xf0), None);
            assert_eq!(
                session.receiver_quality(0xe6),
                (1..=4).contains(&q).then_some(q)
            );
        }
        Ok(())
    }

    #[test]
    fn writes_use_the_exact_selector_for_each_model() {
        let check = |pid, control: Control, new, expected: &[&[u8]]| {
            assert!(PRODUCTS[&pid].controls.contains(&control));
            let sim = Simulated::default();
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let old = control.read(&mut l).unwrap();
            control.change(&mut l, old, new).unwrap();
            assert_eq!(writes.borrow().as_slice(), expected);
        };
        for pid in [0xb8, 0xe0] {
            for kind in [
                power::Chemistry::NickelMetalHydride,
                power::Chemistry::Lithium,
            ] {
                check(
                    pid,
                    Control::DischargeCurve,
                    Value::Chemistry(kind),
                    &[&[31, 7, 0x14, kind as u8]],
                );
            }
        }
        check(
            0xc3,
            Control::Indicator(255),
            Value::Indicator(2),
            &[&[255, 7, 0x10, 2]],
        );
        for pid in [0x75, 0xa22] {
            check(
                pid,
                Control::Threshold(0),
                Value::Threshold(power::threshold_raw(pid, 25).unwrap()),
                &[&[0, 7, 1, power::threshold_raw(pid, 25).unwrap()]],
            );
        }
        for (pid, tx) in [(0x68, 31), (0x69, 0)] {
            for z in [22, 23] {
                check(
                    pid,
                    Control::FluxIndicator(z),
                    Value::Toggle(true),
                    &[&[tx, 15, 4, 1, z, 255]],
                );
            }
            check(
                pid,
                Control::FluxColor,
                Value::Effect(1, [255, 192, 0]),
                &[&[tx, 15, 2, 0, 22, 1, 0, 0, 1, 255, 192, 0]],
            );
        }
        for p in PRODUCTS.values() {
            for &control in &p.controls {
                if let Control::Handedness(tx) = control {
                    check(p.pid, control, Value::Toggle(true), &[&[tx, 0, 0x33, 1]]);
                }
            }
        }
        for pid in [0x46, 0x63, 0x69, 0x74, 0x93, 0xa22] {
            check(
                pid,
                Control::Polling(0),
                Value::Polling(125),
                &[&[0, 0, 5, 8]],
            );
        }
        check(
            0xea,
            Control::ProfilePolling(polling::Profile::new(0xeb, 0x1f).unwrap()),
            Value::Polling(125),
            &[&[0x1f, 0, 14, 1, 8]],
        );
        check(
            0x28e,
            Control::Brightness {
                tx: 0x1f,
                extended: false,
                zone: 5,
            },
            Value::Brightness(90),
            &[&[0x1f, 3, 3, 1, 5, 90]],
        );
        check(
            0x250,
            Control::Brightness {
                tx: 0x1f,
                extended: true,
                zone: 0,
            },
            Value::Brightness(90),
            &[&[0x1f, 15, 4, 1, 0, 90]],
        );
        for (pid, tx) in [(708, 0x1f), (706, 0x9f), (717, 0x1f), (730, 0x9f)] {
            check(
                pid,
                Control::FunctionRow { selector: None, tx },
                Value::Toggle(true),
                &[&[tx, 2, 0x28, 1]],
            );
        }
        for pid in [709, 710, 711, 736, 737] {
            let slot = u8::from(pid >= 736);
            check(
                pid,
                Control::FunctionRow {
                    selector: Some(slot),
                    tx: 0xff,
                },
                Value::Toggle(false),
                &[&[0xff, 2, 6, slot, 1]],
            );
            if pid != 709 {
                check(
                    pid,
                    Control::BladeGame,
                    Value::Toggle(true),
                    &[&[0xff, 0, 8, 1, 0, 0, 0]],
                );
            }
        }
        check(
            0x2d1,
            Control::GameMode { live: true },
            Value::Toggle(true),
            &[&[0x1f, 3, 0, 0, 8, 1]],
        );
        check(
            0x207,
            Control::ProfileLed { number: 1, led: 14 },
            Value::Toggle(true),
            &[&[0xff, 3, 0, 1, 14, 1]],
        );
        check(
            0x22b,
            Control::ProfileLed { number: 1, led: 12 },
            Value::Toggle(true),
            &[&[0xff, 3, 0, 1, 12, 1]],
        );
        check(
            0x26b,
            Control::SwitchOptimization,
            Value::SwitchOptimization(true),
            &[&[0x1f, 2, 2, 0, 0, 0, 0], &[0x1f, 2, 0x15, 1, 0, 0, 0, 0]],
        );
        check(
            0xbf,
            Control::ReceiverLeds,
            Value::ReceiverLeds([0, 2, 4]),
            &[&[0x1f, 7, 0x15, 0, 2, 4]],
        );
        check(
            0x59,
            Control::Brightness {
                tx: 0x3f,
                extended: true,
                zone: 17,
            },
            Value::Brightness(132),
            &[&[0x3f, 15, 4, 1, 17, 132]],
        );
        check(
            0x99,
            Control::Brightness {
                tx: 0x1f,
                extended: true,
                zone: 0,
            },
            Value::Brightness(201),
            &[&[0x1f, 15, 4, 1, 0, 201]],
        );
        check(
            0xa7,
            Control::Brightness {
                tx: 0x1f,
                extended: true,
                zone: 4,
            },
            Value::Brightness(14),
            &[&[0x1f, 15, 4, 1, 4, 14]],
        );
        check(
            0x257,
            Control::GameMode { live: false },
            Value::Toggle(true),
            &[&[0xff, 3, 0, 1, 8, 1]],
        );
        check(
            0x26b,
            Control::GameMode { live: true },
            Value::Toggle(true),
            &[&[0x1f, 3, 0, 0, 8, 1]],
        );
        check(
            0x20f,
            Control::BladeLogo { inverted: true },
            Value::Toggle(false),
            &[&[0xff, 3, 0, 1, 4, 1]],
        );
        check(
            0x2e0,
            Control::BladeBrightness,
            Value::Brightness(255),
            &[&[0x1f, 3, 3, 1, 5, 255]],
        );
        check(
            0x20f,
            Control::BladeBrightness,
            Value::Brightness(255),
            &[&[0xff, 14, 4, 1, 255]],
        );
        check(
            0x99,
            Control::FreeSpin,
            Value::Toggle(true),
            &[&[0x1f, 2, 0x14, 1, 1]],
        );
        check(
            0x99,
            Control::Acceleration,
            Value::Toggle(true),
            &[&[0x1f, 2, 0x16, 1, 1]],
        );
        check(
            0x99,
            Control::SmartReel,
            Value::Toggle(true),
            &[&[0x1f, 2, 0x17, 1, 1]],
        );
        check(
            0xaa,
            Control::Sleep(0x1f),
            Value::Sleep(900),
            &[&[0x1f, 7, 3, 3, 132]],
        );
        check(
            0xaa,
            Control::Threshold(0xff),
            Value::Threshold(64),
            &[&[0xff, 7, 1, 64]],
        );
        check(
            0xa8,
            Control::Threshold(0x1f),
            Value::Threshold(255),
            &[&[0x1f, 7, 1, 255]],
        );
        check(
            0xb4,
            Control::Threshold(0x1f),
            Value::Threshold(77),
            &[&[0xff, 7, 1, 77]],
        );
        for pid in [0x86, 0x88] {
            check(
                pid,
                Control::Polling(0xff),
                Value::Polling(500),
                &[&[0x1f, 0, 5, 2]],
            );
        }
        check(
            0xc8,
            Control::Sleep(0x1f),
            Value::Sleep(15),
            &[&[0x1f, 7, 3, 0, 15]],
        );
        check(
            0xf1f,
            Control::Brightness {
                tx: 0x3f,
                extended: true,
                zone: 31,
            },
            Value::Brightness(12),
            &[&[0x3f, 15, 4, 1, 31, 12]],
        );
        check(
            0x91,
            Control::FastPolling {
                tx: 0x1f,
                max: 8000,
                store_tx: Some(0xff),
                query: polling::Query::Standard,
            },
            Value::Polling(4000),
            &[&[0x1f, 0, 0x40, 0, 2], &[0xff, 0, 0x40, 1, 2]],
        );
        check(
            0x2d5,
            Control::FastPolling {
                tx: 0x9f,
                max: 4000,
                store_tx: None,
                query: polling::Query::Standard,
            },
            Value::Polling(250),
            &[&[0x9f, 0, 0x40, 1, 32]],
        );
    }

    #[test]
    fn mechanical_switch_timings_use_their_own_reports_without_optical_storage() -> Result<()> {
        let c = Control::SwitchOptimization;
        for (pid, tx) in [
            (0x2cc, 0x1f),
            (0x2c9, 0x9f),
            (0x2d2, 0x9f),
            (0x2d4, 0x1f),
            (0x2d5, 0x9f),
            (0x2d7, 0x1f),
            (0x2e3, 0x1f),
        ] {
            assert!(PRODUCTS[&pid].controls.contains(&c));
            let sim = Simulated::default();
            let log = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let gaming = Value::SwitchOptimization(true);
            let typing = Value::SwitchOptimization(false);
            assert_eq!(c.read(&mut l)?, gaming);
            c.change(&mut l, gaming, typing)?;
            c.change(&mut l, typing, gaming)?;
            assert_eq!(
                *log.borrow(),
                [vec![tx, 2, 2, 1, 20, 25, 40], vec![tx, 2, 2, 0, 20, 0, 40]]
            );
            let mut sim = Simulated::default();
            sim.values.insert((2, 2, 0, 0), vec![0; 4]);
            let log = sim.writes.clone();
            l.io = Box::new(sim);
            assert!(c.change(&mut l, gaming, typing).is_err());
            assert!(log.borrow().is_empty());
        }
        Ok(())
    }

    #[test]
    fn keyboard_polling_preserves_the_live_selector_when_storing_in_slot() -> Result<()> {
        let mut seen = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| matches!(p.family, "Keyboard" | "Keypad"))
        {
            let Some(&c) = p
                .controls
                .iter()
                .find(|c| matches!(c, Control::FastPolling { .. }))
            else {
                continue;
            };
            assert_eq!(polling::request_size(p.pid), 2);
            assert!(polling::profile_keyboard(p.pid), "{:04x}", p.pid);
            let slot = onboard::spec(p.pid).map_or(1, |s| s.slots);
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![slot]);
            let log = sim.writes.clone();
            let mut l = Link {
                pid: p.pid,
                io: Box::new(sim),
            };
            c.change(&mut l, Value::Polling(1000), Value::Polling(500))?;
            assert_eq!(c.read(&mut l)?, Value::Polling(500));
            assert_eq!(c.read_at(&mut l, 0)?, Value::Polling(1000));
            assert_eq!(log.borrow()[0][1..], [0, 0x40, slot, 16]);
            seen += 1;
        }
        assert!(seen >= 20);
        Ok(())
    }

    #[test]
    fn blackwidow_keeps_wired_and_receiver_rates_separate() {
        for (wired, rx) in [
            (0x2cc, 0x2c9),
            (0x2d4, 0x2d2),
            (0x2d7, 0x2d5),
            (0x2b3, 0x2b4),
        ] {
            for (pid, limit) in [(wired, 1000), (rx, 4000)] {
                let control = PRODUCTS[&pid]
                    .controls
                    .iter()
                    .find(|c| matches!(c, Control::FastPolling { .. } | Control::ProfilePolling(_)))
                    .unwrap();
                assert_eq!(control.rates_for(pid).last(), Some(&limit));
                assert!(!control.rates_for(pid).contains(&8000));
                if pid == rx && pid != 0x2b4 {
                    let dock = crate::model::DOCK;
                    assert_eq!(polling::limit(pid, None, false), 1000);
                    assert_eq!(polling::limit(pid, Some(dock), true), 1000);
                    assert!(polling::limit(pid, Some(dock), false) >= 4000);
                }
            }
        }
    }
    #[test]
    fn typing_timings_are_stored_only_after_live_verification() {
        for ignore_write in [true, false] {
            let mut sim = Simulated {
                ignore_write,
                ..Default::default()
            };
            sim.values.insert((2, 2, 0, 0), vec![0; 4]);
            let writes = sim.writes.clone();
            let mut l = Link {
                pid: 0x26c,
                io: Box::new(sim),
            };
            let c = Control::SwitchOptimization;
            let result = c.change(
                &mut l,
                Value::SwitchOptimization(true),
                Value::SwitchOptimization(false),
            );
            assert_eq!(result.is_err(), ignore_write);
            let mut commands = vec![vec![0x1f, 2, 2, 0, 20, 0, 40]];
            if !ignore_write {
                commands.push(vec![0x1f, 2, 0x15, 1, 0, 20, 0, 40]);
            }
            assert_eq!(*writes.borrow(), commands);
        }
    }

    fn fans() -> Simulated {
        let mut sim = Simulated::default();
        sim.values
            .insert((0, 0x35, 0, 0), vec![0, 8, 1, 1, 1, 1, 1, 1, 1, 1]);
        for sensor in 5..=12 {
            sim.values.insert((13, 2, 1, sensor), vec![1, sensor, 6, 0]);
            sim.values.insert((13, 13, 1, sensor), vec![1, sensor, 52]);
            sim.values
                .insert((13, 1, 1, sensor), vec![1, sensor, 0, 40, 4, sensor]);
        }
        sim
    }
    #[test]
    fn pwm_reports_are_port_specific_and_read_only() {
        let pid = 0xf3c;
        let sim = fans();
        let writes = sim.writes.clone();
        let mut l = Link {
            pid,
            io: Box::new(sim),
        };
        let controls = read_controls(&PRODUCTS[&pid], &mut l);
        assert_eq!(controls.len(), 16);
        for (offset, (c, value)) in controls.into_iter().take(8).enumerate() {
            let old = value.unwrap();
            assert_eq!(old, Value::FanSpeed(1029 + offset as u16));
            assert!(c.change(&mut l, old, Value::FanSpeed(999)).is_err());
        }
        assert!(fan_speed(&mut l, 9, &[1; 8]).is_err());
        assert!(fan_speed(&mut l, 2, &[1, 0, 2]).is_err());
        assert!(fan_speed(&mut l, 3, &[1, 0, 2]).is_err());
        assert!(writes.borrow().is_empty());
    }

    #[test]
    fn reject_malformed_values_and_skip_storage_after_unverified_live_write() {
        let fast = Control::FastPolling {
            tx: 0x1f,
            max: 8000,
            store_tx: Some(0xff),
            query: polling::Query::Standard,
        };
        let mut sim = Simulated::default();
        sim.values.insert((7, 1, 0, 0), vec![64]);
        sim.values.insert((7, 0x15, 0, 0), vec![2, 3, 5]);
        sim.values.insert((2, 2, 0, 0), vec![0, 20, 0, 0]);
        sim.values.insert((7, 3, 0, 0), vec![0, 59]);
        sim.values.insert((3, 0, 1, 8), vec![1, 8, 2]);
        sim.values.insert((0, 0x40, 0, 0), vec![0]);
        sim.values.insert((0, 0x0e, 1, 0), vec![0, 1]);
        let writes = sim.writes.clone();
        let mut l = Link {
            pid: 0x91,
            io: Box::new(sim),
        };
        l.pid = 0xbf;
        assert!(Control::ReceiverLeds.read(&mut l).is_err());
        l.pid = 0x91;
        for control in [
            Control::SwitchOptimization,
            Control::Threshold(0xff),
            Control::Sleep(0x1f),
            Control::GameMode { live: false },
            Control::ProfilePolling(polling::Profile::new(0xeb, 0x1f).unwrap()),
            fast,
        ] {
            assert!(control.read(&mut l).is_err());
        }
        assert!(writes.borrow().is_empty());
        let sim = Simulated {
            ignore_write: true,
            ..Default::default()
        };
        let writes = sim.writes.clone();
        l.io = Box::new(sim);
        for (control, invalid) in [
            (Control::Sleep(0x1f), Value::Sleep(901)),
            (Control::Threshold(0xff), Value::Threshold(11)),
            (fast, Value::Polling(250)),
        ] {
            let old = control.read(&mut l).unwrap();
            assert!(control.change(&mut l, old, invalid).is_err());
        }
        let single = Control::Indicator(0xff);
        assert!(single.read(&mut l).is_err());
        l.pid = 0xb3;
        let old = single.read(&mut l).unwrap();
        assert!(single.change(&mut l, old, Value::Indicator(0)).is_err());
        assert!(writes.borrow().is_empty());
        l.pid = 0x91;
        assert!(
            fast.change(&mut l, Value::Polling(1000), Value::Polling(8000))
                .is_err()
        );
        assert_eq!(*writes.borrow(), vec![vec![0x1f, 0, 0x40, 0, 1]]);
    }
    #[test]
    fn headset_assignments_check_the_active_field_and_preserve_neighbors() -> Result<()> {
        use headset::Setting::*;
        let mut routes = 0;
        for p in PRODUCTS.values() {
            let controls: Vec<_> = p
                .controls
                .iter()
                .copied()
                .filter(|s| matches!(s, Control::Headset(_)))
                .collect();
            if controls.is_empty() {
                continue;
            }
            routes += 1;
            let mut l = fake(p.pid);
            for &c in &controls {
                let Control::Headset(s) = c else {
                    unreachable!()
                };
                let old = c.read(&mut l)?;
                let other: Vec<_> = controls
                    .iter()
                    .filter(|&&k| k != c)
                    .map(|&k| Ok((k, k.read(&mut l)?)))
                    .collect::<Result<_>>()?;
                assert!(c.change(&mut l, old, Value::Headset(s, 600)).is_err());
                let new = Value::Headset(
                    s,
                    match s {
                        Button => 1,
                        Roller => 47,
                        Single | Double | Hold => 255,
                        Dial => 18,
                        Cycle => 1,
                    },
                );
                c.change(&mut l, old, new)?;
                assert!(c.change(&mut l, old, new).is_err());
                for (k, v) in other {
                    assert_eq!(k.read(&mut l)?, v);
                }
                c.change(&mut l, new, old)?;
            }
        }
        assert_eq!(routes, 19);
        let mut l = fake(0x568);
        let dial = Control::Headset(Dial);
        let cycle = Control::Headset(Cycle);
        assert!(
            cycle
                .change(&mut l, Cycle.initial(), Value::Headset(Cycle, 2))
                .is_err()
        );
        cycle.change(&mut l, Cycle.initial(), Value::Headset(Cycle, 1))?;
        assert!(
            dial.change(&mut l, Dial.initial(), Value::Headset(Dial, 16))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn recalling_custom_speaker_eq_confirms_a_selector_not_a_curve_upload() -> Result<()> {
        use speakers::Curve;
        let control = Control::PlaybackEq;
        for pid in [0x570, 0x5a2, 0xf66] {
            let mut sim = speaker();
            sim.values
                .insert((8, 4, 0, 0), vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let change = Change {
                pid,
                control,
                previous: control.read(&mut link)?,
                next: Value::SpeakerEq(Curve::RecallCustom),
            };
            control.change(&mut link, change.previous, change.next)?;
            let rows = vec![(control, Ok(control.read(&mut link)?))];
            assert_eq!(writes.borrow().as_slice(), [vec![31, 8, 2, 0, 16]]);
            assert_eq!(change.readback(&rows), Readback::Confirmed, "{pid:04X}");
            assert!(matches!(
                change.readback(&vec![(control, Ok(change.previous))]),
                Readback::Different { .. }
            ));
            let upload = Change {
                next: Value::SpeakerEq(Curve::Custom([0; 10])),
                ..change
            };
            assert!(matches!(upload.readback(&rows), Readback::Different { .. }));
        }
        Ok(())
    }

    #[test]
    fn speaker_changes_guard_profile_preset_band_range_and_readback() -> Result<()> {
        use speakers::Curve;
        for pid in [0x570, 0x5a2, 0xf66] {
            let c = Control::PlaybackEq;
            assert!(PRODUCTS[&pid].controls.contains(&c));
            let sim = speaker();
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let original = c.read(&mut l)?;
            assert_eq!(original, Value::SpeakerEq(Curve::Game));
            let mut next = [-7; 10];
            next[0] = 60;
            next[9] = -60;
            let edit = Value::SpeakerEq(Curve::Custom(next));
            assert!(
                c.change(&mut l, original, Value::SpeakerEq(Curve::Custom([61; 10])))
                    .is_err()
            );
            assert!(writes.borrow().is_empty());
            c.change(&mut l, original, edit)?;
            assert_eq!(&writes.borrow()[0], &[31, 8, 2, 0, 16]);
            assert_eq!(
                &writes.borrow()[1],
                &[31, 8, 4, 0, 60, 249, 249, 249, 249, 249, 249, 249, 249, 196]
            );
            assert!(c.change(&mut l, original, edit).is_err());
            assert_eq!(writes.borrow().len(), 2);
            c.change(&mut l, edit, Value::SpeakerEq(Curve::Music))?;
            assert_eq!(&writes.borrow()[2], &[31, 8, 2, 0, 2]);
            use speakers::presets::{Action, Choice, Speaker};
            let action = Action {
                target: Speaker { pid, key: [1; 32] },
                choice: Choice::Down,
            };
            assert_eq!(action.switch(&mut l)?, edit);
            assert_eq!(&writes.borrow()[3..], &[vec![31, 8, 2, 0, 16]]);
            let mut sim = speaker();
            sim.values.insert((8, 4, 0, 0), vec![0; 10]);
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            assert!(c.change(&mut l, original, edit).is_err());
            assert_eq!(
                writes.borrow().as_slice(),
                [vec![31, 8, 2, 0, 16], vec![31, 8, 2, 0, 1]]
            );
            let mut sim = speaker();
            sim.values.insert((8, 2, 0, 0), vec![1, 1]);
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            assert!(c.change(&mut l, original, edit).is_err());
            assert!(writes.borrow().is_empty());
        }
        for pid in [0x532, 0x548, 0x55a, 0x55c, 0x5a3] {
            let c = Control::Subwoofer;
            assert!(PRODUCTS[&pid].controls.contains(&c));
            let mut l = fake(pid);
            let old = c.read(&mut l)?;
            assert!(c.change(&mut l, old, Value::Subwoofer(8)).is_err());
            c.change(&mut l, old, Value::Subwoofer(7))?;
            assert_eq!(
                Control::PlaybackEq.read(&mut l).is_ok(),
                matches!(pid, 0x548 | 0x55a | 0x55c)
            );
        }
        Ok(())
    }
    #[test]
    fn first_edit_of_fixed_eq_verifies_custom_then_transfers_the_curve() -> Result<()> {
        for pid in [0x5a4, 0x5b6] {
            let sim = headset();
            let writes = sim.writes.clone();
            let mut l = Link {
                pid,
                io: Box::new(sim),
            };
            let c = Control::PlaybackEq;
            let old = c.read(&mut l)?;
            let mut gains = [0; 10];
            gains[3] = -4;
            let desired = Value::HeadphoneEq(valkyrie::Bank::named(pid, "Custom", gains).unwrap());
            c.change(&mut l, old, desired)?;
            assert_eq!(c.read(&mut l)?, desired);
            assert_eq!(writes.borrow().len(), 2);
            assert_eq!(writes.borrow()[0], [31, 24, 0, 0, 1, 0, 31]);
            assert_eq!(writes.borrow()[1][8], 132);
        }
        Ok(())
    }
    #[test]
    fn valkyrie_microphone_and_equalizer_edits_are_model_and_bank_scoped() -> Result<()> {
        use valkyrie::{Bank, Setting};
        for pid in [
            0x57c, 0x57d, 0xa54, 0xa5b, 0x1021, 0x1022, 0x5b2, 0x5b3, 0x5a4, 0x5b6,
        ] {
            let sim = headset();
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let c = Control::PlaybackEq;
            let initial = c.read(&mut link)?;
            let fixed = valkyrie::fixed(pid);
            assert_eq!(
                initial,
                Value::HeadphoneEq(Bank {
                    index: 1,
                    gains: (!fixed).then_some([0; 10])
                })
            );
            let name = if fixed { "Custom" } else { "Music" };
            let next = Value::HeadphoneEq(Bank::named(pid, name, [5; 10]).unwrap().selection());
            c.change(&mut link, initial, next)?;
            let active = c.read(&mut link)?;
            assert_eq!(
                active,
                Value::HeadphoneEq(Bank::named(pid, name, [0; 10]).unwrap())
            );
            assert_eq!(writes.borrow().len(), 1);
            assert!(c.change(&mut link, initial, next).is_err());
            let mut band = [6; 10];
            band[0] = -1;
            band[2] = -6;
            let edit = Value::HeadphoneEq(Bank::named(pid, name, band).unwrap());
            c.change(&mut link, active, edit)?;
            assert_eq!(
                writes.borrow()[1],
                vec![31, 24, 1, 0, 1, 129, 6, 134, 6, 6, 6, 6, 6, 6, 6]
            );
            assert!(Bank::named(pid, name, [7; 10]).is_none());
            assert_eq!(Bank::named(pid, "Custom", [0; 10]).is_some(), fixed);
            for &field in &PRODUCTS[&pid].controls {
                if let Control::Valkyrie(s) = field {
                    let old = field.read(&mut link)?;
                    let edit = match s {
                        Setting::Sidetone(n) => Value::MonitorLevel(n),
                        Setting::Monitoring => Value::Toggle(false),
                        _ => Value::Toggle(true),
                    };
                    field.change(&mut link, old, edit)?;
                    assert_eq!(field.read(&mut link)?, edit);
                }
            }
        }
        let mut sim = headset();
        sim.values
            .insert((24, 1, 0, 0), vec![0, 1, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut link = Link {
            pid: 0x57c,
            io: Box::new(sim),
        };
        assert!(Control::PlaybackEq.read(&mut link).is_err());
        Ok(())
    }

    #[test]
    fn power_timers_change_only_the_visible_parameter() -> Result<()> {
        use timers::{Field, Range};
        let mut models = std::collections::BTreeSet::new();
        let mut routes = 0;
        for p in PRODUCTS.values() {
            let mut n = 0;
            for &c in &p.controls {
                let Control::Timer(field, tx) = c else {
                    continue;
                };
                n += 1;
                let mut sim = Simulated::default();
                let writes = sim.writes.clone();
                sim.values.insert((7, 11, 0, 0), vec![0, 1, 1, 44, 36]);
                let mut link = Link {
                    pid: p.pid,
                    io: Box::new(sim),
                };
                let old = c.read(&mut link)?;
                let (next, frame) = match field {
                    Field::GlobalDim | Field::Dim => {
                        (Value::Toggle(false), vec![tx, 7, 11, 0, 0, 1, 44, 36])
                    }
                    Field::DimTime(_) => (Value::Sleep(600), vec![tx, 7, 11, 0, 1, 2, 88, 36]),
                    Field::Automatic => (Value::Toggle(false), vec![tx, 7, 8, 0, 0]),
                    Field::SleepTime(_) => (Value::Sleep(900), vec![tx, 7, 3, 3, 132]),
                };
                assert!(field.accepts(field.base()) && field.accepts(next));
                assert!(!field.accepts(Value::Sleep(915)));
                if matches!(
                    field,
                    Field::DimTime(Range::Presets) | Field::SleepTime(Range::Presets)
                ) {
                    assert!(!field.accepts(Value::Sleep(120)));
                }
                assert!(c.change(&mut link, old, Value::Sleep(119)).is_err());
                c.change(&mut link, old, next)?;
                assert!(c.change(&mut link, old, next).is_err());
                assert_eq!(writes.borrow().as_slice(), &[frame]);
            }
            if n != 0 {
                assert_eq!(
                    n,
                    if matches!(p.model, 0xf64 | 0xf66) {
                        let dim = Control::Timer(Field::GlobalDim, 0x1f);
                        assert_eq!(dim.tab_for(p.pid), "Lighting");
                        assert!(dim.live_only());
                        assert_eq!(saved::starting_value(p.pid, dim), None);
                        assert!(!saved::accepts(p.pid, dim.label(), Value::Toggle(true)));
                        1
                    } else if matches!(p.model, 0x75 | 0x23e | 0xa22 | 0xa23) {
                        3
                    } else {
                        4
                    }
                );
                models.insert(p.model);
                routes += 1;
            }
        }
        assert_eq!((models.len(), routes), (20, 33));
        Ok(())
    }

    #[test]
    fn smart_dimming_uses_the_actual_slot_and_production_decoder() -> Result<()> {
        for (pid, receiver, slot) in [
            (0xaa, None, 1),
            (0xab, Some((0xa4, false)), 1),
            (0xcd, None, 3),
        ] {
            for (raw, level) in [(0, 50), (1, 25), (2, 0)] {
                let mut sim = Simulated {
                    receiver,
                    ..Default::default()
                };
                sim.values.insert((5, 4, 0, 0), vec![slot]);
                sim.values.insert((7, 0x13, slot, 0), vec![slot, 0, 1]);
                let writes = sim.writes.clone();
                let mut link = Link {
                    pid,
                    io: Box::new(sim),
                };
                let c = Control::SmartDimming;
                let before = c.read(&mut link)?;
                assert_eq!(before, Value::SmartDimming(false, 25));
                let next = Value::SmartDimming(true, level);
                c.change(&mut link, before, next)?;
                assert_eq!(c.read(&mut link)?, next);
                assert_eq!(*writes.borrow(), [vec![0x1f, 7, 0x13, slot, 1, raw]]);
            }
        }
        Ok(())
    }

    #[test]
    fn distinguish_check_failure_lost_ack_failed_read_and_reported_value() {
        use WriteEvidence::*;
        #[derive(Clone, Copy)]
        enum Stop {
            Preflight,
            Ack,
            Verify,
            Ignore,
            None,
        }
        struct Response(Simulated, Stop);
        impl crate::link::Transport for Response {
            fn send(&mut self, data: &[u8; 90]) -> Result<()> {
                self.0.send(data)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let sent = !self.0.writes.borrow().is_empty();
                let op = self.0.last[7];
                if matches!(
                    (self.1, sent, op),
                    (Stop::Preflight, false, 0x84)
                        | (Stop::Ack, true, 4)
                        | (Stop::Verify, true, 0x84)
                ) {
                    bail!("Synthetic device timeout");
                }
                self.0.recv()
            }
        }
        let change = Change {
            pid: 0x0228,
            control: Control::Brightness {
                tx: 31,
                extended: true,
                zone: 5,
            },
            previous: Value::Brightness(127),
            next: Value::Brightness(56),
        };
        for (stop, evidence, count) in [
            (Stop::Preflight, Some(NotSent), 0),
            (Stop::Ack, None, 1),
            (Stop::Verify, Some(Sent), 1),
            (Stop::Ignore, Some(Different(change.previous)), 1),
            (Stop::None, None, 1),
        ] {
            let mut sim = Simulated {
                ignore_write: matches!(stop, Stop::Ignore),
                ..Simulated::default()
            };
            sim.values.insert((5, 4, 0, 0), vec![1]);
            sim.values.insert((15, 4, 1, 5), vec![1, 5, 127]);
            let writes = sim.writes.clone();
            let link = Link {
                pid: change.pid,
                io: Box::new(Response(sim, stop)),
            };
            let mut editor =
                Session::from_controls(link, vec![(change.control, change.previous)], Some(1));
            let mut seen = Some(Different(Value::Toggle(false)));
            let result = editor.apply_observed(change, &mut seen);
            assert_eq!(result.is_ok(), matches!(stop, Stop::None), "{result:?}");
            assert_eq!(writes.borrow().len(), count);
            assert_eq!(seen, evidence, "{result:?}");
        }
    }

    // A physical switch can happen between any two replies.
    fn after_reply(
        sim: Simulated,
        hook: impl FnMut(&mut Simulated) + 'static,
    ) -> Box<dyn crate::link::Transport> {
        struct Endpoint<F>(Simulated, F);
        impl<F: FnMut(&mut Simulated)> crate::link::Transport for Endpoint<F> {
            fn send(&mut self, data: &[u8; 90]) -> Result<()> {
                self.0.send(data)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let reply = self.0.recv()?;
                self.1(&mut self.0);
                Ok(reply)
            }
        }
        Box::new(Endpoint(sim, hook))
    }
    fn switched(sim: Simulated, trigger: [u8; 2]) -> Box<dyn crate::link::Transport> {
        after_reply(sim, move |s| {
            if s.last[6..8] == trigger {
                s.values.insert((5, 4, 0, 0), vec![2]);
            }
        })
    }

    #[test]
    fn a_slot_switch_after_the_session_check_cannot_retarget_an_edit() {
        for p in PRODUCTS
            .values()
            .filter(|p| onboard::spec(p.pid).is_some_and(|s| s.slots > 1))
        {
            for &control in &p.controls {
                let (previous, next) = match control {
                    Control::Brightness { extended: true, .. } => {
                        (Value::Brightness(127), Value::Brightness(56))
                    }
                    Control::Dpi { .. } => (Value::Dpi(800, 800), Value::Dpi(1600, 1600)),
                    _ => continue,
                };
                let mut sim = Simulated::default();
                sim.values.insert((5, 4, 0, 0), vec![1]);
                let writes = sim.writes.clone();
                let pid = p.pid;
                let link = Link {
                    pid,
                    io: switched(sim, [5, 0x84]),
                };
                let mut editor = Session::from_controls(link, vec![(control, previous)], Some(1));
                let result = editor.apply(Change {
                    pid,
                    control,
                    previous,
                    next,
                });
                assert!(
                    writes.borrow().is_empty(),
                    "{pid:04X} {control:?} {:?}",
                    writes.borrow()
                );
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "The active profile changed. Read controls again.",
                    "{pid:04X} {control:?}"
                );
            }
        }
    }

    #[test]
    fn a_backlight_shortcut_cannot_follow_a_switch_after_its_last_guard() {
        use backlight::{Action, Memory, Request};
        for reviewed in [1, 2] {
            // Capture the active bank, read its level and check it again.
            // The next GET inside change now sees slot 2, at the same level.
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![reviewed]);
            let writes = sim.writes.clone();
            let pid = 0x0228;
            let mut read = false;
            let io = after_reply(sim, move |s| {
                if s.last[6..8] == [15, 0x84] {
                    read = true;
                } else if read && s.last[6..8] == [5, 0x84] {
                    s.values.insert((5, 4, 0, 0), vec![2]);
                }
            });
            let link = Link { pid, io };
            let request = Request {
                pid,
                action: Action::Toggle,
                expected: Some(reviewed),
                identity: None,
            };
            let unit = units::Unit::new(pid, b"keyboard", 1);
            let outcome = units::Scope::Device(unit).run(|| {
                crate::simulation::with_control_links(vec![link], || {
                    Memory::default().apply(request, &Default::default())
                })
            });
            if reviewed == 1 {
                assert!(outcome.is_err());
                assert!(writes.borrow().is_empty(), "{:?}", writes.borrow());
            } else {
                assert_eq!(outcome.unwrap(), 0);
                assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, 2, 5, 0]]);
            }
        }
    }

    #[test]
    fn quick_lighting_cannot_verify_a_level_from_a_transient_profile() -> Result<()> {
        let pid = 0x0228;
        let fixed = Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 5,
        };
        let live = Control::Zone { tx: 0x1f, zone: 5 };
        let allowed = vec![
            (fixed, Value::Brightness(127)),
            (live, Value::Brightness(255)),
        ];
        let plan = quick_lighting::Plan::build(pid, &allowed, Some(56), None)?;
        let mut sim = Simulated::default();
        sim.values.insert((15, 0, 0, 0), vec![5, 0, 3, 6, 22]);
        sim.values.insert((15, 4, 2, 5), vec![2, 5, 56]);
        let writes = sim.writes.clone();
        let io = after_reply(sim, |s| {
            // After the first verified read, the physical keyboard changes
            // its level and briefly selects another bank at the target level.
            if s.last[6..10] == [15, 0x84, 1, 5] && !s.writes.borrow().is_empty() {
                s.values.insert((15, 4, 1, 5), vec![1, 5, 80]);
                s.values.insert((5, 4, 0, 0), vec![2]);
            } else if s.last[6..8] == [5, 0x84] {
                s.values.insert((5, 4, 0, 0), vec![1]);
            }
        });
        let mut session = Session::from_controls(Link { pid, io }, allowed, Some(1));
        let result = session.apply_quick_lighting(plan);
        assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, 1, 5, 56]]);
        assert!(
            result.is_err(),
            "Slot 1 is now at 80. Only slot 2 is at 56."
        );
        Ok(())
    }

    #[test]
    fn a_different_slot_cannot_confirm_a_matching_backlight_after_the_write() {
        let pid = 0x0228;
        let control = Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 5,
        };
        let previous = Value::Brightness(127);
        for slot in [1, 2] {
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![slot]);
            sim.values.insert((15, 4, 2, 5), vec![2, 5, 56]);
            sim.values.insert((15, 4, slot, 5), vec![slot, 5, 127]);
            let writes = sim.writes.clone();
            let link = Link {
                pid,
                io: switched(sim, [15, 4]),
            };
            let mut editor = Session::from_controls(link, vec![(control, previous)], Some(slot));
            let result = editor.apply(Change {
                pid,
                control,
                previous,
                next: Value::Brightness(56),
            });
            assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, slot, 5, 56]]);
            assert_eq!(result.is_ok(), slot == 2, "{result:?}");
        }
    }

    #[test]
    fn smart_dimming_cannot_follow_a_slot_switch_after_the_session_check() {
        let mut sim = Simulated::default();
        let writes = sim.writes.clone();
        sim.values.insert((5, 4, 0, 0), vec![1]);
        for slot in [1, 2] {
            sim.values.insert((7, 0x13, slot, 0), vec![slot, 0, 1]);
        }
        let pid = 0xcd;
        let control = Control::SmartDimming;
        let previous = Value::SmartDimming(false, 25);
        let link = Link {
            pid,
            io: switched(sim, [5, 0x84]),
        };
        let mut session = Session::from_controls(link, vec![(control, previous)], Some(1));
        session.3 = Some(smart_dimming::Review::read(&mut fake(pid)).unwrap().0);
        let result = session.apply(Change {
            pid,
            control,
            previous,
            next: Value::SmartDimming(true, 50),
        });
        assert!(writes.borrow().is_empty(), "must keep slot 1 pinned");
        assert!(result.is_err());
    }

    #[test]
    fn dimming_requires_an_identity_for_a_replaceable_bank() -> Result<()> {
        let pid = 0x00cd;
        for profile_id in [[0; 16], [u8::MAX; 16]] {
            let mut sim = Simulated {
                profile_id: Some(profile_id),
                ..Default::default()
            };
            sim.values.insert((5, 4, 0, 0), vec![2]);
            sim.values.insert((7, 0x13, 2, 0), vec![2, 0, 1]);
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let slot = onboard::polling_key(&mut link, 2)?;
            assert_eq!(slot.label, "Work");
            assert_eq!(slot.identity, Some(profile_id));
            let (_, rows, review) = verified_controls(&PRODUCTS[&pid], &mut link)?;
            assert!(review.is_none());
            assert!(
                rows.iter()
                    .any(|(c, r)| *c == Control::SmartDimming && r.is_err())
            );
            let error = Control::SmartDimming
                .change(
                    &mut link,
                    Value::SmartDimming(false, 25),
                    Value::SmartDimming(true, 50),
                )
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("identify the active onboard profile"),
                "{error:#}"
            );
            assert!(writes.borrow().is_empty());
        }
        Ok(())
    }

    #[test]
    fn dimming_never_follows_a_replaced_profile_even_when_the_bank_and_name_match() -> Result<()> {
        struct Replaced {
            sim: Simulated,
            stale: std::rc::Rc<std::cell::Cell<bool>>,
            after_send: bool,
        }
        impl crate::link::Transport for Replaced {
            fn send(&mut self, data: &[u8; 90]) -> Result<()> {
                self.sim.send(data)?;
                if self.after_send && data[6..8] == [7, 0x13] {
                    self.stale.set(true);
                }
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let mut reply = self.sim.recv()?;
                if reply[6..11] == [5, 0x88, 2, 0, 0] && self.stale.replace(false) {
                    // Report a replacement UUID only once. Generic retry
                    // logic must not mistake the next response for success.
                    reply[13] ^= 1;
                    reply[88] = reply[2..88].iter().fold(0, |a, x| a ^ x);
                }
                Ok(reply)
            }
        }
        let pid = 0xcd;
        for after_send in [false, true] {
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![2]);
            sim.values.insert((7, 0x13, 2, 0), vec![2, 0, 1]);
            let writes = sim.writes.clone();
            let stale = std::rc::Rc::new(std::cell::Cell::new(false));
            let io = Box::new(Replaced {
                sim,
                stale: stale.clone(),
                after_send,
            });
            let mut link = Link { pid, io };
            let (slot, rows, review) = verified_controls(&PRODUCTS[&pid], &mut link)?;
            let control = Control::SmartDimming;
            let previous = Value::SmartDimming(false, 25);
            assert!(
                rows.iter()
                    .any(|(c, v)| c == &control && v.as_ref() == Ok(&previous))
            );
            assert!(review.is_some());
            let mut session = Session::from_controls(link, vec![(control, previous)], slot);
            session.3 = review;
            stale.set(!after_send);
            let err = session
                .apply(Change {
                    pid,
                    control,
                    previous,
                    next: Value::SmartDimming(true, 50),
                })
                .unwrap_err();
            assert!(
                err.to_string().contains("active profile changed"),
                "{err:#}"
            );
            assert!(!stale.get());
            assert_eq!(writes.borrow().len(), usize::from(after_send));
        }
        Ok(())
    }

    #[test]
    fn smart_dimming_rejects_invalid_replies_stale_targets_and_unverified_writes() {
        for (pid, bytes, expected) in [
            (0xaa, vec![2, 0, 1], 0),
            (0xaa, vec![1, 2, 1], 0),
            (0xaa, vec![1, 0, 3], 0),
            (0xaa, vec![1, 0], 0),
            (0xaa, vec![1, 0, 0], 0),
            (0xab, vec![1, 0, 1], 0),
            (0xaa, vec![1, 0, 1], 1),
        ] {
            let mut sim = Simulated {
                ignore_write: true,
                ..Default::default()
            };
            sim.values.insert((7, 0x13, 1, 0), bytes);
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            assert!(
                Control::SmartDimming
                    .change(
                        &mut link,
                        Value::SmartDimming(false, 25),
                        Value::SmartDimming(true, 50)
                    )
                    .is_err()
            );
            assert_eq!(writes.borrow().len(), expected);
        }
    }

    #[test]
    fn invalid_dimming_replies_block_changes_and_write_ack_is_insufficient() {
        let field = Control::Timer(timers::Field::Dim, 0x1f);
        for (values, count) in [
            (vec![1, 1, 1, 44, 20], 0),
            (vec![0, 2, 1, 44, 20], 0),
            (vec![0, 1, 1, 44, 200], 0),
            (vec![0, 1, 1, 44, 20], 1),
        ] {
            let mut sim = Simulated {
                ignore_write: true,
                ..Default::default()
            };
            let writes = sim.writes.clone();
            sim.values.insert((7, 11, 0, 0), values);
            let mut link = Link {
                pid: 0x2b3,
                io: Box::new(sim),
            };
            assert!(
                field
                    .change(&mut link, Value::Toggle(true), Value::Toggle(false))
                    .is_err()
            );
            assert_eq!(writes.borrow().len(), count);
        }
    }

    #[test]
    fn failed_profile_polling_keeps_the_rejection_for_the_bound_slot() {
        struct RejectPolling(Box<dyn crate::link::Transport>);
        impl crate::link::Transport for RejectPolling {
            fn send(&mut self, request: &[u8; 90]) -> Result<()> {
                assert!(request[7] >= 128);
                self.0.send(request)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let mut response = self.0.recv()?;
                if response[6..8] == [0, 0x8e] {
                    response[0] = 5;
                }
                Ok(response)
            }
        }
        let pid = 0xcc;
        let mut link = fake(pid);
        link.io = Box::new(RejectPolling(link.io));
        let mut failure = ReadFailure::default();
        let readings =
            read_controls_observed(&PRODUCTS[&pid], &mut link, &mut failure, Control::read);
        let (control, _) = readings.iter().find(|(_, v)| v.is_err()).unwrap();
        assert_eq!(control.observed_polling_bank(), Some(1));
        assert_eq!(
            failure.status(&readings).and_then(|s| s.code_for(pid)),
            Some(5)
        );
    }

    fn simulated_controls(p: &Product, l: &mut Link) -> Readings {
        read_controls_with(p, l, |c, l| match c {
            Control::Laptop(field) => field.simulated(l),
            _ => c.read(l),
        })
    }

    #[test]
    fn shared_controls_check_values_and_read_back_each_change() {
        for pid in [
            0xa7, 0x67, 0x84, 0x257, 0x287, 0xc00, 0x25c, 0xc01, 0x99, 0x91, 0x9f, 0xb3, 0x26b,
            0xf1f, 0x2e0, 0x20f, 0xbf, 0x22b, 0x208, 0xa4, 0xe2, 0xea, 0x2eb, 0x2c2, 0x27b, 0xb00b,
            0xf2c, 0xf64, 0xf0e,
        ] {
            let p = &PRODUCTS[&pid];
            let mut l = fake(pid);
            let rows = simulated_controls(p, &mut l);
            assert!(!rows.is_empty());
            for (c, old) in rows {
                let old = old.unwrap();
                let new = match old {
                    Value::WindowsMode(_) => unreachable!("Physical selector is read only"),
                    Value::ReceiverQuality(level) => {
                        assert_eq!(level, 4);
                        assert!(c.read_only());
                        continue;
                    }
                    Value::Seiren(..) => {
                        unreachable!("Broadcaster controls tested on their own route")
                    }
                    Value::Oled(..) => {
                        unreachable!("OLED controls tested on their supported routes")
                    }
                    Value::HeadphoneEq(_)
                    | Value::BandEq(_)
                    | Value::MicEq(_)
                    | Value::BluetoothEq(_)
                    | Value::StoredEq(_)
                    | Value::StoreEq(_)
                    | Value::Cancellation { .. }
                    | Value::MonitorLevel(_)
                    | Value::AudioMode(_)
                    | Value::GameOnly
                    | Value::FullscreenOnly
                    | Value::Processor(_)
                    | Value::SpeakerEq(_)
                    | Value::NommoEq(_)
                    | Value::SoundbarEq(_)
                    | Value::AudioEnhancement(_)
                    | Value::Subwoofer(_)
                    | Value::Headset(..) => {
                        unreachable!("USB audio only")
                    }
                    Value::ChargingLevels(_) => Value::ChargingLevels([100; 2]),
                    Value::Socd(_) => Value::Socd(gamepad::Socd::First),
                    Value::Deadzone(_) => Value::Deadzone(11),
                    Value::Clutch(_) => Value::Clutch(80),
                    Value::Motors(_) => Value::Motors([3; 4]),
                    Value::UsbMode(_) => {
                        unreachable!("Mode restarts are checked on controller routes")
                    }
                    Value::Trigger(_) => unreachable!("Controller-only trigger"),
                    Value::Stages { count, mut dpi, .. } => {
                        dpi[1] = if stages::check_pair(pid, [1250, 1550]).is_ok() {
                            [1250, 1550]
                        } else {
                            [1300; 2]
                        };
                        Value::Stages {
                            count,
                            active: 2,
                            dpi,
                        }
                    }
                    Value::LimitedBrightness(_)
                    | Value::ChargeLevel(_)
                    | Value::PowerMinutes(_) => unreachable!("Bluetooth-only"),
                    Value::BoardLeds(_) | Value::BoardColor(_) => unreachable!("Mainboard only"),
                    Value::Logo(_) => Value::Logo(system::Logo::Breathing),
                    Value::Optimizer(mut s) => {
                        s.enabled = !s.enabled;
                        Value::Optimizer(s)
                    }
                    Value::VaporSleep { .. } => Value::VaporSleep {
                        mode: 1,
                        minutes: 0,
                    },
                    Value::StreamFirmware(_)
                    | Value::StreamLevel(_)
                    | Value::Haptics { .. }
                    | Value::HapticProfile(_)
                    | Value::NxpLight(_)
                    | Value::Optics(_)
                    | Value::Panel(_)
                    | Value::Picture(_)
                    | Value::Framing(_)
                    | Value::Camera(_)
                    | Value::MicrophoneVolume(_)
                    | Value::Monitor(_) => unreachable!("USB feature fixture"),
                    Value::Toggle(enabled) => Value::Toggle(!enabled),
                    Value::Sleep(_)
                        if c == Control::SilenceTimeout
                            && power::silence_presets(pid) == Some(&power::CLIO_X_TIMEOUTS) =>
                    {
                        Value::Sleep(1800)
                    }
                    Value::Sleep(_) => Value::Sleep(900),
                    Value::Threshold(_) => Value::Threshold(13),
                    Value::Chemistry(_) => Value::Chemistry(power::Chemistry::Lithium),
                    Value::Indicator(_) => Value::Indicator(3),
                    Value::ReceiverLeds(_) => Value::ReceiverLeds([0, 2, 4]),
                    Value::Dynamic(_) => Value::Dynamic(advanced::Dynamic {
                        enabled: true,
                        mode: 2,
                        ..Default::default()
                    }),
                    Value::Rotation(..) => Value::Rotation(true, -22),
                    Value::Tracking(_) => Value::Tracking(calibration::Distances::Standard(3)),
                    Value::Mat(_) => {
                        use calibration::surfaces::{Mat, spec};
                        let s = spec(p.model).unwrap();
                        Value::Mat(
                            s.setting(&Mat {
                                landing: None,
                                key: s.mats[0].clone(),
                                level: 3,
                                sample: None,
                            })
                            .unwrap(),
                        )
                    }
                    Value::SurfaceTracking(_) => Value::SurfaceTracking(Some(4)),
                    Value::WheelModes(_) => Value::WheelModes(scroll::Cycle {
                        active: 1,
                        enabled: 7,
                    }),
                    Value::SmartDimming(on, level) => Value::SmartDimming(!on, level),
                    Value::WheelLevel(_) => Value::WheelLevel(4),
                    Value::SwitchOptimization(on) => Value::SwitchOptimization(!on),
                    Value::Dpi(..) => {
                        if stages::check_pair(pid, [1000, 1500]).is_ok() {
                            Value::Dpi(1000, 1500)
                        } else {
                            Value::Dpi(1000, 1000)
                        }
                    }
                    Value::Polling(_) => Value::Polling(125),
                    Value::Battery(level, charging) => {
                        assert_eq!((level, charging), (100, Charge::Known(true)));
                        continue;
                    }
                    Value::EarbudLevels(_)
                    | Value::Laptop(_)
                    | Value::PerformanceMode(_)
                    | Value::SystemFans(_)
                    | Value::FanSpeed(_)
                    | Value::Cooler(_)
                    | Value::Vent(_)
                    | Value::Ports(_)
                    | Value::Pump(..)
                    | Value::CoolingLights(..) => continue,
                    Value::Brightness(_) => Value::Brightness(32),
                    Value::Effect(..) | Value::Preset(_) => Value::Effect(3, [0; 3]),
                };
                assert!(!matches!(c, Control::Zone { zone: 3, .. }));
                assert!(p.controls.iter().any(|initial| initial.tab() == c.tab()));
                c.change(&mut l, old, new).unwrap();
                assert!(c.change(&mut l, old, new).is_err());
                assert_eq!(c.read(&mut l).unwrap(), new);
                let change = Change {
                    pid,
                    control: c,
                    previous: old,
                    next: new,
                };
                assert_eq!(
                    change.readback(&simulated_controls(p, &mut l)),
                    Readback::Confirmed,
                    "{pid:04X} {c:?} {new:?}"
                );
            }
        }
    }
    #[test]
    fn three_mode_cycle_keeps_a_valid_wheel_through_partial_writes() -> Result<()> {
        use scroll::{Cycle, Field};
        let control = Control::Scroll(Field::Mode);
        let old = Value::WheelModes(Cycle {
            active: 0,
            enabled: 1,
        });
        let next = Value::WheelModes(Cycle {
            active: 2,
            enabled: 4,
        });
        for ignore in [false, true] {
            let mut sim = Simulated {
                ignore_write: ignore,
                ..Simulated::default()
            };
            sim.values.insert((21, 11, 1, 0), vec![1, 1]);
            let writes = sim.writes.clone();
            let mut l = Link {
                pid: 0xe3,
                io: Box::new(sim),
            };
            assert_eq!(control.read(&mut l)?, old);
            assert!(control.change(&mut l, next, old).is_err());
            assert!(writes.borrow().is_empty());
            assert_eq!(control.change(&mut l, old, next).is_err(), ignore);
            let expected = [
                vec![31, 21, 11, 1, 5],
                vec![31, 2, 48, 1, 2],
                vec![31, 21, 11, 1, 4],
            ];
            assert_eq!(
                writes.borrow().as_slice(),
                &expected[..if ignore { 1 } else { 3 }]
            );
            assert_eq!(control.read(&mut l)?, if ignore { old } else { next });
        }
        Ok(())
    }
    #[test]
    fn scroll_settings_use_verified_slot_and_own_generations_commands() -> Result<()> {
        use scroll::Field;
        let mut routes = 0;
        for p in PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&Control::SmartReel))
        {
            routes += 1;
            let sim = Simulated::default();
            let writes = sim.writes.clone();
            let mut l = Link {
                pid: p.pid,
                io: Box::new(sim),
            };
            assert_eq!(p.controls.contains(&Control::FreeSpin), p.model != 226);
            assert!(!p.tabs().contains(&"Scrolling"));
            for (f, op) in [(Field::Reel, 35), (Field::Acceleration, 34)] {
                let c = Control::Scroll(f);
                assert_eq!(c.tab_for(p.pid), "Customize");
                if matches!(p.model, 170 | 153) {
                    assert!(c.read(&mut l).is_err());
                    continue;
                }
                assert_eq!(c.read(&mut l)?, Value::WheelLevel(2));
                c.change(&mut l, Value::WheelLevel(2), Value::WheelLevel(3))?;
                assert_eq!(writes.borrow_mut().pop().unwrap(), [31, 2, op, 1, 3]);
                assert!(
                    c.change(&mut l, Value::WheelLevel(3), Value::WheelLevel(5))
                        .is_err()
                );
                if onboard::spec(p.pid).unwrap().feature("scrollWheel") {
                    let settings = BTreeMap::from([(c.label().to_string(), Value::WheelLevel(1))]);
                    let plan = onboard_settings::review(&mut l, 2, &settings)?;
                    assert_eq!(plan.len(), 1);
                    onboard_settings::store(&mut l, &plan, |_| Ok(()))?;
                    assert_eq!(writes.borrow_mut().pop().unwrap(), [31, 2, op, 2, 1]);
                    assert_eq!(c.read(&mut l)?, Value::WheelLevel(3));
                }
                assert!(writes.borrow().is_empty());
            }
        }
        assert_eq!(routes, 12);
        Ok(())
    }
    #[test]
    fn naga_v2_resizes_the_live_table_and_keeps_its_stage_ids() {
        let stages = Control::Stages {
            tx: 0x1f,
            max: 30_000,
        };
        for (pid, first) in [(0xa7, 0), (0xa8, 1)] {
            assert!(PRODUCTS[&pid].controls.contains(&stages));
            let mut sim = Simulated::default();
            sim.values
                .insert((4, 6, 0, 0), vec![1, 1, 1, first, 3, 32, 3, 32, 0, 0]);
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let one = stages.read(&mut link).unwrap();
            let five = Value::Stages {
                active: 5,
                count: 5,
                dpi: [
                    [800, 800],
                    [1000, 1200],
                    [1600, 1600],
                    [3200, 3200],
                    [30_000, 100],
                ],
            };
            stages.change(&mut link, one, five).unwrap();
            assert!(stages.change(&mut link, one, five).is_err());
            stages.change(&mut link, five, one).unwrap();
            let log = writes.borrow();
            assert_eq!(log.len(), 2);
            assert_eq!(&log[0][..6], &[0x1f, 4, 6, 1, 5, 5]);
            assert_eq!(log[0].len(), 3 + 38);
            for (i, row) in log[0][6..].chunks_exact(7).enumerate() {
                assert_eq!(row[0], first + i as u8);
                assert_eq!(row[5..], [0, 0]);
            }
            assert_eq!(&log[1][..7], &[0x1f, 4, 6, 1, 1, 1, first]);
            assert_eq!(log[1][13..], [0; 28]);
        }
    }

    #[test]
    fn stage_resize_requires_a_supported_pid_and_readback() {
        let stages = Control::Stages {
            tx: 0x1f,
            max: 30_000,
        };
        // BLE cannot resize. Both standard staged and Basic/Advanced mice
        // must reject a device that silently ignores the new table.
        for (pid, expected) in [(0xa7, 1), (0xa9, 0), (0xc7, 1), (0xd1, 1)] {
            let sim = Simulated {
                ignore_write: true,
                ..Default::default()
            };
            let writes = sim.writes.clone();
            let mut link = Link {
                pid,
                io: Box::new(sim),
            };
            let old = stages.read(&mut link).unwrap();
            let one = Value::Stages {
                active: 1,
                count: 1,
                dpi: [[800, 800], [0; 2], [0; 2], [0; 2], [0; 2]],
            };
            assert!(stages.change(&mut link, old, one).is_err());
            assert_eq!(writes.borrow().len(), expected, "{pid:04x}");
        }
    }

    #[test]
    fn unrelated_or_unread_controls_cannot_be_written() {
        let control = Control::Dpi { tx: 31, max: 30000 };
        let previous = Value::Dpi(800, 800);
        let mut change = Change {
            pid: 0xa7,
            control,
            previous,
            next: Value::Dpi(1200, 1200),
        };
        let mut session = Session::from_controls(fake(0xa7), vec![], Some(1));
        assert!(session.apply(change).is_err());
        change.pid = 0xa8;
        session.0 = Some((fake(0xa7), vec![(control, previous)]));
        assert!(session.apply(change).is_err());
        let mut l = fake(0xa7);
        assert!(
            control
                .change(&mut l, previous, Value::Dpi(50000, 50000))
                .is_err()
        );
        assert_eq!(control.read(&mut l).unwrap(), previous);
    }

    #[test]
    fn raptor_input_ids_identify_the_model_without_opening_a_usb_route() {
        for (model, first) in [(display::STANDARD, 0x1400), (display::FAST, 0x1405)] {
            for (offset, port) in [(0, "HDMI"), (1, "DisplayPort"), (2, "USB-C")] {
                let id = first + offset;
                let p = &PRODUCTS[&id];
                assert_eq!((p.model, p.variant), (model, "Monitor"));
                assert_eq!(p.connection_id(), format!("RZR{id:04X} · {port}"));
                assert_eq!(p.support(), "Identification only");
                assert!(p.interface.is_none() && !p.has_hardware());
                assert!(!display::supported(id));
                #[cfg(target_os = "linux")]
                assert!(units::access::commands(id).is_none());
            }
        }
        for id in [0x1403, 0x1404, 0x1408] {
            assert!(display::port(id).is_none() && !PRODUCTS.contains_key(&id));
        }
    }

    #[test]
    fn classic_bluetooth_ids_have_no_inherited_usb_or_radio_commands() {
        for (pid, model) in [(0x14, 0x13), (0x56, 0x48), (0x49, 0x49), (0x206, 0x206)] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.model, model);
            assert!(p.bluetooth && p.connection_id() == format!("Bluetooth {pid:04X}"));
            assert!(p.interface.is_none() && p.controls.is_empty());
            assert!(!p.has_controls() && !p.can_assign() && !p.can_write());
            // The generic local Snap Tap panel is available on all keyboards.
            if p.family == "Keyboard" {
                assert_eq!(p.tabs(), ["Customize", "Overview"]);
                assert!(crate::game_keys::software_snap_tap(p));
            } else {
                assert_eq!(p.tabs(), ["Overview"]);
            }
            assert!(onboard::spec(pid).is_none() && !onboard::bluetooth(pid));
        }
        assert!(PRODUCTS[&0x48].can_write());
        assert!(PRODUCTS[&0x13].can_assign());
        assert!(!PRODUCTS[&0x4a].bluetooth);
    }

    #[test]
    fn catalog_separates_editors_and_transport_aliases() {
        assert_eq!(
            PRODUCTS.values().filter(|p| p.variant == "Main").count(),
            336
        );
        for p in PRODUCTS.values() {
            assert!(PRODUCTS.contains_key(&p.model), "{:04X}", p.pid);
            if p.dedicated() || p.variant == "Shared" {
                assert!(p.controls.is_empty())
            }
            if p.variant == "BLE" {
                assert!(p.bluetooth && p.interface.is_none());
                if p.pid == ble::KITTY_V3
                    || matches!(p.family, "Mouse" | "Keyboard")
                        && !matches!(p.pid, 0x0049 | 0x0056 | 0x0206)
                {
                    assert_eq!(p.controls.first(), Some(&Control::BluetoothBattery));
                    if p.family == "Keyboard" && p.pid != 0x0278 {
                        assert!(matches!(
                            p.controls.as_slice(),
                            [
                                Control::BluetoothBattery,
                                Control::BluetoothEffect { zone: 0, .. }
                            ]
                        ));
                    } else if p.family == "Mouse" {
                        assert_eq!(
                            p.controls.last(),
                            Some(&Control::BluetoothStages { editable: true })
                        );
                        assert!(matches!(
                            p.controls[1..p.controls.len() - 1],
                            [Control::BluetoothMouseSleep]
                                | [Control::BluetoothMouseSleep, Control::BluetoothThreshold]
                        ));
                    } else {
                        assert_eq!(p.controls.len(), 1);
                    }
                } else if p.pid == ble::lighting::STRIPS {
                    assert_eq!(p.controls.len(), 3);
                    assert!(
                        p.controls
                            .iter()
                            .all(|c| matches!(c, Control::BluetoothEffect { zone: 26..=28, .. }))
                    );
                } else {
                    assert!(p.controls.is_empty());
                }
            }
        }
        assert_eq!(PRODUCTS[&0xa8].model, 0xa7);
        for p in PRODUCTS.values().filter(|p| !p.controls.is_empty()) {
            #[cfg(not(target_os = "macos"))]
            if p.pid == 0x30a {
                assert_eq!(
                    p.controls,
                    [
                        Control::BoardLeds,
                        Control::BoardColor(2),
                        Control::BoardColor(3)
                    ]
                );
                continue;
            }
            if stream::known(p.pid) {
                assert_eq!(
                    p.controls,
                    [Control::StreamFirmware, Control::StreamBrightness]
                );
                continue;
            }
            if ble::known(p.pid) {
                ble::tests::check_route(p);
                continue;
            }
            if p.pid == 0x53e {
                mixer::tests::check_route(p);
                continue;
            }
            if nxp::known(p.pid) {
                assert_eq!(p.controls, nxp::controls(p.pid));
                assert!(p.interface.is_none());
                continue;
            }
            if microphone::supported(p.pid) {
                assert!(p.controls.iter().copied().eq(microphone::fields(p.pid)));
                continue;
            }
            if matches!(p.pid, 0xf45 | 0xf6d | 0xf51) {
                accessory::tests::check_route(p);
                continue;
            }
            if gamepad::layout(p.pid).is_some() {
                gamepad::tests::check_route(p);
                continue;
            }
            if camera::supported(p.pid) {
                assert_eq!(p.controls, camera::controls(p.pid));
                continue;
            }
            if matches!(p.controls.first(), Some(Control::Sound(_))) {
                assert_eq!(p.controls, sound::controls(p.pid, p.interface).unwrap());
                continue;
            }
            if let Some((interface, control)) = kraken::route(p.pid) {
                assert_eq!(p.interface, Some(interface));
                assert_eq!(p.controls, [control]);
                continue;
            }
            if p.pid == 0xf35 {
                // Hanbo uses its own interrupt transport and frame tests.
                assert_eq!(p.interface, Some(0));
                assert_eq!(p.controls, hanbo::controls());
                continue;
            }
            let rows = simulated_controls(p, &mut fake(p.pid));
            assert!(
                !rows.is_empty() && rows.iter().all(|(_, v)| v.is_ok()),
                "PID {:04X} {rows:?}",
                p.pid
            );
        }
        assert!(
            PRODUCTS[&0xa7]
                .controls
                .contains(&Control::Dpi { tx: 31, max: 30000 })
        );
        assert!(PRODUCTS[&0x257].controls.contains(&Control::Brightness {
            tx: 63,
            extended: true,
            zone: 5
        }));
        assert!(Session::default().read(0xffff).is_err());
        assert!(Session::default().read(0xe9).is_err());
    }
}

#[cfg(test)]
mod legacy_smart_dimming_value_tests {
    use super::Value;

    #[test]
    fn legacy_fullscreen_only_value_round_trips() {
        let raw = r#""FullscreenOnly""#;
        let value: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(value, Value::FullscreenOnly);
        assert_eq!(serde_json::to_string(&value).unwrap(), raw);
    }

    #[test]
    fn legacy_smart_dimming_value_round_trips() {
        let raw = r#"{"SmartDimming":[true,25]}"#;
        let value: Value = serde_json::from_str(raw).unwrap();
        assert_eq!(value, Value::SmartDimming(true, 25));
        assert_eq!(serde_json::to_string(&value).unwrap(), raw);
    }
}
