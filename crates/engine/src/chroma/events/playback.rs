//! Per-title playback controls for the local RGB renderer.
pub use super::health::HealthBar;
use super::{clip_name, commands::Action, valid_name};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Auto,
    Once,
    Loop,
    Idle,
    Health,
    Stop,
    StopCategory,
    StopAll,
}

impl Mode {
    pub fn is_stop(self) -> bool {
        matches!(self, Self::Stop | Self::StopCategory | Self::StopAll)
    }

    pub fn stops(self, name: &str) -> bool {
        self.is_stop()
            || (self == Self::Auto
                && (name.ends_with("_OFF") || matches!(name, "@ClearHotkeys" | "@Engine_Stop")))
    }

    pub fn resolve(self, name: &str) -> Self {
        if self != Self::Auto {
            return self;
        }
        if name.ends_with("_ON") || matches!(name, "@Engine_Start" | "@LockpickStart") {
            Self::Loop
        } else if name.starts_with("@Idle_") {
            Self::Idle
        } else {
            Self::Once
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    #[default]
    Always,
    Idle,
    Busy,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Playback {
    pub mode: Mode,
    pub when: Condition,
    pub category: String,
    pub priority: u8,
    pub protected: bool,
    pub fade_ms: u16,
    pub resume_previous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<HealthBar>,
}

impl Playback {
    pub(super) fn standard(&self) -> bool {
        self == &Self::default()
    }
}

impl Action {
    pub(super) fn valid(&self) -> bool {
        let settings = &self.playback;
        if !(1..=63).contains(&self.classes)
            || settings.priority > 9
            || settings.fade_ms > 5000
            || (settings.resume_previous && settings.mode != Mode::Once)
            || (!settings.category.is_empty() && !valid_category(&settings.category))
        {
            return false;
        }
        let target = &self.target;
        if let Some(bar) = &settings.health {
            return settings.mode == Mode::Health
                && self.classes == Kind::Keyboard.bit()
                && clip_name(target)
                && !settings.protected
                && settings.fade_ms == 0
                && bar.key_count().is_some_and(|n| bar.lit <= n);
        }
        if settings.mode == Mode::Health {
            return false;
        }
        if settings.mode.stops(target) {
            if settings.priority != 0
                || settings.protected
                || settings.fade_ms != 0
                || !settings.category.is_empty()
            {
                return false;
            }
            return match settings.mode {
                Mode::Auto => super::commands::lighting_name(target),
                Mode::StopAll => target.is_empty(),
                Mode::StopCategory => valid_category(target),
                _ => clip_name(target),
            };
        }
        clip_name(target) && !(settings.protected && settings.mode.resolve(target) == Mode::Idle)
    }
}

fn valid_category(name: &str) -> bool {
    valid_name(name) && name.chars().count() <= 48
}

use super::{Events, Kind, Library, Track, commands::Operation};
use std::time::Instant;

/// The same two layers feed both rendering and the hotkey cooldown clock.
/// Equal priorities preserve the established one-shot, newest loop, idle
/// order. An idle assignment is always the last resort.
pub(super) fn layers<'a>(
    bank: &Library,
    kind: Kind,
    now: Instant,
    shots: &'a [Track],
    loops: &'a [Track],
    idle: &'a [Track],
) -> (Option<&'a Track>, Option<&'a Track>) {
    let visible = |track: &&Track| track.active(bank, kind, now);
    let shot = shots.iter().find(visible);
    let cycle = loops
        .iter()
        .filter(visible)
        .max_by_key(|t| t.playback.priority);
    let shot = shot.filter(|s| cycle.is_none_or(|l| s.playback.priority >= l.playback.priority));
    let base = cycle.or_else(|| idle.iter().find(visible));
    (shot, base)
}

impl Events {
    pub(super) fn held(
        &self,
        bank: &Library,
        kind: Kind,
        now: Instant,
        playback: &Playback,
        name: &str,
    ) -> Option<Operation> {
        let active = self.track(bank, kind, now);
        let busy = active.is_some_and(|t| t.playback.mode != Mode::Idle);
        if matches!(
            (playback.when, busy),
            (Condition::Idle, true) | (Condition::Busy, false)
        ) {
            return Some(Operation::Skipped);
        }
        // Explicit stops, including conventional paired names, must
        // always be able to release a protected layer.
        if playback.mode.stops(name) || playback.mode == Mode::Health {
            // New health values can arrive behind a protected alert.
            // The visible layer remains protected until it ends.
            return None;
        }
        let prior = &active?.playback;
        if prior.protected {
            return Some(Operation::Protected);
        }
        if prior.mode != Mode::Idle
            && playback.mode.resolve(name) != Mode::Idle
            && playback.priority < prior.priority
        {
            return Some(Operation::LowerPriority);
        }
        None
    }

    pub(super) fn stop(
        &mut self,
        bank: &Library,
        now: Instant,
        mask: u8,
        mode: Mode,
        target: &str,
    ) {
        let matched = |track: &Track| match mode {
            Mode::Stop => track.name == target,
            Mode::StopCategory => track.playback.category == target,
            Mode::StopAll => true,
            _ => false,
        };
        for kind in Kind::ALL {
            if mask & kind.bit() != 0 {
                self.remove_shots(bank, kind, now, matched);
            }
        }
        for layer in [&mut self.idle, &mut self.loops] {
            layer.retain_mut(|track| {
                if matched(track) {
                    track.kinds &= !mask;
                }
                track.kinds != 0
            });
        }
        if mask & Kind::Keyboard.bit() != 0 {
            if self.health.as_ref().is_some_and(|bar| match mode {
                Mode::StopAll => true,
                Mode::Stop => bar.source == target,
                Mode::StopCategory => bar.category == target,
                _ => false,
            }) {
                self.health = None;
            }
            self.hotkeys.retain(|_, source| {
                mode != Mode::StopAll && !(mode == Mode::Stop && source == target)
            });
        }
    }
}
