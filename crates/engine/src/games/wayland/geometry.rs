//! Monitor-local geometry, sampled only on explicit pointer playback or
//! while recording movement in an armed game. A report for another focus
//! interval must never supply coordinates for the current one.
use super::{DESKTOP, Publisher};
use crate::pointer::Geometry;
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_millis(80);
const DEMAND: Duration = Duration::from_millis(350);
pub(super) const INTERVAL: Duration = Duration::from_millis(16);

pub(super) fn sample() -> Option<Geometry> {
    let mut desktop = DESKTOP.lock().ok()?;
    let token = desktop.sample(true, None)?.id?;
    desktop.demand.lock().ok()?.pointer = Some((token, Instant::now()));
    let sample = desktop.updates.as_ref()?.borrow();
    (sample.at?.elapsed() <= FRESH && sample.window.id == Some(token)).then_some(sample.pointer)?
}

impl Publisher {
    pub(super) fn pointer_token(&self) -> Option<u64> {
        let (token, time) = self.demand.lock().ok()?.pointer?;
        (time.elapsed() <= DEMAND && self.tx.borrow().window.id == Some(token)).then_some(token)
    }
}

// Receive only rectangles and a point. Normalize positions against the
// selected output, including displays to the left of the main one.
pub(super) fn bounds([x, y, w, h, wx, wy, ww, wh, px, py]: [i32; 10]) -> Option<Geometry> {
    if ![w, h, ww, wh].iter().all(|v| (1..=131072).contains(v)) {
        return None;
    }
    let g = Geometry {
        origin: [x, y],
        screen: [w, h],
        cursor: [px.checked_sub(x)?, py.checked_sub(y)?],
        window: [wx.checked_sub(x)?, wy.checked_sub(y)?, ww, wh],
    };
    g.offset(0, 0).ok()?;
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_origin_and_invalid_or_offscreen_samples() {
        let sample = [-1920, 100, 1920, 1080, -1800, 200, 900, 700, -1800, 200];
        let g = bounds(sample).unwrap();
        assert_eq!(g.cursor, [120, 100]);
        assert_eq!(g.foreground(0, 0).unwrap(), g.offset(0, 0).unwrap());
        for (field, value) in [(2, 0), (3, i32::MAX), (5, i32::MIN), (8, 10), (9, 99)] {
            let mut invalid = sample;
            invalid[field] = value;
            assert!(bounds(invalid).is_none());
        }
    }
}
