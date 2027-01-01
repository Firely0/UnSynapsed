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
mod table;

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

pub static PRODUCTS: LazyLock<BTreeMap<u16, Product>> =
    LazyLock::new(|| table::load().expect("Invalid compiled-in catalog"));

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

enum EditReview<'a> {
    Dimming(smart_dimming::Review),
    Backlight(backlight::Bank),
    Polling(&'a crate::model::Slot),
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
        review: Option<EditReview<'_>>,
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
                Some(_) => bail!("Read controls first"),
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
        let (bank, rate_key) = match review {
            Some(EditReview::Backlight(bank)) => (Some(bank), None),
            Some(EditReview::Polling(key)) => (None, Some(key)),
            _ => (None, None),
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
                polling::verify_key(l, rate_key)?;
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
                polling::verify_key(l, rate_key)?;
                profile.write(l, hz)?;
            }
            (Self::FastPolling { store_tx, .. }, Value::Polling(hz))
                if self.rates_for(l.pid).contains(&hz) =>
            {
                if self.profile_polling_slot().is_some() {
                    // Only this slot replied. Do not issue an unverified live SET.
                    polling::verify_key(l, rate_key)?;
                    self.write_at(l, slot, old, new)?;
                } else if store_tx.is_some() {
                    polling::change_live_and_stored(l, self, slot, old, hz, rate_key)?;
                } else {
                    polling::verify_key(l, rate_key)?;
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
        polling::verify_key(l, rate_key)?;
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
        self.apply_pinned(c, evidence, slot)
    }

    // Polling has its own mode-independent profile check. Keep the
    // reviewed key after either preflight through the actual rate SETs.
    fn apply_pinned(
        &mut self,
        c: Change,
        evidence: &mut Option<WriteEvidence>,
        key: Option<&crate::model::Slot>,
    ) -> Result<()> {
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
                SpecialSession::Bluetooth(s) => s.apply(c, evidence, key.map(|key| key.id)),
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
            key.filter(|_| c.control.polling_control())
                .map(EditReview::Polling)
                .or_else(|| review.map(EditReview::Dimming)),
            evidence,
        )
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod legacy_smart_dimming_value_tests;
