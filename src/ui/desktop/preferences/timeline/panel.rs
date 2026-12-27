//! Studio controls for a layer. Leave speed ranges, centers and optional
//! gradients to the engine so the editor follows the same rules as playback.
use super::Kind;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColorMode {
    None,
    Solid,
    Gradient,
}

#[derive(Clone, Copy)]
pub(super) enum ReverseRule {
    Hidden,
    Reverse,
    Counterclockwise,
}

pub(super) struct KindUi {
    pub(super) reverse: ReverseRule,
    pub(super) angle: bool,
    pub(super) width: bool,
    pub(super) split: bool,
    pub(super) timed: bool,
}

// Exhaustive to force a choice of controls when adding a new effect.
pub(super) fn color(kind: Kind, palette: bool) -> ColorMode {
    use Kind::*;
    match kind {
        Static | Reactive => ColorMode::Solid,
        Battery => ColorMode::None,
        Fire | Tidal | Audio if !palette => ColorMode::Solid,
        Spectrum | Wave | Wheel if !palette => ColorMode::None,
        Gradient | Breathing | Ripple | Starlight | Fire | Tidal | Audio | Spectrum | Wave
        | Wheel => ColorMode::Gradient,
    }
}

pub(super) fn spec(kind: Kind) -> KindUi {
    use Kind::*;
    let reverse = match kind {
        Wheel => ReverseRule::Counterclockwise,
        Static | Reactive | Battery | Audio => ReverseRule::Hidden,
        Gradient | Breathing | Spectrum | Wave | Ripple | Starlight | Fire | Tidal => {
            ReverseRule::Reverse
        }
    };
    KindUi {
        reverse,
        angle: matches!(kind, Wave | Fire | Tidal),
        width: matches!(kind, Wave | Ripple),
        split: matches!(kind, Wave | Tidal),
        timed: !matches!(kind, Static | Reactive | Battery | Audio),
    }
}
