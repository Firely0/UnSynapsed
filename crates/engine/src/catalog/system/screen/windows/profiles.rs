//! Resolve the newer display APIs at runtime. Older Windows installations
//! can continue to use all the other controls without mscms exports.
use super::*;
use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, LocalFree},
        System::LibraryLoader::*,
    },
    core::{s, w},
};
struct Module(HMODULE);
impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: exactly one owned LoadLibraryExW reference.
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
struct Allocation(*mut std::ffi::c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: mscms returns these two buffers with LocalFree ownership.
        unsafe {
            LocalFree(self.0);
        }
    }
}

// WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER, CPT_ICC,
// CPST_STANDARD_DISPLAY_COLOR_MODE from icm.h.
const SYSTEM: i32 = 0;
const USER: i32 = 1;
const ICC: i32 = 0;
const SDR: i32 = 7;
const HDR: i32 = 8;
const STANDARD_ONLY: &str = "Use standard color mode for ICC profile switching.";
const USER_ONLY: &str = "Enable per-user display profiles in Windows Color Management first.";
type Scope = unsafe extern "system" fn(LUID, u32, *mut i32) -> i32;
type List = unsafe extern "system" fn(i32, LUID, u32, *mut *mut *mut u16, *mut u32) -> i32;
type Get = unsafe extern "system" fn(i32, LUID, u32, i32, i32, *mut *mut u16) -> i32;
type Set = unsafe extern "system" fn(i32, *const u16, i32, i32, LUID, u32) -> i32;
struct Api {
    scope: Scope,
    list: List,
    get: Get,
    set: Set,
    _module: Module,
}
fn open() -> Result<Api> {
    let msg = "Windows color profile associations require a newer version of Windows";
    // SAFETY: library is from System32. Resolve each by its exact name and
    // signature from icm.h. The module remains loaded throughout the calls.
    unsafe {
        let h = LoadLibraryExW(w!("mscms.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        ensure!(!h.is_null(), "{msg}");
        let library = Module(h);
        Ok(Api {
            scope: std::mem::transmute::<unsafe extern "system" fn() -> isize, Scope>(
                GetProcAddress(h, s!("ColorProfileGetDisplayUserScope")).context(msg)?,
            ),
            get: std::mem::transmute::<unsafe extern "system" fn() -> isize, Get>(
                GetProcAddress(h, s!("ColorProfileGetDisplayDefault")).context(msg)?,
            ),
            set: std::mem::transmute::<unsafe extern "system" fn() -> isize, Set>(
                GetProcAddress(h, s!("ColorProfileSetDisplayDefaultAssociation")).context(msg)?,
            ),
            list: std::mem::transmute::<unsafe extern "system" fn() -> isize, List>(
                GetProcAddress(h, s!("ColorProfileGetDisplayList")).context(msg)?,
            ),
            _module: library,
        })
    }
}

unsafe fn name(ptr: *const u16) -> Result<String> {
    ensure!(!ptr.is_null(), "Missing profile name");
    for i in 0..32768 {
        // SAFETY: callers pass valid NUL-terminated LPWSTRs returned by WCS.
        if unsafe { *ptr.add(i) } == 0 {
            return Ok(String::from_utf16(unsafe {
                std::slice::from_raw_parts(ptr, i)
            })?);
        }
    }
    bail!("Invalid color profile name")
}
// WCS subtypes describe associations, not the display's vendor preset.
// HDR uses EXTENDED. Wide-color SDR still uses STANDARD.
// https://learn.microsoft.com/en-us/windows/win32/wcs/advanced-color-icc-profiles
fn association(signal: Option<Signal>, scope: i32) -> Result<(i32, Option<&'static str>)> {
    ensure!(matches!(scope, SYSTEM | USER), USER_ONLY);
    let (kind, locked) = match signal {
        Some(Signal::Standard) => (SDR, (scope == SYSTEM).then_some(USER_ONLY)),
        Some(Signal::Wide) => (SDR, Some(STANDARD_ONLY)),
        Some(Signal::Hdr) => (HDR, Some(STANDARD_ONLY)),
        Some(Signal::Advanced) | None => bail!(STANDARD_ONLY),
    };
    Ok((kind, locked))
}

fn names(api: &Api, out: &Output) -> Result<Vec<String>> {
    let mut count = 0;
    let mut data = null_mut();
    // SAFETY: list and count are writable. The returned pointer table
    // and strings remain allocated until each name has been copied.
    unsafe {
        ensure!(
            (api.list)(USER, out.luid, out.source, &mut data, &mut count) >= 0 && !data.is_null(),
            "No profiles associated with this display"
        );
        let _list = Allocation(data.cast());
        ensure!(
            (1..=1024).contains(&count),
            "No selectable display profiles"
        );
        std::slice::from_raw_parts(data, count as usize)
            .iter()
            .map(|&ptr| name(ptr))
            .collect()
    }
}
pub(super) fn read(out: &Output) -> Result<Profiles> {
    let api = open()?;
    let (a, id) = (out.luid, out.source);
    let mut scope = -1;
    // SAFETY: output pointers are writable. Read the default on its
    // actual scope even if editing is unavailable or listing fails.
    unsafe {
        ensure!((api.scope)(a, id, &mut scope) >= 0, USER_ONLY);
        let (kind, mut read_only) = association(out.signal, scope)?;
        let mut ptr = null_mut();
        ensure!(
            (api.get)(scope, a, id, ICC, kind, &mut ptr) >= 0 && !ptr.is_null(),
            "No active ICC profile was reported for this display."
        );
        let _default = Allocation(ptr.cast());
        let current = name(ptr)?;
        let names = if read_only.is_none() {
            names(&api, out).unwrap_or_else(|_| {
                read_only = Some("No selectable color profiles are associated with this panel.");
                vec![current.clone()]
            })
        } else {
            vec![current.clone()]
        };
        Profiles {
            names,
            current,
            read_only,
        }
        .normalize()
        .map_err(anyhow::Error::msg)
    }
}
pub(super) fn apply(out: &Output, panel: &Panel, profile: &str) -> Result<()> {
    let api = open()?;
    let actual = read(out)?;
    ensure!(
        actual.read_only.is_none()
            && panel.colors.as_ref().ok() == Some(&actual)
            && actual.names.iter().any(|s| s == profile),
        "Profile is no longer associated with this display"
    );
    let wide = profile.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: a terminated string reported by this exact display and account.
    let hr = unsafe { (api.set)(USER, wide.as_ptr(), ICC, SDR, out.luid, out.source) };
    ensure!(hr >= 0, "Windows rejected the color profile ({hr:#x})");
    Ok(())
}

#[test]
fn only_standard_per_user_profiles_are_writable() -> Result<()> {
    assert_eq!(association(Some(Signal::Standard), USER)?, (SDR, None));
    assert_eq!(
        association(Some(Signal::Standard), SYSTEM)?,
        (SDR, Some(USER_ONLY))
    );
    for scope in [SYSTEM, USER] {
        assert_eq!(
            association(Some(Signal::Wide), scope)?,
            (SDR, Some(STANDARD_ONLY))
        );
        assert_eq!(
            association(Some(Signal::Hdr), scope)?,
            (HDR, Some(STANDARD_ONLY))
        );
        assert!(association(Some(Signal::Advanced), scope).is_err());
        assert!(association(None, scope).is_err());
    }
    assert!(association(Some(Signal::Standard), -1).is_err());
    Ok(())
}
