use super::*;
use crate::catalog::PRODUCTS;
use serde_json::json;
#[test]
fn controller_menus_only_offer_playable_sources_for_the_current_connection() {
    let mut wired = BTreeSet::new();
    for p in PRODUCTS.values().filter(|p| supported(p.model)) {
        let mut analog = 0;
        for b in &p.layout().buttons {
            for port in [Port::Controller, Port::Joystick] {
                if !port.editable(p, b) || digital(p, b) {
                    continue;
                }
                assert_eq!(p.pid, p.model);
                assert!(!p.bluetooth);
                assert!(depth::original(p, b).is_ok(), "{} {}", p.name, b.id);
                assert!(!matches!(
                    b.input.as_str(),
                    "KEY_ESC" | "KEY_CAPS_LOCK" | "KEY_LEFT_SHIFT"
                ));
                analog += 1;
            }
            if depth::editable(p, b) {
                assert!(depth::live(p) && depth::original(p, b).is_ok());
            }
        }
        if analog > 0 {
            wired.insert(p.pid);
        }
    }
    for pid in [0x244, 0x266, 0x282, 0x2eb, 0x2f4] {
        assert!(wired.contains(&pid), "{pid:04X}");
    }
    assert!(actuation::rapid(0x2f5));
    for pid in [0x2f5, 0x2f6] {
        assert!(!depth::live(&PRODUCTS[&pid]));
        assert!(!wired.contains(&pid));
    }
}
#[test]
fn sensor_curves_match_the_factory_points() {
    for (model, x, y) in [(719, 13640, 86), (614, 22000, 85), (742, 9550, 86)] {
        let curve = Curve::preset(model, 0);
        assert_eq!(curve.value(x), y);
        assert_eq!(curve.value(0), 0);
        assert_eq!(curve.value(limits(model).1), 255);
        for id in 0..5 {
            let c = Curve::preset(model, id);
            assert!(c.valid(model));
            assert_eq!(c.index(model), id);
            let mut last = 0;
            for n in (0..=40000).step_by(10) {
                let value = c.value(n);
                assert!(value >= last);
                last = value;
            }
        }
    }
    assert_eq!(Curve::preset(742, 3).value(1000), 176);
}
#[test]
fn controller_import_preserves_custom_points_and_axis_signs() {
    let g = json!({"outputType":"controllerGroup","controllerGroup":{"controllerAssignment":"LEFT_JS_UP","controllerMode":{"isAnalog":true},"analogSensitivityList":{"analogSensitivityAssignment":[{"x":0.1,"y":0},{"x":1.3333,"y":34},{"x":2,"y":118},{"x":4,"y":255}]}}});
    let m = Mapping::import(719, &g).unwrap();
    assert_eq!(m.target, Destination::Controller(Control::Lu));
    assert_eq!(m.curve.value(13333), 34);
    assert!(Mapping::import(742, &g).is_err());
    let mut j = json!({"outputType":"joystickGroup","joystickGroup":{"joystickMode":"axes","joystickAxisAssignment":{"X":128,"Y":-128}}});
    assert_eq!(
        Mapping::import(719, &j).unwrap().target,
        Destination::Axis(Direction::Ne)
    );
    j["joystickGroup"]["joystickMode"] = json!("button");
    j["joystickGroup"]["joystickButtonAssignment"] = json!("04");
    assert_eq!(
        Mapping::import(719, &j).unwrap().target,
        Destination::Button(4)
    );
    j["joystickGroup"]["joystickButtonAssignment"] = json!("25");
    assert!(Mapping::import(719, &j).is_err());
}
#[test]
fn one_local_output_per_target_and_legacy_rows_read_unchanged() {
    let p = &PRODUCTS[&719];
    let mut map = depth::Mappings::default();
    let m = depth::Action::Pad(Mapping::new(p.model, Destination::Controller(Control::Lt)));
    map.0.insert("KEY_A".into(), m.clone());
    map.validate(p).unwrap();
    map.0.insert("KEY_D".into(), m);
    assert!(map.validate(p).is_err());
    let mut stroke = depth::Stroke::new(p.model);
    stroke.rows[0].key = 9;
    stroke.rows[0].span(1, 3);
    let v = json!({"KEY_D":stroke});
    let older: depth::Mappings = serde_json::from_value(v).unwrap();
    assert_eq!(older.0["KEY_D"].keys(), Some(&stroke));
    map.0.extend(older.0);
    map.validate(p).unwrap();
    assert_eq!(
        serde_json::from_slice::<depth::Mappings>(&serde_json::to_vec(&map).unwrap()).unwrap(),
        map
    );
}
