//! Decode only the factory number-row switches, secondary pointer
//! buttons, wheel steps and tilt switches. The primary click has no action slot.
use super::*;
use windows_sys::Win32::UI::Input::{KeyboardAndMouse::GetAsyncKeyState, RAWKEYBOARD};

pub(super) enum Event {
    Number(usize, bool),
    Mouse { flags: u16, delta: i16, tilt: u8 },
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
    pub horizontal: i32,
    pub tilt: u8,
    pub raw_tilt: bool,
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

    /// Only drivers that supply a raw button state expose the two extra
    /// bits. Ignore ordinary motion without asking Windows to
    /// revalidate the USB identity on every mouse packet.
    pub(super) fn pointer(&self, flags: u16, delta: i16, raw: u32) -> Option<Event> {
        let tilt = if self.selection >> FIRST_TILT != 0 {
            (raw as u8 >> 5) & 3
        } else {
            0
        };
        (flags != 0 || tilt != self.tilt).then_some(Event::Mouse { flags, delta, tilt })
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
            Event::Mouse { flags, delta, tilt } => {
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
                // A held tilt can repeat scroll reports. Use the switch
                // edge when present, otherwise accept only a *horizontal*
                // wheel step from this mouse. Never guess from vertical.
                if tilt != self.tilt {
                    self.raw_tilt = true;
                    for i in 0..2 {
                        if (tilt & !self.tilt) & (1 << i) != 0 {
                            edge(FIRST_TILT + i, true)?;
                            edge(FIRST_TILT + i, false)?;
                        }
                    }
                    self.tilt = tilt;
                }
                let (remainder, positive, negative) =
                    match flags & (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) {
                        RI_MOUSE_WHEEL => (&mut self.wheel, 16, 17),
                        RI_MOUSE_HWHEEL if !self.raw_tilt && self.selection >> FIRST_TILT != 0 => {
                            (&mut self.horizontal, FIRST_TILT + 1, FIRST_TILT)
                        }
                        _ => return Ok(()),
                    };
                let delta = i32::from(delta);
                if flags & RI_MOUSE_HWHEEL != 0 && remainder.signum() != delta.signum() {
                    *remainder = 0;
                }
                *remainder += delta;
                let direction = if *remainder > 0 { positive } else { negative };
                let count = (*remainder / 120).unsigned_abs();
                ensure!(count <= 32, ERROR);
                *remainder %= 120;
                for _ in 0..count {
                    edge(direction, true)?;
                    edge(direction, false)?;
                }
            }
        }
        Ok(())
    }
}
