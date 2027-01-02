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
fn label_last(f: &FullOutput, name: &str) -> Pos2 {
    f.shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing key {name}"))
}
fn right_pointer(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn right_click(ctx: &Context, e: &mut Editor, p: Pos2) {
    let m = Modifiers::NONE;
    run(
        ctx,
        e,
        vec![Event::PointerMoved(p), right_pointer(p, true)],
        m,
    );
    run(ctx, e, vec![right_pointer(p, false)], m);
}
fn menu_action(ctx: &Context, e: &mut Editor, name: &str) {
    let m = Modifiers::NONE;
    let frame = run(ctx, e, vec![], m);
    let w = label(&frame, "W");
    right_click(ctx, e, w);
    let frame = run(ctx, e, vec![], m);
    let item = label_last(&frame, name);
    click(ctx, e, item, m);
}
fn click(ctx: &Context, e: &mut Editor, p: Pos2, m: Modifiers) {
    run(ctx, e, vec![Event::PointerMoved(p), pointer(p, true, m)], m);
    run(ctx, e, vec![pointer(p, false, m)], m);
}
fn drag_then_hover(ctx: &Context, e: &mut Editor, from: Pos2, to: Pos2) {
    let [press, held, mut release] = drag_with_release_motion(from, to);
    release.push(Event::PointerMoved(from));
    for events in [press, held, release] {
        run(ctx, e, events, Modifiers::NONE);
    }
}
fn disconnected_frame(editor: &mut Editor) -> FullOutput {
    let ctx = Context::default();
    crate::ui::configure_fonts(&ctx);
    crate::ui::offscreen_frame(
        &ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1200.))),
            ..Default::default()
        },
        |ui| editor.draw(ui, &Zones::new(), &Maps::new(), None),
    )
}
fn picked(e: &Editor) -> Vec<u8> {
    let map = layout::find(619, 1).unwrap();
    let cells = e.canvas.picks.as_ref().map(|p| &p.cells);
    map.visible()
        .filter(|c| cells.is_some_and(|cells| cells.contains(&c.id)))
        .filter_map(|c| c.key)
        .collect()
}
fn press(ctx: &Context, e: &mut Editor, name: &str) {
    let frame = run(ctx, e, vec![], Modifiers::NONE);
    click(ctx, e, label(&frame, name), Modifiers::NONE);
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
    let mut draft = Timeline::default();
    let mut canvas = Canvas::default();
    canvas.variants.insert(target, 3);
    let mut maps = Maps::new();
    assert_eq!(
        canvas.arrangement_map(target, &maps, &draft),
        layout::find(0x226, 3)
    );
    draft.layers[0].target = Some(target);
    draft.layers[0].pixels = Some(Selection {
        layout: 12,
        cells: layout::find(0x226, 12).unwrap().all(),
    });
    assert_eq!(
        canvas.arrangement_map(target, &maps, &draft),
        layout::find(0x226, 12)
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
        canvas.arrangement_map(target, &maps, &draft),
        layout::find(0x226, 1)
    );
    assert_eq!(
        canvas.overview_map(target, &maps, &draft),
        layout::find(0x226, 12)
    );
    maps.get_mut(&target).unwrap().id = None;
    assert!(canvas.arrangement_map(target, &maps, &draft).is_none());
}

#[test]
fn legacy_visual_maps_stay_editable_without_offering_live_checks() {
    let ctx = Context::default();
    for (model, id) in [
        (0x0221, 1),
        (0x0046, 0),
        (0x0c00, 0),
        (0x0203, 12),
        (0x0209, 16),
        (0x0211, 3),
        (0x0216, 1),
        (0x0239, 1),
        (0x02e0, 1),
        (0x02e1, 12),
        (0x051c, 0),
        (0x056b, 0),
        (0x0554, 0),
        (0x0574, 0),
        (0x05ab, 0),
        (0x0f36, 0),
    ] {
        let target = Output::Product(model);
        let map = layout::design::find(model, id).unwrap();
        let mut editor = Editor::default();
        let layer = &mut editor.draft.layers[0];
        layer.kind = Kind::Reactive;
        let board = Board {
            target,
            id,
            layout: map,
            pixels: true,
            guessed: false,
            zones: Vec::new(),
        };
        board.set(layer, map.all());
        assert!(layer.pixels.is_some());
        let before = editor.draft.clone();
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(580., 840.))),
                ..Default::default()
            },
            |ui| editor.canvas(ui, &Zones::new(), &Maps::new(), None),
        );
        let words = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected = trf!(
            "{0} supports offline preview only in Studio.",
            output_name(target)
        );
        assert!(words.contains(&expected.as_str()), "{words:?}");
        assert!(!words.contains(&tr("Check lighting again")));
        assert!(editor.canvas.retry_lighting.is_none());
        assert_eq!(before, editor.draft);
    }
}

#[test]
fn wrist_rest_selectors_reach_only_the_assigned_light_after_a_rotation() {
    for (id, map) in layout::variants(0x028d) {
        let art = art::for_layout(map);
        for turn in crate::studio::Orientation::ALL {
            for scale in [0.08, 0.36] {
                let view =
                    art::View::centered(pos2(220., 180.), art.bounds().unwrap(), scale, turn);
                let rects: Vec<_> = map.visible().map(|c| (c, chip(c, view))).collect();
                let mut reached = BTreeSet::new();
                for (cell, rect) in &rects {
                    if cell.id < 0x900 {
                        continue;
                    }
                    // Rounded corners have their own curved hit area.
                    let hit = [0.5, 0.25, 0.75, 0.1, 0.9].into_iter().any(|x| {
                        [0.5, 0.25, 0.75, 0.1, 0.9].into_iter().any(|y| {
                            let p = rect.min + rect.size() * vec2(x, y);
                            let probe = Rect::from_center_size(p, Vec2::splat(0.5));
                            hit_cell(&rects, &art, p, view) == Some(*cell)
                                && art.intersects(cell.id, *rect, probe, view)
                                && !rects.iter().any(|(other, r)| {
                                    other.id != cell.id && art.intersects(other.id, *r, probe, view)
                                })
                        })
                    });
                    assert!(hit, "028D.{id} {:X} {turn:?}", cell.id);
                    reached.insert(cell.leds[0]);
                }
                assert_eq!(reached, (0xe0..=0xf3).collect());
            }
        }
    }
}

#[test]
fn clicks_and_small_drags_agree_on_the_painted_light_or_its_external_handle() {
    let mut points = vec![
        // Painted mouse strips. The corresponding handles are outside.
        (0x0059, 0, 34., 577., Some(0x100)),
        (0x0060, 0, 34., 577., Some(0x100)),
        (0x006c, 0, 103., 1007., Some(0x100)),
        (0x0070, 0, 34., 577., Some(0x100)),
        (0x0086, 0, 72., 810., Some(0x100)),
        (0x0059, 0, -175., 577., Some(0x100)),
        (0x0287, 1, 4079., 219., Some(0x119)),
        (0x02b3, 1, 25., 532., Some(0x200)),
        (0x0f08, 0, 34., 330., Some(0)),
        (0x0f08, 0, -177., 330., Some(0)),
        (0x0f08, 0, 4062., 330., Some(6)),
        (0x0f08, 0, 4250., 330., Some(6)),
        (0x0f13, 0, 1087., 3122., Some(1)),
        (0x0f13, 0, 2080., 3122., Some(1)),
        (0x0c06, 0, 5., 942., Some(0)),
        (0x0c06, 0, 2048., 942., None),
        // Grouped media lights, volume and microphone controls.
        (0x0266, 12, 3408., 198., Some(0x14)),
        (0x0266, 12, 3582., 198., Some(0x14)),
        (0x0266, 12, 3755., 198., Some(0x14)),
        (0x0266, 12, 3985., 198., Some(0x16)),
        (0x056f, 0, 1069., 1024., Some(3)),
        (0x056f, 0, 1782., 1024., Some(6)),
        (0x056f, 0, 2494., 1024., Some(9)),
        // These smaller keyboard zones overlap the bounds of a larger zone.
        (0x028f, 1, 909., 473., Some(2)),
        (0x028f, 1, 320., 565., Some(0)),
        (0x02a1, 2, 903., 467., Some(1)),
        (0x02a3, 1, 1148., 582., Some(2)),
        (0x02c4, 1, 2669., 624., Some(11)),
    ];
    for (edition, _) in layout::design::variants(0x028d) {
        for (x, id) in [
            (3416., 0x115),
            (3584., 0x116),
            (3743., 0x117),
            (3907., 0x118),
        ] {
            points.push((0x028d, edition, x, 217., Some(id)));
        }
    }
    for (model, edition, x, y, id) in points {
        let map = layout::design::find(model, edition).unwrap();
        let art = art::for_layout(map);
        for turn in crate::studio::Orientation::ALL {
            for scale in [0.08, 0.36] {
                let view = art::View::centered(pos2(200., 180.), Rect::ZERO, scale, turn);
                let rects = display_cells(map, view);
                let point = view.point(pos2(x, y));
                let desc = format!("{model:04X}.{edition} {point:?} {turn:?}");
                assert_eq!(
                    hit_cell(&rects, &art, point, view).map(|c| c.id),
                    id,
                    "{desc}"
                );
                let marquee = Rect::from_center_size(point, Vec2::splat(2.25));
                assert_eq!(
                    marquee_hits(&rects, &art, marquee, view),
                    id.into_iter().collect(),
                    "{desc}"
                );
            }
        }
    }
}

#[test]
fn marquee_keeps_crossed_lights_and_full_zone_selections() {
    for (model, edition, from, to, expected) in [
        (0x028f, 1, [909., 473.], [1740., 473.], vec![2, 3, 4]),
        (
            0x0266,
            12,
            [3408., 198.],
            [4067., 22.],
            vec![0x14, 0x16, 0x17],
        ),
        (0x0f08, 0, [-100., 330.], [4250., 330.], vec![0, 6]),
    ] {
        let map = layout::design::find(model, edition).unwrap();
        let art = art::for_layout(map);
        let expected: Set = expected.into_iter().collect();
        for turn in crate::studio::Orientation::ALL {
            let view = art::View::centered(pos2(200., 180.), Rect::ZERO, 0.08, turn);
            let cells = display_cells(map, view);
            let marquee = Rect::from_two_pos(view.point(from.into()), view.point(to.into()));
            assert_eq!(
                marquee_hits(&cells, &art, marquee, view),
                expected,
                "{model:04X}.{edition} {turn:?}"
            );
        }
    }
}

#[test]
fn every_distinct_map_has_individually_reachable_canvas_targets() {
    let mut seen = BTreeSet::new();
    for model in layout::design::models() {
        for (id, map) in layout::design::variants(model) {
            if !seen.insert(std::ptr::from_ref(map)) {
                continue;
            }
            let art = art::for_layout(map);
            let bounds =
                Rect::from_min_size(Pos2::ZERO, vec2(map.size[0] as f32, map.size[1] as f32));
            for turn in crate::studio::Orientation::ALL {
                for scale in [0.08, 0.36] {
                    let view = art::View::centered(pos2(220., 180.), bounds, scale, turn);
                    let rects = display_cells(map, view);
                    for (cell, rect) in &rects {
                        let selected = |x, y| {
                            let pt = rect.min + rect.size() * vec2(x, y);
                            if !art.hit(cell.id, *rect, pt, view)
                                || hit_cell(&rects, &art, pt, view) != Some(*cell)
                            {
                                return false;
                            }
                            // All drags pass the canvas threshold of three points.
                            [Vec2::splat(2.25), vec2(0.4, 3.2), vec2(3.2, 0.4)]
                                .into_iter()
                                .any(|size| {
                                    marquee_hits(
                                        &rects,
                                        &art,
                                        Rect::from_center_size(pt, size),
                                        view,
                                    ) == Set::from([cell.id])
                                })
                        };
                        // Include the far edges for hollow and slanted targets.
                        let samples = [
                            0.5, 0.25, 0.75, 0.1, 0.9, 0.05, 0.95, 0.025, 0.975, 0.01, 0.99,
                        ];
                        let reached = samples
                            .into_iter()
                            .any(|x| samples.into_iter().any(|y| selected(x, y)))
                            || (0..49).any(|i| {
                                (0..49).any(|j| {
                                    selected((i as f32 + 0.5) / 49., (j as f32 + 0.5) / 49.)
                                })
                            });
                        assert!(
                            reached,
                            "{model:04X}.{id} selector {:X} {turn:?} {scale}",
                            cell.id
                        );
                    }
                }
            }
        }
    }
    assert!(seen.len() >= 400);
}

#[test]
fn regional_grids_keep_every_light_reachable_at_four_rotations() {
    for (model, id) in [
        (0x028f, 13),
        (0x02a1, 14),
        (0x02a3, 20),
        (0x02a6, 2),
        (0x02cf, 2),
        (0x02cf, 7),
        (0x02d0, 8),
        (0x02d8, 8),
        (0x02d4, 2),
        (0x02d4, 10),
        (0x02c4, 13),
        (0x02c4, 14),
    ] {
        let map = layout::find(model, id).unwrap();
        let art = art::for_layout(map);
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(map.size[0] as f32, map.size[1] as f32));
        for turn in crate::studio::Orientation::ALL {
            for scale in [0.08, 0.36] {
                let view = art::View::centered(pos2(220., 180.), bounds, scale, turn);
                let rects: Vec<_> = map.visible().map(|c| (c, chip(c, view))).collect();
                for (cell, rect) in &rects {
                    let reached = [0.5, 0.25, 0.75].into_iter().any(|x| {
                        [0.5, 0.25, 0.75].into_iter().any(|y| {
                            let pt = rect.min + rect.size() * vec2(x, y);
                            hit_cell(&rects, &art, pt, view) == Some(*cell)
                        })
                    });
                    assert!(reached, "{model:04X}.{id} cell {:X} {turn:?}", cell.id);
                }
            }
        }
    }
}

#[test]
fn generic_keyboard_positions_are_labeled_in_every_language_without_changing_the_selection() {
    use crate::i18n::Language;
    let old = Language::current();
    let ctx = Context::default();
    for &language in Language::ALL {
        language.activate();
        crate::ui::configure_fonts(&ctx);
        let note = tr("Light positions on this grid are approximate.");
        if language.code() == "de" {
            assert_eq!(
                note,
                "Die Lichtpositionen in diesem Raster sind ungefähre Angaben."
            );
        }
        for (model, id, live, generic) in [
            (0x02c4, 13, true, true),
            (0x02c4, 14, false, true),
            (0x02d4, 13, true, false),
            (0x02a6, 2, false, false),
        ] {
            let target = Output::Product(model);
            let cell = layout::find(model, id).unwrap().visible().next().unwrap();
            let mut editor = Editor::default();
            let layer = &mut editor.draft.layers[0];
            layer.target = Some(target);
            layer.pixels = Some(Selection {
                layout: id,
                cells: [cell.id].into(),
            });
            let before = editor.draft.clone();
            let mut maps = Maps::new();
            let mut zones = Zones::new();
            if live {
                zones.insert(target, vec![(5, "Backlight")]);
                maps.insert(
                    target,
                    StudioMap {
                        id: Some(id),
                        frames: Ok(()),
                        ports: None,
                    },
                );
            }
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390., 920.))),
                    ..Default::default()
                },
                |ui| editor.canvas(ui, &zones, &maps, None),
            );
            let shown = frame.shapes.iter().any(|shape| {
                matches!(&shape.shape, Shape::Text(t)
                if t.galley.text() == note && t.visual_bounding_rect().right() <= 391.)
            });
            assert_eq!(shown, generic, "{} {model:04X}.{id}", language.code());
            assert_eq!(editor.draft, before);
            assert_eq!(editor.canvas.retry_lighting, None);
            assert_eq!(editor.quick_board(&zones, &maps).unwrap().id, id);
        }
    }
    old.activate();
}

#[test]
fn regional_previews_stay_local_on_a_connected_backlight() {
    use crate::i18n::Language;
    let ctx = Context::default();
    let old = Language::current();
    for &language in Language::ALL {
        language.activate();
        crate::ui::configure_fonts(&ctx);
        for (model, layout, cell, id) in [
            (0x025d, 12, 0x10e, None),
            (0x025d, 12, 0x10e, Some(1)),
            (0x02e3, 1, 0x40f, None),
        ] {
            let target = Output::Product(model);
            let zones = [(target, vec![(5, "Backlight")])].into();
            let mut editor = Editor::default();
            let layer = &mut editor.draft.layers[0];
            layer.target = Some(target);
            layer.pixels = Some(Selection {
                layout,
                cells: [cell].into(),
            });
            let before = editor.draft.clone();
            let maps = [(
                target,
                StudioMap {
                    id,
                    frames: id.map(|_| ()).ok_or(FrameIssue::UnknownLayout),
                    ports: None,
                },
            )]
            .into();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(980., 1280.))),
                    ..Default::default()
                },
                |ui| editor.draw(ui, &zones, &maps, None),
            );
            let expected = trf!(
                "{0} supports offline preview only in Studio.",
                format!("{} · {}", output_name(target), layout_name(layout))
            );
            label(&frame, &expected);
            assert!(!frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
                if t.galley.text() == tr("All zones") || t.galley.text() == tr("Check lighting again"))));
            assert_eq!(editor.draft, before);
            assert_eq!(editor.canvas.retry_lighting, None);
            let board = editor.quick_board(&zones, &maps).unwrap();
            assert!(board.pixels && board.layout.preview_only());
            assert_eq!(board.id, layout);
        }
    }
    old.activate();
}

#[test]
fn disconnected_zone_previews_keep_the_two_speaker_rings_and_the_dock_separate() {
    let target = Output::Product(0x0517);
    let dock = Output::Product(0x007e);
    let zones = offline_zones(target).unwrap();
    assert_eq!(zones, [(16, "Right"), (17, "Left")]);
    assert_eq!(offline_zone_layout(0x0517), Some(0));
    assert_eq!(offline_zones(dock).unwrap(), [(0, "All zones")]);
    let board = Board {
        target,
        id: 0,
        layout: layout::find(0x0517, 0).unwrap(),
        pixels: false,
        guessed: false,
        zones: zones.clone(),
    };
    let mut editor = Editor::default();
    let mut right = Layer::new(Kind::Static, editor.draft.length);
    right.target = Some(target);
    right.mask.insert(16);
    right.stops.insert(0, [209, 30, 20]);
    let mut left = right.clone();
    left.mask = [17].into();
    left.stops.insert(0, [10, 223, 70]);
    let mut other = right.clone();
    other.target = Some(dock);
    other.mask.clear();
    other.stops.insert(0, [10, 45, 250]);
    editor.draft.layers = vec![other, right, left];
    editor.draft.level = 100;
    editor.selected = 1;
    let before = editor.draft.clone();
    let selected = before.selected(target);
    for cell in board.layout.visible() {
        let rgb = if cell.region == 16 {
            [209, 30, 20]
        } else {
            [10, 223, 70]
        };
        assert_eq!(board.color(&selected, cell, 0, None, None), Some(rgb));
    }
    let frame = disconnected_frame(&mut editor);
    for text in ["Offline preview", "Left", "Right", output_name(dock)] {
        label(&frame, text);
    }
    for rgb in [[209, 30, 20], [10, 223, 70], [10, 45, 250]] {
        assert!(frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == swatch(rgb) && r.rect.size() == vec2(24.,20.))));
    }
    assert_eq!(editor.draft, before);
    assert_eq!(editor.canvas.retry_lighting, None);
    // Identical regions across different regional shapes allow swatches,
    // but a zone-only file does not identify a keyboard geometry.
    assert_eq!(offline_zone_layout(0x0233), None);
    assert!(
        editor
            .canvas
            .arrangement_map(Output::Product(0x0233), &Maps::new(), &editor.draft)
            .is_none()
    );
    assert_eq!(
        editor
            .canvas
            .arrangement_map(target, &Maps::new(), &editor.draft),
        Some(board.layout)
    );
    assert_eq!(
        offline_zones(Output::Product(0x0233)).unwrap(),
        [(0, "All zones")]
    );
    for id in [0x0221, 0x0257, 0xffff] {
        assert!(offline_zones(Output::Product(id)).is_none());
    }
}

#[test]
fn studio_preview_random_phase_lasts_until_rewind_and_stays_out_of_the_draft() {
    let ctx = Context::default();
    crate::ui::configure_fonts(&ctx);
    let mut editor = keyboard();
    editor.draft.layers[0].change(Kind::Breathing);
    editor.draft.layers[0].motion.trigger = Some(crate::studio::Trigger::Random);
    let draft = editor.draft.clone();
    let preview = |e: &Editor| {
        let mut scene = None;
        let _ = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            scene = Some(e.canvas.preview(ui, Cow::Borrowed(&e.draft)).into_owned());
        });
        scene.unwrap()
    };
    let press = |e: &mut Editor, command| {
        let frame = run(&ctx, e, vec![], Modifiers::NONE);
        click(&ctx, e, label(&frame, command), Modifiers::NONE);
    };
    assert_eq!(preview(&editor), draft);
    press(&mut editor, "Play preview");
    assert!(editor.animation.is_some());
    let playing = preview(&editor);
    assert_ne!(playing, draft);
    assert_eq!(
        serde_json::to_value(&playing).unwrap(),
        serde_json::to_value(&draft).unwrap()
    );
    assert_eq!(preview(&editor), playing);
    press(&mut editor, "Pause preview");
    assert!(editor.animation.is_none());
    assert_eq!(preview(&editor), playing);
    editor.position = 1711;
    press(&mut editor, "Play preview");
    assert_eq!(preview(&editor), playing);
    press(&mut editor, "Rewind");
    assert_eq!(editor.position, 0);
    assert_eq!(preview(&editor), draft);
    assert_eq!(editor.draft, draft);
    assert!(editor.history.is_empty());
}

#[test]
fn studio_preview_global_swatch_follows_offline_press_and_release() {
    use crate::studio::trigger::{Edge, Keys, Stop, Trigger};
    let mut editor = Editor::default();
    let rgb = [125, 66, 23];
    let mut layer = Layer::new(Kind::Static, editor.draft.length);
    layer.motion.trigger = Some(Trigger::Input {
        keys: Keys::Selected,
        edge: Edge::Press,
        stop: Stop::Release,
    });
    layer.stops = [(0, rgb), (1000, rgb)].into();
    editor.draft.layers = vec![layer];
    editor.draft.level = 100;
    let draft = editor.draft.clone();
    let lit = |e: &mut Editor| {
        let frame = disconnected_frame(e);
        label(&frame, "Preview");
        frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect.size() == vec2(24., 20.) && r.fill == swatch(rgb)))
    };
    assert!(!lit(&mut editor));
    editor
        .canvas
        .simulated_buttons
        .get_or_insert_default()
        .update(true, false, true, Instant::now());
    assert!(lit(&mut editor));
    editor
        .canvas
        .simulated_buttons
        .get_or_insert_default()
        .update(false, true, false, Instant::now());
    assert!(!lit(&mut editor));
    assert_eq!(editor.draft, draft);
}

#[test]
fn simulated_audio_preview_uses_the_timeline_clock_for_keys_and_zones() {
    let mut editor = Editor::default();
    let target = Output::Product(0x0221);
    let map = layout::design::find(0x0221, 12).unwrap();
    let cell = map.visible().next().unwrap();
    let board = Board {
        target,
        id: 12,
        layout: map,
        pixels: true,
        guessed: false,
        zones: Vec::new(),
    };
    let mut audio = Layer::new(Kind::Audio, editor.draft.length);
    audio.motion.palette = true;
    audio.stops = [(0, [0; 3]), (1000, [130, 40, 255])].into();
    board.set(&mut audio, [cell.id].into());
    editor.draft.layers = vec![audio.clone()];
    let before = editor.draft.clone();
    editor.position = 500;
    let frame = disconnected_frame(&mut editor);
    label(&frame, "Audio Meter previews use simulated levels.");
    assert!(
        !frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "All zones"))
    );
    assert_eq!(editor.draft, before);
    assert_eq!(editor.canvas.retry_lighting, None);
    assert_eq!(
        board.color(&before, cell, 500, None, None),
        Some([130, 40, 255])
    );
    assert_eq!(board.color(&before, cell, 1500, None, None), Some([0; 3]));
    assert_eq!(
        board.color(&before, cell, 2500, None, None),
        Some([130, 40, 255])
    );
    let zone = Output::Product(0x007e);
    let labels = offline_zones(zone).unwrap();
    let board = Board {
        target: zone,
        id: 0,
        layout: layout::find(0x007e, 0).unwrap(),
        pixels: false,
        guessed: false,
        zones: labels.clone(),
    };
    let cell = board.layout.visible().next().unwrap();
    audio.target = Some(zone);
    audio.pixels = None;
    editor.draft.layers = vec![audio];
    assert_eq!(
        board.color(&editor.draft, cell, 500, None, None),
        Some([130, 40, 255])
    );
    assert_eq!(
        board.color(&editor.draft, cell, 1500, None, None),
        Some([0; 3])
    );
    assert_eq!(preview_level(25, 100), 1.);
    assert_eq!(preview_level(75, 100), 0.);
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
    let before = e.draft.clone();
    let chosen = |e: &mut Editor, p| {
        click(e, p);
        assert_eq!(e.draft, before);
        let mut l = e.draft.layers[0].clone();
        e.canvas.picks.as_ref().unwrap().apply(&mut l);
        l
    };
    // Without single lights the only zone is the whole keyboard.
    let l = chosen(&mut e, label(&out, "W"));
    assert_eq!(l.target, Some(target));
    assert!(l.mask.is_empty() && l.pixels.is_none());
    click(&mut e, label(&out, "Offline preview"));
    let preview = draw(&mut e, vec![]);
    label(
        &preview,
        "Preview only. Could not verify individual LED control.",
    );
    let layer = chosen(&mut e, label(&preview, "W"));
    assert_eq!(e.canvas.retry_lighting, None);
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
fn final_pointer_motion_resizes_the_panels_without_editing_the_timeline() {
    let ctx = Context::default();
    let mut e = keyboard();
    let m = Modifiers::NONE;
    e.canvas.preview_height = Some(220.);
    let before = e.draft.clone();
    run(&ctx, &mut e, vec![], m);
    let frame = run(&ctx, &mut e, vec![], m);
    let panels: Vec<_> = frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == Color32::from_gray(26) && r.rect.height() == 720. => {
                Some(r.rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(panels.len(), 3);
    let divider = frame
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == EDGE && r.rect.height() == 2. && r.rect.width() > 300. => {
                Some(r.rect.center())
            }
            _ => None,
        })
        .expect("preview divider");
    let finish =
        |e: &mut Editor, from: Pos2, delta: Vec2| drag_then_hover(&ctx, e, from, from + delta);
    finish(&mut e, divider, vec2(0., 40.));
    finish(
        &mut e,
        panels[0].right_center() + vec2(3., 0.),
        vec2(40., 0.),
    );
    finish(
        &mut e,
        panels[2].left_center() - vec2(3., 0.),
        vec2(-40., 0.),
    );
    assert_eq!(
        (e.canvas.preview_height, e.rack.width, e.properties_width),
        (Some(260.), 290., Some(294.))
    );
    assert!(e.history.is_empty() && e.draft == before);
}

#[test]
fn final_pointer_motion_pans_the_board_without_changing_its_selection() {
    let ctx = Context::default();
    let mut e = keyboard();
    let m = Modifiers::NONE;
    run(&ctx, &mut e, vec![], m);
    let frame = run(&ctx, &mut e, vec![], m);
    let from = label(&frame, "W");
    e.canvas.hand = true;
    e.canvas.zoom = 4.;
    let before = e.draft.clone();
    drag_then_hover(&ctx, &mut e, from, from + vec2(40., 0.));
    assert_eq!(e.canvas.pan.x, 40.);
    assert!(e.history.is_empty() && e.draft == before);
}

#[test]
fn rotating_a_board_moves_real_contours_and_the_center_picker_together() {
    use crate::studio::Orientation;
    let target = Output::Product(619);
    let map = layout::find(619, 1).unwrap();
    let w = map.visible().find(|c| c.key == Some(26)).unwrap();
    let [x, y, _, _] = w.bounds;
    let expected = [x, y].map(f32::from);
    for turn in Orientation::ALL {
        let ctx = Context::default();
        let mut e = keyboard();
        let m = Modifiers::NONE;
        e.draft.rotate(target, turn);
        run(&ctx, &mut e, vec![], m);
        let painted = run(&ctx, &mut e, vec![], m);
        let point = label(&painted, "W");
        click(&ctx, &mut e, point, m);
        assert_eq!(picked(&e), [26], "{turn:?}");
        press(&ctx, &mut e, "Only here");
        assert_eq!(selected(&e), [26], "{turn:?}");
        let layer = &mut e.draft.layers[0];
        layer.change(Kind::Wheel);
        assert_eq!(layer.pixels.as_ref().unwrap().cells, Set::from([w.id]));
        for room in [false, true] {
            e.draft.layers[0].motion.canvas_center = room.then_some([0, 0]);
            e.canvas.center = true;
            let painted = run(&ctx, &mut e, vec![], m);
            let point = label(&painted, "W");
            let before = e.draft.clone();
            for event in
                crate::ui::test_input::drag(point, point + vec2(30., 0.), PointerButton::Secondary)
            {
                run(&ctx, &mut e, vec![event], m);
            }
            assert!(e.canvas.center && e.draft == before);
            click(&ctx, &mut e, point, m);
            let picked = e.draft.local_center(&e.draft.layers[0], map);
            e.canvas.center = true;
            let history_len = e.history.len();
            drag_then_hover(&ctx, &mut e, label(&painted, "D"), point);
            assert!(!e.canvas.center);
            assert_eq!(e.draft.local_center(&e.draft.layers[0], map), picked);
            assert_eq!(e.history.len(), history_len);
            for i in 0..2 {
                assert!(
                    (picked[i] - expected[i]).abs() < 40.,
                    "{turn:?} {room} {picked:?} {expected:?}"
                );
            }
            assert_eq!(e.draft.layers[0].motion.canvas_center.is_some(), room);
            assert_eq!(selected(&e), [26]);
        }
    }
}

#[test]
fn holding_an_arrow_key_in_move_is_one_edit() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    e.canvas.tool = Tool::Move;
    run(&ctx, &mut e, vec![], plain);
    let before = e.draft.clone();
    for _ in 0..3 {
        run(&ctx, &mut e, vec![key(Key::ArrowLeft, plain)], plain);
    }
    assert!(e.history.is_empty());
    let release = Event::Key {
        key: Key::ArrowLeft,
        physical_key: Some(Key::ArrowLeft),
        pressed: false,
        repeat: false,
        modifiers: plain,
    };
    run(&ctx, &mut e, vec![release], plain);
    assert_eq!(e.history, [before]);
    assert_eq!(e.draft.positions[&Output::Product(619)][0], -15);
}
#[test]
fn move_rotates_only_the_selected_device_and_undo_restores_its_dimensions() {
    use crate::studio::Orientation;
    let target = Output::Product(619);
    let ctx = Context::default();
    let mut e = keyboard();
    let m = Modifiers::NONE;
    e.draft.positions.insert(target, [0, 0]);
    e.draft.extents.insert(target, [530, 180]);
    e.canvas.tool = Tool::Move;
    run(&ctx, &mut e, vec![], m);
    let painted = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&painted, tr("Clockwise")), m);
    assert_eq!(e.draft.orientation(target), Orientation::Right);
    assert_eq!(e.draft.extents[&target], [180, 530]);
    run(
        &ctx,
        &mut e,
        vec![key(Key::Z, Modifiers::COMMAND)],
        Modifiers::COMMAND,
    );
    assert_eq!(e.draft.orientation(target), Orientation::Upright);
    assert_eq!(e.draft.extents[&target], [530, 180]);
}

#[test]
fn select_toggle_paint_undo_and_bucket_follow_rendered_keys() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let f = run(&ctx, &mut e, vec![], plain);
    let (w, a, d) = (label(&f, "W"), label(&f, "A"), label(&f, "D"));
    let before = e.draft.clone();
    click(&ctx, &mut e, w, plain);
    assert_eq!(picked(&e), [26]);
    click(&ctx, &mut e, a, Modifiers::COMMAND);
    assert_eq!(picked(&e), [26, 4]);
    click(&ctx, &mut e, a, Modifiers::COMMAND);
    assert_eq!(picked(&e), [26]);
    assert_eq!(e.draft, before);
    press(&ctx, &mut e, "Only here");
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
    run(
        &ctx,
        &mut e,
        vec![
            pointer(d, false, plain),
            Event::PointerMoved(label(&f, "F")),
        ],
        plain,
    );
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
fn selecting_changes_no_effect_until_a_button_or_a_new_effect_uses_it() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let f = run(&ctx, &mut e, vec![], plain);
    let (w, a) = (label(&f, "W"), label(&f, "A"));
    let before = e.draft.clone();
    for name in ["All", "Invert"] {
        press(&ctx, &mut e, name);
        assert_eq!(e.draft, before, "{name}");
    }
    assert!(e.canvas.picks.is_none(), "nothing is left after Invert");
    click(&ctx, &mut e, w, plain);
    press(&ctx, &mut e, "Only here");
    assert_eq!(selected(&e), [26]);
    click(&ctx, &mut e, a, plain);
    assert_eq!(selected(&e), [26]);
    press(&ctx, &mut e, "Add here");
    assert_eq!(selected(&e), [26, 4]);
    // Delete turns the effect off there and never removes the layer too.
    e.draft.layers.push(Layer::new(Kind::Static, 4000));
    for _ in 0..3 {
        run(&ctx, &mut e, vec![key(Key::Delete, plain)], plain);
        assert_eq!(selected(&e), [26]);
        assert_eq!(e.draft.layers.len(), 2);
    }
    // A new effect lands on the selection.
    press(&ctx, &mut e, "Wave");
    assert_eq!(e.draft.layers.len(), 3);
    assert_eq!(e.draft.layers[e.selected].kind, Kind::Wave);
    assert_eq!(selected(&e), [4]);
    run(&ctx, &mut e, vec![key(Key::Escape, plain)], plain);
    assert!(e.canvas.picks.is_none());
    e.draft.validate().unwrap();
}
#[test]
fn effects_can_be_dragged_to_the_selection_the_device_or_a_layer() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let f = run(&ctx, &mut e, vec![], plain);
    let (w, a) = (label(&f, "W"), label(&f, "A"));
    let drag = |e: &mut Editor, name: &str, to: Pos2| {
        let f = run(&ctx, e, vec![], plain);
        let from = label(&f, name);
        run(
            &ctx,
            e,
            vec![Event::PointerMoved(from), pointer(from, true, plain)],
            plain,
        );
        run(
            &ctx,
            e,
            vec![Event::PointerMoved(from.lerp(to, 0.5))],
            plain,
        );
        run(&ctx, e, vec![Event::PointerMoved(to)], plain);
        run(&ctx, e, vec![pointer(to, false, plain)], plain);
    };
    click(&ctx, &mut e, w, plain);
    drag(&mut e, "Wave", w);
    assert_eq!(e.draft.layers.len(), 2);
    assert_eq!(e.draft.layers[0].kind, Kind::Wave);
    assert_eq!(selected(&e), [26]);
    // Outside the selection it covers the whole device.
    drag(&mut e, "Fire", a);
    let layer = &e.draft.layers[0];
    assert_eq!(layer.kind, Kind::Fire);
    assert_eq!(layer.target, Some(Output::Product(619)));
    let all = layout::find(619, 1).unwrap().all();
    assert_eq!(layer.pixels.as_ref().unwrap().cells, all);
    assert_eq!(picked(&e), [26], "the selection stays");
    // On a layer it takes that place in the list.
    let f = run(&ctx, &mut e, vec![], plain);
    let row = label(&f, "Gradient") + vec2(0., 6.);
    drag(&mut e, "Static", row);
    let kinds: Vec<_> = e.draft.layers.iter().map(|l| l.kind).collect();
    assert_eq!(
        kinds,
        [Kind::Fire, Kind::Wave, Kind::Gradient, Kind::Static]
    );
    assert_eq!(e.selected, 3);
    // Letting go beside every target adds nothing.
    drag(&mut e, "Starlight", pos2(1025., 1195.));
    assert_eq!(e.draft.layers.len(), 4);
    e.draft.validate().unwrap();
}
#[test]
fn escape_cancels_an_effect_drag() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let f = run(&ctx, &mut e, vec![], plain);
    let (from, to) = (label(&f, "Wave"), label(&f, "W"));
    let before = e.draft.clone();
    for cancel in [true, false] {
        let mut steps = vec![
            vec![Event::PointerMoved(from), pointer(from, true, plain)],
            vec![Event::PointerMoved(from.lerp(to, 0.5))],
            vec![Event::PointerMoved(to)],
        ];
        if cancel {
            steps.push(vec![key(Key::Escape, plain)]);
        }
        steps.extend([vec![pointer(to, false, plain)], vec![]]);
        for events in steps {
            run(&ctx, &mut e, events, plain);
        }
        assert_eq!(e.draft == before, cancel);
    }
    assert_eq!(e.draft.layers[0].kind, Kind::Wave);
}
#[test]
fn dropping_an_effect_requires_a_device_or_the_all_devices_target() {
    let ctx = Context::default();
    let (keys, mat) = (Output::Product(0x226), Output::Product(0x0c00));
    let zones = Zones::from([
        (keys, vec![(5, "Backlight")]),
        (mat, vec![(0, "All zones")]),
    ]);
    let maps = Maps::new();
    let mut e = Editor::default();
    let frame = |e: &mut Editor, events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1000.))),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui, &zones, &maps, None),
        )
    };
    frame(&mut e, vec![]);
    let shown = frame(&mut e, vec![]);
    let from = label(&shown, tr("Wave"));
    let card = label(&shown, output_name(keys));
    // Another mouse button never carries an effect away.
    let before = e.draft.clone();
    for event in crate::ui::test_input::drag(from, card, PointerButton::Secondary) {
        frame(&mut e, vec![event]);
    }
    assert_eq!(e.draft, before);
    // The corner of the canvas is free of devices.
    let beside = shown
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == Color32::from_gray(11) && r.rect.contains(card) => {
                Some(r.rect.min + vec2(5., 5.))
            }
            _ => None,
        })
        .expect("The canvas");
    for event in crate::ui::test_input::drag(from, beside, PointerButton::Primary) {
        frame(&mut e, vec![event]);
    }
    assert_eq!(e.draft, before, "a miss must leave the entire desk alone");
    let names = label(&shown, tr("Device names"));
    let all = shown
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t)
                if t.galley.text() == tr("All devices")
                    && (t.visual_bounding_rect().center().y - names.y).abs() < 6. =>
            {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("all-device drop area next to Device names");
    for (to, target, kind) in [(card, Some(keys), Kind::Wave), (all, None, Kind::Fire)] {
        // The first layer covers every device, so all of them are shown.
        let count = e.draft.layers.len();
        e.selected = count - 1;
        frame(&mut e, vec![]);
        let from = label(&frame(&mut e, vec![]), tr(kind.label()));
        for event in crate::ui::test_input::drag(from, to, PointerButton::Primary) {
            frame(&mut e, vec![event]);
        }
        assert_eq!(e.draft.layers.len(), count + 1);
        assert_eq!(e.draft.layers[0].kind, kind);
        assert_eq!(e.draft.layers[0].target, target);
    }
}
#[test]
fn a_whole_keyboard_keeps_its_single_lights_for_moving_effects() {
    let ctx = Context::default();
    let plain = Modifiers::NONE;
    let all = layout::find(619, 1).unwrap().all();
    for kind in [Kind::Wave, Kind::Wheel] {
        let mut e = keyboard();
        e.draft.layers[0].change(kind);
        let ready = |e: &mut Editor| {
            let frame = run(&ctx, e, vec![], plain);
            let found = |name| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == name))
            };
            let cells = e.draft.layers[e.selected].pixels.as_ref().map(|p| &p.cells);
            assert_eq!(cells, Some(&all), "{kind:?}");
            assert_eq!(found("Set center"), kind.has_center());
            assert_eq!(found("Canvas center"), kind.has_center());
        };
        run(&ctx, &mut e, vec![], plain);
        press(&ctx, &mut e, "All");
        press(&ctx, &mut e, "Only here");
        ready(&mut e);
        // A part of it, and back to everything in two ways.
        for name in ["Everything", "Add here"] {
            let w = label(&run(&ctx, &mut e, vec![], plain), "W");
            click(&ctx, &mut e, w, plain);
            press(&ctx, &mut e, "Only here");
            assert_eq!(selected(&e), [26]);
            press(&ctx, &mut e, "All");
            press(&ctx, &mut e, name);
            ready(&mut e);
        }
        // A new effect on the same selection.
        press(&ctx, &mut e, "Fire");
        let cells = e.draft.layers[e.selected].pixels.as_ref().map(|p| &p.cells);
        assert_eq!(cells, Some(&all));
        // The native reactive preset covers the whole keyboard by itself.
        press(&ctx, &mut e, "Reactive");
        let layer = &e.draft.layers[e.selected];
        assert_eq!(layer.target, Some(Output::Product(619)));
        assert!(layer.pixels.is_none() && !layer.selection_cleared());
        e.draft.validate().unwrap();
    }
}
#[test]
fn a_keyboard_with_an_unknown_layout_plays_as_a_whole() {
    let ctx = Context::default();
    let target = Output::Product(619);
    let zones = Zones::from([(target, vec![(5, "Backlight")])]);
    let mut maps = Maps::new();
    let map = StudioMap {
        id: None,
        frames: Err(FrameIssue::UnknownLayout),
        ports: None,
    };
    maps.insert(target, map);
    let mut e = keyboard();
    let frame = |e: &mut Editor, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 1200.))),
            events,
            ..Default::default()
        };
        crate::ui::offscreen_frame(&ctx, input, |ui| e.draw(ui, &zones, &maps, None))
    };
    let press = |e: &mut Editor, name: &str| {
        let at = label(&frame(e, vec![]), name);
        for down in [true, false] {
            let event = pointer(at, down, Modifiers::NONE);
            frame(e, vec![Event::PointerMoved(at), event]);
        }
    };
    frame(&mut e, vec![]);
    for name in ["Only here", "Fire"] {
        press(&mut e, "All");
        press(&mut e, name);
        let layer = &e.draft.layers[e.selected];
        assert_eq!(layer.target, Some(target), "{name}");
        assert!(layer.pixels.is_none() && layer.mask.is_empty(), "{name}");
        assert!(!layer.selection_cleared(), "{name}");
        assert_eq!(e.draft.matrix_layout(), None);
    }
}
#[test]
fn an_effect_dropped_on_a_keyboard_with_an_unknown_layout_covers_it_whole() {
    let ctx = Context::default();
    let (keys, mat) = (Output::Product(619), Output::Product(0x0c00));
    let zones = Zones::from([
        (keys, vec![(5, "Backlight")]),
        (mat, vec![(0, "All zones")]),
    ]);
    let mut maps = Maps::new();
    let map = StudioMap {
        id: None,
        frames: Err(FrameIssue::UnknownLayout),
        ports: None,
    };
    maps.insert(keys, map);
    // On its card among all devices, and on the open device.
    for target in [None, Some(keys)] {
        let mut e = Editor::default();
        e.draft.layers[0].target = target;
        let frame = |e: &mut Editor, events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1000.))),
                events,
                ..Default::default()
            };
            crate::ui::offscreen_frame(&ctx, input, |ui| e.draw(ui, &zones, &maps, None))
        };
        frame(&mut e, vec![]);
        let shown = frame(&mut e, vec![]);
        let to = match target {
            None => label(&shown, output_name(keys)),
            Some(_) => label(&shown, "W"),
        };
        let from = label(&shown, "Wave");
        for event in crate::ui::test_input::drag(from, to, PointerButton::Primary) {
            frame(&mut e, vec![event]);
        }
        let layer = &e.draft.layers[0];
        assert_eq!((layer.kind, layer.target), (Kind::Wave, Some(keys)));
        assert!(layer.pixels.is_none() && layer.mask.is_empty());
        assert!(!layer.selection_cleared());
        assert_eq!(e.draft.matrix_layout(), None);
    }
}
#[test]
fn delete_means_the_selection_only_while_selector_shows_it() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    e.draft.layers.push(Layer::new(Kind::Static, 4000));
    run(&ctx, &mut e, vec![], plain);
    let w = label(&run(&ctx, &mut e, vec![], plain), "W");
    click(&ctx, &mut e, w, plain);
    run(&ctx, &mut e, vec![key(Key::Delete, plain)], plain);
    assert_eq!(e.draft.layers.len(), 2);
    assert!(!e.draft.layers[0].pixels.as_ref().unwrap().cells.is_empty());
    // The pen shows what the effect covers, so Delete is for the layer.
    run(&ctx, &mut e, vec![key(Key::P, plain)], plain);
    run(&ctx, &mut e, vec![key(Key::Escape, plain)], plain);
    assert!(e.canvas.picks.is_some());
    run(&ctx, &mut e, vec![key(Key::Delete, plain)], plain);
    assert_eq!(e.draft.layers.len(), 1);
}
#[test]
fn another_layout_or_device_on_the_canvas_drops_the_selection() {
    let ctx = Context::default();
    let target = Output::Product(0x226);
    let mut e = Editor::default();
    e.draft.layers[0].target = Some(target);
    let draw = |e: &mut Editor, events, id| {
        let map = StudioMap {
            id: Some(id),
            frames: Ok(()),
            ports: None,
        };
        let zones = [(target, vec![(5, "Backlight")])].into();
        let maps = [(target, map)].into();
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 1200.))),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui, &zones, &maps, None),
        )
    };
    let select = |e: &mut Editor| {
        draw(e, vec![], 1);
        let at = label(&draw(e, vec![], 1), "All");
        for pressed in [true, false] {
            let press = pointer(at, pressed, Modifiers::NONE);
            draw(e, vec![Event::PointerMoved(at), press], 1);
        }
        assert!(e.canvas.picks.is_some());
    };
    select(&mut e);
    draw(&mut e, vec![], 3);
    assert!(e.canvas.picks.is_none());
    select(&mut e);
    // "Show on canvas" goes through this.
    e.canvas.focus_target(Output::Product(619));
    assert!(e.canvas.picks.is_none());
}
#[test]
fn all_devices_show_and_select_lights_without_changing_an_old_timeline() {
    let ctx = Context::default();
    let (keys, other) = (Output::Product(619), Output::Product(0x226));
    let zones = Zones::from([
        (keys, vec![(5, "Backlight")]),
        (other, vec![(5, "Backlight")]),
    ]);
    let map = || StudioMap {
        id: Some(1),
        frames: Ok(()),
        ports: None,
    };
    let maps = Maps::from([(keys, map()), (other, map())]);
    let mut e = Editor::default();
    // An arrangement from before, with an Ambient area and a turned device.
    e.draft.layers[0].change(Kind::Wave);
    e.draft.positions = [(keys, [-420, 130]), (other, [510, -240])].into();
    e.draft.extents.insert(keys, [300, 140]);
    e.draft.rotate(other, crate::studio::Orientation::Right);
    let before = e.draft.clone();
    let frame = |e: &mut Editor, events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 1000.))),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui, &zones, &maps, None),
        )
    };
    let press = |e: &mut Editor, name: &str| {
        frame(e, vec![]);
        let at = label(&frame(e, vec![]), name);
        for event in crate::ui::test_input::drag(at, at, PointerButton::Primary) {
            frame(e, vec![event]);
        }
    };
    let chosen = |e: &Editor| {
        let picks = e.canvas.picks.as_ref().expect("selected lights");
        (picks.target, picks.cells.clone())
    };
    let all = |target| layout::find(model(target), 1).unwrap().all();
    for target in [keys, other] {
        press(&mut e, output_name(target));
        assert_eq!(chosen(&e), (target, all(target)));
    }
    press(&mut e, output_name(other));
    assert!(e.canvas.single_preview, "a double click opens the device");
    e.canvas.show_all();
    // A box over everything stays on one device.
    let canvas = frame(&mut e, vec![])
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == Color32::from_gray(11) && r.rect.width() > 300. => {
                Some(r.rect.shrink(3.))
            }
            _ => None,
        })
        .expect("The canvas");
    for event in crate::ui::test_input::drag(canvas.min, canvas.max, PointerButton::Primary) {
        frame(&mut e, vec![event]);
    }
    let (target, cells) = chosen(&e);
    assert_eq!(cells, all(target));
    press(&mut e, "+");
    assert!(e.canvas.zoom > 0. && e.canvas.picks.is_some());
    press(&mut e, "Fit all");
    let key = |key| Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(&mut e, vec![key(Key::Delete)]);
    assert_eq!(e.draft, before, "only buttons change the timeline");
    press(&mut e, output_name(keys));
    press(&mut e, "Only here");
    let layer = &e.draft.layers[0];
    assert_eq!(layer.target, Some(keys));
    assert_eq!(layer.pixels.as_ref().unwrap().cells, all(keys));
    assert_eq!(e.draft.positions, before.positions);
    assert_eq!(e.draft.extents, before.extents);
    assert_eq!(e.draft.orientations, before.orientations);
}
#[test]
fn several_offline_devices_share_the_desk_of_a_layer_for_all_devices() {
    let mut e = Editor::default();
    let (keys, mouse) = (Output::Product(0x226), Output::Product(0xaa));
    disconnected_frame(&mut e);
    for target in [keys, mouse] {
        let mut l = Layer::new(Kind::Static, 4000);
        l.target = Some(target);
        e.draft.layers.push(l);
    }
    let before = e.draft.clone();
    disconnected_frame(&mut e);
    let frame = disconnected_frame(&mut e);
    for target in [keys, mouse] {
        label(&frame, output_name(target));
    }
    assert_eq!(e.draft, before);
}
#[test]
fn a_selection_keeps_its_drawing_and_follows_layers_of_that_drawing_only() {
    use crate::studio::Instance;
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    let second = Instance {
        number: 2,
        ..Default::default()
    };
    e.draft.layers[0].target = Some(Output::Product(619));
    let mut other = e.draft.layers[0].clone();
    other.instance = Some(second);
    e.draft.layers.extend([other.clone(), other]);
    e.selected = 1;
    run(&ctx, &mut e, vec![], plain);
    let f = run(&ctx, &mut e, vec![], plain);
    click(&ctx, &mut e, label(&f, "W"), plain);
    press(&ctx, &mut e, "Only here");
    assert_eq!(selected(&e), [26]);
    assert_eq!(e.draft.layers[1].instance, Some(second));
    // The next layer on the same drawing can use the same selection.
    e.selected = 2;
    run(&ctx, &mut e, vec![], plain);
    assert_eq!(picked(&e), [26]);
    // The first drawing is another place on the desk.
    e.selected = 0;
    run(&ctx, &mut e, vec![], plain);
    assert!(e.canvas.picks.is_none());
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
    press(&ctx, &mut e, "Only here");
    assert_eq!(selected(&e), [26]);
    let frame = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&frame, "Fast"), m);
    assert_eq!(e.draft.layers[e.selected].motion.period, Some(500));
    let frame = run(&ctx, &mut e, vec![], m);
    click(&ctx, &mut e, label(&frame, "Everything"), m);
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
fn ambient_palette_entry_requests_the_live_editor_without_adding_a_capture_instruction() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let frame = run(&ctx, &mut e, vec![], plain);
    let before = e.draft.clone();
    assert!(!e.rack.open_ambient);
    click(&ctx, &mut e, label(&frame, tr("Ambient Awareness")), plain);
    assert!(e.rack.open_ambient);
    assert_eq!(e.draft, before);
}

#[test]
fn room_overview_shows_zone_swatches_without_guessing_a_keyboard_layout() {
    let ctx = Context::default();
    let target = Output::Product(0x226);
    let zones = Zones::from([(target, vec![(5, "Backlight")])]);
    let maps = Maps::from([(
        target,
        StudioMap {
            id: None,
            frames: Ok(()),
            ports: None,
        },
    )]);
    let mut canvas = Canvas::default();
    let t = Timeline::default();
    assert!(canvas.overview_map(target, &maps, &t).is_none());
    let selected = t.selected(target);
    let rgb = selected.sample(0, 5, 0, None, 0.).unwrap();
    let expected = swatch(rgb).gamma_multiply(selected.level as f32 / 100.);
    let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
        ui.set_width(450.);
        canvas.desk(ui, &t, &zones, &maps, (0, None));
    });
    assert!(
        frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Rect(r)
        if r.fill==expected && r.rect.width()>6. && s.clip_rect.contains_rect(r.rect)))
    );
    assert_eq!(t, Timeline::default());
}

#[test]
fn quick_selections_follow_the_single_device_visible_on_the_canvas() {
    let mut editor = keyboard();
    let zones = Zones::from([(Output::Product(619), vec![]), (Output::Mouse, vec![])]);
    let maps = Maps::new();
    assert!(editor.quick_board(&zones, &maps).is_some());
    editor.canvas.tool = Tool::Move;
    assert!(editor.quick_board(&zones, &maps).is_none());
    editor.canvas.tool = Tool::Select;
    editor.draft.layers[0].target = None;
    assert!(editor.quick_board(&zones, &maps).is_none());
}

#[test]
fn canvas_tools_use_synapse_labels_and_clear_selection_removes_lights() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let frame = run(&ctx, &mut e, vec![], plain);
    for name in [
        "Selector",
        "Pen",
        "Paint Bucket",
        "Move",
        "Clear Selection",
        "Fit all",
    ] {
        let _ = label(&frame, name);
    }
    let w = label(&frame, "W");
    click(&ctx, &mut e, w, plain);
    press(&ctx, &mut e, "Only here");
    assert_eq!(selected(&e), [26]);
    run(&ctx, &mut e, vec![key(Key::C, plain)], plain);
    assert_eq!(e.canvas.tool, Tool::Clear);
    let frame = run(&ctx, &mut e, vec![], plain);
    let w = label(&frame, "W");
    click(&ctx, &mut e, w, plain);
    let layer = &e.draft.layers[e.selected];
    assert!(layer.pixels.is_none());
    assert!(layer.selection_cleared());
    assert!(!layer.contains(0));
    assert!(!layer.contains(5));
    assert_eq!(
        e.draft.validate().unwrap_err().to_string(),
        "Select one or more lights on the device map."
    );
    // The existing Selector shortcut still works.
    run(&ctx, &mut e, vec![key(Key::S, plain)], plain);
    assert_eq!(e.canvas.tool, Tool::Select);
}

#[test]
fn canvas_shortcuts_icon_shows_shortcuts_on_hover() {
    let ctx = Context::default();
    ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let frame = run(&ctx, &mut e, vec![], plain);
    let icon = label(&frame, "?");
    run(&ctx, &mut e, vec![Event::PointerMoved(icon)], plain);
    let frame = run(&ctx, &mut e, vec![], plain);
    let _ = label(&frame, "Canvas shortcuts");
    for row in SHORTCUTS {
        let _ = label(&frame, &shortcut_label(row));
    }
}

#[test]
fn right_click_canvas_opens_synapse_menu_and_move_mode_exits_on_escape() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    let frame = run(&ctx, &mut e, vec![], plain);
    let w = label(&frame, "W");
    right_click(&ctx, &mut e, w);
    let frame = run(&ctx, &mut e, vec![], plain);
    for name in [
        "Copy Selected Effect",
        "Paste",
        "Move",
        "Reset to Default",
        "Clear Selection",
        "Refresh",
    ] {
        let _ = label(&frame, name);
    }
    let item = label_last(&frame, "Move");
    click(&ctx, &mut e, item, plain);
    assert_eq!(e.canvas.tool, Tool::Move);
    run(&ctx, &mut e, vec![key(Key::Escape, plain)], plain);
    assert_eq!(e.canvas.tool, Tool::Select);
}

#[test]
fn context_menu_actions_copy_paste_reset_clear_and_refresh() {
    let ctx = Context::default();
    let mut e = keyboard();

    e.draft.layers[0].kind = Kind::Wave;
    menu_action(&ctx, &mut e, "Copy Selected Effect");
    assert_eq!(e.canvas.clipboard.len(), 1);
    assert_eq!(e.canvas.clipboard[0].kind, Kind::Wave);
    assert_eq!(e.canvas.notice, "Copied effect");

    e.draft.layers[0].kind = Kind::Static;
    menu_action(&ctx, &mut e, "Paste");
    assert_eq!(e.draft.layers[0].kind, Kind::Wave);
    assert_eq!(e.draft.layers[0].target, Some(Output::Product(619)));
    assert_eq!(e.canvas.notice, "Pasted onto selection");

    e.draft.layers[0].opacity = 40;
    e.draft.layers[0].angle = 30;
    e.draft.layers[0].motion.period = Some(500);
    menu_action(&ctx, &mut e, "Reset to Default");
    assert_eq!(e.draft.layers[0].opacity, 100);
    assert_eq!(e.draft.layers[0].angle, 0);
    assert_eq!(e.draft.layers[0].motion.period, None);
    assert_eq!(e.canvas.notice, "Reset effect");

    menu_action(&ctx, &mut e, "Clear Selection");
    let layer = &e.draft.layers[e.selected];
    assert!(layer.pixels.is_none());
    assert!(layer.selection_cleared());
    assert!(!layer.contains(0));
    menu_action(&ctx, &mut e, "Paste");
    assert!(e.draft.layers[e.selected].selection_cleared());
    e.draft.layers[e.selected].select_all();
    e.draft.validate().unwrap();

    menu_action(&ctx, &mut e, "Refresh");
    assert_eq!(e.canvas.retry_lighting, Some(619));
}

#[test]
fn interrupted_paint_strokes_do_not_continue_after_focus_returns() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let frame = run(&ctx, &mut e, vec![key(Key::P, plain)], plain);
    let (w, a, d) = (label(&frame, "W"), label(&frame, "A"), label(&frame, "D"));
    run(
        &ctx,
        &mut e,
        vec![Event::PointerMoved(w), pointer(w, true, plain)],
        plain,
    );
    run(&ctx, &mut e, vec![Event::PointerMoved(a)], plain);
    let painted = e.draft.clone();
    assert!(selected(&e).contains(&26));
    assert!(!selected(&e).contains(&7));
    run(
        &ctx,
        &mut e,
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        plain,
    );
    run(&ctx, &mut e, vec![Event::PointerMoved(d)], plain);
    run(&ctx, &mut e, vec![pointer(d, false, plain)], plain);
    assert_eq!(e.draft, painted);
}

#[test]
fn right_click_menu_does_not_swallow_drag_select_or_paint_strokes() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    run(&ctx, &mut e, vec![], plain);
    let frame = run(&ctx, &mut e, vec![], plain);
    let (w, a, d) = (label(&frame, "W"), label(&frame, "A"), label(&frame, "D"));
    let before = e.draft.clone();
    right_click(&ctx, &mut e, w);
    assert_eq!(e.draft, before);
    run(&ctx, &mut e, vec![key(Key::Escape, plain)], plain);
    run(&ctx, &mut e, vec![], plain);
    // Drag-select from W to A still works after the menu closes.
    run(&ctx, &mut e, vec![Event::PointerMoved(w)], plain);
    run(&ctx, &mut e, vec![pointer(w, true, plain)], plain);
    run(&ctx, &mut e, vec![Event::PointerMoved(a)], plain);
    run(&ctx, &mut e, vec![pointer(a, false, plain)], plain);
    assert!(picked(&e).contains(&26));
    assert_eq!(e.draft, before);
    press(&ctx, &mut e, "Only here");
    // A paint stroke from A to D still adds lights.
    run(&ctx, &mut e, vec![key(Key::P, plain)], plain);
    run(&ctx, &mut e, vec![Event::PointerMoved(a)], plain);
    run(&ctx, &mut e, vec![pointer(a, true, plain)], plain);
    run(&ctx, &mut e, vec![Event::PointerMoved(d)], plain);
    run(&ctx, &mut e, vec![pointer(d, false, plain)], plain);
    assert!(selected(&e).contains(&7));
}

#[test]
fn shade_slider_changes_the_active_color_live() {
    let ctx = Context::default();
    let mut e = keyboard();
    let plain = Modifiers::NONE;
    e.draft.layers[0].kind = Kind::Static;
    let base = e.draft.layers[0].gradient(0);
    run(&ctx, &mut e, vec![], plain);
    let frame = run(&ctx, &mut e, vec![], plain);
    let shade = label(&frame, "Shade");
    let pos = pos2(shade.x + 70., shade.y);
    run(
        &ctx,
        &mut e,
        vec![Event::PointerMoved(pos), pointer(pos, true, plain)],
        plain,
    );
    run(&ctx, &mut e, vec![pointer(pos, false, plain)], plain);
    let shaded_color = e.draft.layers[e.selected].gradient(0);
    assert_ne!(shaded_color, base);
    let frame = run(&ctx, &mut e, vec![], plain);
    let shade = label(&frame, "Shade");
    let left = frame
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == "Shade" => Some(t.visual_bounding_rect().right()),
            _ => None,
        })
        .unwrap();
    let far_left = pos2(left + 10., shade.y);
    run(
        &ctx,
        &mut e,
        vec![
            Event::PointerMoved(far_left),
            pointer(far_left, true, plain),
        ],
        plain,
    );
    run(&ctx, &mut e, vec![pointer(far_left, false, plain)], plain);
    let darker = e.draft.layers[e.selected].gradient(0);
    assert!(
        darker.iter().zip(shaded_color).all(|(&d, l)| d < l),
        "{darker:?} {shaded_color:?}"
    );
    e.draft.validate().unwrap();
}

#[test]
fn clear_is_distinct_from_a_real_zone_zero_in_the_editor_and_saved_scenes() {
    let target = Output::Product(0x007e);
    let zones = offline_zones(target).unwrap();
    assert_eq!(zones, [(0, "All zones")]);
    let board = Board {
        target,
        id: 0,
        layout: layout::find(0x007e, 0).unwrap(),
        pixels: false,
        guessed: false,
        zones: zones.clone(),
    };
    let mut t = Editor::default().draft;
    let l = &mut t.layers[0];
    board.set(l, board.layout.all());
    assert_eq!(l.mask, [0].into());
    assert!(l.contains(0));
    assert_eq!(board.selection(l), board.layout.all());
    let live = l.clone();
    board.set(l, Set::new());
    assert!(board.selection(l).is_empty());
    assert!(!l.contains(0));
    assert!(l.editor_visible());
    // A second, active layer still lets the user play and save this scene.
    t.layers.push(live.clone());
    t.validate().unwrap();
    let mut saved = serde_json::to_value(&t).unwrap();
    assert_eq!(saved["layers"][0]["visible"], false);
    assert!(saved["layers"][1].get("cleared_visibility").is_none());
    let mut loaded: Timeline = serde_json::from_value(saved.clone()).unwrap();
    loaded.validate().unwrap();
    assert_eq!(loaded.layers[1], live);
    let l = &mut loaded.layers[0];
    assert!(board.selection(l).is_empty());
    assert!(!l.enabled());
    board.set(l, board.layout.all());
    assert_eq!(*l, live);
    *l.editor_visible_mut() = false;
    l.clear_selection();
    l.clear_selection();
    l.select_all();
    assert!(!l.enabled());
    // Older readers ignore the new field. They must never illuminate all zones.
    saved["layers"][0]
        .as_object_mut()
        .unwrap()
        .remove("cleared_visibility");
    let old: Timeline = serde_json::from_value(saved).unwrap();
    assert!(!old.layers[0].contains(0));
    assert!(!old.layers[0].contains(5));
    assert!(old.layers[1].contains(0));
}
