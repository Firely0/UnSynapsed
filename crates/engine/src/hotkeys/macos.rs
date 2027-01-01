//! RegisterEventHotKey delivers only requested shortcuts on the app event loop.
use super::*;
use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, ptr::null_mut, rc::Rc};
type Handle = *mut c_void;
type Handler = unsafe extern "C" fn(Handle, Handle, Handle) -> i32;
#[repr(C)]
struct Id {
    signature: u32,
    id: u32,
}
#[repr(C)]
struct Spec {
    class: u32,
    kind: u32,
}
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> Handle;
    fn InstallEventHandler(
        target: Handle,
        callback: Handler,
        n: usize, // ItemCount
        list: *const Spec,
        context: Handle,
        out: *mut Handle,
    ) -> i32;
    fn RemoveEventHandler(handler: Handle) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        mods: u32,
        key: Id,
        target: Handle,
        options: u32,
        out: *mut Handle,
    ) -> i32;
    fn UnregisterEventHotKey(key: Handle) -> i32;
    fn GetEventKind(event: Handle) -> u32;
    fn GetEventTime(event: Handle) -> f64;
    fn GetCurrentEventTime() -> f64;
    fn GetEventParameter(
        event: Handle,
        name: u32,
        kind: u32,
        ty: *mut u32,
        len: usize, // ByteCount
        size: *mut usize,
        data: Handle,
    ) -> i32;
}
struct Listener {
    keys: Vec<carbon::Shortcut>,
    events: Rc<Events>,
}
const SIGNATURE: u32 = u32::from_be_bytes(*b"UnSy");
const PRESSED: u32 = 5;
const RELEASED: u32 = 6;
const NOT_HANDLED: i32 = -9874;
unsafe extern "C" fn callback(_: Handle, event: Handle, data: Handle) -> i32 {
    let mut id = Id {
        signature: 0,
        id: 0,
    };
    let mut size = 0;
    // SAFETY: Carbon passes the boxed Listener while the handler is installed.
    let ok = unsafe {
        GetEventParameter(
            event,
            u32::from_be_bytes(*b"----"),
            u32::from_be_bytes(*b"hkid"),
            null_mut(),
            size_of::<Id>(),
            &mut size,
            (&mut id as *mut Id).cast(),
        )
    };
    if ok != 0 || size != size_of::<Id>() || id.signature != SIGNATURE || data.is_null() {
        return NOT_HANDLED;
    }
    // SAFETY: this application event handler runs on the same thread as
    // registration and teardown. Only these two hotkey kinds are installed.
    let listener = unsafe { &*data.cast::<Listener>() };
    let Some(key) = listener.keys.iter().find(|key| key.id == id.id) else {
        return NOT_HANDLED;
    };
    let now = Instant::now();
    let (kind, at, current) = unsafe {
        (
            GetEventKind(event),
            GetEventTime(event),
            GetCurrentEventTime(),
        )
    };
    if let Some(at) = key.activate(kind == PRESSED, at, current, now) {
        // A focus query may reenter the app loop. Finish reading the
        // listener first and keep the original queue alive through dispatch.
        let events = Rc::clone(&listener.events);
        events.notify_at(key.key, at.into());
    }
    0
}
pub(crate) struct Owner {
    registrations: Vec<Handle>,
    handler: Handle,
    _listener: Box<Listener>,
}
impl Owner {
    pub(super) fn new(keys: Vec<Chord>, events: Events) -> Result<(Self, Errors)> {
        let mut errors = Errors::new();
        let keys = keys
            .into_iter()
            .map(carbon::Shortcut::new)
            .collect::<Option<Vec<_>>>()
            .context("Cannot register shortcuts.")?;
        let mut listener = Box::new(Listener {
            keys,
            events: Rc::new(events),
        });
        let mut handler = null_mut();
        let specs = [PRESSED, RELEASED].map(|kind| Spec {
            class: u32::from_be_bytes(*b"keyb"),
            kind,
        });
        // SAFETY: registration and removal run on the main application thread.
        unsafe {
            let app = GetApplicationEventTarget();
            ensure!(
                InstallEventHandler(
                    app,
                    callback,
                    specs.len(),
                    specs.as_ptr(),
                    (&mut *listener as *mut Listener).cast(),
                    &mut handler
                ) == 0,
                "Cannot register shortcuts."
            );
            let mut registrations = vec![];
            for shortcut in &listener.keys {
                let mut handle = null_mut();
                let k = shortcut.key;
                let key = Id {
                    signature: SIGNATURE,
                    id: shortcut.id,
                };
                let Some(code) = crate::keycodes::code(k.usage) else {
                    errors.insert(k, "This key has no macOS equivalent.".into());
                    continue;
                };
                if RegisterEventHotKey(code.into(), shortcut.modifiers(), key, app, 0, &mut handle)
                    == 0
                {
                    registrations.push(handle);
                } else {
                    errors.insert(k, "Unavailable or already registered by macOS.".into());
                }
            }
            Ok((
                Self {
                    registrations,
                    handler,
                    _listener: listener,
                },
                errors,
            ))
        }
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: the Listener outlives the handler and all its registrations.
        unsafe {
            for &key in &self.registrations {
                UnregisterEventHotKey(key);
            }
            RemoveEventHandler(self.handler);
        }
    }
}
