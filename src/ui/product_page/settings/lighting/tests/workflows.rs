//! Exercise the real lighting card, persisted profile and worker queue.
use super::*;
use crate::catalog::{Readings, Session, units::Unit};
use crate::ui::reconnect::workflows::editor;
use crate::worker::{Reply, script::Script};
use unsynapsed_engine::simulation::{keyboard, with_control_links, with_library_root};

fn lighting(ctx: &Context, app: &mut App, pid: u16, events: Vec<Event>) -> FullOutput {
    // Keep Blade power-source cards independent of the host battery.
    if crate::catalog::system::dual_power(pid) {
        ctx.data_mut(|d| {
            d.insert_temp(
                Id::new("current system supply"),
                (
                    std::time::Instant::now(),
                    crate::catalog::system::banks::Supply::default(),
                ),
            );
        });
    }
    crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1800.))),
            events,
            ..Default::default()
        },
        |ui| app.setting_cards(ui, &PRODUCTS[&pid], "Lighting", false),
    )
}

fn brightness_position(ctx: &Context, app: &mut App, pid: u16, percent: u8) -> Pos2 {
    let frame = lighting(ctx, app, pid, Vec::new());
    let bar = frame
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.rect.height() == 6. && r.rect.width() > 150. => Some(r.rect),
            _ => None,
        })
        .expect("brightness slider");
    pos2(
        bar.left() + 8. + (bar.width() - 16.) * f32::from(percent) / 100.,
        bar.center().y,
    )
}

fn choose_brightness(ctx: &Context, app: &mut App, pid: u16, percent: u8) {
    let pos = brightness_position(ctx, app, pid, percent);
    click_lighting(ctx, app, pid, pos);
}

fn lighting_button(ctx: &Context, app: &mut App, pid: u16, pos: Pos2, pressed: bool) -> FullOutput {
    lighting(
        ctx,
        app,
        pid,
        vec![
            Event::PointerMoved(pos),
            crate::ui::test_input::button(pos, PointerButton::Primary, pressed),
        ],
    )
}

fn click_lighting(ctx: &Context, app: &mut App, pid: u16, pos: Pos2) {
    lighting_button(ctx, app, pid, pos, true);
    assert!(app.pending.is_none());
    lighting_button(ctx, app, pid, pos, false);
}

fn inspect(
    ctx: &Context,
    app: &mut App,
    script: &Script,
    unit: Unit,
    slot: Option<Slot>,
    rows: Readings,
) {
    app.poll_controls(ctx);
    let Some((id, Job::Inspect(pid), arrival)) = script.next_request() else {
        panic!("Expected a fresh control read")
    };
    assert_eq!((pid, arrival), (unit.pid, Some(unit)));
    if let Some(key) = slot {
        script.deliver(None, Reply::CatalogSlot(pid, key.id, Some(key)));
    }
    script.deliver(Some(id), Reply::Controls(pid, Ok(rows)));
    app.replies();
}

fn tkl_lighting(tx: u8, mask: u16, reading: Result<Value, String>) -> Readings {
    vec![
        (
            Control::Brightness {
                tx,
                zone: 5,
                extended: true,
            },
            Ok(Value::Brightness(128)),
        ),
        (Control::Zone { tx, zone: 5 }, Ok(Value::Brightness(128))),
        (Control::Effect { tx, zone: 5, mask }, reading),
    ]
}

#[test]
fn tkl_lighting_retry_checks_only_this_connection_and_never_applies_the_profile() {
    for (pid, tx) in [
        (0x02d7, 0x1f),
        (0x02d5, 0x9f),
        (0x02d4, 0x1f),
        (0x02d2, 0x9f),
    ] {
        for (mask, reason) in [
            (0, "0F/81: Invalid effect list"),
            (0x10b, "0F/82: Incomplete effect response"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            with_library_root(dir.path(), || {
                let ctx = Context::default();
                let unit = Unit::new(pid, b"tkl", 1);
                let (mut app, script) = editor(&ctx, &dir, unit);
                app.open_product(pid);
                let slot = Slot::named(1, "Default");
                inspect(
                    &ctx,
                    &mut app,
                    &script,
                    unit,
                    Some(slot.clone()),
                    tkl_lighting(tx, mask, Err(reason.into())),
                );
                let model = PRODUCTS[&pid].model;
                let mut library = app.library.clone();
                let book = library.products.entry(model).or_default();
                let prefs = book.preferences.entry(book.selected.clone()).or_default();
                prefs.insert(effects("Quick Effect"), Preference::Choice("Static".into()));
                prefs.insert(effects("Color"), Preference::Color([13, 11, 8]));
                app.commit_library(library).unwrap();
                let before = app.library.clone();
                let labels = |output: &FullOutput| {
                    output
                        .shapes
                        .iter()
                        .filter_map(|s| match &s.shape {
                            Shape::Text(t) => Some((
                                t.galley.text().to_string(),
                                t.visual_bounding_rect().center(),
                            )),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                };
                let draw = |app: &mut App| labels(&lighting(&ctx, app, pid, vec![]));
                draw(&mut app);
                let frame = draw(&mut app);
                let has = |text: &str| frame.iter().any(|(label, _)| label.contains(text));
                assert!(has(reason), "{pid:04X} {frame:?}");
                assert_eq!(has("Fn + Ctrl + 2"), tx == 0x1f);
                assert_eq!(has("Fn + F12"), tx == 0x1f);
                let read = frame
                    .iter()
                    .filter(|(label, _)| label == "Read controls")
                    .map(|(_, pos)| *pos)
                    .collect::<Vec<_>>();
                assert_eq!(read.len(), 1);
                let live = Live::read(pid, &app.live_rows(pid)).unwrap();
                assert!(
                    live.common_mask.is_none() && live.effect.is_none() && !live.levels.is_empty()
                );
                assert_eq!(app.library, before);
                assert!(script.next_request().is_none() && app.confirmation.is_none());
                click_lighting(&ctx, &mut app, pid, read[0]);
                let Some((id, Job::Inspect(target), arrival)) = script.next_request() else {
                    panic!("Expected one read for {pid:04X}");
                };
                assert_eq!((target, arrival), (pid, Some(unit)));
                assert!(app.live_rows(pid).is_empty());
                let active = Value::Effect(1, [111, 55, 22]);
                script.deliver(None, Reply::CatalogSlot(pid, slot.id, Some(slot)));
                script.deliver(
                    Some(id),
                    Reply::Controls(pid, Ok(tkl_lighting(tx, 0x10b, Ok(active)))),
                );
                app.replies();
                let frame = draw(&mut app);
                assert!(frame.iter().all(|(label, _)| !label.contains(reason)
                    && !label.contains("Fn + Ctrl + 2")
                    && label != "Read controls"));
                assert_eq!(
                    Live::read(pid, &app.live_rows(pid)).unwrap().effect,
                    Some(active)
                );
                assert_eq!(app.library, before);
                assert!(script.next_request().is_none() && app.confirmation.is_none());
            });
        }
    }
}

#[test]
fn pressing_read_controls_does_not_inspect_a_replacement_or_disabled_keyboard() {
    for replace in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let pid = 0x02d7;
            let unit = Unit::new(pid, b"tkl", 1);
            let (mut app, script) = editor(&ctx, &dir, unit);
            app.open_product(pid);
            inspect(
                &ctx,
                &mut app,
                &script,
                unit,
                Some(Slot::named(1, "Default")),
                tkl_lighting(0x1f, 0, Err("0F/81 unsupported".into())),
            );
            let before = app.library.clone();
            lighting(&ctx, &mut app, pid, vec![]);
            let pos = lighting(&ctx, &mut app, pid, vec![])
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == "Read controls" => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            let edge = |pressed| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    },
                ]
            };
            lighting(&ctx, &mut app, pid, edge(true));
            if replace {
                app.hardware.arrivals.insert(pid, Unit::new(pid, b"tkl", 2));
            } else {
                app.hardware.lighting_disabled = true;
            }
            lighting(&ctx, &mut app, pid, edge(false));
            assert!(script.next_request().is_none() && app.confirmation.is_none());
            assert_eq!(app.library, before);
        });
    }
}

#[test]
fn tkl_shortcuts_and_the_failed_stage_fit_the_narrow_translated_card() {
    use crate::i18n::Language;
    let old = Language::current();
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let p = &PRODUCTS[&0x02d7];
    app.hardware.select(p.pid);
    app.hardware.connected.push(p.pid);
    let reason = "0F/81: Invalid effect list";
    app.hardware
        .received(p.pid, Ok(tkl_lighting(0x1f, 0, Err(reason.into()))));
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::style::configure(&ctx);
        for scale in [1., 2.] {
            ctx.set_pixels_per_point(scale);
            let draw = || {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(280., 900.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.add_space(4.);
                        app.effect_read_problem(ui, p, false, false);
                    },
                )
            };
            draw();
            let frame = draw();
            let label = format!(
                "{} · 0F/81: {}",
                tr("Backlight effect"),
                tr("Invalid effect list")
            );
            if lang != Language::English {
                assert!(!wired_tkl_hint().starts_with("Close other RGB apps."));
            }
            for wanted in [
                tr("Color changes stay in this profile until the device confirms its effects."),
                &wired_tkl_hint(),
                &label,
            ] {
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t)
                            if t.galley.text()==wanted && !t.galley.elided
                            && s.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect())
                        )),
                    "{lang:?} {scale} {wanted}"
                );
            }
        }
    }
    old.activate();
}

#[test]
fn blade_quick_effect_edits_only_the_verified_keyboard_and_keeps_static_review() {
    for (mode, choice) in [(3, "Breathing"), (3, "Static"), (8, "Breathing")] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let pid = static_frame::PID;
            let unit = Unit::new(pid, b"blade", 1);
            let lid = Value::Effect(1, [12, 34, 56]);
            let linked = Preference::Choice("Wave".into());
            let ctx = Context::default();
            let (mut app, script) = editor(&ctx, &dir, unit);
            app.open_product(pid);
            let mut rows = blade_with_unreadable_lid(mode);
            let first_error = if mode == 8 {
                rows.reverse();
                "Lid logo effect"
            } else {
                "Chroma logo effect"
            };
            inspect(&ctx, &mut app, &script, unit, None, rows);
            let mut draft = Form::default();
            draft
                .draft
                .insert(effects("Color"), Preference::Color([12; 3]));
            app.prepare_quick_lighting(pid, &mut draft);
            assert!(draft.keyboard_effect.is_none());
            let model = PRODUCTS[&pid].model;
            let mut library = app.library.clone();
            let book = library.products.entry(model).or_default();
            book.settings
                .entry(book.selected.clone())
                .or_default()
                .entry(pid)
                .or_default()
                .insert("effect-4".into(), lid);
            book.preferences
                .entry(book.selected.clone())
                .or_default()
                .insert(effects("Quick Effect"), linked.clone());
            app.commit_library(library).unwrap();
            let position = |app: &mut App, label: &str| {
                let frame = lighting(&ctx, app, pid, Vec::new());
                frame
                    .shapes
                    .iter()
                    // The foreground combo shares Static and Breathing with
                    // the independent lid power-source card underneath.
                    .rev()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == tr(label) => {
                            Some(t.visual_bounding_rect().center())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing {label}"))
            };
            position(
                &mut app,
                "Quick effects change only the keyboard. The lid logo stays unchanged.",
            );
            position(&mut app, &trf!("Could not read {0}", tr(first_error)));
            let current = if mode == 8 {
                "Select…"
            } else {
                "Spectrum Cycling"
            };
            for label in [current, choice] {
                let pos = position(&mut app, label);
                click_lighting(&ctx, &mut app, pid, pos);
            }
            assert!(app.desk.message.is_none(), "{:?}", app.desk.message);
            let book = &app.library.products[&model];
            let saved = &book.settings[&book.selected][&pid];
            assert_eq!(saved["effect-4"], lid);
            assert_eq!(
                book.preferences[&book.selected][&effects("Quick Effect")],
                linked
            );
            if choice == "Static" {
                let Some(Job::QuickLighting(plan)) = app.confirmation.as_ref() else {
                    panic!("Expected the temporary keyboard color review")
                };
                assert!(plan.write_only() && plan.live_edits().is_empty());
            } else if mode == 8 {
                let Some(Job::Change(change)) = app.confirmation.as_ref() else {
                    panic!("Replacing an active custom frame requires review")
                };
                assert_eq!(change.previous, Value::Effect(8, [0; 3]));
                assert_eq!(change.next, Value::Effect(2, [0, 255, 0]));
            } else {
                let Some((_, Job::Change(change), Some(arrival))) = script.next_request() else {
                    panic!("Expected a single keyboard edit")
                };
                assert_eq!(arrival, unit);
                assert_eq!(
                    change.control,
                    Control::Effect {
                        tx: 31,
                        zone: 5,
                        mask: 0x10d
                    }
                );
                assert_eq!(change.previous, Value::Effect(3, [0; 3]));
                assert_eq!(change.next, Value::Effect(2, [0, 255, 0]));
                assert_eq!(saved["effect-5"], change.next);
            }
            assert!(script.next_request().is_none());
        });
    }
}

fn blade_with_unreadable_lid(mode: u8) -> Readings {
    let tx = 0x1f;
    let effect = |zone| Control::Effect {
        tx,
        zone,
        mask: 0x10d,
    };
    vec![
        (Control::BladeBrightness, Ok(Value::Brightness(127))),
        (Control::Zone { tx, zone: 5 }, Ok(Value::Brightness(127))),
        (effect(5), Ok(Value::Effect(mode, [0; 3]))),
        (Control::Zone { tx, zone: 4 }, Ok(Value::Brightness(127))),
        (effect(4), Err("Lid style unavailable".into())),
        (
            Control::System(crate::catalog::system::Field::Lid),
            Err("Lid unavailable".into()),
        ),
    ]
}

#[cfg(windows)]
#[test]
fn returning_from_windows_requires_a_fresh_read_on_the_same_attachment() {
    use crate::catalog::dynamic_lighting::Owner;
    use crate::worker::Inventory;
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = static_frame::PID;
        let unit = Unit::new(pid, b"blade", 1);
        let (mut app, script) = editor(&ctx, &dir, unit);
        app.open_product(pid);
        let refresh = |app: &mut App| {
            assert!(app.hardware.pending_read(pid));
            assert!(app.live_rows(pid).is_empty());
            inspect(&ctx, app, &script, unit, None, blade_with_unreadable_lid(3));
            let mut form = Form::default();
            app.prepare_quick_lighting(pid, &mut form);
            form.keyboard_effect.unwrap()
        };
        let rescan = |app: &mut App, owner| {
            let inventory = Inventory {
                usb: vec![pid],
                arrivals: [(pid, unit)].into(),
                owners: [(pid, owner)].into(),
                ..Default::default()
            };
            script.deliver(None, Reply::Products(Ok(inventory), false));
            app.replies();
        };
        let control = refresh(&mut app);
        app.review_keyboard_color(crate::catalog::Change {
            pid,
            control,
            previous: Value::Effect(3, [0; 3]),
            next: Value::Effect(1, [3; 3]),
        });
        assert!(app.confirmation.is_some());
        rescan(&mut app, Owner::Unverified);
        assert!(app.confirmation.is_none() && app.live_rows(pid).is_empty());
        assert!(!app.hardware.pending_read(pid));
        rescan(&mut app, Owner::App);
        refresh(&mut app);
        rescan(&mut app, Owner::App);
        assert!(!app.hardware.pending_read(pid));
        app.send(Job::LightingOwner(pid, Owner::App));
        let (id, _, _) = script.next_request().unwrap();
        script.deliver(
            Some(id),
            Reply::LightingOwner(pid, Err("No confirmation".into())),
        );
        app.replies();
        assert_eq!(app.hardware.owners[&pid], Owner::Unverified);
        assert!(app.live_rows(pid).is_empty() && !app.hardware.pending_read(pid));
        for replaced in [false, true] {
            rescan(&mut app, Owner::Windows);
            assert!(app.live_rows(pid).is_empty());
            app.send(Job::LightingOwner(pid, Owner::Windows));
            let Some((id, Job::LightingOwner(_, _), Some(arrival))) = script.next_request() else {
                panic!("Expected the lighting controller request")
            };
            assert_eq!(arrival, unit);
            if replaced {
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"blade", 2));
            }
            script.deliver(Some(id), Reply::LightingOwner(pid, Ok(Owner::App)));
            app.replies();
            assert!(app.live_rows(pid).is_empty());
            if replaced {
                assert_eq!(app.hardware.owners[&pid], Owner::Windows);
            } else {
                refresh(&mut app);
            }
            assert!(script.next_request().is_none());
        }
    });
}

#[test]
fn verified_keyboard_level_without_header_is_current_only() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = 0x0228;
        let unit = Unit::new(pid, b"keyboard without profile headers", 1);
        let (mut app, script) = editor(&ctx, &dir, unit);
        let mut device = Session::default();
        let panel = |session: &mut Session, raw| {
            with_control_links(vec![keyboard(1, raw, |_| {})], || {
                session.read_via(pid, &Default::default()).unwrap()
            })
        };
        app.open_product(pid);
        // The selected bank is readable, but no durable profile identity
        // reached the editor. This must never authorize reconnect writes.
        script.deliver(None, Reply::CatalogSlot(pid, 1, None));
        inspect(&ctx, &mut app, &script, unit, None, panel(&mut device, 127));
        for (step, raw) in [56, 0, 56].into_iter().enumerate() {
            if step == 0 {
                choose_brightness(&ctx, &mut app, pid, 22);
            } else {
                let switch = lighting(&ctx, &mut app, pid, Vec::new())
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Rect(r) if r.rect.size() == vec2(32., 18.) => Some(r.rect.center()),
                        _ => None,
                    })
                    .expect("brightness switch");
                click_lighting(&ctx, &mut app, pid, switch);
            }
            let Some((id, Job::QuickLighting(plan), Some(arrival))) = script.next_request() else {
                panic!("Expected a completed brightness edit")
            };
            assert_eq!(arrival, unit);
            let [change] = plan.live_edits() else {
                panic!("Expected one level")
            };
            assert_eq!(change.next, Value::Brightness(raw));
            device.apply_quick_lighting(plan).unwrap();
            let fresh = panel(&mut device, raw);
            script.deliver(Some(id), Reply::QuickLighting(pid, None, Ok(fresh)));
            app.replies();
            let receipt = app.last_save_summary(pid, None).unwrap();
            assert!(app.failed_report_control(pid).is_none(), "{receipt}");
            assert!(receipt.contains("Device confirmed"), "{receipt}");
            assert!(!receipt.contains("Slot"), "{receipt}");
            assert!(app.saved_settings(unit).is_none());
        }
    });
}

#[test]
fn keyboard_gesture_survives_delayed_confirmation_refresh_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = 0x0228;
        let keyboard_at = |arrival| Unit::new(pid, b"desk keyboard", arrival);
        let unit = keyboard_at(1);
        let (mut app, script) = editor(&ctx, &dir, unit);
        let mut device = Session::default();
        let panel = |session: &mut Session, raw| {
            with_control_links(vec![keyboard(2, raw, |_| {})], || {
                session.read_via(pid, &Default::default()).unwrap()
            })
        };
        let initial = panel(&mut device, 127);
        let slot = device.observed_control_key().unwrap();
        app.open_product(pid);
        inspect(&ctx, &mut app, &script, unit, Some(slot.clone()), initial);
        choose_brightness(&ctx, &mut app, pid, 22);
        let Some((id, Job::QuickLighting(plan), arrival)) = script.next_request() else {
            panic!("Expected one completed brightness edit")
        };
        assert_eq!(arrival, Some(unit));
        let [change] = plan.live_edits() else {
            panic!("Expected one backlight")
        };
        assert!(matches!(
            change.control,
            Control::Brightness { zone: 5, .. }
        ));
        assert_eq!(change.previous, Value::Brightness(127));
        assert_eq!(change.next, Value::Brightness(56));
        assert!(app.saved_settings(unit).is_none());
        app.hardware.queue_read(pid);
        app.poll_controls(&ctx);
        lighting(&ctx, &mut app, pid, Vec::new());
        assert!(script.next_request().is_none());
        device.apply_quick_lighting(plan).unwrap();
        let fresh = panel(&mut device, 56);
        script.deliver(Some(id), Reply::QuickLighting(pid, None, Ok(fresh.clone())));
        app.replies();
        let receipt = app.last_save_summary(pid, None).unwrap();
        for part in [
            "Saved on this computer",
            "Slot 2",
            "Device confirmed",
            "22%",
        ] {
            assert!(receipt.contains(part), "{receipt}");
        }
        assert_eq!(app.hardware.message, receipt);
        assert_eq!(app.saved_settings(unit).unwrap().slot.as_ref(), Some(&slot));
        inspect(&ctx, &mut app, &script, unit, Some(slot), fresh);
        let mut form = Form::default();
        app.prepare_quick_lighting(pid, &mut form);
        assert_eq!(form.live_level(), Some(56));
        assert!(script.next_request().is_none());
        drop(app);

        let unit = keyboard_at(2);
        let (mut app, script) = editor(&ctx, &dir, unit);
        app.set_library(Library::load(route(app.pid).model));
        let book = &app.library.products[&PRODUCTS[&pid].model];
        let saved = &book.preferences[&book.selected];
        assert_eq!(saved[&brightness("Brightness")], Preference::Number(22));
        app.poll_restores(&ctx);
        let Some((id, Job::RestoreSettings(request), arrival)) = script.next_request() else {
            panic!("Missing approved reconnect check")
        };
        assert_eq!(arrival, Some(unit));
        let writes = with_control_links(vec![keyboard(2, 56, |d| assert!(d[7] >= 128))], || {
            request.restore(unit, &Default::default(), Some(&Default::default()), |_| {
                false
            })
        })
        .unwrap();
        assert_eq!(writes, 0);
        script.deliver(Some(id), Reply::SettingsRestored(unit, Ok(writes), None));
        app.replies();
        app.poll_restores(&ctx);
        assert!(script.next_request().is_none());
    });
}

fn cancel_brightness(ctx: &Context, app: &mut App, pid: u16) -> FullOutput {
    let pos = brightness_position(ctx, app, pid, 22);
    lighting_button(ctx, app, pid, pos, true);
    lighting(ctx, app, pid, vec![crate::ui::test_input::key(Key::Escape)]);
    lighting_button(ctx, app, pid, pos, false)
}

#[test]
fn local_brightness_commits_typed_levels_on_tab_in_both_directions() {
    use crate::ui::test_input::key;
    for (modifiers, cancel, next) in [
        (Modifiers::NONE, None, None),
        (Modifiers::SHIFT, None, None),
        (Modifiers::SHIFT, Some(key(Key::Escape)), None),
        (Modifiers::SHIFT, Some(Event::WindowFocused(false)), None),
        (Modifiers::SHIFT, None, Some(key(Key::Escape))),
        (Modifiers::SHIFT, None, Some(Event::WindowFocused(false))),
    ] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let pid = 0xf27;
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            choose_brightness(&ctx, &mut app, pid, 65);
            let frame = lighting(&ctx, &mut app, pid, vec![]);
            let badge = crate::ui::test_input::label(&frame, "65%");
            click_lighting(&ctx, &mut app, pid, badge);
            lighting(&ctx, &mut app, pid, vec![]);
            assert!(ctx.text_edit_focused());
            lighting(&ctx, &mut app, pid, vec![Event::Text("43".into())]);
            let revision = app.saves.revision();
            let expected = if cancel.is_some() || next.is_some() {
                65
            } else {
                43
            };
            let mut events = vec![Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }];
            events.extend(cancel);
            lighting(&ctx, &mut app, pid, events);
            lighting(&ctx, &mut app, pid, next.into_iter().collect());
            lighting(&ctx, &mut app, pid, vec![]);
            let book = &app.library.products[&PRODUCTS[&pid].model];
            assert_eq!(
                book.preferences[&book.selected][&brightness("Brightness")],
                Preference::Number(expected)
            );
            assert_eq!(app.saves.revision(), revision + u64::from(expected == 43));
            assert!(app.product.local.0.is_empty() && script.next_request().is_none());
        });
    }
}

#[test]
fn an_extra_logo_field_cannot_commit_brightness_before_the_final_pointer_position() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = 0x0f27;
        let (mut app, script) = App::scripted(&ctx);
        app.test_desktop(&dir);
        let start = brightness_position(&ctx, &mut app, pid, 22);
        let middle = brightness_position(&ctx, &mut app, pid, 44);
        let end = brightness_position(&ctx, &mut app, pid, 76);
        let revision = app.saves.revision();
        lighting_button(&ctx, &mut app, pid, start, true);
        lighting(&ctx, &mut app, pid, vec![Event::PointerMoved(middle)]);
        assert_eq!(app.saves.revision(), revision);
        lighting_button(&ctx, &mut app, pid, end, false);
        let book = &app.library.products[&PRODUCTS[&pid].model];
        let saved = &book.preferences[&book.selected];
        assert_eq!(saved[&brightness("Brightness")], Preference::Number(76));
        assert!(!saved.contains_key(&brightness("Logo")));
        assert_eq!(app.saves.revision(), revision + 1);
        assert!(app.product.local.0.is_empty() && script.next_request().is_none());
    });
}

#[test]
fn a_local_save_retry_keeps_the_completed_level_after_a_cancelled_drag() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = 0xa7;
        let (mut app, script) = App::scripted(&ctx);
        app.test_desktop(&dir);
        app.load_error = Some("test save failure".into());
        choose_brightness(&ctx, &mut app, pid, 65);
        let id = (PRODUCTS[&pid].model, "Default".to_owned());
        assert_eq!(
            app.product.local.0[&id][&brightness("Brightness")],
            Preference::Number(65)
        );
        app.load_error = None;
        let frame = cancel_brightness(&ctx, &mut app, pid);
        let save = crate::ui::test_input::label(&frame, "Save local edits");
        click_lighting(&ctx, &mut app, pid, save);
        let book = &app.library.products[&id.0];
        assert_eq!(
            book.preferences[&book.selected][&brightness("Brightness")],
            Preference::Number(65)
        );
        assert!(!app.product.local.0.contains_key(&id));
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_cancelled_blade_brightness_cannot_be_saved_by_the_next_switch() {
    use crate::catalog::system::banks;
    use crate::ui::test_input::label;
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = 0x02e0;
        let (mut app, script) = App::scripted(&ctx);
        app.test_desktop(&dir);
        let frame = cancel_brightness(&ctx, &mut app, pid);
        let switch = label(&frame, "Enabled");
        click_lighting(&ctx, &mut app, pid, switch);
        let book = &app.library.products[&PRODUCTS[&pid].model];
        let Preference::SystemLighting(saved) = &book.preferences[&book.selected][&banks::key()]
        else {
            panic!("missing system lighting bank");
        };
        assert_eq!(
            saved.shared.lights.keyboard,
            Some(banks::Brightness {
                level: 100,
                enabled: false
            })
        );
        assert!(script.next_request().is_none());
    });
}

fn mouse_rows(levels: [u8; 2]) -> Readings {
    zones(levels).into_iter().map(|(c, v)| (c, Ok(v))).collect()
}

fn linked_mouse(ctx: &Context, dir: &tempfile::TempDir, levels: [u8; 2]) -> (App, Script, Unit) {
    let unit = Unit::new(0xa7, b"two zones", 1);
    let (mut app, script) = editor(ctx, dir, unit);
    app.open_product(unit.pid);
    inspect(
        ctx,
        &mut app,
        &script,
        unit,
        Some(Slot::named(1, "Default")),
        mouse_rows(levels),
    );
    (app, script, unit)
}

#[test]
fn a_dock_drag_cannot_follow_another_zone_with_the_same_label_and_level() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let pid = 0xa4;
        let unit = Unit::new(pid, b"dock", 1);
        let (mut app, script) = editor(&ctx, &dir, unit);
        app.open_product(pid);
        // Both selectors are reported as “Underglow brightness”.
        let zone = |zone| Control::Zone { tx: 0xff, zone };
        let rows = |id| vec![(zone(id), Ok(Value::Brightness(127)))];
        inspect(&ctx, &mut app, &script, unit, None, rows(10));
        let before = app.library.clone();
        let pos = brightness_position(&ctx, &mut app, pid, 22);
        lighting_button(&ctx, &mut app, pid, pos, true);
        app.hardware.received(pid, Ok(rows(15)));
        lighting_button(&ctx, &mut app, pid, pos, false);
        assert!(script.next_request().is_none());
        assert_eq!(app.library, before);
        assert!(app.product.local.0.is_empty());

        choose_brightness(&ctx, &mut app, pid, 22);
        let Some((_, Job::QuickLighting(plan), Some(arrival))) = script.next_request() else {
            panic!("expected a fresh dock brightness edit");
        };
        assert_eq!(arrival, unit);
        let [change] = plan.live_edits() else {
            panic!()
        };
        assert_eq!(change.control, zone(15));
        assert_eq!(change.next, Value::Brightness(56));
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_linked_drag_can_only_finish_against_the_levels_it_started_from() {
    for refreshed in [[122, 132], [122, 151]] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let (mut app, script, unit) = linked_mouse(&ctx, &dir, [122, 132]);
            let saved = app.library.clone();
            let pos = brightness_position(&ctx, &mut app, unit.pid, 22);
            lighting_button(&ctx, &mut app, unit.pid, pos, true);
            assert!(app.product.local.0.is_empty() && script.next_request().is_none());
            app.hardware.received(unit.pid, Ok(mouse_rows(refreshed)));
            lighting_button(&ctx, &mut app, unit.pid, pos, false);
            if refreshed == [122, 132] {
                let Some((_, Job::QuickLighting(plan), Some(arrival))) = script.next_request()
                else {
                    panic!("expected one linked gesture");
                };
                assert_eq!(arrival, unit);
                assert_eq!(plan.live_edits().len(), 2);
                assert!(
                    plan.live_edits()
                        .iter()
                        .all(|change| change.next == Value::Brightness(56))
                );
            } else {
                assert_eq!(app.library, saved);
            }
            assert!(app.product.local.0.is_empty() && script.next_request().is_none());
        });
    }
}

#[test]
fn a_cancelled_linked_brightness_cannot_be_saved_by_the_next_switch() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let (mut app, script, unit) = linked_mouse(&ctx, &dir, [127, 127]);
        let pid = unit.pid;
        let frame = cancel_brightness(&ctx, &mut app, pid);
        assert!(script.next_request().is_none());
        let switch = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r) if r.rect.size() == vec2(32., 18.) => Some(r.rect.center()),
                _ => None,
            })
            .expect("brightness switch");
        click_lighting(&ctx, &mut app, pid, switch);
        let Some((_, Job::QuickLighting(plan), Some(arrival))) = script.next_request() else {
            panic!("Expected an explicit switch off")
        };
        assert_eq!(arrival, unit);
        assert_eq!(plan.live_edits().len(), 2);
        assert!(
            plan.live_edits()
                .iter()
                .all(|c| c.next == Value::Brightness(0))
        );
        let book = &app.library.products[&PRODUCTS[&pid].model];
        let saved = &book.preferences[&book.selected];
        assert_eq!(saved[&brightness("Brightness")], Preference::Number(50));
    });
}

#[test]
fn a_linked_mouse_gesture_keeps_independent_zone_receipts() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let (mut app, script, unit) = linked_mouse(&ctx, &dir, [127, 127]);
        let pid = unit.pid;
        choose_brightness(&ctx, &mut app, pid, 22);
        let Some((id, Job::QuickLighting(plan), arrival)) = script.next_request() else {
            panic!("Expected the linked zone edit")
        };
        assert_eq!(arrival, Some(unit));
        let changes = plan.live_edits();
        assert_eq!(changes.len(), 2);
        for zone in [4, 5] {
            assert!(
                changes
                    .iter()
                    .any(|c| c.control == Control::Zone { tx: 0x1f, zone }
                        && c.previous == Value::Brightness(127)
                        && c.next == Value::Brightness(56))
            );
        }
        // The new panel confirms the logo only. The backlight came back
        // at another level and must not inherit the logo's approval.
        script.deliver(
            Some(id),
            Reply::QuickLighting(pid, None, Ok(mouse_rows([56, 127]))),
        );
        app.replies();
        let result = app.last_save_summary(pid, None).unwrap();
        assert!(
            result.contains("Saved on this computer")
                && result.contains("22%")
                && result.contains("49.8%")
                && !result.contains("Device confirmed"),
            "{result}"
        );
        assert_eq!(
            app.failed_report_control(pid),
            Some(Control::Zone { tx: 0x1f, zone: 5 })
        );
        let receipts = &app.saved_settings(unit).unwrap().values;
        assert!(receipts.contains_key("zone-4"));
        assert!(!receipts.contains_key("zone-5"));
        let live = Live::read(pid, &app.live_rows(pid)).unwrap();
        assert_eq!(
            live.levels.iter().map(|(_, raw)| *raw).collect::<Vec<_>>(),
            [56, 127]
        );
        assert!(script.next_request().is_none());
    });
}

#[test]
fn lighting_handoff_survives_a_keyboard_reconnect_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let pid = 0x0228;
    let unit = |epoch| Unit::new(pid, b"keyboard", epoch);
    let (mut app, _script) = editor(&ctx, &dir, unit(1));
    app.set_lighting_management(false);
    assert!(app.save_lighting_management(false));
    drop(app);

    let (mut app, script) = editor(&ctx, &dir, unit(2));
    assert!(app.hardware.lighting_disabled && !app.game_lighting_enabled());
    app.open_product(pid);
    let frame = lighting(&ctx, &mut app, pid, Vec::new());
    assert!(
        frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t)
        if t.galley.text() == tr("Open device lighting settings")))
    );
    assert!(
        !frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t)
        if t.galley.text() == tr("BRIGHTNESS")))
    );
    assert!(script.next_request().is_none());
}

#[test]
fn controller_led_only_applies_after_reviewing_the_same_saved_value_and_attachment() {
    use crate::catalog::gamepad::lighting::{PID, sample};
    let ctx = Context::default();
    let mut app = Box::new(App::workspace(&ctx));
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    let unit = Unit::new(PID, b"controller", 1);
    let (control, value, view) = sample(unit);
    app.page = Screen::Product;
    let product = &PRODUCTS[&PID];
    app.product.select(product);
    app.product.switch(
        product
            .tabs()
            .iter()
            .position(|s| *s == "Lighting")
            .unwrap(),
    );
    app.hardware.connected = vec![PID];
    app.hardware.arrivals.insert(PID, unit);
    app.hardware.selected = Some(PID);
    app.hardware.readings = vec![(control, Ok(value), Some(value))];
    let prefs = |app: &mut App, rgb| {
        let set = app.library.products.entry(PID).or_default();
        let fields = set.preferences.entry(set.selected.clone()).or_default();
        fields.insert(effects("Quick Effect"), Preference::Choice("Static".into()));
        fields.insert(effects("Color"), Preference::Color(rgb));
        fields.insert(brightness("Enabled"), Preference::Toggle(true));
        fields.insert(brightness("Brightness"), Preference::Number(75));
    };
    prefs(&mut app, [1, 2, 3]);
    let click = |app: &mut App, label: &str| {
        let pos = lighting(&ctx, app, PID, vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        click_lighting(&ctx, app, PID, pos);
    };
    let before = app.library.clone();
    lighting(&ctx, &mut app, PID, vec![]);
    assert!(script.next_request().is_none());
    click(&mut app, tr("Read controller lighting"));
    let Some((id, Job::ControllerLed(request), arrival)) = script.next_request() else {
        panic!("missing lighting read")
    };
    assert!(!request.writing());
    assert_eq!((request.unit(), arrival), (unit, Some(unit)));
    script.deliver(Some(id), Reply::ControllerLed(unit, false, Ok(view)));
    app.replies();
    assert!(app.product.controller_led.is_some());
    let label = trf!("Apply saved {0}", format!("{} #010203", tr("Static")));
    click(&mut app, &label);
    let Some(Job::ControllerLed(request)) = &app.confirmation else {
        panic!("missing slot review")
    };
    assert!(!app.online);
    assert!(app.controller_confirmation_ready(app.confirmation.as_ref().unwrap()));
    app.hardware.lighting_disabled = true;
    assert!(!app.controller_confirmation_ready(app.confirmation.as_ref().unwrap()));
    app.hardware.lighting_disabled = false;
    let summary = App::controller_led_confirmation(request);
    assert!(summary.contains("#44D7B6") && summary.contains("#010203") && summary.contains('2'));
    app.resolve_confirmation(false);
    assert!(script.next_request().is_none());
    click(&mut app, &label);
    prefs(&mut app, [4, 5, 6]);
    app.resolve_confirmation(true);
    assert!(script.next_request().is_none());
    prefs(&mut app, [1, 2, 3]);
    click(&mut app, &trf!("Apply saved {0}", "75%"));
    app.hardware
        .arrivals
        .insert(PID, Unit::new(PID, b"controller", 2));
    app.resolve_confirmation(true);
    assert!(script.next_request().is_none());
    app.hardware.arrivals.insert(PID, unit);
    app.product.controller_led = Some(view);
    click(&mut app, &label);
    app.resolve_confirmation(true);
    let Some((_, Job::ControllerLed(request), arrival)) = script.next_request() else {
        panic!("missing reviewed setting")
    };
    assert_eq!((request.unit(), arrival), (unit, Some(unit)));
    assert!(request.writing() && app.product.controller_led.is_none());
    assert_eq!(app.library, before);
}
