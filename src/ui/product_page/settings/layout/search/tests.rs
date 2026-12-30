//! Match the visible titles, including platform-specific property links.
use super::*;

#[test]
fn all_catalog_tool_and_instruction_titles_match_in_english_and_each_ui_language() {
    let mut cards = std::collections::BTreeSet::new();
    for p in PRODUCTS
        .values()
        .filter(|p| p.has_controls() && !p.dedicated() && p.variant != "Shared")
    {
        for tab in p.tabs() {
            for name in extras(p.model, tab) {
                cards.insert((p.pid, name));
            }
            if pairing_card(p, tab) {
                cards.insert((p.pid, pairing_name(p)));
            }
            if tab == "Performance" && unofficial_matcher(p) {
                cards.insert((p.pid, MATCHER));
            }
            if crate::game_keys::section(p) == Some(tab) {
                cards.insert((p.pid, crate::game_keys::PANEL));
            }
            if tab == "Customize" && crate::catalog::gaming::software(p) {
                cards.insert((p.pid, crate::catalog::gaming::TITLE));
            }
        }
    }
    assert!(cards.len() > 850);
    for &language in Language::ALL {
        language.labels(|| {
            for &(pid, name) in &cards {
                let p = &PRODUCTS[&pid];
                for label in [name, title(name), tr(name), tr(title(name))] {
                    assert!(
                        matches_extra(p, &search_key(label)),
                        "{language:?} {pid:04X} {label}"
                    );
                }
            }
        });
    }
}

#[test]
fn translated_matcher_scrolls_to_the_actual_card_without_any_edits_or_writes() {
    Language::German.labels(|| {
        let p = &PRODUCTS[&0x0046];
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let library = app.library.clone();
        let target = Hit::find(p, "  Empfindlichkeit abgleichen  ").unwrap();
        assert_eq!(Some(target), Hit::find(p, "sensitivity MATCHER"));
        assert_eq!(
            target,
            Hit {
                section: "Performance",
                card: Some(MATCHER)
            }
        );
        assert!(Hit::find(p, p.name).is_none());
        app.open_catalog_target(p.pid, Some(target));
        assert!(app.product.opened(p.pid));
        assert_eq!(app.product.reveal_setting, Some(("Performance", MATCHER)));
        assert_eq!(p.tabs()[app.product.section], "Performance");
        let mut offset = 0.;
        for time in [0., 0.5, 1.] {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 780., 240.)),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    offset = ScrollArea::vertical()
                        .max_height(210.)
                        .show(ui, |ui| app.product_page(ui))
                        .state
                        .offset
                        .y;
                },
            );
        }
        assert!(offset > 0., "Matcher card remained below the fold");
        assert!(app.product.reveal_setting.is_none());
        assert_eq!(app.library, library);
        assert!(
            app.pending.is_none() && app.confirmation.is_none() && script.next_request().is_none()
        );
        assert!(app.hardware.readings.is_empty());
    });
}

#[test]
fn alias_for_dedicated_mouse_calibration_and_registered_controller_cards() {
    let mut app = App::workspace(&Context::default());
    let p = PRODUCTS
        .values()
        .find(|p| {
            p.dedicated()
                && p.family == "Mouse"
                && Screen::dedicated(p.pid) == Some(Screen::Customize)
        })
        .unwrap();
    app.open_catalog_target(p.pid, Hit::find(p, "LOD"));
    assert_eq!(app.page, Screen::Calibration);
    let p = PRODUCTS
        .values()
        .find(|p| controller::card_names(p).contains(&"Gamepad Tester"))
        .unwrap();
    app.open_product(p.pid);
    app.product.layer = 1;
    app.open_catalog_target(p.pid, Hit::find(p, "Gamepad Tester"));
    assert_eq!(app.product.layer, 0);
    assert_eq!(
        app.product.reveal_setting,
        Some(("Customize", "Gamepad Tester"))
    );
}

#[test]
fn bluetooth_search_only_lists_presets_for_the_current_connection() {
    for p in PRODUCTS.values().filter(|p| p.bluetooth) {
        if matches!(p.family, "Mouse" | "Keyboard") {
            assert!(
                Hit::find(p, "Wired Polling Rate").is_none(),
                "{:04X}",
                p.pid
            );
        }
        if p.bluetooth_presets().is_some() {
            assert_eq!(Hit::find(p, "Breathing").unwrap().card, Some("Effects"));
            let meter = Hit::find(p, "Audio Meter");
            assert_eq!(
                meter.map(|hit| hit.section),
                (p.model == 0x02b3).then_some("OLED"),
                "{:04X}",
                p.pid
            );
            assert!(Hit::find(p, "Apply a Single Effect on All Ports").is_none());
        }
    }
    assert!(Hit::find(&PRODUCTS[&0x00e7], "Wired Polling Rate").is_some());
}

#[test]
fn missing_controls_and_stale_sections_never_create_an_editor_for_another_connection() {
    let p = PRODUCTS
        .values()
        .find(|p| p.bluetooth && crate::catalog::strips::spec(p.model).is_some())
        .unwrap();
    let mut app = App::workspace(&Context::default());
    assert_eq!(p.tabs(), ["Lighting", "Overview"]);
    assert_eq!(Hit::find(p, "Effects").unwrap().section, "Lighting");
    assert!(Hit::find(p, "ARGB Port").is_none());
    assert!(!matches_extra(p, "argb port"));
    app.open_catalog_target(
        p.pid,
        Some(Hit {
            section: "Customize",
            card: Some("ARGB Port"),
        }),
    );
    assert_eq!(app.product.section, 0);
    assert!(app.product.reveal_setting.is_none());
    assert!(app.pending.is_none() && app.confirmation.is_none());
}
