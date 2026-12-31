//! Bulk assign the same two control groups offered by the analogue keyboards.
//! Build a complete candidate in memory so a conflict never leaves half a stick.
use super::*;
use crate::{
    game_keys::{
        depth::{Action, Mappings},
        pad::{Control, Destination, Mapping, Port, digital, supported},
    },
    product::defaults,
};
use anyhow::bail;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quick {
    Movement,
    Triggers,
}

impl Quick {
    pub const ALL: [Self; 2] = [Self::Movement, Self::Triggers];

    pub fn keys(self) -> &'static [(&'static str, Control)] {
        use Control::*;
        match self {
            Self::Movement => &[("KEY_W", Lu), ("KEY_A", Ll), ("KEY_S", Ld), ("KEY_D", Lr)],
            Self::Triggers => &[("KEY_Q", Lt), ("KEY_E", Rt)],
        }
    }

    pub fn available(self, p: &Product) -> bool {
        p.pid == p.model
            && !p.bluetooth
            && self.keys().iter().all(|(key, _)| {
                p.layout()
                    .buttons
                    .iter()
                    .any(|b| b.id == *key && Port::Controller.editable(p, b) && !digital(p, b))
            })
    }
    pub fn assigned(self, set: &Profiles) -> bool {
        Mappings::from_set(set).is_some_and(|m| {
            self.keys().iter().all(|(key, c)| {
                m.0.get(*key)
                    .and_then(Action::mapping)
                    .is_some_and(|rule| rule.target == Destination::Controller(*c))
            })
        })
    }
    pub fn set(self, p: &Product, set: &mut Profiles, enabled: bool) -> Result<()> {
        ensure!(
            self.available(p),
            "Quick remapping isn’t available on this layout."
        );
        let mut map = Mappings::from_set(set).cloned().unwrap_or_default();
        for &(key, control) in self.keys() {
            let dest = Destination::Controller(control);
            let name = key.trim_start_matches("KEY_");
            if let Some(old) = map.0.get(key) {
                if old.mapping().is_some_and(|r| r.target == dest) {
                    if !enabled {
                        map.0.remove(key);
                    }
                    continue;
                }
                ensure!(
                    !enabled,
                    "{name} already uses {}. Reassign that key first.",
                    old.title()
                );
            }
            if !enabled {
                continue;
            }
            if let Some(a) = set
                .entries
                .get(&set.selected)
                .and_then(|layers| layers[0].get(key))
            {
                ensure!(
                    defaults::is_original(p, key, false, a),
                    "{name} already uses {}. Reassign that key first.",
                    a.label()
                );
            }
            if let Some((id, _)) = map
                .0
                .iter()
                .find(|(_, rule)| rule.mapping().is_some_and(|m| m.target == dest))
            {
                bail!(
                    "{} is assigned to {}. Reassign that key first.",
                    control.label(),
                    id.trim_start_matches("KEY_")
                );
            }
            map.0
                .insert(key.into(), Action::Pad(Mapping::new(p.model, dest)));
        }
        map.validate(p)?;
        let mut next = set.clone();
        let prefs = next.preferences.entry(next.selected.clone()).or_default();
        map.save(prefs);
        if prefs.is_empty() {
            next.preferences.remove(&next.selected);
        }
        if enabled {
            Config::saved(p, Some(&next))?;
        }
        *set = next;
        Ok(())
    }
}

pub const INPUT_PANEL: &str = "Gamepad Input Customization";
pub fn can_toggle_input(p: &Product) -> bool {
    supported(p.model)
        && crate::panels::for_tab(p.model, "Customize")
            .iter()
            .any(|v| v.title == INPUT_PANEL)
}

/// Passthrough covers the keyboard. Override is an exception to it for
/// the mapped switches and keeps its setting while passthrough is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keyboard {
    pub passthrough: bool,
    pub override_mapped: bool,
}
impl Default for Keyboard {
    fn default() -> Self {
        Self {
            passthrough: true,
            override_mapped: true,
        }
    }
}
impl Keyboard {
    pub const PASS: &str = "Keyboard Input Passthrough";
    pub const OVERRIDE: &str = "Gamepad Override";
    pub fn initial(model: u16) -> Self {
        Self {
            passthrough: true,
            override_mapped: model != 0x02eb,
        }
    }
    /// The first edit can create an initial device profile from any tab.
    pub fn initialize_devices(old: &crate::model::Library, new: &mut crate::model::Library) {
        for (&model, set) in &mut new.products {
            if !Self::initial(model).override_mapped && !old.products.contains_key(&model) {
                for name in set.entries.keys().cloned().collect::<Vec<_>>() {
                    Self::initialize(model, set, &name);
                }
            }
        }
    }
    /// Older profiles stored "on" by omitting the override. Seed only blank
    /// profiles. Copies and renames must preserve that old representation.
    pub fn initialize(model: u16, set: &mut Profiles, name: &str) {
        let defaults = Self::initial(model);
        if !defaults.override_mapped && set.entries.contains_key(name) {
            set.preferences
                .entry(name.to_owned())
                .or_default()
                .entry(preference_key("Customize", INPUT_PANEL, Self::OVERRIDE))
                .or_insert(Preference::Toggle(false));
        }
    }
    pub fn get(profile: &Profiles) -> Self {
        let enabled = |key: &str| {
            !matches!(
                profile
                    .preferences
                    .get(&profile.selected)
                    .and_then(|p| p.get(&preference_key("Customize", INPUT_PANEL, key))),
                Some(Preference::Toggle(false))
            )
        };
        Self {
            passthrough: enabled(Self::PASS),
            override_mapped: enabled(Self::OVERRIDE),
        }
    }
    pub fn save(self, profile: &mut Profiles) {
        let prefs = profile
            .preferences
            .entry(profile.selected.clone())
            .or_default();
        for (key, value) in [
            (Self::PASS, self.passthrough),
            (Self::OVERRIDE, self.override_mapped),
        ] {
            let field = preference_key("Customize", INPUT_PANEL, key);
            if value && key == Self::PASS {
                prefs.remove(&field);
            } else {
                prefs.insert(field, Preference::Toggle(value));
            }
        }
        if prefs.is_empty() {
            profile.preferences.remove(&profile.selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::PRODUCTS, game_keys::pad::Curve};
    #[test]
    fn new_keypad_maps_keep_typing_and_old_implicit_override_survives() {
        use crate::model::Library;
        let model = 0x02eb;
        let mut old = Library::default();
        let set = old.products.entry(model).or_default();
        assert!(Keyboard::get(set).override_mapped);
        set.copy_active("Copied".into(), false);
        let mut same = old.clone();
        Keyboard::initialize_devices(&old, &mut same);
        assert_eq!(old, same);
        let mut first = old.clone();
        first.products.entry(0x02d0).or_default();
        Keyboard::initialize_devices(&Library::default(), &mut first);
        assert!(first.products[&0x02d0].preferences.is_empty());
        let set = first.products.get_mut(&model).unwrap();
        let prefs = Keyboard::get(set);
        assert!(prefs.passthrough && !prefs.override_mapped);
        set.selected = "Default".into();
        assert_eq!(Keyboard::get(set), prefs);
        Keyboard::default().save(set);
        Keyboard::initialize_devices(&Library::default(), &mut first);
        assert!(Keyboard::get(&first.products[&model]).override_mapped);
    }

    #[test]
    fn groups_are_atomic_and_never_reset_an_individual_curve() {
        let p = &PRODUCTS[&719];
        let mut set = Profiles::default();
        let mut initial = Mappings::default();
        let mut left = Mapping::new(p.model, Destination::Controller(Control::Ll));
        left.curve = Curve::preset(p.model, 2);
        initial.0.insert("KEY_A".into(), Action::Pad(left));
        initial.save(set.preferences.entry(set.selected.clone()).or_default());
        Quick::Movement.set(p, &mut set, true).unwrap();
        assert!(Quick::Movement.assigned(&set));
        assert_eq!(
            Mappings::from_set(&set).unwrap().0["KEY_A"].mapping(),
            Some(left)
        );
        Quick::Triggers.set(p, &mut set, true).unwrap();
        assert!(Quick::Triggers.assigned(&set));
        Quick::Movement.set(p, &mut set, false).unwrap();
        assert_eq!(Mappings::from_set(&set).unwrap().0.len(), 2);
        Quick::Triggers.set(p, &mut set, false).unwrap();
        assert!(Mappings::from_set(&set).is_none());
        let mut map = Mappings::default();
        map.0.insert("KEY_G".into(), Action::Pad(left));
        map.save(set.preferences.entry(set.selected.clone()).or_default());
        assert!(Quick::Movement.set(p, &mut set, true).is_err());
        assert_eq!(Mappings::from_set(&set).unwrap().0.len(), 1);
    }
    #[test]
    fn every_available_quick_group_builds_the_exact_sensor_plan() {
        let mut count = 0;
        for p in PRODUCTS.values() {
            let mut set = Profiles::default();
            let mut controls = 0;
            for quick in Quick::ALL {
                if quick.available(p) {
                    quick
                        .set(p, &mut set, true)
                        .unwrap_or_else(|e| panic!("{} {quick:?} {e}", p.name));
                    assert!(quick.assigned(&set));
                    controls += quick.keys().len();
                }
            }
            if controls == 0 {
                continue;
            }
            count += 1;
            let config = Config::saved(p, Some(&set)).unwrap();
            assert_eq!(config.sources().count(), controls);
            Keyboard {
                override_mapped: false,
                ..Default::default()
            }
            .save(&mut set);
            let pass = Config::saved(p, Some(&set)).unwrap();
            assert_eq!(pass.sources().count(), 0);
            assert_ne!(pass, config);
            Keyboard::default().save(&mut set);
            assert_eq!(Config::saved(p, Some(&set)).unwrap(), config);
        }
        assert!(count >= 6);
    }
}
