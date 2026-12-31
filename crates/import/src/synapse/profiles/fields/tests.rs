//! Compare explanations with the actual staged values on synthetic sources.

use super::*;
use fixtures::{doc, example};
use serde_json::json;

fn database(pid: u16, profiles: Vec<Value>) -> Snapshot {
    let root = format!("/account/devices/{pid}/profiles/");
    let mut index = json!({"path":root,"common":{"itemsMap":{}}});
    let mut docs = vec![];
    for profile in profiles {
        let id = profile["guid"].as_str().unwrap();
        index["common"]["itemsMap"][id] = json!(true);
        docs.push(doc(&format!("{root}{id}"), profile));
    }
    docs.push(index);
    fixtures::installed(docs, vec![], vec![])
}

fn review(source: &mut Snapshot, pid: Option<u16>) -> Result<Library> {
    source
        .preview(
            None,
            &Library::default(),
            pid,
            true,
            false,
            &Default::default(),
        )
        .map(|p| p.0)
}

#[test]
fn installed_review_separates_disabled_unknown_and_partial_values_on_each_connection() -> Result<()>
{
    let data = json!({
        "guid":"id", "name":"Laptop mode", "pollingRate":500,
        "pollingRateWireless":125,
        "inGamePollingRate":{"state":0,"wired":1000,"wireless":333},
        "unhandledSetting":"Never show this value",
        "driver/session":"Opaque",
        "sleepModeInSeconds":420,
        "mappings":[{"inputID":"Unknown","outputType":"unknown"}]
    });
    let mut snapshot = database(0xcc, vec![data]);
    let original = snapshot.stores["nodes"].rows.clone();
    let expected = fixtures::convert(&Library::default(), original.as_ref().unwrap(), &[])?.0;
    for pid in [None, Some(0xcc)] {
        let output = review(&mut snapshot, pid)?;
        assert_eq!(expected.products, output.products);
        assert_eq!(snapshot.stores["nodes"].rows, original);
        assert_eq!(snapshot.fields.profiles.len(), 1);
        let row = &snapshot.fields.profiles[0];
        assert_eq!(row.destination.as_deref(), Some("Laptop mode"));
        assert_eq!((row.assignments, row.skipped), (0, 1));
        assert_eq!(
            row.converted,
            [
                "inGamePollingRate.state",
                "inGamePollingRate.wired",
                "pollingRate",
                "pollingRateWireless"
            ]
        );
        assert_eq!(row.unsupported, ["sleepModeInSeconds", "unhandledSetting"]);
        assert_eq!(row.incomplete, ["inGamePollingRate.wireless"]);
        assert_eq!(
            row.inactive,
            [
                "inGamePollingRate.state",
                "inGamePollingRate.wired",
                "inGamePollingRate.wireless"
            ]
        );
        assert_eq!(row.unexamined, 1);
        assert!(!format!("{row:?}").contains("Never show"));
    }
    Ok(())
}

#[test]
fn aliases_off_grid_values_and_disabled_valid_delays_have_distinct_explanations() -> Result<()> {
    let mut snapshot = database(
        0x2d7,
        vec![
            json!({"name":"Timers","guid":"a","powerSaving":{"isEnabled":false,"value":10},"powerSavingValue":2}),
            json!({"name":"Timers","guid":"b","powerSaving":{"isEnabled":true,"value":72},"powerSavingValue":5}),
        ],
    );
    review(&mut snapshot, None)?;
    let rows = &snapshot.fields.profiles;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0].converted,
        ["powerSaving.isEnabled", "powerSaving.value"]
    );
    assert_eq!(
        rows[0].inactive,
        [
            "powerSaving.isEnabled",
            "powerSaving.value",
            "powerSavingValue"
        ]
    );
    assert_eq!(rows[1].incomplete, ["powerSaving.value"]);
    assert_eq!(rows[1].inactive, ["powerSavingValue"]);
    assert_eq!(rows[1].destination.as_deref(), Some("Timers (2)"));
    snapshot.installed.row_mut(0x2d7, 0).unwrap().choice.enabled = false;
    review(&mut snapshot, None)?;
    let rows = &snapshot.fields.profiles;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].destination.as_deref(), Some("Timers"));
    assert_eq!(rows[0].incomplete, ["powerSaving.value"]);
    Ok(())
}

#[test]
fn dedicated_review_does_not_credit_rejected_profiles_or_inherited_defaults() -> Result<()> {
    let mut bad = example();
    bad["name"] = json!("Bad reference");
    let mut good = example();
    good["guid"] = json!("other");
    good["sidePanelMappings"]["12ButtonSide"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    good["smartDimming"] = json!({"isEnabled":false,"value":0});
    good["quickEffects"]["selectedEffectId"] = json!(255);
    good["unsupportedSetting"] = json!(true);
    let mut snapshot = database(WIRED, vec![bad, good]);
    let output = review(&mut snapshot, None)?;
    assert_eq!(output.profiles.len(), 1);
    let rows = &snapshot.fields.profiles;
    assert_eq!(rows.len(), 2);
    assert!(rows[0].destination.is_none() && rows[0].converted.is_empty());
    let second = &rows[1];
    assert_eq!(second.destination.as_deref(), Some("First"));
    assert_eq!((second.assignments, second.skipped), (1, 0));
    assert!(second.converted.iter().any(|s| s == "smartDimming.value"));
    assert!(second.inactive.iter().any(|s| s == "smartDimming.value"));
    assert!(
        second
            .incomplete
            .iter()
            .any(|s| s == "quickEffects.selectedEffectId")
    );
    assert_eq!(second.unsupported, ["unsupportedSetting"]);
    Ok(())
}

#[test]
fn bounded_catalog_review_never_replaces_a_source_or_creates_a_profile() {
    let data = json!({
        "name":"Test","guid":"synthetic","brightness":{"isEnabled":false,"value":45},
        "unknownField":"private","gamingMode":{"isAltTabDisabled":true},
        "powerSaving":{"isEnabled":false,"value":10},
        "switchOffLighting":{"isIdleEnabled":false,"idleMinutes":9}
    });
    let record = records::Record {
        scope: Default::default(),
        data: data.clone(),
        active: false,
    };
    let view = |p: &Product| {
        let mut views = Vec::new();
        keymaps::collect(p, &record, &mut views, &mut Vec::new());
        assert_eq!(views.len(), 1);
        views.pop().unwrap()
    };
    let mut fields = FieldReview::default();
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && can_import(p))
    {
        let row = fields.catalog(p, &view(p), 0, 0).unwrap();
        assert_eq!(row.unexamined, 0, "{:04X}", p.pid);
        assert!(row.unsupported.iter().any(|s| s == "unknownField"));
        assert!(row.destination.is_none());
        assert_eq!(record.data, data);
    }
    assert!(fields.profiles.len() >= 320);
    fields.work = MAX_WORK;
    let p = &PRODUCTS[&0x2d7];
    let row = fields.catalog(p, &view(p), 0, 0).unwrap();
    assert!(row.unexamined > 0 && row.converted.is_empty() && row.unsupported.is_empty());
    assert_eq!(record.data, data);
}

#[test]
fn reviewed_keymaps_follow_the_final_bank_and_imported_assignments() -> Result<()> {
    for pid in [0x22b, 0x244, 0x2eb] {
        let mut snapshot = database(
            pid,
            vec![json!({
                "guid":"p","name":"Maps","directionMode":2,"activeKeymapId":"a",
                "keymaps":[
                    {"guid":"a","name":"One","slot":"1","mappings":[
                        {"inputID":"KEY_UP_DPAD","outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_A"}},
                        {"inputID":"KEY_RIGHT_DPAD","outputType":"keymapGroup","keymapGroup":{"type":"specificKeymap","guid":"b","isClutch":true}},
                        {"inputID":"KEY_LEFT_DPAD","outputType":"keymapGroup","keymapGroup":{"type":"specificKeymap","guid":"gone"}}
                    ]},
                    {"guid":"b","name":"Two","slot":"2","mappings":[]}
                ]
            })],
        );
        let out = review(&mut snapshot, Some(pid))?;
        let profiles = &out.products[&pid];
        let rows = &snapshot.fields.profiles;
        assert_eq!(rows.len(), 2);
        for row in rows {
            let name = row.destination.as_ref().unwrap();
            let layers = &profiles.entries[name];
            assert_eq!(
                row.assignments,
                layers.iter().map(BTreeMap::len).sum::<usize>()
            );
        }
        assert_eq!((rows[0].assignments, rows[0].skipped), (2, 1));
        assert_eq!(rows[1].destination.as_deref(), Some("Maps · Two"));
    }
    Ok(())
}

#[test]
fn radio_only_polling_reports_the_winning_field_even_when_the_rates_match() -> Result<()> {
    use crate::catalog::Value as Setting;
    let mut models = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && p.variant == "Main" && p.mouse_receiver() && can_import(p))
    {
        let mut source = database(
            p.pid,
            vec![
                json!({"guid":"a","name":"Equal","pollingRate":1000,"pollingRateWireless":1000}),
                json!({"guid":"b","name":"Different","pollingRate":500,"pollingRateWireless":1000}),
                json!({"guid":"c","name":"Legacy","pollingRate":1000}),
            ],
        );
        let output = review(&mut source, None)?;
        let rows = &source.fields.profiles;
        assert_eq!(rows.len(), 3);
        for row in rows {
            let saved = &output.products[&p.model].settings[&row.name];
            assert_eq!(saved[&p.pid]["Polling"], Setting::Polling(1000));
            assert!(row.unsupported.is_empty(), "{:04X} {row:?}", p.pid);
            if row.name == "Legacy" {
                assert_eq!(row.converted, ["pollingRate"]);
                assert!(row.inactive.is_empty());
            } else {
                assert_eq!(row.converted, ["pollingRateWireless"]);
                assert_eq!(row.inactive, ["pollingRate"]);
            }
        }
        models += 1;
    }
    assert!(models >= 12);
    Ok(())
}

#[test]
fn atheris_review_separates_two_equal_fallbacks_from_invalid_values() -> Result<()> {
    let mut source = database(
        0x62,
        vec![
            json!({"guid":"a","name":"Equal","lowBatteryEffects":7,"lowPowerMode":7,
                "pollingRate":500,"pollingRateWireless":500}),
            json!({"guid":"b","name":"Malformed","lowBatteryEffects":7,
                "pollingRate":500,"pollingRateWireless":"bad"}),
        ],
    );
    review(&mut source, None)?;
    let rows = &source.fields.profiles;
    assert_eq!(
        rows[0].converted,
        ["lowBatteryEffects", "pollingRateWireless"]
    );
    assert_eq!(rows[0].inactive, ["lowPowerMode", "pollingRate"]);
    assert_eq!(rows[1].converted, ["lowBatteryEffects"]);
    assert_eq!(rows[1].incomplete, ["pollingRateWireless"]);
    assert_eq!(rows[1].inactive, ["pollingRate"]);
    Ok(())
}

#[test]
fn equal_older_timeout_does_not_hide_the_value_that_wins() -> Result<()> {
    let mut snapshot = database(
        0x2d7,
        vec![json!({
            "guid":"timer", "name":"Timer", "powerSaving":{"value":10}, "powerSavingValue":10
        })],
    );
    review(&mut snapshot, None)?;
    let row = &snapshot.fields.profiles[0];
    assert_eq!(row.converted, ["powerSaving.value"]);
    assert_eq!(row.inactive, ["powerSavingValue"]);
    Ok(())
}

#[test]
fn hue_import_requires_confirmed_global_levels_and_never_copies_a_bridge() -> Result<()> {
    use crate::product::hue::{Brightness, MODEL, levels};
    let source = |id: &str, mode: Value, on: Value, value: Value| {
        json!({
            "name":"Room", "guid":id,"brightness":{"isGlobalBrightness":mode,"isEnabled":on,"value":value},
            "hueInfo":{"bridge":"Private address","pairing":"Private token"},
            "globals":[{"id":3,"brightness":{"value":83}}],
            "quickEffects":{"selectedEffectId":3,"isGlobalQuickEffect":true},
        })
    };
    let mut rows = vec![
        source("a", json!(true), json!(true), json!(78)),
        source("b", json!(true), json!(false), json!(62)),
        source("c", json!(false), json!(true), json!(78)),
        source("d", Value::Null, json!(true), json!(78)),
        source("e", json!(true), json!(0), json!(78)),
    ];
    for (i, value) in [json!(-1), json!(101), json!("90"), json!(40.9), Value::Null]
        .into_iter()
        .enumerate()
    {
        rows.push(source(&format!("bad{i}"), json!(true), json!(true), value));
    }
    let mut snapshot = database(MODEL, rows);
    let library = review(&mut snapshot, Some(MODEL))?;
    let set = &library.products[&MODEL];
    assert_eq!(
        levels(Some(set)).collect::<Vec<_>>(),
        [
            (
                "Room",
                Brightness {
                    enabled: true,
                    value: 78
                }
            ),
            (
                "Room (2)",
                Brightness {
                    enabled: false,
                    value: 62
                }
            ),
        ]
    );
    assert_eq!(set.preferences.len(), 2);
    assert!(set.preferences.values().all(|values| values.len() == 2));
    assert!(set.settings.is_empty() && set.onboard.is_empty() && library.macros.is_empty());
    let text = serde_json::to_string(&library)?;
    assert!(!text.contains("Private") && !text.contains("globals"));
    let profiles = &snapshot.fields.profiles;
    assert_eq!(
        profiles.iter().filter(|r| r.destination.is_some()).count(),
        2
    );
    assert!(
        profiles
            .iter()
            .find(|r| r.converted.is_empty() && r.incomplete.is_empty())
            .is_some_and(|r| r
                .unsupported
                .iter()
                .any(|k| k == "brightness.isGlobalBrightness"))
    );
    assert!(profiles.iter().filter(|r| !r.incomplete.is_empty()).count() >= 7);
    Ok(())
}

#[test]
fn emote_references_keep_independent_pairs_out_of_both_hardware_paths() -> Result<()> {
    use crate::catalog::{
        emote::{
            PID,
            reference::{AUDIO, Level, levels},
        },
        levels::Flow,
    };
    let first = json!({
        "guid":"a","name":"Night",
        "micVolume":{"isEnabled":false,"value":38},
        "volume":{"isEnabled":true,"value":78},
        "audioEndpoint":"Private channel"
    });
    let mut rows = vec![first.clone()];
    for (id, v) in [json!(null), json!("50"), json!(-1), json!(110), json!(13.5)]
        .into_iter()
        .enumerate()
    {
        let mut invalid = first.clone();
        invalid["guid"] = json!(format!("z{id}"));
        invalid["name"] = json!(format!("Part {id}"));
        invalid["micVolume"]["value"] = v;
        rows.push(invalid);
    }
    rows.push(json!({"guid":"b","name":"Incomplete","volume":{"value":30},"micVolume":{"isEnabled":0,"value":30}}));
    let mut snapshot = database(PID, rows);
    let lib = review(&mut snapshot, None)?;
    assert!(!lib.products.contains_key(&AUDIO));
    let set = &lib.products[&PID];
    assert!(set.settings.is_empty() && set.onboard.is_empty());
    let items = levels(Some(set)).collect::<Vec<_>>();
    assert_eq!(items.len(), 7);
    assert_eq!(
        items[0],
        (
            "Night",
            Flow::Capture,
            Level {
                enabled: false,
                percent: 38
            }
        )
    );
    assert_eq!(
        items[1],
        (
            "Night",
            Flow::Playback,
            Level {
                enabled: true,
                percent: 78
            }
        )
    );
    assert!(items[2..].iter().all(|(_, f, _)| *f == Flow::Playback));
    let fields = &snapshot.fields.profiles;
    assert_eq!(
        fields[0].inactive,
        ["micVolume.isEnabled", "micVolume.value"]
    );
    assert!(fields[1].destination.is_none());
    assert_eq!(fields[2].converted, ["volume.isEnabled", "volume.value"]);
    assert_eq!(
        fields[2].incomplete,
        ["micVolume.isEnabled", "micVolume.value"]
    );
    assert!(!serde_json::to_string(&lib)?.contains("Private channel"));
    assert!(!set.entries.contains_key("Incomplete"));
    Ok(())
}

#[test]
fn unsupported_model_never_enters_selection_or_resolution_on_a_mixed_import() -> Result<()> {
    let (mut docs, macros) = fixtures::mouse_records();
    let unsupported = database(
        0x57c,
        vec![json!({
            "guid":"a","name":"Taps","tapMode":"long",
            "mappings":[{"outputType":"macroGroup","macroGroup":{"guid":"unresolved"}}]
        })],
    );
    docs.extend(unsupported.stores["nodes"].rows.as_ref().unwrap().clone());
    let mut snapshot = fixtures::installed(docs, macros, vec![]);
    let imported = review(&mut snapshot, None)?;
    assert!(!imported.products.contains_key(&0x57c));
    assert_eq!(snapshot.installed.rows().count(), 1);
    assert_eq!(snapshot.fields.profiles.len(), 2);
    let row = &snapshot.fields.profiles[1];
    assert_eq!(row.name, "Taps");
    assert_eq!(row.unsupported, ["tapMode"]);
    assert_eq!(row.skipped, 1);
    assert!(row.destination.is_none());
    Ok(())
}
