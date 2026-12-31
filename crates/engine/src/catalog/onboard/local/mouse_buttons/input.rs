//! Decode only the factory number-row switches, secondary pointer
//! buttons and vertical wheel. The primary click has no action slot.
use super::*;
use windows_sys::Win32::UI::Input::{KeyboardAndMouse::GetAsyncKeyState, RAWKEYBOARD};

pub(super) enum Event {
    Number(usize, bool),
    Mouse(u16, i16),
}

pub(super) fn keyboard(key: RAWKEYBOARD) -> Result<Option<Event>> {
    // keyboard.MakeCode is a scan code. Ignore extended keys, never
    // convert it to a character and discard unlisted switches immediately.
    ensure!(key.MakeCode != 0xff, ERROR);
    if u32::from(key.Flags) & !RI_KEY_BREAK != 0 {
        return Ok(None);
    }
    let index = NUMBERS
        .iter()
        .position(|&(_, _, scan)| key.MakeCode == scan);
    Ok(index.map(|i| Event::Number(i, key.Flags == 0)))
}

#[derive(Default)]
pub(super) struct Edges {
    pub selection: u32,
    pub ignore: u32,
    pub down: u32,
    pub wheel: i32,
}

impl Edges {
    pub(super) fn start(selection: u32) -> Result<Self> {
        // A held digit might repeat as soon as the game takes focus.
        // Seed only to suppress it until release, never to trigger it.
        let mut edges = Self {
            selection,
            ignore: selection & ((1 << NUMBERS.len()) - 1),
            ..Default::default()
        };
        edges.refresh()?;
        Ok(edges)
    }

    pub(super) fn refresh(&mut self) -> Result<()> {
        self.observe_releases(|usage| {
            let vk = crate::controls::virtual_key(usage).context(ERROR)?;
            // SAFETY: query a known virtual key's current state only.
            Ok(unsafe { GetAsyncKeyState(vk as i32) } < 0)
        })
    }

    // A different keyboard may have held the digit at startup. Its
    // release never enters this helper's edge stream. Clear only the
    // startup mask, and only after seeing the key up. This check has
    // no way to emit a button or affect a real press already in flight.
    pub(super) fn observe_releases(
        &mut self,
        mut held: impl FnMut(u8) -> Result<bool>,
    ) -> Result<()> {
        for (i, &(_, usage, _)) in NUMBERS.iter().enumerate() {
            if self.ignore & (1 << i) != 0 && !held(usage)? {
                self.ignore &= !(1 << i);
            }
        }
        Ok(())
    }

    pub(super) fn accept(
        &mut self,
        event: Event,
        mut emit: impl FnMut(u8) -> Result<()>,
    ) -> Result<()> {
        let mut edge = |i: usize, pressed: bool| -> Result<()> {
            let mask = 1 << i;
            if self.selection & mask == 0 {
                return Ok(());
            }
            if self.ignore & mask != 0 {
                if !pressed {
                    self.ignore &= !mask;
                }
                return Ok(());
            }
            if (self.down & mask != 0) != pressed {
                self.down ^= mask;
                emit((i as u8 + 1) | if pressed { DOWN } else { 0 })?;
            }
            Ok(())
        };
        match event {
            Event::Number(i, down) => edge(i, down)?,
            Event::Mouse(flags, delta) => {
                let flags = u32::from(flags);
                for (i, pair) in [
                    (RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP),
                    (RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP),
                    (RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP),
                    (RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP),
                ]
                .into_iter()
                .enumerate()
                {
                    if flags & pair.0 != 0 {
                        edge(i + 12, true)?
                    }
                    if flags & pair.1 != 0 {
                        edge(i + 12, false)?
                    }
                }
                if flags & RI_MOUSE_WHEEL != 0 && flags & RI_MOUSE_HWHEEL == 0 {
                    self.wheel += i32::from(delta);
                    let direction = if self.wheel > 0 { 16 } else { 17 };
                    let count = (self.wheel / 120).unsigned_abs();
                    ensure!(count <= 32, ERROR);
                    self.wheel %= 120;
                    for _ in 0..count {
                        edge(direction, true)?;
                        edge(direction, false)?;
                    }
                }
            }
        }
        Ok(())
    }
}
