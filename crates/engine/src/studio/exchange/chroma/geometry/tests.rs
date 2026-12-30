use super::*;
use serde_json::json;

fn selection(model: u16, id: &str) -> Value {
    let visual = layout::find(model, 1).unwrap().visible().nth(4).unwrap().id;
    json!({"id":id,"leds":[{"row":visual/256,"col":visual%256,"DevicePos":[222,43]}]})
}

fn mixed(second: u16) -> Value {
    json!({
        "profiles":[{
            "title":"Geometry",
            "devices":[
                {"id":"private-a","productId":619,"layout":1,"instanceId":12,"orientation":"90","x":0,"y":0,"width":300,"height":600},
                {"id":"private-b","productId":second,"layout":1,"instanceId":13,"orientation":-90,"x":1000,"y":100,"width":500,"height":300}
            ],
            "layers":[{
                "name":"tidal",
                "params":{"counterclockwise":true,"centerPointX2":100,"centerPointY2":200},
                "regions":[
                    {"params":{"color":0xFF0000},"devices":[selection(619,"private-a")]},
                    {"params":{"color":0x0000FF,"counterclockwise":false,"centerPointX":"30","centerPointY":10},
                      "devices":[selection(second,"private-b")]}
                ]
            }]
        }]
    })
}

fn entry(file: Value) -> Entry {
    let row = parse(file.to_string().as_bytes()).unwrap().remove(0);
    assert!(row.data.is_some(), "{:?}", row.notes);
    row
}

fn round_trip(t: &Timeline) {
    let bytes =
        serde_json::to_string(&Backup::new([("Room".into(), t.clone())].into()).unwrap()).unwrap();
    assert!(
        !bytes.contains("DevicePos")
            && !bytes.contains("private-")
            && !bytes.contains("instanceId")
    );
    let mut backup: Backup = serde_json::from_str(&bytes).unwrap();
    assert_eq!(backup.version, 5);
    backup.version = 4;
    assert!(backup.into_timelines().is_err());
    let out: Backup = serde_json::from_str(&bytes).unwrap();
    assert_eq!(&out.into_timelines().unwrap()["Room"], t);
}

#[test]
fn rotated_mixed_layout_keeps_region_controls_and_visual_ids() {
    let row = entry(mixed(620));
    assert!(row.notes.is_empty(), "{:?}", row.notes);
    let t = row.data.unwrap();
    assert_eq!(t.layers.len(), 2);
    for (n, (pid, turn, at, size, anchor, color)) in [
        (
            619,
            Orientation::Right,
            [-600, 0],
            [300, 600],
            [-650, -100],
            [255, 0, 0],
        ),
        (
            620,
            Orientation::Left,
            [500, -50],
            [500, 300],
            [450, 100],
            [0, 0, 255],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let layer = &t.layers[n];
        let target = Output::model(pid);
        assert_eq!(layer.target, Some(target));
        assert_eq!(t.orientation(target), turn);
        assert_eq!(t.positions[&target], at);
        assert_eq!(t.extents[&target], size);
        assert_eq!(layer.motion.canvas_center, Some(anchor));
        assert_eq!(layer.reverse, n == 0);
        assert_eq!(layer.gradient(0), color);
        let map = layout::find(pid, 1).unwrap();
        let cell = map.visible().nth(4).unwrap();
        assert_eq!(layer.pixels.as_ref().unwrap().cells, [cell.id].into());
        let local = t.local_center(layer, map);
        assert_eq!(
            t.canvas_point(layer, map, local).map(|v| v.round() as i16),
            anchor
        );
    }
    round_trip(&t);
}

#[test]
fn extra_drawings_have_local_ordinals_and_share_the_model_output() {
    let mut file = mixed(619);
    let layer = &mut file["profiles"][0]["layers"][0];
    let second = layer["regions"][1].clone();
    layer["regions"].as_array_mut().unwrap().push(second);
    let row = entry(file);
    assert!(
        !row.selected
            && row
                .notes
                .contains("Instances of the same model share a lighting output.")
    );
    let t = row.data.unwrap();
    let target = Output::model(619);
    assert_eq!(t.orientation(target), Orientation::Right);
    assert_eq!(t.layers[0].instance, None);
    assert_eq!(t.positions.len(), 1);
    let extra = t.layers[1].instance.unwrap();
    assert_eq!(extra.number, 2);
    assert_eq!(extra.orientation, Orientation::Left);
    assert_eq!(
        extra.placement,
        Some(Placement {
            center: [500, -50],
            extent: [500, 300]
        })
    );
    assert_eq!(t.layers[2].instance, Some(extra));
    assert_eq!(t.layers[2].target, Some(target));
    round_trip(&t);
    for number in [0, 1, 513] {
        let mut bad = t.clone();
        bad.layers[1].instance.as_mut().unwrap().number = number;
        assert!(bad.validate().is_err());
    }
    let mut bad = t.clone();
    bad.layers[1].instance.as_mut().unwrap().orientation = Orientation::Right;
    assert!(bad.validate().is_err());
    let mut bad = t;
    bad.layers[1]
        .instance
        .as_mut()
        .unwrap()
        .placement
        .as_mut()
        .unwrap()
        .extent[0] = 0;
    bad.layers.pop();
    assert!(bad.validate().is_err());
}

#[test]
fn bad_geometry_cannot_mix_axes_change_addresses_or_invent_a_center() {
    let mut file = mixed(620);
    let device = &mut file["profiles"][0]["devices"][0];
    device["orientation"] = json!("45");
    device["x"] = json!(1e300);
    let region = &mut file["profiles"][0]["layers"][0]["regions"][1];
    region["params"]["centerPointY"] = Value::Null;
    let row = entry(file);
    assert!(!row.selected && row.notes.contains(CENTER_NOTE));
    assert!(row.notes.contains("Invalid Studio device position"));
    assert!(
        row.notes
            .contains("Review the direction on rotated devices.")
    );
    let t = row.data.unwrap();
    assert_eq!(t.orientation(Output::model(619)), Orientation::Upright);
    assert_eq!(t.orientation(Output::model(620)), Orientation::Left);
    assert!(t.layers.iter().all(|l| l.motion.canvas_center.is_none()));
    assert_eq!(t.layers.len(), 2);
}

#[test]
fn raw_turns_are_exact_and_normalized_without_rounding() {
    for (angle, expected) in [
        (0., 0),
        (90., 90),
        (180., 180),
        (270., 270),
        (360., 0),
        (-270., 90),
        (450., 90),
    ] {
        let mut notes = BTreeSet::new();
        assert_eq!(turn(angle, &mut notes).degrees(), expected);
        assert!(notes.is_empty());
    }
    for angle in [f64::NAN, f64::INFINITY, 45., 90.01] {
        let mut notes = BTreeSet::new();
        assert_eq!(turn(angle, &mut notes), Orientation::Upright);
        assert!(notes.contains("Review the direction on rotated devices."));
    }
}
