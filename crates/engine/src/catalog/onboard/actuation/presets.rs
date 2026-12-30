//! Analog V3 switch defaults. A preset is only a source of thresholds.
//! Key assignments, axis mappings, priority rules and lighting stay on the target.
use super::{Key, Link, Product, Rapid, Snapshot, Tuning, keyset, rapid, tx};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    Factory,
    Fps,
    Analog,
    Racing,
    High,
    General,
    Niko,
    Sentinels,
    Keymap(u8),
}

pub(super) fn edition(l: &mut Link, slot: u8) -> Option<u8> {
    if l.pid != 0x02d0 || l.io.paired_receiver().is_some() {
        return None;
    }
    let data = l.request(tx(l, slot).ok()?, 0, 0x86, 3, &[]).ok()?;
    match *data.as_slice() {
        [_, id @ (130 | 131), _] => Some(id),
        _ => None,
    }
}

impl Snapshot {
    pub fn active_keymap(&self) -> Option<u8> {
        self.map.map(|m| m.active)
    }
}

/// Keymap numbers are independent of onboard profile slots. An unnumbered
/// local keypad profile can borrow any bank default by explicit selection.
pub fn sources(p: &Product, live: Option<&Snapshot>, local_map: Option<u8>) -> Vec<Preset> {
    use Preset::*;
    if !rapid(p.pid) || live.is_some_and(|s| s.pid != p.pid) {
        return vec![];
    }
    match p.pid {
        0x02eb => match live.and_then(Snapshot::active_keymap).or(local_map) {
            Some(id @ 1..=8) => vec![Keymap(id)],
            None if live.is_none() => (1..=8).map(Keymap).collect(),
            _ => vec![],
        },
        0x02d8 => vec![Fps, Analog, Racing, General],
        _ => {
            let mut options = vec![Factory, Fps, Analog, Racing, High];
            match live.and_then(|s| s.edition) {
                Some(130) => options.insert(1, Niko),
                Some(131) => options.insert(1, Sentinels),
                _ => {}
            }
            options
        }
    }
}

impl Preset {
    fn switch(self, key: &str) -> Key {
        let wasd = matches!(key, "KEY_W" | "KEY_A" | "KEY_S" | "KEY_D");
        let guarded = matches!(
            key,
            "KEY_CAPS_LOCK"
                | "KEY_INSERT"
                | "KEY_DELETE"
                | "KEY_PAGE_UP"
                | "KEY_HOME"
                | "KEY_END"
                | "KEY_PAGE_DOWN"
        );
        // Press distance and both rapid trigger thresholds in tenths of a mm.
        // All these presets use the standard 0.1 mm release separation.
        let (point, enabled, depth) = match self {
            Self::Factory => (20, true, 4),
            Self::General => (20, false, 4),
            Self::Fps => (if guarded { 20 } else { 12 }, wasd, 3),
            Self::Analog | Self::Racing => (if guarded { 20 } else { 12 }, false, 4),
            Self::High => (if guarded { 20 } else { 8 }, wasd, 3),
            Self::Niko => (
                if guarded || key == "KEY_SPACEBAR" {
                    20
                } else if wasd {
                    12
                } else {
                    15
                },
                wasd,
                3,
            ),
            Self::Sentinels => {
                let press = match key {
                    "KEY_LEFT_SHIFT" | "KEY_W" | "KEY_S" => 4,
                    "KEY_Q" => 10,
                    "KEY_E" => 15,
                    "KEY_F" => 13,
                    "KEY_X" => 25,
                    "KEY_SPACEBAR" => 30,
                    _ if guarded || key == "KEY_V" => 20,
                    _ => 3,
                };
                let active = matches!(key, "KEY_A" | "KEY_D" | "KEY_Q");
                (press, active, if active { 3 } else { 4 })
            }
            Self::Keymap(2) => (12, wasd, 3),
            Self::Keymap(3) => (8, true, 1),
            Self::Keymap(4) => (20, true, 3),
            Self::Keymap(_) => (20, false, 3),
        };
        Key {
            point: Some(point),
            release: None,
            rapid: Some(Rapid {
                enabled,
                up: depth,
                down: depth,
            }),
        }
    }
}

/// The preview and the commit consume the very same patch. Sparse imported
/// profiles never fill a missing switch or change a device-wide setting.
pub fn preview(p: &Product, selected: &BTreeSet<String>, source: Source<'_>) -> Option<Tuning> {
    if !rapid(p.pid) || selected.is_empty() {
        return None;
    }
    let ids = keyset(p).ok()?;
    let mut result = Tuning::default();
    for &name in ids.values().filter(|id| selected.contains(**id)) {
        let value = match source {
            Source::Preset(preset) => preset.switch(name),
            Source::Saved(saved) => match saved.keys.get(name) {
                Some(&key) => key,
                None => continue,
            },
        };
        result.keys.insert(name.to_owned(), value);
    }
    if result.keys.is_empty() {
        return None;
    }
    if result.keys.len() == ids.len() {
        result.continuous = match source {
            Source::Preset(preset) => Some(preset == Preset::Niko),
            Source::Saved(saved) => saved.continuous,
        };
    }
    result.validate(p).ok()?;
    Some(result)
}

#[derive(Clone, Copy)]
pub enum Source<'a> {
    Preset(Preset),
    Saved(&'a Tuning),
}
