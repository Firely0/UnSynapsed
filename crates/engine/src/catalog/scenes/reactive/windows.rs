//! Read only the Windows keyboard class lock indicators of this USB
//! arrival. A worker's GetKeyState snapshot can be stale when another
//! window has focus. GetAsyncKeyState's low bit is not a lock state.
use super::Indicators;
use crate::catalog::{devnode, scenes, units, usb_windows};
use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::{
        GUID_DEVINTERFACE_KEYBOARD, IOCTL_KEYBOARD_QUERY_INDICATORS, KEYBOARD_CAPS_LOCK_ON,
        KEYBOARD_INDICATOR_PARAMETERS, KEYBOARD_NUM_LOCK_ON, KEYBOARD_SCROLL_LOCK_ON,
    },
    Foundation::ERROR_IO_PENDING,
    Storage::FileSystem::{FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE},
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED},
        Threading::{CreateEventW, GetCurrentThreadId},
    },
    UI::{
        Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL},
        WindowsAndMessaging::*,
    },
};

const AGE: Duration = Duration::from_millis(200);
const PERIOD: Duration = Duration::from_millis(32);

static ACTIVE: AtomicBool = AtomicBool::new(false);
static READERS: Mutex<Vec<Weak<Focused>>> = Mutex::new(Vec::new());

struct Focused {
    policy: scenes::DeviceLighting,
    unit: units::Unit,
    permission: Option<Arc<AtomicBool>>,
    requested: u8,
    last: Mutex<Option<(Instant, usize, Indicators)>>,
}
impl Focused {
    fn authorized(&self) -> bool {
        self.permission
            .as_ref()
            .is_none_or(|p| !p.load(Ordering::Acquire))
            && self.policy.allowed(self.unit)
    }
    fn current(&self, now: Instant, window: usize) -> Option<Indicators> {
        let (at, source, state) = (*self.last.lock().ok()?)?;
        (source == window && window != 0 && now.duration_since(at) <= AGE && self.authorized())
            .then_some(state)
    }
}

fn lock_bits(requested: u8, mut state: impl FnMut(u16) -> i16) -> Indicators {
    let mut on = 0;
    for (i, key) in [VK_NUMLOCK, VK_CAPITAL, VK_SCROLL].into_iter().enumerate() {
        if requested & (1 << i) != 0 && state(key) & 1 != 0 {
            on |= 1 << i;
        }
    }
    Indicators {
        known: requested,
        on,
    }
}

/// Called on the UI thread after Windows delivers a message. A focused
/// window knows its own queue's lock state even when the driver declines
/// the indicator query. No message data or key history crosses threads.
pub fn refresh_lock_indicators(message: u32) {
    if crate::TEST_SUPPORT
        || !ACTIVE.load(Ordering::Acquire)
        || !matches!(
            message,
            WM_KEYDOWN
                | WM_SYSKEYDOWN
                | WM_KEYUP
                | WM_SYSKEYUP
                | WM_PAINT
                | WM_SETFOCUS
                | WM_LBUTTONUP
        )
    {
        return;
    }
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    readers.retain(|r| r.strong_count() != 0);
    if readers.is_empty() {
        ACTIVE.store(false, Ordering::Release);
        return;
    }
    // SAFETY: compare only a borrowed foreground identity and its owner
    // thread. Never attach to another queue or change keyboard focus.
    let window = unsafe { GetForegroundWindow() };
    if window.is_null()
        || unsafe { GetWindowThreadProcessId(window, null_mut()) != GetCurrentThreadId() }
        || !crate::foreground::interactive()
    {
        return;
    }
    let now = Instant::now();
    for reader in readers
        .iter()
        .filter_map(Weak::upgrade)
        .filter(|r| r.authorized())
    {
        // SAFETY: inspect only the lock bits of selected toggle keys.
        let state = lock_bits(reader.requested, |key| unsafe {
            GetKeyState(i32::from(key))
        });
        if let Ok(mut last) = reader.last.lock() {
            *last = Some((now, window as usize, state));
        }
    }
}

pub(super) struct Lights {
    focused: Arc<Focused>,
    background: Option<Background>,
}

struct Background {
    last: Arc<Mutex<Option<(Instant, Indicators)>>>,
    request: SyncSender<Instant>,
    sent: Option<Instant>,
}

// An interactive remote session can have a foreground window without
// owning the keyboard attached to the local console.
fn attached() -> bool {
    crate::foreground::on_console() && crate::foreground::interactive()
}

impl Lights {
    pub(super) fn open(pid: u16, requested: u8) -> Option<Self> {
        if requested == 0 || crate::TEST_SUPPORT {
            return None;
        }
        let (policy, unit) = scenes::frame_context(pid)?;
        if unit.pid != pid || unit.bluetooth || unit == unit.persistent() {
            return None;
        }
        let focused = Arc::new(Focused {
            policy,
            unit,
            permission: scenes::frame_lease(),
            requested,
            last: Mutex::new(None),
        });
        let session = Arc::downgrade(&focused);
        if let Ok(mut readers) = READERS.lock() {
            readers.retain(|r| r.strong_count() != 0);
            readers.push(session.clone());
            ACTIVE.store(true, Ordering::Release);
        }
        let last = Arc::new(Mutex::new(None));
        let output = Arc::downgrade(&last);
        let (request, wake) = sync_channel::<Instant>(1);
        // Discovery, device I/O and even cancellation always stay off
        // the USB lighting worker. No free-running polling or input log.
        let background = thread::Builder::new()
            .name("studio-indicators".into())
            .spawn(move || {
                let active = || {
                    output.strong_count() != 0
                        && session.upgrade().is_some_and(|r| r.authorized())
                        && attached()
                };
                if !active() {
                    return;
                }
                let Some(port) = Port::open(unit, active) else {
                    return;
                };
                while let Ok(start) = wake.recv() {
                    if !active() {
                        break;
                    }
                    if start.elapsed() > AGE {
                        continue;
                    }
                    let Some(lights) = port.query(requested) else {
                        break;
                    };
                    if !active() {
                        break;
                    }
                    let Some(output) = output.upgrade() else {
                        break;
                    };
                    if let Ok(mut last) = output.lock() {
                        *last = Some((start, lights));
                    }
                }
            })
            .ok()
            .map(|_| Background {
                last,
                request,
                sent: None,
            });
        Some(Self {
            focused,
            background,
        })
    }

    pub(super) fn sample(&mut self) -> Indicators {
        let now = Instant::now();
        // SAFETY: this is an identity check only. A previous window's
        // message queue is not authoritative after a focus change.
        let window = unsafe { GetForegroundWindow() } as usize;
        let leds = self.sample_at(now, attached());
        self.focused.current(now, window).unwrap_or(leds)
    }

    fn sample_at(&mut self, now: Instant, attached: bool) -> Indicators {
        // Drop the queued sender and cache together. A delayed reply
        // belongs to the old grant, even after a quick re-enable.
        if !attached || !self.focused.authorized() {
            self.background = None;
        }
        self.background
            .as_mut()
            .map_or_else(Indicators::default, |r| r.sample_at(now))
    }
}

impl Background {
    fn sample_at(&mut self, now: Instant) -> Indicators {
        if self
            .sent
            .is_none_or(|sent| now.duration_since(sent) >= PERIOD)
        {
            match self.request.try_send(now) {
                Ok(()) => self.sent = Some(now),
                Err(TrySendError::Full(_)) => (),
                Err(TrySendError::Disconnected(_)) => return Indicators::default(),
            }
        }
        self.last
            .lock()
            .ok()
            .and_then(|last| *last)
            .filter(|(sample, _)| now.duration_since(*sample) <= AGE)
            .map_or_else(Indicators::default, |(_, lights)| lights)
    }
}

// Only the primary typing interface. Do not treat secondary macro or
// consumer interfaces, receiver siblings or a PID substring as that device.
fn typing(id: &str, pid: u16) -> bool {
    let id = id.to_ascii_uppercase();
    let Some((hardware, instance)) = id.strip_prefix(r"HID\").and_then(|id| id.split_once('\\'))
    else {
        return false;
    };
    let Some(collection) = hardware.strip_prefix(&format!("VID_1532&PID_{pid:04X}&MI_00")) else {
        return false;
    };
    !instance.is_empty()
        && !instance.contains('\\')
        && (collection.is_empty()
            || collection
                .strip_prefix("&COL")
                .is_some_and(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_hexdigit())))
}

struct Port {
    file: File,
    signal: OwnedHandle,
}

impl Port {
    fn open(unit: units::Unit, active: impl Fn() -> bool) -> Option<Self> {
        let mut found = None;
        for id in usb_windows::nodes("HID").ok()? {
            if !typing(&id, unit.pid) {
                continue;
            }
            for path in usb_windows::paths_for(&GUID_DEVINTERFACE_KEYBOARD, &id).ok()? {
                if units::matches_input(unit.pid, &path, unit.token()) {
                    if found.is_some()
                        || !devnode::instance_id(&path).ok()?.eq_ignore_ascii_case(&id)
                    {
                        return None;
                    }
                    found = Some(path);
                }
            }
        }
        let path = found?;
        if !active() {
            return None;
        }
        let file = OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(&path)
            .ok()?;
        if !units::matches_input(unit.pid, &path, unit.token()) {
            return None;
        }
        // SAFETY: private, non-inheritable manual-reset event.
        let signal = unsafe { CreateEventW(null(), 1, 0, null()) };
        if signal.is_null() {
            return None;
        }
        // SAFETY: the preceding call transferred sole ownership.
        let signal = unsafe { OwnedHandle::from_raw_handle(signal) };
        Some(Self { file, signal })
    }

    // https://learn.microsoft.com/windows/win32/api/ntddkbd/ni-ntddkbd-ioctl_keyboard_query_indicators
    // This query requires FILE_ANY_ACCESS. Never request keyboard read or
    // write access, install a hook, redirect input or change the indicators.
    fn query(&self, requested: u8) -> Option<Indicators> {
        let mut ov = OVERLAPPED {
            hEvent: self.signal.as_raw_handle(),
            ..Default::default()
        };
        let file = self.file.as_raw_handle();
        let input = KEYBOARD_INDICATOR_PARAMETERS::default();
        let mut output = KEYBOARD_INDICATOR_PARAMETERS::default();
        let size = size_of::<KEYBOARD_INDICATOR_PARAMETERS>() as u32;
        let mut n = 0;
        // SAFETY: the fixed-size buffers and event live until completion,
        // including the race between cancellation and a driver response.
        unsafe {
            if DeviceIoControl(
                file,
                IOCTL_KEYBOARD_QUERY_INDICATORS,
                (&raw const input).cast(),
                size,
                (&raw mut output).cast(),
                size,
                null_mut(),
                &raw mut ov,
            ) == 0
                && io::Error::last_os_error().raw_os_error() != Some(ERROR_IO_PENDING as i32)
            {
                return None;
            }
            if GetOverlappedResultEx(file, &raw const ov, &mut n, 64, 0) == 0 {
                CancelIoEx(file, &raw const ov);
                GetOverlappedResult(file, &raw const ov, &mut n, 1);
                return None;
            }
        }
        decode(n, output.LedFlags, requested)
    }
}

fn decode(n: u32, flags: u16, requested: u8) -> Option<Indicators> {
    let flags = u32::from(flags);
    if n as usize != size_of::<KEYBOARD_INDICATOR_PARAMETERS>()
        || flags & !(KEYBOARD_NUM_LOCK_ON | KEYBOARD_CAPS_LOCK_ON | KEYBOARD_SCROLL_LOCK_ON) != 0
    {
        return None;
    }
    let mut on = 0;
    for (i, bit) in [
        KEYBOARD_NUM_LOCK_ON,
        KEYBOARD_CAPS_LOCK_ON,
        KEYBOARD_SCROLL_LOCK_ON,
    ]
    .into_iter()
    .enumerate()
    {
        if flags & bit != 0 {
            on |= 1 << i;
        }
    }
    Some(Indicators {
        known: requested,
        on: on & requested,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focused() -> Arc<Focused> {
        Arc::new(Focused {
            policy: scenes::DeviceLighting::default(),
            unit: units::Unit::new(0x26c, b"selected", 1),
            permission: Some(Arc::new(AtomicBool::new(false))),
            requested: 2,
            last: Mutex::new(None),
        })
    }

    #[test]
    fn foreground_snapshots_use_the_toggle_bit_and_expire_on_focus_or_permission_loss() {
        let reader = focused();
        let now = Instant::now();
        // A physical hold with the lock disabled is not a toggle.
        assert_eq!(lock_bits(7, |_| i16::MIN).on, 0);
        let state = lock_bits(reader.requested, |key| {
            assert_eq!(key, VK_CAPITAL);
            1
        });
        assert_eq!(state, Indicators { known: 2, on: 2 });
        *reader.last.lock().unwrap() = Some((now, 42, state));
        assert_eq!(reader.current(now, 42), Some(state));
        assert_eq!(reader.current(now, 0), None);
        assert_eq!(reader.current(now, 8), None);
        assert_eq!(reader.current(now + AGE + PERIOD, 42), None);
        reader
            .permission
            .as_ref()
            .unwrap()
            .store(true, Ordering::Release);
        assert_eq!(reader.current(now, 42), None);
        reader
            .permission
            .as_ref()
            .unwrap()
            .store(false, Ordering::Release);
        reader.policy.update(&[reader.unit.folder()].into());
        assert_eq!(reader.current(now, 42), None);
    }

    #[test]
    fn only_the_selected_keyboard_typing_collection_can_supply_indicators() {
        let exact = r"HID\VID_1532&PID_026C&MI_00\arrival";
        assert!(typing(exact, 0x26c));
        assert!(typing(r"hid\vid_1532&pid_026c&mi_00&col01\a", 0x26c));
        assert!(!typing(exact, 0x26d));
        for id in [
            r"USB\VID_1532&PID_026C&MI_00\a",
            r"HID\VID_1532&PID_026C&MI_01\a",
            r"HID\VID_1532&PID_026C&MI_000\a",
            r"HID\VID_1532&PID_026C&MI_00&Col1\a",
            r"HID\VID_1532&PID_026C&MI_00\",
            r"HID\VID_1532&PID_026C&MI_00\a\b",
            r"HID\VID_1532&PID_026C&MI_00&VID_1234\a",
        ] {
            assert!(!typing(id, 0x26c), "{id}");
        }
        // Test feature and any call without a singleton lock suppress discovery.
        assert!(Lights::open(0x26c, 2).is_none());
        assert!(Lights::open(0x26c, 0).is_none());
    }

    #[test]
    fn only_selected_local_indicator_bits_from_complete_replies_are_accepted() {
        assert_eq!(IOCTL_KEYBOARD_QUERY_INDICATORS >> 14 & 3, 0); // FILE_ANY_ACCESS
        for (native, canonical) in [(1, 4), (2, 1), (4, 2), (5, 6), (7, 7)] {
            for requested in 1..8 {
                assert_eq!(
                    decode(4, native, requested),
                    Some(Indicators {
                        known: requested,
                        on: canonical & requested
                    })
                );
            }
        }
        for n in [0, 1, 2, 3, 5, 90] {
            assert_eq!(decode(n, 4, 2), None);
        }
        for flag in [0x08, 0x10, 0x80, 0x4000, 0x8000] {
            assert_eq!(decode(4, flag | 4, 2), None);
        }
    }

    #[test]
    fn revoked_permissions_discard_even_a_fresh_background_indicator() {
        for revoke in ["global", "device", "console"] {
            let (request, wake) = sync_channel(1);
            let now = Instant::now();
            let mut lights = Lights {
                focused: focused(),
                background: Some(Background {
                    last: Arc::new(Mutex::new(Some((now, Indicators { known: 2, on: 2 })))),
                    request,
                    sent: None,
                }),
            };
            if revoke == "global" {
                lights
                    .focused
                    .permission
                    .as_ref()
                    .unwrap()
                    .store(true, Ordering::Release);
            } else if revoke == "device" {
                lights
                    .focused
                    .policy
                    .update(&[lights.focused.unit.folder()].into());
            }
            assert_eq!(
                lights.sample_at(now, revoke != "console"),
                Indicators::default()
            );
            assert!(lights.background.is_none());
            assert!(matches!(
                wake.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Disconnected)
            ));
            assert_eq!(lights.sample_at(now, true), Indicators::default());
        }
    }

    #[test]
    fn busy_indicator_reads_never_block_frames_or_publish_expired_state() {
        let (request, wake) = sync_channel(1);
        let last = Arc::new(Mutex::new(None));
        let mut lights = Background {
            last: last.clone(),
            request,
            sent: None,
        };
        let t = Instant::now();
        let caps = Indicators { known: 2, on: 2 };
        assert_eq!(lights.sample_at(t), Indicators::default());
        assert_eq!(lights.sample_at(t + PERIOD), Indicators::default());
        assert_eq!(wake.try_recv().unwrap(), t);
        *last.lock().unwrap() = Some((t, caps));
        assert_eq!(lights.sample_at(t + PERIOD * 2), caps);
        assert_eq!(lights.sample_at(t + AGE + PERIOD), Indicators::default());
        *last.lock().unwrap() = Some((t + AGE + PERIOD, caps));
        drop(wake);
        assert_eq!(
            lights.sample_at(t + AGE + PERIOD * 2),
            Indicators::default()
        );
    }
}
