//! Read-only desktop state for local lighting rules. The worker samples only
//! while rules are active. No keystrokes, button events or pointer history.
use std::time::Duration;

#[derive(Clone, Copy, Default)]
pub struct Activity {
    pub idle: Option<Duration>,
    pub display_off: Option<bool>,
    pub pointer: Option<(i32, i32)>,
}

pub use platform::sample;

/// Release the optional display listener before stopping the worker.
pub fn stop() {
    #[cfg(target_os = "windows")]
    platform::stop();
    #[cfg(target_os = "linux")]
    wayland::stop();
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::{
        ffi::c_void,
        mem::offset_of,
        ptr::null_mut,
        sync::{Condvar, Mutex},
    };
    use windows_sys::Win32::{
        Foundation::POINT,
        System::{
            Power::{
                DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, POWERBROADCAST_SETTING,
                PowerSettingRegisterNotification, PowerSettingUnregisterNotification,
            },
            SystemInformation::GetTickCount,
            SystemServices::GUID_SESSION_DISPLAY_STATUS,
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, GetCursorPos, PBT_POWERSETTINGCHANGE},
        },
    };

    // Registration can return before Windows delivers the initial status.
    // Never lock SUBSCRIPTION in the callback: Windows can also invoke it
    // synchronously while registering or wait for it during cancellation.
    #[derive(Default)]
    struct Display {
        value: Mutex<Option<u32>>,
        ready: Condvar,
    }
    impl Display {
        fn update(&self, value: Option<u32>) {
            if let Ok(mut state) = self.value.lock() {
                *state = value;
                self.ready.notify_all();
            }
        }
        fn off(&self, first: bool) -> Option<bool> {
            let mut state = self.value.lock().ok()?;
            if first && state.is_none() {
                state = self
                    .ready
                    .wait_timeout_while(state, Duration::from_millis(150), |v| v.is_none())
                    .ok()?
                    .0;
            }
            match *state {
                Some(0) => Some(true),
                Some(1 | 2) => Some(false), // On or dimmed.
                _ => None,
            }
        }
    }
    static DISPLAY: Display = Display {
        value: Mutex::new(None),
        ready: Condvar::new(),
    };
    static SUBSCRIPTION: Mutex<Option<HPOWERNOTIFY>> = Mutex::new(None);

    unsafe extern "system" fn changed(_: *const c_void, event: u32, setting: *const c_void) -> u32 {
        if event == PBT_POWERSETTINGCHANGE && !setting.is_null() {
            // SAFETY: This registration subscribes only to session display
            // status. Windows supplies a POWERBROADCAST_SETTING header followed
            // by DataLength bytes. Read the DWORD without assuming alignment.
            unsafe {
                let data = setting.cast::<POWERBROADCAST_SETTING>();
                if (&raw const (*data).DataLength).read_unaligned() == size_of::<u32>() as u32 {
                    let value = setting
                        .byte_add(offset_of!(POWERBROADCAST_SETTING, Data))
                        .cast::<u32>()
                        .read_unaligned();
                    DISPLAY.update(Some(value));
                }
            }
        }
        0
    }

    fn display_off() -> Option<bool> {
        let mut subscription = SUBSCRIPTION.lock().ok()?;
        let first = subscription.is_none();
        let handle = subscription.get_or_insert_with(|| {
            let mut params = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                Callback: Some(changed),
                Context: null_mut(),
            };
            let mut handle = null_mut();
            // SAFETY: The parameter block and output handle live through the
            // call. Windows copies the callback and context. Registration
            // delivers the initial state, then sends changes until stop().
            // https://learn.microsoft.com/windows/win32/api/powersetting/nf-powersetting-powersettingregisternotification
            let error = unsafe {
                PowerSettingRegisterNotification(
                    &GUID_SESSION_DISPLAY_STATUS,
                    DEVICE_NOTIFY_CALLBACK,
                    (&raw mut params).cast(),
                    &mut handle,
                )
            };
            // Remember a failed registration until the next lighting session.
            if error == 0 {
                handle as HPOWERNOTIFY
            } else {
                0
            }
        });
        if *handle == 0 {
            return None;
        }
        DISPLAY.off(first)
    }

    pub(super) fn stop() {
        if let Ok(mut subscription) = SUBSCRIPTION.lock() {
            // SAFETY: The mutex serializes registration and cancellation. If
            // cancellation fails, retain this handle to avoid duplicates.
            if let Some(handle) = *subscription
                && handle != 0
                && unsafe { PowerSettingUnregisterNotification(handle) } != 0
            {
                return;
            }
            *subscription = None;
            DISPLAY.update(None);
        }
    }

    fn elapsed(now: u32, last: u32) -> Option<Duration> {
        // Both counters wrap at 2^32 milliseconds. A timestamp slightly in
        // the future (possible with synthetic events) must not look idle.
        let age = now.wrapping_sub(last);
        (age <= i32::MAX as u32).then(|| Duration::from_millis(u64::from(age)))
    }

    pub fn sample() -> Activity {
        let mut input = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let mut point = POINT::default();
        // SAFETY: Both output buffers are initialized and remain live until
        // the synchronous calls return. Failures leave each field unknown.
        unsafe {
            Activity {
                idle: if GetLastInputInfo(&mut input) != 0 {
                    elapsed(GetTickCount(), input.dwTime)
                } else {
                    None
                },
                display_off: display_off(),
                pointer: (GetCursorPos(&mut point) != 0).then_some((point.x, point.y)),
            }
        }
    }

    #[test]
    fn registration_accepts_delayed_display_state_and_forgets_it_after_stop() {
        let display = Display::default();
        assert_eq!(display.off(false), None);
        std::thread::scope(|scope| {
            scope.spawn(|| display.update(Some(1)));
            assert_eq!(display.off(true), Some(false));
        });
        for (state, expected) in [
            (Some(0), Some(true)),
            (Some(2), Some(false)),
            (Some(3), None),
            (None, None),
        ] {
            display.update(state);
            assert_eq!(display.off(false), expected);
        }
    }

    #[test]
    fn idle_counter_wraps_and_rejects_future_input() {
        assert_eq!(elapsed(88_000, 28_000), Some(Duration::from_secs(60)));
        assert_eq!(elapsed(5, u32::MAX - 4), Some(Duration::from_millis(10)));
        assert_eq!(elapsed(100, 101), None);
    }
}

#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
pub use wayland::release_unused;

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use crate::foreground::x11;
    use x11rb::protocol::{dpms, screensaver, xproto};

    pub fn sample() -> Activity {
        if crate::foreground::LINUX_SESSION.wayland {
            return super::wayland::sample();
        }
        x11::query(|desktop| {
            let conn = &desktop.conn;
            // This core query also detects a disconnected server. Optional
            // extensions may be unavailable independently of one another.
            let reply = xproto::query_pointer(conn, desktop.root)?.reply()?;
            let pointer = reply
                .same_screen
                .then_some((i32::from(reply.root_x), i32::from(reply.root_y)));
            let idle = screensaver::query_info(conn, desktop.root)
                .ok()
                .and_then(|q| q.reply().ok())
                .map(|r| Duration::from_millis(u64::from(r.ms_since_user_input)));
            let display_off = dpms::capable(conn)
                .ok()
                .and_then(|q| q.reply().ok())
                .filter(|r| r.capable)
                .and_then(|_| dpms::info(conn).ok()?.reply().ok())
                .filter(|r| r.state)
                .and_then(|r| match r.power_level {
                    dpms::DPMSMode::ON => Some(false),
                    dpms::DPMSMode::STANDBY | dpms::DPMSMode::SUSPEND | dpms::DPMSMode::OFF => {
                        Some(true)
                    }
                    _ => None,
                });
            Ok(Some(Activity {
                idle,
                display_off,
                pointer,
            }))
        })
        .unwrap_or_default()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{ffi::c_void, ptr::null};

    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
        fn CGEventCreate(source: *const c_void) -> *const c_void;
        fn CGEventGetLocation(event: *const c_void) -> Point;
        fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayIsAsleep(display: u32) -> u32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
    }

    pub fn sample() -> Activity {
        // SAFETY: Read the combined session's idle duration for any input.
        // The temporary CGEvent is never posted and has one owned reference.
        // The display list is bounded and only initialized IDs are queried.
        unsafe {
            let seconds = CGEventSourceSecondsSinceLastEventType(0, u32::MAX);
            let event = CGEventCreate(null());
            let pointer = if event.is_null() {
                None
            } else {
                let p = CGEventGetLocation(event);
                CFRelease(event);
                (p.x.is_finite() && p.y.is_finite())
                    .then_some((p.x.round() as i32, p.y.round() as i32))
            };
            let mut displays = [0; 32];
            let mut count = 0;
            let result =
                CGGetOnlineDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count);
            let display_off =
                (result == 0 && (1..displays.len() as u32).contains(&count)).then(|| {
                    displays[..count as usize]
                        .iter()
                        .all(|&id| CGDisplayIsAsleep(id) != 0)
                });
            Activity {
                idle: Duration::try_from_secs_f64(seconds).ok(),
                display_off,
                pointer,
            }
        }
    }
}
