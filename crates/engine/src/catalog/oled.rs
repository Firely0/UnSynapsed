//! Screen controls shared by the keyboard and the receiver display.
//! Keep flash transfers separate. Changing an active item selects content
//! that is already on the display and must never erase an image.
use super::{Control, Link, Value};
mod content;
mod port;
mod presets;
pub use presets::Preset;
pub mod audio;
mod session;
pub mod stats;
mod upload;
pub use content::{Banner, HEIGHT, Kind, Picture, Slot, WIDTH};
pub use session::{Edit, Progress, Request, Shows, View};
pub use upload::LANGUAGES;

pub fn supported(pid: u16) -> bool {
    matches!(pid, 0x2b3 | 0x2b4 | RECEIVER)
}
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Setting {
    Brightness,
    Home,
    Dim,
    Active,
    Saver,
    Warning,
}

const BOTH: [Setting; 5] = [
    Setting::Active,
    Setting::Brightness,
    Setting::Home,
    Setting::Dim,
    Setting::Saver,
];
pub const RECEIVER: u16 = 0x568;
pub(super) fn controls(pid: u16) -> impl Iterator<Item = Control> {
    BOTH.into_iter()
        .chain([Setting::Warning])
        .filter(move |s| s.supports(pid))
        .map(Control::Oled)
}

impl Setting {
    fn supports(self, pid: u16) -> bool {
        matches!(pid, 0x2b3 | 0x2b4) || pid == RECEIVER && self != Self::Warning
    }
    pub fn tab(self) -> &'static str {
        match self {
            Self::Warning => "Power",
            _ => "OLED",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Brightness => "OLED Brightness",
            Self::Home => "Time to Home Screen",
            Self::Dim => "Dim OLED Display",
            Self::Active => "Home Screen Display",
            Self::Saver => "Screen Saver",
            Self::Warning => "Low Battery Warning Display",
        }
    }
    pub fn matches(self, group: &str, label: &str) -> bool {
        group == self.group()
            && match self {
                Self::Warning => matches!(label, "Enabled" | "Battery Level"),
                Self::Active => matches!(label, "Enabled" | "Display"),
                Self::Brightness => label == "Brightness",
                Self::Home | Self::Dim => label == "Timeout",
                Self::Saver => label == "Screen Saver",
            }
    }
    pub fn minimum(pid: u16) -> u8 {
        if pid == RECEIVER { 30 } else { 20 }
    }
    pub fn choices(self, pid: u16) -> &'static [u8] {
        match self {
            Self::Active => &[0, 1, 2, 3, 4, 5, 6, 7],
            Self::Home if pid == RECEIVER => &[1, 2, 3, 4],
            Self::Dim | Self::Home => &[0, 1, 2, 3, 4],
            Self::Saver => &[0, 1, 2, 3],
            Self::Warning => &[0, 10, 20, 30, 40, 50],
            Self::Brightness => &[],
        }
    }
    pub fn describe(self, n: u8) -> String {
        match self {
            Self::Active => [
                "Animation",
                "Image",
                "Banner",
                "Device Info",
                "Emote",
                "Audio Display",
                "System Info",
                "Off",
            ]
            .get(usize::from(n))
            .unwrap_or(&"Unknown")
            .to_string(),
            Self::Saver => ["Off", "Triple-headed snake", "Wordmark", "Mascot"]
                .get(usize::from(n))
                .unwrap_or(&"Unknown")
                .to_string(),
            Self::Home if n == 0 => "Never".into(),
            Self::Home => format!("{} s", u16::from(n) * 5),
            Self::Dim | Self::Warning if n == 0 => "Off".into(),
            Self::Dim => format!("{n} min"),
            _ => format!("{n}%"),
        }
    }
    pub fn base(self) -> Value {
        Value::Oled(
            self,
            match self {
                Self::Brightness => 100,
                Self::Dim | Self::Home => 1,
                Self::Warning => 20,
                _ => 0,
            },
        )
    }
    pub fn accepts(self, pid: u16, value: Value) -> bool {
        let Value::Oled(setting, n) = value else {
            return false;
        };
        if setting != self || !self.supports(pid) {
            return false;
        }
        if self == Self::Brightness {
            (Self::minimum(pid)..=100).contains(&n)
        } else {
            self.choices(pid).contains(&n)
        }
    }
    pub(super) fn op(self) -> u8 {
        match self {
            Self::Brightness => 3,
            Self::Home => 4,
            Self::Dim => 6,
            Self::Active => 13,
            Self::Warning => 18,
            Self::Saver => 22,
        }
    }
    pub(super) fn width(self, pid: u16) -> u8 {
        if self == Self::Saver || self == Self::Active && pid != RECEIVER {
            2
        } else {
            1
        }
    }
    pub(super) fn receiver_field(op: u8, len: u8) -> Option<Self> {
        BOTH.into_iter()
            .find(|s| s.op() == op & 127 && s.width(RECEIVER) == len)
    }
    pub(super) fn decode(self, pid: u16, data: &[u8]) -> Result<Value> {
        let n = match (self, data) {
            (Self::Active, [a, b]) if *a == 0 || a == b => *b,
            // The BlackWidow V4 Pro 75% receiver (02B4) can still report a
            // preset while disabled. Only the first byte controls activation.
            (Self::Saver, [0, 0..=2]) => 0,
            (Self::Saver, [1, slot @ 0..=2]) => 1 + slot,
            (_, [n]) => *n,
            _ => bail!("Invalid {} report", self.group()),
        };
        let v = Value::Oled(self, n);
        ensure!(
            data.len() == usize::from(self.width(pid)) && self.accepts(pid, v),
            "Unexpected {} value",
            self.group()
        );
        Ok(v)
    }
    pub(super) fn read(self, l: &mut Link) -> Result<Value> {
        ensure!(
            self.supports(l.pid),
            "Screen unavailable on this connection"
        );
        let bytes = l.request(31, 23, 128 | self.op(), self.width(l.pid), &[])?;
        self.decode(l.pid, &bytes)
    }
    pub(super) fn write(self, l: &mut Link, value: Value) -> Result<()> {
        ensure!(
            self.accepts(l.pid, value),
            "Unsupported {} setting",
            self.group()
        );
        let Value::Oled(_, n) = value else {
            bail!("Expected display value")
        };
        let buf = match self {
            Self::Saver => [u8::from(n > 0), n.saturating_sub(1)],
            _ => [n, n],
        };
        let len = self.width(l.pid);
        l.request(31, 23, self.op(), len, &buf[..usize::from(len)])?;
        Ok(())
    }
}

#[cfg(test)]
mod saver_decode_tests {
    use super::{RECEIVER, Setting, Value};

    #[test]
    fn disabled_screen_saver_reports_decode_as_off_even_when_a_preset_is_retained() {
        for pid in [0x2b3, 0x2b4, RECEIVER] {
            for slot in 0..=2 {
                assert_eq!(
                    Setting::Saver.decode(pid, &[0, slot]).unwrap(),
                    Value::Oled(Setting::Saver, 0),
                );
            }
        }
    }

    #[test]
    fn enabled_screen_saver_reports_decode_to_the_selected_preset() {
        for pid in [0x2b3, 0x2b4, RECEIVER] {
            for slot in 0..=2 {
                assert_eq!(
                    Setting::Saver.decode(pid, &[1, slot]).unwrap(),
                    Value::Oled(Setting::Saver, slot + 1),
                );
            }
        }
    }

    #[test]
    fn screen_saver_rejects_bad_lengths_values_and_unsupported_connections() {
        for pid in [0x2b3, 0x2b4, RECEIVER] {
            for data in [
                &[][..],
                &[0],
                &[1],
                &[0, 0, 0],
                &[0, 3],
                &[1, 3],
                &[2, 1],
                &[0, 255],
            ] {
                assert!(
                    Setting::Saver.decode(pid, data).is_err(),
                    "{pid:04X} {data:?}"
                );
            }
        }
        for pid in [0x2b5, 0x567, 0x56c] {
            assert!(Setting::Saver.decode(pid, &[0, 1]).is_err());
        }
    }
}
