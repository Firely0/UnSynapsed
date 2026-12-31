//! Keep approval for each kind of shortcut distinct. In particular a
//! device action never authorizes sending input or launching a program.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Kind {
    // The reviewed, expanded program determines the input types.
    // Macro and Timeline use both keyboard and pointer.
    Macro,
    Timeline { text: bool, pointer: bool },
    KeyMacro { text: bool },
    MouseMacro { absolute: bool },
    Commands,
    Scroll,
    Media,
    Productivity,
    Combined,
    Text,
    Mouse,
    Device,
    Launch,
    Record,
    Profile,
    Lighting,
}

pub(super) const KEYBOARD: u32 = 1;
pub(super) const POINTER: u32 = 2;

impl Kind {
    pub(crate) fn timeline(steps: &[crate::bindings::Step]) -> Self {
        use crate::bindings::Step;
        let mut keys = false;
        let mut text = false;
        let mut mouse = false;
        let mut absolute = false;
        // The player has already expanded loops, nested macros, paths,
        // clicks and literal key sequences before calling this function.
        for step in steps {
            match step {
                Step::Down(_) | Step::Up(_) | Step::Media(_) => keys = true,
                Step::Text(_) => text = true,
                Step::Buttons(_) | Step::Wheel(_) | Step::HorizontalWheel(_) => mouse = true,
                Step::Offset(..) | Step::Foreground(..) | Step::Cursor(..) => absolute = true,
                _ => {}
            }
        }
        match (keys || text, mouse || absolute) {
            (true, false) => Self::KeyMacro { text },
            (false, true) => Self::MouseMacro { absolute },
            (true, true) if text || absolute => Self::Timeline {
                text,
                pointer: absolute,
            },
            (true, true) => Self::Macro,
            (false, false) => Self::Commands,
        }
    }
    // XDG RemoteDesktop DeviceType bits. The grant is intersected again
    // with this exact action before a player can use it.
    pub(super) fn input(self) -> u32 {
        match self {
            Self::Media | Self::Productivity | Self::Text | Self::KeyMacro { .. } => KEYBOARD,
            Self::Mouse | Self::Scroll | Self::MouseMacro { .. } => POINTER,
            Self::Macro | Self::Timeline { .. } | Self::Combined => KEYBOARD | POINTER,
            _ => 0,
        }
    }
    pub(crate) fn remote(self) -> bool {
        self.input() != 0
    }

    pub(crate) fn playback(self) -> bool {
        self.remote() || self == Self::Commands
    }
    pub(super) fn windowed(self) -> bool {
        self.playback() && !matches!(self, Self::Media | Self::Productivity) || self == Self::Record
    }

    pub(super) fn text(self) -> bool {
        matches!(
            self,
            Self::Text | Self::Timeline { text: true, .. } | Self::KeyMacro { text: true }
        )
    }
    pub(super) fn pointer(self) -> bool {
        matches!(
            self,
            Self::Timeline { pointer: true, .. } | Self::MouseMacro { absolute: true }
        )
    }

    pub fn accepts(self, key: Chord) -> bool {
        key.valid()
            && (!(self.playback() || self == Self::Record) || key.mods == 0)
            && (self != Self::Media || (58..=68).contains(&key.usage))
            && (self != Self::Productivity || (58..=67).contains(&key.usage))
            && (self != Self::Mouse || (104..=115).contains(&key.usage))
    }

    pub(super) fn primary(self, key: Chord) -> Chord {
        if self == Self::Mouse {
            Chord { mods: 0, ..key }
        } else {
            key
        }
    }

    pub(super) fn id(self, key: Chord) -> String {
        let prefix = match self {
            Self::Macro => return key.label(),
            Self::KeyMacro { text: false } => "key_macro",
            Self::KeyMacro { text: true } => "key_macro_text",
            Self::MouseMacro { absolute: false } => "mouse_macro",
            Self::MouseMacro { absolute: true } => "mouse_macro_positions",
            Self::Commands => "macro_actions",
            Self::Scroll => "horizontal_scroll",
            Self::Timeline {
                text: true,
                pointer: true,
            } => "macro_text_pointer",
            Self::Timeline { text: false, .. } => "macro_pointer",
            Self::Timeline { .. } => "macro_text",
            Self::Media => return format!("media_{}", key.usage),
            Self::Productivity => "productivity",
            Self::Mouse => "mouse6",
            Self::Combined => "combined",
            Self::Text => "text",
            Self::Device => "device",
            Self::Launch => "launch",
            Self::Record => "record",
            Self::Profile => "profile",
            Self::Lighting => "lighting",
        };
        format!("{prefix}_{}_{}", key.mods, key.usage)
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Macro => "macro",
            Self::KeyMacro { text: false } => "keyboard macro",
            Self::KeyMacro { text: true } => "keyboard macro with clipboard",
            Self::MouseMacro { absolute: false } => "mouse macro",
            Self::MouseMacro { absolute: true } => "mouse macro with pointer positions",
            Self::Commands => "device and audio actions",
            Self::Scroll => "horizontal scroll",
            Self::Timeline {
                text: true,
                pointer: true,
            } => "macro with clipboard and pointer positions",
            Self::Timeline { text: false, .. } => "macro with pointer positions",
            Self::Timeline { .. } => "macro with clipboard",
            Self::Media => "multimedia key",
            Self::Productivity => "productivity keyboard shortcut",
            Self::Mouse => "mouse button 6",
            Self::Combined => "key and mouse combination",
            Self::Text => "text shortcut",
            Self::Device => "device shortcut",
            Self::Launch => "launch shortcut",
            Self::Record => "record in game",
            Self::Profile => "profile shortcut",
            Self::Lighting => "lighting shortcut",
        }
    }
}

pub(super) fn expanded(keys: &Routes) -> Result<Routes> {
    let mut expanded = keys.clone();
    for (&key, &kind) in keys {
        if kind == Kind::Mouse {
            for mods in 1..16 {
                ensure!(
                    expanded.insert(Chord { mods, ..key }, kind).is_none(),
                    "Mouse Button 6 needs a free extended function key on Linux or macOS."
                );
            }
        }
    }
    Ok(expanded)
}

pub(super) fn require_all_modifiers(keys: &Routes, bound: &mut BTreeSet<Chord>) {
    for (&key, &kind) in keys {
        if kind == Kind::Mouse
            && key.mods == 0
            && !(0..16).all(|mods| bound.contains(&Chord { mods, ..key }))
        {
            bound.retain(|k| k.usage != key.usage);
        }
    }
}

impl State {
    pub(super) fn accepts_window(&self, original: Option<u64>, now: Option<u64>) -> bool {
        if now.is_some() || original.is_some() {
            self.window_seen.store(true, Ordering::Release);
        }
        // Never downgrade a lost native focus feed to cross-window input.
        match original {
            Some(_) => now == original,
            None => !self.window_seen.load(Ordering::Acquire),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_loss_is_not_a_portal_only_session() {
        let state = State::default();
        assert!(state.accepts_window(None, None));
        assert!(state.accepts_window(Some(4), Some(4)));
        assert!(!state.accepts_window(Some(4), Some(5)));
        assert!(!state.accepts_window(Some(4), None));
        assert!(!state.accepts_window(None, None));
        assert!(!state.accepts_window(None, Some(4)));
    }

    #[test]
    fn mouse_binding_needs_every_approved_modifier_and_cannot_consume_another_link() {
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let mut keys = Routes::from([(key, Kind::Mouse)]);
        let routes = expanded(&keys).unwrap();
        assert_eq!(routes.len(), 16);
        let ids: BTreeSet<_> = routes.iter().map(|(&key, k)| k.id(key)).collect();
        assert_eq!(ids.len(), 16);
        assert!(routes.iter().all(|(&other, k)| k.primary(other) == key));
        let mut bound = routes.keys().copied().collect();
        require_all_modifiers(&routes, &mut bound);
        assert_eq!(bound.len(), 16);
        let ctrl = Chord { mods: 1, ..key };
        bound.remove(&ctrl);
        require_all_modifiers(&routes, &mut bound);
        assert!(bound.is_empty());
        keys.insert(ctrl, Kind::Profile);
        assert!(expanded(&keys).is_err());
    }
}
