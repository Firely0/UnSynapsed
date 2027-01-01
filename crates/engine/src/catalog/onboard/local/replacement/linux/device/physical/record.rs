//! One explicitly armed game take on native Wayland. Do not grab inputs,
//! resolve typed characters or consume a keyboard event stream. Sample
//! only the selected keys and mouse buttons, with optional wheel detents.
//! <https://docs.kernel.org/input/event-codes.html#ev-rel>
use super::*;
use crate::{catalog::PRODUCTS, controls::State, foreground::Target};

const BUTTONS: [u16; 5] = [0x110, 0x111, MIDDLE, 0x113, 0x114];
const ESC: u16 = 1;
const NO_MATCH: &str = "Linux did not expose all selected controls on this device.";
const AMBIGUOUS: &str = "More than one Linux input interface matches this control.";

#[derive(Debug, Clone, Copy, Default)]
pub struct Sources {
    pub keys: Option<units::Unit>,
    pub mouse: Option<units::Unit>,
}
impl Sources {
    // Selecting a physical receiver explicitly includes the reports of
    // its paired devices. No receiver child is a separate Linux input.
    pub fn receiver(unit: units::Unit) -> bool {
        !unit.bluetooth && crate::pairing::is_receiver(unit.pid)
    }
    pub fn eligible(unit: units::Unit, mouse: bool) -> bool {
        if Self::receiver(unit) {
            if crate::pairing::original::host(unit.pid) {
                return PRODUCTS.contains_key(&unit.pid);
            }
            let eligible = if mouse {
                crate::pairing::MICE
            } else {
                crate::pairing::KEYBOARDS
            };
            return PRODUCTS.contains_key(&unit.pid)
                && eligible
                    .iter()
                    .any(|&(pid, _)| crate::pairing::supports(unit.pid, pid));
        }
        !unit.bluetooth
            && PRODUCTS.get(&unit.pid).is_some_and(|p| {
                !p.bluetooth
                    && if mouse {
                        p.family == "Mouse"
                    } else {
                        matches!(p.family, "Keyboard" | "Keypad" | "Laptop")
                    }
            })
    }
    pub fn validate(self, keys: &[u8], wheel: bool) -> Result<()> {
        ensure!(
            keys.len() <= 16
                && keys
                    .iter()
                    .all(|k| *k != 41 && crate::keycodes::code(*k).is_some())
                && (keys.is_empty() || self.keys.is_some_and(|u| Self::eligible(u, false))),
            "Select a USB keyboard for the chosen keys."
        );
        ensure!(
            (!wheel && self.mouse.is_none()) || self.mouse.is_some_and(|u| Self::eligible(u, true)),
            "Select a USB mouse for recording."
        );
        ensure!(
            !keys.is_empty() || self.mouse.is_some(),
            "Select controls to record."
        );
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Channel {
    // evdev keycode to the corresponding bit in the approved list.
    codes: Vec<(u16, u16)>,
    mouse: bool,
    wheel: u32,
}
impl Channel {
    fn sample(&self, pressed: impl Fn(u16) -> bool) -> State {
        let mut state = State::default();
        if self.mouse {
            for (i, code) in BUTTONS.into_iter().enumerate() {
                if pressed(code) {
                    state.buttons |= 1 << i;
                }
            }
        } else {
            state.cancel = pressed(ESC);
            for &(key, bit) in &self.codes {
                if pressed(key) {
                    state.keys |= bit;
                }
            }
        }
        state
    }

    fn open(file: File, channel: Self) -> Result<Input> {
        let fd = file.as_raw_fd();
        function::mask(fd, 0, &[0])?;
        if channel.wheel != 0 {
            function::mask(fd, REL, &[channel.wheel.into()])?;
            // Discard events queued before the mask took effect.
            read_events(fd, |_| Ok(()))?;
            function::mask(fd, 0, &[1 << REL])?;
        }
        Ok(Input { file, channel })
    }
}

fn wheel_mask(relative: &[u16]) -> u32 {
    let preferred = |lo, hi| {
        if relative.contains(&hi) {
            1 << hi
        } else if relative.contains(&lo) {
            1 << lo
        } else {
            0
        }
    };
    preferred(WHEEL, WHEEL_HI) | preferred(HWHEEL, HWHEEL_HI)
}

#[derive(Debug)]
struct Input {
    file: File,
    channel: Channel,
}

fn state_bits(file: &File) -> Result<Bits> {
    let mut bits: Bits = [0; size_of::<Bits>()];
    // SAFETY: EVIOCGKEY fills our fixed-size bitmap. Project it immediately.
    check(unsafe { libc::ioctl(file.as_raw_fd(), STATE, bits.as_mut_ptr()) })?;
    Ok(bits)
}

impl Input {
    fn sample(&self, turns: &mut impl FnMut(bool, i64, i64, u32)) -> Result<State> {
        let bits = state_bits(&self.file)?;
        let state = self
            .channel
            .sample(|k| bits[usize::from(k) / 8] & (1 << (k % 8)) != 0);
        self.turns(turns)?;
        Ok(state)
    }
    fn turns(&self, turns: &mut impl FnMut(bool, i64, i64, u32)) -> Result<()> {
        if self.channel.wheel != 0 {
            read_events(self.file.as_raw_fd(), |e| {
                ensure!(
                    (e.type_, e.code) != (0, 3),
                    "Too many wheel turns to record reliably. Try a slower take."
                );
                if e.type_ == REL && e.code < 32 && self.channel.wheel & (1 << e.code) != 0 {
                    turns(
                        matches!(e.code, HWHEEL | HWHEEL_HI),
                        i64::from(e.value),
                        if matches!(e.code, WHEEL_HI | HWHEEL_HI) {
                            120
                        } else {
                            1
                        },
                        (e.time.tv_sec as u32)
                            .wrapping_mul(1000)
                            .wrapping_add((e.time.tv_usec / 1000) as u32),
                    );
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
fn pointer(unit: units::Unit) -> Result<(File, Caps)> {
    let files = selection::matching(unit, |key, rel| {
        advertised(key, BUTTONS[0]) && advertised(rel, 0) && advertised(rel, 1)
    })?;
    unique(files.into_iter().filter(|(_, c, _)| {
        c.key.contains(&BUTTONS[0]) && c.rel.contains(&0) && c.rel.contains(&1)
    }))
}

/// Studio only needs current button bits. Install an empty event mask on
/// this descriptor, never subscribe to wheel or relative movement events.
pub(crate) struct LightingButtons(File);
impl LightingButtons {
    pub(crate) fn open(unit: units::Unit, buttons: &[u8]) -> Result<Self> {
        ensure!(
            !unit.bluetooth && crate::studio::trigger::mouse_model(unit.pid).is_some(),
            NO_MATCH
        );
        let (file, caps) = pointer(unit)?;
        for &button in buttons {
            ensure!(caps.key.contains(&Self::code(button)?), NO_MATCH);
        }
        function::mask(file.as_raw_fd(), 0, &[0])?;
        Ok(Self(file))
    }
    fn code(button: u8) -> Result<u16> {
        let number = button.checked_sub(1).context(NO_MATCH)?;
        BUTTONS.get(usize::from(number)).copied().context(NO_MATCH)
    }
    pub(crate) fn down(&self, buttons: &[u8], state: &mut [bool; 256]) -> Result<()> {
        Self::project(&state_bits(&self.0)?, buttons, state)
    }
    fn project(bits: &Bits, buttons: &[u8], state: &mut [bool; 256]) -> Result<()> {
        for &button in buttons {
            let k = Self::code(button)?;
            state[usize::from(button)] = bits[usize::from(k) / 8] & (1 << (k % 8)) != 0;
        }
        Ok(())
    }
}

/// Read only vertical detents on a separate descriptor while adjusting DPI.
/// No EVIOCGKEY, movement, horizontal events, exclusive grab or replay.
pub(crate) struct VerticalWheel(Input);
impl VerticalWheel {
    pub(crate) fn open(unit: units::Unit) -> Result<Self> {
        ensure!(Sources::eligible(unit, true), NO_MATCH);
        let (file, caps) = pointer(unit)?;
        let wheel = wheel_mask(&caps.rel) & (1 << WHEEL | 1 << WHEEL_HI);
        ensure!(wheel != 0, NO_MATCH);
        Ok(Self(Channel::open(
            file,
            Channel {
                wheel,
                ..Default::default()
            },
        )?))
    }
    pub(crate) fn read(&self) -> Result<i64> {
        let mut delta = 0;
        self.0
            .turns(&mut |_, value, divisor, _| delta += value * (120 / divisor))?;
        Ok(delta)
    }
}

#[derive(Debug)]
pub struct Sampler {
    window: Target,
    keyboards: Vec<Input>,
    mouse: Option<Input>,
}

fn unique(mut candidates: impl Iterator<Item = (File, Caps, bool)>) -> Result<(File, Caps)> {
    let (file, caps, _) = candidates.next().context(NO_MATCH)?;
    ensure!(candidates.next().is_none(), AMBIGUOUS);
    Ok((file, caps))
}

impl Sampler {
    pub fn open(window: &Target, selection: Sources, keys: &[u8], wheel: bool) -> Result<Self> {
        selection.validate(keys, wheel)?;
        ensure!(
            crate::foreground::LINUX_SESSION.wayland && window.focused(),
            "The game window changed."
        );
        let keyboards = if let Some(unit) = selection.keys.filter(|_| !keys.is_empty()) {
            let codes = keys
                .iter()
                .enumerate()
                .map(|(i, &k)| Ok((crate::keycodes::code(k).context(NO_MATCH)?, 1u16 << i)))
                .collect::<Result<Vec<_>>>()?;
            // The boot and extended keyboard reports on the same
            // physical USB input may advertise overlapping keys. Union
            // only the selected state bits. Do not count key events.
            let files = selection::matching(unit, |mask, _| {
                codes.iter().any(|&(k, _)| advertised(mask, k))
            })?;
            ensure!(
                codes
                    .iter()
                    .all(|(k, _)| files.iter().any(|(_, c, _)| c.key.contains(k))),
                NO_MATCH
            );
            files
                .into_iter()
                .map(|(file, caps, _)| {
                    Channel::open(
                        file,
                        Channel {
                            codes: codes
                                .iter()
                                .copied()
                                .filter(|(k, _)| caps.key.contains(k))
                                .collect(),
                            ..Default::default()
                        },
                    )
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let mouse = if let Some(unit) = selection.mouse {
            let (file, caps) = pointer(unit)?;
            let mask = if wheel { wheel_mask(&caps.rel) } else { 0 };
            ensure!(!wheel || mask != 0, NO_MATCH);
            Some(Channel::open(
                file,
                Channel {
                    mouse: true,
                    wheel: mask,
                    ..Default::default()
                },
            )?)
        } else {
            None
        };
        ensure!(window.focused(), "The game window changed.");
        Ok(Self {
            window: window.clone(),
            keyboards,
            mouse,
        })
    }

    pub fn sample(&self, mut turns: impl FnMut(bool, i64, i64)) -> Result<State> {
        self.sample_timed(|horizontal, value, unit, _| turns(horizontal, value, unit))
    }

    /// Read the same selected controls and report the kernel's timestamp
    /// for each enabled wheel turn in wrapping milliseconds.
    pub fn sample_timed(&self, mut turns: impl FnMut(bool, i64, i64, u32)) -> Result<State> {
        ensure!(self.window.focused(), "The game window changed.");
        let mut state = State::default();
        for input in &self.keyboards {
            let sample = input.sample(&mut turns)?;
            state.keys |= sample.keys;
            state.cancel |= sample.cancel;
        }
        if let Some(input) = &self.mouse {
            state.buttons = input.sample(&mut turns)?.buttons;
        }
        ensure!(self.window.focused(), "The game window changed.");
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lighting_projects_only_selected_bits_without_escape_or_movement() {
        let mut bits: Bits = [0; size_of::<Bits>()];
        for k in [ESC, 30, 0x110, 0x111, 0x113, 0x114] {
            bits[usize::from(k) / 8] |= 1 << (k % 8);
        }
        let mut out = [false; 256];
        LightingButtons::project(&bits, &[2, 3, 5], &mut out).unwrap();
        let mut expected = [false; 256];
        expected[2] = true;
        expected[5] = true;
        assert_eq!(out, expected);
        for unsupported in [0, 6, 127, 255] {
            assert!(LightingButtons::project(&bits, &[unsupported], &mut out).is_err());
        }
    }

    #[test]
    fn only_selected_switches_and_requested_wheel_axes_reach_the_take() {
        let channel = Channel {
            codes: vec![(30, 1), (56, 2), (27, 0x8000)],
            ..Default::default()
        };
        let s = channel.sample(|k| [1, 56, 27, 0x111, 34].contains(&k));
        assert!(s.cancel);
        assert_eq!((s.keys, s.buttons), (0x8002, 0));
        let channel = Channel {
            mouse: true,
            ..Default::default()
        };
        let s = channel.sample(|k| [1, 56, 27, 0x111, 0x114].contains(&k));
        assert!(!s.cancel);
        assert_eq!((s.keys, s.buttons), (0, 0x12));
        assert_eq!(wheel_mask(&[0, 1]), 0);
        assert_eq!(
            wheel_mask(&[0, 1, WHEEL, WHEEL_HI, HWHEEL]),
            (1 << WHEEL_HI) | (1 << HWHEEL)
        );
    }

    #[test]
    fn eligible_receiver_roles_come_from_the_pairing_catalog() {
        use crate::pairing::{DOCK_PRO, RECEIVERS};
        for &(pid, _) in RECEIVERS {
            let receiver = units::Unit::new(pid, b"receiver", 1);
            assert!(Sources::receiver(receiver));
            assert!(Sources::eligible(receiver, true), "{pid:04X}");
            assert_eq!(Sources::eligible(receiver, false), pid != DOCK_PRO);
            assert!(!Sources::eligible(units::Unit::paired(pid, b"bt"), true));
        }
        assert!(!Sources::eligible(
            units::Unit::new(0x007e, b"charging dock", 0),
            true
        ));
    }

    #[test]
    fn game_sources_require_an_explicit_matching_usb_device() {
        let keyboard = units::Unit::new(0x0228, b"board", 1);
        let mouse = units::Unit::new(0x00a7, b"mouse", 1);
        let keys = [26];
        let mut s = Sources::default();
        assert!(s.validate(&keys, false).is_err());
        s.keys = Some(keyboard);
        s.validate(&keys, false).unwrap();
        assert!(s.validate(&keys, true).is_err());
        s.mouse = Some(keyboard);
        assert!(s.validate(&[], false).is_err());
        s.mouse = Some(mouse);
        s.validate(&[], true).unwrap();
        s.validate(&keys, true).unwrap();
        assert!(s.validate(&[41], false).is_err());
        assert!(s.validate(&[3; 17], false).is_err());
        s.keys = Some(units::Unit::paired(keyboard.pid, b"bt"));
        assert!(s.validate(&keys, false).is_err());
    }
}
