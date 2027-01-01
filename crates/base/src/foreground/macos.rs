//! AX works on the polling worker without AppKit's main-thread requirements.
//! Query only the current application, its focused window and fullscreen bit.
//! Don't trigger permission prompts or invoke System Events.
pub use super::mac_focus::Focus;
use super::mac_focus::{self, Identity};
use std::{
    ffi::{c_char, c_void},
    ptr::null,
    sync::Mutex,
};

type Ref = *const c_void;
const FAILURE: i32 = -25200; // kAXErrorFailure
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementCreateSystemWide() -> Ref;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementGetPid(element: Ref, pid: *mut libc::pid_t) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Ref, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(element: Ref, attribute: Ref, value: *mut Ref) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(p: Ref);
    fn CFStringCreateWithCString(a: Ref, s: *const c_char, enc: u32) -> Ref;
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFEqual(a: Ref, b: Ref) -> u8;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> u8;
}

struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
fn cf_string(s: &std::ffi::CStr) -> Option<Owned> {
    // SAFETY: Create returns one owned reference or null.
    let raw = unsafe { CFStringCreateWithCString(null(), s.as_ptr(), 0x08000100) };
    (!raw.is_null()).then(|| Owned(raw))
}

fn attribute(element: &Owned, key: &std::ffi::CStr, expected_type: usize) -> Option<Owned> {
    copy_attribute(element, key, expected_type).ok()
}

fn copy_attribute(
    element: &Owned,
    key: &std::ffi::CStr,
    expected_type: usize,
) -> Result<Owned, i32> {
    let name = cf_string(key).ok_or(FAILURE)?;
    let mut value = null();
    // SAFETY: All callers supply a live, type-checked AXUIElement. Copy
    // returns one owned CF object on success, released even on type mismatch.
    unsafe {
        let status = AXUIElementCopyAttributeValue(element.0, name.0, &mut value);
        if status != 0 {
            return Err(status);
        }
        if value.is_null() {
            return Err(FAILURE);
        }
        let value = Owned(value);
        (CFGetTypeID(value.0) == expected_type)
            .then_some(value)
            .ok_or(FAILURE)
    }
}

pub fn trusted() -> bool {
    // SAFETY: this read-only preflight takes no arguments and never prompts.
    unsafe { AXIsProcessTrusted() != 0 }
}

fn focused_app() -> Option<Owned> {
    if !trusted() {
        return None;
    }
    // SAFETY: Create returns an owned element. Copying its focused application
    // gives the caller an independent reference, valid after the root drops.
    unsafe {
        let root = AXUIElementCreateSystemWide();
        if root.is_null() {
            return None;
        }
        let root = Owned(root);
        if AXUIElementSetMessagingTimeout(root.0, 0.15) != 0 {
            return None;
        }
        attribute(&root, c"AXFocusedApplication", AXUIElementGetTypeID())
    }
}

pub(crate) fn focused_bounds() -> Option<[i32; 4]> {
    // CGPoint and CGSize each consist of two CGFloat values on 64-bit macOS.
    #[repr(C)]
    #[derive(Default)]
    struct Pair(f64, f64);
    unsafe extern "C" {
        fn AXValueGetTypeID() -> usize;
        fn AXValueGetValue(value: Ref, kind: u32, result: *mut Pair) -> u8;
    }
    // SAFETY: both attributes are checked AXValues before reading a CGPoint
    // (type 1) or CGSize (type 2). Every owned reference stays in this scope.
    unsafe {
        let app = focused_app()?;
        let window = window_of(&app, process_id(&app)?).ok()?;
        let pos = attribute(&window, c"AXPosition", AXValueGetTypeID())?;
        let size = attribute(&window, c"AXSize", AXValueGetTypeID())?;
        let (mut p, mut s) = (Pair::default(), Pair::default());
        if AXValueGetValue(pos.0, 1, &mut p) == 0 || AXValueGetValue(size.0, 2, &mut s) == 0 {
            return None;
        }
        mac_focus::bounds([p.0, p.1, s.0, s.1])
    }
}

fn process_id(element: &Owned) -> Option<i32> {
    let mut pid = 0;
    // SAFETY: the caller owns this AX element during the whole query.
    (unsafe { AXUIElementGetPid(element.0, &mut pid) } == 0 && pid > 0).then_some(pid)
}

fn window_of(app: &Owned, pid: i32) -> Result<Owned, i32> {
    // SAFETY: AXUIElementGetTypeID takes no arguments.
    let window = copy_attribute(app, c"AXFocusedWindow", unsafe { AXUIElementGetTypeID() })?;
    // Don't attach another process's dimensions or fullscreen state to this
    // app. Keep the AX errors above intact for windowless mouse shortcuts.
    if process_id(&window) != Some(pid) {
        return Err(FAILURE);
    }
    Ok(window)
}

// A window retained for comparison only. CFHash can collide even for
// distinct windows in the same process. Never read window contents.
struct Window {
    element: Owned,
}

// SAFETY: this is an owned, immutable AX reference. Once moved into the
// identity cache it is used only for CFEqual and CFRelease, exclusively
// under the same mutex. Never transfer arbitrary AX attribute values.
unsafe impl Send for Window {}

impl PartialEq for Window {
    fn eq(&self, other: &Self) -> bool {
        // SAFETY: both objects are retained AX elements for the whole call.
        unsafe { CFEqual(self.element.0, other.element.0) != 0 }
    }
}

fn focused_window() -> Option<(i32, Result<Window, i32>)> {
    let app = focused_app()?;
    let pid = process_id(&app)?;
    // SAFETY: the application element remains owned throughout the query.
    if pid as u32 == std::process::id()
        || unsafe { AXUIElementSetMessagingTimeout(app.0, 0.15) } != 0
    {
        return None;
    }
    let window = window_of(&app, pid).map(|element| Window { element });
    Some((pid, window))
}

pub fn shortcut_focus() -> Option<Focus> {
    static CURRENT: Mutex<Identity<Window>> = Mutex::new(Identity::new());
    // Complete every accessibility request before taking the cache lock.
    let sample = focused_window();
    CURRENT.lock().ok()?.observe(sample)
}

pub(crate) fn active_window() -> Option<u64> {
    shortcut_focus()?.window()
}

pub fn windowless_pid() -> Option<i32> {
    shortcut_focus()?.mouse_app()
}

struct Application {
    pid: i32,
    name: String,
    full: Option<bool>,
}

fn application() -> Option<Application> {
    let app = focused_app()?;
    let pid = process_id(&app)?;
    let window = window_of(&app, pid).ok()?;
    let mut name = [0u8; 256];
    // SAFETY: the window is a live AX element. Only a checked CFBoolean
    // reaches CFBooleanGetValue. proc_name writes at most the buffer size.
    let (full, len) = unsafe {
        let full = copy_attribute(&window, c"AXFullScreen", CFBooleanGetTypeID())
            .map(|v| CFBooleanGetValue(v.0) != 0);
        (
            full,
            libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32),
        )
    };
    Some(Application {
        pid,
        name: crate::programs::process_text(&name, len)?.to_owned(),
        full: mac_focus::fullscreen(full),
    })
}

pub fn foreground() -> Option<(bool, String)> {
    // The browser wheel follows the application name even when AX cannot
    // report fullscreen state. Preserve the original raw lookup for it.
    let app = application()?;
    Some((app.full.unwrap_or(false), app.name))
}

pub(super) fn foreground_observation(with_path: bool) -> Option<super::FullscreenObservation> {
    let app = application()?;
    let full = app.full?;
    Some(super::FullscreenObservation {
        full,
        name: app.name,
        executable: if full && with_path {
            crate::programs::process_path(app.pid)
        } else {
            None
        },
    })
}
