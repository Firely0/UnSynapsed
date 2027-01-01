use super::*;
use crate::catalog::Value;

#[test]
fn only_primary_pointer_input_edits_the_dpi_axis() {
    let ruler = Ruler::for_route(route(WIRED));
    let track = rect(Pos2::ZERO, 120., 40., 300., 20.);
    let options = AxisOptions::normal(false, false);
    let draw = |ui: &mut Ui, dpi: &mut u16| {
        axis(ui, track, (0, 0), dpi, ruler, options);
    };
    crate::ui::test_input::assert_primary_drag(800, 6., vec2(50., 0.), draw);
    crate::ui::test_input::assert_disabled_drag_expires(800, 6., vec2(50., 0.), draw);
}

#[test]
fn localized_stage_actions_stay_inside_their_button_and_clear_of_the_counter() {
    let old = Language::current();
    let ctx = Context::default();
    crate::ui::configure_fonts(&ctx);
    for scale in [1., 1.5] {
        ctx.set_pixels_per_point(scale);
        for &language in Language::ALL {
            language.activate();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                for width in [330., 472., 560.] {
                    let area = rect(Pos2::ZERO, 0., 0., width, 60.);
                    for inline in [false, true] {
                        let left = if inline {
                            let inset = if width < 540. { 0. } else { 20. };
                            inset
                                + 32.
                                + HEADER_SWITCH_GAP
                                + text_width(ui, tr("Sensitivity Stages"), 14.)
                                + 8.
                        } else {
                            0.
                        };
                        let (button, end, label) = stage_button(ui, area, left);
                        assert!(left <= end, "{language:?} {width} {left} > {end}");
                        assert!(area.contains_rect(button));
                        assert!(button.width() >= text_width(ui, label, 13.) + 16.);
                        if !inline || width >= 472. {
                            assert_eq!(label, tr("+ Add stage"), "{language:?} {width}");
                        }
                    }
                }
            });
        }
    }
    old.activate();
}

#[test]
fn captured_models_keep_their_grid_and_axis_capabilities_across_transports() {
    use std::collections::BTreeSet;
    let mut models = BTreeSet::new();
    let (mut grids, mut split) = (0, 0);
    for (&pid, product) in crate::catalog::PRODUCTS.iter() {
        let Some(field) = dpi_specs::field(pid) else {
            continue;
        };
        let r = Ruler::new(pid, u16::MAX);
        let primary = Ruler::new(product.model, u16::MAX);
        assert_eq!((r.grid, r.xy), (primary.grid, primary.xy));
        // The dock delegates to the paired V3 and has no sensor of its own.
        if pid == DOCK || field.xy.is_none() || !models.insert(product.model) {
            continue;
        }
        grids += usize::from(r.grid.is_some());
        split += usize::from(r.xy);
        for (n, f) in r.ticks() {
            assert_eq!(r.dpi_at(f), n as u16);
            assert!((r.position(n as u16) - f).abs() < 0.00001);
        }
    }
    assert_eq!((models.len(), grids, split), (76, 18, 53));
    assert_eq!(Ruler::new(0xc4, 26000).dpi_at(0.5), 1600);
    assert_eq!(Ruler::new(0xc7, 30000).dpi_at(0.3), 1000);
    let r = Ruler::new(0x59, 16000);
    assert_eq!((r.step, r.input_step), (100, 1));
}

#[test]
fn both_naga_scales_roundtrip_and_place_2600_correctly() {
    for pid in [WIRED, DONGLE, DOCK, 0xa7, 0xa8] {
        let r = Ruler::new(pid, u16::MAX);
        for v in (r.min..=r.max).step_by(r.step as usize) {
            assert_eq!(r.dpi_at(r.position(v)), v);
        }
        assert_eq!(r.dpi_at(-1.), 100);
        assert_eq!(r.dpi_at(1.1), r.max);
        if pid == 0xa7 || pid == 0xa8 {
            assert!((r.position(2600) - 2500. / 29900.).abs() < 0.00001);
            assert_eq!(r.dpi_at(0.5), 15050);
            assert_eq!(r.snap(2624.), 2600);
            assert_eq!(r.snap(2625.), 2650);
        } else {
            assert!((r.position(2600) - 0.31941176).abs() < 0.00001);
            for (v, f) in r.ticks() {
                assert_eq!(r.dpi_at(f), v as u16);
            }
        }
    }
    assert_eq!(Ruler::new(NAGA_V2, u16::MAX).max, 30000);
    assert_eq!(Ruler::for_route(route(DOCK)).max, 50000);
}

#[test]
fn disabled_stages_remember_the_active_slot_and_equal_split_axes() {
    let mut p = Profile::default();
    set_split(&mut p, 2, true);
    toggle_stages(&mut p);
    assert_eq!(p.stages.len(), 1);
    assert!(split(&p, 0));
    p.stages[0] = [2600, 2500];
    let mut p: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    toggle_stages(&mut p);
    assert_eq!(p.active, 2);
    assert_eq!(p.stages[2], [2600, 2500]);
    remove_stage(&mut p, 0);
    assert_eq!(p.active, 1);
    assert!(split(&p, 1));
    set_split(&mut p, 1, false);
    assert_eq!(p.stages[1], [2600; 2]);
    for _ in 0..6 {
        add_stage(&mut p);
    }
    assert_eq!(p.stages.len(), 5);
    assert_eq!(p.stages[4], [2600; 2]);
}

fn click(ctx: &Context, x: f32, y: f32, mut paint: impl FnMut(&mut Ui)) {
    let pos = pos2(x, y);
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(pos), button(true), button(false)] {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                events: vec![event],
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 680., 850.)),
                ..Default::default()
            },
            |ui| paint(ui),
        );
    }
}

#[test]
fn modern_profile_stage_header_keeps_the_same_dpi_on_toggle() {
    let mut p = Profile {
        active: 1,
        stages: vec![[800; 2], [2600; 2]],
        ..Default::default()
    };
    let ctx = Context::default();
    let at = std::cell::Cell::new(Pos2::ZERO);
    {
        let mut draw = |ui: &mut Ui| {
            let mut card = child(ui, rect(Pos2::ZERO, 0., 0., 520., 650.), "profile-stage");
            let header = CardHeaderSwitch::reserve(
                &mut card,
                tr("Sensitivity"),
                Some(tr("Sensitivity Stages")),
            );
            at.set(header.switch_center());
            stages_header(&mut card, &mut p, header);
            stage_table(
                &mut card,
                &mut p,
                Ruler::new(WIRED, 50000),
                (true, true, false, true),
                false,
                WIRED,
            );
        };
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 680., 850.)),
                ..Default::default()
            },
            &mut draw,
        );
        let pos = at.get();
        click(&ctx, pos.x, pos.y, &mut draw);
    }
    assert_eq!(p.stages, [[2600; 2]]);
    assert_eq!(p.disabled_stages, [[800; 2], [2600; 2]]);
}

#[test]
fn v3_stage_buttons_and_sliders_work_by_pointer() {
    let ctx = Context::default();
    let ruler = Ruler::new(WIRED, 50000);
    let mut p = Profile {
        active: 0,
        stages: vec![[2600; 2]],
        ..Default::default()
    };
    let area = rect(Pos2::ZERO, 20., 106., 560., 600.);
    let (left, right) = catalog_track(area.width(), ruler, true);
    let center = |row: f32, separate| {
        area.min
            + vec2(
                left - 97.,
                row + axis_top_offset(ruler, separate) + 10. + if separate { 18.5 } else { 0. },
            )
    };
    let mut tap = |at: Pos2| {
        click(&ctx, at.x, at.y, |ui| {
            rows(
                &mut child(ui, area, "shared-v3-stages"),
                area,
                &mut p,
                ruler,
                (true, true, false, true),
                false,
                Some(WIRED),
            );
        });
        p.clone()
    };
    assert_eq!(
        tap(area.min + vec2(area.width() - 73., 16.)).stages.len(),
        2
    );
    assert_eq!(tap(center(55. + DPI_ROW_HEIGHT, false)).active, 1);
    let xy = |separate| pos2(area.left() + right + 26., center(55., separate).y);
    assert!(split(&tap(xy(false)), 0));
    let y = area.top() + 55. + axis_top_offset(ruler, true) + 37. + 10.;
    assert_eq!(
        tap(pos2(area.left() + right - 6., y)).stages[0][1],
        ruler.max
    );
    assert_eq!(tap(xy(true)).stages[0], [2600; 2]);
    assert_eq!(tap(xy(false) + vec2(40., 0.)).stages, [[2600; 2]]);
}

#[test]
fn common_linear_ruler_preserves_legacy_limits_and_step_mapping() {
    let r = Ruler::new(0x62, 7200);
    assert_eq!((r.min, r.max, r.step, r.xy), (200, 7200, 100, false));
    assert!(r.grid.is_none());
    let ticks = r.display_ticks();
    assert_eq!(ticks.first(), Some(&(200, 0.)));
    assert_eq!(ticks.last(), Some(&(7200, 1.)));
    for (n, f) in ticks {
        assert_eq!(r.dpi_at(f), n);
    }
    for n in (200..=7200).step_by(100) {
        assert_eq!(r.dpi_at(r.position(n)), n);
    }
}

#[test]
fn modern_reference_marks_use_real_dpi_on_each_sensor() {
    let reference = Ruler::new(0xcc, 35000);
    assert_eq!(
        reference.display_ticks(),
        vec![
            (100, 0.),
            (500, 0.15),
            (1500, 0.30),
            (10000, 0.45),
            (15000, 0.70),
            (35000, 1.),
        ]
    );
    let marks: Vec<_> = Ruler::minor_ticks().collect();
    assert_eq!(marks, (23..40).map(|n| n as f32 / 40.).collect::<Vec<_>>());
    for pid in [
        0xcc, 0xcd, 0xa7, 0xa8, 0x62, 0x46, 0xc7, WIRED, DONGLE, DOCK,
    ] {
        let ruler = Ruler::new(pid, u16::MAX);
        for (dpi, fraction) in ruler.display_ticks() {
            assert_eq!(ruler.dpi_at(fraction), dpi);
        }
    }
}

#[test]
fn live_stage_uses_reference_rail_and_keeps_dpi_without_input() {
    fn ticks(output: &eframe::egui::FullOutput) -> Vec<f32> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::LineSegment { points, stroke }
                    if stroke.color == SELECTED
                        && (points[0].x - points[1].x).abs() < 0.01
                        && ((points[0].y - points[1].y).abs() - 16.).abs() < 0.01 =>
                {
                    Some(points[0].x)
                }
                _ => None,
            })
            .collect()
    }

    fn thumb(output: &eframe::egui::FullOutput) -> Option<(Pos2, Color32)> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Circle(c) if c.radius == 6. => Some((c.center, c.fill)),
            _ => None,
        })
    }

    fn labels(output: &eframe::egui::FullOutput) -> Vec<(String, f32)> {
        // Compare label positions relative to each row's ticks, even when
        // no live reading is available and therefore no thumb is painted.
        let baseline = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::LineSegment { points, stroke }
                    if stroke.color == SELECTED
                        && (points[0].x - points[1].x).abs() < 0.01
                        && ((points[0].y - points[1].y).abs() - 16.).abs() < 0.01 =>
                {
                    Some((points[0].y + points[1].y) * 0.5 + 22.)
                }
                _ => None,
            })
            .expect("DPI tick");
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) if (t.pos.y + t.galley.size().y * 0.5 - baseline).abs() < 1. => {
                    Some((t.galley.text().to_owned(), t.pos.x))
                }
                _ => None,
            })
            .collect()
    }

    for pid in [0xcc, 0xa7, 0x62] {
        let field = dpi_specs::field(pid).unwrap();
        let ruler = Ruler::from_field(field, field.max as u16);
        for width in [340., 520.] {
            let frame = || RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 240.)),
                ..Default::default()
            };
            let mut profile = Profile {
                active: 0,
                stages: vec![[2400; 2]],
                ..Default::default()
            };
            let main = crate::ui::offscreen_frame(&Context::default(), frame(), |ui| {
                stage_table(
                    ui,
                    &mut profile,
                    ruler,
                    (true, false, false, false),
                    false,
                    pid,
                );
            });
            let expected = ticks(&main);
            assert_eq!(
                expected.len(),
                ruler.display_ticks().len() + Ruler::minor_ticks().count()
            );
            let expected_thumb = thumb(&main).unwrap();
            assert_eq!(expected_thumb.1, GREEN);
            let expected_labels = labels(&main);
            assert!(expected_labels.len() >= 2);
            for (editable, known) in [(true, true), (false, true), (false, false)] {
                let mut dpi = 2400;
                let output = crate::ui::offscreen_frame(&Context::default(), frame(), |ui| {
                    live_stage(ui, field, &mut dpi, editable, known);
                });
                assert_eq!(dpi, 2400);
                assert_eq!(
                    ticks(&output),
                    expected,
                    "{pid:04X} {width} {editable} {known}"
                );
                if known {
                    let actual = thumb(&output).unwrap();
                    assert_eq!(actual.0.x, expected_thumb.0.x);
                    assert_eq!(actual.1, GREEN);
                } else {
                    assert!(thumb(&output).is_none());
                    assert!(
                        output
                            .shapes
                            .iter()
                            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "—"))
                    );
                    assert!(
                        !output.shapes.iter().any(
                            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "2400")
                        )
                    );
                }
                assert_eq!(labels(&output), expected_labels);
            }
        }
    }
}

#[test]
fn read_only_live_stage_cannot_change_dpi() {
    for pid in [0xcc, 0xa7, 0x62] {
        let field = dpi_specs::field(pid).unwrap();
        let ctx = Context::default();
        let mut dpi = 2400;
        for (editable, known) in [(false, true), (true, false)] {
            for (x, y) in [(200., 29.), (350., 34.), (65., 29.)] {
                click(&ctx, x, y, |ui| {
                    live_stage(ui, field, &mut dpi, editable, known);
                });
                assert_eq!(dpi, 2400);
            }
        }
    }
}

#[test]
fn v2_catalog_supports_stepping_splitting_and_adding() {
    let ctx = Context::default();
    let mut edit = Value::Stages {
        count: 1,
        active: 1,
        dpi: [[2600; 2], [0; 2], [0; 2], [0; 2], [0; 2]],
    };
    let mut tap = |x, y| {
        click(&ctx, x, y, |ui| {
            let mut c = child(ui, rect(Pos2::ZERO, 0., 0., 560., 600.), "test-v2");
            catalog(
                &mut c,
                0xa7,
                30000,
                &mut edit,
                &mut StageOptions::default(),
                None,
            );
        });
        let Value::Stages { count, dpi, .. } = edit else {
            panic!()
        };
        (count, dpi[0])
    };
    assert_eq!(tap(482., 16.), (2, [2600; 2]));
    assert_eq!(tap(136., 83.), (2, [2650; 2]));
    assert_eq!(tap(502., 89.), (2, [2650; 2]));
    assert_eq!(tap(314.5, 131.), (2, [2650, 15050]));
    assert_eq!(tap(502., 112.), (2, [2650; 2]));
    assert_eq!(tap(542., 89.), (1, [2600; 2]));
}

#[test]
fn v2_restores_hidden_stages_and_unlinked_equal_values_after_reopening() {
    let mut options = StageOptions::default();
    let mut edit = Value::Stages {
        active: 2,
        count: 2,
        dpi: [[800; 2], [2600; 2], [0; 2], [0; 2], [0; 2]],
    };
    let mut tap = |ctx: &Context, x, y| {
        click(ctx, x, y, |ui| {
            let mut c = child(ui, rect(Pos2::ZERO, 0., 0., 560., 600.), "v2");
            catalog(&mut c, 0xa7, 30000, &mut edit, &mut options, None);
        });
        (edit, options.clone())
    };
    let ctx = Context::default();
    let (_, opts) = tap(&ctx, 502., 157.);
    assert_eq!(opts.split, [false, true]);
    let (value, opts) = tap(&ctx, 36., 16.);
    assert!(matches!(
        value,
        Value::Stages {
            count: 1,
            active: 1,
            ..
        }
    ));
    assert_eq!(opts.disabled, [[800; 2], [2600; 2]]);
    let (value, opts) = tap(&Context::default(), 36., 16.);
    assert!(matches!(
        value,
        Value::Stages {
            count: 2,
            active: 2,
            ..
        }
    ));
    assert_eq!(opts.split, [false, true]);
    assert!(opts.disabled.is_empty());
}

#[test]
fn local_stage_edits_keep_inactive_rows_when_changing_pages() {
    let mut options = StageOptions::default();
    let mut edit = Value::Dpi(800, 800);
    let mut tap = |x, y| {
        click(&Context::default(), x, y, |ui| {
            let mut c = child(ui, rect(Pos2::ZERO, 0., 0., 560., 600.), "local");
            catalog(&mut c, 0x46, 16000, &mut edit, &mut options, None);
        });
        (edit, options.clone())
    };
    let (dpi, hints) = tap(482., 16.);
    assert_eq!(hints.local, [[800; 2]; 2]);
    assert_eq!(dpi, Value::Dpi(800, 800));
    let (dpi, hints) = tap(136., 151.);
    assert_ne!(hints.local[0], hints.local[1]);
    assert_eq!(dpi, Value::Dpi(800, 800));
    let [x, y] = hints.local[1];
    let (dpi, selected) = tap(54., 157.);
    assert_eq!(dpi, Value::Dpi(x, y));
    assert_eq!(selected.active, 1);
    let (dpi, hidden) = tap(36., 16.);
    assert_eq!(dpi, Value::Dpi(x, y));
    assert_eq!(hidden.disabled, hints.local);
    assert!(hidden.local.is_empty());
    assert_eq!(tap(36., 16.).1, selected);
}

#[test]
fn basic_mode_clamps_visible_dpi_only_on_explicit_entry() {
    for pid in [0xc7, 0xc8, 0xd0, 0xd1] {
        let limits = basic_field(pid).unwrap();
        assert_eq!((limits.min, limits.max), (400, 6400));
        let mut p = Profile {
            stages: vec![[100; 2], [400; 2], [2600; 2], [6400; 2], [30000; 2]],
            active: 2,
            ..Default::default()
        };
        assert!(!in_basic(&p, limits));
        assert_eq!(p.stages[4], [30000; 2]);
        select_basic(&mut p, limits);
        assert!(in_basic(&p, limits));
        assert_eq!(
            p.stages,
            [[400; 2], [400; 2], [2600; 2], [6400; 2], [6400; 2]]
        );
        assert_eq!(p.active, 2);
        assert_eq!(Ruler::new(pid, 30000).min, 100);
        assert!(Ruler::from_field(limits, 30000).grid.is_none());
    }
}

#[test]
fn compact_catalog_keeps_stage_switch_and_add_controls() {
    let ctx = Context::default();
    let mut options = StageOptions::default();
    let mut edit = Value::Stages {
        active: 1,
        count: 1,
        dpi: [[2600; 2], [0; 2], [0; 2], [0; 2], [0; 2]],
    };
    let mut tap = |x, y| {
        click(&ctx, x, y, |ui| {
            let mut c = child(ui, rect(Pos2::ZERO, 0., 0., 520., 600.), "compact");
            catalog(&mut c, 0xa7, 30000, &mut edit, &mut options, None);
        });
        (edit, options.clone())
    };
    assert!(matches!(tap(450., 16.).0, Value::Stages { count: 2, .. }));
    let (value, hidden) = tap(16., 16.);
    assert!(matches!(value, Value::Stages { count: 1, .. }));
    assert_eq!(hidden.disabled, [[2600; 2]; 2]);
    assert!(matches!(tap(16., 16.).0, Value::Stages { count: 2, .. }));
}

#[test]
fn common_stage_header_hover_and_click_preserve_the_stage_table() {
    let ctx = Context::default();
    let mut edit = Value::Stages {
        active: 1,
        count: 1,
        dpi: [[2600; 2], [0; 2], [0; 2], [0; 2], [0; 2]],
    };
    let mut options = StageOptions {
        disabled: vec![[800; 2], [2600; 2]],
        active: 1,
        ..Default::default()
    };
    let original = edit;
    let hidden = options.clone();
    let at = std::cell::Cell::new(Pos2::ZERO);
    let draw = |edit: &mut Value, options: &mut StageOptions, events: Vec<Event>| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 680., 850.)),
                ..Default::default()
            },
            |ui| {
                let mut card = child(ui, rect(Pos2::ZERO, 0., 0., 520., 650.), "stage-header");
                let header = CardHeaderSwitch::reserve(
                    &mut card,
                    tr("Sensitivity"),
                    Some(tr("Sensitivity Stages")),
                );
                at.set(header.switch_center());
                catalog(&mut card, 0xa7, 30000, edit, options, Some(header));
            },
        )
    };
    let title = |frame: &FullOutput, name: &str| {
        let name = crate::i18n::uppercase(tr(name));
        frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == name))
    };
    let title_x = |frame: &FullOutput, name: &str| {
        let name = crate::i18n::uppercase(tr(name));
        frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == name => Some(t.pos.x),
                _ => None,
            })
            .expect("header title")
    };
    let off = draw(&mut edit, &mut options, vec![]);
    assert!(title(&off, "Sensitivity"));
    assert!(!title(&off, "Sensitivity Stages"));

    let pos = at.get();
    let x = title_x(&off, "Sensitivity");
    assert!((x - pos.x - 16. - HEADER_SWITCH_GAP).abs() < 0.5);
    let hover = draw(&mut edit, &mut options, vec![Event::PointerMoved(pos)]);
    assert_eq!(at.get(), pos);
    assert_eq!(title_x(&hover, "Sensitivity Stages"), x);
    assert!(title(&hover, "Sensitivity Stages"));
    assert!(!title(&hover, "Sensitivity"));
    assert_eq!(edit, original);
    assert_eq!(options, hidden);
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    draw(&mut edit, &mut options, vec![button(true)]);
    draw(&mut edit, &mut options, vec![button(false)]);
    assert!(matches!(
        edit,
        Value::Stages {
            count: 2,
            active: 2,
            ..
        }
    ));
    assert!(options.disabled.is_empty());

    let away = draw(
        &mut edit,
        &mut options,
        vec![Event::PointerMoved(pos2(650., 700.))],
    );
    assert!(title(&away, "Sensitivity Stages"));
    assert_eq!(at.get(), pos);
    assert_eq!(title_x(&away, "Sensitivity Stages"), x);

    draw(&mut edit, &mut options, vec![Event::PointerMoved(pos)]);
    draw(&mut edit, &mut options, vec![button(true)]);
    draw(&mut edit, &mut options, vec![button(false)]);
    let off = draw(
        &mut edit,
        &mut options,
        vec![Event::PointerMoved(pos2(650., 700.))],
    );
    assert!(title(&off, "Sensitivity"));
    assert_eq!(edit, original);
    assert_eq!(options, hidden);
}
