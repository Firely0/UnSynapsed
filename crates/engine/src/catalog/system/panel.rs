//! Built-in display switches. These affect the computer across profiles,
//! survive a restart and must never be replayed on reconnect or import.
use super::{
    Link, TX, Value,
    banks::{Source, Supply},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
mod platform;

pub(super) fn system_sku() -> Option<String> {
    (!crate::TEST_SUPPORT)
        .then(|| platform::identity("SystemSKU"))
        .flatten()
}

/// Only standard product fields. Never read board or chassis serials.
pub(in crate::catalog) fn model_labels() -> impl Iterator<Item = String> {
    ["SystemProductName", "BaseBoardProduct", "BaseBoardVersion"]
        .into_iter()
        .filter(|_| !crate::TEST_SUPPORT)
        .filter_map(platform::identity)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Gpu,
    Resolution,
    Trackpad,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setting {
    Gpu { mode: u8, path: Path },
    Resolution { high: bool, fast: bool },
    Trackpad(Pad),
    SingleResolution,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pad {
    Enabled,
    Disabled,
    External,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Path {
    Firmware,
    Driver,
    Fixed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SystemId {
    Standard,
    Driver,
    Unknown,
}
impl Field {
    pub fn available(self, pid: u16) -> bool {
        match self {
            Self::Gpu => {
                matches!(pid,564|587|588|595|598|621|622|630|633|634|650..=652|669..=672|694..=696|709..=711|736|737)
            }
            Self::Trackpad => {
                matches!(pid,650..=652|669..=672|694..=696|709..=711|736|737)
                    && cfg!(any(windows, target_os = "linux"))
            }
            // Blade 18 (2024, 02B8) uses the Mini LED bit for local
            // dimming only. Its two panel options are separate SKUs.
            Self::Resolution => matches!(pid, 671 | 672 | 695 | 709..=711 | 736 | 737),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Gpu => "GPU Mode",
            Self::Resolution => "Native Display Mode",
            Self::Trackpad => "Trackpad",
        }
    }
    pub fn tab(self, pid: u16) -> &'static str {
        match self {
            Self::Trackpad => "Customize",
            Self::Gpu if pid < 669 => "Performance",
            _ => "Display",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Gpu => {
                "Read the laptop to check whether the firmware or graphics driver controls switching."
            }
            Self::Resolution => "Read the laptop to check for a dual-mode panel.",
            Self::Trackpad => "Read the laptop to see the current touchpad setting.",
        }
    }
    pub fn warning(self) -> &'static str {
        match self {
            Self::Gpu => {
                "This changes the graphics hardware for every profile and can affect external displays and battery life. Keep power connected and restart the computer yourself after saving your work."
            }
            Self::Resolution => {
                "The built-in display will switch to this resolution after your next restart. Keep power connected and restart the computer yourself after saving your work."
            }
            Self::Trackpad => {
                "This changes your system touchpad immediately, across all profiles. Have a mouse or keyboard available to turn it back on."
            }
        }
    }
    pub fn read(self, link: &mut Link) -> Result<Value> {
        self.read_with(link, platform::id, platform::pad)
    }
    #[cfg(test)]
    pub(in crate::catalog) fn simulated(self, link: &mut Link) -> Result<Value> {
        self.read_with(link, |_| SystemId::Standard, || Ok(Pad::Enabled))
    }
    fn read_with(
        self,
        link: &mut Link,
        id: impl FnOnce(u16) -> SystemId,
        pad: impl FnOnce() -> Result<Pad>,
    ) -> Result<Value> {
        ensure!(self.available(link.pid), "Unavailable system setting");
        Ok(Value::Laptop(match self {
            Self::Gpu => read_gpu(link, id(link.pid))?,
            Self::Resolution => read_resolution(link)?,
            Self::Trackpad => Setting::Trackpad(pad()?),
        }))
    }

    pub fn change(self, link: &mut Link, old: Value, new: Value) -> Result<()> {
        ensure!(
            self.available(link.pid) && old != new,
            "Unavailable system change"
        );
        ensure!(
            self.read(link)? == old,
            "System setting changed. Read the laptop again."
        );
        let (Value::Laptop(a), Value::Laptop(b)) = (old, new) else {
            bail!("Unexpected laptop setting")
        };
        if let (Setting::Trackpad(before), Setting::Trackpad(after)) = (a, b) {
            ensure!(
                self == Self::Trackpad && after != Pad::External,
                "Invalid touchpad choice"
            );
            return platform::set_pad(before, after);
        }
        ensure!(
            Supply::sample().source == Some(Source::Plugged),
            "Plug the laptop into AC power first."
        );
        commit(link, self, a, b)
    }
}

impl Setting {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gpu { mode: 0, .. } => "NVIDIA Optimus",
            Self::Gpu { mode: 1, .. } => "Dedicated GPU Only",
            Self::Gpu { .. } => "Dynamic Display Switch",
            Self::SingleResolution => "This laptop has a single native display mode",
            Self::Resolution {
                high: true,
                fast: true,
            } => "3840 × 2400 @ 240 Hz",
            Self::Resolution {
                high: false,
                fast: true,
            } => "1920 × 1200 @ 440 Hz",
            Self::Resolution {
                high: true,
                fast: false,
            } => "3840 × 2400 @ 120 Hz",
            Self::Resolution {
                high: false,
                fast: false,
            } => "1920 × 1200 @ 240 Hz",
            Self::Trackpad(Pad::Enabled) => "Enabled",
            Self::Trackpad(Pad::Disabled) => "Disabled",
            Self::Trackpad(Pad::External) => "Disabled with external mouse",
        }
    }
    pub fn choices(self) -> Option<[Self; 2]> {
        match self {
            Self::Gpu {
                mode: 0 | 1,
                path: Path::Firmware,
            } => Some([0, 1].map(|mode| Self::Gpu {
                mode,
                path: Path::Firmware,
            })),
            Self::Gpu { .. } | Self::SingleResolution => None,
            Self::Resolution { fast, .. } => {
                Some([true, false].map(|high| Self::Resolution { fast, high }))
            }
            Self::Trackpad(_) => Some([Pad::Enabled, Pad::Disabled].map(Self::Trackpad)),
        }
    }
}

fn pair(link: &mut Link, id: u8) -> Result<[u8; 2]> {
    link.request(TX, 13, id, 2, &[])?
        .as_slice()
        .try_into()
        .ok()
        .context("Missing display capability bytes")
}
fn byte(link: &mut Link, id: u8) -> Result<u8> {
    match link.request(TX, 13, id, 1, &[])?.as_slice() {
        [x] => Ok(*x),
        _ => bail!("Missing display mode byte"),
    }
}

fn read_gpu(link: &mut Link, id: SystemId) -> Result<Setting> {
    let [_, mode @ 0..=2] = pair(link, 0x89)? else {
        bail!("Unknown graphics mode")
    };
    let path = if mode == 2 || id == SystemId::Driver || matches!(link.pid, 670..=672 | 695 | 696) {
        Path::Driver
    } else if id == SystemId::Unknown {
        Path::Fixed
    } else {
        // The two 14-inch exceptions select their own interface, independent
        // of the inverted switch flag on other series 9 and 10 machines.
        let allowed = matches!(link.pid, 669 | 694) || pair(link, 0x8b)?[1] & 15 == 0;
        let mask = pair(link, 0x8a)?[1];
        if mask & 4 != 0 {
            Path::Driver
        } else if !allowed || mask != 3 {
            Path::Fixed
        } else {
            Path::Firmware
        }
    };
    Ok(Setting::Gpu { mode, path })
}
fn read_resolution(link: &mut Link) -> Result<Setting> {
    // Only the 2025 18-inch model explicitly bypasses the SKU capability
    // bit. Other sizes may have a single fixed panel under the same PID.
    // A valid single-mode SKU is a successful capability read. Never send
    // the mode query or offer a switch on it. A missing SKU still fails.
    if link.pid != 711 && byte(link, 0x8f)? & 2 == 0 {
        return Ok(Setting::SingleResolution);
    }
    let high = match byte(link, 0x8e)? {
        0 => true,
        1 => false,
        _ => bail!("Unknown native resolution"),
    };
    Ok(Setting::Resolution {
        high,
        fast: matches!(link.pid, 711 | 737),
    })
}
fn commit(link: &mut Link, field: Field, old: Setting, new: Setting) -> Result<()> {
    ensure!(
        field.available(link.pid) && old != new && old.choices().is_some_and(|c| c.contains(&new)),
        "Unsupported display switch"
    );
    let read = match (field, new) {
        (Field::Gpu, Setting::Gpu { mode, .. }) => {
            link.request(TX, 13, 9, 2, &[0, mode])?;
            pair(link, 0x89)?[1] == mode
        }
        (Field::Resolution, Setting::Resolution { high, .. }) => {
            let value = u8::from(!high);
            link.request(TX, 13, 14, 1, &[value])?;
            byte(link, 0x8e)? == value
        }
        _ => bail!("Unexpected firmware operation"),
    };
    ensure!(
        read,
        "The laptop did not confirm the change. Check the mode after a restart before retrying."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
