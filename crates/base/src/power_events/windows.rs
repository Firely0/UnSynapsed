//! Opt-in Windows sleep and shutdown notifications. No device access or profile changes.
use super::notifications::{self, Events, Source};
use super::{Capabilities, Event, Transition};
use crate::wake::Wake;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static EVENTS: std::cell::RefCell<Option<(Source,Workers)>> = const { std::cell::RefCell::new(None) };
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Windows may terminate the process as soon as WM_ENDSESSION returns.
// Notify existing workers in parallel and allow a single short interval
// for cleanup. Never wait on WM_QUERYENDSESSION or run device I/O here.
// https://learn.microsoft.com/windows/win32/shutdown/wm-endsession
const GRACE: Duration = Duration::from_millis(1500);

/// Each worker releases its claim by dropping this value. The deadline
/// also bounds device writes if the worker was busy during the broadcast.
pub struct Shutdown {
    pub deadline: Instant,
    _claim: mpsc::Sender<()>,
}

#[derive(Default)]
pub struct Participant(Mutex<Option<Shutdown>>);

impl Participant {
    pub fn take(&self) -> Option<Shutdown> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[derive(Clone, Default)]
struct Workers(Arc<Mutex<Vec<Weak<Participant>>>>);
impl Workers {
    fn register(&self) -> Arc<Participant> {
        let worker = Arc::new(Participant::default());
        let mut workers = self.0.lock().unwrap_or_else(|e| e.into_inner());
        workers.retain(|w| w.strong_count() != 0);
        workers.push(Arc::downgrade(&worker));
        worker
    }

    fn notify(&self, event: Event, send: impl FnOnce(Event), deadline: Instant) {
        if event != Event::Prepare(Transition::Shutdown) {
            send(event);
            return;
        }
        let (claim, finished) = mpsc::channel();
        {
            let mut workers = self.0.lock().unwrap_or_else(|e| e.into_inner());
            for worker in workers.drain(..).filter_map(|w| w.upgrade()) {
                *worker.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Shutdown {
                    deadline,
                    _claim: claim.clone(),
                });
            }
        }
        drop(claim);
        // Publish the claims before the wake, without holding a subscriber
        // lock. Disconnect means every claim was handled or abandoned.
        send(event);
        let _ = finished.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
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
            if let Some((source, workers)) = events {
                workers.notify(event, |e| source.send(e), Instant::now() + GRACE);
            }
        });
        return if message == WM_ENDSESSION { 0 } else { 1 };
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Owns a hidden top-level window on a dedicated message thread.
/// A message-only window would not receive broadcast power notifications.
/// Dropping the monitor stops the thread and destroys its window.
pub struct Monitor {
    events: Events,
    workers: Workers,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start() -> io::Result<Self> {
        Self::start_with_wake(Wake::default())
    }

    pub fn start_with_wake(wake: Wake) -> io::Result<Self> {
        let (source, events) = notifications::channel(wake);
        let workers = Workers::default();
        let notify = workers.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("power-events".into())
            .spawn(move || run(source, notify, ready))?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                events,
                workers,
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

    pub fn shutdown_worker(&self) -> Arc<Participant> {
        self.workers.register()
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

fn run(source: Source, workers: Workers, ready: mpsc::SyncSender<io::Result<u32>>) {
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
        EVENTS.set(Some((source, workers)));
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
    fn only_committed_shutdown_offers_one_shared_window_before_the_worker_wake() {
        let workers = Workers::default();
        let a = workers.register();
        let b = workers.register();
        drop(workers.register());
        let deadline = Instant::now() + GRACE;
        for event in [
            Event::Cancel(Transition::Shutdown),
            Event::Prepare(Transition::Sleep),
            Event::Resume,
            Event::DesktopLost,
        ] {
            workers.notify(
                event,
                |seen| {
                    assert_eq!(event, seen);
                    assert!(a.take().is_none() && b.take().is_none());
                },
                deadline,
            );
        }
        let event = Event::Prepare(Transition::Shutdown);
        workers.notify(
            event,
            |seen| {
                assert_eq!(event, seen);
                let first = a.take().unwrap();
                let second = b.take().unwrap();
                assert_eq!(first.deadline, deadline);
                assert_eq!(second.deadline, deadline);
                assert!(a.take().is_none() && b.take().is_none());
            },
            deadline,
        );
        workers.notify(
            event,
            |_| {
                assert!(a.take().is_none() && b.take().is_none());
            },
            deadline,
        );
    }

    #[test]
    fn a_busy_worker_does_not_receive_a_new_window_after_the_deadline() {
        let workers = Workers::default();
        let busy = workers.register();
        let deadline = Instant::now();
        workers.notify(Event::Prepare(Transition::Shutdown), |_| (), deadline);
        assert_eq!(busy.take().unwrap().deadline, deadline);
        assert!(busy.take().is_none());
    }

    #[test]
    fn shutdown_waits_for_every_current_worker_and_ignores_closed_ones() {
        let workers = Workers::default();
        let a = workers.register();
        let b = workers.register();
        drop(workers.register());
        let (tx, rx) = mpsc::channel();
        let message = thread::spawn(move || {
            workers.notify(
                Event::Prepare(Transition::Shutdown),
                |_| tx.send(false).unwrap(),
                Instant::now() + Duration::from_secs(10),
            );
            tx.send(true).unwrap();
        });
        assert!(!rx.recv().unwrap());
        let first = a.take().unwrap();
        let second = b.take().unwrap();
        drop(first);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
        drop(second);
        assert!(rx.recv().unwrap());
        message.join().unwrap();
    }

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
