//! Dashboard preferences and offscreen input. No devices or listeners.
use super::*;
use crate::ui::test_input::button;
use crate::worker::Inventory;

fn frame(ctx: &Context, app: &mut App, width: f32, events: Vec<Event>) -> FullOutput {
    offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 2300.)),
            events,
            ..Default::default()
        },
        |ui| {
            focus::begin(ctx, app.key_navigation(), false);
            scroll_page_mode(ui, "board", true, |ui| app.overview(ui));
        },
    )
}

fn point(frame: &FullOutput, text: &str) -> Pos2 {
    frame
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {text}"))
}

fn click(ctx: &Context, app: &mut App, text: &str) {
    let pos = point(&frame(ctx, app, 1280., vec![]), text);
    frame(ctx, app, 1280., vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            ctx,
            app,
            1280.,
            vec![button(pos, PointerButton::Primary, pressed)],
        );
    }
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn movement_keeps_missing_device_slots_and_adds_new_devices_after_them() {
    let app = App::workspace(&Context::default());
    let cards: Vec<_> = [0x0258, 0x00a7, DOCK, 0x0d03]
        .map(|p| Card::new(&app, Tile::Product(p, None)))
        .into();
    let mut layout = Layout::default();
    let keys: Vec<_> = cards.iter().map(|c| c.key.clone()).collect();
    layout.order[0] = keys[..3].to_vec();
    let mut connected = vec![cards[3].clone(), cards[2].clone(), cards[0].clone()];
    layout.sort(0, &mut connected);
    let changed = layout
        .moved(
            &connected,
            Move {
                section: 0,
                from: 1,
                to: 0,
            },
        )
        .unwrap();
    assert_eq!(
        changed.order[0],
        [
            keys[2].clone(),
            keys[1].clone(),
            keys[0].clone(),
            keys[3].clone()
        ]
    );
    let mut all = cards;
    changed.sort(0, &mut all);
    assert_eq!(all[1].tile, Tile::Product(0x00a7, None));
    assert_eq!(all[3].tile, Tile::Product(0x0d03, None));
    assert!(changed.order[1].is_empty());
    assert!(
        layout
            .moved(
                &connected,
                Move {
                    section: 0,
                    from: 0,
                    to: 3
                }
            )
            .is_none()
    );
}

#[test]
fn layout_is_cosmetic_bounded_and_tolerates_future_keys() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("desktop.json");
    std::fs::write(
        &file,
        r#"{"dashboard":{"order":[["","unknown-01","unknown-01","bad%key"],["macro"]]},"other":7}"#,
    )
    .unwrap();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    assert_eq!(app.dashboard_layout().order[0], ["unknown-01"]);
    assert_eq!(
        Board::new(&app, 1280., 1.).sections[1][0].tile,
        Tile::Module(3)
    );
    let mut layout = app.dashboard_layout().clone();
    layout.order[0] = (0..LIMIT + 50).map(|i| format!("old-{i}")).collect();
    layout.sanitize();
    assert_eq!(layout.order[0].len(), LIMIT);
    let cards = [0x0258, 0x00a7].map(|p| Card::new(&app, Tile::Product(p, None)));
    let mut changed = layout
        .moved(
            &cards,
            Move {
                section: 0,
                from: 0,
                to: 1,
            },
        )
        .unwrap();
    assert_eq!(changed.order[0].len(), LIMIT);
    assert_eq!(changed.order[0].last(), Some(&cards[0].key));
    changed.collapsed[0] = true;
    assert!(app.save_dashboard_layout(changed));
    let on_disk: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(on_disk["other"], 7);
    assert_eq!(on_disk["dashboard"]["collapsed"][0], true);
}

#[test]
fn keys_are_opaque_across_reconnect_address_and_transport_changes() {
    let ctx = Context::default();
    let app = App::workspace(&ctx);
    let card = |pid| Card::new(&app, Tile::Product(pid, None));
    assert_eq!(card(0x258).key, card(0x271).key);
    let unit = |id: &[u8], epoch| Card::new(&app, Tile::Unit(Unit::new(0x258, id, epoch), 0x258));
    let first = unit(b"serial-123", 1);
    assert_ne!(first.key, unit(b"serial-456", 1).key);
    assert_ne!(first.key, card(0x258).key);
    assert_eq!(first.key, unit(b"serial-123", 2).key);
    assert_ne!(first, unit(b"serial-123", 2));
    assert!(!first.key.contains("serial"));
    let mut light =
        serde_json::from_str(r#"{"ip":"10.23.4.5","pid":600,"mac":[19,20,21,22,23,24]}"#).unwrap();
    let a = light_key(light);
    light.ip = "10.23.4.6".parse().unwrap();
    assert_eq!(a, light_key(light));
    assert!(!a.contains("10.23") && !a.contains("131415161718"));
}

#[test]
fn keyboard_moves_save_independently_collapse_survives_and_reset_clears_both() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    let (worker, script) = crate::worker::Worker::scripted();
    app.worker = worker;
    click(&ctx, &mut app, "DEVICES");
    click(&ctx, &mut app, "Arrange");
    assert!(app.desk.arranging);
    click(&ctx, &mut app, "MACRO");
    frame(&ctx, &mut app, 1280., vec![]);
    frame(&ctx, &mut app, 1280., vec![key(Key::ArrowLeft)]);
    assert_eq!(
        app.dashboard_layout().order[1],
        ["wifi", "profiles", "macro", "games", "studio"]
    );
    frame(&ctx, &mut app, 1280., vec![key(Key::Escape)]);
    assert!(!app.desk.arranging);
    assert_eq!(app.page, Screen::Dashboard);
    assert!(app.dashboard_layout().collapsed[0]);
    assert!(script.next_request().is_none());
    let mut loaded = App::workspace(&ctx);
    loaded.test_desktop(&dir);
    assert!(loaded.dashboard_layout() == app.dashboard_layout());
    click(&ctx, &mut loaded, "Arrange");
    click(&ctx, &mut loaded, "Reset");
    assert!(loaded.dashboard_layout().is_empty());
    click(&ctx, &mut loaded, "Done");
    assert!(!loaded.desk.arranging);
    click(&ctx, &mut loaded, "MACRO");
    assert_eq!(loaded.page, Screen::Macro);
    assert!(!app.save_dashboard_layout(Layout::default()), "stale save");
    assert!(!app.dashboard_layout().is_empty());
}

#[test]
fn drag_splices_one_section_only_and_aborts_after_a_hotplug() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    app.desk.arranging = true;
    let drag = |app: &mut App, stale, pointer, pause: Vec<Event>| {
        let view = frame(&ctx, app, 1280., vec![]);
        let from = point(&view, "MACRO");
        let to = point(&view, "ADD WIFI DEVICE");
        let [hover, press, movement, release] = crate::ui::test_input::drag(from, to, pointer);
        frame(&ctx, app, 1280., vec![hover, press]);
        frame(
            &ctx,
            app,
            1280.,
            vec![Event::PointerMoved(from + vec2(-40., 0.))],
        );
        if stale {
            app.hardware.tray_generation += 1;
        }
        frame(&ctx, app, 1280., pause);
        frame(&ctx, app, 1280., vec![movement]);
        frame(&ctx, app, 1280., vec![release]);
    };
    drag(&mut app, true, PointerButton::Primary, vec![]);
    assert!(app.dashboard_layout().is_empty());
    drag(&mut app, false, PointerButton::Secondary, vec![]);
    assert!(app.dashboard_layout().is_empty());
    drag(
        &mut app,
        false,
        PointerButton::Primary,
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
    );
    assert!(app.dashboard_layout().is_empty());
    drag(&mut app, false, PointerButton::Primary, vec![]);
    assert_eq!(
        app.dashboard_layout().order[1],
        ["macro", "wifi", "profiles", "games", "studio"]
    );
    assert!(app.dashboard_layout().order[0].is_empty());
    assert_eq!(app.page, Screen::Dashboard);
    assert!(!app.wifi.open);
}

#[test]
fn pairing_details_require_one_current_physical_receiver() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let dock = Unit::new(DOCK, b"one", 1);
    let mut scan = Inventory {
        usb: vec![DOCK],
        arrivals: [(DOCK, dock)].into(),
        radios: [(0xe3, DOCK)].into(),
        ..Default::default()
    };
    app.hardware.refresh(Ok(scan.clone()), false);
    assert_eq!(app.card_receiver(DOCK), Some(dock));
    assert_eq!(app.card_receiver(0xe3), Some(dock));
    let numbered = Card::new(&app, Tile::Unit(dock, DOCK));
    assert!(numbered.receiver.is_none());
    scan.usb.push(DOCK);
    app.hardware.refresh(Ok(scan.clone()), false);
    assert_eq!(app.card_receiver(0xe3), None);
    scan.usb.pop();
    scan.arrivals.clear();
    app.hardware.refresh(Ok(scan), false);
    assert_eq!(app.card_receiver(DOCK), None);
    assert!(!app.pair.busy());
}

#[test]
fn receiver_menu_uses_cached_inventory_and_only_opens_the_review_dialog() {
    let ctx = Context::default();
    configure(&ctx);
    let (mut app, script) = App::scripted(&ctx);
    let dock = Unit::new(DOCK, b"one", 1);
    app.hardware.refresh(
        Ok(Inventory {
            usb: vec![DOCK],
            arrivals: [(DOCK, dock)].into(),
            ..Default::default()
        }),
        false,
    );
    let view = frame(&ctx, &mut app, 1280., vec![]);
    let pos = view
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == PANEL && r.rect.height() == 220. => Some(r.rect.center()),
            _ => None,
        })
        .unwrap();
    frame(&ctx, &mut app, 1280., vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            &ctx,
            &mut app,
            1280.,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert!(!app.pair.busy());
    click(&ctx, &mut app, "Open Pairing Utility");
    assert!(app.pair.busy());
    assert_eq!(app.page, Screen::Dashboard);
    assert!(script.next_request().is_none());
}

#[test]
fn columns_follow_available_window_and_labels_fit_in_every_language() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let narrow = Board::new(&app, 1280., 0.68);
    assert_eq!(narrow.columns, 2);
    assert_eq!(narrow.target(Key::ArrowDown, 1, 4), Some(3));
    assert_eq!(narrow.target(Key::ArrowDown, 1, 3), Some(2));
    assert_eq!(narrow.target(Key::ArrowUp, 1, 4), None);
    assert_eq!(Board::new(&app, 1280., 1.).columns, 4);
    assert_eq!(Board::new(&app, 1880., 1.).columns, 6);
    app.hardware.refresh(
        Ok(Inventory {
            usb: vec![0x258, 0xa7, DOCK, 0xd03],
            ..Default::default()
        }),
        false,
    );
    app.desk.arranging = true;
    for &lang in Language::ALL {
        lang.activate();
        configure(&ctx);
        for (width, count) in [(410., 1), (1280., 4), (2200., 4)] {
            let view = frame(&ctx, &mut app, width, vec![]);
            let texts = view
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.rect.translate(t.pos.to_vec2())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(
                texts
                    .iter()
                    .all(|r| r.left() >= 0. && r.right() <= width + 1.),
                "{} {width}",
                lang.code()
            );
            let cards: Vec<_> = view
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Rect(r) if r.fill == PANEL && r.rect.height() == 220. => Some(r.rect),
                    _ => None,
                })
                .collect();
            assert_eq!(
                cards.iter().filter(|c| c.top() == cards[0].top()).count(),
                count
            );
            for (i, r) in cards.iter().enumerate() {
                assert!(r.left() >= 0. && r.right() <= width);
                assert!(cards[i + 1..].iter().all(|s| !r.intersects(*s)));
            }
        }
    }
    Language::English.activate();
}
