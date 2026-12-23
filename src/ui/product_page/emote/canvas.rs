use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tool {
    #[default]
    Brush,
    Eraser,
    Fill,
    Pick,
}

pub(super) struct Pen {
    color: Color,
    tool: Tool,
    from: Option<(usize, usize)>,
}
impl Default for Pen {
    fn default() -> Self {
        Self {
            color: [65, 225, 40],
            tool: Tool::Brush,
            from: None,
        }
    }
}
fn plot(p: &mut Picture, (x, y): (usize, usize), ink: Color, tool: Tool) {
    if tool != Tool::Fill {
        p[y][x] = ink;
        return;
    }
    let old = p[y][x];
    if old == ink {
        return;
    }
    let mut frontier = vec![(x, y)];
    while let Some((x, y)) = frontier.pop() {
        if x >= 8 || y >= 8 || p[y][x] != old {
            continue;
        }
        p[y][x] = ink;
        frontier.extend([
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ]);
    }
}
fn line(p: &mut Picture, a: (usize, usize), b: (usize, usize), ink: Color) {
    let count = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(1);
    for step in 0..=count {
        let axis = |x, y| (x * (count - step) + y * step + count / 2) / count;
        plot(p, (axis(a.0, b.0), axis(a.1, b.1)), ink, Tool::Brush);
    }
}
pub(super) fn draw(ui: &Ui, r: Rect, p: &Picture, amount: u8, gap: f32) {
    let step = r.width() / 8.;
    ui.painter().rect_filled(r, 2., Color32::BLACK);
    for (y, row) in p.iter().enumerate() {
        for (x, pixel) in row.iter().enumerate() {
            let [r8, g, b] = pixel.map(|v| (u16::from(v) * u16::from(amount) / 100) as u8);
            let cell =
                Rect::from_min_size(r.min + vec2(x as f32, y as f32) * step, Vec2::splat(step))
                    .shrink(gap);
            let color = if gap > 1. && *pixel == [0; 3] {
                Color32::from_gray(36)
            } else {
                Color32::from_rgb(r8, g, b)
            };
            ui.painter()
                .rect_filled(cell, if gap > 1. { 4. } else { 0. }, color);
        }
    }
}
impl Pen {
    pub(super) fn tools(&mut self, ui: &mut Ui) {
        if let Some(i) = option_strip(
            ui,
            &[tr("Draw"), tr("Eraser"), tr("Fill"), tr("Pick")],
            self.tool as usize,
        ) {
            self.tool = [Tool::Brush, Tool::Eraser, Tool::Fill, Tool::Pick][i];
        }
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if ui.color_edit_button_srgb(&mut self.color).changed() && self.tool != Tool::Fill {
                self.tool = Tool::Brush;
            }
            ui.add_space(3.);
            for (label, swatch) in [
                (tr("Green"), [65, 225, 40]),
                (tr("Teal"), [0, 231, 208]),
                (tr("Blue"), [50, 130, 255]),
                (tr("Purple"), [147, 68, 255]),
                (tr("Pink"), [255, 49, 153]),
                (tr("Red"), [255, 33, 33]),
                (tr("Orange"), [255, 123, 0]),
                (tr("Yellow"), [255, 231, 43]),
                (tr("White"), [255; 3]),
            ] {
                let (r, response) = ui.allocate_exact_size(Vec2::splat(25.), Sense::click());
                ui.painter().rect_filled(
                    r.shrink(3.),
                    3.,
                    Color32::from_rgb(swatch[0], swatch[1], swatch[2]),
                );
                if self.color == swatch || response.hovered() {
                    ui.painter().rect_stroke(
                        r,
                        4.,
                        Stroke::new(1., Color32::WHITE),
                        StrokeKind::Inside,
                    );
                }
                if response.on_hover_text(label).clicked() {
                    self.color = swatch;
                    if self.tool != Tool::Fill {
                        self.tool = Tool::Brush;
                    }
                }
            }
        });
    }
    pub(super) fn canvas(&mut self, ui: &mut Ui, p: &mut Picture) {
        let size = ui.available_width().min(352.).floor();
        let (r, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
        let response = response.on_hover_cursor(CursorIcon::Crosshair);
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|pos| r.contains(*pos) && response.contains_pointer())
            .map(|pos| {
                let xy = 8. * (pos - r.min) / size;
                ((xy.x as usize).min(7), (xy.y as usize).min(7))
            });
        if let Some((x, y)) = hover {
            let primary = response.clicked()
                || response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
            let secondary = response.secondary_clicked()
                || response.is_pointer_button_down_on() && ui.input(|i| i.pointer.secondary_down());
            let tool = if secondary { Tool::Eraser } else { self.tool };
            match tool {
                Tool::Pick if response.clicked() => {
                    self.color = p[y][x];
                    self.tool = Tool::Brush;
                }
                Tool::Fill if response.clicked() => plot(p, (x, y), self.color, Tool::Fill),
                Tool::Brush | Tool::Eraser if primary || secondary => {
                    let color = if tool == Tool::Eraser {
                        [0; 3]
                    } else {
                        self.color
                    };
                    line(p, self.from.unwrap_or((x, y)), (x, y), color);
                    self.from = Some((x, y));
                }
                _ => self.from = None,
            }
        } else {
            self.from = None;
        }
        if ui.input(|i| !i.pointer.any_down()) {
            self.from = None;
        }
        draw(ui, r, p, 100, 2.);
        if let Some((x, y)) = hover {
            let cell = size / 8.;
            let r = Rect::from_min_size(r.min + vec2(x as f32, y as f32) * cell, Vec2::splat(cell));
            ui.painter().rect_stroke(
                r.shrink(0.5),
                4.,
                Stroke::new(1.5, GREEN),
                StrokeKind::Inside,
            );
        }
    }
}
#[test]
fn continuous_paint_and_bucket_stop_at_boundaries() {
    let mut p = [[[0; 3]; 8]; 8];
    line(&mut p, (3, 7), (3, 0), [222; 3]);
    plot(&mut p, (2, 5), [33; 3], Tool::Fill);
    for row in p {
        assert_eq!(row[..3], [[33; 3]; 3]);
        assert_eq!(row[3], [222; 3]);
        assert_eq!(row[4..], [[0; 3]; 4]);
    }
}
