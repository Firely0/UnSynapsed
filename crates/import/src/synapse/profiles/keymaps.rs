//! A keypad profile has independent named keymaps. Never combine their
//! assignments or let an inactive map become the selected profile.
use super::{Product, Value, records::Record};

pub(super) struct View<'a> {
    pub record: &'a Record,
    pub map: Option<&'a Value>,
    pub primary: bool,
    pub name: String,
}

pub(super) fn collect<'a>(
    product: &Product,
    record: &'a Record,
    views: &mut Vec<View<'a>>,
    warnings: &mut Vec<String>,
) {
    let data = &record.data;
    let name = data["name"].as_str().expect("validated profile");
    let mut primary = View {
        record,
        name: name.to_owned(),
        map: None,
        primary: true,
    };
    if product.family != "Keypad" || data["keymaps"].is_null() {
        views.push(primary);
        return;
    }
    let Some(maps) = data["keymaps"].as_array().filter(|m| m.len() <= 8) else {
        warnings.push(format!("{name} · unsupported keymap list"));
        views.push(primary);
        return;
    };
    let active = data["activeKeymapId"].as_str().filter(|id| !id.is_empty());
    let mut others = Vec::new();
    for (i, map) in maps.iter().enumerate() {
        let id = map["guid"].as_str().filter(|s| !s.is_empty());
        if id.is_none()
            || maps.iter().filter(|m| m["guid"].as_str() == id).count() != 1
            || !(map["mappings"].is_null() || map["mappings"].is_array())
        {
            warnings.push(format!("{name} · invalid or duplicate keymap {}", i + 1));
            continue;
        }
        if id == active || (active.is_none() && maps.len() == 1) {
            primary.map = Some(map);
            continue;
        }
        // The merge step skips empty slots once it knows whether this
        // map contains any supported assignments or custom stick options.
        let label = map["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains('\0'))
            .map_or_else(|| format!("Keymap {}", i + 1), str::to_owned);
        others.push(View {
            record,
            name: format!("{name} · {label}"),
            map: Some(map),
            primary: false,
        });
    }
    if primary.map.is_none() && !maps.is_empty() {
        warnings.push(format!("{name} · active keymap could not be identified"));
    }
    views.push(primary);
    views.extend(others);
}

#[cfg(test)]
mod tests {
    use super::super::{convert_buttons, fixtures::doc};
    use crate::{
        catalog::{PRODUCTS, onboard::inputs},
        model::Library,
        product::{Preference, preference_key},
    };
    use serde_json::{Value, json};

    fn docs(id: u16, data: Value) -> Vec<Value> {
        let root = format!("/account/devices/{id}/");
        vec![
            json!({"path":format!("{root}profiles/"),"common":{"itemsMap":{"p":true}}}),
            doc(&format!("{root}profiles/p"), data),
            doc(
                &format!("{root}deviceMetadatas/1"),
                json!({"activeProfileGuid":"p"}),
            ),
        ]
    }

    #[test]
    fn keypad_import_keeps_mappings_and_stick_options_with_their_keymap() -> anyhow::Result<()> {
        let p = &PRODUCTS[&0x2eb];
        let data = json!({
            "guid":"p","name":"Gaming","activeKeymapId":"a","directionMode":2,
            "thumbstickOutput":"right","thumbstickOrientation":"normal",
            "bottomDeadzone":{"value":"medium"},
            "keymaps":[
                {"guid":"b","name":"Explore","mappings":[{"inputID":"KEY_UP_DPAD",
                    "outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_B"}}]},
                {"guid":"a","name":"Main","thumbstickOutput":"left","thumbstickOrientation":"rotated",
                    "mappings":[{"inputID":"KEY_UP_DPAD","outputType":"keyboardGroup",
                    "keyboardGroup":{"key":"KEY_A"}}]},
                {"guid":"unused","name":"Default 2","mappings":[],"thumbstickOutput":"right","thumbstickOrientation":"normal"},
                {"guid":"rotated","name":"Lefty","mappings":[],"thumbstickOrientation":"rotated"}
            ]
        });
        let source = docs(p.model, data);
        let (lib, _) = convert_buttons(p, &Library::default(), &source, &[])?;
        let set = &lib.products[&p.model];
        assert_eq!(set.selected, "Gaming");
        assert_eq!(set.entries["Gaming"][0]["KEY_UP_DPAD"].binding.value, 4);
        assert_eq!(
            set.entries["Gaming · Explore"][0]["KEY_UP_DPAD"]
                .binding
                .value,
            5
        );
        assert!(!set.entries.contains_key("Gaming · Default 2"));
        assert_eq!(inputs::stick_preference(p, set), Some(true));
        let field = |name: &str, key: &str| {
            set.preferences[name][&preference_key("Customize", "Thumbstick Mapping", key)].clone()
        };
        assert_eq!(
            field("Gaming", "Stick Assignment"),
            Preference::Choice("Left Stick".into())
        );
        assert_eq!(
            field("Gaming · Explore", "Stick Assignment"),
            Preference::Choice("Right Stick".into())
        );
        assert_eq!(
            field("Gaming · Explore", "Orientation"),
            Preference::Choice("Normal".into())
        );
        assert_eq!(
            field("Gaming · Lefty", "Orientation"),
            Preference::Choice("Rotated".into())
        );
        assert_eq!(
            set.preferences["Gaming"][&preference_key("Customize", "Switch Dead-Zone", "Response")],
            Preference::Choice("Medium".into())
        );
        let (again, _) = convert_buttons(p, &lib, &source, &[])?;
        assert_eq!(again.products[&p.model], *set);
        Ok(())
    }

    #[test]
    fn tartarus_import_preserves_secondary_keys_and_infers_shifted_stick_mode() -> anyhow::Result<()>
    {
        for pid in [0x22b, 0x244] {
            let p = &PRODUCTS[&pid];
            let data = json!({"guid":"p","name":"Maps",
            "keymaps":[{"guid":"only","name":"One","mappings":[
                {"inputID":"KEY_SPACEBAR","outputType":"hyperShiftGroup"},
                {"inputID":"KEY_UP_DPAD","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_A"}},
                {"inputID":"KEY_1","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_B"}},
                {"inputID":"KEY_2","isHyperShift":true,"outputType":"hyperShiftGroup"},
                {"inputID":"ScrollUp","outputType":"hyperShiftGroup"}
            ]}]});
            let (lib, _) = convert_buttons(p, &Library::default(), &docs(pid, data), &[])?;
            let set = &lib.products[&pid];
            let layers = &set.entries[&set.selected];
            assert_eq!(
                layers[0]["KEY_SPACEBAR"].binding.kind,
                crate::bindings::ActionKind::HyperShift
            );
            assert_eq!(layers[1]["KEY_UP_DPAD"].binding.value, 4);
            assert_eq!(layers[1]["KEY_1"].binding.value, 5);
            assert!(!layers[1].contains_key("KEY_2"));
            assert!(!layers[0].contains_key("ScrollUp"));
            assert_eq!(inputs::stick_preference(p, set), Some(true));
        }
        Ok(())
    }

    #[test]
    fn legacy_keypad_mode_overrides_inactive_direction_sets() -> anyhow::Result<()> {
        for pid in [0x22b, 0x244] {
            let p = &PRODUCTS[&pid];
            let data = json!({"guid":"p","name":"Shortcuts","directionMode":1,
                "keymaps":[{"guid":"only","name":"One","mappings":[
                  {"inputID":"KEY_UP_DPAD","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_A"}}]}]});
            let (lib, _) = convert_buttons(p, &Library::default(), &docs(pid, data), &[])?;
            let set = &lib.products[&pid];
            assert_eq!(inputs::stick_preference(p, set), Some(false));
            assert_eq!(set.entries[&set.selected][0].len(), 1);
        }
        Ok(())
    }

    #[test]
    fn ambiguous_maps_and_invalid_values_cannot_set_stick_options() -> anyhow::Result<()> {
        let p = &PRODUCTS[&0x2eb];
        let data = json!({"guid":"p","name":"Travel","directionMode":3,"activeKeymapId":"ab",
           "thumbstickOutput":"unknown","keymaps":[
             {"guid":"ab","name":"First","thumbstickOrientation":"rotated"},
             {"guid":"ab","name":"Second","thumbstickOrientation":"normal"}]});
        let (lib, note) = convert_buttons(p, &Library::default(), &docs(p.model, data), &[])?;
        let prefs = &lib.products[&p.model].preferences["Travel"];
        assert_eq!(prefs.len(), 1);
        assert_eq!(
            prefs[&preference_key("Customize", "Thumbstick Input Mode", "Mode")],
            Preference::Choice("True Analog".into())
        );
        assert!(note.contains("duplicate keymap"));
        Ok(())
    }
}

/// One keymap group is meaningful only within the profile in which its
/// GUIDs were resolved. Never infer a stored number from a display name.
struct Table<'a> {
    ids: std::collections::BTreeMap<&'a str, u8>,
    bank: String,
}
impl<'a> Table<'a> {
    fn parse(product: &Product, data: &'a Value) -> Option<Self> {
        if !crate::product::keymaps::supported(product.model) {
            return None;
        }
        let maps = data["keymaps"]
            .as_array()
            .filter(|list| (2..=8).contains(&list.len()))?;
        let profile = data["guid"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 480 && !s.chars().any(char::is_control))?;
        let mut ids = std::collections::BTreeMap::new();
        for (i, map) in maps.iter().enumerate() {
            let id = match &map["slot"] {
                Value::String(s) => s.parse::<u8>().ok()?,
                Value::Number(n) => u8::try_from(n.as_u64()?).ok()?,
                Value::Null => (i + 1) as u8,
                _ => return None,
            };
            let guid = map["guid"].as_str().filter(|s| !s.is_empty())?;
            if !(1..=8).contains(&id)
                || ids.contains_key(guid)
                || ids.values().any(|v| *v == id)
                || (!map["mappings"].is_null() && !map["mappings"].is_array())
            {
                return None;
            }
            ids.insert(guid, id);
        }
        if !ids.contains_key(data["activeKeymapId"].as_str()?) {
            return None;
        }
        Some(Self {
            ids,
            bank: format!("import/{profile}"),
        })
    }
}

impl View<'_> {
    pub(super) fn membership(&self, p: &Product) -> Option<crate::product::keymaps::Member> {
        let table = Table::parse(p, &self.record.data)?;
        let id = table.ids.get(self.map?["guid"].as_str()?)?;
        Some(crate::product::keymaps::Member {
            bank: table.bank,
            id: *id,
        })
    }
    pub(super) fn navigation(
        &self,
        p: &Product,
        id: &str,
        row: &Value,
    ) -> Option<crate::product::Assignment> {
        use crate::{bindings::keymaps::Action, catalog::onboard::inputs};
        if row["outputType"] != "keymapGroup" || self.map.is_none() {
            return None;
        }
        let input = p.layout().buttons.iter().find(|b| b.id == id)?;
        let route = inputs::route(p, input)?;
        if !matches!(route, inputs::Route::Stick(_) | inputs::Route::Keypad(_)) {
            return None;
        }
        let table = Table::parse(p, &self.record.data)?;
        let field = &row["keymapGroup"];
        let hold = match field.get("isClutch") {
            None => false,
            Some(v) => v.as_bool()?,
        };
        let action = match field["type"].as_str()? {
            "cycleDownKeymap" if !hold => Action::CycleDown,
            "cycleUpKeymap" if !hold => Action::CycleUp,
            "nextKeymap" if !hold => Action::Next,
            "previousKeymap" if !hold => Action::Previous,
            "specificKeymap" => {
                let target = *table.ids.get(field["guid"].as_str()?)?;
                if hold {
                    if route.pulse() {
                        return None;
                    }
                    Action::Hold(target)
                } else {
                    Action::Select(target)
                }
            }
            _ => return None,
        };
        Some(crate::product::Assignment {
            binding: action.binding(),
            name: None,
        })
    }
}

#[cfg(test)]
mod switching_tests {
    use super::super::{convert_buttons, fixtures::doc};
    use crate::{
        bindings::keymaps::Action,
        catalog::{PRODUCTS, onboard::local},
        model::Library,
        product::keymaps,
    };
    use serde_json::json;

    #[test]
    fn imported_maps_resolve_clutches_by_guid_and_preserve_empty_destinations() -> anyhow::Result<()>
    {
        for pid in [0x22b, 0x244] {
            let p = &PRODUCTS[&pid];
            let root = format!("/account/devices/{pid}/");
            let source = vec![
                json!({"path":format!("{root}profiles/"),"common":{"itemsMap":{"p":true}}}),
                doc(
                    &format!("{root}profiles/p"),
                    json!({
                     "guid":"p","name":"Gaming","activeKeymapId":"mage","directionMode":1,
                     "keymaps":[
                       {"slot":"5","guid":"empty","name":"Plain","mappings":[]},
                       {"slot":"2","guid":"mage","name":"Magic","mappings":[
                          {"inputID":"KEY_LEFT_ALT","outputType":"keymapGroup","keymapGroup":{"type":"cycleDownKeymap","isClutch":false}},
                          {"inputID":"KEY_2","outputType":"keymapGroup","keymapGroup":{"type":"specificKeymap","isClutch":true,"guid":"empty"}},
                          {"inputID":"KEY_3","outputType":"keymapGroup","keymapGroup":{"type":"specificKeymap","guid":"other-profile"}}
                       ]}]
                    }),
                ),
                doc(
                    &format!("{root}deviceMetadatas/1"),
                    json!({"activeProfileGuid":"p"}),
                ),
            ];
            let (lib, _) = convert_buttons(p, &Library::default(), &source, &[])?;
            let set = &lib.products[&pid];
            let m = keymaps::member(set, "Gaming").unwrap();
            assert_eq!(m.id, 2);
            assert_eq!(keymaps::members(set, &m.bank)?[&5], "Gaming · Plain");
            let assignments = &set.entries["Gaming"][0];
            assert_eq!(
                assignments["KEY_LEFT_ALT"].binding,
                Action::CycleDown.binding()
            );
            assert_eq!(assignments["KEY_2"].binding, Action::Hold(5).binding());
            assert!(!assignments.contains_key("KEY_3"));
            let eight = crate::catalog::onboard::inputs::stick_preference(p, set).unwrap_or(false);
            let (rules, warnings, _) = local::playback_rules(p, &lib, eight);
            assert_eq!(rules.len(), 2, "{warnings:?}");
            assert_eq!(convert_buttons(p, &lib, &source, &[])?.0, lib);
        }
        Ok(())
    }
}
