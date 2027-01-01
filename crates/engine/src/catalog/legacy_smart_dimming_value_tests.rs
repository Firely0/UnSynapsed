use super::Value;

#[test]
fn legacy_fullscreen_only_value_round_trips() {
    let raw = r#""FullscreenOnly""#;
    let value: Value = serde_json::from_str(raw).unwrap();
    assert_eq!(value, Value::FullscreenOnly);
    assert_eq!(serde_json::to_string(&value).unwrap(), raw);
}

#[test]
fn legacy_smart_dimming_value_round_trips() {
    let raw = r#"{"SmartDimming":[true,25]}"#;
    let value: Value = serde_json::from_str(raw).unwrap();
    assert_eq!(value, Value::SmartDimming(true, 25));
    assert_eq!(serde_json::to_string(&value).unwrap(), raw);
}
