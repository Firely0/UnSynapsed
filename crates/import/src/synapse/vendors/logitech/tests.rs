use super::*;
use crate::bindings::{
    MacroPart::{Hold, Press, Release},
    Step::*,
};
use rusqlite::{Connection, MAIN_DB};
use serde_json::{Value, json};

fn card(sequence: Value) -> Value {
    json!({"attribute":"MACRO_PLAYBACK","name":"Example","macro":{"type":"SEQUENCE","sequence":sequence}})
}

fn json_import(doc: Value) -> Result<(Vec<Sequence>, Vec<String>)> {
    let mut warnings = vec![];
    let macros = parse("settings.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
    Ok((macros, warnings))
}

#[test]
fn settings_json_and_database_omit_proto_defaults_and_ignore_unrelated_cards() -> Result<()> {
    let doc = json!({"cards":{"cards":[
        {"attribute":"MACRO_PLAYBACK","name":"DEFAULT","readOnly":true,"macro":{"type":"KEYSTROKE","keystroke":{"code":4}}},
        {"attribute":"MOUSE_SETTINGS"},
        card(json!({"simpleSequence":{"components":[
            {"keyboard":{"displayName":"CTRL","hidUsage":"224","isDown":true}},
            {"delay":{}},{"keyboard":{"displayName":"F5","hidUsage":"62","isDown":true}},
            {"delay":{"durationMs":1}},{"keyboard":{"displayName":"F5","hidUsage":"62"}},
            {"delay":{}},{"keyboard":{"hidUsage":"224"}}
        ]},"heldSequence":{},"defaultDelay":50,"useSimpleActions":true}))
    ]},"scripts":{"user":["not a macro"]}});
    let expected = vec![Sequence {
        name: "Example".into(),
        steps: vec![
            Down(224),
            Delay(0),
            Down(62),
            Delay(1),
            Up(62),
            Delay(0),
            Up(224),
        ],
    }];
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE data (id INTEGER PRIMARY KEY, file BLOB)")?;
    db.execute(
        "INSERT INTO data(file) VALUES(?1)",
        [serde_json::to_vec(&doc)?],
    )?;
    let bytes = db.serialize(MAIN_DB)?;
    let mut warnings = vec![];
    assert_eq!(
        super::super::parse_database(&bytes, &mut warnings)?.unwrap(),
        expected
    );
    assert!(warnings.is_empty());
    drop(bytes);
    db.execute("UPDATE data SET file=?1", [doc.to_string()])?;
    assert_eq!(
        super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.unwrap(),
        expected
    );
    assert_eq!(json_import(doc)?, (expected, vec![]));
    Ok(())
}

#[test]
fn settings_db_uses_only_the_latest_complete_snapshot() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE DATA (_id INTEGER, FILE BLOB)")?;
    let mut doc = card(json!({"simpleSequence":{"components":[{"keystroke":{"code":4}}]}}));
    for (id, name) in [(24, "Current"), (2, "Deleted")] {
        doc["name"] = json!(name);
        let data = serde_json::to_vec(&json!({"cards":{"cards":[doc]}}))?;
        db.execute(
            "INSERT INTO DATA VALUES(?1, ?2)",
            rusqlite::params![id, data],
        )?;
    }
    let mut warnings = Vec::new();
    let result = super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].name, "Current");
    assert!(warnings.is_empty());
    db.execute("INSERT INTO DATA SELECT 24, FILE FROM DATA WHERE _id=2", [])?;
    assert!(super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings).is_err());
    Ok(())
}

#[test]
fn unrelated_files_and_views_are_not_logitech_libraries() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE VIEW DATA AS SELECT 'MACRO_PLAYBACK' AS FILE")?;
    let mut warnings = vec![];
    assert!(super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.is_none());
    db.execute_batch("DROP VIEW DATA; CREATE TABLE DATA (_id INTEGER PRIMARY KEY, FILE TEXT)")?;
    db.execute(
        "INSERT INTO DATA(FILE) VALUES(?1)",
        [r#"{"cards":[{"attribute":"MACRO_PLAYBACK","other":1}]}"#],
    )?;
    assert!(super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.is_none());
    assert!(
        parse(
            "test.xml",
            b"<Macro><Name>Other</Name></Macro>",
            &mut warnings
        )?
        .is_none()
    );
    assert!(
        parse(
            "settings.json",
            br#"{"cards":{"cards":[{"name":"MACRO_PLAYBACK"}]}}"#,
            &mut warnings
        )?
        .is_none()
    );
    assert!(warnings.is_empty());
    Ok(())
}

#[test]
fn default_delay_is_between_actions_and_does_not_break_chords() -> Result<()> {
    let doc = json!({"cards":[card(json!({
        "useDefaultDelay":true, "defaultDelay":17, "toggleSequence":{"components":[
            {"keystroke":{"code":6,"modifiers":[224,225]},"type":"KEYSTROKE","name":"Copy"},
            {"delay":{"durationMs":10}},{"delay":{"durationMs":20}},
            {"mouseMacro":{"action":"BUTTON","hidUsage":2},"type":"MOUSE","name":"SECONDARY_CLICK"},
            {"media":{"usage":"PLAY_PAUSE"}},{"textBlock":{"text":"Hi"}}
        ]}, "useToggleActions":true
    }))]});
    let (macros, warnings) = json_import(doc)?;
    assert_eq!(
        macros[0].steps,
        [
            Down(224),
            Down(225),
            Down(6),
            Up(6),
            Up(225),
            Up(224),
            Delay(17),
            Buttons(2),
            Buttons(0),
            Delay(17),
            Media(0xcd),
            Media(0),
            Delay(17),
            Text("Hi".into())
        ]
    );
    assert!(warnings.iter().any(|w| w.contains("Toggle")));
    Ok(())
}

#[test]
fn press_hold_release_repeats_only_the_middle_lane() -> Result<()> {
    let doc = card(json!({
        "useRepeatActions":true,
        "pressSequence":{"components":[{"keyboard":{"isDown":true,"hidUsage":225}}]},
        "heldSequence":{"components":[
            {"mouse":{"button":{"hidUsage":"4","isDown":true}}},
            {"mouse":{"button":{"hidUsage":"4"}}},
            {"mouse":{"wheel":{"hidUsage":6}}},
            {"mouse":{"wheel":{"hidUsage":7,"isPositive":true}}}
        ]},
        "releaseSequence":{"components":[{"keyboard":{"hidUsage":225}}]}
    }));
    let (macros, warnings) = json_import(doc)?;
    assert_eq!(
        macros[0].steps,
        [
            Part(Press),
            Down(225),
            Part(Hold),
            Buttons(8),
            Buttons(0),
            Wheel(false),
            HorizontalWheel(true),
            Part(Release),
            Up(225)
        ]
    );
    assert!(warnings.is_empty());
    Ok(())
}

#[test]
fn malformed_or_unsupported_components_skip_the_entire_card_only() -> Result<()> {
    let bad = [
        json!({"keyboard":{"hidUsage":"4","isDown":true}}),
        json!({"delay":{"durationMs":-1}}),
        json!({"keyboard":{"hidUsage":999,"isDown":true}}),
        json!({"keyboard":{"hidUsage":"4","isDown":"false"}}),
        json!({"lighting":{"effectId":"unsupported"}}),
        json!({"delay":{},"mouseMacro":{"action":"BUTTON","hidUsage":1}}),
        json!({"app":{"executablePath":"not-launched","argumentList":["private"]}}),
    ];
    let mut cards: Vec<_> = bad
        .iter()
        .map(|event| {
            card(json!({"simpleSequence":{"components":[
                {"mouseMacro":{"action":"WHEEL_UP"}},event,{"mouseMacro":{"action":"WHEEL_DOWN"}}
            ]}}))
        })
        .collect();
    cards.push(json!({"name":"Keep","attribute":"MACRO_PLAYBACK","macro":{"type":"SEQUENCE",
        "sequences":{"simpleSequence":{"components":[{"app":{"executablePath":"not-launched"}}]}}}}));
    let (macros, warnings) = json_import(json!({"cards":cards}))?;
    assert_eq!(macros.len(), 1);
    assert_eq!(
        macros[0].steps,
        [Launch {
            website: false,
            target: "not-launched".into()
        }]
    );
    assert_eq!(warnings.len(), bad.len());
    assert!(warnings.iter().all(|w| !w.contains("private")));
    Ok(())
}

fn lgs(macros: &str) -> Result<(Vec<Sequence>, Vec<String>)> {
    let xml = format!(
        r#"<profiles xmlns="http://www.logitech.com/Cassandra/2010.7/Profile">
        <profile><macros>{macros}</macros><script>not-a-command</script></profile></profiles>"#
    );
    let mut warnings = vec![];
    let result = parse("profile.xml", xml.as_bytes(), &mut warnings)?.unwrap();
    Ok((result, warnings))
}

#[test]
fn lgs_preserves_chords_mouse_masks_and_repeat_spacing() -> Result<()> {
    let (macros, warnings) = lgs(r#"
        <macro name="Default" original="true"><keystroke><key value="X"/></keystroke></macro>
        <macro name="Hidden" hidden="true"><keystroke><key value="Y"/></keystroke></macro>
        <macro name="Save All" original="true"><keystroke xmlns="http://www.logitech.com/Cassandra/2010.1/Macros/Keystroke">
            <key value="S"/><modifier value="LCTRL"/><modifier value="LSHIFT"/>
        </keystroke></macro>
        <macro name="Held" repeatmode="pressed" repeatdelay="25">
            <multikey xmlns="http://www.logitech.com/Cassandra/2010.1/Macros/MultiKey">
                <mousebutton direction="down" button="left"/><mousebutton button="right" direction="down"/>
                <delay milliseconds="13"/><mousebutton direction="up" button="left"/>
                <mousebutton direction="up" button="right"/><mousewheel delta="-1"/>
            </multikey>
        </macro>"#)?;
    assert_eq!(macros.len(), 2);
    assert_eq!(macros[0].name, "Save All");
    assert_eq!(
        macros[0].steps,
        [Down(224), Down(225), Down(22), Up(22), Up(225), Up(224)]
    );
    assert_eq!(
        macros[1].steps,
        [
            Buttons(1),
            Buttons(3),
            Delay(13),
            Buttons(2),
            Buttons(0),
            Wheel(false),
            Delay(25)
        ]
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("pressed"));
    Ok(())
}

#[test]
fn lgs_text_media_and_unsupported_siblings() -> Result<()> {
    let (macros, warnings) = lgs(r#"
        <macro name="Unsupported"><multikey><key value="A" direction="down"/><unknown/><key value="A" direction="up"/></multikey></macro>
        <macro name="Partial"><multikey><key value="A" direction="down"/></multikey></macro>
        <macro name="Overrun"><multikey><mousewheel delta="-2147483648"/></multikey></macro>
        <macro name="Text"><textblock><text hasdelay="true" playback="normal" delay="25"> é🦕</text></textblock></macro>
        <macro name="Media"><media><do task="previoustrack"/></media></macro>
        <macro name="Go"><shortcut><start url="https://example.org"/></shortcut></macro>"#)?;
    assert_eq!(warnings.len(), 3);
    assert_eq!(macros.len(), 3);
    assert_eq!(
        macros[0].steps,
        [
            Text(" ".into()),
            Delay(25),
            Text("é".into()),
            Delay(25),
            Text("🦕".into())
        ]
    );
    assert_eq!(macros[1].steps, [Media(0xb6), Media(0)]);
    assert_eq!(
        macros[2].steps,
        [Launch {
            website: true,
            target: "https://example.org".into()
        }]
    );
    Ok(())
}

#[test]
fn gamepanel_plus_and_number_pad_plus_are_separate_controls() -> Result<()> {
    let xml = br#"<profiles><profile guid="{sample}" revision="1.02"><macros>
        <macro type="multikey" name="Zoom">
            <event type="keydown" keyname="PLUS"/><event type="keyup" keyname="PLUS"/>
        </macro>
        <macro type="singlekey" name="Window">
            <event type="key" keyname="NUMPLUS"/>
        </macro>
    </macros></profile></profiles>"#;
    let mut warnings = vec![];
    let macros = parse("game.lgp", xml, &mut warnings)?.unwrap();
    assert_eq!(macros[0].steps, [Down(46), Up(46)]);
    assert_eq!(macros[1].steps, [Down(87), Up(87)]);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("=/+"));
    Ok(())
}

#[test]
fn lgs_window_and_zoom_shortcuts_use_host_modifiers() -> Result<()> {
    let (macros, warnings) = lgs(r#"
        <macro name="Zoom"><hotkeys><do task="zoomin"/></hotkeys></macro>
        <macro name="Reset"><hotkeys><do task="defaultzoom"/></hotkeys></macro>
        <macro name="Close"><hotkeys><do task="closewindow"/></hotkeys></macro>
        <macro name="Maximize"><hotkeys><do task="maxwindow"/></hotkeys></macro>
        <macro name="Minimize"><hotkeys><do task="minwindow"/></hotkeys></macro>"#)?;
    let modifier = if cfg!(target_os = "macos") { 227 } else { 224 };
    let chord = |k, m| [Down(m), Down(k), Up(k), Up(m)];
    assert_eq!(macros[0].steps, chord(46, modifier));
    assert_eq!(macros[1].steps, chord(39, modifier));
    if cfg!(target_os = "macos") {
        assert_eq!(macros[2].steps, chord(26, 227));
        assert_eq!(macros[3].steps, chord(16, 227));
    } else {
        assert_eq!(macros[2].steps, chord(61, 226));
    }
    if cfg!(windows) {
        assert!(warnings.is_empty());
        assert_eq!(macros[3].steps, chord(82, 227));
        assert_eq!(macros[4].steps, chord(81, 227));
    }
    assert_eq!(macros.len() + warnings.len(), 5);
    Ok(())
}

#[test]
fn onboard_xml_and_older_g_series_events() -> Result<()> {
    let onboard = br#"<obprofiles xmlns="http://www.logitech.com/Cassandra/2013.1/OnboardProfile">
        <profile><buttons><button number="9" name="Test">
         <multikey><key direction="down" value="LGUI"/><delay milliseconds="1"/><key direction="up" value="LGUI"/></multikey>
        </button></buttons></profile></obprofiles>"#;
    let old = br#"<profiles><profile guid="{example}" revision="1.02"><macros>
        <macro type="multikey" name="Test">
            <event type="keydown" keyname="LGUI"/><event type="delay" delay="1"/><event type="keyup" keyname="LGUI"/>
        </macro></macros></profile></profiles>"#;
    for xml in [onboard.as_slice(), old.as_slice()] {
        let mut warnings = vec![];
        let macros = parse("profile.dat", xml, &mut warnings)?.unwrap();
        assert_eq!(macros[0].steps, [Down(227), Delay(1), Up(227)]);
        assert!(warnings.is_empty());
    }
    Ok(())
}

#[test]
fn empty_lgs_profiles_do_not_discard_other_files_in_a_library() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let dat = root.join("onboard.dat");
    std::fs::write(
        root.join("game.xml"),
        r#"<profiles xmlns="http://www.logitech.com/Cassandra/2010.7/Profile"><profile><macros/></profile></profiles>"#,
    )?;
    std::fs::write(
        root.join("empty.LGP"),
        r#"<profiles><profile guid="{first}" revision="1.02"><assignments/></profile></profiles>"#,
    )?;
    std::fs::write(
        &dat,
        r#"<obprofiles xmlns="http://www.logitech.com/Cassandra/2013.1/OnboardProfile"><profile><buttons/></profile></obprofiles>"#,
    )?;
    std::fs::write(
        root.join("click.lgp"),
        r#"<profiles><profile guid="{second}" name="Classic"><macros>
        <macro type="multikey" name="Click">
          <event type="mousedown" mousebutton="right"/><event type="mouseup" mousebutton="right"/>
        </macro>
    </macros></profile></profiles>"#,
    )?;
    let group = crate::synapse::read_group(&[root.to_path_buf(), dat])?;
    assert!(group.warnings.is_empty());
    assert_eq!(group.drafts.len(), 1);
    assert_eq!(group.drafts[0].steps, [Buttons(2), Buttons(0)]);
    assert!(parse("other.lgp", b"<unrelated/>", &mut vec![])?.is_none());
    Ok(())
}

#[test]
fn lgs_side_buttons_and_relative_motion_share_the_playback_origin() -> Result<()> {
    let (macros, warnings) = lgs(r#"
        <macro name="Drag"><multikey>
            <mousebutton button="extra1" direction="down"/>
            <mousemove x="15" y="10" relative="true"/>
            <mousemove x="-10" y="6" relative="true"/>
            <mousebutton button="extra1" direction="up"/>
        </multikey></macro>
        <macro name="Undo"><hotkeys><do task="undo"/></hotkeys></macro>
    "#)?;
    assert!(warnings.is_empty());
    assert_eq!(
        macros[0].steps,
        [Buttons(8), Offset(15, 10), Offset(5, 16), Buttons(0)]
    );
    let modifier = if cfg!(target_os = "macos") { 227 } else { 224 };
    assert_eq!(
        macros[1].steps,
        [Down(modifier), Down(29), Up(29), Up(modifier)]
    );
    Ok(())
}

#[test]
fn dtd_is_rejected() {
    let xml = br#"<!DOCTYPE profiles [<!ENTITY x "value">]>
        <profiles xmlns="http://www.logitech.com/Cassandra/2010.7/Profile">&x;</profiles>"#;
    assert!(parse("profile.xml", xml, &mut vec![]).is_err());
}
