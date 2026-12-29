use super::native::{Grid, HEIGHT, WIDTH};
use super::*;
use crate::catalog::display::{active_paths, target_name};
use monitors::{INACTIVE, Screen};
use std::{
    collections::BTreeSet,
    ptr::{from_mut, null, null_mut},
};
use windows_sys::Win32::{
    Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    },
    Foundation::RECT,
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::MONITORINFOF_PRIMARY},
};

type Source = [u16; 32];
type Listed = Vec<(Source, Screen)>;

fn guard(_: Screen) -> Result<()> {
    ensure!(
        !crate::TEST_SUPPORT && crate::foreground::on_console() && crate::foreground::interactive(),
        INACTIVE
    );
    Ok(())
}

#[test]
fn tests_cannot_sample_the_desktop() {
    assert!(guard(Screen::new(1, [0, 0], [800, 600], true, ())).is_err());
}

// The editor and lighting worker may use different DPI contexts. Enumerate
// and blit in the same unvirtualized space, restoring this thread on all exits.
struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    fn enter() -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, "Cannot enumerate active displays");
        // SAFETY: valid per-monitor context for the current thread only.
        let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE) };
        ensure!(!old.is_null(), "Cannot enumerate active displays");
        Ok(Self(old))
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        // SAFETY: restore the exact context returned on this same thread.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

fn screen(id: usize, info: &MONITORINFOEXW) -> Option<Screen> {
    let bounds = info.monitorInfo.rcMonitor;
    if info.szDevice[0] == 0 || bounds.right <= bounds.left || bounds.bottom <= bounds.top {
        return None;
    }
    Some(Screen::new(
        id as u64,
        [bounds.left, bounds.top],
        [
            bounds.right.abs_diff(bounds.left),
            bounds.bottom.abs_diff(bounds.top),
        ],
        info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        info.szDevice,
    ))
}

unsafe extern "system" fn collect(id: HMONITOR, _: HDC, _: *mut RECT, data: isize) -> i32 {
    // SAFETY: EnumDisplayMonitors runs synchronously with this exclusive list.
    let list = unsafe { &mut *(data as *mut Option<Listed>) };
    let Some(screens) = list else { return 0 };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of_val(&info) as u32;
    // SAFETY: MONITORINFO is the first member of the extended structure.
    if screens.len() >= monitors::LIMIT
        || unsafe { GetMonitorInfoW(id, &mut info.monitorInfo) } == 0
    {
        *list = None;
        return 0;
    }
    let Some(screen) = screen(id as usize, &info) else {
        *list = None;
        return 0;
    };
    screens.push((info.szDevice, screen));
    1
}

// EnumDisplayMonitors may include mirroring-driver entries. Offer only
// unambiguous active desktop sources. Clones share one logical source.
fn active_screens(
    screens: &[(Source, Screen)],
    sources: impl Iterator<Item = Source>,
) -> Result<Vec<Screen>> {
    let mut active = Vec::new();
    for source in sources.collect::<BTreeSet<_>>() {
        let mut matches = screens.iter().filter(|(name, _)| *name == source);
        let Some((_, screen)) = matches.next() else {
            anyhow::bail!(monitors::CHANGED)
        };
        ensure!(matches.next().is_none(), monitors::CHANGED);
        active.push(*screen);
    }
    Ok(active)
}

fn screens(pin_paths: bool) -> Result<Vec<Monitor>> {
    let mut screens = Some(Listed::with_capacity(monitors::LIMIT));
    // SAFETY: no source DC is opened. The callback only borrows screens
    // within the call and never dereferences an incoming display handle.
    ensure!(
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(collect),
                from_mut(&mut screens) as isize,
            )
        } != 0,
        "Cannot enumerate active displays"
    );
    let screens = screens.ok_or_else(|| anyhow::anyhow!("Cannot enumerate active displays"))?;
    // GDI can reuse a source name for a replacement panel. Include every
    // active source/target pairing, including clones, for explicit choices.
    // Existing primary-only effects do not require DisplayConfig access.
    let mut paths = Vec::new();
    let active = if pin_paths {
        for path in active_paths()? {
            let source = path.sourceInfo;
            let target = path.targetInfo;
            ensure!(target.targetAvailable != 0, monitors::CHANGED);
            let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: source.adapterId,
                    id: source.id,
                },
                ..Default::default()
            };
            // SAFETY: this initialized source packet starts with its matching header.
            ensure!(
                unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } == 0,
                monitors::CHANGED
            );
            paths.push((
                name.viewGdiDeviceName,
                source.adapterId.HighPart,
                source.adapterId.LowPart,
                source.id,
                target.adapterId.HighPart,
                target.adapterId.LowPart,
                target.id,
                target.rotation,
                target.scaling,
                target_name(&path)?.monitorDevicePath,
            ));
        }
        ensure!(!paths.is_empty(), "No monitor connected");
        paths.sort_unstable();
        active_screens(&screens, paths.iter().map(|path| path.0))?
    } else {
        screens.into_iter().map(|(_, screen)| screen).collect()
    };
    monitors::layout(active, paths)
}

#[test]
fn mirrored_outputs_share_one_choice_and_unmatched_drivers_are_not_offered() -> Result<()> {
    let screen = Screen::new(1, [0, 0], [1920, 1080], true, ());
    let mirror = Screen::new(2, [0, 0], [1920, 1080], false, ());
    let mut listed = vec![([1; 32], screen), ([2; 32], mirror)];
    assert_eq!(active_screens(&listed, [[1; 32]; 2].into_iter())?, [screen]);
    assert!(active_screens(&listed, [[3; 32]].into_iter()).is_err());
    listed.push(([1; 32], mirror));
    assert!(active_screens(&listed, [[1; 32]].into_iter()).is_err());
    Ok(())
}

#[test]
fn monitor_bounds_include_the_taskbar_and_preserve_signed_coordinates() -> Result<()> {
    let mut info = MONITORINFOEXW::default();
    info.szDevice[0] = 1;
    info.monitorInfo.rcMonitor = RECT {
        left: -3840,
        top: -1080,
        right: 0,
        bottom: 1080,
    };
    info.monitorInfo.rcWork = RECT {
        bottom: 1020,
        ..info.monitorInfo.rcMonitor
    };
    let left = screen(100, &info).unwrap();
    assert_eq!(
        left.desktop_rect(Area([0, 0, 100, 100]))?,
        [-3840, -1080, 3840, 2160]
    );
    info.szDevice[0] = 2;
    assert_ne!(screen(100, &info), Some(left));
    info.monitorInfo.rcMonitor.right = -3840;
    assert!(screen(100, &info).is_none());
    Ok(())
}

pub(super) fn discover() -> Result<Vec<Monitor>> {
    let _pixels = PhysicalPixels::enter()?;
    screens(true)
}

pub(super) fn color(a: Area, grid: Option<&mut Grid>, monitor: Option<Monitor>) -> Result<Rgb> {
    let _pixels = PhysicalPixels::enter()?;
    monitors::guarded_capture(
        monitor,
        grid,
        || screens(monitor.is_some()),
        guard,
        |screen, output| read(screen.desktop_rect(a)?, output),
    )
}

pub(super) fn preview_snapshot(area: Area, monitor: Option<Monitor>) -> Result<Thumbnail> {
    let _pixels = PhysicalPixels::enter()?;
    monitors::guarded_capture(
        monitor,
        None,
        || screens(monitor.is_some()),
        guard,
        |screen, _| read_thumbnail(screen.desktop_rect(area)?),
    )
}

fn read_thumbnail([x, y, w, h]: [i32; 4]) -> Result<Thumbnail> {
    let [pw, ph] = crate::thumbnail::fit(
        u32::try_from(w).unwrap_or(0),
        u32::try_from(h).unwrap_or(0),
        crate::thumbnail::MAX_W,
        crate::thumbnail::MAX_H,
    );
    ensure!(
        pw > 0 && ph > 0,
        "Could not read the selected screen region."
    );
    let (width, height) = (pw as i32, ph as i32);
    // SAFETY: the source DC belongs to this thread. Downscale the checked
    // rectangle into a bounded 32-bit DIB and flush GDI before reading it.
    unsafe {
        let display = GetDC(null_mut());
        ensure!(!display.is_null(), "Couldn’t sample the display.");
        let dc = CreateCompatibleDC(display);
        let mut data = null_mut();
        let meta = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let dib = CreateDIBSection(display, &meta, DIB_RGB_COLORS, &mut data, null_mut(), 0);
        let result = (|| {
            ensure!(
                !dc.is_null() && !dib.is_null() && !data.is_null(),
                "Couldn’t sample the display."
            );
            let old = SelectObject(dc, dib);
            ensure!(
                !old.is_null() && old as isize != -1,
                "Display sampling failed"
            );
            let ready = SetStretchBltMode(dc, HALFTONE) != 0
                && SetBrushOrgEx(dc, 0, 0, null_mut()) != 0
                && crate::foreground::interactive()
                && !super::super::management::revoked()
                && StretchBlt(dc, 0, 0, width, height, display, x, y, w, h, SRCCOPY) != 0
                && GdiFlush() != 0
                && crate::foreground::interactive();
            SelectObject(dc, old);
            ensure!(ready, INACTIVE);
            let pixels =
                std::slice::from_raw_parts(data.cast::<[u8; 4]>(), (width * height) as usize);
            let mut rgb = Vec::with_capacity(pixels.len() * 3);
            for p in pixels.iter() {
                rgb.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            Ok(Thumbnail {
                width: pw,
                height: ph,
                rgb,
            })
        })();
        if !dc.is_null() {
            DeleteDC(dc);
        }
        if !dib.is_null() {
            DeleteObject(dib);
        }
        ReleaseDC(null_mut(), display);
        result
    }
}

fn read([x, y, w, h]: [i32; 4], grid: Option<&mut Grid>) -> Result<Rgb> {
    let width = w.min(WIDTH as i32);
    let height = h.min(HEIGHT as i32);
    // SAFETY: the source DC belongs to this thread. Downscale the checked
    // rectangle into a tiny 32-bit DIB and flush GDI before reading its memory.
    unsafe {
        let display = GetDC(null_mut());
        ensure!(!display.is_null(), "Couldn’t sample the display.");
        let dc = CreateCompatibleDC(display);
        let mut data = null_mut();
        let meta = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let dib = CreateDIBSection(display, &meta, DIB_RGB_COLORS, &mut data, null_mut(), 0);
        let result = (|| {
            ensure!(
                !dc.is_null() && !dib.is_null() && !data.is_null(),
                "Couldn’t sample the display."
            );
            let old = SelectObject(dc, dib);
            ensure!(
                !old.is_null() && old as isize != -1,
                "Display sampling failed"
            );
            let ready = SetStretchBltMode(dc, HALFTONE) != 0
                && SetBrushOrgEx(dc, 0, 0, null_mut()) != 0
                && crate::foreground::interactive()
                && !super::super::management::revoked()
                && StretchBlt(dc, 0, 0, width, height, display, x, y, w, h, SRCCOPY) != 0
                && GdiFlush() != 0
                && crate::foreground::interactive();
            SelectObject(dc, old);
            ensure!(ready, INACTIVE);
            let pixels =
                std::slice::from_raw_parts(data.cast::<[u8; 4]>(), (width * height) as usize);
            bitmap(pixels, [width as usize, height as usize], grid, |p| {
                [p[2], p[1], p[0]]
            })
        })();
        if !dc.is_null() {
            DeleteDC(dc);
        }
        if !dib.is_null() {
            DeleteObject(dib);
        }
        ReleaseDC(null_mut(), display);
        result
    }
}
