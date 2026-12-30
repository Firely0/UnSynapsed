//! Base Station V3 Chroma sensor actions. Only the six action kinds are
//! shared with the local rule book. An imported review cannot contain a
//! command, shortcut, endpoint, path, macro, scene name or rule identifier.
use crate::catalog::levels::Flow;
use crate::model::Light;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FIELD: &str = "Customize\u{1f}Automations\u{1f}Imported actions";
/// A reference into this installation's approved rule book. It must
/// never be accepted from a portable profile, even a local round trip.
pub const BINDING: &str = "Customize\u{1f}Automations\u{1f}Local actions";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Kind {
    Chroma,
    Playback,
    Mic,
    Macro,
    Game,
    Shortcut,
}
impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Chroma,
        Self::Playback,
        Self::Mic,
        Self::Macro,
        Self::Game,
        Self::Shortcut,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Playback => "Playback device",
            Self::Mic => "Microphone",
            Self::Chroma => "Chroma",
            Self::Game => "Launch Linked Games",
            Self::Macro => "Macro",
            Self::Shortcut => "Global Shortcut",
        }
    }
    pub fn flow(self) -> Option<Flow> {
        match self {
            Self::Mic => Some(Flow::Capture),
            Self::Playback => Some(Flow::Playback),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hint {
    Quick(Light),
    /// Pick the local destination, including an advanced Chroma scene.
    Select,
    /// Restore the previous audio endpoint or pause a linked game.
    Restore,
}

pub type Sides = [Option<Hint>; 2];

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review(pub BTreeMap<Kind, Sides>);
impl Review {
    pub fn valid(&self) -> bool {
        !self.0.is_empty()
            && self.0.iter().all(|(&kind, sides)| {
                sides.iter().any(Option::is_some)
                    && sides.iter().enumerate().all(|(side, hint)| match hint {
                        None => true,
                        Some(Hint::Restore) => {
                            side == 1
                                && sides[0] == Some(Hint::Select)
                                && matches!(kind, Kind::Game | Kind::Playback | Kind::Mic)
                        }
                        Some(Hint::Select) => kind != Kind::Game || side == 0,
                        Some(Hint::Quick(l)) => {
                            kind == Kind::Chroma
                                && matches!(l.effect, 0..=4 | 6 | 8 | 10 | 11)
                                && !l.disabled
                                && (l.effect == 0) == (l.level == 0)
                                && l.level <= 100
                                && (1..=3).contains(&l.speed)
                                && (!l.random || l.effect == 2)
                                && l.playback.is_default()
                        }
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::{Preference, preference_key};

    #[test]
    fn stand_preview_is_distinct_from_authority_and_uses_stable_categories() {
        assert_eq!(
            FIELD,
            preference_key("Customize", "Automations", "Imported actions")
        );
        assert_ne!(
            FIELD,
            preference_key("Customize", "Automations", "Local actions")
        );
        assert_eq!(
            serde_json::to_string(&Kind::ALL).unwrap(),
            r#"["Chroma","Playback","Mic","Macro","Game","Shortcut"]"#
        );
        let lift = Some(Hint::Select);
        let restore = Some(Hint::Restore);
        let quick = Some(Hint::Quick(Light::default()));
        assert!(!Review::default().valid());
        for kind in Kind::ALL {
            let valid = |pair| Review([(kind, pair)].into()).valid();
            assert!(!valid([None, None]));
            assert!(valid([lift, None]));
            assert!(!valid([None, restore]));
            assert!(!valid([restore, lift]));
            assert_eq!(
                valid([lift, restore]),
                kind == Kind::Game || kind.flow().is_some()
            );
            assert_eq!(valid([lift, quick]), kind == Kind::Chroma);
            assert_eq!(valid([None, lift]), kind != Kind::Game);
        }
        let review = Review([(Kind::Chroma, [quick, lift]), (Kind::Mic, [lift, restore])].into());
        assert!(review.valid());
        let field = Preference::StandReview(review);
        let saved = serde_json::to_string(&field).unwrap();
        assert_eq!(serde_json::from_str::<Preference>(&saved).unwrap(), field);
    }
}
