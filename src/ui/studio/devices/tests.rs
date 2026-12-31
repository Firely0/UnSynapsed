use super::*;
use crate::studio::{Kind, Layer, Timeline};

const PID: u16 = 0x28d;
const KEYBOARD: Output = Output::Product(PID);

fn online(app: &mut App, arrival: u64, slot: u8) {
    let unit = Unit::new(PID, b"keyboard", arrival);
    app.hardware.connected = vec![PID];
    app.hardware.arrivals.insert(PID, unit);
    let panel = Panel::static_sample(PID, 5).with_sample_slot(Slot::named(slot, "Desk"));
    app.studio.panels.insert(PID, (unit, Ok(panel)));
}

fn editor(ctx: &Context, dir: &tempfile::TempDir) -> App {
    let mut app = App::workspace(ctx);
    app.test_desktop(dir);
    app.save_test_timeline("Save", Timeline::default());
    online(&mut app, 1, 1);
    app.open_product(PID);
    app
}

fn pointer(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn point(out: &FullOutput, label: &str) -> Option<Pos2> {
    out.shapes.iter().find_map(|s| match &s.shape {
        Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
        _ => None,
    })
}

fn frame(app: &mut App, ctx: &Context, events: Vec<Event>) -> FullOutput {
    crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600., 900.))),
            events,
            ..Default::default()
        },
        |ui| app.device_scene_controls(ui, KEYBOARD, PID),
    )
}

fn click(app: &mut App, ctx: &Context, label: &str) {
    let pos = point(&frame(app, ctx, vec![]), label).unwrap_or_else(|| panic!("Missing {label}"));
    frame(app, ctx, vec![Event::PointerMoved(pos), pointer(pos, true)]);
    frame(app, ctx, vec![pointer(pos, false)]);
}

#[test]
fn tkl_native_effect_reread_retries_only_the_failed_probe_and_never_rearms_startup() {
    use crate::catalog::{Control, Value};
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let pid = 0x02d7;
    let target = Output::Product(PRODUCTS[&pid].model);
    let unit = Unit::new(pid, b"tkl", 1);
    let level = (
        Control::Zone { tx: 0x1f, zone: 5 },
        Ok(Value::Brightness(128)),
    );
    let effect = Control::Effect {
        tx: 0x1f,
        zone: 5,
        mask: 0x10b,
    };
    let native = (effect, Ok(Value::Effect(1, [4, 5, 6])));
    let valid = vec![level.clone(), native.clone()];
    app.studio
        .panels
        .insert(pid, (unit, Err("0F/81 unsupported".into())));
    app.studio.startup.insert(target, Some((pid, unit)));
    app.studio.check_panel_effects(PID, &valid);
    for blocked in [
        vec![level.clone()],
        vec![native.clone()],
        vec![
            level.clone(),
            (
                Control::Effect {
                    tx: 0x9f,
                    zone: 5,
                    mask: 0x10b,
                },
                native.1.clone(),
            ),
        ],
        vec![
            level.clone(),
            (
                Control::Effect {
                    tx: 0x1f,
                    zone: 5,
                    mask: 8,
                },
                native.1.clone(),
            ),
        ],
        vec![
            level.clone(),
            native.clone(),
            (
                Control::Zone { tx: 0x1f, zone: 4 },
                Ok(Value::Brightness(65)),
            ),
        ],
        vec![level.clone(), (effect, Err("0F/82 unsupported".into()))],
        vec![level, (effect, Ok(Value::Effect(8, [0; 3])))],
        vec![
            native,
            (
                Control::Zone { tx: 0x1f, zone: 4 },
                Err("Unavailable".into()),
            ),
        ],
    ] {
        app.studio.check_panel_effects(pid, &blocked);
        assert!(app.studio.panels[&pid].1.is_err());
    }
    app.studio.check_panel_effects(pid, &valid);
    assert!(!app.studio.panels.contains_key(&pid));
    assert!(app.studio.startup.is_empty());
    assert!(app.pending.is_none() && app.confirmation.is_none());
    assert!(app.devices.device_lighting_request.is_none());
    app.studio
        .test_panel(pid, unit, Panel::static_sample(pid, 5));
    app.studio.check_panel_effects(pid, &valid);
    assert!(app.studio.panels[&pid].1.is_ok());
}

#[test]
fn interrupted_frame_shows_a_localized_manual_recovery_only_on_the_current_managed_device() {
    let old = Language::current();
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let pid = 0x026c;
    let unit = Unit::new(pid, b"keyboard", 1);
    app.hardware.connected.push(pid);
    app.hardware.arrivals.insert(pid, unit);
    app.studio
        .panels
        .insert(pid, (unit, Err(scenes::UNOWNED_CUSTOM.into())));
    let render = |app: &mut App, events, single| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300., 600.))),
                ..Default::default()
            },
            |ui| {
                if single {
                    assert!(app.show_panel_error(ui, pid));
                } else {
                    app.panel_status(ui);
                }
            },
        )
    };
    for &language in Language::ALL {
        language.activate();
        crate::ui::style::configure(&ctx);
        for (single, scale) in [(true, 1.), (false, 2.)] {
            ctx.set_pixels_per_point(scale);
            render(&mut app, vec![], single);
            let frame = render(&mut app, vec![], single);
            let hint = trf!(
                "Custom Frame is active. Close other RGB apps first. If playback was interrupted, choose {0} and start the scene again.",
                tr("Reset Lighting")
            );
            if language == Language::German {
                assert!(hint.starts_with("Ein benutzerdefinierter Frame ist aktiv."));
            }
            for label in [&hint[..], tr("Reset Lighting"), tr("Check lighting again")] {
                assert!(frame.shapes.iter().any(|s| matches!(&s.shape,
                    Shape::Text(t) if (t.galley.text() == label || label == hint && t.galley.text().ends_with(label))
                    && !t.galley.elided && s.clip_rect.expand(1.).contains_rect(t.visual_bounding_rect())
                )), "{language:?} {label} {scale}");
            }
        }
    }
    old.activate();
    assert!(app.devices.device_lighting_request.is_none());
    app.hardware.lighting_disabled = true;
    assert!(point(&render(&mut app, vec![], true), tr("Reset Lighting")).is_none());
    app.hardware.lighting_disabled = false;
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"keyboard", 2));
    assert!(point(&render(&mut app, vec![], false), tr("Reset Lighting")).is_none());
    app.hardware.arrivals.insert(pid, unit);
    app.studio
        .panels
        .insert(pid, (unit, Err("Unavailable".into())));
    assert!(point(&render(&mut app, vec![], true), tr("Reset Lighting")).is_none());
    app.studio
        .panels
        .insert(pid, (unit, Err(scenes::UNOWNED_CUSTOM.into())));
    let pos = point(&render(&mut app, vec![], false), tr("Reset Lighting")).unwrap();
    render(
        &mut app,
        vec![Event::PointerMoved(pos), pointer(pos, true)],
        false,
    );
    render(&mut app, vec![pointer(pos, false)], false);
    assert!(matches!(app.devices.device_lighting_request.take(),
        Some(units::DeviceLightingRequest::Reset(id, u)) if id == pid && u == unit));
    assert!(app.pending.is_none() && app.studio.pending.is_none());
    assert!(app.devices.reset_lighting.is_empty());
    assert!(app.studio.panels[&pid].1.is_err());
}

#[test]
fn a_device_button_plays_only_its_compatible_timeline_and_stop_remains_available() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = editor(&ctx, &dir);
    let mut other = Timeline::default();
    other.layers[0].target = Some(Output::Dock);
    app.save_test_timeline("A different output", other);
    let original = app.library.clone();
    let out = frame(&mut app, &ctx, vec![]);
    assert!(point(&out, "Save").is_some());
    assert!(point(&out, "A different output").is_none());
    assert!(app.pending.is_none());
    click(&mut app, &ctx, &trf!("Play on {0}", output_name(KEYBOARD)));
    let Some(Pending::Start(token, run)) = &app.studio.pending else {
        panic!("missing start")
    };
    assert_eq!(run.title, "Save");
    assert_eq!(run.targets.len(), 1);
    assert_eq!(run.routes[&KEYBOARD], (PID, Unit::new(PID, b"keyboard", 1)));
    let token = *token;
    app.pending = None;
    app.scene_result(Ok(()));
    // A different arrival's page cannot stop or replace this live token.
    online(&mut app, 2, 1);
    let out = frame(&mut app, &ctx, vec![]);
    assert!(point(&out, tr("Stop")).is_none());
    assert!(point(&out, &trf!("Play on {0}", output_name(KEYBOARD))).is_none());
    online(&mut app, 1, 1);
    // The Stop action doesn't depend on continued membership in the library.
    app.test_desktop(&tempfile::tempdir().unwrap());
    click(&mut app, &ctx, tr("Stop"));
    assert!(
        matches!(app.studio.pending, Some(Pending::Stop(id, Some(KEYBOARD), None)) if id == token)
    );
    assert!(app.library == original);
    assert!(app.startup_lighting().is_empty());
}

#[test]
fn approval_is_explicit_and_can_be_revoked_offline_from_studio() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = editor(&ctx, &dir);
    let label = trf!("Play on {0} when UnSynapsed opens", output_name(KEYBOARD));
    click(&mut app, &ctx, &label);
    assert_eq!(app.startup_lighting()[&KEYBOARD].name, "Save");
    app.poll_startup_lighting(&ctx);
    assert!(app.pending.is_none());
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    assert!(app.studio.startup.contains_key(&KEYBOARD));
    let program = Program::Layers(app.timelines()["Save"].clone());
    let mut draw = |events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                app.startup_lighting_controls(ui, Some("Save"), &program);
            },
        )
    };
    let pos = point(&draw(vec![]), &label).unwrap();
    draw(vec![Event::PointerMoved(pos), pointer(pos, true)]);
    draw(vec![pointer(pos, false)]);
    assert!(app.studio.startup.is_empty());
    assert!(app.startup_lighting().is_empty());
    app.test_desktop(&dir);
    assert!(app.startup_lighting().is_empty());
}

#[test]
fn a_press_cannot_migrate_to_another_slot_connection_or_revised_timeline() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = editor(&ctx, &dir);
    let label = trf!("Play on {0}", output_name(KEYBOARD));
    for n in 0..3 {
        let pos = point(&frame(&mut app, &ctx, vec![]), &label).unwrap();
        frame(
            &mut app,
            &ctx,
            vec![Event::PointerMoved(pos), pointer(pos, true)],
        );
        match n {
            0 => online(&mut app, 1, 2),
            1 => online(&mut app, 2, 2),
            _ => app.save_test_timeline(
                "Save",
                Timeline {
                    level: 77,
                    ..Default::default()
                },
            ),
        }
        frame(&mut app, &ctx, vec![pointer(pos, false)]);
        assert!(app.pending.is_none(), "stale click {n}");
    }
}

#[test]
fn paired_mouse_and_dock_offer_their_own_advanced_effects_without_writing() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    app.save_test_timeline("Studio Layers", Timeline::default());
    let mut link = unsynapsed_engine::simulation::dock([2, 1, 0, 0xe8, 0, 255, 255]);
    let slots = crate::pairing::Inventory::read(&mut link).unwrap();
    let scan = crate::worker::Inventory {
        arrivals: [(DOCK, Unit::new(DOCK, b"dock", 1))].into(),
        receiver_slots: [(DOCK, slots)].into(),
        paired_routes: [DOCK].into(),
        usb: vec![DOCK],
        ..Default::default()
    };
    app.reconnect.inventory(&scan);
    app.hardware.refresh(Ok(scan), false);
    app.pid = DOCK;
    app.online = true;
    app.snap.slot = 1;
    app.desk.advanced = true;
    app.zone = route(DOCK).model.zones[0].0;
    app.p.lights.insert(app.zone, Light::default());
    app.p.lights.insert(DOCK_ZONE, Light::default());
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.));
    for (page, label) in [
        (Screen::Lighting, tr("Play on mouse")),
        (Screen::DockLighting, tr("Play on dock")),
    ] {
        app.page = page;
        let before = app.p.clone();
        let out = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ui| app.lights(ui),
        );
        for text in [label, "Studio Layers"] {
            assert!(
                point(&out, text).is_some_and(|p| bounds.contains(p)),
                "{text}"
            );
        }
        assert_eq!(app.p, before);
        assert!(app.pending.is_none());
        assert!(app.startup_lighting().is_empty());
    }
}

#[test]
fn translated_device_controls_preserve_user_names_and_fit_narrow_cards() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = editor(&ctx, &dir);
    let old = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::style::configure_fonts(&ctx);
        ctx.set_pixels_per_point(1.5);
        let out = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(300.);
            app.device_scene_controls(ui, KEYBOARD, PID);
        });
        for label in [
            "Save".to_owned(),
            trf!("Play on {0}", output_name(KEYBOARD)),
            trf!("Play on {0} when UnSynapsed opens", output_name(KEYBOARD)),
        ] {
            assert!(
                out.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
                if t.galley.text() == label && t.galley.size().x <= 301. && !t.galley.elided)),
                "{lang:?} {label}"
            );
        }
    }
    old.activate();
    let mut incompatible = Timeline::default();
    incompatible.layers[0] = Layer::new(Kind::Battery, incompatible.length);
    app.save_test_timeline("Save", incompatible);
    assert!(app.compatible_timelines(KEYBOARD).is_empty());
    assert!(app.pending.is_none());
    assert!(app.startup_lighting().is_empty());
}

#[test]
fn a_studio_button_press_does_not_cross_a_profile_or_controller_change() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = editor(&ctx, &dir);
    let label = tr("Play");
    let render = |app: &mut App, events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| app.scene_play_controls(ui, "Save", &Program::Layers(Timeline::default()), None),
        )
    };
    for n in 0..3 {
        let pos = point(&render(&mut app, vec![]), label).unwrap();
        render(&mut app, vec![Event::PointerMoved(pos), pointer(pos, true)]);
        match n {
            0 => online(&mut app, 1, 2),
            1 => online(&mut app, 2, 2),
            _ => {
                let unit = app.hardware.arrival(PID).unwrap();
                let slot = Slot {
                    identity: Some([7; 16]),
                    ..Slot::named(2, "Desk")
                };
                app.studio.panels.insert(
                    PID,
                    (
                        unit,
                        Ok(Panel::static_sample(PID, 5).with_sample_slot(slot)),
                    ),
                );
            }
        }
        render(&mut app, vec![pointer(pos, false)]);
        assert!(app.pending.is_none(), "stale press {n}");
    }
    let pos = point(&render(&mut app, vec![]), label).unwrap();
    render(&mut app, vec![Event::PointerMoved(pos), pointer(pos, true)]);
    render(&mut app, vec![pointer(pos, false)]);
    assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
}
