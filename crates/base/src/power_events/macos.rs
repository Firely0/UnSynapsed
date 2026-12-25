//! Opt-in IOKit sleep notifications. No device access or profile changes.
//! Sleep is acknowledged immediately; delivery before suspend is best effort.
use super::{Capabilities, Event, Transition};
use crate::wake::Wake;
use std::ffi::c_void;
use std::io;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

type Ref = *mut c_void;
type Callback = unsafe extern "C" fn(Ref, u32, u32, Ref);
const CAN_SLEEP: u32 = 0xe0000280;
const WILL_SLEEP: u32 = 0xe0000290;
const POWERED_ON: u32 = 0xe0000300;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegisterForSystemPower(
        context: Ref,
        port: *mut Ref,
        callback: Callback,
        notifier: *mut u32,
    ) -> u32;
    fn IOAllowPowerChange(connection: u32, notification: libc::c_long) -> i32;
    fn IODeregisterForSystemPower(notifier: *mut u32) -> i32;
    fn IOServiceClose(connection: u32) -> i32;
    fn IONotificationPortGetRunLoopSource(port: Ref) -> Ref;
    fn IONotificationPortDestroy(port: Ref);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: Ref;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: u8) -> i32;
}

fn sleep_event(message: u32) -> Option<Event> {
    match message {
        WILL_SLEEP => Some(Event::Prepare(Transition::Sleep)),
        POWERED_ON => Some(Event::Resume),
        _ => None,
    }
}

struct Context {
    sender: Sender<Event>,
    wake: Wake,
    connection: u32,
}

unsafe extern "C" fn callback(context: Ref, _: u32, message: u32, argument: Ref) {
    // SAFETY: registration and callbacks are confined to the owning run loop;
    // the boxed context outlives registration and is never moved.
    let context = unsafe { &*context.cast::<Context>() };
    if let Some(event) = sleep_event(message)
        && context.sender.send(event).is_ok()
    {
        context.wake.now();
    }
    if matches!(message, CAN_SLEEP | WILL_SLEEP) {
        // Never veto or hold sleep while waiting for a device or consumer.
        unsafe { IOAllowPowerChange(context.connection, argument as libc::c_long) };
    }
}

pub struct Monitor {
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start() -> io::Result<Self> {
        Self::start_with_wake(Wake::default())
    }

    pub fn start_with_wake(wake: Wake) -> io::Result<Self> {
        let (sender, events) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("power-events".into())
            .spawn(move || run(sender, ready, worker_stop, wake))?;
        match started.recv() {
            Ok(Ok(())) => Ok(Self {
                events,
                stop,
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
        Capabilities {
            sleep: self.thread.as_ref().is_some_and(|t| !t.is_finished()),
            shutdown: false,
        }
    }

    pub fn try_recv(&self) -> Result<Event, mpsc::TryRecvError> {
        self.events.try_recv()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    sender: Sender<Event>,
    ready: mpsc::SyncSender<io::Result<()>>,
    stop: Arc<AtomicBool>,
    wake: Wake,
) {
    let mut context = Box::new(Context {
        sender,
        wake,
        connection: 0,
    });
    let mut port = null_mut();
    let mut notifier = 0;
    // SAFETY: the port, registration and run loop are owned by this thread.
    // No callback is dispatched until the source is added and the loop runs.
    unsafe {
        let connection = IORegisterForSystemPower(
            (&mut *context as *mut Context).cast(),
            &mut port,
            callback,
            &mut notifier,
        );
        context.connection = connection;
        if connection == 0 || port.is_null() || notifier == 0 {
            if notifier != 0 {
                IODeregisterForSystemPower(&mut notifier);
            }
            if connection != 0 {
                IOServiceClose(connection);
            }
            if !port.is_null() {
                IONotificationPortDestroy(port);
            }
            let _ = ready.send(Err(io::Error::other("IOKit power registration failed")));
            return;
        }
        let source = IONotificationPortGetRunLoopSource(port);
        let run_loop = CFRunLoopGetCurrent();
        let mode = kCFRunLoopDefaultMode;
        if source.is_null() || run_loop.is_null() || mode.is_null() {
            let _ = ready.send(Err(io::Error::other("IOKit power run loop unavailable")));
        } else {
            CFRunLoopAddSource(run_loop, source, mode);
            if ready.send(Ok(())).is_ok() {
                while !stop.load(Ordering::Acquire) {
                    // Bounded wait allows Drop to stop the owning thread.
                    // Finished or stopped loops must not advertise support.
                    let result = CFRunLoopRunInMode(mode, 0.25, 1);
                    if matches!(result, 1 | 2) {
                        break;
                    }
                }
            }
            CFRunLoopRemoveSource(run_loop, source, mode);
        }
        IODeregisterForSystemPower(&mut notifier);
        IOServiceClose(connection);
        IONotificationPortDestroy(port);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_notifications_ignore_queries_and_unrelated_messages() {
        assert_eq!(sleep_event(CAN_SLEEP), None);
        assert_eq!(
            sleep_event(WILL_SLEEP),
            Some(Event::Prepare(Transition::Sleep))
        );
        assert_eq!(sleep_event(POWERED_ON), Some(Event::Resume));
        assert_eq!(sleep_event(0xe0000320), None);
        assert_eq!(sleep_event(0), None);
    }
}
