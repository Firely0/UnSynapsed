//! A user-reviewed title and event can select lighting on specific
//! canvases. Targets resolve directly to local clips, presets or stops.
//! They never invoke another mapping, a file, or an application.
use super::{Library, playback::Playback, valid_name};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Default,
    Mapping,
    ConfiguredFallback,
    InlineFallback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Play,
    Stop,
    Hotkeys,
    Health,
    Skipped,
    Protected,
    LowerPriority,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Decision {
    pub source: Source,
    pub target: String,
    pub classes: u8,
    pub operation: Operation,
    pub saved_clips: u8,
}

/// The last event for a single registration. Never persisted or returned
/// to another process. Invalid request text is discarded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub event: String,
    pub result: i32,
    pub actions: Vec<Decision>,
    pub unmatched: u8,
}

pub const MAX_MAPPINGS: usize = 128;
pub const MAX_ACTIONS: usize = 8;
pub const MAX_ALIASES: usize = 8;
pub(super) const MAX_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub classes: u8,
    pub target: String,
    #[serde(default, skip_serializing_if = "Playback::standard")]
    pub playback: Playback,
}

impl Default for Action {
    fn default() -> Self {
        Self {
            classes: 63,
            target: String::new(),
            playback: Playback::default(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub title: String,
    pub event: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub actions: Vec<Action>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fallback: String,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            title: String::new(),
            event: String::new(),
            aliases: Vec::new(),
            actions: vec![Action::default()],
            fallback: String::new(),
        }
    }
}

// A matching event may arrive with the explicit lighting suffix. Store
// exactly one spelling and leave haptic-only names out of the RGB table.
pub(super) fn lighting_name(name: &str) -> bool {
    valid_name(name) && !name.ends_with("_Chroma") && !name.ends_with("_Haptic")
}

pub fn valid_mappings(mappings: &[Mapping]) -> bool {
    let mut names = BTreeSet::new();
    mappings.len() <= MAX_MAPPINGS
        && mappings.iter().all(|rule| {
            super::super::control::valid_title(&rule.title)
                && rule.aliases.len() <= MAX_ALIASES
                && (1..=MAX_ACTIONS).contains(&rule.actions.len())
                && std::iter::once(&rule.event)
                    .chain(&rule.aliases)
                    .all(|name| {
                        lighting_name(name)
                            && name != "@ClearHotkeys"
                            && names.insert((&rule.title, name))
                    })
                && rule.actions.iter().all(Action::valid)
                && (rule.fallback.is_empty() || lighting_name(&rule.fallback))
        })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Index {
    pub version: u8,
    pub mappings: Vec<Mapping>,
}

impl Library {
    /// Preview one proposed rule against all six registered canvases.
    /// The isolated event state cannot affect a live registration.
    pub fn preview_mapping(&self, mapping: &Mapping) -> Option<std::sync::Arc<Report>> {
        if !valid_mappings(std::slice::from_ref(mapping)) {
            return None;
        }
        let mut library = self.clone();
        library.mappings = vec![mapping.clone()].into();
        let mut events = super::Events::default();
        events.fire_for(
            &library,
            &mapping.title,
            63,
            &mapping.event,
            std::time::Instant::now(),
        );
        events.last
    }

    pub fn mappings(&self) -> &[Mapping] {
        &self.mappings
    }

    pub fn mapping(&self, title: &str, event: &str) -> Option<&Mapping> {
        self.mappings.iter().find(|m| {
            m.title == title && (m.event == event || m.aliases.iter().any(|a| a == event))
        })
    }
}

#[test]
fn aliases_and_limits_are_validated_before_any_rule_is_installed() {
    let rule = Mapping {
        title: "Game".into(),
        event: "Effect1".into(),
        aliases: vec!["A".into()],
        actions: vec![Action {
            classes: 63,
            target: "@Idle_Blue".into(),
            ..Action::default()
        }],
        fallback: "@Idle_Green".into(),
    };
    let second = |title: &str, name: &str| Mapping {
        title: title.into(),
        event: name.into(),
        aliases: Vec::new(),
        ..rule.clone()
    };
    let accepted = |r| valid_mappings(&[rule.clone(), r]);
    assert!(accepted(second("Game B", "A")));
    assert!(!accepted(second("Game", "A")));
    assert!(!accepted(second("Game", "Effect1")));
    assert!(!accepted(second(&"G".repeat(65), "B")));
    for name in [
        "",
        " Leading",
        "A_Chroma",
        "B_Haptic",
        "@ClearHotkeys",
        "x;fallback=a",
        "../x",
        "A\u{202a}",
    ] {
        assert!(!accepted(second("B", name)), "{name}");
    }
    let check = |edit: fn(&mut Mapping)| {
        let mut bad = rule.clone();
        edit(&mut bad);
        assert!(!valid_mappings(&[bad]));
    };
    check(|r| r.aliases.push("Effect1".into()));
    check(|r| r.aliases = (0..=MAX_ALIASES).map(|i| i.to_string()).collect());
    check(|r| r.actions.resize(MAX_ACTIONS + 1, r.actions[0].clone()));
    check(|r| r.actions[0].classes = 0);
    check(|r| r.actions[0].classes = 64);
    check(|r| r.actions[0].target = "@Heal_Haptic".into());
    check(|r| r.fallback = "x/other".into());
    let mut many: Vec<_> = (0..MAX_MAPPINGS)
        .map(|i| second("G", &i.to_string()))
        .collect();
    assert!(valid_mappings(&many));
    many.push(rule.clone());
    assert!(!valid_mappings(&many));
}
