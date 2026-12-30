//! Older Synapse profiles group audio percentages under the display ID.
//! Use separate keys from both the display and the endpoint controls.
//! These values are for comparison only, with no microphone or mixer edits.

use crate::{
    catalog::levels::Flow,
    product::{Preference, Preferences, Profiles},
};

pub const AUDIO: u16 = 0x524;

fn fields(flow: Flow) -> (&'static str, &'static str) {
    match flow {
        Flow::Capture => (
            "Reference\u{1f}Seiren Emote\u{1f}Microphone on",
            "Reference\u{1f}Seiren Emote\u{1f}Microphone volume",
        ),
        Flow::Playback => (
            "Reference\u{1f}Seiren Emote\u{1f}Playback on",
            "Reference\u{1f}Seiren Emote\u{1f}Playback volume",
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Level {
    pub enabled: bool,
    pub percent: u8,
}

impl Level {
    pub fn save(self, values: &mut Preferences, flow: Flow) {
        let (on, level) = fields(flow);
        values.insert(on.to_owned(), Preference::Toggle(self.enabled));
        values.insert(
            level.to_owned(),
            Preference::Number(i32::from(self.percent)),
        );
    }

    pub fn read(values: &Preferences, flow: Flow) -> Option<Self> {
        let (on, level) = fields(flow);
        match (values.get(on), values.get(level)) {
            (Some(Preference::Toggle(enabled)), Some(Preference::Number(percent @ 0..=100))) => {
                Some(Self {
                    enabled: *enabled,
                    percent: *percent as u8,
                })
            }
            _ => None,
        }
    }
}

pub fn allowed(key: &str, value: &Preference) -> bool {
    [Flow::Playback, Flow::Capture].into_iter().any(|flow| {
        let (on, level) = fields(flow);
        key == on && matches!(value, Preference::Toggle(_))
            || key == level && matches!(value, Preference::Number(0..=100))
    })
}

pub fn levels(set: Option<&Profiles>) -> impl Iterator<Item = (&str, Flow, Level)> {
    set.into_iter().flat_map(|set| {
        set.entries.keys().flat_map(move |name| {
            [Flow::Capture, Flow::Playback]
                .into_iter()
                .filter_map(move |flow| {
                    let level = Level::read(set.preferences.get(name)?, flow)?;
                    Some((name.as_str(), flow, level))
                })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{PRODUCTS, emote::PID, levels},
        product::preference_key,
    };

    #[test]
    fn separate_display_references_never_supply_hardware_or_channel_values() {
        let mut prefs = Preferences::new();
        for flow in [Flow::Playback, Flow::Capture] {
            assert!(levels::binding(&PRODUCTS[&PID], flow).is_none());
            let (on, value) = fields(flow);
            for item in [
                Preference::Number(-1),
                Preference::Number(101),
                Preference::Toggle(true),
            ] {
                assert!(!allowed(value, &item));
            }
            assert!(!allowed(on, &Preference::Number(1)));
            let level = Level {
                enabled: flow == Flow::Playback,
                percent: 83,
            };
            level.save(&mut prefs, flow);
            assert_eq!(Level::read(&prefs, flow), Some(level));
        }
        for pid in [PID, AUDIO] {
            assert!(PRODUCTS[&pid].profile_values(&prefs).next().is_none());
        }
        let legacy = Preferences::from([
            (
                preference_key("Mic", "Microphone", "Enabled"),
                Preference::Toggle(true),
            ),
            (
                preference_key("Mic", "Microphone", "Microphone Volume"),
                Preference::Number(60),
            ),
        ]);
        assert_eq!(Level::read(&legacy, Flow::Capture), None);
    }
}
