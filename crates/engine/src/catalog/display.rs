//! Raptor video inputs use DDC/CI. The lighting stand remains an independent
//! USB endpoint. Only the six RZR display IDs with known controls can open.
#[cfg(any(windows, target_os = "linux"))]
use super::Value;
use super::{Change, Control, Readings};
#[cfg(any(windows, target_os = "linux"))]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[cfg(windows)]
#[path = "display/windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "display/linux.rs"]
mod platform;

#[cfg(target_os = "linux")]
pub use platform::{Ports, Target};
#[cfg(target_os = "linux")]
pub(crate) use platform::{active_monitor, selected_stand};
#[cfg(windows)]
pub(crate) use platform::{active_paths, monitor_pid, target_name};
mod session;
pub use session::Connections;
pub(super) use session::{Session, open};

#[cfg(any(windows, target_os = "linux"))]
type PanelId = [u8; 11];

// The 165 Hz stand reports six digits, a letter and eight digits.
// Its EDID serial omits digits 3–6. Never use a partial suffix or port order.
#[cfg(any(windows, target_os = "linux"))]
fn stand_id(raw: &[u8]) -> Option<PanelId> {
    let s = raw.split(|&v| v == 0).next()?.trim_ascii();
    if s.len() != 15
        || !s[..6].iter().all(u8::is_ascii_digit)
        || !s[6].is_ascii_uppercase()
        || !s[7..].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let mut id = [0; 11];
    id[..2].copy_from_slice(&s[..2]);
    id[2..].copy_from_slice(&s[6..]);
    Some(id)
}
#[cfg(any(windows, target_os = "linux"))]
fn panel_id(edid: &[u8]) -> Option<PanelId> {
    let mut serials = edid
        .get(54..126)?
        .chunks_exact(18)
        .filter(|v| v[..5] == [0, 0, 0, 255, 0]);
    let id = serials.next()?[5..].trim_ascii().try_into().ok()?;
    serials.next().is_none().then_some(id)
}
pub const STANDARD: u16 = 0x0f12;
pub const FAST: u16 = 0x0f28;
pub fn supported(pid: u16) -> bool {
    matches!(pid, STANDARD | FAST) && cfg!(any(windows, target_os = "linux"))
}

// Synapse products 3858 and 3880 both list the six SCARLETT video
// inputs. The dashboard lists only USB-C for the original Raptor.
// These are RZR EDID codes, independent of the lighting stand's USB PID.
pub(crate) fn port(product: u16) -> Option<(u16, &'static str)> {
    Some(match product {
        0x1400 => (STANDARD, "HDMI"),
        0x1401 => (STANDARD, "DisplayPort"),
        0x1402 => (STANDARD, "USB-C"),
        0x1405 => (FAST, "HDMI"),
        0x1406 => (FAST, "DisplayPort"),
        0x1407 => (FAST, "USB-C"),
        _ => return None,
    })
}

#[cfg(any(windows, target_os = "linux"))]
fn series(product: u16) -> Option<u16> {
    port(product).map(|(model, _)| model)
}
pub fn connected() -> Vec<u16> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        // Enumerate every panel even while one editor is pinned to a stand.
        #[cfg(target_os = "linux")]
        let panels = platform::all_displays();
        #[cfg(windows)]
        let panels = platform::displays();
        panels
            .unwrap_or_default()
            .into_iter()
            .filter_map(|d| series(d.product))
            .collect()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    Vec::new()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Game,
    Temperature,
    Input,
    Multi,
    Adaptive,
    Counter,
    Hdr,
    Cinema,
}
use Field::*;
const FIELDS: [Field; 8] = [
    Game,
    Temperature,
    Input,
    Multi,
    Adaptive,
    Counter,
    Hdr,
    Cinema,
];
pub(super) fn controls(pid: u16) -> impl Iterator<Item = Control> {
    profile_controls(pid).filter(move |_| supported(pid))
}
pub(super) fn profile_controls(pid: u16) -> impl Iterator<Item = Control> {
    FIELDS
        .into_iter()
        .filter(move |&f| matches!(pid, STANDARD | FAST) && (f != Cinema || pid == FAST))
        .map(Control::Display)
}
pub const GAMES: [&str; 6] = ["Default", "FPS", "MMO", "Racing", "Streaming", "Custom"];
pub const COLORS: [&str; 6] = ["Normal", "Low Blue Light", "Warm", "Cool", "sRGB", "Custom"];
pub const INPUTS: [&str; 4] = ["Auto", "HDMI", "DisplayPort", "USB-C (Alt DP)"];
pub const LAYOUTS: [&str; 3] = ["Off", "PiP", "PBP"];
pub const CORNERS: [&str; 4] = ["Top left", "Top right", "Bottom left", "Bottom right"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gaming {
    pub preset: u8,
    pub brightness: u8,
    pub contrast: u8,
    pub overdrive: u8,
    pub gamma: u8,
    pub gamut: u8,
}
impl Gaming {
    pub fn preset(pid: u16, n: u8) -> Self {
        let (brightness, contrast, overdrive) = match n {
            1 => (50, 50, 2),
            2 => (70, 50, 1),
            3 => (60, 50, 2),
            4 => (80, 60, 1),
            _ => (if pid == STANDARD { 70 } else { 50 }, 50, 1),
        };
        Self {
            preset: n,
            brightness,
            contrast,
            overdrive,
            gamma: 2,
            gamut: 0,
        }
    }
    fn valid(self, pid: u16) -> bool {
        if self.preset != 5 {
            return self.preset < 5 && self == Self::preset(pid, self.preset);
        }
        self.brightness <= 100
            && self.contrast <= 100
            && self.overdrive <= 2
            && self.gamma <= 2
            && self.gamut <= 2
            && (self.gamut == 0 || pid == FAST)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Panel {
    Gaming(Gaming),
    Color {
        preset: u8,
        gain: [u8; 3],
    },
    Input(u8),
    Dual {
        mode: u8,
        input: u8,
        size: u8,
        position: u8,
    },
    Counter(u8),
    Enabled(bool),
}
impl Panel {
    pub fn description(self) -> String {
        let pick = |names: &[&str], i: u8| {
            names
                .get(i as usize)
                .copied()
                .unwrap_or("Unknown")
                .to_owned()
        };
        match self {
            Self::Gaming(v) => format!(
                "{} · {}% brightness · {}% contrast",
                pick(&GAMES, v.preset),
                v.brightness,
                v.contrast
            ),
            Self::Color {
                preset: 5,
                gain: [r, g, b],
            } => format!("Custom · R {r} · G {g} · B {b}"),
            Self::Color { preset, .. } => pick(&COLORS, preset),
            Self::Input(n) => pick(&INPUTS, n),
            Self::Dual { mode: 0, .. } | Self::Counter(0) | Self::Enabled(false) => "Off".into(),
            Self::Dual { mode, input, .. } => {
                format!("{} · {}", pick(&LAYOUTS, mode), pick(&INPUTS, input))
            }
            Self::Counter(n) => pick(&CORNERS, n - 1),
            Self::Enabled(true) => "On".into(),
        }
    }
}
impl Field {
    pub fn group(self) -> &'static str {
        match self {
            Game => "Game Mode",
            Temperature => "Color Temperature",
            Input => "Primary Input Source",
            Multi => "PiP",
            Adaptive => "Adaptive Sync",
            Counter => "Refresh Rate Counter",
            Hdr => "HDR",
            Cinema => "THX Cinema: Bright Room",
        }
    }
    pub fn tab(self, pid: u16) -> &'static str {
        match self {
            Game => "Gaming",
            Temperature | Cinema => "Color",
            Hdr if pid == FAST => "Color",
            _ => "Display",
        }
    }
    pub fn initial(self, pid: u16) -> Panel {
        match self {
            Game => Panel::Gaming(Gaming::preset(pid, 0)),
            Temperature => Panel::Color {
                preset: 0,
                gain: [50; 3],
            },
            Input => Panel::Input(0),
            Multi => Panel::Dual {
                mode: 0,
                input: 2,
                size: 0,
                position: 3,
            },
            Counter => Panel::Counter(0),
            Adaptive | Hdr | Cinema => Panel::Enabled(false),
        }
    }
    pub fn accepts(self, pid: u16, v: Panel) -> bool {
        match (self, v) {
            (Game, Panel::Gaming(g)) => g.valid(pid),
            (Temperature, Panel::Color { preset, gain }) => {
                preset <= 5 && gain.into_iter().all(|x| x <= 100)
            }
            (Input, Panel::Input(n)) => n <= 3,
            (Counter, Panel::Counter(n)) => n <= 4,
            (
                Multi,
                Panel::Dual {
                    mode,
                    input,
                    size,
                    position,
                },
            ) => mode <= 2 && (1..=3).contains(&input) && size <= 2 && position <= 3,
            (Cinema, Panel::Enabled(_)) => pid == FAST,
            (Adaptive | Hdr, Panel::Enabled(_)) => true,
            _ => false,
        }
    }
    pub fn interrupting(self) -> bool {
        matches!(self, Input | Multi | Adaptive | Hdr)
    }
}

// Read/write both use the same tables. Do not serialize native VCP codes in
// editable profiles. For example the firmware orders Racing before MMO.
#[cfg(any(windows, target_os = "linux"))]
mod io;
#[cfg(any(windows, target_os = "linux"))]
use io::{Bus, read, write};

// Translate the individual panel fields in older local files and imports.
// Retain unrepresented preferences. This projection cannot start an I/O job.
impl Field {
    pub fn preference(self, pid: u16, prefs: &crate::product::Preferences) -> Option<Panel> {
        use crate::product::{Preference, preference_key};
        let get = |label| prefs.get(&preference_key(self.tab(pid), self.group(), label));
        let choose = |label, options: &[&str]| {
            let Preference::Choice(s) = get(label)? else {
                return None;
            };
            options.iter().position(|v| *v == s).map(|n| n as u8)
        };
        let on = || {
            let Preference::Toggle(v) = get("Enabled")? else {
                return None;
            };
            Some(*v)
        };
        let v = match self {
            Game => {
                let n = choose("Preset", &GAMES)?;
                let mut g = Gaming::preset(pid, n);
                if n == 5 {
                    let number = |label| {
                        let Preference::Number(x) = get(label)? else {
                            return None;
                        };
                        u8::try_from(*x).ok()
                    };
                    g.brightness = number("Screen Brightness").unwrap_or(g.brightness);
                    g.contrast = number("Screen Contrast").unwrap_or(g.contrast);
                    g.overdrive =
                        choose("Overdrive", &["Off", "Weak", "Strong"]).unwrap_or(g.overdrive);
                    g.gamma = choose("Gamma", &["1.4", "1.8", "2.2"]).unwrap_or(g.gamma);
                }
                Panel::Gaming(g)
            }
            Temperature => Panel::Color {
                preset: choose("Preset", &COLORS)?,
                gain: [50; 3],
            },
            Input => Panel::Input(choose(
                "Input Source",
                &["Auto", "HDMI", "Display Port", "USB C (Alt DP)"],
            )?),
            Multi => Panel::Dual {
                mode: if on()? {
                    choose("Mode", &["PiP", "PBP"]).unwrap_or(0) + 1
                } else {
                    0
                },
                input: [2, 1, 3][choose("Input Source", &["DisplayPort", "HDMI", "USB-C"])
                    .unwrap_or(0) as usize],
                size: 0,
                position: 3,
            },
            Counter => Panel::Counter(u8::from(on()?)),
            Hdr | Cinema | Adaptive => Panel::Enabled(on()?),
        };
        self.accepts(pid, v).then_some(v)
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests;
