use super::*;
use crate::catalog::display::{monitor_pid, target_name};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{Devices::Display::*, Foundation::LUID, Graphics::Gdi::*};
pub(crate) mod brightness;
mod profiles;

struct Output {
    name: [u16; 32],
    luid: LUID,
    source: u32,
    signal: Option<Signal>,
    boe: bool,
    key: String,
}

fn internal(kind: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> bool {
    matches!(
        kind,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
    )
}

fn choose_path(
    paths: &[DISPLAYCONFIG_PATH_INFO],
    pid: u16,
    identify: impl Fn(&DISPLAYCONFIG_PATH_INFO) -> Option<u16>,
) -> Result<&DISPLAYCONFIG_PATH_INFO> {
    let mut matching = paths.iter().filter(|p| {
        let embedded = internal(p.targetInfo.outputTechnology);
        p.targetInfo.targetAvailable != 0
            && if pid == FAST {
                !embedded && identify(p) == Some(pid)
            } else {
                embedded
            }
    });
    let route = matching
        .next()
        .context("The selected display is not active")?;
    let source = route.sourceInfo;
    ensure!(
        matching.next().is_none()
            && paths
                .iter()
                .filter(|other| {
                    let p = other.sourceInfo;
                    p.id == source.id
                        && p.adapterId.HighPart == source.adapterId.HighPart
                        && p.adapterId.LowPart == source.adapterId.LowPart
                })
                .count()
                == 1,
        "Select one matching display without mirroring"
    );
    Ok(route)
}

// Windows SDK 10.0.26100 wingdi.h. INFO_2 adds the actual active
// color mode after the original header, flags, encoding and bit depth.
// The older query cannot distinguish Advanced Color SDR from HDR.
#[repr(C)]
#[derive(Default)]
struct ColorInfo {
    base: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    active: i32,
}
const GET_ADVANCED_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = 15;
fn signal(flags: u32, active: Option<i32>) -> Option<Signal> {
    match (flags & 2 != 0, active) {
        (false, None | Some(0)) => Some(Signal::Standard),
        (true, Some(1)) => Some(Signal::Wide),
        (true, Some(2)) => Some(Signal::Hdr),
        (true, None) => Some(Signal::Advanced),
        _ => None,
    }
}
fn color_mode(target: DISPLAYCONFIG_PATH_TARGET_INFO) -> Option<Signal> {
    let mut info = ColorInfo::default();
    info.base.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: GET_ADVANCED_COLOR_INFO_2,
        size: size_of::<ColorInfo>() as u32,
        adapterId: target.adapterId,
        id: target.id,
    };
    // SAFETY: Both data buffers are repr(C) with the indicated header at
    // offset zero. Read the flags only after a successful query.
    unsafe {
        if DisplayConfigGetDeviceInfo(&mut info.base.header) == 0 {
            return signal(info.base.Anonymous.value, Some(info.active));
        }
        let mut old = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: target.adapterId,
                id: target.id,
            },
            ..Default::default()
        };
        if DisplayConfigGetDeviceInfo(&mut old.header) == 0 {
            return signal(old.Anonymous.value, None);
        }
    }
    None
}

fn boe(target: &DISPLAYCONFIG_TARGET_DEVICE_NAME) -> bool {
    // SAFETY: flags is a Win32 union with a u32 view over its bitfields.
    // edidIdsValid is bit 2. Corroborate it with the selected display path.
    let flags = unsafe { target.flags.Anonymous.value };
    // The UINT16 holds EDID bytes 8–9 in their original big-endian order.
    if flags & 4 == 0 || u16::from_be(target.edidManufactureId) != BOE {
        return false;
    }
    let path = String::from_utf16_lossy(&target.monitorDevicePath);
    let mut parts = path.trim_end_matches('\0').split('#');
    let (Some(prefix), Some(model), Some(instance)) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    prefix.eq_ignore_ascii_case(r"\\?\DISPLAY")
        && !instance.is_empty()
        && model.eq_ignore_ascii_case(&format!("BOE{:04X}", target.edidProductCodeId))
}

fn output(pid: u16) -> Result<Output> {
    let paths = crate::catalog::display::active_paths()?;
    let route = choose_path(&paths, pid, |p| monitor_pid(&target_name(p).ok()?))?;
    let target = target_name(route)?;
    ensure!(
        pid != FAST || monitor_pid(&target) == Some(pid),
        "The monitor connection changed."
    );
    let s = route.sourceInfo;
    let t = route.targetInfo;
    let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: s.adapterId,
            id: s.id,
        },
        ..Default::default()
    };
    // SAFETY: The repr(C) source device name starts with the header.
    ensure!(
        unsafe { DisplayConfigGetDeviceInfo(&mut src.header) } == 0,
        "Could not verify the selected display"
    );
    let name = src.viewGdiDeviceName;
    let path = &target.monitorDevicePath;
    ensure!(
        name[0] != 0 && name.contains(&0) && path[0] != 0 && path.contains(&0),
        "Missing display path"
    );
    let key = format!(
        "{:?}-{:?}-{}-{}-{}-{}-{}-{}-{}",
        path,
        name,
        s.id,
        s.adapterId.LowPart,
        s.adapterId.HighPart,
        t.id,
        t.adapterId.LowPart,
        t.adapterId.HighPart,
        t.rotation
    );
    Ok(Output {
        name,
        source: s.id,
        // WCS takes the target adapter ID and the source ID.
        luid: t.adapterId,
        signal: color_mode(t),
        boe: panel_notice(pid) && boe(&target),
        key,
    })
}

pub(super) fn observed_rate(pid: u16) -> Option<u32> {
    let rate = output(pid)
        .ok()?
        .mode(ENUM_CURRENT_SETTINGS)?
        .dmDisplayFrequency;
    (2..=1000).contains(&rate).then_some(rate * 1000)
}

impl Output {
    fn mode(&self, index: u32) -> Option<DEVMODEW> {
        let mut m = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: name is terminated. No private data requested.
        (unsafe { EnumDisplaySettingsExW(self.name.as_ptr(), index, &mut m, 0) } != 0).then_some(m)
    }
    fn snapshot(&self) -> Result<(Panel, DEVMODEW)> {
        let current = self
            .mode(ENUM_CURRENT_SETTINGS)
            .context("Reading the active refresh rate")?;
        let size = (current.dmPelsWidth, current.dmPelsHeight);
        let rate = current.dmDisplayFrequency.saturating_mul(1000);
        let mut rates = vec![];
        for idx in 0..8192 {
            let Some(m) = self.mode(idx) else { break };
            // SAFETY: EnumDisplaySettings returns the display members.
            let usable = unsafe {
                m.Anonymous1.Anonymous2.dmDisplayOrientation
                    == current.Anonymous1.Anonymous2.dmDisplayOrientation
                    && m.Anonymous2.dmDisplayFlags & DM_INTERLACED == 0
            };
            if usable
                && size == (m.dmPelsWidth, m.dmPelsHeight)
                && m.dmBitsPerPel == current.dmBitsPerPel
            {
                rates.push(m.dmDisplayFrequency.saturating_mul(1000));
            }
        }
        let colors = profiles::read(self).map_err(|e| e.to_string());
        let key = format!("{}-{}-{:?}", self.key, current.dmBitsPerPel, self.signal);
        Ok((
            Panel {
                key,
                size,
                rates,
                rate,
                signal: self.signal,
                boe: self.boe,
                colors,
            }
            .normalize()?,
            current,
        ))
    }
}
impl Host for Desktop {
    fn panel(&self) -> Result<Panel> {
        Ok(output(self.0)?.snapshot()?.0)
    }
    fn set_rate(&self, current: &Panel, rate: u32) -> Result<()> {
        let out = output(self.0)?;
        let (check, mut dm) = out.snapshot()?;
        ensure!(
            current.same_screen(&check)
                && check.rate == current.rate
                && check.rates.contains(&rate)
                && rate.is_multiple_of(1000),
            "Refresh the display list"
        );
        dm.dmDriverExtra = 0;
        dm.dmDisplayFrequency = rate / 1000;
        dm.dmFields = DM_DISPLAYFREQUENCY | DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT;
        for flag in [CDS_TEST, 0] {
            // SAFETY: only the checked panel at its present resolution.
            // No registry write, no change to monitor positions.
            let result = unsafe {
                ChangeDisplaySettingsExW(out.name.as_ptr(), &dm, null_mut(), flag, null())
            };
            ensure!(
                result == DISP_CHANGE_SUCCESSFUL,
                "Windows rejected {} ({result})",
                hz(rate)
            );
        }
        Ok(())
    }
    fn set_profile(&self, current: &Panel, name: &str) -> Result<()> {
        let out = output(self.0)?;
        ensure!(
            &out.snapshot()?.0 == current && out.signal == Some(Signal::Standard),
            "The screen changed"
        );
        profiles::apply(&out, current, name)
    }
}
#[test]
fn boe_requires_a_matching_path_and_a_valid_edid() {
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        edidManufactureId: 0xe509,
        edidProductCodeId: 0x0abc,
        ..Default::default()
    };
    for (path, expected) in [
        (r"\\?\DISPLAY#BOE0ABC#unit", true),
        (r"\\?\display#boe0abc#unit", true),
        (r"\\?\DISPLAY#BOE0ABC1#unit", false),
        (r"\\?\DISPLAY#BOE0ABC#", false),
        (r"\\?\DISPLAY#AUO0ABC#unit", false),
        (r"\\?\DISPLAY#BOE0ABD#unit", false),
        (r"\\?\USB#BOE0ABC#unit", false),
    ] {
        target.monitorDevicePath.fill(0);
        for (dst, ch) in target.monitorDevicePath.iter_mut().zip(path.encode_utf16()) {
            *dst = ch;
        }
        target.flags.Anonymous.value = 4;
        assert_eq!(boe(&target), expected);
        target.flags.Anonymous.value = 3;
        assert!(!boe(&target));
    }
}

#[test]
fn advanced_color_uses_active_mode_and_never_guesses_hdr() {
    assert_eq!(size_of::<ColorInfo>(), 36);
    assert_eq!(signal(0, None), Some(Signal::Standard));
    assert_eq!(signal(2, None), Some(Signal::Advanced));
    // HDR requested, but wide-color SDR actually active.
    assert_eq!(signal(2 | 32, Some(1)), Some(Signal::Wide));
    assert_eq!(signal(2, Some(2)), Some(Signal::Hdr));
    assert_eq!(signal(2, Some(0)), None);
    assert_eq!(signal(0, Some(2)), None);
    assert_eq!(signal(2, Some(3)), None);
}

#[test]
fn built_in_settings_skip_external_and_mirrored_targets() {
    fn path(paths: &[DISPLAYCONFIG_PATH_INFO]) -> Result<&DISPLAYCONFIG_PATH_INFO> {
        choose_path(paths, 711, |_| None)
    }
    let mut p = DISPLAYCONFIG_PATH_INFO::default();
    p.targetInfo.targetAvailable = 1;
    p.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    assert!(path(&[p]).is_err());
    let mut lap = p;
    lap.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED;
    assert!(path(&[lap]).is_ok());
    assert!(path(&[lap, p]).is_err());
    p.sourceInfo.id = 1;
    assert!(path(&[p, lap]).is_ok());
    p.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL;
    assert!(path(&[p, lap]).is_err());
}

#[test]
fn external_monitor_requires_a_unique_identity_and_a_dedicated_source() {
    let mut panel = DISPLAYCONFIG_PATH_INFO::default();
    panel.targetInfo.targetAvailable = 1;
    panel.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL;
    let mut ext = panel;
    ext.targetInfo.outputTechnology = DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI;
    ext.targetInfo.id = 7;
    let find = |paths: &[DISPLAYCONFIG_PATH_INFO]| {
        choose_path(paths, FAST, |p| (p.targetInfo.id == 7).then_some(FAST))
            .map(|p| p.targetInfo.id)
    };
    assert!(find(&[panel]).is_err());
    assert!(find(&[panel, ext]).is_err());
    ext.sourceInfo.id = 1;
    assert_eq!(find(&[ext, panel]).unwrap(), 7);
    let mut other = ext;
    other.sourceInfo.id = 2;
    assert!(find(&[ext, other]).is_err());
    other.targetInfo.id = 3;
    assert!(find(&[other]).is_err());
    assert_eq!(find(&[other, ext]).unwrap(), 7);
    ext.targetInfo.targetAvailable = 0;
    assert!(find(&[ext]).is_err());
}
