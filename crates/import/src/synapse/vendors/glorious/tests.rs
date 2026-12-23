use super::*;
use serde_json::json;

fn current() -> Value {
    json!({"name":"Two buttons","mode":"RepeatWhileHolding","schedule":{"entries":[
        {"componentIdentifier":"LeftButton","actions":[{"inputName":"LeftButton","startTime":80.3,"endTime":100.3}]},
        {"componentIdentifier":"RightButton","actions":[{"inputName":"RightButton","startTime":90.3,"endTime":120.3}]}
    ]}})
}

#[test]
fn installed_library_and_v2_export_recover_the_same_overlapping_clicks() -> Result<()> {
    let mut warnings = Vec::new();
    for doc in [
        json!({"macros":[current()]}),
        json!({"exportVersion":2,"value":current()}),
    ] {
        let macros = parse("Macros.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
        assert_eq!(macros.len(), 1);
        assert_eq!(macros[0].name, "Two buttons");
        assert_eq!(
            macros[0].steps,
            [
                Step::Buttons(1),
                Step::Delay(10),
                Step::Buttons(3),
                Step::Delay(10),
                Step::Buttons(2),
                Step::Delay(20),
                Step::Buttons(0)
            ]
        );
    }
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0].contains("while held"));
    Ok(())
}

#[test]
fn an_unrecorded_legacy_macro_does_not_block_the_next_record() -> Result<()> {
    let db = br#"{"_id":"1","name":"Macro 1","content":[]}
{"_id":"2","name":"Tap","content":{"KeyA":{"data":[{"startTime":0,"endTime":40}]}}}"#;
    let mut warnings = vec![];
    let macros = parse("MacroDB.db", db, &mut warnings)?.unwrap();
    assert_eq!(macros.len(), 1);
    assert_eq!(macros[0].name, "Tap");
    assert!(warnings.len() == 1 && warnings[0].contains("empty macro"));
    Ok(())
}

#[test]
fn old_database_keeps_the_last_edit_and_honors_deletions() -> Result<()> {
    let file = br#"{"$$indexCreated":{"fieldName":"value"}}
{"_id":"1","name":"old name","content":{}}
{"_id":"2","name":"remove","content":{"KeyA":{"data":[{"startTime":1,"endTime":2}]}}}
{"_id":"1","name":"copy","m_Identifier":"1","content":{"ShiftRight":{"data":[{"startTime":0,"endTime":53}]},"KeyC":{"data":[{"startTime":0,"endTime":10}]}}}
{"_id":"2","$$deleted":true}"#;
    let mut warnings = vec![];
    let got = parse("MacroDB.db", file, &mut warnings)?.unwrap();
    assert!(warnings.is_empty());
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "copy");
    assert_eq!(
        got[0].steps,
        [
            Step::Down(229),
            Step::Down(6),
            Step::Delay(10),
            Step::Up(6),
            Step::Delay(43),
            Step::Up(229)
        ]
    );
    Ok(())
}

#[test]
fn core_one_export_distinguishes_dom_mouse_numbers_from_keyboard_digits() -> Result<()> {
    let mut warnings = vec![];
    let export = br#"{"exportVersion":1,"filename":"Glorious_Macro","value":{"name":"Click + 1","value":0,"m_Identifier":"1744921400000","content":{
        "2":{"targetIndex":0,"data":[{"startTime":1,"endTime":35,"isDown":false}]},
        "Digit1":{"targetIndex":1,"data":[{"startTime":20,"endTime":24,"isDown":false}]}
    }}}"#;
    let got = parse("Glorious_Macro.json", export, &mut warnings)?.unwrap();
    assert_eq!(
        got[0].steps,
        [
            Step::Buttons(2),
            Step::Delay(19),
            Step::Down(30),
            Step::Delay(4),
            Step::Up(30),
            Step::Delay(11),
            Step::Buttons(0)
        ]
    );
    assert!(warnings.is_empty());
    for (button, mouse) in [("0", 0), ("1", 2), ("2", 1), ("3", 3), ("4", 4)] {
        assert!(matches!(input(button)?, Input::Mouse(k) if k == mouse));
    }
    assert!(matches!(input("Digit0")?, Input::Key(39)));
    assert!(matches!(input("IntlBackslash")?, Input::Key(49)));
    assert!(matches!(input("BackslashLeft")?, Input::Key(100)));
    Ok(())
}

#[test]
fn version_one_json_and_incomplete_recordings() -> Result<()> {
    let mut warnings = vec![];
    let doc = json!({"exportVersion":1,"value":{"name":"Back","m_Identifier":"1","content":{
        "mouse_back":{"data":[{"inputName":"mouse_back","startTime":3,"endTime":44}]}
    }}});
    let got = parse("Back.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
    assert_eq!(
        got[0].steps,
        [Step::Buttons(8), Step::Delay(41), Step::Buttons(0)]
    );
    let mut bad = current();
    bad["schedule"]["entries"][1]["actions"][0]["endTime"] = json!(-1);
    let doc = json!({"macros":[bad, current()]});
    let got = parse("Macros.json", &serde_json::to_vec(&doc)?, &mut warnings)?.unwrap();
    assert_eq!(got.len(), 1);
    assert!(warnings[0].contains("incomplete"));
    assert!(parse("MacroDB.db", br#"{"_id":"ok"}{"truncated""#, &mut warnings).is_err());
    assert!(
        parse(
            "backup.json",
            br#"{"macros":[{"name":"schedule","steps":[]}]}"#,
            &mut warnings
        )?
        .is_none()
    );
    Ok(())
}
