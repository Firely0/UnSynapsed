//! Use only a per-process event tap. The main loop owns the tap, its source
//! and its data. Never fall back to intercepting the entire login session.
use super::*;
use crate::catalog::onboard::output::Output;
use crate::game_keys::pointer::Button;
use crate::keycodes::code;
use crate::mac::tap::Tap;
use anyhow::Context;
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventSource, CGEventSourceStateID, CGEventTapOptions, CGEventTapProxy,
    CGEventType,
};
use std::{cell::RefCell, ffi::c_void, ptr::null_mut};

pub(super) fn preflight_pairs() -> Result<()> {
    // Read-only. The game need not have focus yet.
    ensure!(
        crate::foreground::macos::trusted(),
        "To send local shortcuts, request Accessibility in Settings → Devices."
    );
    // Posting is checked separately. No event tap is installed until focus.
    Output::open(false, false)?;
    Ok(())
}

struct Filter {
    codes: Vec<(u16, u8)>,
    keys: State,
    failed_swap: Option<u8>,
}
fn pointer_action(state: &mut State, kind: CGEventType, event: &CGEvent) -> Change {
    let field = |key| CGEvent::integer_value_field(Some(event), key);
    if kind == CGEventType::ScrollWheel {
        // Do not redirect gestures or combine axes from a trackpad.
        if field(CGEventField::ScrollWheelEventIsContinuous) != 0 {
            return Change::Pass;
        }
        let y = field(CGEventField::ScrollWheelEventDeltaAxis1);
        let x = field(CGEventField::ScrollWheelEventDeltaAxis2);
        return match (x, y) {
            (0, y) => state.scroll(false, y.signum() as i32, 1),
            (x, 0) => state.scroll(true, -(x.signum() as i32), 1),
            _ => Change::Pass,
        };
    }
    let button = match kind {
        CGEventType::RightMouseDown | CGEventType::RightMouseUp => Button::Right,
        CGEventType::OtherMouseDown | CGEventType::OtherMouseUp => {
            match field(CGEventField::MouseEventButtonNumber) {
                2 => Button::Middle,
                3 => Button::Back,
                4 => Button::Forward,
                _ => return Change::Pass,
            }
        }
        _ => return Change::Pass,
    };
    state.change(
        button as u8,
        matches!(
            kind,
            CGEventType::RightMouseDown | CGEventType::OtherMouseDown
        ),
    )
}
unsafe extern "C-unwind" fn priority(
    proxy: CGEventTapProxy,
    kind: CGEventType,
    event: *mut CGEvent,
    data: *mut c_void,
) -> *mut CGEvent {
    if event.is_null() {
        return event;
    }
    // SAFETY: the main loop owns this callback. Guard removes the source
    // before dropping the allocation. Both borrows end before returning.
    let filter = unsafe { &*data.cast::<RefCell<Filter>>() };
    let Ok(mut filter) = filter.try_borrow_mut() else {
        return event;
    };
    if filter.failed_swap.is_some() {
        return event;
    }
    let original = unsafe { &*event };
    // Let playback deliver the switch's own output at a different depth.
    if CGEvent::integer_value_field(Some(original), CGEventField::EventSourceUnixProcessID)
        == i64::from(std::process::id())
    {
        return event;
    }
    if !matches!(kind, CGEventType::KeyDown | CGEventType::KeyUp) {
        return if pointer_action(&mut filter.keys, kind, original) == Change::Consume {
            null_mut()
        } else {
            event
        };
    }
    let scan = CGEvent::integer_value_field(Some(original), CGEventField::KeyboardEventKeycode);
    let Some(&(_, usage)) = filter.codes.iter().find(|(id, _)| i64::from(*id) == scan) else {
        return event;
    };
    match filter.keys.change(usage, kind == CGEventType::KeyDown) {
        Change::Pass => event,
        Change::Consume => null_mut(),
        Change::Swap { up, down } => {
            let key = |usage, pressed| CGEvent::new_keyboard_event(None, code(usage)?, pressed);
            let (Some(release), Some(press)) = (key(up, false), key(down, true)) else {
                filter.failed_swap = Some(up);
                return event;
            };
            let flags = CGEvent::flags(Some(original));
            CGEvent::set_flags(Some(&release), flags);
            CGEvent::set_flags(Some(&press), flags);
            // SAFETY: this proxy remains valid during the callback. Both
            // events are posted downstream, preserving order and modifiers.
            unsafe {
                CGEvent::tap_post_event(proxy, Some(&release));
                CGEvent::tap_post_event(proxy, Some(&press));
            }
            null_mut()
        }
    }
}

pub(super) struct Guard {
    pid: i32,
    tap: Tap<Filter>,
    checked: std::time::Instant,
}
impl Guard {
    pub(super) fn start(target: &Target, config: &Config) -> Result<Self> {
        preflight_pairs()?;
        let pid = (target.window >> 32) as i32;
        ensure!(
            pid > 0 && pid as u32 != std::process::id() && target.focused(),
            "Select the game window"
        );
        let codes: Vec<_> = config
            .sources()
            .filter(|&&u| !Button::source(u))
            .map(|&u| Ok((code(u).context("Unsupported Mac key")?, u)))
            .collect::<Result<_>>()?;
        let mut mask = if codes.is_empty() {
            0
        } else {
            (1u64 << CGEventType::KeyUp.0) | (1u64 << CGEventType::KeyDown.0)
        };
        for &u in config.sources().filter(|&&u| Button::source(u)) {
            let events: &[_] = if Button::pulse(u) {
                &[CGEventType::ScrollWheel]
            } else if u == Button::Right as u8 {
                &[CGEventType::RightMouseDown, CGEventType::RightMouseUp]
            } else {
                &[CGEventType::OtherMouseDown, CGEventType::OtherMouseUp]
            };
            for k in events {
                mask |= 1u64 << k.0;
            }
        }
        let mut keys = State::open(config, target)?;
        keys.inherited
            .extend(codes.iter().filter_map(|&(key, usage)| {
                CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, key).then_some(usage)
            }));
        let filter = Filter {
            codes,
            keys,
            failed_swap: None,
        };
        // SAFETY: priority handles nullable events and borrows RefCell<Filter>
        // only for the duration of one main-thread callback.
        let tap = unsafe { Tap::attach(pid, CGEventTapOptions::Default, mask, priority, filter) }?;
        Ok(Self {
            pid,
            tap,
            checked: std::time::Instant::now(),
        })
    }
    pub(super) fn running(&mut self) -> Result<bool> {
        if self.checked.elapsed() >= std::time::Duration::from_millis(250) {
            if let Err(error) = preflight_pairs() {
                self.tap.disable();
                return Err(error);
            }
            self.checked = std::time::Instant::now();
        }
        if !self.tap.state.borrow().keys.routing.healthy() {
            self.tap.state.borrow_mut().keys.routing.finish()?;
            return Ok(false);
        }
        ensure!(
            self.tap.state.borrow().failed_swap.is_none() && self.tap.running(),
            "macOS stopped local key playback"
        );
        Ok(true)
    }
    pub(super) fn finish(&mut self) -> Result<()> {
        // Always release even if the event tap has already failed.
        self.running().and(self.release())
    }
    fn release(&mut self) -> Result<()> {
        self.tap.disable();
        let filter = self.tap.state.get_mut();
        filter
            .keys
            .finish_output(filter.failed_swap.take(), |usage| {
                let key = code(usage)
                    .and_then(|k| CGEvent::new_keyboard_event(None, k, false))
                    .context("macOS stopped local key playback")?;
                CGEvent::post_to_pid(self.pid, Some(&key));
                Ok(())
            })
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.release();
    }
}
