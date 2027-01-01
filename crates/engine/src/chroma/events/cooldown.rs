//! WYVRN cooldowns count advances of the playing or idle animation.
//! <https://doc.wyvrn.com/docs/wyvrn-sdk/cpp/#hotkey-cooldown>
//! Keep only the timing of the visible keyboard layers. Counting skips
//! whole loops in constant time and never renders or copies color planes.
use super::{Animation, Events, Kind, Library, PRESET_SHOT, playback::Mode, resume::MAX_PAUSED};
use std::{sync::Arc, time::Instant};

#[derive(Clone)]
struct Layer {
    start: Instant,
    looped: bool,
    clip: Option<Arc<Animation>>,
}
impl Layer {
    fn end(&self) -> Instant {
        self.start + self.clip.as_ref().map_or(PRESET_SHOT, |c| c.duration())
    }

    // Number of advances since frame zero, including loop wraps. A
    // finished one-shot has no further frame until another track plays.
    fn index(&self, now: Instant, looped: bool) -> u128 {
        let elapsed = now.saturating_duration_since(self.start);
        let Some(clip) = &self.clip else {
            return elapsed.as_nanos() * 30 / 1_000_000_000;
        };
        let count = clip.frame_count() as u128;
        let loops = if looped {
            elapsed.as_nanos() / clip.duration().as_nanos()
        } else {
            0
        };
        loops * count
            + clip
                .frame_index_at(elapsed, looped)
                .map_or(count - 1, |i| i as u128)
    }
}

#[derive(Clone)]
pub(super) struct Clock {
    since: Instant,
    layers: Vec<Layer>,
}
impl Clock {
    pub(super) fn new(library: &Library, events: &Events, since: Instant) -> Option<Self> {
        let mut layers = Vec::new();
        let mut cursor = since;
        // Follow the active shot, each continuation and one final
        // repeating layer. Never count a hidden layer's frame changes.
        for _ in 0..MAX_PAUSED + 2 {
            let Some(track) = events.track(library, Kind::Keyboard, cursor) else {
                break;
            };
            let layer = Layer {
                start: track.start_for(Kind::Keyboard),
                looped: track.playback.mode != Mode::Once,
                clip: library.clip(&track.name, Kind::Keyboard).cloned(),
            };
            let looped = layer.looped;
            cursor = layer.end();
            layers.push(layer);
            if looped {
                break;
            }
        }
        (!layers.is_empty()).then_some(Self { since, layers })
    }

    pub(super) fn advances(&self, now: Instant) -> u32 {
        let mut since = self.since;
        let mut count = 0;
        for (i, layer) in self.layers.iter().enumerate() {
            if since > now {
                break;
            }
            // Revealing the next layer counts one keyboard publication.
            count += u128::from(i != 0);
            let until = if layer.looped {
                now
            } else {
                now.min(layer.end())
            };
            count += layer
                .index(until, layer.looped)
                .saturating_sub(layer.index(since, layer.looped));
            since = layer.end();
        }
        u32::try_from(count).unwrap_or(u32::MAX)
    }
}
