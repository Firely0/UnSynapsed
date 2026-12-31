//! Settings for local game key rules. A saved pair table never starts
//! playback. The `game_input` module turns these settings into a session.
use crate::{
    catalog::{
        Product,
        onboard::actuation::priority::{Feature, Row, Rule},
    },
    product::{Preference, Profiles, preference_key},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub mod assignments;
pub mod depth;
pub mod interrupt;
pub mod mouse_ports;
pub mod pad;
pub mod pointer;
pub mod response;

pub const PANEL: &str = "Snap Tap";
fn official_section(p: &Product) -> Option<&'static str> {
    if Feature::Tap.available(p.pid) {
        return None;
    }
    ["Customize", "Actuation"].into_iter().find(|tab| {
        crate::panels::for_tab(p.model, tab)
            .iter()
            .any(|f| f.title == PANEL)
    })
}
/// Official model feature metadata is not proof of native protocol support.
pub fn official_snap_tap(p: &Product) -> bool {
    Feature::Tap.available(p.pid) || official_section(p).is_some()
}
/// Host input tools are available independently of model panel metadata.
pub fn software_keyboard(p: &Product) -> bool {
    matches!(p.family, "Keyboard" | "Laptop" | "Keypad")
}
/// Use a focused software pair when this connection has no firmware table.
/// Native capability always wins, including when a native read fails.
pub fn software_snap_tap(p: &Product) -> bool {
    software_keyboard(p) && p.variant != "Shared" && !Feature::Tap.available(p.pid)
}

/// Windows excludes Bluetooth devices from normal HID discovery. Local
/// pairs can be edited but need an identifiable source for playback.
pub fn snap_tap_edit_only(p: &Product) -> bool {
    cfg!(windows)
        && p.bluetooth_address()
        && software_snap_tap(p)
        && !crate::catalog::ble::known(p.pid)
}
/// Compiled support for one Wayland USB endpoint. Active focus and event
/// permissions are still checked separately when a game takes control.
pub fn wayland_usb_game_input(p: &Product) -> bool {
    cfg!(target_os = "linux")
        && !p.bluetooth
        && p.variant != "Shared"
        && (software_snap_tap(p)
            || assignments::linkable(p, p.family == "Mouse")
            || (mouse_ports::model(p) && mouse_ports::wayland(p.pid)))
}
pub fn section(p: &Product) -> Option<&'static str> {
    software_snap_tap(p).then(|| official_section(p).unwrap_or("Customize"))
}
/// Use the same preference lookup for link discovery and playback. A
/// keyboard with no layout can still emit ordinary keys to the focused app.
pub fn active_pairs(p: &Product, prefs: &crate::product::Preferences) -> Option<Pairs> {
    let tab = section(p)?;
    let rule = Pairs::from_fields(
        prefs.get(&field(tab)),
        prefs.get(&preference_key(tab, PANEL, "Enabled")),
    );
    (rule.enabled && !rule.rows.is_empty()).then(|| Pairs::from_rule(&rule))
}
pub fn field(section: &str) -> String {
    preference_key(section, PANEL, "Key pairs")
}
/// Shared host-side preference, independent of the native pair table.
pub fn gaming_only_field() -> String {
    preference_key("Customize", PANEL, "Apply only when Gaming Mode is active")
}
pub fn gaming_only(prefs: &crate::product::Preferences) -> bool {
    matches!(
        prefs.get(&gaming_only_field()),
        Some(Preference::Toggle(true))
    )
}
pub fn pair_key(id: u8) -> bool {
    // Physical letters, the number row, Space, punctuation, arrows and
    // numpad digits. No modifiers, Escape, locks or system shortcuts.
    matches!(id,4..=39|44..=49|51..=56|79..=82|89..=99)
}
pub fn names() -> BTreeMap<u8, &'static str> {
    (4..=99)
        .filter(|&n| pair_key(n))
        .map(|usage| (usage, crate::bindings::key_name(usage)))
        .collect()
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairs(pub Vec<[u8; 2]>);
impl Pairs {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.0.len() <= 4, "Choose up to four key pairs");
        let mut seen = BTreeSet::new();
        for &n in self.0.iter().flatten() {
            ensure!(pair_key(n), "Unsupported local pair key");
            ensure!(seen.insert(n), "Use each key in only one pair");
        }
        Ok(())
    }
    pub fn rule(&self, enabled: bool) -> Rule {
        Rule {
            enabled,
            rows: self
                .0
                .iter()
                .map(|&[first, second]| Row {
                    first,
                    second,
                    mode: 0,
                })
                .collect(),
        }
    }
    pub fn from_rule(r: &Rule) -> Self {
        Self(
            r.rows
                .iter()
                .map(|pair| [pair.first, pair.second])
                .collect(),
        )
    }
    pub fn from_fields(pairs: Option<&Preference>, enabled: Option<&Preference>) -> Rule {
        if let Some(Preference::KeyPairs(pairs)) = pairs {
            pairs.rule(matches!(enabled, Some(Preference::Toggle(true))))
        } else {
            Self(vec![[4, 7]]).rule(matches!(enabled, Some(Preference::Toggle(true))))
        }
    }
}

#[cfg(test)]
mod feature_origin_tests {
    use super::*;

    #[test]
    fn official_snap_tap_is_independent_of_native_backend() {
        for pid in [0x02b3, 0x02b4] {
            let p = &crate::catalog::PRODUCTS[&pid];
            assert!(official_snap_tap(p));
            assert!(software_snap_tap(p));
        }
    }
}
