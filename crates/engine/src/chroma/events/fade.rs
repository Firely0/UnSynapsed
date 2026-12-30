//! Each transition captures at most one plain color plane per device
//! class. It never retains a prior track, another client's frames, model
//! overrides, keyboard highlights, or the rest of a source animation.
use super::{Events, Frame, Kind, Library, Track, playback::Mode};
use std::{sync::Arc, time::Duration};

impl Track {
    pub(super) fn capture(&mut self, bank: &Library, events: &Events) {
        if self.playback.fade_ms == 0 {
            return;
        }
        for kind in Kind::ALL {
            if self.kinds & kind.bit() != 0
                && let Some(previous) = events.track(bank, kind, self.start)
                && let Some(picture) = previous.picture(bank, kind, self.start)
            {
                self.previous.insert(kind, picture);
            }
        }
    }

    pub(super) fn fade(
        &self,
        bank: &Library,
        kind: Kind,
        elapsed: Duration,
        current: Arc<Frame>,
    ) -> Arc<Frame> {
        if self.playback.fade_ms == 0 {
            return current;
        }
        let mut span = Duration::from_millis(self.playback.fade_ms.into());
        if self.playback.mode == Mode::Once {
            span = span.min(self.duration(bank, kind));
        }
        if elapsed >= span {
            return current;
        }
        let Some((rows, cols, data)) = current.plane() else {
            return current;
        };
        let previous = self.previous.get(&kind).and_then(|frame| frame.plane());
        let total = span.as_nanos() as u64;
        let done = elapsed.as_nanos() as u64;
        let blend = |a: u8, b: u8| {
            ((u64::from(a) * (total - done) + u64::from(b) * done + total / 2) / total) as u8
        };
        let colors = data
            .iter()
            .enumerate()
            .map(|(i, rgb)| {
                let old = previous
                    .and_then(|(height, width, pixels)| {
                        // Standard and extended keyboard planes differ by
                        // one cell on each side. Center the shared keys.
                        let y = (i / cols + height / 2).checked_sub(rows / 2)?;
                        let x = (i % cols + width / 2).checked_sub(cols / 2)?;
                        (x < width && y < height).then(|| pixels[y * width + x])
                    })
                    .unwrap_or_default();
                std::array::from_fn(|c| blend(old[c], rgb[c]))
            })
            .collect();
        Frame::from_plane(kind, rows, cols, colors)
            .map(Arc::new)
            .unwrap_or(current)
    }
}
