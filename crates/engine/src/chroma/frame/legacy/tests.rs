use super::*;
use crate::{
    catalog::PRODUCTS,
    chroma::{
        Feed,
        api::Session,
        testing::{color, registration},
    },
};
use serde_json::json;
use std::time::Duration;

fn patch(led: u32, value: Value) -> Value {
    json!({"effect":"USC_MOUSE_LED", "param":{"led":led, "value":value}})
}

#[test]
fn single_led_updates_preserve_the_other_sixteen_addresses_and_bottom_row() {
    const V2: [usize; MOUSE_LEDS] = [
        17, 52, 31, 7, 14, 21, 28, 35, 42, 49, 13, 20, 27, 34, 41, 48, 55,
    ];
    let now = Instant::now();
    let mouse = Address(Kind::Mouse, None);
    for (rows, cols) in [(1, 30), (9, 7)] {
        let base: Box<[_]> = (0..rows * cols).map(|i| [i as u8, 0, 0]).collect();
        let original = Arc::new(Frame::from_plane(Kind::Mouse, rows, cols, base.clone()).unwrap());
        let mut live = BTreeMap::from([(mouse, Canvas::fixed(original.clone()))]);
        let mut expected = base.clone();
        for (index, &modern) in V2.iter().enumerate() {
            let led = index + 1;
            let update = patch(led as u32, color(0x00_ff_00 + led as u32));
            let program = Program::parse(Kind::Mouse, &update).unwrap();
            assert!(program.apply(mouse, &mut live, now));
            expected[if rows == 1 { led } else { modern }] = [led as u8, 255, 0];
            let frame = live[&mouse].sample(now);
            assert_eq!(frame.plane().unwrap().2, &*expected);
        }
        assert_eq!(original.plane().unwrap().2, &*base);
    }
}

#[test]
fn a_stored_led_uses_the_callers_current_base_and_preserves_model_overrides() {
    let feed = Feed::default();
    let mut a = Session::open(&feed, &registration("A", "game")).unwrap();
    let mut b = Session::open(&feed, &registration("B", "game")).unwrap();
    let path = "/chromasdk/mouse";
    let guid = "/chromasdk/devid=77834867-3237-4A9F-AD77-4A46C4183003";
    let activate = "/chromasdk/effect";
    let zones = |model| {
        let snap = feed.snapshot();
        let frame = &snap.product(&PRODUCTS[&model]).unwrap().frame;
        [frame.zone(1, 0, 2), frame.zone(4, 1, 2)]
    };
    let red = [255, 0, 0];
    let blue = [0, 0, 255];
    let green = [0, 255, 0];
    let led = patch(1, color(255));
    assert_eq!(a.command("PUT", path, &color(0x00ff00))["result"], 0);
    let saved = b.command("POST", path, &led);
    assert_eq!(saved["result"], 0);
    assert_eq!(b.command("PUT", activate, &saved)["result"], 50);
    assert_eq!(b.command("PUT", path, &led)["result"], 50);
    assert_eq!(zones(0x005c), [green; 2]);
    assert_eq!(b.command("PUT", path, &color(0xff0000))["result"], 0);
    assert_eq!(b.command("PUT", guid, &color(0x00ff00))["result"], 0);
    assert_eq!(b.command("PUT", activate, &saved)["result"], 0);
    assert_eq!(zones(0x005c), [red, green]);
    assert_eq!(zones(0x0043), [red, blue]);
    assert_eq!(b.command("PUT", path, &color(0xffffff))["result"], 0);
    assert_eq!(zones(0x005c), [[255; 3]; 2]);
    assert_eq!(b.command("PUT", activate, &saved)["result"], 0);
    assert_eq!(b.command("DELETE", activate, &saved)["result"], 0);
    assert_eq!(zones(0x005c), [red, [255; 3]]);
    drop(b);
    assert_eq!(zones(0x005c), [green; 2]);
}

#[test]
fn legacy_animations_restart_on_activation_and_leave_other_leds_running() {
    let mut frames = BTreeMap::new();
    let mouse = Address(Kind::Mouse, None);
    let t = Instant::now();
    let spectrum =
        Program::parse(Kind::Mouse, &json!({"effect":"CHROMA_SPECTRUMCYCLING"})).unwrap();
    let off = Program::parse(Kind::Mouse, &patch(2, json!({"effect":"CHROMA_NONE"}))).unwrap();
    let sample = |canvas: &Canvas, ms| {
        let at = canvas.sample(t + Duration::from_millis(ms));
        [at.zone(1, 0, 2), at.zone(4, 1, 2)]
    };
    assert!(spectrum.apply(mouse, &mut frames, t));
    assert_eq!(sample(&frames[&mouse], 0), [[255, 0, 0]; 2]);
    assert!(off.apply(mouse, &mut frames, t + Duration::from_secs(1)));
    assert_eq!(sample(&frames[&mouse], 4000), [[0, 255, 0], [0; 3]]);
    assert_eq!(sample(&frames[&mouse], 8000), [[0, 0, 255], [0; 3]]);
    assert!(spectrum.apply(mouse, &mut frames, t + Duration::from_secs(8)));
    assert_eq!(sample(&frames[&mouse], 8000), [[255, 0, 0]; 2]);
}

#[test]
fn unity_wave_direction_and_two_color_breathing_follow_the_active_canvas() {
    let t = Instant::now();
    for kind in Kind::ALL {
        let render = |effect, ms| {
            let program = Program::parse(kind, &effect).unwrap();
            let addr = Address(kind, None);
            let mut frames = BTreeMap::new();
            assert!(program.apply(addr, &mut frames, t));
            frames[&addr].sample(t + Duration::from_millis(ms))
        };
        let pair = json!({"effect":"CHROMA_BREATHING","param":{
            "type":1, "color1":255, "color2":0x00ff00, "duration":null, "direction":null
        }});
        assert_eq!(render(pair.clone(), 1500).zone(1, 0, 1), [255, 0, 0]);
        assert_eq!(render(pair.clone(), 3000).zone(1, 0, 1), [0; 3]);
        assert_eq!(render(pair, 4500).zone(1, 0, 1), [0, 255, 0]);
        let wave = |direction| {
            render(
                json!({"effect":"CHROMA_WAVE","param":{"direction":direction}}),
                0,
            )
        };
        let forward = wave(1);
        let reverse = wave(2);
        let (rows, cols, pixels) = forward.plane().unwrap();
        let opposite = reverse.plane().unwrap().2;
        assert_eq!(pixels[0], opposite[rows * cols - 1]);
        assert_ne!(pixels[0], pixels[rows * cols - 1]);
        assert_eq!(pixels[0] == pixels[1], kind == Kind::Mouse);
    }
}

#[test]
fn invalid_selectors_and_incomplete_patterns_leave_the_base_in_place() {
    let feed = Feed::default();
    let mut client = Session::open(&feed, &registration("bad", "game")).unwrap();
    let path = "/chromasdk/mouse";
    assert_eq!(client.command("PUT", path, &color(0xff))["result"], 0);
    for bad in [
        patch(0, color(0)),
        patch(18, color(0)),
        patch(1, patch(2, color(0))),
        patch(2, json!({"effect":"CHROMA_WAVE","param":{"direction":1}})),
        json!({"effect":"CHROMA_WAVE","param":{"direction":3}}),
        json!({"effect":"CHROMA_BREATHING","param":{"type":1,"color1":1}}),
        json!({"effect":"CHROMA_BREATHING","param":{"type":2,"color2":-1}}),
        json!({"effect":"CHROMA_STATIC","param":{"ledid":1,"color":0}}),
        json!({"effect":"CHROMA_SPECTRUMCYCLING","param":{"led":2}}),
        json!({"effect":"CHROMA_REACTIVE","param":{"color":1,"duration":2}}),
    ] {
        for op in ["POST", "PUT"] {
            assert_eq!(client.command(op, path, &bad)["result"], 87, "{bad}");
        }
    }
    assert_eq!(
        client.command("PUT", "/chromasdk/keyboard", &patch(1, color(0)))["result"],
        87
    );
    assert_eq!(
        feed.snapshot()
            .get(Kind::Mouse)
            .unwrap()
            .frame
            .zone(4, 1, 2),
        [255, 0, 0]
    );
}
