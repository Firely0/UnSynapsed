use super::*;
use crate::{
    catalog::PRODUCTS,
    model::Library,
    product::preference_key,
    synapse::profiles::{convert_buttons, fixtures, package::Package, selected_buttons, welcome},
};
use anyhow::Result;
use serde_json::json;

fn docs(body: Value) -> [Value; 3] {
    [
        json!({"path":"/account/devices/3946/profiles/","common":{"itemsMap":{"p":true}}}),
        fixtures::doc("/account/devices/3946/profiles/p", body),
        fixtures::doc(
            "/account/devices/3946/deviceMetadatas/1",
            json!({"activeProfileGuid":"p"}),
        ),
    ]
}
fn profile() -> Value {
    json!({"guid":"p","name":"Save","brightness":{"isEnabled":true,"value":63},"mappings":[]})
}
fn lift(kind: &str, action: Value) -> Value {
    json!({"name":kind,"isEnabled":true,"pickUp":{"isEnabled":true,"data":[action]},"putDown":{"isEnabled":false}})
}
fn flat(side: usize, group: &str, data: Value) -> Value {
    let id = ["DKM_M_94", "DKM_M_93"][side];
    json!({"inputType":"DKMInput","inputID":id,"isHyperShift":false,"outputType":group, (group):data})
}
fn wave() -> Value {
    json!({"index":6,"selectedEffectId":4,"setting":{"effectId":4,"direction":3},"isApplyToOtherDevices":false,"isAdvEffect":false})
}
fn review(lib: &Library) -> &Review {
    match &lib.products[&MODEL].preferences["Save"][FIELD] {
        Preference::StandReview(v) if v.valid() => v,
        _ => panic!("expected an inert review"),
    }
}

#[test]
fn automation_and_sensor_mappings_round_trip_as_one_inert_suggestion() -> Result<()> {
    let p = &PRODUCTS[&MODEL];
    assert!(super::super::can_import(p));
    let mut body = profile();
    let check = |body: &Value| convert_buttons(p, &Library::default(), &docs(body.clone()), &[]);
    let baseline = check(&body)?;
    body["automation"] = json!([lift("chroma", wave())]);
    let (library, note) = check(&body)?;
    assert_ne!(library, baseline.0);
    assert_ne!(note, baseline.1);
    assert_eq!(note.matches("Stand action").count(), 1);
    assert!(
        note.contains("Save · Stand action · Lifting a headset · Chroma · Preview only · Wave")
    );
    let fields = &library.products[&MODEL].preferences["Save"];
    assert_eq!(
        fields[&preference_key("Lighting", "Brightness", "Brightness")],
        Preference::Number(63)
    );
    assert!(!fields.contains_key(&preference_key("Customize", "Automations", "Local actions")));
    assert!(
        library.products[&MODEL].entries["Save"]
            .iter()
            .all(BTreeMap::is_empty)
    );
    let [Some(Hint::Quick(light)), None] = review(&library).0[&Kind::Chroma] else {
        panic!()
    };
    assert_eq!(light.effect, 4);
    assert_eq!(light.level, 63);
    assert!(!light.reverse);
    let row = flat(0, "specificQuickEffect", wave());
    body["mappings"] = json!([row, row]);
    assert_eq!(check(&body)?, (library.clone(), note.clone()));
    let repeated = convert_buttons(p, &library, &docs(body.clone()), &[])?;
    assert_eq!(repeated.0, library);
    assert!(repeated.1.contains("0 new profiles"));
    body.as_object_mut().unwrap().remove("automation");
    assert_eq!(check(&body)?, (library, note));
    Ok(())
}

#[test]
fn all_six_categories_require_local_review_and_source_commands_never_leave_the_parser() -> Result<()>
{
    let mut body = profile();
    let audio =
        json!({"id":"secret endpoint","containerId":"secret container","name":"secret label"});
    let reset = json!({"id":"restore"});
    let global = json!({"assignment":"MACRO","assignmentGroup":{"guid":"secret shortcut","macroPlaybackOption":"Once"}});
    let game = json!({"gameSignature":{"launch_helper":"ignored|secret game","launch_helper_excludables":"IGNORED","launch_params":"secret params"}});
    let m = json!({"guid":"secret macro","name":"secret label"});
    let scene = json!({"isAdvEffect":true,"id":"secret scene","name":"secret label"});
    body["automation"] = json!([
        lift("outputDevice", audio.clone()),
        lift("inputDevice", audio.clone()),
        lift("launchGame", game),
        lift("macro", m),
        lift("globalShortcut", global.clone()),
        lift("chroma", scene),
    ]);
    for i in [0, 1] {
        body["automation"][i]["putDown"] = json!({"isEnabled":true,"data":[reset]});
    }
    body["automation"][2]["putDown"] = json!({"isEnabled":true,"isMappingAgain":true});
    body["automation"][5]["putDown"] = json!({"isEnabled":true,"data":[{"isOff":true}]});
    body["mappings"] = json!([
        flat(
            0,
            "lightPacGroup",
            json!({"ID":"secret scene","Name":"secret label"})
        ),
        flat(
            1,
            "offLightingGroup",
            json!({"offLightingAssignment":"BrightnessToggle"})
        ),
        flat(0, "outputDeviceGroup", audio.clone()),
        flat(0, "inputDeviceGroup", audio),
        flat(1, "outputDeviceGroup", reset.clone()),
        flat(1, "inputDeviceGroup", reset),
        flat(
            0,
            "launchGroup",
            json!({"url":"\"secret game\" secret params"})
        ),
        flat(
            1,
            "keyboardGroup",
            json!({"keyGroup":0,"key":"KEY_ESC","modifiers":[]})
        ),
        flat(
            0,
            "macroGroup",
            json!({"guid":"secret macro","macroPlaybackOption":"Once","repeatCount":2})
        ),
        flat(0, "macroGroup", global["assignmentGroup"].clone()),
    ]);
    let read = |store: &str, _notes: &mut Vec<String>| {
        assert_eq!(store, "nodes", "sensor actions never require a macro store");
        Ok(docs(body.clone()).into())
    };
    let (library, note) = selected_buttons(
        &PRODUCTS[&MODEL],
        &Library::default(),
        &Default::default(),
        None,
        read,
    )?;
    assert!(!note.contains("secret") && !note.contains("Conflicting"));
    assert_eq!(note.matches("Preview only").count(), 10);
    assert!(library.macros.is_empty());
    assert!(!serde_json::to_string(&library)?.contains("secret"));
    let v = review(&library);
    assert_eq!(v.0.len(), 6);
    for k in Kind::ALL {
        assert_eq!(v.0[&k][0], Some(Hint::Select));
    }
    for k in [Kind::Playback, Kind::Mic, Kind::Game] {
        assert_eq!(v.0[&k][1], Some(Hint::Restore));
    }
    assert!(matches!(
        v.0[&Kind::Chroma][1],
        Some(Hint::Quick(Light {
            effect: 0,
            level: 0,
            ..
        }))
    ));
    let (all, summary) = welcome::stage(&Library::default(), true, false, read)?;
    assert_eq!(review(&all), v);
    assert_eq!(summary.matches("Stand action").count(), 10);
    assert!(!summary.contains("secret"));
    Ok(())
}

#[test]
fn portable_stand_preview_keeps_a_sensor_macro_without_a_macro_dependency() -> Result<()> {
    use base64::prelude::*;
    let mut body = profile();
    body["mappings"] = json!([flat(
        0,
        "macroGroup",
        json!({"guid":"private","macroPlaybackOption":"Once"})
    )]);
    let bytes = serde_json_canonicalizer::to_vec(&body)?;
    let doc = json!({"productId":MODEL,"profiles":[{
        "name":"Save","payload":BASE64_STANDARD.encode(&bytes),"hash":format!("{:x}",md5::compute(&bytes)),
    }]});
    let mut options = crate::profile_file::Options::default();
    let package = Package::open(&serde_json::to_vec(&doc)?, &mut options)?;
    assert!(options.warnings.is_empty());
    let (out, note) = package.merge(&options, &Library::default(), &Default::default())?;
    assert_eq!(review(&out).0[&Kind::Macro], [Some(Hint::Select), None]);
    assert!(out.macros.is_empty() && !note.contains("private"));
    assert!(note.contains("Preview only · Select a macro"));
    Ok(())
}

#[test]
fn templates_conflicts_and_incomplete_actions_never_create_a_default() -> Result<()> {
    let p = &PRODUCTS[&MODEL];
    let check = |body: &Value| convert_buttons(p, &Library::default(), &docs(body.clone()), &[]);
    let mut body = profile();
    let baseline = check(&body)?;
    let mut template = lift("chroma", wave());
    template["isEnabled"] = false.into();
    template["pickUp"]["isEnabled"] = false.into();
    template["putDown"]["data"] = json!([wave()]);
    body["automation"] = json!([template]);
    assert_eq!(check(&body)?, baseline);
    body["mappings"] = json!([flat(0, "specificQuickEffect", wave())]);
    let (out, note) = check(&body)?;
    assert_eq!(out, baseline.0);
    assert!(note.contains("Conflicting actions"));
    let mut other = wave();
    other["setting"]["direction"] = 4.into();
    body["automation"] = json!([lift("chroma", other)]);
    assert!(check(&body)?.1.contains("Conflicting actions"));
    for list in [
        json!(true),
        json!([{"name":"macro","isEnabled":true,"pickUp":{"isEnabled":true,"data":[]}}]),
        json!([{"name":"inputDevice","isEnabled":true,"putDown":{"isEnabled":true,"data":[{"id":"restore"}]}}]),
        json!([{"name":"launchGame","isEnabled":true,"putDown":{"isEnabled":true,"isMappingAgain":true}}]),
        json!([lift("globalShortcut", json!({"assignment":"bogus"}))]),
        json!([lift(
            "macro",
            json!({"guid":"abc","macroPlaybackOption":"Toggle"})
        )]),
        json!([lift(
            "chroma",
            json!({"selectedEffectId":7,"setting":{"effectId":7,"isRandom":true}})
        )]),
        json!([lift("unknown", json!({"unused":true}))]),
        json!([lift("outputDevice", json!({"id":"secret"}))]),
        json!(vec![lift("macro", json!({"guid":"private"})); MAX_ROWS + 1]),
    ] {
        body["automation"] = list;
        body["mappings"] = json!([]);
        let (out, note) = check(&body)?;
        assert_eq!(out, baseline.0);
        assert!(
            note.contains("Stand action") && !note.contains("Preview only"),
            "{note}"
        );
    }
    Ok(())
}

#[test]
fn flattened_shortcuts_ignore_only_the_added_display_name() -> Result<()> {
    let p = &PRODUCTS[&MODEL];
    let mut body = profile();
    body["automation"] = json!([lift(
        "globalShortcut",
        json!({
            "assignment":"SWITCH_DEVICE_PROFILE","assignmentValue":"ignored",
            "assignmentGroup":{"id":"device", "profile":"first"}
        })
    )]);
    body["mappings"] = json!([flat(
        0,
        "interDeviceGroup",
        json!({
            "name":"ignored","id":"device", "profile":"first"
        })
    )]);
    let check = |body: &Value| convert_buttons(p, &Library::default(), &docs(body.clone()), &[]);
    let (out, notes) = check(&body)?;
    assert_eq!(review(&out).0[&Kind::Shortcut], [Some(Hint::Select), None]);
    assert_eq!(notes.matches("Stand action").count(), 1);
    body["mappings"][0]["interDeviceGroup"]["profile"] = "different".into();
    let (none, notes) = check(&body)?;
    assert!(notes.contains("Conflicting actions"));
    assert!(!none.products[&MODEL].preferences["Save"].contains_key(FIELD));
    Ok(())
}

#[test]
fn stand_quick_effect_ids_are_not_local_choice_ids() {
    for (source, expected) in [(1, 1), (2, 6), (3, 3), (4, 4), (7, 11), (8, 8), (12, 10)] {
        let row = json!({
            "selectedEffectId":source,"setting":{"effectId":source,"direction":4,"color1":"#112233","color2":"#445566"},
            "isApplyToOtherDevices":true
        });
        let body = json!({"automation":[lift("chroma",row)]});
        let rows = Rows::read(&body);
        let Ok(c) = rows.events[&(0, Kind::Chroma)] else {
            panic!()
        };
        let Hint::Quick(light) = c.hint else { panic!() };
        assert_eq!(light.effect, expected);
        if matches!(source, 2 | 7) {
            assert_eq!(light.rgb, [17, 34, 51]);
            assert_eq!(light.alt, [68, 85, 102]);
        }
        assert_eq!(light.reverse, source == 4);
    }
}
