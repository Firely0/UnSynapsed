use super::*;
use serde_json::json;

#[test]
fn require_exclusive_control_restore_and_one_to_five_unambiguous_labels() {
    let hello = json!({
        "bridge": "Room - RGB",
        "zones": ["A", "B", "Center", "Right", "Left"],
        "rate": 30,
        "restore": true,
        "exclusive": true
    });
    let parse = |data| serde_json::from_value::<Greeting>(data).ok()?.offer();
    let good = parse(hello.clone()).unwrap();
    assert_eq!(good.rate, 30);
    assert!(good.accepts(&[5, 4, 0, 2, 2]));
    for channels in [&[0, 0, 0, 0, 0][..], &[1, 2, 3, 4, 6], &[1, 2], &[]] {
        assert!(!good.accepts(channels));
    }
    for (field, value) in [
        ("bridge", json!("")),
        ("bridge", json!("Lighting / fixture")),
        ("bridge", json!("Save\nNow")),
        ("bridge", json!(" Control")),
        ("bridge", json!("Controller ")),
        ("bridge", json!("a".repeat(33))),
        ("zones", json!([])),
        ("zones", json!(["A", "B", "C", "D", "E", "F"])),
        ("zones", json!(["A", "a"])),
        ("zones", json!(["💡"])),
        ("rate", json!(0)),
        ("rate", json!(31)),
        ("rate", json!(true)),
        ("rate", json!(1.5)),
        ("restore", json!(false)),
        ("exclusive", json!(false)),
        ("origin", json!("https://example.invalid")),
        ("endpoint", json!("127.0.0.1")),
    ] {
        let mut bad = hello.clone();
        bad[field] = value;
        assert!(parse(bad).is_none());
    }
}

#[test]
fn accept_boundary_rates_with_a_single_zone_but_never_coerce_fields() {
    for rate in [1, 30] {
        let mut hello = json!({
            "bridge": "Test",
            "zones": ["a".repeat(32)],
            "rate": rate,
            "restore": true,
            "exclusive": true
        });
        let candidate: Greeting = serde_json::from_value(hello.clone()).unwrap();
        assert!(candidate.offer().unwrap().accepts(&[1]));
        hello["restore"] = json!(1);
        assert!(serde_json::from_value::<Greeting>(hello).is_err());
    }
    for packet in [
        r#"{"seq":1,"seq":2,"ack":"waiting"}"#,
        r#"{"seq":1,"ack":"idle","ack":"waiting"}"#,
        r#"{"seq":1,"ack":"ok"}"#,
        r#"{"seq":1,"ack":"waiting","zones":["A"]}"#,
    ] {
        assert!(serde_json::from_str::<Receipt>(packet).is_err());
    }
}
