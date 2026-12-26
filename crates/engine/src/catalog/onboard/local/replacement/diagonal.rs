//! A mechanical 8-way pad closes two switches. Ignore the transient
//! cardinal on entry and exit, but preserve a short, deliberate single tap.
use super::{Result, Sample, Signal};
use std::time::{Duration, Instant};

type Direction = Option<&'static str>;
type SendDirection<'a> = dyn FnMut(Signal, Sample<'static>) -> Result<()> + 'a;
// Two local input polls. This is a host-side coalescing window, not a
// programmable firmware setting. Four-way and analog reports bypass it.
const WINDOW: Duration = Duration::from_millis(6);

#[derive(Default)]
pub(super) struct Filter {
    active: Direction,
    pending: Option<(Instant, &'static str)>,
}
impl Filter {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn emit(&mut self, next: Direction, send: &mut SendDirection<'_>) -> Result<()> {
        if self.active != next {
            send(Signal::Stick, Sample::Dirs([next, None]))?;
            self.active = next;
        }
        Ok(())
    }

    pub fn flush(&mut self, now: Instant, send: &mut SendDirection<'_>) -> Result<()> {
        if let Some((start, key)) = self.pending
            && now.saturating_duration_since(start) >= WINDOW
        {
            self.pending = None;
            self.emit(Some(key), send)?;
        }
        Ok(())
    }

    pub fn dispatch(
        &mut self,
        now: Instant,
        kind: Signal,
        sample: Sample<'static>,
        send: &mut SendDirection<'_>,
    ) -> Result<()> {
        if let (Signal::Stick, Sample::Dirs([dir, None])) = (kind, sample) {
            self.input(now, dir, send)
        } else {
            // A settled direction can be the modifier for this press.
            self.flush(now, send)?;
            send(kind, sample)
        }
    }

    fn input(&mut self, now: Instant, next: Direction, send: &mut SendDirection<'_>) -> Result<()> {
        self.flush(now, send)?;
        if let Some(key) = next.filter(|k| k.ends_with("_DPAD")) {
            if next == self.active {
                self.pending = None;
            } else if self.pending.is_none_or(|(_, candidate)| candidate != key) {
                self.pending = Some((now, key));
            }
            return Ok(());
        }
        let pending = self.pending.take();
        if next.is_none()
            && self.active.is_none()
            && let Some((_, key)) = pending
        {
            self.emit(Some(key), send)?;
        }
        self.emit(next, send)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: Direction = Some("KEY_UP_DPAD");
    const RIGHT: Direction = Some("KEY_RIGHT_DPAD");
    const BOTH: Direction = Some("KEY_UP_RIGHT_ARROW");

    fn play(events: &[(u64, Direction)]) -> Result<Vec<Direction>> {
        let mut filter = Filter::default();
        let mut output = Vec::new();
        let start = Instant::now();
        let mut send = |kind, sample| {
            let (Signal::Stick, Sample::Dirs([direction, None])) = (kind, sample) else {
                panic!("Unexpected input")
            };
            output.push(direction);
            Ok(())
        };
        for &(ms, dir) in events {
            filter.input(start + Duration::from_millis(ms), dir, &mut send)?;
        }
        filter.flush(start + Duration::from_secs(2), &mut send)?;
        Ok(output)
    }

    #[test]
    fn a_settled_direction_precedes_the_next_key_press() -> Result<()> {
        for (ms, expected) in [(4, vec![false, true]), (6, vec![true, false])] {
            let start = Instant::now();
            let mut filter = Filter::default();
            let mut sequence = Vec::new();
            let mut send = |kind, _| {
                sequence.push(matches!(kind, Signal::Stick));
                Ok(())
            };
            filter.dispatch(start, Signal::Stick, Sample::Dirs([UP, None]), &mut send)?;
            filter.dispatch(
                start + Duration::from_millis(ms),
                Signal::Keypad,
                Sample::Button(0, true),
                &mut send,
            )?;
            filter.flush(start + WINDOW, &mut send)?;
            assert_eq!(sequence, expected);
        }
        Ok(())
    }

    #[test]
    fn combined_edges_only_fire_the_diagonal() -> Result<()> {
        for (a, b) in [(UP, RIGHT), (RIGHT, UP)] {
            assert_eq!(
                play(&[(0, a), (3, BOTH), (8, b), (11, None)])?,
                [BOTH, None]
            );
            assert_eq!(play(&[(0, a), (1, BOTH), (2, b), (3, None)])?, [BOTH, None]);
            assert_eq!(
                play(&[(0, a), (10, BOTH), (20, b), (30, None)])?,
                [a, BOTH, b, None]
            );
        }
        Ok(())
    }

    #[test]
    fn keeps_short_taps_and_held_directions_without_repeating() -> Result<()> {
        assert_eq!(
            play(&[(0, UP), (2, None), (4, UP), (6, None)])?,
            [UP, None, UP, None]
        );
        assert_eq!(play(&[(0, RIGHT), (1, RIGHT), (7, RIGHT)])?, [RIGHT]);
        assert_eq!(
            play(&[(0, BOTH), (20, UP), (22, BOTH), (33, None)])?,
            [BOTH, None]
        );
        Ok(())
    }

    #[test]
    fn dry_run_cannot_leak_into_playback() -> Result<()> {
        let mut filter = Filter::default();
        let now = Instant::now();
        let mut nothing = |_, _| panic!("Unexpected direction");
        filter.input(now, UP, &mut nothing)?;
        filter.reset();
        filter.flush(now + WINDOW, &mut nothing)?;
        filter.input(now + WINDOW, None, &mut nothing)
    }
}
