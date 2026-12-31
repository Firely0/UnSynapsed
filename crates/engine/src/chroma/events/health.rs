//! A user-configured health event updates one ordered set of keys. It
//! samples colors locally and never reads the keyboard or the game.
use super::{
    Address, Events, Frame, Kind, Library, Paint,
    keys::position,
    playback::{Mode, Playback},
};
use crate::studio::Rgb;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthBar {
    pub keys: String,
    pub lit: u8,
}

impl Default for HealthBar {
    fn default() -> Self {
        Self {
            keys: "F1,F2,F3,F4,F5,F6,F7,F8,F9,F10,F11,F12".into(),
            lit: 12,
        }
    }
}

impl HealthBar {
    fn positions(&self) -> Option<Vec<usize>> {
        if self.keys.len() > 256 || self.keys.chars().any(char::is_control) {
            return None;
        }
        let mut cells = Vec::new();
        for name in self.keys.split(',') {
            let index = position(name)?;
            if cells.len() == 22 || cells.contains(&index) {
                return None;
            }
            cells.push(index);
        }
        Some(cells)
    }

    pub fn key_count(&self) -> Option<u8> {
        self.positions().map(|keys| keys.len() as u8)
    }
}

#[derive(Clone)]
pub(super) struct Meter {
    pub(super) origin: String,
    pub(super) source: String,
    pub(super) category: String,
    pub(super) overrides: BTreeSet<Address>,
    priority: u8,
    cells: [Option<Rgb>; 132],
}

impl Meter {
    pub(super) fn new(
        playback: &Playback,
        origin: &str,
        source: &str,
        color: impl Fn(usize, usize) -> Rgb,
    ) -> Option<Self> {
        let bar = playback.health.as_ref()?;
        let mut cells = [None; 132];
        for (n, key) in bar.positions()?.into_iter().enumerate() {
            cells[key] = Some(if n < usize::from(bar.lit) {
                color(key / 22, key % 22)
            } else {
                [0; 3]
            });
        }
        Some(Self {
            origin: origin.to_owned(),
            source: source.to_owned(),
            category: playback.category.clone(),
            overrides: BTreeSet::new(),
            priority: playback.priority,
            cells,
        })
    }
}

impl Events {
    fn meter(&self, bank: &Library, now: Instant) -> Option<&Meter> {
        let meter = self.health.as_ref()?;
        if let Some(track) = self.track(bank, Kind::Keyboard, now) {
            let p = &track.playback;
            if p.protected
                || (p.mode != Mode::Idle && p.priority > meter.priority)
                || (p.mode == Mode::Once && p.priority == meter.priority)
            {
                return None;
            }
        }
        Some(meter)
    }

    // HUD elements do not claim the whole class. Preserve lower-priority
    // backgrounds and keep ordinary hotkeys above the health display.
    pub(super) fn overlay_keys(
        &self,
        bank: &Library,
        now: Instant,
        owner: u64,
        frames: &mut BTreeMap<Address, Paint>,
    ) {
        let meter = self.meter(bank, now);
        let keys = self.hotkeys.sample(now);
        if meter.is_none() && keys.is_none() {
            return;
        }
        let address = Address(Kind::Keyboard, None);
        frames.entry(address).or_insert_with(|| {
            let frame =
                Frame::from_plane(Kind::Keyboard, 6, 22, vec![[0; 3]; 132].into_boxed_slice())
                    .unwrap();
            Paint::new(owner, Arc::new(frame))
        });
        for (address, paint) in frames.iter_mut() {
            if address.0 != Kind::Keyboard {
                continue;
            }
            if let Some(meter) = meter
                && !meter.overrides.contains(address)
                && let Some(frame) = paint.frame.with_keys(&meter.cells)
            {
                paint.overlay(owner, frame);
            }
            if let Some(keys) = &keys
                && let Some(frame) = paint.frame.with_keys(keys)
            {
                paint.overlay(owner, frame);
            }
        }
    }
}
