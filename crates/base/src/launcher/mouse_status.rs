//! Read-only OS mouse preferences. Missing or invalid values stay absent.
#[derive(Clone, Default)]
pub struct MouseStatus {
    pub precision: Option<bool>,
    pub speed: Option<String>,
    pub scroll_lines: Option<u32>,
    pub natural_scroll: Option<bool>,
    pub acceleration: Option<&'static str>,
    pub x11_acceleration: Option<String>,
}

#[cfg(windows)]
pub fn read() -> MouseStatus {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETMOUSE, SPI_GETMOUSESPEED, SPI_GETWHEELSCROLLLINES, SystemParametersInfoW,
    };
    let mut mouse = [0i32; 3];
    let mut speed = 0i32;
    let mut lines = 0u32;
    // SAFETY: each GET receives a writable buffer of the documented size.
    unsafe {
        MouseStatus {
            precision: (SystemParametersInfoW(SPI_GETMOUSE, 0, mouse.as_mut_ptr().cast(), 0) != 0)
                .then_some(mouse[2] != 0),
            speed: (SystemParametersInfoW(SPI_GETMOUSESPEED, 0, (&raw mut speed).cast(), 0) != 0
                && (1..=20).contains(&speed))
            .then(|| format!("{speed} / 20")),
            scroll_lines: (SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                (&raw mut lines).cast(),
                0,
            ) != 0)
                .then_some(lines),
            ..Default::default()
        }
    }
}

#[cfg(target_os = "linux")]
pub fn read() -> MouseStatus {
    // GNOME settings describe desktop defaults, not individual device overrides.
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_lowercase();
    // X11 exposes a session-wide core pointer acceleration setting. Do not
    // mistake it for a per-device libinput profile or query Xwayland.
    if desktop.split(':').any(|d| d == "kde" || d == "plasma") {
        if std::env::var("XDG_SESSION_TYPE").ok().as_deref() != Some("x11") {
            return MouseStatus::default();
        }
        let value = std::process::Command::new("/usr/bin/xset")
            .arg("q")
            .env("LC_ALL", "C")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| {
                s.lines().find_map(|line| {
                    let (_, tail) = line.split_once("acceleration:")?;
                    let ratio = tail.split_whitespace().next()?;
                    let (a, b) = ratio.split_once('/')?;
                    let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
                    (b != 0).then(|| format!("{a}/{b}"))
                })
            });
        return MouseStatus {
            x11_acceleration: value,
            ..Default::default()
        };
    }
    if !desktop.split(':').any(|d| d == "gnome" || d == "ubuntu") {
        return MouseStatus::default();
    }
    fn get(key: &str) -> Option<String> {
        let output = std::process::Command::new("/usr/bin/gsettings")
            .args(["get", "org.gnome.desktop.peripherals.mouse", key])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
    }
    MouseStatus {
        speed: get("speed")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| (-1.0..=1.0).contains(v))
            .map(|v| format!("{v:.2}")),
        natural_scroll: get("natural-scroll").as_deref().and_then(|v| match v {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }),
        acceleration: get("accel-profile").as_deref().and_then(|v| match v {
            "'flat'" => Some("Flat"),
            "'adaptive'" => Some("Adaptive"),
            "'default'" => Some("Default"),
            _ => None,
        }),
        ..Default::default()
    }
}

#[cfg(target_os = "macos")]
pub fn read() -> MouseStatus {
    // Read explicit user preferences only; absent keys are not guessed.
    fn get(key: &str) -> Option<String> {
        let output = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", key])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
    }
    MouseStatus {
        speed: get("com.apple.mouse.scaling")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| format!("{v:.2}")),
        natural_scroll: get("com.apple.swipescrolldirection")
            .as_deref()
            .and_then(|v| match v {
                "1" | "true" => Some(true),
                "0" | "false" => Some(false),
                _ => None,
            }),
        ..Default::default()
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn read() -> MouseStatus {
    MouseStatus::default()
}
