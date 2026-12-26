//! Session-wide vertical wheel interception, only during an explicit held gesture.
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{NonNull, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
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
    #[link_name = "CGEventTapCreate"]
    fn tap(
        location: CGEventTapLocation,
        placement: CGEventTapPlacement,
        options: CGEventTapOptions,
        mask: u64,
        callback: Callback,
        data: *mut c_void,
    ) -> Option<NonNull<CFMachPort>>;
}
struct Input {
    key: u8,
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    wake: crate::wake::Wake,
    seen: Instant,
}
fn detents(source: i64, continuous: i64, axes: [i64; 3]) -> Option<i32> {
    // Reject synthetic events and continuous (trackpad / smooth scroll) input.
    let [vertical, horizontal, third] = axes;
    (source == 0 && continuous == 0 && horizontal == 0 && third == 0 && vertical != 0)
        .then(|| vertical.clamp(-16, 16) as i32)
}
unsafe extern "C-unwind" fn wheel_event(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: *mut CGEvent,
    data: *mut c_void,
) -> *mut CGEvent {
    if data.is_null() {
        return event;
    }
    // SAFETY: main-thread tap owns this allocation until source removal.
    let state = unsafe { &*data.cast::<RefCell<Input>>() };
    let Ok(input) = state.try_borrow() else {
        return event;
    };
    if kind != CGEventType::ScrollWheel || event.is_null() {
        input.alive.store(false, Ordering::Release);
        return event;
    }
    if !input.alive.load(Ordering::Acquire)
        || input.seen.elapsed() > Duration::from_secs(1)
        || !crate::controls::pressed(input.key).unwrap_or(false)
    {
        input.alive.store(false, Ordering::Release);
        return event;
    }
    let original = unsafe { &*event };
    let field = |key| CGEvent::integer_value_field(Some(original), key);
    let Some(ticks) = detents(
        field(CGEventField::EventSourceUnixProcessID),
        field(CGEventField::ScrollWheelEventIsContinuous),
        [
            field(CGEventField::ScrollWheelEventDeltaAxis1),
            field(CGEventField::ScrollWheelEventDeltaAxis2),
            field(CGEventField::ScrollWheelEventDeltaAxis3),
        ],
    ) else {
        return event;
    };
    let mut old = input.ticks.load(Ordering::Relaxed);
    loop {
        match input.ticks.compare_exchange_weak(
            old,
            (old + ticks).clamp(-16, 16),
            Ordering::Release,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(actual) => old = actual,
        }
    }
    input.wake.now();
    null_mut()
}
pub(super) struct Wheel {
    alive: Arc<AtomicBool>,
    ticks: Arc<AtomicI32>,
    run: CFRetained<CFRunLoop>,
    port: CFRetained<CFMachPort>,
    source: CFRetained<CFRunLoopSource>,
    state: Box<RefCell<Input>>,
}
impl Wheel {
    pub(super) fn start(key: u8, wake: crate::wake::Wake) -> Result<Self> {
        ensure!(
            !unsynapsed_engine::TEST_SUPPORT && (104..=111).contains(&key),
            "Choose F13–F20 without modifiers."
        );
        ensure!(
            crate::controls::pressed(key)?,
            "Hold the assigned button first."
        );
        let run = CFRunLoop::main().context("No main event loop")?;
        ensure!(
            CFRunLoop::current()
                .as_deref()
                .is_some_and(|r| std::ptr::eq(r, &*run)),
            "Start sensitivity on the main thread."
        );
        let alive = Arc::new(AtomicBool::new(true));
        let ticks = Arc::new(AtomicI32::new(0));
        let state = Box::new(RefCell::new(Input {
            key,
            alive: alive.clone(),
            ticks: ticks.clone(),
            wake,
            seen: Instant::now(),
        }));
        // SAFETY: state stays allocated until the main-loop source is removed.
        let port = unsafe {
            let raw = tap(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                1u64 << CGEventType::ScrollWheel.0,
                wheel_event,
                std::ptr::from_ref(&*state).cast_mut().cast(),
            )
            .context(
                "Allow UnSynapsed in Accessibility and Input Monitoring in System Settings.",
            )?;
            CFRetained::from_raw(raw)
        };
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)
            .context("Could not attach wheel input")?;
        run.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&port, true);
        Ok(Self {
            alive,
            ticks,
            run,
            port,
            source,
            state,
        })
    }
    pub(super) fn live(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
    pub(super) fn take(&self) -> i32 {
        self.ticks.swap(0, Ordering::AcqRel)
    }
    pub(super) fn lease(&self) -> std::sync::Weak<AtomicBool> {
        Arc::downgrade(&self.alive)
    }
    pub(super) fn refresh(&mut self) {
        let state = self.state.get_mut();
        if !self.port.is_valid()
            || !CGEvent::tap_is_enabled(&self.port)
            || state.seen.elapsed() > Duration::from_secs(1)
        {
            self.alive.store(false, Ordering::Release);
            return;
        }
        state.seen = Instant::now();
    }
}
impl Drop for Wheel {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        CGEvent::tap_enable(&self.port, false);
        self.run
            .remove_source(Some(&self.source), unsafe { kCFRunLoopCommonModes });
        self.port.invalidate();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_physical_discrete_vertical_wheel_is_consumed() {
        assert_eq!(detents(0, 0, [-3, 0, 0]), Some(-3));
        assert_eq!(detents(0, 0, [100, 0, 0]), Some(16));
        assert_eq!(detents(42, 0, [1, 0, 0]), None);
        assert_eq!(detents(0, 1, [1, 0, 0]), None);
        assert_eq!(detents(0, 0, [1, 1, 0]), None);
        assert_eq!(detents(0, 0, [1, 0, 1]), None);
        assert_eq!(detents(0, 0, [0, 0, 0]), None);
    }
}
