use super::*;
use rusqlite::{Connection, MAIN_DB};
use serde_json::json;

#[test]
fn engine2_keeps_press_release_and_skips_default_hidden_and_broken_rows() -> Result<()> {
    use crate::bindings::MacroPart::*;
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE DBInfo(Version INTEGER);
         INSERT INTO DBInfo VALUES (4);
         CREATE TABLE DeviceActions(ActionID BLOB, DeviceID BLOB, State INT, Name TEXT, Actions BLOB);
         INSERT INTO DeviceActions VALUES
            (1,1,0,'Hidden',X'00'), (2,1,1,'Factory',X'00'), (3,1,2,'Broken',X'706F02'),
            (4,1,2,'Hold A',X'706F0200000001000000837B01000000010000014104000000070000000102000000837B010000000100000141040000000700000000FFFFFFFF');
         CREATE TABLE ProfileActions(State INT, Name TEXT, Actions BLOB);
         INSERT INTO ProfileActions VALUES (2,'Open',X'6F6F0100000001000000837B010000000300000007746F792E657865');",
    )?;
    let mut warnings = vec![];
    let drafts = super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 2);
    assert_eq!(drafts[0].name, "Hold A");
    assert_eq!(
        drafts[0].steps,
        [
            Step::Part(Press),
            Step::Down(4),
            Step::Part(Hold),
            Step::Part(Release),
            Step::Up(4)
        ]
    );
    assert_eq!(
        drafts[1].steps,
        [Step::Launch {
            website: false,
            target: "toy.exe".into()
        }]
    );
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].contains("Broken"));
    assert!(warnings[1].contains("Open"));
    Ok(())
}

#[test]
fn engine2_text_and_relative_move_actions_are_bounded() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE DBInfo(Version INT);
         CREATE TABLE DeviceActions(ActionID BLOB, DeviceID BLOB, State INT, Name TEXT, Actions BLOB);
         CREATE TABLE HotKeyActions(Name TEXT, Actions BLOB);
         INSERT INTO HotKeyActions VALUES
            ('Infinite',X'837B0100000004000000'),
            ('Truncated',X'837B01000000010000FFFFFF'),
            ('Oversized',X'837BFFFFFFFF');",
    )?;
    let mut actions = b"\x83\x7b\x03\0\0\0\x09\0\0\0\x02Hi".to_vec();
    for _ in 0..2 {
        actions.extend(b"\x06\0\0\0\x83\x7b\0\0\0\0");
    }
    actions.extend(15_u32.to_le_bytes());
    for (x, y) in [(10.0_f64, -9.0_f64), (5., 2.)] {
        actions.extend(b"\x06\0\0\0");
        actions.extend(x.to_le_bytes());
        actions.extend(y.to_le_bytes());
    }
    db.execute("INSERT INTO HotKeyActions VALUES ('Greet',?1)", [actions])?;
    let mut warnings = vec![];
    let drafts = super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(
        drafts[0].steps,
        [
            Step::Delay(15),
            Step::Text("Hi".into()),
            Step::Delay(15),
            Step::Offset(10, -9),
            Step::Offset(15, -7)
        ]
    );
    assert_eq!(warnings.len(), 3);
    Ok(())
}

// The GG 125.0 Engine database migrations and editor describe both this
// original Engine 3 table and the UUID-based GG layout below. The records
// use dummy data and the same nested JSON representation as the API.
#[test]
fn engine3_database_preserves_order_direction_and_explicit_delays() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        r#"CREATE TABLE macros (id INTEGER PRIMARY KEY, name TEXT, events TEXT);
        INSERT INTO macros VALUES (1, 'Copy', '[
            {"type":2,"page":1,"code":224,"extraData":1,"timestamp":500},
            {"type":4,"extraData":1},
            {"type":2,"page":7,"code":6,"extraData":1,"timestamp":600},
            {"type":2,"page":7,"code":6,"extraData":0,"timestamp":777},
            {"type":2,"page":1,"code":224,"extraData":0,"timestamp":900}
        ]');"#,
    )?;
    let mut warnings = vec![];
    let bytes = db.serialize(MAIN_DB)?;
    // The same file selection accepts G HUB and Engine databases.
    // Dispatch on the schema even when both are ordinary SQLite files.
    let drafts = super::super::parse(
        std::path::Path::new("database.db"),
        &bytes,
        &mut warnings,
        &mut 0,
    )?
    .unwrap();
    assert_eq!(
        drafts,
        [Sequence {
            name: "Copy".into(),
            steps: vec![
                Step::Down(224),
                Step::Delay(1),
                Step::Down(6),
                Step::Up(6),
                Step::Up(224)
            ],
        }]
    );
    assert!(warnings.is_empty());
    Ok(())
}

#[test]
fn gg_imports_active_library_and_text_but_leaves_assignment_repeats_separate() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    db.execute_batch(
        r#"CREATE TABLE users(id INTEGER PRIMARY KEY, current INTEGER);
        INSERT INTO users VALUES (1,0),(2,1);
        CREATE TABLE macros(id UUID PRIMARY KEY, name TEXT, events TEXT,
            user_id INTEGER, recording_options TEXT, is_deleted INTEGER);
        INSERT INTO macros VALUES
            ('gone','Deleted','bad data',2,'',1),
            ('old','Inactive','bad data',1,'',0),
            ('m1','Volume','[
                {"type":2,"page":12,"code":233,"extraData":1},
                {"type":4,"page":0,"code":0,"extraData":35},
                {"type":2,"page":12,"code":233,"extraData":0}
            ]',2,'{"delayState":1,"delay":35}',0);
        CREATE TABLE sse_commands (id UUID UNIQUE, user_id INTEGER, command_type TEXT,
            display_name TEXT, params TEXT);
        INSERT INTO sse_commands VALUES
            ('inactive',1,'text_macro','Old','bad data'),
            ('ignored',2,'launch_application','Run','bad data'),
            ('chat',2,'text_macro','Greeting','{
                "preTextEvents":[{"type":"key","code":224},{"type":"key","code":19}],
                "postTextEvents":[{"type":"key","code":40}],"delay":30,"text":"Hello ☺"
            }');
        CREATE TABLE bindings(macro_id UUID, sse_command_id UUID, playback_options_data TEXT);
        INSERT INTO bindings VALUES
            ('m1',0,'{"type":1,"num_repeat":"3","repeat_delay":100}'),
            ('m1',0,'{"type":1,"num_repeat":3,"repeat_delay":"100"}'),
            ('m1',0,'{"type":0,"num_repeat":1,"repeat_delay":15}'),
            ('gone',0,'{"type":4}'),
            (0,'chat','{"type":2,"repeat_delay":0}');"#,
    )?;
    let mut warnings = vec![];
    let bytes = db.serialize(MAIN_DB)?;
    let drafts = super::super::parse_database(&bytes, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 2);
    assert_eq!(drafts[0].name, "Volume");
    assert_eq!(
        drafts[0].steps,
        [Step::Media(233), Step::Delay(35), Step::Media(0)]
    );
    assert_eq!(drafts[1].name, "Greeting");
    assert_eq!(
        drafts[1].steps,
        [
            Step::Down(224),
            Step::Down(19),
            Step::Up(19),
            Step::Up(224),
            Step::Delay(30),
            Step::Text("Hello ☺".into()),
            Step::Delay(30),
            Step::Down(40),
            Step::Up(40),
        ]
    );
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings[0].contains("Volume")
            && warnings[0].contains("3 times")
            && warnings[0].contains("100 ms")
    );
    assert!(warnings[1].contains("Greeting") && warnings[1].contains("repeat while pressed"));
    Ok(())
}

#[test]
fn engine_json_preserves_mouse_chords_wheel_pan_and_nested_json() -> Result<()> {
    let doc = json!({"macros":[
        {"id":"m", "name":"Mouse", "recordingOptions":"{\"delayState\":-1}", "events":[
            {"type":0,"page":1,"code":5,"extraData":1},
            {"type":0,"page":1,"code":2,"extraData":1},
            {"type":1,"extraData":255},
            {"type":0,"page":1,"code":5,"extraData":0},
            {"type":12,"extraData":1},
            {"type":0,"page":1,"code":2,"extraData":0}
        ]},
        {"name":"Key", "events":r#"[{"type":2,"code":4,"extraData":1},{"type":4,"extraData":70000},{"type":2,"code":4,"extraData":0}]"#},
        {"name":"Gone","events":[],"is_deleted":true}
    ],"bindings":[{"macro_id":"m","playback_options_data":{"type":3,"repeat_delay":55}}]});
    let mut warnings = vec![];
    let drafts = parse("engine.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 2);
    assert_eq!(
        drafts[0].steps,
        [
            Step::Buttons(16),
            Step::Buttons(18),
            Step::Wheel(false),
            Step::Buttons(2),
            Step::HorizontalWheel(true),
            Step::Buttons(0),
        ]
    );
    assert_eq!(
        drafts[1].steps,
        [Step::Down(4), Step::Delay(70000), Step::Up(4)]
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("toggle repeat"));
    Ok(())
}

#[test]
fn json_export_filters_owners_and_tracks_engine_numeric_assignment_ids() -> Result<()> {
    let mut data = json!({
        "users": [{"id":1, "current":true}, {"id":2, "current":0}],
        "macros": [
            {"id":7, "user_id":1,"name":"Wheel","events":[{"type":1,"extraData":1}]},
            {"id":8, "user_id":2,"name":"Other","events":[{"type":1,"extraData":1}]}
        ],
        "bindings": [
            {"macro_id":7,"playback_options_data":{"type":2}},
            {"macro_id":7,"is_deleted":1,"playback_options_data":{"type":3}}
        ]
    });
    let mut warnings = vec![];
    let drafts = parse("engine.json", &serde_json::to_vec(&data)?, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].name, "Wheel");
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("repeat while pressed"));
    data["users"] = Value::Null;
    assert!(parse("engine.json", &serde_json::to_vec(&data)?, &mut warnings).is_err());
    Ok(())
}

#[test]
fn partial_or_unbalanced_inputs_skip_the_entire_source_macro() -> Result<()> {
    let doc = json!({"macros":[
        {"name":"Broken","events":[{"type":1,"extraData":1},{"type":99,"extraData":1}]},
        {"name":"Mouse 6","events":[{"type":0,"code":6,"extraData":1}]},
        {"name":"Held","events":[{"type":2,"page":7,"code":4,"extraData":1}]},
        {"name":"Page","events":[{"type":2,"page":9,"code":4,"extraData":0}]},
        {"name":"Malformed","events":"not JSON"},
        {"name":"Good","events":[{"type":1,"code":-1}]}
    ]});
    let mut warnings = vec![];
    let drafts = parse("engine.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].steps, [Step::Wheel(false)]);
    assert_eq!(warnings.len(), 5);
    assert!(warnings[0].contains("Broken") && warnings[0].contains("row 2"));
    assert!(warnings[1].contains("button 6"));
    assert!(warnings[2].contains("Unreleased"));
    Ok(())
}

#[test]
fn refuses_ambiguous_accounts_and_ignores_unrelated_inputs() -> Result<()> {
    let mut warnings = vec![];
    assert!(
        parse(
            "input.json",
            br#"{"macros":[{"name":"Other","events":[{"type":"delay","ms":8}]}]}"#,
            &mut warnings
        )?
        .is_none()
    );
    let mut db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE data(id INTEGER, file TEXT)")?;
    assert!(super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings)?.is_none());
    db.execute_batch(
        "CREATE TABLE macros (id INTEGER, name TEXT, events TEXT, user_id INTEGER);
        INSERT INTO macros VALUES (1,'first','[]',2),(2,'second','[]',3)",
    )?;
    assert!(super::super::parse_database(&db.serialize(MAIN_DB)?, &mut warnings).is_err());
    Ok(())
}

#[test]
fn views_and_generated_columns_cannot_supply_macros() -> Result<()> {
    for sql in [
        "CREATE VIEW macros AS SELECT 1 AS id, 'test' AS name, '[]' AS events",
        "CREATE TABLE macros(id INTEGER, name TEXT, events TEXT AS ('[]'))",
    ] {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(sql)?;
        assert!(super::super::parse_database(&db.serialize(MAIN_DB)?, &mut vec![])?.is_none());
    }
    Ok(())
}

#[test]
fn engine_text_commands_do_not_run_and_release_is_an_assignment_property() -> Result<()> {
    let doc = json!({
        "sse_commands": [
            {"id":"a","command_type":"text_macro","display_name":"Paste","params":{"text":"Hi","preTextEvents":[{"type":"mouseButton","code":2}]}},
            {"id":"b","command_type":"launch_application","params":"invalid"}
        ],
        "bindings":[{"sse_command_id":"a","trigger":{"direction":0,"type":2},"playback_options_data":{"type":0}}]
    });
    let mut warnings = vec![];
    let drafts = parse("commands.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(
        drafts[0].steps,
        [Step::Buttons(2), Step::Buttons(0), Step::Text("Hi".into())]
    );
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("on release"));
    Ok(())
}
