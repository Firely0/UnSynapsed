//! Desktop operations use only foreground identity and fullscreen state.
//! Window titles and the contents of other applications are never read.
pub mod gaming;
#[cfg(any(windows, test))]
mod polling_session;

use std::path::PathBuf;

/// A single foreground sample. The executable is optional for ordinary
/// observations and required for a process-lifetime polling session.
pub struct FullscreenObservation {
    pub full: bool,
    pub name: String,
    pub executable: Option<PathBuf>,
    #[cfg(windows)]
    process: Option<polling_session::Process>,
}

#[cfg(any(windows, target_os = "linux"))]
impl FullscreenObservation {
    fn raw(self) -> (bool, String) {
        (self.full, self.name)
    }
}

pub fn polling_observation(with_path: bool) -> Option<FullscreenObservation> {
    #[cfg(windows)]
    {
        windows_observation(true, with_path, false)
    }
    #[cfg(target_os = "linux")]
    {
        linux_observation(with_path)
    }
    #[cfg(target_os = "macos")]
    {
        macos::foreground_observation(with_path)
    }
}

#[cfg(target_os = "windows")]
pub fn active() -> Option<(bool, String)> {
    windows_active(false)
}

/// Smart Polling and automatic audio share the same fullscreen sessions.
pub fn polling_active() -> Option<(bool, String)> {
    polling_active_for("")
}

/// The dedicated mouse may have an additional exact app-name filter.
pub fn polling_active_for(apps: &str) -> Option<(bool, String)> {
    #[cfg(windows)]
    {
        polling_session::active(apps)
    }
    #[cfg(not(windows))]
    {
        let observation = polling_observation(gaming::has_folders())?;
        let full = gaming::decision(Some(&observation))?;
        let matches = apps.trim().is_empty()
            || apps.split(',').any(|app| {
                !observation.name.is_empty() && app.trim().eq_ignore_ascii_case(&observation.name)
            });
        Some((full && matches, observation.name))
    }
}

#[cfg(windows)]
fn windows_active(polling: bool) -> Option<(bool, String)> {
    windows_observation(polling, false, false).map(FullscreenObservation::raw)
}

#[cfg(windows)]
fn windows_observation(
    polling: bool,
    with_path: bool,
    track: bool,
) -> Option<FullscreenObservation> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::*, Graphics::Gdi::*, System::Threading::*, UI::WindowsAndMessaging::*,
    };
    // SAFETY: handles come from Win32, out parameters live to the end of each call.
    unsafe {
        let w = GetForegroundWindow();
        let mut r = RECT::default();
        if w.is_null() || w == GetShellWindow() || w == GetDesktopWindow() {
            return Some(FullscreenObservation {
                full: false,
                name: String::new(),
                executable: None,
                process: None,
            });
        }
        if GetWindowRect(w, &mut r) == 0 {
            return None;
        }
        let mut m = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut m) == 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(w, &mut pid);
        if pid == std::process::id() {
            return Some(FullscreenObservation {
                full: false,
                name: String::new(),
                executable: None,
                process: None,
            });
        }
        let access =
            PROCESS_QUERY_LIMITED_INFORMATION | if track { PROCESS_SYNCHRONIZE } else { 0 };
        let mut raw = OpenProcess(access, 0, pid);
        let tracked = track && !raw.is_null();
        if track && raw.is_null() {
            // Keep the ordinary observation available even if a protected
            // process cannot be held for a fullscreen session.
            raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        }
        let handle = (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw));
        let mut data = [0u16; 1024];
        let mut n = data.len() as u32;
        let mut name = String::new();
        let mut executable = None;
        if let Some(handle) = &handle
            && QueryFullProcessImageNameW(handle.as_raw_handle(), 0, data.as_mut_ptr(), &mut n) != 0
        {
            let path = String::from_utf16_lossy(&data[..n as usize]);
            name = path.rsplit('\\').next().unwrap_or("").to_owned();
            if with_path {
                executable = String::from_utf16(&data[..n as usize])
                    .ok()
                    .map(PathBuf::from);
            }
        }
        let a = m.rcMonitor;
        let full = if polling {
            use windows_sys::Win32::Graphics::Dwm::{
                DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
            };
            let style = GetWindowLongW(w, GWL_STYLE) as u32;
            let framed = style & WS_CAPTION == WS_CAPTION || style & WS_THICKFRAME != 0;
            let maximized = IsZoomed(w) != 0;
            let mut visible = RECT::default();
            let hr = DwmGetWindowAttribute(
                w,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut visible as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            );
            // DWM bounds exclude invisible resize borders. If unavailable,
            // retain the original geometry but still reject framed maximized windows.
            if hr >= 0 && visible.right > visible.left && visible.bottom > visible.top {
                r = visible;
            }
            polling_fullscreen(
                [r.left, r.top, r.right, r.bottom],
                [a.left, a.top, a.right, a.bottom],
                maximized,
                framed,
            )
        } else {
            r.left <= a.left && r.top <= a.top && r.right >= a.right && r.bottom >= a.bottom
        };
        let full = full && !name.eq_ignore_ascii_case("explorer.exe");
        if track {
            let mut current_pid = 0;
            if GetForegroundWindow() != w
                || GetWindowThreadProcessId(w, &mut current_pid) == 0
                || current_pid != pid
            {
                return None;
            }
        }
        let process = if full && tracked && !name.is_empty() && executable.is_some() {
            handle.map(|handle| polling_session::Process { pid, handle })
        } else {
            None
        };
        Some(FullscreenObservation {
            full,
            name,
            executable,
            process,
        })
    }
}

#[cfg(any(windows, test))]
fn polling_fullscreen(window: [i32; 4], monitor: [i32; 4], maximized: bool, framed: bool) -> bool {
    // A conventional maximized window is not fullscreen, even when the
    // taskbar is hidden. Borderless maximized games remain eligible.
    !(maximized && framed)
        && window[0] <= monitor[0]
        && window[1] <= monitor[1]
        && window[2] >= monitor[2]
        && window[3] >= monitor[3]
}

#[test]
fn polling_fullscreen_distinguishes_maximized_and_borderless() {
    let monitor = [0, 0, 1920, 1080];
    assert!(!polling_fullscreen(
        [-8, -8, 1928, 1088],
        monitor,
        true,
        true
    ));
    assert!(!polling_fullscreen(monitor, monitor, true, true));
    assert!(!polling_fullscreen(
        [0, 0, 1920, 1040],
        monitor,
        false,
        false
    ));
    assert!(polling_fullscreen(monitor, monitor, false, false));
    assert!(polling_fullscreen(monitor, monitor, true, false));
    assert!(polling_fullscreen(
        [-1920, 0, 0, 1080],
        [-1920, 0, 0, 1080],
        false,
        false
    ));
}

/// A locked PC can keep playing media. Never follow the audio or display
/// of another local user when Windows detaches or reassigns the console.
#[cfg(windows)]
pub fn on_console() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ProcessIdToSessionId(process_id: u32, session_id: *mut u32) -> i32;
        fn WTSGetActiveConsoleSessionId() -> u32;
    }
    static SESSION: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let session = SESSION.get().copied().or_else(|| {
        let mut id = 0;
        // SAFETY: Current PID and a valid DWORD output. The process never
        // changes sessions. Retry a failed lookup outside the audio callback.
        let known = unsafe { ProcessIdToSessionId(std::process::id(), &mut id) != 0 };
        known.then(|| *SESSION.get_or_init(|| id))
    });
    // SAFETY: No arguments. Windows returns u32::MAX during a switch.
    same_console(session, unsafe { WTSGetActiveConsoleSessionId() })
}

#[cfg(windows)]
fn same_console(session: Option<u32>, console: u32) -> bool {
    !matches!(console, 0 | u32::MAX) && session == Some(console)
}

#[cfg(windows)]
#[test]
fn only_the_attached_user_owns_the_console() {
    for session in [None, Some(0), Some(7), Some(8), Some(u32::MAX)] {
        for console in [0, 7, u32::MAX] {
            assert_eq!(
                same_console(session, console),
                console == 7 && session == Some(7)
            );
        }
    }
}

/// Whether the calling thread's desktop currently receives user input.
#[cfg(windows)]
pub fn interactive() -> bool {
    use windows_sys::Win32::System::{
        StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_IO},
        Threading::GetCurrentThreadId,
    };
    let mut active = 0i32;
    // SAFETY: the calling thread owns this desktop association. UOI_IO
    // writes a BOOL indicating whether it currently receives user input.
    let ok = unsafe {
        let desk = GetThreadDesktop(GetCurrentThreadId());
        !desk.is_null()
            && GetUserObjectInformationW(
                desk,
                UOI_IO,
                std::ptr::from_mut(&mut active).cast(),
                size_of::<i32>() as u32,
                std::ptr::null_mut(),
            ) != 0
    };
    ok && active != 0
}
#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "linux")]
pub fn active() -> Option<(bool, String)> {
    linux_observation(false).map(FullscreenObservation::raw)
}

#[cfg(target_os = "linux")]
fn linux_observation(with_path: bool) -> Option<FullscreenObservation> {
    if LINUX_SESSION.wayland {
        let observed = wayland::current(wayland::Use::Fullscreen)?;
        return Some(FullscreenObservation {
            full: observed.fullscreen?,
            name: observed.name().unwrap_or_default(),
            executable: if with_path {
                observed.program.as_deref().cloned()
            } else {
                None
            },
        });
    }
    x11::observation(with_path)
}

// Snapshot the session before winit consumes WAYLAND_SOCKET. Keep only
// its presence, never the descriptor or a second connection to it.
#[cfg(target_os = "linux")]
pub static LINUX_SESSION: std::sync::LazyLock<LinuxSession> = std::sync::LazyLock::new(|| {
    LinuxSession::detect(
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var_os("WAYLAND_SOCKET").is_some(),
    )
});

#[cfg(any(target_os = "linux", test))]
pub struct LinuxSession {
    pub wayland: bool,
    pub inherited_socket: bool,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxSession {
    fn detect(session: Option<&str>, display: bool, inherited_socket: bool) -> Self {
        Self {
            wayland: display
                || inherited_socket
                || session.is_some_and(|s| s.eq_ignore_ascii_case("wayland")),
            inherited_socket,
        }
    }

    fn local_x11(&self, name: &str) -> bool {
        let Some(tail) = name.strip_prefix(':') else {
            return false;
        };
        let (display, screen) = tail.split_once('.').unwrap_or((tail, "0"));
        !self.wayland
            && [display, screen]
                .iter()
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    }
}

#[test]
fn only_native_local_x11_exposes_foreground_identity() {
    let native = LinuxSession::detect(None, false, false);
    assert!(native.local_x11(":0"));
    assert!(LinuxSession::detect(Some("x11"), false, false).local_x11(":101.2"));
    for (session, display, socket) in [
        (Some("wayland"), false, false),
        (Some("Wayland"), false, false),
        (Some("x11"), true, false),
        (None, false, true),
    ] {
        let desktop = LinuxSession::detect(session, display, socket);
        assert_eq!(desktop.inherited_socket, socket);
        assert!(desktop.wayland);
        assert!(!desktop.local_x11(":0"));
    }
    for invalid in ["", ":", "localhost:0", "::0", "tcp/:0", ":1.", ":1.2.3"] {
        assert!(!native.local_x11(invalid));
    }
}

#[cfg(target_os = "linux")]
pub mod x11 {
    mod focus;
    use std::cell::{Cell, RefCell};
    use x11rb::{
        connection::Connection,
        errors::{ConnectionError, ReplyError},
        protocol::xproto::*,
        rust_connection::RustConnection,
    };

    #[derive(Clone, Copy)]
    struct Atoms {
        active: Atom,
        state: Atom,
        full: Atom,
    }
    pub struct Desktop {
        display: String,
        pub conn: RustConnection,
        pub root: Window,
        atoms: Cell<Option<Atoms>>,
        focus: focus::Names,
    }

    thread_local! {
        // Foreground and lighting probes run on the same worker. No server
        // connection is made before one of those features actually needs it.
        static DESKTOP: RefCell<Option<Desktop>> = const { RefCell::new(None) };
    }

    pub fn local_display(name: &str) -> bool {
        super::LINUX_SESSION.local_x11(name)
    }

    pub fn query<T>(read: impl FnOnce(&Desktop) -> Result<Option<T>, ReplyError>) -> Option<T> {
        let display = std::env::var("DISPLAY").ok()?;
        if !local_display(&display) {
            return None;
        }
        DESKTOP.with_borrow_mut(|slot| {
            if slot
                .as_ref()
                .is_none_or(|desktop| desktop.display != display)
            {
                let (conn, index) = x11rb::connect(Some(&format!("unix/{display}"))).ok()?;
                let root = conn.setup().roots.get(index)?.root;
                *slot = Some(Desktop {
                    display,
                    conn,
                    root,
                    atoms: Cell::new(None),
                    focus: focus::Names::default(),
                });
            }
            match read(slot.as_ref()?) {
                Ok(value) => value,
                // Missing extensions or a window disappearing mid-query
                // do not invalidate the connection. Retry on the next tick.
                Err(
                    ReplyError::X11Error(_)
                    | ReplyError::ConnectionError(ConnectionError::UnsupportedExtension),
                ) => None,
                Err(_) => {
                    *slot = None;
                    None
                }
            }
        })
    }

    fn atoms(d: &Desktop) -> Result<Option<Atoms>, ReplyError> {
        if let Some(atoms) = d.atoms.get() {
            return Ok(Some(atoms));
        }
        let atom = |name: &[u8]| -> Result<Atom, ReplyError> {
            Ok(d.conn.intern_atom(true, name)?.reply()?.atom)
        };
        let atoms = Atoms {
            active: atom(b"_NET_ACTIVE_WINDOW")?,
            state: atom(b"_NET_WM_STATE")?,
            full: atom(b"_NET_WM_STATE_FULLSCREEN")?,
        };
        if [atoms.active, atoms.state, atoms.full].contains(&0) {
            return Ok(None);
        }
        d.atoms.set(Some(atoms));
        Ok(Some(atoms))
    }

    pub fn active() -> Option<(bool, String)> {
        observation(false).map(super::FullscreenObservation::raw)
    }

    pub(super) fn identity() -> Option<u64> {
        query(focus::identity)
    }

    pub(super) fn observation(with_path: bool) -> Option<super::FullscreenObservation> {
        query(|d| {
            let Some(atoms) = atoms(d)? else {
                return Ok(None);
            };
            let window = d
                .conn
                .get_property(false, d.root, atoms.active, AtomEnum::WINDOW, 0, 1)?
                .reply()?;
            let Some(id) = window
                .value32()
                .and_then(|mut it| it.next())
                .filter(|id| *id != 0)
            else {
                return Ok(None);
            };
            let state = d
                .conn
                .get_property(false, id, atoms.state, AtomEnum::ATOM, 0, 128)?
                .reply()?;
            let class = d
                .conn
                .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)?
                .reply()?;
            let name = class.value.split(|&b| b == 0).nth(1).unwrap_or_default();
            let full = state
                .value32()
                .is_some_and(|mut it| it.any(|a| a == atoms.full));
            let executable = if full && with_path {
                window_pid(d, id)
                    .ok()
                    .flatten()
                    .and_then(crate::programs::process_path)
            } else {
                None
            };
            Ok(Some(super::FullscreenObservation {
                full,
                name: String::from_utf8_lossy(name).into_owned(),
                executable,
            }))
        })
    }

    fn window_pid(d: &Desktop, window: Window) -> Result<Option<u32>, ReplyError> {
        let atom = d.conn.intern_atom(true, b"_NET_WM_PID")?.reply()?.atom;
        if atom == 0 {
            return Ok(None);
        }
        let value = d
            .conn
            .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)?
            .reply()?;
        Ok(value
            .value32()
            .and_then(|mut a| a.next())
            .filter(|id| *id != 0 && *id != std::process::id()))
    }

    // Class hints are user-facing aliases. Match a recording or shortcut
    // to the same executable name that Linked Games discovered in /proc.
    pub(super) fn executable(window: Window) -> Option<std::path::PathBuf> {
        let pid = query(|d| window_pid(d, window))?;
        crate::programs::process_path(pid)
    }
}

#[cfg(any(target_os = "macos", test))]
mod mac_focus;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub fn active() -> Option<(bool, String)> {
    macos::foreground()
}

/// A change of focus invalidates a running local gesture, even when the new
/// application has a similarly named executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub app: String,
    pub window: u64,
}
impl Target {
    pub fn focused(&self) -> bool {
        identity() == Some(self.window)
    }
    pub fn executable(&self) -> Option<std::path::PathBuf> {
        #[cfg(windows)]
        let file = {
            let mut pid = 0;
            // SAFETY: the OS validates the window handle and writes only pid.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                    self.window as usize as _,
                    &mut pid,
                );
            }
            crate::programs::process_path(pid)
        };
        #[cfg(target_os = "linux")]
        let file = if LINUX_SESSION.wayland {
            let window = wayland::input()?;
            (window.id == Some(self.window))
                .then(|| window.program.as_deref().cloned())
                .flatten()
        } else {
            x11::executable(self.window as u32)
        };
        #[cfg(target_os = "macos")]
        let file = crate::programs::process_path((self.window >> 32) as i32);
        file.filter(|_| self.focused())
    }
    pub fn matches_program(&self, expected: &std::path::Path) -> bool {
        self.executable()
            .is_some_and(|p| crate::programs::same_path(expected, &p))
    }
}
pub fn target() -> Option<Target> {
    #[cfg(target_os = "linux")]
    if LINUX_SESSION.wayland {
        let current = wayland::input()?;
        return Some(Target {
            app: current.name()?,
            window: current.id?,
        });
    }
    let window = identity()?;
    #[cfg(windows)]
    let (_, app) = active()?;
    #[cfg(target_os = "linux")]
    let app = x11::executable(window as u32)?
        .file_name()?
        .to_str()?
        .to_owned();
    #[cfg(target_os = "macos")]
    let app = crate::programs::process_path((window >> 32) as i32)?
        .file_name()?
        .to_str()?
        .to_owned();
    (!app.is_empty() && Some(window) == identity()).then_some(Target { app, window })
}

/// Transient identity at the time an approved desktop shortcut arrives.
/// Resolve the application only on dispatch. A portal approval alone
/// never supplies a foreground window.
pub fn shortcut_window() -> Option<u64> {
    identity()
}

#[cfg(windows)]
fn identity() -> Option<u64> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // SAFETY: window identity is compared only, never dereferenced.
    let window = unsafe { GetForegroundWindow() };
    (!window.is_null()).then_some(window as usize as u64)
}
#[cfg(target_os = "linux")]
fn identity() -> Option<u64> {
    if LINUX_SESSION.wayland {
        return wayland::input()?.id;
    }
    x11::identity()
}
#[cfg(target_os = "macos")]
fn identity() -> Option<u64> {
    macos::active_window()
}
