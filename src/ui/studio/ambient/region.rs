//! Screen region controls shared by Studio and the device lighting page.
use super::*;

// Paint the monitor and its sampled area instead of relying on font glyphs.
fn screen_region_icon(
    ui: &mut Ui,
    width: f32,
    selected: bool,
    label: &str,
    region: [i32; 4],
) -> bool {
    let (bounds, response) = ui.allocate_exact_size(vec2(width, 34.), Sense::click());
    let label = tr(label);
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, label));
    let response = response.on_hover_text(label);
    let painter = ui.painter();
    let fg = if selected {
        GREEN
    } else {
        ui.visuals().text_color()
    };
    if selected || response.hovered() || response.has_focus() {
        painter.rect_filled(
            bounds,
            3.,
            if selected {
                GREEN.gamma_multiply(0.18)
            } else {
                Color32::from_gray(55)
            },
        );
        painter.rect_stroke(
            bounds,
            3.,
            Stroke::new(1., if selected { GREEN } else { fg }),
            StrokeKind::Inside,
        );
    }
    let screen = Rect::from_center_size(
        bounds.center() - vec2(0., 2.),
        vec2((width - 6.).min(30.), 20.),
    );
    painter.rect_stroke(screen, 1., Stroke::new(1., fg), StrokeKind::Inside);
    let inner = screen.shrink(3.);
    let point = |i: usize| {
        inner.left_top() + inner.size() * vec2(region[i] as f32 / 100., region[i + 1] as f32 / 100.)
    };
    painter.rect_filled(Rect::from_two_pos(point(0), point(2)), 0., fg);
    let foot = screen.center_bottom();
    painter.line_segment([foot, foot + vec2(0., 4.)], Stroke::new(1., fg));
    painter.line_segment(
        [foot + vec2(-5., 4.), foot + vec2(5., 4.)],
        Stroke::new(1., fg),
    );
    response.clicked()
}

pub(in crate::ui) fn screen_region(
    ui: &mut Ui,
    selection: &mut [i32; 4],
    display: Option<scenes::Monitor>,
) {
    interactive_region(ui, selection, display, None);
}

pub(super) fn interactive_region(
    ui: &mut Ui,
    selection: &mut [i32; 4],
    display: Option<scenes::Monitor>,
    live: Option<(&BTreeMap<u64, Run>, scenes::AmbientDisplay)>,
) {
    ui.label(tr("Screen region"));
    presets(ui, selection);
    edit_region(ui, selection, display, live);
}

pub(super) fn presets(ui: &mut Ui, selection: &mut [i32; 4]) {
    let mut rect = *selection;
    // Let the presets share one row or break into equal rows in a narrow card.
    let available = ui.available_width().max(1.);
    let count = if available >= 214. {
        6
    } else if available >= 106. {
        3
    } else {
        2
    };
    let gap = ui
        .spacing()
        .item_spacing
        .x
        .min(((available - count as f32 * 34.) / (count - 1) as f32).max(2.));
    let width = ((available - gap * (count - 1) as f32) / count as f32)
        .floor()
        .clamp(30., 42.);
    let presets = [
        ("Full screen", [0, 0, 100, 100]),
        ("Left half", [0, 0, 50, 100]),
        ("Top half", [0, 0, 100, 50]),
        ("Right half", [50, 0, 100, 100]),
        ("Bottom half", [0, 50, 100, 100]),
        ("Center", [25, 25, 75, 75]),
    ];
    for row in presets.chunks(count) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &(label, region) in row {
                if screen_region_icon(ui, width, rect == region, label, region) {
                    rect = region;
                }
            }
        });
    }
    *selection = rect;
}

pub(super) fn edit_region(
    ui: &mut Ui,
    selection: &mut [i32; 4],
    display: Option<scenes::Monitor>,
    live: Option<(&BTreeMap<u64, Run>, scenes::AmbientDisplay)>,
) {
    let mut rect = *selection;
    let available = ui.available_width().max(1.);

    // Translated edge labels do not have to match the original preference
    // keys. Keep each label and value together when the layout reflows.
    let edges = [
        tr("Left edge"),
        tr("Top edge"),
        tr("Right edge"),
        tr("Bottom edge"),
    ];
    let column = edges
        .iter()
        .map(|s| text_width(ui, s, 13.) + 2.)
        .fold(58., f32::max);
    let spacing = ui.spacing().item_spacing.x;
    let count = [4, 2, 1]
        .into_iter()
        .find(|&n| column * n as f32 + spacing * (n - 1) as f32 <= available)
        .unwrap_or(1);
    for start in (0..4).step_by(count) {
        ui.horizontal_top(|ui| {
            for i in start..start + count {
                ui.vertical(|ui| {
                    ui.set_width(column.min(available));
                    caption(ui, edges[i]);
                    let range = if i < 2 {
                        0..=(rect[i + 2] - 1).max(0)
                    } else {
                        (rect[i - 2] + 1).min(100)..=100
                    };
                    // A render alone must never silently rewrite stored edges.
                    ui.add_sized(
                        [column.min(available), 28.],
                        numeric_drag(&mut rect[i], range, |field| field.suffix("%")),
                    );
                });
            }
        });
    }
    let width = ui.available_width().clamp(1., 264.);
    let [w, h] = display.map_or([208, 112], scenes::Monitor::size);
    let ratio = w.max(1) as f32 / h.max(1) as f32;
    let height = if ratio < 1. { 200. } else { 112. };
    let size = vec2((height * ratio).min(width), (width / ratio).min(height));
    let (r, response) = ui.allocate_exact_size(size, Sense::drag());
    let response = response
        .on_hover_cursor(CursorIcon::Crosshair)
        .on_hover_text(tr("Drag to select a screen region."));
    ui.painter().rect_filled(r, 3., Color32::from_gray(47));
    let origin = response.id.with("area-origin");
    let primary = primary_pointer(&response);
    if primary && let Some(p) = edit_press(&response) {
        ui.data_mut(|d| d.insert_temp(origin, p));
    }
    if primary
        && (response.dragged() || response.drag_stopped())
        && let Some(start) = ui.data(|d| d.get_temp::<Pos2>(origin))
        && let Some(end) = edit_position(&response)
    {
        let relative = |p| ((r.clamp(p) - r.min) / r.size()) * 100.;
        let (a, b) = (relative(start), relative(end));
        let lower = a.min(b).min(Vec2::splat(99.));
        let upper = a.max(b);
        for i in 0..2 {
            rect[i] = lower[i].floor() as i32;
            rect[i + 2] = (upper[i].ceil() as i32).clamp(rect[i] + 1, 100);
        }
    }
    if !primary || !response.dragged() {
        ui.data_mut(|d| d.remove::<Pos2>(origin));
    }
    let pos =
        |i: usize| r.left_top() + r.size() * vec2(rect[i] as f32 * 0.01, rect[i + 1] as f32 * 0.01);
    let area = Rect::from_two_pos(pos(0), pos(2));
    ui.painter()
        .rect_filled(area, 2., GREEN.gamma_multiply(0.22));
    if ui.is_rect_visible(r)
        && let Some((runs, source)) = live
    {
        let painter = ui.painter_at(r);
        let mut active = false;
        for prog in runs.values().flat_map(|run| run.targets.values()) {
            active |=
                crate::studio::ambient::preview_lights(prog, source, |[x, y, rgt, btm], rgb| {
                    let min = r.min + r.size() * vec2(x, y);
                    let max = r.min + r.size() * vec2(rgt, btm);
                    let cell = Rect::from_min_max(min, max);
                    let inset = (cell.width().min(cell.height()) * 0.12).min(0.6);
                    painter.rect_filled(
                        cell.shrink(inset),
                        1.,
                        Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                    );
                });
        }
        if active {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
    ui.painter()
        .rect_stroke(area, 2., Stroke::new(1., GREEN), StrokeKind::Inside);
    *selection = rect;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(ctx: &Context, rect: &mut [i32; 4], input: Vec<Event>) -> Rect {
        let out = crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(245., 530.))),
                events: input,
                ..Default::default()
            },
            |ui| screen_region(ui, rect, None),
        );
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(shape)
                    if shape.fill == Color32::from_gray(47) && shape.rect.height() > 100. =>
                {
                    Some(shape.rect)
                }
                _ => None,
            })
            .expect("screen outline")
    }
    #[test]
    fn typing_constraints_do_not_repair_a_stale_region_just_by_opening_it() {
        let mut rect = [80, 75, 10, 20];
        render(&Context::default(), &mut rect, Vec::new());
        assert_eq!(rect, [80, 75, 10, 20]);
    }

    #[test]
    fn reverse_drag_can_leave_the_screen_and_still_choose_a_nonempty_region() {
        let ctx = Context::default();
        let mut rect = [0, 0, 100, 100];
        let r = render(&ctx, &mut rect, Vec::new());
        let a = r.center() + r.size() * 0.25;
        let b = r.min - Vec2::splat(5.);
        for event in crate::ui::test_input::drag(a, b, PointerButton::Secondary) {
            render(&ctx, &mut rect, vec![event]);
            assert_eq!(rect, [0, 0, 100, 100]);
        }
        let pointer = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        render(
            &ctx,
            &mut rect,
            vec![Event::PointerMoved(a), pointer(a, true)],
        );
        render(&ctx, &mut rect, vec![Event::PointerMoved(b)]);
        render(
            &ctx,
            &mut rect,
            vec![pointer(b, false), Event::PointerMoved(a)],
        );
        assert_eq!(rect, [0, 0, 75, 75]);
        render(&ctx, &mut rect, vec![Event::PointerMoved(a)]);
        assert_eq!(rect, [0, 0, 75, 75]);
    }
}
