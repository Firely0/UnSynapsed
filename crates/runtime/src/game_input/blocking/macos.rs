//! A separate, explicit keyboard-wide shortcut session. Linked game
//! remaps continue using their own per-process tap.
use super::{Held, Keys};
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{NonNull, null_mut},
    time::{Duration, Instant},
};
type Callback = unsafe extern "C-unwind" fn(
    CGEventTapProxy,
    CGEventType,
    *mut CGEvent,
    *mut c_void,
) -> *mut CGEvent;
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C-unwind" {
    // Permit the null event on tap-disabled notifications.
    #[link_name = "CGEventTapCreate"]
    fn tap(
        location: CGEventTapLocation,
        position: CGEventTapPlacement,
        options: CGEventTapOptions,
        mask: u64,
        cb: Callback,
        data: *mut c_void,
    ) -> Option<NonNull<CFMachPort>>;
}
struct State {
    keys: Keys,
    held: Held,
    seen: Instant,
}
unsafe extern "C-unwind" fn filter(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: *mut CGEvent,
    data: *mut c_void,
) -> *mut CGEvent {
    if event.is_null()
        || !matches!(
            kind,
            CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged
        )
    {
        return event;
    }
    // SAFETY: the guard owns the stable allocation for the whole callback
    // lifetime. Both borrows are main-thread only and end on return.
    let state = unsafe { &*data.cast::<RefCell<State>>() };
    let Ok(mut state) = state.try_borrow_mut() else {
        return event;
    };
    if state.seen.elapsed() > Duration::from_secs(4) {
        return event;
    }
    let current = unsafe { &*event };
    if CGEvent::integer_value_field(Some(current), CGEventField::EventSourceUnixProcessID)
        == i64::from(std::process::id())
    {
        return event;
    }
    let vk = CGEvent::integer_value_field(Some(current), CGEventField::KeyboardEventKeycode);
    let keys = state.keys;
    let flags = CGEvent::flags(Some(current));
    if keys.meta {
        let command = flags.contains(CGEventFlags::MaskCommand);
        if matches!(vk, 0x36 | 0x37) {
            let down = match kind {
                CGEventType::KeyDown => Some(true),
                CGEventType::KeyUp => Some(false),
                _ => None,
            };
            let bit = if vk == 0x37 { 1 } else { 2 };
            if state.held.command(bit, down, command) {
                return null_mut();
            }
        }
        if command && !state.held.forwarded_command() {
            CGEvent::set_flags(Some(current), flags & !CGEventFlags::MaskCommand);
        }
    }
    let (bit, on) = match vk {
        0x30 => (8, keys.tab),
        0x76 => (16, keys.close),
        0x31 => (32, keys.space),
        _ => return event,
    };
    if on
        && state.held.stop(
            bit,
            kind == CGEventType::KeyDown,
            flags.contains(CGEventFlags::MaskAlternate),
        )
    {
        null_mut()
    } else {
        event
    }
}
pub(super) struct Guard {
    run: CFRetained<CFRunLoop>,
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
    state: Box<RefCell<State>>,
}
impl Guard {
    pub(super) fn start(keys: Keys) -> Result<Self> {
        let run = CFRunLoop::main().context("No main event loop")?;
        ensure!(
            CFRunLoop::current()
                .as_deref()
                .is_some_and(|r| std::ptr::eq(r, &*run)),
            "Enable shortcuts from the main window."
        );
        let state = Box::new(RefCell::new(State {
            keys,
            held: Held::default(),
            seen: Instant::now(),
        }));
        let mask = (1u64 << CGEventType::KeyUp.0)
            | (1u64 << CGEventType::KeyDown.0)
            | (1u64 << CGEventType::FlagsChanged.0);
        // SAFETY: state is heap-owned through source removal on this thread.
        // The Create rule transfers a retained reference to the guard.
        let port = unsafe {
            let p = tap(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                filter,
                std::ptr::from_ref(&*state).cast_mut().cast(),
            )
            .context("Allow UnSynapsed in Accessibility to block these shortcuts.")?;
            CFRetained::from_raw(p)
        };
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)
            .context("Could not connect to the keyboard event service.")?;
        state.borrow_mut().held = Held::mac_pressed(keys, |code| {
            CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, code)
        });
        // SAFETY: CoreFoundation provides this constant for the process.
        run.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&port, true);
        Ok(Self {
            run,
            port,
            source,
            state,
        })
    }
    pub(super) fn check(&mut self) -> Result<()> {
        ensure!(
            self.port.is_valid()
                && CGEvent::tap_is_enabled(&self.port)
                && self.state.borrow().seen.elapsed() < Duration::from_secs(4),
            "macOS stopped shortcut blocking."
        );
        self.state.get_mut().seen = Instant::now();
        Ok(())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        // SAFETY: unregister using the same constant before freeing state.
        self.run
            .remove_source(Some(&self.source), unsafe { kCFRunLoopCommonModes });
        self.port.invalidate();
    }
}
