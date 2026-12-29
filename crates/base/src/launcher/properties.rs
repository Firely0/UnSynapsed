//! Device-page shortcuts to built-in operating system preferences. Never
//! interpret arguments, file names or protocol handlers from a device or file.
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Mouse,
    Keyboard,
    Controller,
    Sound,
    Mixer,
    Trackpad,
    Display,
    Color,
}
impl Pane {
    pub fn label(self) -> &'static str {
        use Pane::*;
        if cfg!(windows) {
            match self {
                Mouse => "Open Windows Mouse Properties",
                Keyboard => "Open Windows Keyboard Properties",
                Controller => "Open Windows Game Controller Properties",
                Sound => "Open Windows Sound Properties",
                Mixer => "Open Windows Sound Mixer Options",
                Trackpad => "Open Windows Precision Touchpad Settings",
                Display => "Display Control Panel",
                Color => "Open Windows Color Management",
            }
        } else {
            match self {
                Mouse => "Open Mouse Settings",
                Keyboard => "Open Keyboard Settings",
                Controller => "Open Game Controller Settings",
                Sound | Mixer => "Open Sound Settings",
                Trackpad => "Open Touchpad Settings",
                Display => "Open Display Settings",
                Color => "Open Color Settings",
            }
        }
    }

    #[cfg(windows)]
    pub fn open(self) -> Result<()> {
        match self {
            Self::Mixer => return super::open_url("ms-settings:apps-volume"),
            Self::Trackpad => return super::open_url("ms-settings:devices-touchpad"),
            Self::Display => return super::open_url("ms-settings:display"),
            _ => {}
        }
        let dir = system_dir()?;
        if self == Self::Color {
            let app = dir.join("colorcpl.exe");
            if app.is_file() {
                return super::spawn(super::child_command(app).current_dir(&dir));
            }
            return super::open_url("ms-settings:display");
        }
        let mut launcher = super::child_command(dir.join("control.exe"));
        launcher.current_dir(&dir);
        match self {
            Self::Keyboard => launcher.args(["/name", "Microsoft.Keyboard"]),
            Self::Mouse => launcher.args(["/name", "Microsoft.Mouse"]),
            Self::Controller => launcher.arg(dir.join("joy.cpl")),
            Self::Sound => launcher.arg(dir.join("mmsys.cpl")),
            Self::Mixer | Self::Display | Self::Trackpad | Self::Color => unreachable!(),
        };
        super::spawn(&mut launcher)
    }
    #[cfg(target_os = "macos")]
    pub fn open(self) -> Result<()> {
        super::open_url(match self {
            Self::Mouse => "x-apple.systempreferences:com.apple.Mouse-Settings.extension",
            Self::Trackpad => "x-apple.systempreferences:com.apple.Trackpad-Settings.extension",
            Self::Display | Self::Color => {
                "x-apple.systempreferences:com.apple.Displays-Settings.extension"
            }
            Self::Keyboard => "x-apple.systempreferences:com.apple.Keyboard-Settings.extension",
            Self::Controller => {
                "x-apple.systempreferences:com.apple.Game-Controller-Settings.extension"
            }
            Self::Sound | Self::Mixer => {
                "x-apple.systempreferences:com.apple.Sound-Settings.extension"
            }
        })
    }
    #[cfg(target_os = "linux")]
    fn linux_target(self) -> Option<(&'static str, Option<&'static str>)> {
        use std::path::Path;
        if self == Self::Controller {
            return Path::new("/usr/bin/jstest-gtk")
                .is_file()
                .then_some(("/usr/bin/jstest-gtk", None));
        }
        let (gnome, kde, standalone) = match self {
            Self::Keyboard => (
                "keyboard",
                "kcm_keyboard",
                "/usr/bin/xfce4-keyboard-settings",
            ),
            Self::Mouse => ("mouse", "kcm_mouse", "/usr/bin/xfce4-mouse-settings"),
            Self::Trackpad => ("mouse", "kcm_touchpad", "/usr/bin/xfce4-mouse-settings"),
            Self::Display => ("display", "kcm_kscreen", "/usr/bin/xfce4-display-settings"),
            Self::Color => ("color", "kcm_colord", "/usr/bin/xfce4-color-settings"),
            Self::Sound | Self::Mixer => ("sound", "kcm_pulseaudio", "/usr/bin/pavucontrol"),
            Self::Controller => unreachable!(),
        };
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_lowercase();
        let g = ("/usr/bin/gnome-control-center", Some(gnome));
        let k = ("/usr/bin/kcmshell6", Some(kde));
        let k5 = ("/usr/bin/kcmshell5", Some(kde));
        let standalone = (standalone, None);
        let choices = if desktop.contains("kde") {
            [k, k5, standalone, g]
        } else if desktop.contains("xfce") || self == Self::Mixer {
            [standalone, g, k, k5]
        } else {
            [g, standalone, k, k5]
        };
        choices
            .into_iter()
            .find(|(file, _)| Path::new(file).is_file())
    }
    #[cfg(target_os = "linux")]
    pub fn open(self) -> Result<()> {
        use anyhow::Context;
        let (command, arg) = self
            .linux_target()
            .context("No supported settings app was found in /usr/bin.")?;
        super::spawn(super::child_command(command).args(arg))
    }
}

/// Speaker layouts live in this built-in utility, outside Sound settings.
#[cfg(target_os = "macos")]
pub fn audio_midi_setup() -> Result<()> {
    super::spawn(
        super::child_command("/usr/bin/open")
            .arg("/System/Applications/Utilities/Audio MIDI Setup.app"),
    )
}

#[cfg(windows)]
fn system_dir() -> Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut path = [0u16; 512];
    // SAFETY: the supplied writable buffer contains exactly path.len() WCHARs.
    let count = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    anyhow::ensure!(
        count > 0 && count < path.len(),
        "Windows system folder unavailable"
    );
    let dir = std::path::PathBuf::from(std::ffi::OsString::from_wide(&path[..count]));
    Ok(dir)
}

#[cfg(target_os = "linux")]
fn character_tool() -> Option<&'static str> {
    [
        "/usr/bin/gnome-characters",
        "/usr/bin/gucharmap",
        "/usr/bin/kcharselect",
        "/usr/bin/mucharmap",
    ]
    .into_iter()
    .find(|path| std::path::Path::new(path).is_file())
}

pub fn has_character_map() -> bool {
    #[cfg(target_os = "linux")]
    return character_tool().is_some();
    #[cfg(windows)]
    return system_dir().is_ok_and(|dir| dir.join("charmap.exe").is_file());
    #[cfg(target_os = "macos")]
    true
}

// System tools are opened only by a click in the text editor. No part of
// an imported row is used as an executable name or process argument.
pub fn open_character_map() -> Result<()> {
    #[cfg(windows)]
    {
        let dir = system_dir()?;
        super::spawn(super::child_command(dir.join("charmap.exe")).current_dir(dir))
    }
    #[cfg(target_os = "linux")]
    {
        let app = character_tool()
            .ok_or_else(|| anyhow::anyhow!("No system character picker was found."))?;
        super::spawn(&mut super::child_command(app))
    }
    #[cfg(target_os = "macos")]
    {
        let mtm = objc2_foundation::MainThreadMarker::new()
            .ok_or_else(|| anyhow::anyhow!("Use Character Viewer on the main thread."))?;
        objc2_app_kit::NSApplication::sharedApplication(mtm).orderFrontCharacterPalette(None);
        Ok(())
    }
}

#[path = "mouse_status.rs"]
pub mod mouse_status;
