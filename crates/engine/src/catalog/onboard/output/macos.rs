use super::{
    code, media_code, quartz_button, quartz_click_flags, quartz_flags, quartz_modifier, scroll_step,
};
use anyhow::{Context, Result, ensure};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_graphics::{
    CGDisplayBounds, CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventType, CGMainDisplayID, CGMouseButton, CGPreflightPostEventAccess,
    CGScrollEventUnit,
};
use std::time::{Duration, Instant};

pub struct Output {
    modifiers: u8,
    button6_mods: u8,
    buttons: u8,
    click: Option<(Instant, f64, f64, bool)>,
}

pub(in crate::catalog::onboard) fn media_events(usage: u16, states: &[bool]) -> Result<()> {
    let key = media_code(usage).context("Unsupported media control")? as isize;
    objc2::rc::autoreleasepool(|_| {
        // NSSystemDefined subtype 8. Construct the complete pair before
        // posting either event when forwarding a native wheel detent.
        let events = states.iter().map(|&pressed| {
            let flags = if pressed {0x0a00} else {0x0b00};
            NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                NSEventType::SystemDefined, Default::default(), NSEventModifierFlags(flags),
                0.0, 0, None, 8, (key << 16) | flags as isize, -1,
            ).and_then(|e| e.CGEvent()).context("Cannot send the media event")
        }).collect::<Result<Vec<_>>>()?;
        for event in events {
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
        Ok(())
    })
}

pub(in crate::catalog::onboard) fn scroll(vertical: i8, horizontal: i8) -> Result<()> {
    // Forwarding a physical detent carries only the current hardware flags.
    post_scroll(vertical, horizontal, 0)
}

fn flags(modifiers: u8) -> u64 {
    let hardware = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
    quartz_flags(hardware.0, modifiers)
}

fn post_scroll(vertical: i8, horizontal: i8, modifiers: u8) -> Result<()> {
    if vertical != 0 || horizontal != 0 {
        let event = CGEvent::new_scroll_wheel_event2(
            None,
            CGScrollEventUnit::Line,
            2,
            i32::from(vertical),
            -i32::from(horizontal),
            0,
        )
        .context("Cannot send a scroll event")?;
        CGEvent::set_flags(Some(&event), CGEventFlags(flags(modifiers)));
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
    }
    Ok(())
}

impl Output {
    pub(in crate::catalog::onboard) fn prime_button6(&mut self, mods: u8) {
        self.button6_mods = mods;
    }
    pub fn unicode(text: &str) -> Result<()> {
        // Keep each Unicode scalar intact. Some text fields consume only
        // the first character in a Quartz keyboard event.
        for ch in text.chars() {
            let down =
                CGEvent::new_keyboard_event(None, 0, true).context("Cannot prepare text input")?;
            let up = CGEvent::new_keyboard_event(None, 0, false)
                .context("Cannot prepare text release")?;
            let mut buf = [0u16; 2];
            let units = ch.encode_utf16(&mut buf);
            for event in [&down, &up] {
                // SAFETY: the UTF-16 slice is valid through the copying call.
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        Some(event),
                        units.len() as _,
                        units.as_ptr(),
                    )
                };
                CGEvent::post(CGEventTapLocation::SessionEventTap, Some(event));
            }
        }
        Ok(())
    }
    pub fn open(_pointer: bool, _absolute: bool) -> Result<Self> {
        ensure!(
            CGPreflightPostEventAccess(),
            "To send local shortcuts, request Accessibility in Settings → Devices."
        );
        Ok(Self {
            modifiers: 0,
            button6_mods: 0,
            buttons: 0,
            click: None,
        })
    }

    pub fn media(&mut self, usage: u16, pressed: bool) -> Result<()> {
        media_events(usage, &[pressed])
    }

    pub fn cursor(&mut self, x: u16, y: u16) -> Result<()> {
        let bounds = CGDisplayBounds(CGMainDisplayID());
        let mut point = bounds.origin;
        let position =
            |value: u16, extent: f64| f64::from(value) * (extent - 1.) / f64::from(u16::MAX);
        ensure!(
            bounds.size.width >= 1. && bounds.size.height >= 1.,
            "No primary display"
        );
        point.x += position(x, bounds.size.width);
        point.y += position(y, bounds.size.height);
        let (kind, button) = match self.buttons.trailing_zeros() {
            0 => (CGEventType::LeftMouseDragged, 0),
            1 => (CGEventType::RightMouseDragged, 1),
            n @ 2..=5 => (CGEventType::OtherMouseDragged, n),
            _ => (CGEventType::MouseMoved, 0),
        };
        let event = CGEvent::new_mouse_event(None, kind, point, CGMouseButton(button))
            .context("Cannot send cursor position")?;
        CGEvent::set_flags(Some(&event), CGEventFlags(flags(self.modifiers)));
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
        Ok(())
    }

    pub fn mouse(&mut self, button: u8, pressed: bool) -> Result<()> {
        let Some(number) = quartz_button(button) else {
            let (y, x) = scroll_step(button)
                .filter(|_| pressed)
                .context("Unsupported mouse event")?;
            return post_scroll(y, x, self.modifiers);
        };
        let kind = match (number, pressed) {
            (0, true) => CGEventType::LeftMouseDown,
            (0, false) => CGEventType::LeftMouseUp,
            (1, true) => CGEventType::RightMouseDown,
            (1, false) => CGEventType::RightMouseUp,
            (_, true) => CGEventType::OtherMouseDown,
            (_, false) => CGEventType::OtherMouseUp,
        };
        let cursor = CGEvent::new(None).context("Cannot read cursor position")?;
        let point = CGEvent::location(Some(&cursor));
        let event = CGEvent::new_mouse_event(None, kind, point, CGMouseButton(number))
            .context("Cannot send mouse button")?;
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::MouseEventButtonNumber,
            number.into(),
        );
        let flags = quartz_click_flags(
            flags(self.modifiers),
            button,
            pressed,
            &mut self.button6_mods,
        );
        CGEvent::set_flags(Some(&event), CGEventFlags(flags));
        if button == 1 {
            if pressed {
                let double = self.click.is_some_and(|(t, x, y, prior)| {
                    !prior
                        && t.elapsed() < Duration::from_millis(400)
                        && (point.x - x).abs() < 4.
                        && (point.y - y).abs() < 4.
                });
                self.click = Some((Instant::now(), point.x, point.y, double));
            }
            let count = if self.click.is_some_and(|(_, _, _, double)| double) {
                2
            } else {
                1
            };
            CGEvent::set_integer_value_field(
                Some(&event),
                CGEventField::MouseEventClickState,
                count,
            );
        }
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
        let mask = 1 << (button - 1);
        if pressed {
            self.buttons |= mask;
        } else {
            self.buttons &= !mask;
        }
        Ok(())
    }

    pub fn key(&mut self, usage: u8, pressed: bool) -> Result<()> {
        let key = code(usage).context("Unsupported macOS keyboard usage")?;
        let event = CGEvent::new_keyboard_event(None, key, pressed)
            .context("macOS could not create a keyboard event")?;
        // Keep physically held modifiers. Post only to this session so
        // our synthetic modifiers don't feed back into HID state.
        quartz_modifier(&mut self.modifiers, usage, pressed);
        CGEvent::set_flags(Some(&event), CGEventFlags(flags(self.modifiers)));
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&event));
        Ok(())
    }
}
