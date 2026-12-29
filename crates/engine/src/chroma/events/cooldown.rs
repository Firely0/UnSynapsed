//! WYVRN cooldowns count advances of the playing or idle animation.
//! https://doc.wyvrn.com/docs/wyvrn-sdk/cpp/#hotkey-cooldown
//! Keep only the timing of the visible keyboard layers. Counting skips
//! whole loops in constant time and never renders or copies color planes.
use super::{Animation, Kind, Library, PRESET_SHOT, Track};
use std::{sync::Arc, time::Instant};

struct Layer {
    start: Instant,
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

pub(super) struct Clock {
    since: Instant,
    shot: Option<Layer>,
    base: Option<Layer>,
}
impl Clock {
    pub(super) fn new<'a>(
        library: &Library,
        mut shots: impl Iterator<Item = &'a Track>,
        mut loops: impl Iterator<Item = &'a Track>,
        since: Instant,
    ) -> Option<Self> {
        let keyboard = |track: &Track| {
            (track.kinds & Kind::Keyboard.bit() != 0).then(|| Layer {
                start: track.start,
                clip: library.clip(&track.name, Kind::Keyboard).cloned(),
            })
        };
        let shot = shots.find_map(keyboard).filter(|s| since < s.end());
        let base = loops.find_map(keyboard);
        (shot.is_some() || base.is_some()).then_some(Self { since, shot, base })
    }

    pub(super) fn advances(&self, now: Instant) -> u32 {
        let mut since = self.since;
        let mut count = 0;
        if let Some(shot) = &self.shot {
            let end = shot.end();
            count = shot
                .index(now.min(end), false)
                .saturating_sub(shot.index(since, false));
            if now >= end && self.base.is_some() {
                // Count just the newly revealed frame. The loop kept
                // moving underneath the shot, but was not visible.
                count += 1;
            }
            since = end;
        }
        if let Some(base) = &self.base
            && now > since
        {
            count += base
                .index(now, true)
                .saturating_sub(base.index(since, true));
        }
        u32::try_from(count).unwrap_or(u32::MAX)
    }
}
