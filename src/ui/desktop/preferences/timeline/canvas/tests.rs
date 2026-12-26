use super::*;

fn keyboard() -> Editor {
    let mut e = Editor::default();
    e.draft.layers[0].target = Some(Output::Product(619));
    e
}
fn pointer(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }
}
fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}
fn run(ctx: &Context, editor: &mut Editor, events: Vec<Event>, modifiers: Modifiers) -> FullOutput {
    let input = RawInput {
        events: [Event::ModifiersChanged(modifiers)]
            .into_iter()
            .chain(events)
            .collect(),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 1200.))),
        ..Default::default()
    };
    crate::ui::offscreen_frame(ctx, input, |ui| {
        let target = Output::Product(619);
        let zones = [(target, vec![(5, "Backlight")])].into();
        let maps = [(
            target,
            StudioMap {
                id: Some(1),
                frames: Ok(()),
                ports: None,
            },
        )]
        .into();
        editor.draw(ui, &zones, &maps, None);
    })
}
fn label(f: &FullOutput, name: &str) -> Pos2 {
    f.shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing key {name}"))
}
fn click(ctx: &Context, e: &mut Editor, p: Pos2, m: Modifiers) {
    run(ctx, e, vec![Event::PointerMoved(p), pointer(p, true, m)], m);
    run(ctx, e, vec![pointer(p, false, m)], m);
}
fn selected(e: &Editor) -> Vec<u8> {
    let map = layout::find(619, 1).unwrap();
    let layer = &e.draft.layers[e.selected];
    let mask = &layer.pixels.as_ref().unwrap().cells;
    map.visible()
        .filter(|c| mask.contains(&c.id))
        .filter_map(|c| c.key)
        .collect()
}
#[test]
fn move_uses_the_connected_edition_and_keeps_offline_defaults_offline() {
    let target = Output::Product(0x226);
    let mut canvas = Canvas::default();
    canvas.variants.insert(target, 3);
    let mut maps = Maps::new();
    assert_eq!(
        canvas.arrangement_map(target, &maps),
        layout::find(0x226, 3)
    );
    maps.insert(
        target,
        StudioMap {
            id: Some(1),
            frames: Ok(()),
            ports: None,
        },
    );
    assert_eq!(
        canvas.arrangement_map(target, &maps),
        layout::find(0x226, 1)
    );
    maps.get_mut(&target).unwrap().id = None;
    assert!(canvas.arrangement_map(target, &maps).is_none());
}

#[test]
fn saved_led_selection_warns_only_for_a_different_map_or_unverified_frames() {
    let target = Output::Product(0x026c);
    let zones = [(target, vec![(5, "Backlight")])].into();
    let mut e = Editor::default();
    e.draft.layers[0].target = Some(target);
    e.draft.layers[0].pixels = Some(Selection {
        layout: 1,
        cells: layout::find(0x026c, 1).unwrap().all(),
    });
    let original = e.draft.clone();
    let ctx = Context::default();
    for (edition, live, warning) in [
        (1, true, None),
        (5, true, None),
        (6, true, Some("UK (6)")),
        (1, false, Some("individual LED control")),
        (5, false, Some("individual LED control")),
    ] {
        let maps = [(
            target,
            StudioMap {
                id: Some(edition),
                frames: if live {
                    Ok(())
                } else {
                    Err(FrameIssue::NoCustomFrame)
                },
                ports: None,
            },
        )]
        .into();
        let mut draw = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 900.))),
                events,
                ..Default::default()
            };
            crate::ui::offscreen_frame(&ctx, input, |ui| e.canvas(ui, &zones, &maps, None))
        };
        let out = draw(vec![]);
        let notice = out.shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text().contains("Preview only") => Some(t.galley.text()),
            _ => None,
        });
        assert_eq!(notice.is_some(), warning.is_some(), "{edition} {live}");
        if let Some(text) = warning {
            assert!(notice.unwrap().contains(text));
        }
        if !live {
            let p = label(&out, "Check lighting again");
            draw(vec![
                Event::PointerMoved(p),
                pointer(p, true, Modifiers::NONE),
            ]);
            draw(vec![pointer(p, false, Modifiers::NONE)]);
        }
        assert_eq!(e.canvas.retry_lighting.take(), (!live).then_some(0x026c));
        assert_eq!(e.draft, original);
    }
}

#[test]
fn a_new_scene_explains_a_zone_only_connection_and_can_preview_individual_keys() {
    let target = Output::Product(0x0228);
    let zones = [(target, vec![(5, "Backlight")])].into();
    let issue = FrameIssue::NoCustomFrame;
    let maps = [(
        target,
        StudioMap {
            id: Some(1),
            frames: Err(issue),
            ports: None,
        },
    )]
    .into();
    let ctx = Context::default();
    let mut e = Editor::default();
    let draw = |e: &mut Editor, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 1200.))),
            events,
            ..Default::default()
        };
        crate::ui::offscreen_frame(&ctx, input, |ui| e.canvas(ui, &zones, &maps, None))
    };
    let click = |e: &mut Editor, p| {
        draw(
            e,
            vec![Event::PointerMoved(p), pointer(p, true, Modifiers::NONE)],
        );
        draw(e, vec![pointer(p, false, Modifiers::NONE)]);
    };
    draw(&mut e, vec![]);
    let out = draw(&mut e, vec![]);
    label(&out, &frame_issue(issue));
    label(&out, "Check lighting again");
    click(&mut e, label(&out, "W"));
    assert_eq!(e.draft.layers[0].mask, [5].into());
    assert!(e.draft.layers[0].pixels.is_none());
    click(&mut e, label(&out, "Offline preview"));
    let preview = draw(&mut e, vec![]);
    label(
        &preview,
        "Preview only. Could not verify individual LED control.",
    );
    click(&mut e, label(&preview, "W"));
    assert_eq!(e.canvas.retry_lighting, None);
    let layer = &e.draft.layers[0];
    assert_eq!(layer.target, Some(target));
    let selection = layer.pixels.as_ref().unwrap();
    assert_eq!(selection.layout, 1);
    let key = layout::find(0x0228, 1)
        .unwrap()
        .visible()
        .find(|c| c.key == Some(26))
        .unwrap();
    assert_eq!(selection.cells, [key.id].into());
}

#[test]
fn select_toggle_paint_undo_and_bucket_follow_rendered_keys() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let f = run(&ctx, &mut e, vec![], plain);
    let (w, a, d) = (label(&f, "W"), label(&f, "A"), label(&f, "D"));
    click(&ctx, &mut e, w, plain);
    assert_eq!(selected(&e), [26]);
    click(&ctx, &mut e, a, Modifiers::COMMAND);
    assert_eq!(selected(&e), [26, 4]);
    click(&ctx, &mut e, a, Modifiers::COMMAND);
    assert_eq!(selected(&e), [26]);
    run(&ctx, &mut e, vec![key(Key::P, plain)], plain);
    assert_eq!(e.canvas.tool, Tool::Pen);
    run(
        &ctx,
        &mut e,
        vec![Event::PointerMoved(a), pointer(a, true, plain)],
        plain,
    );
    run(&ctx, &mut e, vec![Event::PointerMoved(d)], plain);
    run(&ctx, &mut e, vec![pointer(d, false, plain)], plain);
    assert_eq!(selected(&e), [26, 4, 22, 7]);
    run(
        &ctx,
        &mut e,
        vec![key(Key::Z, Modifiers::COMMAND)],
        Modifiers::COMMAND,
    );
    assert_eq!(selected(&e), [26]);
    run(&ctx, &mut e, vec![key(Key::B, plain)], plain);
    assert_eq!(e.canvas.tool, Tool::Bucket);
    click(&ctx, &mut e, d, plain);
    assert_eq!(selected(&e), [26, 4, 22, 7]);
}
#[test]
fn reactive_can_be_added_previewed_and_edited_without_opening_the_keyboard() {
    let ctx = Context::default();
    let mut e = keyboard();
    let m = Modifiers::NONE;
    run(&ctx, &mut e, vec![], m);
    let frame = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&frame, "Reactive"), m);
    assert_eq!(e.draft.layers[e.selected].kind, Kind::Reactive);
    let frame = run(&ctx, &mut e, vec![], m);
    let w = label(&frame, "W");
    let before = e.draft.clone();
    run(&ctx, &mut e, vec![Event::PointerMoved(w)], m);
    let (target, cell, _, _) = e.canvas.pulse.unwrap();
    assert_eq!(target, Output::Product(619));
    assert!(
        layout::find(619, 1)
            .unwrap()
            .visible()
            .any(|c| c.id == cell && c.key == Some(26))
    );
    assert_eq!(e.draft, before);
    click(&ctx, &mut e, w, m);
    assert_eq!(selected(&e), [26]);
    let frame = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&frame, "Fast"), m);
    assert_eq!(e.draft.layers[e.selected].motion.period, Some(500));
    let frame = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&frame, "All"), m);
    assert!(e.draft.layers[e.selected].pixels.is_none());
    let frame = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&frame, "Random color"), m);
    assert!(e.draft.layers[e.selected].motion.random_color);
    e.draft.validate().unwrap();
}
#[test]
fn invalid_maps_and_visual_ids_do_not_reach_hardware() {
    let mut d = keyboard().draft;
    let l = &mut d.layers[0];
    l.pixels = Some(Selection {
        layout: 1,
        cells: [u16::MAX].into(),
    });
    assert!(d.validate().is_err());
    d.layers[0].pixels.as_mut().unwrap().cells = layout::find(619, 1).unwrap().all();
    d.validate().unwrap();
    let mut next = d.layers[0].clone();
    next.pixels.as_mut().unwrap().layout = 3;
    d.layers.push(next);
    assert!(d.validate().is_err());
    d.layers.pop();
    d.layers[0].target = None;
    assert!(d.validate().is_err());
}
#[test]
fn arrangement_is_scoped_and_survives_saving_a_timeline() {
    let mut d = Timeline::default();
    d.layers[0].kind = Kind::Wave;
    d.positions.insert(Output::Mouse, [0, 0]);
    d.positions.insert(Output::Dock, [230, 0]);
    let round: Timeline = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
    let color = |out| round.selected(out).sample(750, 1, 0, None, 0.).unwrap();
    assert_ne!(color(Output::Mouse), color(Output::Dock));
    assert_eq!(color(Output::Mouse), color(Output::Product(619)));
}

#[test]
fn gamer_room_default_overview_cards_do_not_overlap() {
    for extent in [220., 420., 800., 1280.] {
        for count in 1..=4 {
            let half = overview_half_extent(extent, count, 145.);
            let spacing = (extent - 2. * half - 12.) / count as f32;
            assert!(spacing >= 2. * half + 5.9);
        }
    }
}
