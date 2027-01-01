//! USB usage tables and hardware action encoding.
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub mod combined;
pub mod input;
pub mod keycodes;
pub mod keymaps;
mod loops;
pub mod motion;
use input::{CONTROLLER, SCROLL, SPECIAL};
mod nested;
pub mod parts;
pub mod playback;
pub mod switch;

/// Some firmware echoes a different payload length on reads. Compare the
/// action type and all five data bytes. Keep the raw report for rollback.
pub fn key_action(mut report: [u8; 7]) -> [u8; 7] {
    report[1] = 0;
    report
}

pub(crate) fn assigned_macro(action: &[u8; 7]) -> Option<u16> {
    ActionKind::from_report(action)
        .is_some_and(ActionKind::is_macro)
        .then(|| u16::from_be_bytes([action[2], action[3]]))
}

/// These discriminants are the stable numeric IDs used by saved profiles.
/// They are independent of the device action codes in HID reports.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(try_from = "u8", into = "u8")]
#[repr(u8)]
pub enum ActionKind {
    Disabled = 0,
    Mouse = 1,
    Shortcut = 2,
    MacroRepeat = 3,
    MacroHeld = 4,
    MacroToggle = 5,
    Dpi = 6,
    Profile = 7,
    Media = 8,
    DoubleClick = 9,
    HyperShift = 10,
    TurboKey = 11,
    TurboMouse = 12,
    WheelMode = 13,
    SavedSetting = 14,
    DpiClutch = 15,
    DpiStage = 16,
    ProfileSlot = 17,
    ScrollStage = 18,
    Controller = 19,
    NativeDefault = 20,
    Perfect180 = 21,
    LocalKeymap = 22,
    /// Host scheduler only. No corresponding onboard report opcode.
    MacroQueue = 23,
}

impl From<ActionKind> for u8 {
    fn from(kind: ActionKind) -> Self {
        kind as u8
    }
}

impl TryFrom<u8> for ActionKind {
    type Error = String;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|kind| u8::from(*kind) == value)
            .ok_or_else(|| format!("Unknown saved action {value}"))
    }
}

impl ActionKind {
    pub const ALL: [Self; 24] = [
        Self::Disabled,
        Self::Mouse,
        Self::Shortcut,
        Self::MacroRepeat,
        Self::MacroHeld,
        Self::MacroToggle,
        Self::Dpi,
        Self::Profile,
        Self::Media,
        Self::DoubleClick,
        Self::HyperShift,
        Self::TurboKey,
        Self::TurboMouse,
        Self::WheelMode,
        Self::SavedSetting,
        Self::DpiClutch,
        Self::DpiStage,
        Self::ProfileSlot,
        Self::ScrollStage,
        Self::Controller,
        Self::NativeDefault,
        Self::Perfect180,
        Self::LocalKeymap,
        Self::MacroQueue,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Mouse => "Mouse",
            Self::Shortcut => "Shortcut",
            Self::MacroRepeat => "Macro • repeat",
            Self::MacroHeld => "Macro • held",
            Self::MacroToggle => "Macro • toggle",
            Self::MacroQueue => "Macro • queue",
            Self::Dpi => "DPI",
            Self::Profile => "Profile",
            Self::Media => "Media",
            Self::DoubleClick => "Double click",
            Self::HyperShift => "HyperShift",
            Self::TurboKey => "Turbo key",
            Self::TurboMouse => "Turbo mouse",
            Self::WheelMode => "Switch scroll mode",
            Self::ScrollStage => "Scrolling",
            Self::Controller => "Controller",
            Self::NativeDefault => "Device default",
            Self::Perfect180 => "Perfect 180",
            Self::LocalKeymap => "Switch Keymap",
            Self::SavedSetting => "Saved setting",
            Self::DpiClutch => "DPI clutch",
            Self::DpiStage => "DPI stage",
            Self::ProfileSlot => "Profile slot",
        }
    }

    pub fn is_macro(self) -> bool {
        matches!(
            self,
            Self::MacroRepeat | Self::MacroHeld | Self::MacroToggle | Self::MacroQueue
        )
    }

    pub fn is_turbo(self) -> bool {
        matches!(self, Self::TurboKey | Self::TurboMouse)
    }

    /// Distinguish the DPI and profile subcommands before decoding payloads.
    pub fn from_report(report: &[u8; 7]) -> Option<Self> {
        Some(match report[0] {
            0 => Self::Disabled,
            1 => Self::Mouse,
            2 => Self::Shortcut,
            3 => Self::MacroRepeat,
            4 => Self::MacroHeld,
            5 => Self::MacroToggle,
            6 if report[2] == 5 => Self::DpiClutch,
            6 if report[2] == 3 => Self::DpiStage,
            6 => Self::Dpi,
            7 if report[2] == 3 => Self::ProfileSlot,
            7 => Self::Profile,
            10 => Self::Media,
            11 => Self::DoubleClick,
            12 => Self::HyperShift,
            13 => Self::TurboKey,
            14 => Self::TurboMouse,
            16 if label(CONTROLLER, report[2].into()) != "?" && report[3..] == [0; 4] => {
                Self::Controller
            }
            9 | 17
                if label(SPECIAL, u16::from_be_bytes([report[0], report[2]])) != "?"
                    && report[3..] == [0; 4] =>
            {
                Self::NativeDefault
            }
            22 if report[1] == 4
                && report[2] <= 1
                && (100..=5000).contains(&u16::from_be_bytes([report[3], report[4]]))
                && report[5] <= 1
                && report[6] == 0 =>
            {
                Self::Perfect180
            }
            18 if report[2] == 1 => Self::WheelMode,
            18 if label(SCROLL, report[2].into()) != "?" => Self::ScrollStage,
            _ => return None,
        })
    }
}

pub const MICE: &[(u16, &str)] = &[
    (1, "Left click"),
    (2, "Right click"),
    (3, "Middle click"),
    (4, "Back"),
    (5, "Forward"),
    (9, "Wheel up"),
    (10, "Wheel down"),
    (104, "Scroll left"),
    (105, "Scroll right"),
];
pub const MEDIA: &[(u16, &str)] = &[
    (0xe2, "Mute"),
    (0xe9, "Volume up"),
    (0xea, "Volume down"),
    (0xcd, "Play / pause"),
    (0xb5, "Next track"),
    (0xb6, "Previous track"),
    (0xb7, "Stop"),
    (0xb8, "Eject media"),
    (0x29f, "Cycle apps"),
    (0x221, "Search"),
    (0x224, "Browser back"),
    (0x225, "Browser forward"),
    (0x192, "Calculator"),
    (0x18a, "Mail"),
    (0x6f, "Display brightness up"),
    (0x70, "Display brightness down"),
];
pub const DPI: &[(u16, &str)] = &[
    (1, "Next"),
    (2, "Previous"),
    (6, "Cycle up"),
    (7, "Cycle down"),
];
pub const SLOTS: &[(u16, &str)] = &[
    (1, "Next"),
    (2, "Previous"),
    (4, "Cycle up"),
    (5, "Cycle down"),
];
pub const KEYS: &[&str] = &[
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "0",
    "Enter",
    "Escape",
    "Backspace",
    "Tab",
    "Space",
    "-",
    "=",
    "[",
    "]",
    "\\",
    "Non-US #",
    ";",
    "'",
    "`",
    ",",
    ".",
    "/",
    "Caps Lock",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "Print Screen",
    "Scroll Lock",
    "Pause",
    "Insert",
    "Home",
    "Page Up",
    "Delete",
    "End",
    "Page Down",
    "Right",
    "Left",
    "Down",
    "Up",
    "Num Lock",
    "Pad /",
    "Pad *",
    "Pad -",
    "Pad +",
    "Pad Enter",
    "Pad 1",
    "Pad 2",
    "Pad 3",
    "Pad 4",
    "Pad 5",
    "Pad 6",
    "Pad 7",
    "Pad 8",
    "Pad 9",
    "Pad 0",
    "Pad .",
    "Non-US \\",
    "Menu",
    "Power",
    "Pad =",
    "F13",
    "F14",
    "F15",
    "F16",
    "F17",
    "F18",
    "F19",
    "F20",
    "F21",
    "F22",
    "F23",
    "F24",
];
pub const MODS: &[&str] = &[
    "Ctrl",
    "Shift",
    "Alt",
    "Super",
    "Right Ctrl",
    "Right Shift",
    "Right Alt",
    "Right Super",
];
pub fn key_name(k: u8) -> &'static str {
    if k >= 224 {
        MODS.get((k - 224) as usize).copied().unwrap_or("?")
    } else {
        KEYS.get(k.wrapping_sub(4) as usize).copied().unwrap_or("?")
    }
}
pub fn key_id(s: &str) -> Option<u8> {
    KEYS.iter()
        .position(|x| x.eq_ignore_ascii_case(s))
        .map(|i| i as u8 + 4)
}
pub fn label(choices: &[(u16, &'static str)], v: u16) -> &'static str {
    choices.iter().find(|c| c.0 == v).map_or("?", |x| x.1)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Binding {
    pub kind: ActionKind,
    pub value: u16,
    pub mods: u8,
    pub count: u8,
}
impl Default for Binding {
    fn default() -> Self {
        Self {
            kind: ActionKind::Shortcut,
            value: 4,
            mods: 0,
            count: 1,
        }
    }
}
impl Binding {
    pub const REPEAT_RATE: u8 = 7;

    pub fn new(kind: ActionKind) -> Self {
        Self {
            kind,
            count: if kind.is_turbo() {
                Self::REPEAT_RATE
            } else {
                1
            },
            value: match kind {
                ActionKind::MacroQueue => 0,
                ActionKind::Shortcut | ActionKind::TurboKey => 4,
                ActionKind::Media => 0xe2,
                ActionKind::DpiClutch => 800,
                ActionKind::Controller => 32,
                ActionKind::Perfect180 => 2000,
                ActionKind::NativeDefault => 0x1103,
                ActionKind::ScrollStage => 4,
                _ => 1,
            },
            ..Self::default()
        }
    }

    /// Populate the editor only if it can represent the action losslessly.
    /// Some firmware does not echo the payload length consistently.
    pub fn from_report(report: &[u8; 7]) -> Option<Self> {
        use ActionKind::*;
        let [_, _, x, y, z, a, _] = *report;
        let kind = ActionKind::from_report(report)?;
        let mut out = Self::new(kind);
        let rate = |hi, lo| {
            let period = u16::from_be_bytes([hi, lo]);
            1000u16
                .checked_div(period)
                .and_then(|hz| u8::try_from(hz).ok())
        };
        match kind {
            Disabled | DoubleClick | HyperShift | WheelMode => (),
            Mouse | Dpi | Profile | ScrollStage | Controller => out.value = x.into(),
            Perfect180 => {
                out.mods = x;
                out.value = u16::from_be_bytes([y, z]);
            }
            NativeDefault => out.value = u16::from_be_bytes([report[0], x]),
            Shortcut | TurboKey => {
                out.mods = x;
                out.value = y.into();
                if kind == TurboKey {
                    out.count = rate(z, a)?;
                }
            }
            TurboMouse => {
                out.value = x.into();
                out.count = rate(y, z)?;
            }
            MacroRepeat | MacroHeld | MacroToggle | Media => {
                out.value = u16::from_be_bytes([x, y]);
                if kind == MacroRepeat {
                    out.count = z;
                }
            }
            DpiStage | ProfileSlot => out.value = y.into(),
            DpiClutch => out.value = u16::from_be_bytes([y, z]),
            SavedSetting | LocalKeymap | MacroQueue => return None,
        }
        let encoded = out.encode().ok()?;
        (key_action(encoded) == key_action(*report)).then_some(out)
    }

    /// Onboard Turbo actions store the interval as an integer number of
    /// milliseconds. Several fast settings can share the same interval.
    pub fn repeat_period_ms(&self) -> u16 {
        1000 / u16::from(self.count.max(1))
    }

    pub fn encode(&self) -> Result<[u8; 7]> {
        use ActionKind::*;
        let Self {
            kind,
            value: v,
            mods: m,
            count: n,
        } = *self;
        let [h, l] = v.to_be_bytes();
        let [a, b] = self.repeat_period_ms().to_be_bytes();
        let mut data = [0; 7];
        let (code, payload): (u8, &[u8]) = match kind {
            Disabled | SavedSetting => (0, &[]),
            Mouse if label(MICE, v) != "?" => (1, &[l]),
            Shortcut if h == 0 && key_name(l) != "?" => (2, &[m, l]),
            MacroRepeat if v > 0 && n > 0 => (3, &[h, l, n]),
            MacroHeld if v > 0 => (4, &[h, l]),
            MacroToggle if v > 0 => (5, &[h, l]),
            Dpi if label(DPI, v) != "?" => (6, &[l]),
            Profile if label(SLOTS, v) != "?" => (7, &[l]),
            Media if label(MEDIA, v) != "?" => (10, &[h, l]),
            DoubleClick => (11, &[1]),
            HyperShift => (12, &[1]),
            TurboKey if h == 0 && key_name(l) != "?" && n > 0 => (13, &[m, l, a, b]),
            TurboMouse if label(MICE, v) != "?" && n > 0 => (14, &[l, a, b]),
            WheelMode => (18, &[1]),
            ScrollStage if label(SCROLL, v) != "?" => (18, &[l]),
            NativeDefault if label(SPECIAL, v) != "?" => (h, &[l]),
            // Only a foreground transition can set the last flag. Neither
            // importing a profile nor saving one makes the turn active.
            Perfect180 if m <= 1 && (100..=5000).contains(&v) && n == 1 => (22, &[m, h, l, 0]),
            Controller if label(CONTROLLER, v) != "?" => (16, &[l]),
            DpiClutch if (100..=50000).contains(&v) => (6, &[5, h, l, h, l]),
            DpiStage if (1..=5).contains(&v) => (6, &[3, l]),
            ProfileSlot if (1..=5).contains(&v) => (7, &[3, l]),
            _ => bail!("Invalid button action"),
        };
        data[0] = code;
        data[1] = payload.len() as u8;
        data[2..2 + payload.len()].copy_from_slice(payload);
        Ok(data)
    }
}
pub fn describe(d: &[u8; 7], name: impl Fn(u16) -> String) -> String {
    use ActionKind::*;
    let [code, _, x, y, z, _, _] = *d;
    let v = u16::from_be_bytes([x, y]);
    let Some(kind) = ActionKind::from_report(d) else {
        return format!("Device action {code:02X}");
    };
    match kind {
        Disabled | DoubleClick | HyperShift | WheelMode | SavedSetting | LocalKeymap
        | MacroQueue => kind.label().into(),
        Mouse | TurboMouse => format!(
            "{}{}",
            if kind.is_turbo() { "Turbo " } else { "" },
            label(MICE, x as u16)
        ),
        Shortcut | TurboKey => {
            let mut parts = Vec::new();
            if kind.is_turbo() {
                parts.push("Turbo")
            }
            for (i, t) in MODS.iter().enumerate() {
                if x & (1 << i) != 0 {
                    parts.push(*t)
                }
            }
            parts.push(key_name(y));
            parts.join(" + ")
        }
        MacroRepeat => format!("{} × {z}", name(v)),
        MacroHeld => format!("{} · held", name(v)),
        MacroToggle => format!("{} · toggle", name(v)),
        DpiClutch => format!("DPI clutch {}", u16::from_be_bytes([y, z])),
        DpiStage => format!("DPI stage {y}"),
        ScrollStage => label(SCROLL, x.into()).into(),
        NativeDefault => label(SPECIAL, u16::from_be_bytes([code, x])).into(),
        Perfect180 => format!(
            "Perfect 180 · {} · {}",
            if x == 0 { "Right" } else { "Left" },
            u16::from_be_bytes([y, z])
        ),
        Controller => label(CONTROLLER, x.into()).into(),
        Dpi => format!("DPI {}", label(DPI, x as u16)),
        ProfileSlot => format!("Profile {y}"),
        Profile => format!("Profile {}", label(SLOTS, x as u16)),
        Media => label(MEDIA, v).into(),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroPart {
    Sequence,
    Press,
    Hold,
    Release,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Media(u16),
    Audio(crate::catalog::levels::MicAction),
    Switch(Box<switch::Action>),
    Down(u8),
    Up(u8),
    Buttons(u8),
    Wheel(bool),
    /// True scrolls right. The mouse macro format only has a vertical wheel.
    HorizontalWheel(bool),
    /// Paired press (true) and release (false) of the double-click function.
    DoubleClick(bool),
    Delay(u32),
    /// Inclusive range in milliseconds. Keep both endpoints in local drafts.
    RandomDelay(u32, u32),
    Cursor(u16, u16),
    /// Normalized coordinates within the playback window, or offsets in
    /// logical pixels from the cursor at the start of playback.
    Foreground(u16, u16),
    Offset(i32, i32),
    Path(std::sync::Arc<motion::Stroke>),
    Part(MacroPart),
    /// Total passes through the enclosed events, including the first.
    LoopStart(u32),
    LoopEnd,
    Text(String),
    /// A new mouse row has a direction but no physical button yet.
    UnassignedMouse(bool),
    /// A single edited endpoint has no corresponding absolute button
    /// mask. Preserve its direction for undo and repair in the editor.
    MouseEdge(u8, bool),
    /// Local editor data only. Loading a draft never runs anything.
    Launch {
        website: bool,
        target: String,
    },
    RunCommand(String),
    /// A verified library link. Earlier passive rows carried a name that
    /// could disagree with the final name chosen during import.
    #[serde(rename = "MacroRef")]
    Macro(String),
    #[serde(rename = "Macro")]
    LegacyMacro(String),
    /// Signed device counts for one relative report from an onboard macro.
    /// Never reinterpret a saved screen position or a desktop pixel offset.
    MouseDelta(i16, i16),
}
impl Step {
    pub fn label(&self) -> String {
        match *self {
            Self::UnassignedMouse(_) | Self::Down(0) | Self::Up(0) => "Unassigned".into(),
            Self::Down(k) => format!("Press   {}", key_name(k)),
            Self::Up(k) => format!("Release   {}", key_name(k)),
            Self::MouseEdge(bit, down) => format!(
                "{} mouse button {} · incomplete",
                if down { "Press" } else { "Release" },
                bit.trailing_zeros() + 1
            ),
            Self::Buttons(0) => "Release mouse buttons".into(),
            Self::Buttons(m) => format!(
                "Hold   {}",
                [
                    "Left click",
                    "Right click",
                    "Middle click",
                    "Back",
                    "Forward"
                ]
                .into_iter()
                .enumerate()
                .filter(|(i, _)| m & (1 << i) != 0)
                .map(|(_, s)| s)
                .collect::<Vec<_>>()
                .join(" + ")
            ),
            Self::Wheel(up) => if up { "Scroll up" } else { "Scroll down" }.into(),
            Self::HorizontalWheel(right) => {
                if right { "Scroll right" } else { "Scroll left" }.into()
            }
            Self::DoubleClick(true) => "Press   Double Click".into(),
            Self::DoubleClick(false) => "Release   Double Click".into(),
            Self::Switch(ref s) => s.label(),
            Self::Audio(a) => a.name().into(),
            Self::Media(0) => "Release media key".into(),
            Self::Media(v) => label(MEDIA, v).into(),
            Self::Delay(d) => format!("Wait   {d} ms"),
            Self::RandomDelay(low, high) => format!("Wait   {low}–{high} ms"),
            Self::Cursor(x, y) => format!("Cursor   {x}, {y}"),
            Self::MouseDelta(x, y) => format!("Mouse delta   {x}, {y}"),
            Self::Foreground(x, y) => format!("Foreground   {x}, {y}"),
            Self::Path(ref path) => {
                format!("Mouse Movement   {:.3}s", path.duration() as f64 / 1000.)
            }
            Self::Offset(x, y) => format!("Start point   {x:+}, {y:+}"),
            Self::Part(ref p) => match p {
                MacroPart::Sequence => "Next press",
                MacroPart::Press => "Press",
                MacroPart::Hold => "Hold",
                MacroPart::Release => "Release",
            }
            .into(),
            Self::LoopStart(_) => "Start Loop".into(),
            Self::LoopEnd => "End Loop".into(),
            Self::Text(ref text) if text.is_empty() => "Text Function".into(),
            Self::Text(ref text) => text.clone(),
            Self::Launch { website: true, .. } => "Launch Website".into(),
            Self::Launch { website: false, .. } => "Launch Program".into(),
            Self::RunCommand(_) => "Run Command".into(),
            Self::Macro(ref name) | Self::LegacyMacro(ref name) if name.is_empty() => {
                "Choose macro".into()
            }
            Self::Macro(ref name) | Self::LegacyMacro(ref name) => name.clone(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sequence {
    pub name: String,
    pub steps: Vec<Step>,
}
impl Default for Sequence {
    fn default() -> Self {
        Self {
            name: "New macro".into(),
            steps: Vec::new(),
        }
    }
}
impl Sequence {
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.encode_and_count().map(|(data, _)| data)
    }
    /// The macro header records the number of wire events, excluding editor rows.
    pub fn encode_and_count(&self) -> Result<(Vec<u8>, usize)> {
        ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 99 && !self.name.contains('\0'),
            "Use a macro name of 1–99 bytes"
        );
        let steps = self.wire_steps()?;
        let mut bytes = Vec::new();
        let mut held = BTreeSet::new();
        let mut buttons = 0;
        let mut media = 0;
        for step in steps.iter() {
            match *step {
                Step::Media(code) => {
                    ensure!(
                        code == 0 || label(MEDIA, code) != "?",
                        "Unsupported media key"
                    );
                    media = code;
                    bytes.push(5);
                    bytes.extend(code.to_be_bytes());
                }
                Step::Down(k) => {
                    ensure!(
                        key_name(k) != "?" && held.insert(k),
                        "Duplicate or invalid key press"
                    );
                    bytes.extend([1, k])
                }
                Step::Up(k) => {
                    ensure!(held.remove(&k), "Missing key press before release");
                    bytes.extend([2, k])
                }
                Step::Buttons(m) => {
                    ensure!(m <= 31, "Unknown mouse button");
                    buttons = m;
                    bytes.extend([8, m])
                }
                Step::Wheel(up) => bytes.extend([10, if up { 1 } else { 255 }]),
                Step::Delay(ms) => {
                    let n = (32 - ms.leading_zeros()).div_ceil(8).max(1) as usize;
                    bytes.push(16 + n as u8);
                    bytes.extend(&ms.to_be_bytes()[4 - n..])
                }
                // Synapse's OBM encoder stores relative mouseMove coordinates
                // as two big-endian words. Screen positions never reach it.
                Step::MouseDelta(x, y) => {
                    bytes.push(21);
                    bytes.extend(x.to_be_bytes());
                    bytes.extend(y.to_be_bytes())
                }
                Step::LoopStart(_)
                | Step::LoopEnd
                | Step::RandomDelay(_, _)
                | Step::HorizontalWheel(_)
                | Step::Foreground(..)
                | Step::Cursor(..)
                | Step::Path(_)
                | Step::Offset(..)
                | Step::Part(_)
                | Step::DoubleClick(_)
                | Step::Text(_)
                | Step::UnassignedMouse(_)
                | Step::MouseEdge(..)
                | Step::Audio(_)
                | Step::Switch(_)
                | Step::Launch { .. }
                | Step::RunCommand(_)
                | Step::LegacyMacro(_)
                | Step::Macro(_) => {
                    bail!("Unexpected editor row")
                }
            }
        }
        ensure!(
            buttons == 0 && media == 0 && held.is_empty(),
            "Release held keys and mouse buttons first"
        );
        Ok((bytes, steps.len()))
    }
    pub fn decode(name: String, bytes: &[u8]) -> Result<Self> {
        let mut it = bytes.iter().copied();
        let mut steps = Vec::new();
        while let Some(op) = it.next() {
            let mut take = || it.next().ok_or_else(|| anyhow::anyhow!("Truncated macro"));
            steps.push(match op {
                1 => Step::Down(take()?),
                2 => Step::Up(take()?),
                5 => Step::Media(u16::from_be_bytes([take()?, take()?])),
                8 => Step::Buttons(take()?),
                10 => Step::Wheel(match take()? {
                    1 => true,
                    255 => false,
                    _ => bail!("Invalid wheel value"),
                }),
                17..=20 => {
                    let mut n = 0;
                    for _ in 16..op {
                        n = (n << 8) | u32::from(take()?)
                    }
                    Step::Delay(n)
                }
                21 => Step::MouseDelta(
                    i16::from_be_bytes([take()?, take()?]),
                    i16::from_be_bytes([take()?, take()?]),
                ),
                _ => bail!("Unknown macro opcode {op:02X}. Original left intact"),
            })
        }
        Ok(Self { name, steps })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_movement_round_trips_signed_counts_and_rejects_desktop_positions() -> Result<()> {
        let bytes = [0x15, 0x07, 0xd0, 0, 0, 0x15, 0xf8, 0x30, 0xff, 0xff];
        let mut seq = Sequence::decode("Movement".into(), &bytes)?;
        assert_eq!(
            seq.steps,
            [Step::MouseDelta(2000, 0), Step::MouseDelta(-2000, -1)]
        );
        assert_eq!(seq.encode()?, bytes);
        assert!(Sequence::decode(String::new(), &bytes[..9]).is_err());
        let stored: Sequence = serde_json::from_slice(&serde_json::to_vec(&seq)?)?;
        assert_eq!(stored, seq);
        assert!(seq.local_steps(&[], |_, _| Ok(())).is_err());
        for step in [
            Step::Cursor(2000, 0),
            Step::Offset(2000, 0),
            Step::Foreground(2000, 0),
        ] {
            seq.steps = vec![step, Step::Delay(8)];
            assert!(seq.encode().is_err());
            assert_eq!(seq.local_steps(&[], |_, _| Ok(()))?, seq.steps);
        }
        Ok(())
    }

    #[test]
    fn macro_round_trip() {
        let mut seq = Sequence {
            steps: vec![
                Step::Down(225),
                Step::Down(7),
                Step::Up(7),
                Step::Up(225),
                Step::Buttons(3),
                Step::Buttons(0),
                Step::Wheel(false),
                Step::MouseDelta(301, -800),
                Step::Media(0xcd),
                Step::Media(0),
            ],
            ..Sequence::default()
        };
        seq.steps
            .extend([0, 255, 256, 65535, 65536, u32::MAX].map(Step::Delay));
        let bytes = seq.encode().unwrap();
        assert_eq!(Sequence::decode(seq.name.clone(), &bytes).unwrap(), seq);
        assert!(Sequence::decode("".into(), &[18, 1]).is_err());
        seq.steps.push(Step::Down(4));
        assert!(seq.encode().is_err());
    }
    #[test]
    fn persisted_action_ids_round_trip_independently_of_device_codes() {
        let codes = [
            0, 1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 18, 0, 6, 6, 7, 18, 16, 17, 22,
        ];
        for (id, kind) in ActionKind::ALL.into_iter().enumerate() {
            let action = Binding::new(kind);
            let count = if matches!(kind, ActionKind::TurboKey | ActionKind::TurboMouse) {
                // A legacy explicit rate of 1 must survive the change in editor default.
                let saved =
                    serde_json::json!({"kind":id, "value":action.value, "count":1, "mods":0});
                let old: Binding = serde_json::from_value(saved.clone()).unwrap();
                assert_eq!(old.count, 1);
                assert_eq!(old.repeat_period_ms(), 1000);
                assert_eq!(serde_json::to_value(old).unwrap(), saved);
                7
            } else {
                1
            };
            let saved =
                serde_json::json!({"kind":id, "value":action.value, "count":count, "mods":0});
            assert_eq!(
                serde_json::from_value::<Binding>(saved.clone()).unwrap(),
                action
            );
            assert_eq!(serde_json::to_value(&action).unwrap(), saved);
            if matches!(kind, ActionKind::LocalKeymap | ActionKind::MacroQueue) {
                assert!(action.encode().is_err());
                continue;
            }
            let report = action.encode().unwrap();
            assert_eq!(report[0], codes[id]);
            if kind != ActionKind::SavedSetting {
                assert_eq!(Binding::from_report(&report), Some(action));
            }
        }
        assert!(
            serde_json::from_value::<ActionKind>(serde_json::json!(ActionKind::ALL.len())).is_err()
        );
        for bad in ["256", "-1", r#""MacroRepeat""#] {
            assert!(serde_json::from_str::<ActionKind>(bad).is_err());
        }
    }

    #[test]
    fn legacy_profile_keeps_named_local_and_onboard_assignments() {
        let mut saved = serde_json::to_value(crate::model::Profile::default()).unwrap();
        saved["maps"] = serde_json::json!({
            "64":{"kind":2,"value":33,"mods":0,"count":1},
            "65":{"kind":3,"value":0,"mods":0,"count":7},
            "321":{"kind":4,"value":507,"mods":0,"count":1},
            "322":{"kind":14,"value":1,"mods":0,"count":1}
        });
        saved["macro_names"] = serde_json::json!({"65":"Local action","321":"Mouse action"});
        let profile: crate::model::Profile = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(profile.maps[&64].kind, ActionKind::Shortcut);
        assert_eq!(profile.maps[&65].kind, ActionKind::MacroRepeat);
        assert_eq!(profile.maps[&321].kind, ActionKind::MacroHeld);
        assert_eq!(profile.maps[&322].kind, ActionKind::SavedSetting);
        assert_eq!(serde_json::to_value(&profile).unwrap(), saved);
    }

    #[test]
    fn onboard_repeat_preserves_period_even_when_labels_coincide() {
        for kind in [ActionKind::TurboKey, ActionKind::TurboMouse] {
            let mut b = Binding::new(kind);
            assert_eq!((b.count, b.repeat_period_ms()), (7, 142));
            let mut periods = std::collections::BTreeSet::new();
            for count in 1..=50 {
                b.count = count;
                let bytes = b.encode().unwrap();
                let period = b.repeat_period_ms();
                periods.insert(period);
                let end = usize::from(bytes[1]) + 2;
                assert_eq!(bytes[end - 2..end], period.to_be_bytes());
                let parsed = Binding::from_report(&bytes).unwrap();
                assert_eq!(parsed.repeat_period_ms(), period);
                if count <= 20 {
                    assert_eq!(parsed, b)
                }
            }
            assert_eq!(periods.len(), 43);
        }
        assert_eq!(Binding::new(ActionKind::MacroRepeat).count, 1);
    }

    #[test]
    fn decode_preserves_wire_payload_and_rejects_ambiguous_assignments() {
        for report in [
            [2, 2, 0x41, 4, 0, 0, 0],
            [3, 3, 1, 2, 9, 0, 0],
            [13, 4, 3, 4, 0, 142, 0],
            [14, 3, 2, 0, 125, 0, 0],
            [6, 5, 5, 3, 32, 3, 32],
            [6, 2, 3, 4, 0, 0, 0],
            [7, 2, 3, 5, 0, 0, 0],
        ] {
            assert_eq!(
                Binding::from_report(&report).unwrap().encode().unwrap(),
                report
            );
        }
        assert!(Binding::from_report(&[6, 5, 5, 3, 32, 1, 100]).is_none());
        assert!(Binding::from_report(&[13, 4, 0, 4, 0, 0, 0]).is_none());
        assert!(Binding::from_report(&[99; 7]).is_none());
    }
}
pub fn type_text(text: &str) -> Result<Vec<Step>> {
    let mut steps = Vec::new();
    for ch in text.chars() {
        let shifted = "!@#$%^&*()_+{}|:\"~<>?";
        let plain = "1234567890-=[]\\;'\u{60},./";
        let (key, shift) = if let Some(i) = shifted.find(ch) {
            (key_id(&plain[i..i + 1]), true)
        } else {
            let id = match ch {
                ' ' => Some(44),
                '\t' => Some(43),
                '\n' => Some(40),
                _ => key_id(&ch.to_string()),
            };
            (id, ch.is_ascii_uppercase())
        };
        let k =
            key.ok_or_else(|| anyhow::anyhow!("Only US keyboard characters can be inserted"))?;
        if shift {
            steps.push(Step::Down(225))
        }
        steps.extend([Step::Down(k), Step::Up(k)]);
        if shift {
            steps.push(Step::Up(225))
        }
    }
    Ok(steps)
}
#[test]
fn text_expansion() {
    assert_eq!(
        type_text("A!").unwrap(),
        vec![
            Step::Down(225),
            Step::Down(4),
            Step::Up(4),
            Step::Up(225),
            Step::Down(225),
            Step::Down(30),
            Step::Up(30),
            Step::Up(225)
        ]
    );
    assert!(type_text("€").is_err());
}
