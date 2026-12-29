use super::*;
use crate::{catalog::PRODUCTS, chroma::testing::color, studio::layout};
use serde_json::json;

fn sample(frame: &Frame, model: u16, edition: u8, id: u16) -> Rgb {
    let map = layout::find(model, edition).unwrap();
    let (index, cell) = map
        .cells
        .iter()
        .enumerate()
        .find(|(_, c)| c.id == id)
        .unwrap();
    frame.cell(map, cell, index)
}

fn numbered(kind: Kind, rows: usize, cols: usize) -> Frame {
    let data = (0..rows * cols).map(|i| [i as u8 + 1, 0, 0]).collect();
    Frame::from_plane(kind, rows, cols, data).unwrap()
}

#[test]
fn desktop_samples_edges_centers_and_clockwise_mat_without_color_conversion_loss() {
    let kinds = Kind::ALL.into_iter().collect();
    let pixels: Vec<_> = (0..19)
        .map(|y| (0..37).map(|x| 0x440000 | y << 8 | x).collect::<Vec<_>>())
        .collect();
    let mut body = json!({"effect":"CHROMA_CUSTOM","param":pixels});
    let frames = Frame::desktop(&kinds, &body).unwrap();
    let get = |kind| frames.iter().find(|f| f.kind == kind).unwrap();
    for (kind, h, w) in [
        (Kind::Keyboard, 8, 24),
        (Kind::Keypad, 4, 5),
        (Kind::Mouse, 9, 7),
    ] {
        let (rows, cols, data) = get(kind).plane().unwrap();
        assert_eq!((rows, cols), (h, w));
        assert_eq!(data[0], [0, 0, 0x44]);
        assert_eq!(data[h * w - 1], [36, 18, 0x44]);
    }
    assert_eq!(get(Kind::Mouse).zone(1, 0, 1), [18, 5, 0x44]);
    assert_eq!(get(Kind::Headset).zone(17, 0, 2), [0, 9, 0x44]);
    assert_eq!(get(Kind::Headset).zone(16, 1, 2), [36, 9, 0x44]);
    assert_eq!(get(Kind::Link).zone(0, 0, 1), [18, 9, 0x44]);
    for (i, x, y) in [(0, 36, 0), (5, 36, 18), (10, 0, 18), (15, 0, 0)] {
        assert_eq!(get(Kind::Mousepad).zone(0, i, 20), [x, y, 0x44]);
    }
    body["param"][18][36] = json!(-1);
    assert!(Frame::desktop(&kinds, &body).is_none());
    body["param"][18].as_array_mut().unwrap().pop();
    assert!(Frame::desktop(&kinds, &body).is_none());
    assert!(Frame::desktop(&kinds, &json!({"effect":"CHROMA_CUSTOM2","param":pixels})).is_none());
}

#[test]
fn padded_generic_effects_are_fully_validated_and_confined_to_model_endpoints() {
    let input: Vec<_> = (0..30)
        .map(|y| (0..30).map(|x| 0x880000 | y << 8 | x).collect::<Vec<_>>())
        .collect();
    let mut body = json!({"effect":"CHROMA_CUSTOM", "param":input});
    for (kind, rows, cols) in [
        (Kind::Keyboard, 6, 22),
        (Kind::Keypad, 4, 5),
        (Kind::Mouse, 1, 30),
        (Kind::Mousepad, 1, 20),
        (Kind::Link, 1, 5),
        (Kind::Headset, 1, 5),
    ] {
        assert!(Frame::parse(kind, &body).is_none());
        let frame = Frame::device(kind, &body).unwrap();
        let (r, c, pixels) = frame.plane().unwrap();
        assert_eq!((r, c), (rows, cols));
        for (i, &pixel) in pixels.iter().enumerate() {
            assert_eq!(pixel, [(i % cols) as u8, (i / cols) as u8, 0x88]);
        }
    }
    for error in [json!(0x1000000), json!(-1), json!(1.5), json!(null)] {
        body["param"][29][29] = error;
        assert!(Frame::device(Kind::Keyboard, &body).is_none());
    }
    body["param"][29].as_array_mut().unwrap().pop();
    assert!(Frame::device(Kind::Mouse, &body).is_none());
    let mouse = json!({"effect":"CHROMA_CUSTOM","param":vec![vec![0;7];9]});
    assert!(Frame::parse(Kind::Mouse, &mouse).is_none());
    assert!(Frame::device(Kind::Mouse, &mouse).is_some());
}

#[test]
fn chroma_common_extended_keyboard_preserves_the_border_and_validates_every_pixel() {
    let mut cells = [[0; 24]; 8];
    cells[3][4] = 0x123456; // W with a one-cell border.
    cells[7][23] = 0x987654;
    let mut body = json!({"effect":"CHROMA_CUSTOM","param":cells});
    for parse in [Frame::parse, Frame::device] {
        let frame = parse(Kind::Keyboard, &body).unwrap();
        let (rows, cols, pixels) = frame.plane().unwrap();
        assert_eq!((rows, cols, pixels[191]), (8, 24, [0x54, 0x76, 0x98]));
        assert_eq!(sample(&frame, 0x0227, 1, 0x202), [0x56, 0x34, 0x12]);
    }
    assert!(Frame::unity(Kind::Keyboard, "custom", &body["param"]).is_none());
    body["param"][7][23] = json!(0x1000000);
    assert!(Frame::parse(Kind::Keyboard, &body).is_none());
    body["param"][7].as_array_mut().unwrap().pop();
    assert!(Frame::parse(Kind::Keyboard, &body).is_none());
    body["param"].as_array_mut().unwrap().pop();
    assert!(Frame::parse(Kind::Keyboard, &body).is_none());
}

#[test]
fn html5_keyboard_sample_accepts_exactly_one_duplicated_pair_of_planes() {
    use crate::chroma::{Feed, api::Session, testing::registration};
    let feed = Feed::default();
    let mut app = Session::open(&feed, &registration("HTML5", "application")).unwrap();
    let path = "/chromasdk/keyboard";
    let mut keys = [[0; 22]; 6];
    keys[2][3] = 0x010000ff;
    let pair = json!({"color":vec![vec![7;22];6],"key":keys});
    let duplicate = |value: &Value| json!({"color":value,"key":value});
    let wrapped = duplicate(&pair);
    let effect = |param| json!({"effect":"CHROMA_CUSTOM_KEY","param":param});
    let body = effect(wrapped.clone());
    let saved = app.command("POST", path, &body);
    assert_eq!(saved["result"], 0);
    assert!(!feed.snapshot().active());
    for (target, data) in [(path, &body), ("/chromasdk/effect", &saved)] {
        assert_eq!(app.command("PUT", path, &color(0))["result"], 0);
        assert_eq!(app.command("PUT", target, data)["result"], 0);
        let snapshot = feed.snapshot();
        let frame = &snapshot.get(Kind::Keyboard).unwrap().frame;
        assert_eq!(sample(frame, 0x0227, 1, 0x202), [255, 0, 0]);
        assert_eq!(sample(frame, 0x0227, 1, 0x302), [7, 0, 0]);
    }
    let mut mismatch = wrapped.clone();
    mismatch["key"]["key"][2][3] = json!(0);
    let mut extra = pair.clone();
    extra["led"] = json!(1);
    let mut bad = pair;
    bad["key"][5][21] = json!(0x02000000);
    for invalid in [
        mismatch,
        duplicate(&extra),
        duplicate(&bad),
        duplicate(&wrapped),
    ] {
        let data = effect(invalid);
        for method in ["PUT", "POST"] {
            assert_eq!(app.command(method, path, &data)["result"], 87);
        }
    }
}

#[test]
fn constructing_a_plane_cannot_bypass_shape_checks() {
    for kind in Kind::ALL {
        for (h, w) in [(0, 0), (usize::MAX, usize::MAX), (1, 1), (6, 22), (9, 7)] {
            assert!(Frame::from_plane(kind, h, w, Box::new([])).is_none());
        }
    }
    let old = numbered(Kind::Mousepad, 1, 15);
    let (_, cols, data) = old.plane().unwrap();
    assert_eq!(cols, 20);
    assert_eq!(data[14], [15, 0, 0]);
    assert_eq!(data[15..], [[0; 3]; 5]);
    let row = json!({"effect":"CHROMA_CUSTOM","param":[vec![1;15]]});
    assert_eq!(
        Frame::parse(Kind::Mousepad, &row).unwrap().zone(0, 14, 20),
        [1, 0, 0]
    );
}

#[test]
fn hotkey_overlay_keeps_solid_or_extended_background_and_other_key_masks_immutable() {
    let mut keys = [None; 6 * 22];
    let (r, c) = key_coordinate(26).unwrap(); // W
    keys[r * 22 + c] = Some([0; 3]);
    let base = Frame::parse(Kind::Keyboard, &color(0x123456)).unwrap();
    let masked = base.with_keys(&keys).unwrap();
    let w = |f| sample(f, 0x0227, 1, 0x202);
    let a = |f| sample(f, 0x0227, 1, 0x302);
    assert_eq!(w(&base), [0x56, 0x34, 0x12]);
    assert_eq!(w(&masked), [0; 3]);
    assert_eq!(a(&masked), w(&base));
    assert!(base.with_keys(&keys[..131]).is_none());
    assert!(numbered(Kind::Mouse, 9, 7).with_keys(&keys).is_none());

    let mut prior = [[0; 22]; 6];
    prior[3][2] = 0x01000011;
    prior[2][3] = 0x01000022;
    let mut background = [[7; 24]; 8];
    background[0][0] = 9;
    let old = Frame::parse(
        Kind::Keyboard,
        &json!({
            "effect":"CHROMA_CUSTOM2","param":{"color":background,"key":prior}
        }),
    )
    .unwrap();
    let new = old.with_keys(&keys).unwrap();
    assert_eq!(w(&old), [0x22, 0, 0]);
    assert_eq!(w(&new), [0; 3]);
    assert_eq!(a(&new), [0x11, 0, 0]);
    assert_eq!(sample(&new, 0x0227, 1, 0x303), [7, 0, 0]);
    assert_eq!(sample(&new, 0x0226, 1, 0), [9, 0, 0]);
}

#[test]
fn iso_jis_pause_and_fn_overrides_follow_their_logical_keys() {
    let base = Frame::parse(Kind::Keyboard, &color(0)).unwrap();
    let keys: Vec<_> = (1..=132).map(|i| Some([i, 0, 0])).collect();
    let frame = base.with_keys(&keys).unwrap();
    let check = |model, edition, id, r: u8, c: u8| {
        assert_eq!(
            sample(&frame, model, edition, id),
            [r * 22 + c + 1, 0, 0],
            "{model:04X}.{edition} LED {id:04X}"
        );
    };
    check(0x0227, 1, 0x20d, 2, 14);
    check(0x0227, 3, 0x30d, 3, 13);
    check(0x0227, 3, 0x401, 4, 2);
    check(0x0227, 1, 0x011, 0, 17);
    check(0x0227, 1, 0x50c, 5, 12);
    check(0x0257, 1, 0x40b, 5, 12);
    check(0x0233, 1, 0x501, 5, 12);
    for (id, hid, row, col) in [
        (0x10d, 0x89, 0, 21),
        (0x40c, 0x87, 4, 13),
        (0x503, 0x8b, 5, 4),
        (0x509, 0x8a, 5, 9),
        (0x50a, 0x88, 5, 10),
    ] {
        let map = layout::find(0x0227, 12).unwrap();
        assert_eq!(
            map.cells.iter().find(|c| c.id == id).unwrap().key,
            Some(hid)
        );
        check(0x0227, 12, id, row, col);
    }
    for (edition, _) in layout::variants(0x0266) {
        check(0x0266, edition, 0x203, 2, 3);
        check(0x0266, edition, 0x303, 3, 2);
        check(0x0266, edition, 0x411, 4, 16);
        check(0x0266, edition, 0x50d, 5, 12);
    }
    check(0x0266, 3, 0x30e, 3, 13);
    check(0x0266, 12, 0x10e, 0, 21);
    check(0x0266, 12, 0x40d, 4, 13);
    for model in layout::models().filter(|m| Kind::for_product(&PRODUCTS[m]) == Kind::Keyboard) {
        for (edition, map) in layout::variants(model) {
            for c in map.visible().filter_map(|c| c.key) {
                let (r, col) = key_coordinate(c)
                    .unwrap_or_else(|| panic!("{model:04X}.{edition} HID {c:02X}"));
                assert!(r < 6 && col < 22);
            }
        }
    }
}

#[test]
fn reduced_keyboard_zones_blend_only_their_share_of_the_canvas() {
    let base = Frame::parse(Kind::Keyboard, &color(0)).unwrap();
    let mut keys = [None; 132];
    keys[2 * 22 + 3] = Some([30, 110, 70]);
    let frame = base.with_keys(&keys).unwrap();
    assert_eq!(sample(&frame, 0x023f, 1, 0), [30, 110, 70]);
    assert_eq!(sample(&frame, 0x028f, 1, 1), [30, 110, 70]);
    assert_eq!(sample(&frame, 0x028f, 1, 2), [0; 3]);
}

#[test]
fn all_mouse_strip_addresses_are_reachable_and_bottom_leds_use_the_bottom_row() {
    let old = numbered(Kind::Mouse, 1, 30);
    let new = numbered(Kind::Mouse, 9, 7);
    for i in 0..7u16 {
        let left = i << 8;
        let right = left + 4;
        assert_eq!(sample(&old, 0x0059, 0, left)[0], 5 + i as u8);
        assert_eq!(sample(&old, 0x0059, 0, right)[0], 12 + i as u8);
        assert_eq!(sample(&new, 0x0059, 0, left)[0], 8 + 7 * i as u8);
        assert_eq!(sample(&new, 0x0059, 0, right)[0], 14 + 7 * i as u8);
    }
    for i in 0..5u16 {
        assert_eq!(sample(&new, 0x00e2, 0, 0x600 + i)[0], 58 + i as u8);
    }
    assert_eq!(sample(&new, 0x0086, 0, 0x700)[0], 50);
    assert_eq!(sample(&new, 0x0086, 0, 0x304)[0], 56);
    assert_eq!(sample(&new, 0x008d, 0, 0x304)[0], 32);
    assert_eq!(new.zone(1, 0, 1)[0], 18);
    assert_eq!(new.zone(4, 0, 1)[0], 53);
}

#[test]
fn three_sided_mats_and_folded_strips_retain_distinct_clockwise_samples() {
    let legacy = numbered(Kind::Mousepad, 1, 15);
    let full = numbered(Kind::Mousepad, 1, 20);
    for (model, n) in [
        (0x0c04, 15),
        (0x0c08, 15),
        (0x0f08, 15),
        (0x0f0d, 15),
        (0x0f2b, 15),
        (0x0f12, 12),
        (0x0f28, 12),
        (0x0f6a, 12),
    ] {
        let map = layout::find(model, 0).unwrap();
        let mut addresses = std::collections::BTreeSet::new();
        for (i, cell) in map.cells.iter().enumerate() {
            let address = full.cell(map, cell, i)[0];
            assert!(addresses.insert(address), "{model:04X} duplicate {address}");
            assert_eq!(
                legacy.cell(map, cell, i)[0],
                if address <= 15 { address } else { 0 }
            );
        }
        assert_eq!(addresses.range(1..=15).count(), n);
    }
    for i in 0..5u16 {
        assert_eq!(sample(&full, 0x0c04, 0, i * 0x200 + 6)[0], 1 + i as u8);
        assert_eq!(sample(&full, 0x0c04, 0, 0x805 - i)[0], 6 + i as u8);
        assert_eq!(sample(&full, 0x0c04, 0, 0x800 - i * 0x200)[0], 11 + i as u8);
    }
    assert_eq!(sample(&full, 0x0f0d, 0, 0x90e)[0], 1);
    assert_eq!(sample(&full, 0x0f0d, 0, 0x900)[0], 15);
}

#[test]
fn wide_mat_projects_every_flash_and_keeps_all_nineteen_segments_distinct() {
    let map = layout::find(0x0c05, 0).unwrap();
    let render = |frame: &Frame| {
        map.cells
            .iter()
            .enumerate()
            .map(|(i, c)| frame.cell(map, c, i))
            .collect::<Vec<_>>()
    };
    for n in [15, 20] {
        for pos in 0..n {
            let mut pixels = vec![[0; 3]; n];
            pixels[pos] = [0x3d, 0, 0];
            let f = Frame::from_plane(Kind::Mousepad, 1, n, pixels.into()).unwrap();
            assert!(render(&f).contains(&[0x3d, 0, 0]), "missing {pos} of {n}");
        }
    }
    let pixels = (1..=20).map(|i| [i * 10, 0, 0]).collect();
    let f = Frame::from_plane(Kind::Mousepad, 1, 20, pixels).unwrap();
    let colors: std::collections::BTreeSet<_> = render(&f).into_iter().collect();
    assert_eq!(colors.len(), 19);
    assert_eq!(sample(&f, 0x0c05, 0, 0x208)[0], 30);
    assert_eq!(sample(&f, 0x0c05, 0, 0x401)[0], 110);
    assert_eq!(sample(&f, 0x0c05, 0, 0x001)[0], 150);
    assert_eq!(sample(&f, 0x0c05, 0, 0x007)[0], 200);
}

#[test]
fn hdk_flashes_survive_zone_playback_and_leave_dark_strips_off() {
    let mut colors = [[0u32; 30]; 30];
    colors[3][15] = 0x123456;
    let body = json!({"effect":"CHROMA_CUSTOM","param":colors});
    let frame = Frame::hdk(&body).unwrap();
    let flash = [0x56, 0x34, 0x12];
    assert_eq!(sample(&frame, 0x0f09, 0, 0x100), flash);
    assert_eq!(sample(&frame, 0x0f09, 0, 0x101), [0; 3]);
    assert_eq!(frame.zone(0, 0, 1), flash);
    assert_eq!(frame.zone(0, 3, 4), flash);
    assert_eq!(frame.zone(0, 2, 4), [0; 3]);
    // Another Link model reads only the first five entries of row zero.
    let generic = Frame::device(Kind::Link, &body).unwrap();
    assert_eq!(generic.zone(0, 3, 4), [0; 3]);
    let link = Frame::hdk(&json!({"effect":"CHROMA_CUSTOM","param":[1,2,3,4,5]})).unwrap();
    assert_eq!(link.zone(0, 0, 1), [1, 0, 0]);
    assert_eq!(sample(&link, 0x0f09, 0, 0x11f), [5, 0, 0]);
}

#[test]
fn link_isolated_light_and_single_zone_keep_base_while_strips_use_overlays() {
    let frame = numbered(Kind::Link, 1, 5);
    assert_eq!(sample(&frame, 0x0f1a, 0, 0)[0], 1);
    assert_eq!(sample(&frame, 0x0f1a, 0, 0x100)[0], 2);
    assert_eq!(sample(&frame, 0x0f1a, 0, 0x10e)[0], 5);
    assert_eq!(sample(&frame, 0x0c01, 0, 0)[0], 1);
    for segment in 0..4u16 {
        for row in [0, 0x100] {
            assert_eq!(
                sample(&frame, 0x0f09, 0, row + 8 * segment)[0],
                segment as u8 + 2
            );
        }
    }
}
