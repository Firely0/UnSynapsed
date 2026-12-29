use super::{Pad, SystemId};
use anyhow::{Result, ensure};

pub(super) fn id(pid: u16) -> SystemId {
    let field = match pid {
        621 => "SystemFamily",
        630 | 650 => "SystemSKU",
        _ => return SystemId::Standard,
    };
    classify(pid, identity(field).as_deref())
}
fn classify(pid: u16, id: Option<&str>) -> SystemId {
    let Some(id) = id
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("Default string"))
    else {
        return SystemId::Unknown;
    };
    match pid {
        621 if id.contains("2016") => SystemId::Driver,
        630 | 650 => match id.as_bytes().get(11) {
            Some(b'D') => SystemId::Driver,
            Some(c) if c.is_ascii_alphanumeric() => SystemId::Standard,
            _ => SystemId::Unknown,
        },
        _ => SystemId::Standard,
    }
}

#[cfg(windows)]
pub(in crate::catalog::system) fn identity(field: &str) -> Option<String> {
    use windows_sys::{Win32::System::Registry::*, core::w};
    let name = field.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut data = [0u16; 256];
    let mut len = std::mem::size_of_val(&data) as u32;
    // SAFETY: Registry names are terminated and data holds len bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\BIOS"),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if result != 0 {
        return None;
    }
    String::from_utf16(&data[..data.iter().position(|c| *c == 0)?]).ok()
}

#[cfg(windows)]
pub(super) fn pad() -> Result<Pad> {
    use windows_sys::{Win32::System::Registry::*, core::w};
    // Read the user status first on Windows 11. The older driver exposes
    // the same read-only flag under HKLM. Never edit either registry key.
    for key in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut value = 0u32;
        let mut len = 4;
        // SAFETY: terminated names, writable DWORD and its length.
        let result = unsafe {
            RegGetValueW(
                key,
                w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\PrecisionTouchPad\\Status"),
                w!("Enabled"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(value).cast(),
                &mut len,
            )
        };
        if result == 0 && len == 4 {
            return match value {
                0 => Ok(Pad::Disabled),
                1 => Ok(Pad::Enabled),
                _ => anyhow::bail!("Unknown precision touchpad state"),
            };
        }
    }
    anyhow::bail!("Windows did not report the precision touchpad status")
}

#[cfg(windows)]
fn toggle(_: Pad) -> Result<()> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    let held = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_CONTROL, VK_F24];
    // SAFETY: query only the six virtual keys used or affected by the chord.
    ensure!(
        !held
            .into_iter()
            .any(|k| unsafe { GetAsyncKeyState(k as i32) } < 0),
        "Release all modifier keys before switching the touchpad"
    );
    // Windows' built-in Precision Touchpad toggle. Send in one batch so
    // modifiers cannot interleave with user keystrokes.
    let event = |key: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: (if up { KEYEVENTF_KEYUP } else { 0 })
                    | if key == VK_LWIN {
                        KEYEVENTF_EXTENDEDKEY
                    } else {
                        0
                    },
                ..Default::default()
            },
        },
    };
    let chord = [VK_CONTROL, VK_LWIN, VK_F24];
    let inputs = [
        event(chord[0], false),
        event(chord[1], false),
        event(chord[2], false),
        event(chord[2], true),
        event(chord[1], true),
        event(chord[0], true),
    ];
    let send = |events: &[INPUT]| {
        // SAFETY: contiguous INPUT elements, with lengths from the slice.
        unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<INPUT>() as i32,
            ) as usize
        }
    };
    let written = send(&inputs);
    if (1..6).contains(&written) {
        let missing = written.min(6 - written);
        send(&inputs[6 - missing..]);
    }
    ensure!(written == 6, "Windows could not send the touchpad toggle");
    Ok(())
}

#[cfg(target_os = "linux")]
pub(in crate::catalog::system) fn identity(field: &str) -> Option<String> {
    std::fs::read_to_string(match field {
        "SystemFamily" => "/sys/class/dmi/id/product_family",
        "SystemSKU" => "/sys/class/dmi/id/product_sku",
        "SystemProductName" => "/sys/class/dmi/id/product_name",
        "BaseBoardProduct" => "/sys/class/dmi/id/board_name",
        "BaseBoardVersion" => "/sys/class/dmi/id/board_version",
        _ => return None,
    })
    .ok()
}

#[cfg(target_os = "linux")]
fn setting(operation: &str, value: Option<&str>) -> Result<String> {
    use anyhow::Context;
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    ensure!(
        desktop
            .split(':')
            .any(|d| d.eq_ignore_ascii_case("gnome") || d.eq_ignore_ascii_case("unity")),
        "The touchpad switch requires a GNOME desktop session"
    );
    let output = unsynapsed_base::launcher::child_command("/usr/bin/gsettings")
        .args([
            operation,
            "org.gnome.desktop.peripherals.touchpad",
            "send-events",
        ])
        .args(value)
        .output()
        .context("Opening GNOME touchpad settings")?;
    ensure!(
        output.status.success(),
        "GNOME could not access the touchpad preference"
    );
    Ok(String::from_utf8(output.stdout)?
        .trim()
        .trim_matches('\'')
        .to_owned())
}
#[cfg(target_os = "linux")]
pub(super) fn pad() -> Result<Pad> {
    match setting("get", None)?.as_str() {
        "enabled" => Ok(Pad::Enabled),
        "disabled" => Ok(Pad::Disabled),
        "disabled-on-external-mouse" => Ok(Pad::External),
        _ => anyhow::bail!("Unknown GNOME touchpad state"),
    }
}
#[cfg(target_os = "linux")]
fn toggle(after: Pad) -> Result<()> {
    setting(
        "set",
        Some(if after == Pad::Enabled {
            "enabled"
        } else {
            "disabled"
        }),
    )?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(in crate::catalog::system) fn identity(_: &str) -> Option<String> {
    None
}
#[cfg(target_os = "macos")]
pub(super) fn pad() -> Result<Pad> {
    anyhow::bail!("A built-in Blade touchpad is required")
}
#[cfg(target_os = "macos")]
fn toggle(_: Pad) -> Result<()> {
    anyhow::bail!("A built-in Blade touchpad is required")
}

pub(super) fn set_pad(before: Pad, after: Pad) -> Result<()> {
    ensure!(
        !crate::TEST_SUPPORT && before != after && pad()? == before,
        "Read the trackpad first"
    );
    toggle(after)?;
    // The notification and registry update can lag the desktop event.
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if pad()? == after {
            return Ok(());
        }
    }
    anyhow::bail!(
        "The system did not confirm the touchpad change. Read the actual state before trying again."
    )
}

#[test]
fn sku_specific_paths_fail_closed_without_a_matching_identifier() {
    use SystemId::*;
    assert_eq!(classify(621, Some("Model 2016")), Driver);
    assert_eq!(classify(650, Some("01234567890D")), Driver);
    assert_eq!(classify(630, Some("01234567890X")), Standard);
    assert_eq!(classify(630, Some("012345")), Unknown);
    assert_eq!(classify(621, None), Unknown);
}
