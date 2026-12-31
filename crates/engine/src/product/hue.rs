//! Named brightness drafts. No bridge, area, light or stream is selected
//! by importing a level. An explicit copy can use it for a stopped area.

use super::{Preference, Preferences, Profiles};

pub const MODEL: u16 = 0x301;
const ENABLED: &str = "Home\u{1f}Global brightness\u{1f}Enabled";
const VALUE: &str = "Home\u{1f}Global brightness\u{1f}Brightness";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Brightness {
    pub enabled: bool,
    pub value: u8,
}

impl Brightness {
    pub fn level(self) -> u8 {
        if self.enabled { self.value } else { 0 }
    }

    pub fn save(self, preferences: &mut Preferences) {
        preferences.insert(ENABLED.into(), Preference::Toggle(self.enabled));
        preferences.insert(VALUE.into(), Preference::Number(i32::from(self.value)));
    }

    pub fn read(preferences: &Preferences) -> Option<Self> {
        match (preferences.get(ENABLED), preferences.get(VALUE)) {
            (Some(Preference::Toggle(enabled)), Some(Preference::Number(value @ 0..=100))) => {
                Some(Self {
                    enabled: *enabled,
                    value: *value as u8,
                })
            }
            _ => None,
        }
    }
}

pub fn allowed(key: &str, value: &Preference) -> bool {
    matches!(
        (key, value),
        (ENABLED, Preference::Toggle(_)) | (VALUE, Preference::Number(0..=100))
    )
}

pub fn levels(set: Option<&Profiles>) -> impl Iterator<Item = (&str, Brightness)> {
    set.into_iter().flat_map(|set| {
        set.entries
            .keys()
            .filter_map(|name| Some((name.as_str(), Brightness::read(set.preferences.get(name)?)?)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_invalid_parts_do_not_supply_a_brightness_default() {
        let mut set = Profiles::default();
        for enabled in [true, false] {
            let level = Brightness { enabled, value: 79 };
            level.save(set.preferences.entry(set.selected.clone()).or_default());
            assert_eq!(
                levels(Some(&set)).next(),
                Some((set.selected.as_str(), level))
            );
            assert_eq!(level.level(), if enabled { 79 } else { 0 });
        }
        let mut foreign = Preferences::default();
        Brightness {
            enabled: true,
            value: 77,
        }
        .save(&mut foreign);
        set.preferences.insert("No such profile".into(), foreign);
        for invalid in [
            Preference::Number(-1),
            Preference::Number(101),
            Preference::Toggle(true),
        ] {
            assert!(!allowed(VALUE, &invalid));
            set.preferences
                .get_mut(&set.selected)
                .unwrap()
                .insert(VALUE.into(), invalid);
            assert_eq!(levels(Some(&set)).count(), 0);
        }
        let prefs = set.preferences.get_mut(&set.selected).unwrap();
        prefs.insert(VALUE.into(), Preference::Number(100));
        prefs.remove(ENABLED);
        assert_eq!(levels(Some(&set)).count(), 0);
        assert_eq!(levels(None).count(), 0);
    }
}
