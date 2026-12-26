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

// Only fixed utilities and arguments supplied below. A stale X display or
// unresponsive preferences service must not leave a process behind.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn query(program: &str, args: &[&str]) -> Option<String> {
    use std::{
        io::Read,
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut child = crate::launcher::child_command(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(exit)) if exit.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(4097)
        .read_to_string(&mut output)
        .ok()?;
    (output.len() <= 4096).then(|| output.trim().to_owned())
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
        let display = std::env::var("DISPLAY").unwrap_or_default();
        if std::env::var("XDG_SESSION_TYPE").ok().as_deref() != Some("x11")
            || !crate::foreground::x11::local_display(&display)
        {
            return MouseStatus::default();
        }
        // Pin the validated Unix socket. Never let the utility follow a
        // forwarded DISPLAY or fall back to another transport.
        let value = query(
            "/usr/bin/xset",
            &["-display", &format!("unix/{display}"), "q"],
        )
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
        query(
            "/usr/bin/gsettings",
            &["get", "org.gnome.desktop.peripherals.mouse", key],
        )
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
        query("/usr/bin/defaults", &["read", "-g", key])
    }
    MouseStatus {
        speed: get("com.apple.mouse.scaling")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| (0.0..=100.0).contains(v))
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
