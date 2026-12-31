use super::*;
use crate::chroma::events::playback::HealthBar;

fn health(lit: u8) -> Action {
    let mut action = instruction(KEYBOARD, Mode::Health, "@Idle_Green", 1, "health");
    action.playback.health = Some(HealthBar {
        keys: "F1,F2,F3,F4".into(),
        lit,
    });
    action
}

fn setup() -> Library {
    let mut alert = instruction(KEYBOARD, Mode::Once, "@Idle_Red", 1, "");
    alert.playback.protected = true;
    let library = Library {
        mappings: vec![
            mapped("HealthBar_F3", vec![health(3)]),
            mapped("HealthBar_F1", vec![health(1)]),
            mapped("Alarm", vec![alert]),
            mapped(
                "Hide",
                vec![instruction(KEYBOARD, Mode::StopCategory, "health", 0, "")],
            ),
        ]
        .into(),
        ..Library::default()
    };
    assert!(commands::valid_mappings(library.mappings()));
    library
}

#[test]
fn the_latest_health_value_reappears_after_a_protected_alert_and_can_return_to_idle() {
    let bank = setup();
    let mut events = Events::default();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let send = |events: &mut Events, name: &str, ms| {
        assert_eq!(events.fire_for(&bank, "Quest", BOTH, name, at(ms)), 0);
    };
    let sample = |events: &Events, ms| {
        let mut frames = BTreeMap::new();
        events.overlay(&bank, at(ms), 1, BOTH, &mut frames);
        let keyboard = &frames[&Address(Kind::Keyboard, None)].frame;
        [58, 59, 60, 61, 62].map(|hid| key_color(keyboard, hid))
    };
    let red = [255, 0, 0];
    let green = [0, 255, 0];
    let blue = [0, 0, 255];
    let black = [0; 3];
    send(&mut events, "@Idle_Blue", 0);
    send(&mut events, "HealthBar_F3", 5);
    let report = events.last.as_ref().unwrap();
    assert_eq!(report.actions[0].operation, Operation::Health);
    assert_eq!(report.actions[0].classes, KEYBOARD);
    assert_eq!(sample(&events, 5), [green, green, green, black, blue]);
    send(&mut events, "Alarm", 10);
    assert_eq!(sample(&events, 15), [red; 5]);
    send(&mut events, "HealthBar_F1", 20);
    assert_eq!(sample(&events, 829), [red; 5]);
    assert_eq!(sample(&events, 830), [green, black, black, black, blue]);
    send(&mut events, "@Idle_Red;hotkeys=F2", 850);
    assert_eq!(sample(&events, 850), [green, red, black, black, blue]);
    send(&mut events, "Hide", 860);
    assert_eq!(sample(&events, 860), [blue, red, blue, blue, blue]);
    send(&mut events, "@ClearHotkeys", 870);
    assert_eq!(sample(&events, 870), [blue; 5]);
    assert_eq!(
        events.fire_for(&bank, "Quest", BOTH, "HealthBar_F3;hotkeys=W", at(890)),
        87
    );
    assert_eq!(sample(&events, 890), [blue; 5]);
}

#[test]
fn health_shares_backgrounds_and_yields_to_direct_publications_and_remapping() {
    let mut bank = setup();
    let feed = Feed::default();
    feed.load_library(Arc::new(bank.clone()));
    let mut low = Session::open(&feed, &testing::registration("Base", "game")).unwrap();
    let mut live = Session::open(&feed, &testing::registration("Quest", "game")).unwrap();
    let keys = || {
        let snapshot = feed.snapshot();
        let keyboard = snapshot.get(Kind::Keyboard).unwrap();
        [58, 62].map(|hid| key_color(&keyboard.frame, hid))
    };
    assert_eq!(fire(&mut low, "@Idle_Blue"), 0);
    assert_eq!(fire(&mut live, "HealthBar_F3"), 0);
    assert_eq!(keys(), [[0, 255, 0], [0, 0, 255]]);
    assert_eq!(
        feed.snapshot()
            .get(Kind::Keyboard)
            .unwrap()
            .owners()
            .count(),
        2
    );
    assert_eq!(
        live.command("PUT", "/chromasdk/keyboard", &testing::color(255))["result"],
        0
    );
    assert_eq!(keys(), [[255, 0, 0]; 2]);
    assert_eq!(fire(&mut live, "HealthBar_F1"), 0);
    assert_eq!(keys(), [[0, 255, 0], [255, 0, 0]]);
    bank.mappings = Vec::new().into();
    feed.load_library(Arc::new(bank));
    assert_eq!(keys(), [[255, 0, 0]; 2]);
    drop(live);
    assert_eq!(keys(), [[0, 0, 255]; 2]);
}

#[test]
fn health_bars_validate_class_key_order_aliases_range_and_explicit_source() {
    let valid = |rule| commands::valid_mappings(&[mapped("Check", vec![rule])]);
    assert!(valid(health(0)));
    assert!(valid(health(4)));
    assert!(!valid(health(5)));
    for names in [
        "",
        "F1, f1",
        "F1,,F2",
        "JPN_1,KOR_1",
        "A,B,F13",
        "F1\n",
        "A,B,C,D,E,F,G,H,I,J,K,L,M,N,O,P,Q,R,S,T,U,V,W",
    ] {
        let mut a = health(1);
        a.playback.health.as_mut().unwrap().keys = names.into();
        assert!(!valid(a), "{names}");
    }
    let reject = |change: fn(&mut Action)| {
        let mut a = health(2);
        change(&mut a);
        assert!(!valid(a));
    };
    reject(|a| a.playback.health = None);
    reject(|a| a.playback.mode = Mode::Loop);
    reject(|a| a.playback.fade_ms = 1);
    reject(|a| a.playback.protected = true);
    reject(|a| a.classes = BOTH);
    reject(|a| a.target.clear());
}
