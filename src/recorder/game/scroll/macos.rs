//! A listen-only scroll tap on the selected process. Continuous touchpad
//! gestures have no discrete click equivalent in a mouse macro.
use super::*;
use crate::mac::tap::Tap;
use objc2_core_graphics::{CGEvent, CGEventField, CGEventTapOptions, CGEventTapProxy, CGEventType};
use std::{cell::RefCell, ffi::c_void};
pub(super) struct Wheel(Tap<Turns>);
impl Wheel {
    pub fn open(target: &Target) -> Result<Self> {
        // SAFETY: on_scroll borrows RefCell<Turns> only on the main
        // run loop, checks the event pointer and forwards the same event.
        let tap = unsafe {
            Tap::attach(
                (target.window >> 32) as i32,
                CGEventTapOptions::ListenOnly,
                1u64 << CGEventType::ScrollWheel.0,
                on_scroll,
                Turns::default(),
            )
        }?;
        Ok(Self(tap))
    }
    pub fn take(&mut self) -> Result<Vec<Pulse>> {
        ensure!(self.0.running(), "macOS stopped recording wheel input.");
        self.0.state.borrow_mut().take(None)
    }
}
unsafe extern "C-unwind" fn on_scroll(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: *mut CGEvent,
    info: *mut c_void,
) -> *mut CGEvent {
    if kind == CGEventType::ScrollWheel && !event.is_null() {
        // SAFETY: the retained Tap owns the state and the event remains
        // valid for the duration of this call.
        let (state, original) = unsafe { (&*info.cast::<RefCell<Turns>>(), &*event) };
        let field = |k| CGEvent::integer_value_field(Some(original), k);
        if field(CGEventField::ScrollWheelEventIsContinuous) == 0
            && let Ok(mut q) = state.try_borrow_mut()
        {
            let at = (CGEvent::timestamp(Some(original)) / 1_000_000) as u32;
            q.add(
                false,
                field(CGEventField::ScrollWheelEventDeltaAxis1),
                1,
                at,
            );
            q.add(
                true,
                field(CGEventField::ScrollWheelEventDeltaAxis2).saturating_neg(),
                1,
                at,
            );
        }
    }
    event
}
