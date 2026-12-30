//! A temporary one-shot may pause the layers already playing on any
//! subset of its canvases. Each canvas has its own clip length and clock.
//! Expiry needs no timers. Early stops subtract the unused pause from
//! only the layers that were waiting for that interruption to finish.
use super::{Events, Kind, Library, Track};
use std::time::Instant;

pub(super) const MAX_PAUSED: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct Pause {
    start: Instant,
    ready: Instant,
}

impl Track {
    pub(super) fn start_for(&self, kind: Kind) -> Instant {
        self.paused.get(&kind).map_or(self.start, |p| p.start)
    }

    pub(super) fn ready(&self, kind: Kind) -> Instant {
        self.paused.get(&kind).map_or(self.start, |p| p.ready)
    }

    fn finish(&self, bank: &Library, kind: Kind) -> Instant {
        self.start_for(kind) + self.duration(bank, kind)
    }
}

impl Events {
    pub(super) fn expire(&mut self, bank: &Library, now: Instant) {
        self.shots.retain_mut(|track| {
            for kind in Kind::ALL {
                if track.kinds & kind.bit() != 0 && track.finish(bank, kind) <= now {
                    track.kinds &= !kind.bit();
                }
            }
            track.kinds != 0
        });
    }

    fn tracks_mut(&mut self, kind: Kind) -> impl Iterator<Item = &mut Track> {
        self.shots
            .iter_mut()
            .chain(&mut self.loops)
            .chain(&mut self.idle)
            .filter(move |t| t.kinds & kind.bit() != 0)
    }

    // This only runs on the scratch session. If any canvas is full the
    // caller discards all changes, including earlier actions in the list.
    pub(super) fn begin_shot(&mut self, bank: &Library, track: Track) -> bool {
        let now = track.start;
        for kind in Kind::ALL {
            if track.kinds & kind.bit() == 0 {
                continue;
            }
            if track.playback.resume_previous {
                let depth = self
                    .shots
                    .iter()
                    .filter(|s| s.kinds & kind.bit() != 0)
                    .count();
                if depth > MAX_PAUSED {
                    return false;
                }
                let delay = track.duration(bank, kind);
                for older in self.tracks_mut(kind) {
                    let pause = Pause {
                        start: older.start_for(kind) + delay,
                        ready: older.ready(kind).max(now) + delay,
                    };
                    older.paused.insert(kind, pause);
                }
            } else {
                self.remove_shots(bank, kind, now, |_| true);
            }
        }
        self.shots.push(track);
        true
    }

    pub(super) fn remove_shots(
        &mut self,
        bank: &Library,
        kind: Kind,
        now: Instant,
        matches: impl Fn(&Track) -> bool,
    ) {
        let mut unused = Vec::new();
        self.shots.retain_mut(|track| {
            if track.kinds & kind.bit() != 0 && matches(track) {
                let end = track.finish(bank, kind);
                if track.playback.resume_previous && end > now {
                    unused.push((
                        end,
                        end.saturating_duration_since(track.ready(kind).max(now)),
                    ));
                }
                track.kinds &= !kind.bit();
            }
            track.kinds != 0
        });
        // A deeper suspended shot ends later. Release it first so
        // eligibility for each outer release still uses its original end.
        unused.sort_unstable_by_key(|&(end, _)| std::cmp::Reverse(end));
        for (end, release) in unused {
            for track in self.tracks_mut(kind) {
                if let Some(pause) = track.paused.get_mut(&kind)
                    && pause.ready >= end
                {
                    pause.start -= release;
                    pause.ready -= release;
                }
            }
        }
    }
}
