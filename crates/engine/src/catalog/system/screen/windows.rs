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
    hdr: bool,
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
    let mut color = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
            adapterId: t.adapterId,
            id: t.id,
        },
        ..Default::default()
    };
    // SAFETY: Each matching repr(C) structure starts with this header.
    let hdr = unsafe {
        ensure!(
            DisplayConfigGetDeviceInfo(&mut src.header) == 0,
            "Could not verify the selected display"
        );
        DisplayConfigGetDeviceInfo(&mut color.header) != 0 || color.Anonymous.value & 2 != 0
    };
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
        luid: s.adapterId,
        hdr,
        key,
    })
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
        let colors = if self.hdr {
            Err("Use standard color mode for ICC profile switching.".into())
        } else {
            profiles::read(self).map_err(|e| e.to_string())
        };
        let key = format!("{}-{}-{}", self.key, current.dmBitsPerPel, self.hdr);
        Ok((
            Panel {
                key,
                size,
                rates,
                rate,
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
            &out.snapshot()?.0 == current && !out.hdr,
            "The screen changed"
        );
        profiles::apply(&out, name)
    }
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
