//! Translate public hotkey names into the SDK's 6 x 22 key plane. These are
//! colors only. Never inspect, synthesize or hook keyboard input.
use super::{Library, Track, cooldown::Clock};
use crate::chroma::frame::key_coordinate;
use crate::studio::Rgb;
use std::{sync::Arc, time::Instant};

fn position(name: &str) -> Option<usize> {
    let key = name.trim().to_ascii_uppercase();
    let name = key.as_str();
    let suffix = |prefix: &str| {
        let n = name.strip_prefix(prefix)?;
        if n.len() > 2
            || !n.as_bytes().iter().all(u8::is_ascii_digit)
            || (n.len() > 1 && n.starts_with('0'))
        {
            return None;
        }
        n.parse::<u8>().ok()
    };
    let scan = match name {
        "ESC" => 41,
        "ENTER" => 40,
        "BACKSPACE" => 42,
        "TAB" => 43,
        "SPACE" => 44,
        "CAPSLOCK" => 57,
        "PRINTSCREEN" => 70,
        "SCROLL" => 71,
        "PAUSE" => 72,
        "INSERT" => 73,
        "HOME" => 74,
        "PAGEUP" => 75,
        "DELETE" => 76,
        "END" => 77,
        "PAGEDOWN" => 78,
        "RIGHT" => 79,
        "LEFT" => 80,
        "DOWN" => 81,
        "UP" => 82,
        "NUMLOCK" => 83,
        "NUMPAD_DIVIDE" => 84,
        "NUMPAD_MULTIPLY" => 85,
        "NUMPAD_SUBTRACT" => 86,
        "NUMPAD_ADD" => 87,
        "NUMPAD_ENTER" => 88,
        "NUMPAD_DECIMAL" => 99,
        "LCTRL" => 224,
        "LSHIFT" => 225,
        "LALT" => 226,
        "LWIN" => 227,
        "RCTRL" => 228,
        "RSHIFT" => 229,
        "RALT" => 230,
        "FN" => 231,
        "RMENU" => 101,
        "EUR_1" => 50,
        "EUR_2" => 100,
        _ if name.len() == 1 => match name.as_bytes()[0] {
            c @ b'A'..=b'Z' => 4 + c - b'A',
            c @ b'1'..=b'9' => 30 + c - b'1',
            b'0' => 39,
            _ => return None,
        },
        _ if let Some(n @ 1..=12) = suffix("F") => 57 + n,
        _ if let Some(n @ 1..=5) = suffix("MACRO") => return Some(usize::from(n) * 22),
        _ if let Some(n @ 0..=9) = suffix("NUMPAD") => {
            if n == 0 {
                98
            } else {
                88 + n
            }
        }
        _ if let Some(n @ 1..=11) = suffix("OEM_") => {
            [53, 45, 46, 47, 48, 49, 51, 52, 54, 55, 56][usize::from(n - 1)]
        }
        _ if let Some(n @ 1..=5) = suffix("JPN_") => {
            [0x89, 0x87, 0x8b, 0x8a, 0x88][usize::from(n - 1)]
        }
        _ if let Some(n @ 1..=7) = suffix("KOR_") => {
            [0x89, 50, 100, 0x87, 0x8b, 0x8a, 0x88][usize::from(n - 1)]
        }
        _ => return None,
    };
    key_coordinate(scan).map(|(row, col)| row * 22 + col)
}

struct Highlight {
    source: Arc<str>,
    color: Rgb,
    frames: Option<u32>,
}

#[derive(Default)]
pub(super) struct Hotkeys {
    keys: std::collections::BTreeMap<usize, Highlight>,
    clock: Option<Clock>,
}

impl Hotkeys {
    pub(super) fn advance(&mut self, now: Instant, direct: bool) {
        let count = self
            .clock
            .take()
            .map_or(0, |clock| clock.advances(now))
            .saturating_add(u32::from(direct));
        self.consume(count);
    }

    pub(super) fn consume(&mut self, count: u32) {
        if count != 0 {
            self.keys.retain(|_, key| {
                if let Some(n) = &mut key.frames {
                    *n = n.saturating_sub(count);
                    return *n != 0;
                }
                true
            });
        }
    }

    pub(super) fn follow<'a>(
        &mut self,
        library: &Library,
        shots: impl Iterator<Item = &'a Track>,
        loops: impl Iterator<Item = &'a Track>,
        now: Instant,
    ) {
        if self.keys.values().any(|key| key.frames.is_some()) {
            self.clock = Clock::new(library, shots, loops, now);
        }
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.keys.retain(|_, key| keep(&key.source));
    }

    pub(super) fn set(
        &mut self,
        source: &str,
        names: &str,
        frames: i32,
        color: impl Fn(usize, usize) -> Rgb,
    ) {
        let source = Arc::<str>::from(source);
        let expiry = (frames > 0).then_some(frames as u32);
        for i in names.split(',').filter_map(position) {
            if frames == 0 {
                self.keys.remove(&i);
            } else {
                self.keys.insert(
                    i,
                    Highlight {
                        source: source.clone(),
                        color: color(i / 22, i % 22),
                        frames: expiry,
                    },
                );
            }
        }
    }
    pub(super) fn sample(&self, now: Instant) -> Option<[Option<Rgb>; 132]> {
        if self.keys.is_empty() {
            return None;
        }
        let count = self.clock.as_ref().map_or(0, |clock| clock.advances(now));
        let mut samples = [None; 132];
        let mut visible = false;
        for (&i, key) in &self.keys {
            if key.frames.is_none_or(|n| count < n) {
                samples[i] = Some(key.color);
                visible = true;
            }
        }
        visible.then_some(samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_named_group_maps_inside_the_key_plane() {
        for (group, n) in [
            ("F", 12),
            ("MACRO", 5),
            ("OEM_", 11),
            ("EUR_", 2),
            ("JPN_", 5),
            ("KOR_", 7),
            ("NUMPAD", 9),
        ] {
            let mapped = (1..=n)
                .map(|i| position(&format!("{group}{i}")).unwrap())
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(mapped.len(), n);
            assert!(mapped.last().unwrap() < &132);
            assert_eq!(position(&format!("{group}{}", n + 1)), None);
        }
        for (s, x, y) in [
            (" w ", 3, 2),
            ("numPad0", 19, 5),
            ("JPN_1", 21, 0),
            ("KOR_6", 9, 5),
            ("FN", 12, 5),
            ("MACRO3", 0, 3),
        ] {
            assert_eq!(position(s), Some(y * 22 + x));
        }
        for bad in [
            "", "F0", "1a", "num", "F01", "OEM_999", "¥", "help.exe", "x😀",
        ] {
            assert_eq!(position(bad), None);
        }
    }
}
