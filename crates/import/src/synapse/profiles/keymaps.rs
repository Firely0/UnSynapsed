//! A keypad profile has independent named keymaps. Never combine their
//! assignments or let an inactive map become the selected profile.
use super::{Layers, Product, Value, records::Record, settings::Settings};
use crate::product::{Preference, Profiles, keymaps as maps};

pub(super) struct View<'a> {
    pub record: &'a Record,
    table: Option<std::rc::Rc<Table<'a>>>,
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
        table: Table::parse(product, data).map(std::rc::Rc::new),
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
            table: primary.table.clone(),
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
fn local_route(p: &Product, id: &str) -> Option<crate::catalog::onboard::inputs::Route> {
    use crate::catalog::onboard::inputs::{self, Route};
    let input = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.id == id && b.editable(p))?;
    let route = inputs::route(p, input)?;
    matches!(route, Route::Stick(_) | Route::Keypad(_)).then_some(route)
}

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
        // On the V2 Pro there can also be independent onboard maps. Only
        // form a local bank for a switch we can actually observe locally.
        if product.model == crate::catalog::onboard::joystick::PID
            && !maps.iter().any(|m| {
                m["mappings"].as_array().is_some_and(|rows| {
                    rows.iter().any(|row| {
                        super::catalog_action(row).is_some_and(|a| a["outputType"] == "keymapGroup")
                            && super::input_for(product, row, None).is_some_and(|(layer, id)| {
                                layer == 0 && local_route(product, id).is_some()
                            })
                    })
                })
            })
        {
            return None;
        }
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
    pub(super) fn membership(&self) -> Option<maps::Member> {
        let table = self.table.as_ref()?;
        let id = table.ids.get(self.map?["guid"].as_str()?)?;
        Some(maps::Member {
            bank: table.bank.clone(),
            id: *id,
        })
    }
    pub(super) fn navigation(
        &self,
        p: &Product,
        id: &str,
        row: &Value,
    ) -> Option<crate::product::Assignment> {
        use crate::bindings::keymaps::Action;
        if row["outputType"] != "keymapGroup" || self.map.is_none() {
            return None;
        }
        let route = local_route(p, id)?;
        let table = self.table.as_ref()?;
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

pub(super) struct Prepared<'a> {
    pub view: View<'a>,
    pub layers: Layers,
    pub switches: super::links::Draft,
    pub settings: Settings,
    pub member: Option<maps::Member>,
    pub reuse: Option<String>,
    /// Index retained until the whole bank has been checked and named.
    pub review: Option<usize>,
}

/// A GUID identifies a bank in the source, not permission to overwrite an
/// edited bank on this computer. Match the whole bank or keep a separate copy.
pub(super) fn resolve(
    profiles: &Profiles,
    rows: &mut [Prepared<'_>],
    totals: &mut super::CatalogSummary,
    warnings: &mut Vec<String>,
    mut fields: Option<&mut super::FieldReview>,
    compatible: impl Fn(&str, &Prepared<'_>) -> bool,
) -> anyhow::Result<()> {
    use crate::bindings::keymaps::Action;
    let Some(table) = rows.first().and_then(|row| row.view.table.as_deref()) else {
        return Ok(());
    };
    let base = table.bank.clone();
    let complete = rows.len() == table.ids.len();
    let ids: Vec<_> = rows
        .iter()
        .filter_map(|r| r.member.as_ref().map(|m| m.id))
        .collect();
    for row in &mut *rows {
        let Some(m) = &row.member else { continue };
        row.layers[0].retain(|key, assignment| {
            let Some(action) = Action::from_binding(&assignment.binding) else {
                return true;
            };
            // Missing maps must never turn a cycle into a different sequence.
            if ids.len() > 1
                && (complete || matches!(action, Action::Select(_) | Action::Hold(_)))
                && action.target(m.id, &ids).is_ok()
            {
                return true;
            }
            totals.imported -= 1;
            totals.skipped += 1;
            if let (Some(i), Some(fields)) = (row.review, fields.as_deref_mut()) {
                fields.profiles[i].assignments -= 1;
                fields.profiles[i].skipped += 1;
            }
            warnings.push(format!("{} · skipped button {key}", row.view.name));
            false
        });
    }
    if ids.len() < 2 {
        return Ok(());
    }
    let mut name = base.clone();
    let mut suffix = 2;
    loop {
        let members = maps::members(profiles, &name)?;
        if members.is_empty() {
            break;
        }
        if members.len() == rows.len()
            && rows.iter().all(|r| {
                r.member
                    .as_ref()
                    .and_then(|m| members.get(&m.id))
                    .is_some_and(|n| {
                        profiles.entries.get(n) == Some(&r.layers)
                            && r.settings.matches_map(profiles, n)
                            && compatible(n, r)
                    })
            })
        {
            for row in rows {
                row.reuse = row
                    .member
                    .as_ref()
                    .and_then(|m| members.get(&m.id))
                    .cloned();
            }
            return Ok(());
        }
        name = format!("{base} ({suffix})");
        suffix += 1;
    }
    if name != base {
        warnings.push(format!("Keymaps · {base} → {name}"));
    }
    for row in rows {
        if let Some(mut m) = row.member.take() {
            m.bank.clone_from(&name);
            row.settings
                .local
                .insert(maps::FIELD.into(), Preference::Keymap(m));
        }
    }
    Ok(())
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
    fn stick_banks_keep_shift_hold_and_renames_without_overwriting_an_edited_bank()
    -> anyhow::Result<()> {
        for pid in [0x22b, 0x244, 0x2eb] {
            let p = &PRODUCTS[&pid];
            let root = format!("/account/devices/{pid}/");
            let files = |key: &str| {
                vec![
                    json!({"path":format!("{root}profiles/"),"common":{"itemsMap":{"p":true}}}),
                    doc(
                        &format!("{root}profiles/p"),
                        json!({
                            "guid":"p","name":"Maps","directionMode":2,"activeKeymapId":"a",
                            "keymaps":[
                                {"guid":"a","name":"One","slot":"1","mappings":[
                                    {"inputID":"KEY_UP_DPAD","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_A"}},
                                    {"inputID":"KEY_LEFT_DPAD","outputType":"keymapGroup",
                                     "keymapGroup":{"type":"specificKeymap","guid":"missing"}},
                                    {"inputID":"KEY_UP_DPAD","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_B"}},
                                    {"inputID":"KEY_RIGHT_DPAD","outputType":"keymapGroup",
                                     "keymapGroup":{"type":"specificKeymap","guid":"b","isClutch":true}}
                                ]},
                                {"guid":"b","name":"Two","slot":"2","mappings":[
                                    {"inputID":"KEY_UP_DPAD","outputType":"keyboardGroup","keyboardGroup":{"key":key}}
                                ]}
                            ]
                        }),
                    ),
                    doc(
                        &format!("{root}deviceMetadatas/1"),
                        json!({"activeProfileGuid":"p"}),
                    ),
                ]
            };
            let source = files("KEY_C");
            let (mut lib, _) = convert_buttons(p, &Library::default(), &source, &[])?;
            let set = lib.products.get_mut(&pid).unwrap();
            let layers = &set.entries["Maps"];
            assert_eq!(layers[0]["KEY_UP_DPAD"].binding.value, 4);
            assert_eq!(layers[1]["KEY_UP_DPAD"].binding.value, 5);
            assert_eq!(
                layers[0]["KEY_RIGHT_DPAD"].binding,
                Action::Hold(2).binding()
            );
            assert!(!layers[0].contains_key("KEY_LEFT_DPAD"));
            assert!(set.onboard.is_empty() && set.keymaps.is_empty());
            assert_eq!(keymaps::members(set, "import/p")?[&2], "Maps · Two");
            set.selected = "Maps · Two".into();
            set.copy_active("Other".into(), true);
            set.selected = "Maps".into();
            assert_eq!(convert_buttons(p, &lib, &source, &[])?.0, lib);
            // The earlier bank was renamed locally. A new source profile
            // with that literal label must keep its own switch target.
            let mut mixed = files("KEY_C");
            mixed[0]["common"]["itemsMap"]["q"] = json!(true);
            mixed.push(doc(
                &format!("{root}profiles/q"),
                json!({"guid":"q","name":"Other","directionMode":2,
                    "mappings":[{"inputID":"KEY_UP_DPAD","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_C"}}]}),
            ));
            let (separate, _) = convert_buttons(p, &lib, &mixed, &[])?;
            let set = &separate.products[&pid];
            assert_eq!(keymaps::members(set, "import/p")?[&2], "Other");
            assert_eq!(keymaps::members(set, "import/p (2)")?[&2], "Maps · Two");
            assert!(set.entries.contains_key("Other (2)"));
            assert_eq!(convert_buttons(p, &separate, &mixed, &[])?.0, separate);
            let (rules, warnings, _) = local::playback_rules(p, &lib, true);
            assert!(warnings.is_empty(), "{pid:04X}: {warnings:?}");
            assert_eq!(rules.len(), 8);
            let changed = files("KEY_D");
            let (copy, _) = convert_buttons(p, &lib, &changed, &[])?;
            let set = &copy.products[&pid];
            assert_eq!(keymaps::members(set, "import/p")?[&2], "Other");
            let new = keymaps::members(set, "import/p (2)")?;
            assert_eq!(new.len(), 2);
            assert_eq!(set.entries[&new[&2]][0]["KEY_UP_DPAD"].binding.value, 7);
            assert_eq!(set.entries["Other"][0]["KEY_UP_DPAD"].binding.value, 6);
            assert_eq!(convert_buttons(p, &copy, &changed, &[])?.0, copy);
        }
        Ok(())
    }

    #[test]
    fn changing_only_an_unresolved_switch_keeps_the_original_bank_intact() -> anyhow::Result<()> {
        let pid = 0x244;
        let p = &PRODUCTS[&pid];
        let root = format!("/account/devices/{pid}/");
        let from = |destination: &str| {
            vec![
                json!({"path":format!("{root}profiles/"),"common":{"itemsMap":{"p":true}}}),
                doc(
                    &format!("{root}profiles/p"),
                    json!({
                        "guid":"p","name":"Maps","activeKeymapId":"a","directionMode":1,
                        "keymaps":[
                          {"slot":"1","guid":"a","name":"First","mappings":[
                            {"inputID":"KEY_2","outputType":"keymapGroup","keymapGroup":{"type":"specificKeymap","guid":"b"}}
                          ]},
                          {"slot":"2","guid":"b","name":"Second","mappings":[
                            {"inputID":"KEY_3","outputType":"profileNavigationGroup",
                             "profileNavigationGroup":{"profileNavigationAssignment":"Specific","guid":destination}}
                          ]}
                        ]
                    }),
                ),
                doc(
                    &format!("{root}deviceMetadatas/1"),
                    json!({"activeProfileGuid":"p"}),
                ),
            ]
        };
        let (first, _) = convert_buttons(p, &Library::default(), &from("outside"), &[])?;
        assert_eq!(first.pending_switches.len(), 1);
        assert_eq!(first.pending_switches[0].source.name, "Maps · Second");
        assert_eq!(convert_buttons(p, &first, &from("outside"), &[])?.0, first);
        let (both, _) = convert_buttons(p, &first, &from("new"), &[])?;
        let set = &both.products[&pid];
        assert_eq!(both.pending_switches.len(), 2);
        for (i, (bank, target)) in [("import/p", "outside"), ("import/p (2)", "new")]
            .into_iter()
            .enumerate()
        {
            let members = keymaps::members(set, bank)?;
            assert_eq!(members.len(), 2);
            let hint = &both.pending_switches[i];
            assert_eq!(members[&2], hint.source.name);
            assert_eq!(hint.target.id, target);
            assert!(!set.entries[&members[&2]][0].contains_key("KEY_3"));
        }
        assert_eq!(convert_buttons(p, &both, &from("new"), &[])?.0, both);
        Ok(())
    }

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
