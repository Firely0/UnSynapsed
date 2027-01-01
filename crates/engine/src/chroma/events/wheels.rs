//! The WYVRN vehicle reference marks fourteen surfaces as stopping loops.
//! The GenericEvent sample gives each surface a continuous RGB track and
//! most of them a list of other surfaces to interrupt. Group those by side,
//! keeping Mud independent. Only direct, built-in RGB events use this rule.
//! <https://github.com/WyvrnOfficial/hapsSamples/blob/2a8e30facc58cf4993fdc79e0c74fb686ba8a2e3/HapticFolders/GenericEvent/Wyvrn.config#L3108-L4020>
use super::{Events, Frame, Kind, Library, MAX_LOOPS, Pattern, Track, playback::Mode};
use crate::studio::Rgb;
use std::{sync::Arc, time::Instant};

#[derive(Clone, Copy)]
pub(super) struct Wheel {
    color: Rgb,
    right: bool,
    mud: bool,
}

impl Wheel {
    pub(super) fn named(name: &str) -> Option<Self> {
        let (wheel, surface) = name.split_once('_')?;
        let right = match wheel {
            "LeftWheel" => false,
            "RightWheel" => true,
            _ => return None,
        };
        let color = match surface {
            "Asphalt" => [167, 176, 179],
            "Grass" => [31, 197, 7],
            "Gravel" => [175, 152, 122],
            "Ice" => [144, 239, 255],
            "Mud" => [166, 73, 0],
            "Sand" => [244, 199, 82],
            "Snow" => [224, 236, 240],
            "Water" => [0, 88, 254],
            _ => return None,
        };
        Some(Self {
            color,
            right,
            mud: surface == "Mud",
        })
    }

    pub(super) fn edge(self) -> Pattern {
        Pattern::Edge(self.color, self.right)
    }
}

impl Events {
    pub(super) fn start_wheel(&mut self, track: &Track, kinds: u8, wheel: Wheel) -> bool {
        // Games can repeat a surface every frame. Retain the original phase,
        // layer order, pauses and model overrides on every repeated canvas.
        let mut remaining = kinds;
        self.loops.retain_mut(|old| {
            if let Some(other) = old.wheel {
                if old.name == track.name {
                    remaining &= !old.kinds;
                } else if wheel.right == other.right && !wheel.mud && !other.mud {
                    old.kinds &= !kinds;
                }
            }
            old.kinds != 0
        });
        if remaining == 0 {
            return true;
        }
        if self.loops.len() >= MAX_LOOPS {
            return false;
        }
        let mut layer = track.clone();
        layer.kinds = remaining;
        layer.playback.mode = Mode::Loop;
        layer.wheel = Some(wheel);
        self.loops.push(layer);
        true
    }

    pub(in crate::chroma) fn wheel_mask(&self) -> u8 {
        self.loops
            .iter()
            .filter(|t| t.wheel.is_some())
            .fold(0, |mask, t| mask | t.kinds)
    }

    pub(in crate::chroma) fn release_wheels(&mut self, mask: u8, bank: &Library, now: Instant) {
        if self.wheel_mask() & mask == 0 {
            return;
        }
        self.hotkeys.advance(now, false);
        self.loops.retain_mut(|track| {
            if track.wheel.is_some() {
                track.kinds &= !mask;
            }
            track.kinds != 0
        });
        self.follow_keyboard(bank, now);
    }

    pub(super) fn wheel_pair(
        &self,
        track: &Track,
        bank: &Library,
        kind: Kind,
        now: Instant,
    ) -> Option<Arc<Frame>> {
        let wheel = track.wheel?;
        let (other, opposite) = self.loops.iter().rev().find_map(|other| {
            let opposite = other.wheel?;
            (opposite.right != wheel.right && other.active(bank, kind, now))
                .then_some((other, opposite))
        })?;
        let render = |wheel: Wheel, track: &Track| {
            let elapsed = now.saturating_duration_since(track.start_for(kind));
            let t = Pattern::phase(elapsed, true);
            move |x, y| wheel.edge().pixel(x, y, t)
        };
        let first = render(wheel, track);
        let second = render(opposite, other);
        Some(Arc::new(Frame::pattern(kind, |x, y| {
            if x == 0.5 {
                let (a, b) = (first(x, y), second(x, y));
                std::array::from_fn(|i| a[i].midpoint(b[i]))
            } else if (x > 0.5) == wheel.right {
                first(x, y)
            } else {
                second(x, y)
            }
        })))
    }
}
