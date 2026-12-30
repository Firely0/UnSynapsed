use super::{code, media_code, scroll_step};
use anyhow::{Context, Result, ensure};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VK_PAUSE,
};

pub struct Output;

fn unicode_events(text: &str) -> Vec<INPUT> {
    text.encode_utf16()
        .flat_map(|w_scan| {
            [0, KEYEVENTF_KEYUP].map(|up| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: w_scan,
                        dwFlags: KEYEVENTF_UNICODE | up,
                        ..Default::default()
                    },
                },
            })
        })
        .collect()
}
impl Output {
    pub fn unicode(text: &str) -> Result<()> {
        let events = unicode_events(text);
        let n = u32::try_from(events.len())?;
        // SAFETY: send the initialized down/up pairs for all UTF-16 units as
        // one batch. No virtual key or scan-code layout is involved.
        let sent = unsafe { SendInput(n, events.as_ptr(), size_of::<INPUT>() as i32) };
        if sent < n && sent % 2 == 1 {
            let _ = Self::send(events[sent as usize]);
        }
        ensure!(sent == n, "Windows interrupted Unicode playback.");
        Ok(())
    }
    pub fn open(_pointer: bool, _absolute: bool) -> Result<Self> {
        Ok(Self)
    }

    /// Submit a priority change together so an unrelated event can't land
    /// between the release and the new press.
    pub fn swap(up: u8, down: u8) -> Result<()> {
        let item = |ki| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki },
        };
        let events = [item(input(up, false)?), item(input(down, true)?)];
        // SAFETY: events is a pair of fully initialized keyboard INPUTs.
        ensure!(
            unsafe { SendInput(2, events.as_ptr(), size_of::<INPUT>() as i32) } == 2,
            "Windows declined the key pair. Stop local playback in this game."
        );
        Ok(())
    }
    pub fn key(&mut self, usage: u8, pressed: bool) -> Result<()> {
        Self::send(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: input(usage, pressed)?,
            },
        })
    }

    pub fn media(&mut self, usage: u16, pressed: bool) -> Result<()> {
        Self::consumer(
            media_code(usage).context("Unsupported media control")?,
            pressed,
        )
    }

    pub(crate) fn desktop(key: crate::product::function_row::DesktopKey) -> Result<()> {
        use crate::product::function_row::DesktopKey::*;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_BROWSER_REFRESH, VK_LAUNCH_APP1, VK_LAUNCH_APP2, VK_LAUNCH_MAIL,
        };
        let vk = match key {
            Mail => VK_LAUNCH_MAIL,
            Refresh => VK_BROWSER_REFRESH,
            Calculator => VK_LAUNCH_APP2,
            Computer => VK_LAUNCH_APP1,
        };
        Self::consumer(vk, true)?;
        Self::consumer(vk, false).or_else(|_| Self::consumer(vk, false))
    }

    fn consumer(vk: u16, pressed: bool) -> Result<()> {
        Self::send(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | if pressed { 0 } else { KEYEVENTF_KEYUP },
                    ..Default::default()
                },
            },
        })
    }

    pub fn mouse(&mut self, button: u8, pressed: bool) -> Result<()> {
        Self::send(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: pointer(button, pressed)?,
            },
        })
    }

    pub fn cursor(&mut self, x: u16, y: u16) -> Result<()> {
        Self::send(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: position(x, y) },
        })
    }

    fn send(input: INPUT) -> Result<()> {
        // SAFETY: The tagged union contains exactly one initialized input.
        let sent = unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
        ensure!(
            sent == 1,
            "Windows declined the input event. Check the target app's permissions."
        );
        Ok(())
    }
}

fn position(x: u16, y: u16) -> MOUSEINPUT {
    MOUSEINPUT {
        dx: i32::from(x),
        dy: i32::from(y),
        dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
        ..Default::default()
    }
}

fn pointer(button: u8, down: bool) -> Result<MOUSEINPUT> {
    let flags = |a, b| if down { a } else { b };
    let (dw_flags, data) = match button {
        1 => (flags(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP), 0),
        2 => (flags(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP), 0),
        3 => (flags(MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP), 0),
        4 | 5 => (
            flags(MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP),
            u32::from(button - 3),
        ),
        _ => {
            let (y, x) = scroll_step(button)
                .filter(|_| down)
                .context("Unsupported mouse event")?;
            (
                if y != 0 {
                    MOUSEEVENTF_WHEEL
                } else {
                    MOUSEEVENTF_HWHEEL
                },
                (120 * i32::from(x + y)) as u32,
            )
        }
    };
    Ok(MOUSEINPUT {
        dwFlags: dw_flags,
        mouseData: data,
        ..Default::default()
    })
}

fn input(usage: u8, pressed: bool) -> Result<KEYBDINPUT> {
    let scan = code(usage).context("Unsupported Windows keyboard usage")?;
    let mut key = KEYBDINPUT::default();
    if usage == 0x48 {
        // Pause has an E1 sequence which KEYEVENTF_EXTENDEDKEY cannot express.
        key.wVk = VK_PAUSE;
    } else {
        key.wScan = scan & 0xff;
        key.dwFlags = KEYEVENTF_SCANCODE;
        if scan >> 8 == 0xe0 {
            key.dwFlags |= KEYEVENTF_EXTENDEDKEY;
        }
    }
    if !pressed {
        key.dwFlags |= KEYEVENTF_KEYUP;
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    #[test]
    fn unicode_packets_pair_each_utf16_unit_including_surrogates() {
        let input = "a👍β";
        let events = unicode_events(input);
        assert_eq!(events.len(), 8);
        for (unit, pair) in input.encode_utf16().zip(events.chunks_exact(2)) {
            for (event, up) in pair.iter().zip([0, KEYEVENTF_KEYUP]) {
                assert_eq!(event.r#type, INPUT_KEYBOARD);
                // SAFETY: unicode_events initializes only the keyboard field.
                let key = unsafe { event.Anonymous.ki };
                assert_eq!(
                    (key.wVk, key.wScan, key.dwFlags),
                    (0, unit, KEYEVENTF_UNICODE | up)
                );
            }
        }
    }
    use super::*;

    #[test]
    fn normalized_absolute_moves_do_not_emit_clicks_or_scrolling() {
        for (x, y) in [(0, 65535), (65535, 0), (32768, 32768)] {
            let m = position(x, y);
            assert_eq!((m.dx, m.dy), (i32::from(x), i32::from(y)));
            assert_eq!(m.mouseData, 0);
            assert_eq!(m.dwFlags, MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE);
        }
    }

    #[test]
    fn pointer_events_preserve_cursor_and_use_one_signed_detent() -> Result<()> {
        for (b, delta) in [(9, 120), (10, -120), (104, -120), (105, 120)] {
            let m = pointer(b, true)?;
            assert_eq!(m.mouseData as i32, delta);
            assert_eq!(
                m.dwFlags,
                if b < 100 {
                    MOUSEEVENTF_WHEEL
                } else {
                    MOUSEEVENTF_HWHEEL
                }
            );
            assert_eq!((m.dx, m.dy), (0, 0));
            assert!(pointer(b, false).is_err());
        }
        for b in 1..=5 {
            assert_ne!(pointer(b, true)?.dwFlags, pointer(b, false)?.dwFlags);
        }
        assert!(pointer(0, true).is_err());
        Ok(())
    }

    #[test]
    fn keypad_enter_keeps_the_extended_flag_on_release() {
        let enter = input(0x28, true).unwrap();
        let pad = input(0x58, false).unwrap();
        assert_eq!(enter.wScan, pad.wScan);
        assert_eq!(enter.dwFlags, KEYEVENTF_SCANCODE);
        assert_eq!(
            pad.dwFlags,
            KEYEVENTF_SCANCODE | KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
        );
        assert_eq!(input(0x48, true).unwrap().wVk, VK_PAUSE);
        assert!(input(0xff, true).is_err());
    }
}
