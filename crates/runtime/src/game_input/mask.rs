//! Only include OS shortcuts explicitly selected in the reviewed profile.
use super::*;
use crate::product::Preferences;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(super) struct Block(pub(super) u8);
impl Block {
    pub(super) fn keys(self) -> blocking::Keys {
        blocking::Keys {
            meta: self.0 & 3 != 0,
            menu: self.0 & 4 != 0,
            tab: self.0 & 8 != 0,
            close: self.0 & 16 != 0,
            space: self.0 & 32 != 0,
            ..Default::default()
        }
    }

    fn field(prefs: &Preferences, name: &str) -> Option<bool> {
        ["Gaming Mode", "Gaming mode"]
            .into_iter()
            .find_map(
                |title| match prefs.get(&preference_key("Customize", title, name)) {
                    Some(Preference::Toggle(b)) => Some(*b),
                    _ => None,
                },
            )
    }
    pub(super) fn saved(prefs: &Preferences, enabled: Option<&crate::catalog::Value>) -> Self {
        if matches!(enabled, Some(crate::catalog::Value::Toggle(false)))
            || enabled.is_none() && Self::field(prefs, "Enabled") == Some(false)
        {
            return Self::default();
        }
        Self::configured(prefs)
    }
    /// Read the configured mask only after the saved enable policy is checked.
    fn configured(prefs: &Preferences) -> Self {
        let mut mask = 0;
        for (label, bits) in [
            ("Disable Windows Key", 3),
            ("Disable Menu Key", 4),
            ("Disable Alt + Tab", 8),
            ("Disable Alt + F4", 16),
            ("Disable Alt + Space", 32),
        ] {
            if Self::field(prefs, label) == Some(true) {
                mask |= bits;
            }
        }
        Self(mask)
    }
}

impl Config {
    pub fn blocked_labels(&self) -> Option<String> {
        let blocked = [
            ("Windows", 3),
            ("Menu", 4),
            ("Alt + Tab", 8),
            ("Alt + F4", 16),
            ("Alt + Space", 32),
        ]
        .into_iter()
        .filter_map(|(name, flag)| (self.block.0 & flag != 0).then_some(name))
        .collect::<Vec<_>>();
        (!blocked.is_empty()).then(|| blocked.join("    ·    "))
    }
}
