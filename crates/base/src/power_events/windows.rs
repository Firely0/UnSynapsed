//! Opt-in Windows sleep and shutdown notifications. No device access or profile changes.
use super::notifications::{self, Events, Source};
use super::{Capabilities, Event, Transition};
use crate::wake::Wake;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static EVENTS: std::cell::RefCell<Option<Source>> = const { std::cell::RefCell::new(None) };
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn desktop_event(message: u32, code: WPARAM) -> Option<Event> {
    (message == WM_WTSSESSION_CHANGE
        && matches!(
            u32::try_from(code).ok(),
            Some(WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT)
        ))
    .then_some(Event::DesktopLost)
}

fn sleep_event(message: u32, code: WPARAM) -> Option<Event> {
    if message != WM_POWERBROADCAST {
        return None;
    }
    match code {
        0x0004 => Some(Event::Prepare(Transition::Sleep)), // PBT_APMSUSPEND
        0x0012 => Some(Event::Resume),                     // PBT_APMRESUMEAUTOMATIC
        _ => None,
    }
}

// Query is only a request for consent. Do not darken devices on a query:
// another application can still cancel the shutdown. Logoff is not shutdown.
fn shutdown_event(message: u32, code: WPARAM, flags: LPARAM) -> Option<Event> {
    // Only zero flags establish a system shutdown or restart. In
    // particular Restart Manager may be closing only this process.
    if message != WM_ENDSESSION || flags != 0 {
        return None;
    }
    Some(if code != 0 {
        Event::Prepare(Transition::Shutdown)
    } else {
        Event::Cancel(Transition::Shutdown)
    })
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_QUERYENDSESSION {
        return 1; // Never veto or block a session-end query.
    }
    if message == WM_DESTROY {
        // DefWindowProc may destroy this window in response to WM_CLOSE.
        // End the queue as well, even when the monitor did not request it.
        if REGISTERED.replace(false) {
            // SAFETY: this is the same window and message thread that
            // registered. The handle still exists during WM_DESTROY.
            unsafe { WTSUnRegisterSessionNotification(hwnd) };
        }
        drop(EVENTS.with_borrow_mut(Option::take));
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    if let Some(event) = sleep_event(message, wparam)
        .or_else(|| shutdown_event(message, wparam, lparam))
        .or_else(|| desktop_event(message, wparam))
    {
        EVENTS.with_borrow(|events| {
            if let Some(source) = events {
                source.send(event);
            }
        });
        return 1;
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Owns a hidden top-level window on a dedicated message thread.
/// A message-only window would not receive broadcast power notifications.
/// Dropping the monitor stops the thread and destroys its window.
pub struct Monitor {
    events: Events,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start() -> io::Result<Self> {
        Self::start_with_wake(Wake::default())
    }

    pub fn start_with_wake(wake: Wake) -> io::Result<Self> {
        let (source, events) = notifications::channel(wake);
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("power-events".into())
            .spawn(move || run(source, ready))?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                events,
                thread_id,
                thread: Some(thread),
            }),
            result => {
                let _ = thread.join();
                Err(match result {
                    Ok(Err(error)) => error,
                    _ => io::Error::other("Power notification thread stopped during startup"),
                })
            }
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        let live = self.events.live();
        Capabilities {
            sleep: live,
            shutdown: live,
        }
    }

    pub fn try_recv(&self) -> Result<Event, mpsc::TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            if self.events.live() && !thread.is_finished() {
                // The startup handshake guarantees that the message queue exists.
                let posted = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
                if posted == 0 && !thread.is_finished() {
                    // Do not block forever if Windows rejects the quit message.
                    return;
                }
            }
            let _ = thread.join();
        }
    }
}

fn run(source: Source, ready: mpsc::SyncSender<io::Result<u32>>) {
    unsafe {
        let id = GetCurrentThreadId();
        let name: Vec<u16> = format!("UnSynapsedPowerEvents-{id}\0")
            .encode_utf16()
            .collect();
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            let _ = ready.send(Err(io::Error::last_os_error()));
            return;
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            let _ = ready.send(Err(io::Error::last_os_error()));
            return;
        }
        EVENTS.set(Some(source));
        let hwnd = CreateWindowExW(
            0,
            name.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            let error = io::Error::last_os_error();
            UnregisterClassW(name.as_ptr(), instance);
            let _ = ready.send(Err(error));
            return;
        }
        // Watch only this login. The foreground check remains mandatory
        // even if the listener starts before WTS is ready.
        REGISTERED.set(WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0);
        if ready.send(Ok(id)).is_ok() {
            let mut message = MSG::default();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if EVENTS.with_borrow(Option::is_some) {
            DestroyWindow(hwnd);
        }
        UnregisterClassW(name.as_ptr(), instance);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locking_a_session_is_distinct_from_power_loss_or_unlock() {
        for code in [
            WTS_SESSION_LOCK,
            WTS_CONSOLE_DISCONNECT,
            WTS_REMOTE_DISCONNECT,
        ] {
            assert_eq!(
                desktop_event(WM_WTSSESSION_CHANGE, code as WPARAM),
                Some(Event::DesktopLost)
            );
            assert_eq!(desktop_event(WM_POWERBROADCAST, code as WPARAM), None);
        }
        for code in [
            WTS_SESSION_UNLOCK,
            WTS_CONSOLE_CONNECT,
            WTS_REMOTE_CONNECT,
            WTS_SESSION_LOGON,
        ] {
            assert_eq!(desktop_event(WM_WTSSESSION_CHANGE, code as WPARAM), None);
        }
    }

    #[test]
    fn shutdown_notifications_distinguish_commit_cancel_and_logoff() {
        assert_eq!(shutdown_event(WM_QUERYENDSESSION, 0, 0), None);
        assert_eq!(
            shutdown_event(WM_ENDSESSION, 1, 0),
            Some(Event::Prepare(Transition::Shutdown))
        );
        assert_eq!(
            shutdown_event(WM_ENDSESSION, 0, 0),
            Some(Event::Cancel(Transition::Shutdown))
        );
        let logoff = 0x8000_0000u32 as i32 as LPARAM;
        assert_eq!(shutdown_event(WM_ENDSESSION, 1, logoff), None);
        assert_eq!(shutdown_event(WM_ENDSESSION, 0, logoff | 1), None);
        for flags in [1, 0x4000_0000, 0x4000_0001, logoff | 1] {
            for committed in [0, 1] {
                assert_eq!(shutdown_event(WM_ENDSESSION, committed, flags), None);
            }
        }
        assert_eq!(shutdown_event(WM_POWERBROADCAST, 1, 0), None);
    }

    #[test]
    fn sleep_notifications_ignore_unrelated_and_duplicate_resume_messages() {
        assert_eq!(
            sleep_event(WM_POWERBROADCAST, 4),
            Some(Event::Prepare(Transition::Sleep))
        );
        assert_eq!(sleep_event(WM_POWERBROADCAST, 0x12), Some(Event::Resume));
        assert_eq!(sleep_event(WM_POWERBROADCAST, 7), None); // PBT_APMRESUMESUSPEND
        assert_eq!(sleep_event(WM_POWERBROADCAST, 0x0a), None);
        assert_eq!(sleep_event(WM_ENDSESSION, 4), None);
    }
}
