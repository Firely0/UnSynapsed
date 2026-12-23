//! An explicit editor conversion. Loading, saving or assigning a draft must
//! never silently repair an incomplete click or turn a tap into a hold.
use super::{
    MacroPart::{Hold, Press, Release},
    Sequence, Step, desktop,
};
use Step::*;
use std::time::Duration;

/// Only rising edges in Press, an empty Hold, and falling edges in Release.
/// The normal playback validator separately checks key balance and limits.
pub(super) fn is_chord(steps: &[Step], end: usize) -> bool {
    if !matches!(steps.first(), Some(Part(Press)))
        || !matches!(steps.get(end..), Some([Part(Hold), Part(Release), ..]))
    {
        return false;
    }
    let mut mask = 0;
    for step in &steps[1..end] {
        match *step {
            Down(_) | Delay(_) | RandomDelay(..) => (),
            Buttons(next) if next != mask && next & mask == mask => mask = next,
            _ => return false,
        }
    }
    for step in &steps[end + 2..] {
        match *step {
            Up(_) => (),
            Buttons(next) if next != mask && next & mask == next => mask = next,
            _ => return false,
        }
    }
    true
}

/// Preserve an existing chord's release order. For a press-only draft
/// generate releases in reverse order, including the earlier button masks.
pub fn held_chord(draft: &Sequence) -> Option<Sequence> {
    if !matches!(
        draft.steps.first(),
        Some(Down(_) | Buttons(1..) | MouseEdge(_, true))
    ) {
        return None;
    }
    let mut steps = vec![Part(Press)];
    let mut inverse = Vec::new();
    let mut mask = 0;
    let mut duration = Duration::ZERO;
    let mut release = None;
    for event in &draft.steps {
        let step = match *event {
            MouseEdge(bit, true) if bit.is_power_of_two() && bit <= 16 => Buttons(mask | bit),
            Down(_) | Up(_) | Buttons(_) => event.clone(),
            Delay(ms) => {
                duration += Duration::from_millis(ms.into());
                if duration >= desktop::SESSION_LIMIT {
                    return None;
                }
                event.clone()
            }
            _ => return None,
        };
        if release.is_none() {
            match step {
                Down(k) => inverse.push(Up(k)),
                Buttons(next) if (next & mask) == mask => inverse.push(Buttons(mask)),
                Up(_) | Buttons(_) => {
                    release = Some(steps.len());
                    steps.extend([Part(Hold), Part(Release)]);
                }
                _ => (),
            }
        }
        if let Buttons(next) = step {
            mask = next;
        }
        steps.push(step);
    }
    let end = release.unwrap_or_else(|| {
        let end = steps.len();
        steps.extend([Part(Hold), Part(Release)]);
        steps.extend(inverse.into_iter().rev());
        end
    });
    if !is_chord(&steps, end) {
        return None;
    }
    let held = Sequence {
        name: draft.name.clone(),
        steps,
    };
    desktop::check_draft(&held, &[]).ok()?;
    Some(held)
}
