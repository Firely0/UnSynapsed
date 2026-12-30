use super::native::{Grid, HEIGHT, WIDTH};
use super::*;
use anyhow::Context;
use monitors::{INACTIVE, Screen};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID,
};
use std::{ffi::c_void, ptr::NonNull};
type Ref = *mut c_void;
type Session = CFDictionary<CFString, CFType>;
#[repr(C)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGSessionCopyCurrentDictionary() -> Option<NonNull<Session>>;
    fn CGDisplayIsActive(display: u32) -> libc::boolean_t;
    fn CGDisplayIsAsleep(display: u32) -> libc::boolean_t;
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayRotation(d: u32) -> f64;
    fn CGDisplayUnitNumber(d: u32) -> u32;
    fn CGDisplayCreateImageForRect(d: u32, rect: Rect) -> Ref;
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGBitmapContextCreate(
        data: Ref,
        w: usize,
        h: usize,
        bits: usize,
        stride: usize,
        space: Ref,
        flags: u32,
    ) -> Ref;
    fn CGContextDrawImage(ctx: Ref, rect: Rect, image: Ref);
    fn CGColorSpaceRelease(c: Ref);
    fn CGImageRelease(i: Ref);
    fn CGContextRelease(ctx: Ref);
}

pub(super) fn discover() -> Result<Vec<Monitor>> {
    ensure!(!crate::TEST_SUPPORT, "Cannot enumerate active displays");
    // Use one extra slot to detect a truncated list. Querying the display
    // mode does not inspect pixels or request Screen Recording permission.
    let mut displays = [0; monitors::LIMIT + 1];
    let mut count = 0;
    // SAFETY: both outputs are valid and the array has exactly this capacity.
    let status =
        unsafe { CGGetActiveDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count) };
    ensure!(
        status == 0 && count as usize <= monitors::LIMIT,
        "Cannot enumerate active displays"
    );
    let primary = CGMainDisplayID();
    let mut screens = Vec::with_capacity(count as usize);
    for &id in &displays[..count as usize] {
        ensure!(id != 0, "Cannot enumerate active displays");
        let bounds = CGDisplayBounds(id);
        let mode = CGDisplayCopyDisplayMode(id).context("Cannot enumerate active displays")?;
        let mode = Some(&*mode);
        // SAFETY: read scalar metadata for an ID from the bounded active list.
        let (rotation, unit) = unsafe { (CGDisplayRotation(id), CGDisplayUnitNumber(id)) };
        ensure!(rotation.is_finite(), "Cannot enumerate active displays");
        screens.push(Screen::quartz(
            id,
            [
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width,
                bounds.size.height,
            ],
            [
                CGDisplayMode::pixel_width(mode),
                CGDisplayMode::pixel_height(mode),
            ],
            id == primary,
            (
                rotation.to_bits(),
                unit,
                CGDisplayMode::io_display_mode_id(mode),
            ),
        )?);
    }
    monitors::layout(screens, ())
}

// This only checks console flags. Room lights can use the same test
// without opening a screen or requesting screen access.
pub(crate) fn active_session() -> Result<()> {
    ensure!(!crate::TEST_SUPPORT, INACTIVE);
    // SAFETY: this Copy function returns an owned dictionary of Core
    // Foundation values keyed by strings for the caller's Quartz session.
    // Inspect only state flags, retaining no session or account metadata.
    let session =
        unsafe { CFRetained::from_raw(CGSessionCopyCurrentDictionary().context(INACTIVE)?) };
    monitors::quartz_session(|key| {
        session
            .get(&CFString::from_str(key))
            .map(|value| {
                value
                    .downcast_ref::<CFBoolean>()
                    .map(CFBoolean::as_bool)
                    .context(INACTIVE)
            })
            .transpose()
    })
}

fn guard(screen: Screen) -> Result<()> {
    active_session()?;
    let id = screen.quartz_id()?;
    // SAFETY: the selected display ID was checked against the active list.
    // Preflight only checks existing access and never prompts for permission.
    unsafe {
        ensure!(
            CGDisplayIsActive(id) != 0 && CGDisplayIsAsleep(id) == 0,
            INACTIVE
        );
        ensure!(
            CGPreflightScreenCaptureAccess(),
            "Allow Screen Recording for UnSynapsed in Privacy & Security to use Ambient."
        );
    }
    Ok(())
}

pub(super) fn color(area: Area, grid: Option<&mut Grid>, monitor: Option<Monitor>) -> Result<Rgb> {
    monitors::guarded_capture(monitor, grid, discover, guard, |screen, output| {
        let (id, [x, y, w, h]) = screen.quartz_rect(area)?;
        read(id, Rect { x, y, w, h }, output)
    })
}

pub(super) fn preview_snapshot(area: Area, monitor: Option<Monitor>) -> Result<Thumbnail> {
    monitors::guarded_capture(monitor, None, discover, guard, |screen, _| {
        let (id, [x, y, w, h]) = screen.quartz_rect(area)?;
        read_thumbnail(id, Rect { x, y, w, h })
    })
}

fn read_thumbnail(id: u32, rect: Rect) -> Result<Thumbnail> {
    crate::catalog::scenes::require_management()?;
    let [pw, ph] = crate::thumbnail::fit(
        rect.w as u32,
        rect.h as u32,
        crate::thumbnail::MAX_W,
        crate::thumbnail::MAX_H,
    );
    ensure!(
        pw > 0 && ph > 0,
        "Could not read the selected screen region."
    );
    let (width, height) = (pw as usize, ph as usize);
    // SAFETY: the checked display-local crop belongs to this display ID.
    // The fixed RGBA buffer outlives its drawing context. Release every
    // owned Core Graphics object before handing the result to the caller.
    unsafe {
        let image = CGDisplayCreateImageForRect(id, rect);
        ensure!(
            !image.is_null(),
            "The display does not allow Ambient to read that region."
        );
        let space = CGColorSpaceCreateDeviceRGB();
        if space.is_null() {
            CGImageRelease(image);
            anyhow::bail!("Missing RGB color space")
        }
        let mut rgba = vec![[0u8; 4]; width * height];
        let ctx = CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            space,
            0x4001,
        );
        CGColorSpaceRelease(space);
        if !ctx.is_null() {
            CGContextDrawImage(
                ctx,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: width as f64,
                    h: height as f64,
                },
                image,
            );
            CGContextRelease(ctx);
        }
        CGImageRelease(image);
        ensure!(
            !ctx.is_null(),
            "Unable to read RGB values from this display."
        );
        let mut rgb = Vec::with_capacity(width * height * 3);
        for p in &rgba {
            rgb.extend_from_slice(&[p[0], p[1], p[2]]);
        }
        Ok(Thumbnail {
            width: pw,
            height: ph,
            rgb,
        })
    }
}

fn read(id: u32, rect: Rect, grid: Option<&mut Grid>) -> Result<Rgb> {
    crate::catalog::scenes::require_management()?;
    let width = WIDTH.min(rect.w as usize);
    let height = HEIGHT.min(rect.h as usize);
    // SAFETY: the checked display-local crop belongs to this display ID.
    // The fixed RGBA buffer outlives its drawing context. Release every
    // owned Core Graphics object before handing the result to the caller.
    unsafe {
        let image = CGDisplayCreateImageForRect(id, rect);
        ensure!(
            !image.is_null(),
            "The display does not allow Ambient to read that region."
        );
        let space = CGColorSpaceCreateDeviceRGB();
        if space.is_null() {
            CGImageRelease(image);
            anyhow::bail!("Missing RGB color space")
        }
        let mut rgba = vec![[0u8; 4]; width * height];
        let ctx = CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            space,
            0x4001,
        );
        CGColorSpaceRelease(space);
        if !ctx.is_null() {
            CGContextDrawImage(
                ctx,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: width as f64,
                    h: height as f64,
                },
                image,
            );
            CGContextRelease(ctx);
        }
        CGImageRelease(image);
        ensure!(
            !ctx.is_null(),
            "Unable to read RGB values from this display."
        );
        bitmap(&rgba, [width, height], grid, |p| [p[0], p[1], p[2]])
    }
}
