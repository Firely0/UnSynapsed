//! Base Station V3 profiles can include only the automation list, only
//! flattened sensor assignments, or both. Compare their source targets
//! while parsing. Never save identifiers or turn rows into button actions.
use super::{Value, effects, settings::Settings};
use crate::{
    catalog::onboard::local::StandInput,
    model::Light,
    product::{
        Preference,
        stand::{FIELD, Hint, Kind, Review},
    },
};
use std::collections::{BTreeMap, BTreeSet};

mod source;
use source::{Candidate, Mapping};

pub(super) const MODEL: u16 = StandInput::PID;
const MAX_ROWS: usize = 64;

pub(super) fn side(row: &Value) -> Option<usize> {
    match row["inputID"].as_str()? {
        "DKM_M_94" => Some(0),
        "DKM_M_93" => Some(1),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Problem {
    Disabled,
    Missing,
    Unsupported,
    Conflict,
    Limit,
}
impl Problem {
    fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Missing => "Incomplete action",
            Self::Unsupported => "Unsupported",
            Self::Conflict => "Conflicting actions",
            Self::Limit => "Too many actions",
        }
    }
}

type Event = (usize, Kind);
type Entry<'a> = Result<Candidate<'a>, Problem>;

#[derive(Default)]
struct Rows<'a> {
    events: BTreeMap<Event, Entry<'a>>,
    // A stale flattened row cannot revive an explicitly disabled sensor.
    disabled: BTreeSet<Event>,
    other: BTreeSet<(Option<usize>, Problem)>,
}

impl<'a> Rows<'a> {
    fn add(&mut self, event: Event, row: Entry<'a>) {
        if self.disabled.contains(&event) {
            self.events.insert(event, Err(Problem::Conflict));
            return;
        }
        let saved = self.events.entry(event).or_insert(row);
        if *saved != row {
            *saved = Err(Problem::Conflict);
        }
    }

    fn rule(&mut self, rule: &'a Value) {
        let kind = match rule["name"].as_str() {
            Some("chroma") => Kind::Chroma,
            Some("inputDevice") => Kind::Mic,
            Some("outputDevice") => Kind::Playback,
            Some("launchGame") => Kind::Game,
            Some("macro") => Kind::Macro,
            Some("globalShortcut") => Kind::Shortcut,
            name => {
                self.other.insert((
                    None,
                    if name.is_some() {
                        Problem::Unsupported
                    } else {
                        Problem::Missing
                    },
                ));
                return;
            }
        };
        let Some(enabled) = rule["isEnabled"].as_bool() else {
            self.other.insert((None, Problem::Missing));
            return;
        };
        let mut active = false;
        for (side, key) in ["pickUp", "putDown"].into_iter().enumerate() {
            let event = (side, kind);
            let edge = &rule[key];
            // A fresh profile has a disabled Chroma template with two
            // disabled Wave examples. Neither is a configured trigger.
            if edge.is_null() || edge["isEnabled"] == false {
                self.disabled.insert(event);
                if self.events.contains_key(&event) {
                    self.events.insert(event, Err(Problem::Conflict));
                }
                continue;
            }
            active = true;
            let entry = if edge["isEnabled"] != true {
                Err(Problem::Missing)
            } else if !enabled {
                Err(Problem::Disabled)
            } else {
                source::rule(kind, side, edge)
            };
            self.add(event, entry);
        }
        if enabled && !active {
            self.other.insert((None, Problem::Missing));
        }
    }

    fn mapping(&mut self, side: usize, row: &'a Value) {
        let Mapping { kind, entry } = source::mapping(side, row);
        let Some(kind) = kind else {
            self.other
                .insert((Some(side), entry.err().unwrap_or(Problem::Unsupported)));
            return;
        };
        // A global shortcut may flatten to a macro, lighting profile or
        // launch action. Match the actual output on the same edge first.
        if let Ok(next) = entry
            && self.events.iter().any(|(&(i, _), seen)| {
                i == side
                    && seen
                        .as_ref()
                        .is_ok_and(|c| c.target.same_output(next.target))
            })
        {
            return;
        }
        self.add((side, kind), entry);
    }

    fn read(data: &'a Value) -> Self {
        let mut rows = Self::default();
        if let Some(list) = data.get("automation").filter(|v| !v.is_null()) {
            if let Some(list) = list.as_array() {
                if list.len() > MAX_ROWS {
                    return Self::oversized();
                }
                for rule in list {
                    rows.rule(rule);
                }
            } else {
                rows.other.insert((None, Problem::Missing));
            }
        }
        if let Some(list) = data["mappings"].as_array() {
            for (index, (side, row)) in list
                .iter()
                .filter_map(|row| Some((side(row)?, row)))
                .enumerate()
            {
                if index == MAX_ROWS {
                    return Self::oversized();
                }
                rows.mapping(side, row);
            }
        }
        // Restore and game pause have no safe meaning without a pickup
        // destination in the same category.
        for kind in [Kind::Playback, Kind::Mic, Kind::Game] {
            if rows
                .events
                .get(&(1, kind))
                .is_some_and(|e| e.as_ref().is_ok_and(|c| c.hint == Hint::Restore))
                && !matches!(rows.events.get(&(0, kind)), Some(Ok(_)))
            {
                rows.events.insert((1, kind), Err(Problem::Missing));
            }
        }
        rows
    }

    fn oversized() -> Self {
        Self {
            other: [(None, Problem::Limit)].into(),
            ..Default::default()
        }
    }
}

pub(super) fn preview(data: &Value, name: &str, settings: &mut Settings) -> (Vec<String>, usize) {
    let mut review = Review::default();
    let mut notes = Vec::new();
    let mut omitted = 0;
    let mut note = |side: Option<usize>, kind: Option<Kind>, result: Result<&str, Problem>| {
        let event = match side {
            Some(0) => "Lifting a headset",
            Some(_) => "Placing a headset back",
            None => "Automations",
        };
        let label = kind.map_or("Unknown", Kind::label);
        let state = match result {
            Ok(hint) => format!("Preview only · {hint}"),
            Err(reason) => {
                omitted += usize::from(reason != Problem::Disabled);
                reason.label().into()
            }
        };
        notes.push(format!(
            "{name} · Stand action · {event} · {label} · {state}"
        ));
    };
    let rows = Rows::read(data);
    for ((side, kind), result) in rows.events {
        if let Ok(mut c) = result {
            if let Hint::Quick(ref mut light) = c.hint
                && light.effect != 0
                && data["brightness"]["isEnabled"] != false
                && let Some(percent @ 1..=100) = data["brightness"]["value"].as_u64()
            {
                light.level = percent as u8;
            }
            review.0.entry(kind).or_default()[side] = Some(c.hint);
        }
        note(Some(side), Some(kind), result.map(|c| c.label(kind)));
    }
    for (side, reason) in rows.other {
        note(side, None, Err(reason));
    }
    if !review.0.is_empty() {
        debug_assert!(review.valid());
        settings
            .local
            .insert(FIELD.into(), Preference::StandReview(review));
    }
    (notes, omitted)
}

#[cfg(test)]
mod tests;
