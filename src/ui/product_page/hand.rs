//! Handedness is a device setting. Its read-back changes the physical
//! position of the logical clicks and mirrored side controls. Keep the
//! bindings and their firmware IDs intact on both layers.
use super::{App, Input, Product};
use crate::catalog::{Control, Value};
use crate::product::{Preference, preference_key};

pub(super) fn physical<'a>(left: bool, layout: &'a [Input], key: &'a Input) -> &'a Input {
    if !left {
        return key;
    }
    let counterpart = match key.id.as_str() {
        "LeftClick" => "RightClick",
        "RightClick" => "LeftClick",
        "Button4" => "DKM_M_03",
        "Button5" => "DKM_M_04",
        "DKM_M_03" => "Button4",
        "DKM_M_04" => "Button5",
        _ => return key,
    };
    layout
        .iter()
        .find(|k| k.view == key.view && k.id == counterpart)
        .unwrap_or(key)
}
// Synapse draws the underside switch on the top view. Keep its physical
// location separate from the factory action and from numbered side buttons.
pub(super) fn profile_switch(p: &Product, key: &Input) -> bool {
    p.family == "Mouse" && key.input == "DKM_SB_01"
}
pub(super) fn caption(p: &Product, key: &Input) -> String {
    if profile_switch(p, key) {
        super::tr("Profile switch (underside)").into()
    } else {
        super::input_caption(&key.label)
    }
}

pub(super) fn default_action(p: &Product, key: &Input, shift: bool) -> String {
    // An input name such as "Left side 5" identifies a physical cap.
    // Its factory function can be Forward, Back or Disabled.
    if matches!(
        key.id.as_str(),
        "Button4" | "Button5" | "DKM_M_03" | "DKM_M_04"
    ) && p
        .controls
        .iter()
        .any(|c| matches!(c, Control::Handedness(_)))
        && let Some(binding) = crate::product::defaults::binding(p.model, &key.id, shift)
        && let Ok(data) = binding.encode()
    {
        return super::action_text(&data, |_| super::tr("Macro").into());
    }
    super::input_caption(&key.label)
}
impl App {
    pub(super) fn mouse_left_handed(&self, p: &Product) -> bool {
        if p.family != "Mouse" {
            return false;
        }
        if !self.product.preview
            && self.hardware.selected == Some(p.pid)
            && let Some((_, Ok(Value::Toggle(left)), _)) = self
                .hardware
                .readings
                .iter()
                .find(|(c, _, _)| matches!(c, Control::Handedness(_)))
        {
            return *left;
        }
        let Some(profiles) = self.library.products.get(&p.model) else {
            return false;
        };
        if let Some(Value::Toggle(left)) = profiles
            .settings
            .get(&profiles.selected)
            .and_then(|routes| routes.get(&p.pid))
            .and_then(|values| values.get("Mouse Use"))
        {
            return *left;
        }
        profiles
            .preferences
            .get(&profiles.selected)
            .and_then(|prefs| prefs.get(&preference_key("Customize", "Mouse Use", "Mouse Use")))
            .is_some_and(|v| matches!(v,Preference::Choice(name) if name=="Left-Handed"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::PRODUCTS;
    #[test]
    fn underside_control_is_separate_from_thumb_and_ring_switches() {
        let mut routes = std::collections::BTreeSet::new();
        for p in PRODUCTS.values() {
            for b in &p.layout().buttons {
                if profile_switch(p, b) {
                    assert_eq!(b.view, "Top view");
                    assert_eq!(
                        crate::catalog::buttons::mouse_id(p, &b.input, &b.view),
                        Some(14)
                    );
                    assert_eq!(caption(p, b), "Profile switch (underside)");
                    assert_eq!(default_action(p, b, false), "Cycle up profile");
                    routes.insert(p.pid);
                } else if p.family == "Mouse" {
                    assert_ne!(caption(p, b), "Profile switch (underside)");
                }
            }
        }
        for pid in [0x00a7, 0x00a8, 0x00a9, 0x00e7, 0x00e8] {
            assert!(routes.contains(&pid));
        }
        let p = &PRODUCTS[&0x00a7];
        let thumb = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == "side-2-KEY_1")
            .unwrap();
        assert_eq!(caption(p, thumb), "Side button 1");
        assert_eq!(
            crate::catalog::buttons::physical(p, &thumb.input, &thumb.view),
            Some(80)
        );
    }
    #[test]
    fn mirrored_views_keep_input_ids_and_unpaired_buttons() {
        let mut routes = 0;
        let mut models = std::collections::BTreeSet::new();
        for p in PRODUCTS.values().filter(|p| {
            p.controls
                .iter()
                .any(|c| matches!(c, Control::Handedness(_)))
        }) {
            routes += 1;
            models.insert(p.model);
            assert_ne!(p.variant, "BLE");
            let opts = [(
                preference_key("Customize", "Mouse Use", "Mouse Use"),
                Preference::Choice("Left-Handed".into()),
            )]
            .into();
            assert!(
                p.profile_values(&opts)
                    .any(|(key, v)| key == "Mouse Use" && v == Value::Toggle(true))
            );
            let keys = &p.layout().buttons;
            for key in keys {
                assert_eq!(physical(false, keys, key).id, key.id);
                let other = physical(true, keys, key);
                assert_eq!(key.id, physical(true, keys, other).id);
                if key.id == "LeftClick" {
                    assert_eq!(other.id, "RightClick");
                }
                if key.id == "Button4" {
                    assert_eq!(
                        other.id,
                        if keys.iter().any(|k| k.id == "DKM_M_03") {
                            "DKM_M_03"
                        } else {
                            "Button4"
                        }
                    );
                }
            }
        }
        assert_eq!((routes, models.len()), (13, 10));
    }
}
