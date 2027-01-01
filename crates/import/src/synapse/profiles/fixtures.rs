//! Synthetic profile records shared with tests of the interface.
use super::*;
use serde_json::json;

pub fn envelope(name: &str, data: Value) -> Result<Value> {
    use base64::prelude::*;
    let body = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&data)?);
    let hash = format!(
        "{:x}",
        md5::compute(serde_json_canonicalizer::to_vec(&data)?)
    );
    Ok(json!({"name":name,"payload":body,"hash":hash}))
}

pub fn doc(path: &str, body: Value) -> Value {
    json!({"path":path,"common":{"body":json!({"payload":body.to_string()}).to_string()}})
}

pub fn example() -> Value {
    json!({
        "guid":"id","name":"First","brightness":{"isEnabled":true,"value":25},
        "quickEffects":{"selectedEffectId":1,"selectedEffectSetting":{"color1":"#00ff00"}},
        "dpi":{"x":1800,"y":1900},
        "dpiStages":{"enable":false,"count":2,"active":2,"stages":[{"x":400,"y":400},{"x":800,"y":800}]},
        "pollingRateWireless":1000,"inGamePollingRate":{"wireless":8000,"state":1},
        "lowPowerMode":5,"powerSavingValue":7,"scrollWheel":{"scrollMode":"Tactile","disabledModes":[],"accelerationLevel":1,"smartReelLevel":2,"smartReelEnabled":true},
        "mappings":[],"sidePanelMappings":{"12ButtonSide":[
            {"inputID":"KEY_2","outputType":"macroGroup","macroGroup":{"guid":"g","macroPlaybackOption":"Once","repeatCount":2}},
            {"inputID":"KEY_1","isHyperShift":true,"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_4","modifiers":[]}}
        ]}
    })
}

pub fn mouse_records() -> (Vec<Value>, Vec<Value>) {
    let docs = vec![
        json!({"path":"/account/devices/231/profiles/","common":{"itemsMap":{"id":true,"removed":false}}}),
        doc("/account/devices/231/profiles/id", example()),
        doc(
            "/account/devices/231/deviceMetadatas/1",
            json!({"activeProfileGuid":"id"}),
        ),
    ];
    let ms = vec![
        json!({"guid":"g","name":"Exact name","appEngine":{"events":[
            {"type":"keyboard","flag":0,"scancode":30},
            {"type":"delay","ms":20},
            {"type":"keyboard","flag":1,"scancode":30}
        ]}}),
    ];
    (docs, ms)
}

pub fn convert(lib: &Library, docs: &[Value], macros: &[Value]) -> Result<(Library, String)> {
    let read = |store: &str, _: &mut Vec<String>| match store {
        "nodes" => Ok(docs.to_vec()),
        "macros" => Ok(macros.to_vec()),
        "editorProfiles" => Ok(Vec::new()),
        _ => panic!("Unexpected store {store}"),
    };
    welcome::stage_selected(lib, true, false, &Default::default(), None, read)
}

pub fn imported_mouse() -> Result<Library> {
    let (docs, ms) = mouse_records();
    convert(&Library::default(), &docs, &ms).map(|v| v.0)
}

/// The same three immutable stores used by the interactive database review.
pub fn installed(docs: Vec<Value>, macros: Vec<Value>, folders: Vec<Value>) -> Snapshot {
    let mut snapshot = Snapshot::default();
    for (name, rows) in [
        ("nodes", docs),
        ("macros", macros),
        ("editorProfiles", folders),
    ] {
        snapshot.stores.insert(
            name.into(),
            Store {
                rows: Ok(rows),
                warnings: vec![],
            },
        );
    }
    snapshot
}
