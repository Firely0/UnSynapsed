//! Shared row-major pixel brush for Chroma animation grids and the
//! microphone display. Pixels belong to the editor, never the device.
use super::*;
type Color = [u8; 3];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tool {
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
fn plot(p: &mut [Color], cols: usize, (x, y): (usize, usize), ink: Color, tool: Tool) {
    if tool != Tool::Fill {
        p[y * cols + x] = ink;
        return;
    }
    let old = p[y * cols + x];
    if old == ink {
        return;
    }
    let mut frontier = vec![(x, y)];
    while let Some((x, y)) = frontier.pop() {
        if x >= cols || y >= p.len() / cols || p[y * cols + x] != old {
            continue;
        }
        p[y * cols + x] = ink;
        frontier.extend([
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ]);
    }
}
fn line(p: &mut [Color], cols: usize, a: (usize, usize), b: (usize, usize), ink: Color) {
    let count = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(1);
    for step in 0..=count {
        let axis = |x, y| (x * (count - step) + y * step + count / 2) / count;
        plot(p, cols, (axis(a.0, b.0), axis(a.1, b.1)), ink, Tool::Brush);
    }
}
pub(super) fn draw(ui: &Ui, r: Rect, p: &[Color], cols: usize, amount: u8, gap: f32) {
    let step = r.width() / cols as f32;
    ui.painter().rect_filled(r, 2., Color32::BLACK);
    for (y, row) in p.chunks_exact(cols).enumerate() {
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
    pub(super) fn canvas(&mut self, ui: &mut Ui, p: &mut [Color], cols: usize) {
        assert!(cols > 0 && !p.is_empty() && p.len().is_multiple_of(cols));
        let rows = p.len() / cols;
        let cell = (ui.available_width() / cols as f32).clamp(1., 44.);
        let size = vec2(cols as f32, rows as f32) * cell;
        let (r, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let response = response.on_hover_cursor(CursorIcon::Crosshair);
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|pos| r.contains(*pos) && response.contains_pointer())
            .map(|pos| {
                let xy = (pos - r.min) / cell;
                ((xy.x as usize).min(cols - 1), (xy.y as usize).min(rows - 1))
            });
        if let Some((x, y)) = hover {
            let primary = response.clicked()
                || response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
            let secondary = response.secondary_clicked()
                || response.is_pointer_button_down_on() && ui.input(|i| i.pointer.secondary_down());
            let tool = if secondary { Tool::Eraser } else { self.tool };
            match tool {
                Tool::Pick if response.clicked() => {
                    self.color = p[y * cols + x];
                    self.tool = Tool::Brush;
                }
                Tool::Fill if response.clicked() => plot(p, cols, (x, y), self.color, Tool::Fill),
                Tool::Brush | Tool::Eraser if primary || secondary => {
                    let color = if tool == Tool::Eraser {
                        [0; 3]
                    } else {
                        self.color
                    };
                    line(p, cols, self.from.unwrap_or((x, y)), (x, y), color);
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
        draw(ui, r, p, cols, 100, (cell / 8.).min(2.));
        if let Some((x, y)) = hover {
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
    line(p.as_flattened_mut(), 8, (3, 7), (3, 0), [222; 3]);
    plot(p.as_flattened_mut(), 8, (2, 5), [33; 3], Tool::Fill);
    for row in p {
        assert_eq!(row[..3], [[33; 3]; 3]);
        assert_eq!(row[3], [222; 3]);
        assert_eq!(row[4..], [[0; 3]; 4]);
    }
}

#[test]
fn brush_and_fill_stop_at_rectangular_edges_and_strips() {
    for (rows, cols) in [(8, 24), (1, 5), (9, 7), (4, 5)] {
        let mut p = vec![[0; 3]; rows * cols];
        let x = cols / 2;
        line(&mut p, cols, (x, 0), (x, rows - 1), [201; 3]);
        plot(&mut p, cols, (0, 0), [121; 3], Tool::Fill);
        for row in p.chunks_exact(cols) {
            assert!(row[..x].iter().all(|v| *v == [121; 3]));
            assert_eq!(row[x], [201; 3]);
            assert!(row[x + 1..].iter().all(|v| *v == [0; 3]));
        }
    }
}
