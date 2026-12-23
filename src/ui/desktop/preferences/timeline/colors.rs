//! One draggable gradient on the same 0–1000 scale as the timeline.
use super::*;

#[derive(Default)]
pub(super) struct Stops {
    selected: u16,
    dragging: bool,
}
impl Stops {
    fn insert(&mut self, l: &mut Layer, x: u16) {
        if l.stops.len() < 64 && !l.stops.contains_key(&x) {
            l.stops.insert(x, l.gradient(x));
        }
        if l.stops.contains_key(&x) {
            self.selected = x;
        }
    }
    fn move_to(&mut self, l: &mut Layer, x: u16) {
        if !matches!(self.selected, 0 | 1000)
            && !l.stops.contains_key(&x)
            && let Some(c) = l.stops.remove(&self.selected)
        {
            l.stops.insert(x, c);
            self.selected = x;
        }
    }
    fn bar(&mut self, ui: &mut Ui, l: &mut Layer) {
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::click_and_drag());
        let strip = r.shrink2(vec2(7., 0.));
        let y = strip.top() + 21.;
        let x = |a: u16| strip.left() + strip.width() * a as f32 * 0.001;
        let time = |px: f32| {
            ((px - strip.left()) / strip.width() * 1000.)
                .round()
                .clamp(0., 1000.) as u16
        };
        if response.drag_started() || response.clicked() {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .or(response.interact_pointer_pos());
            if let Some(p) = origin
                && let Some(&k) = l
                    .stops
                    .keys()
                    .min_by_key(|&&k| ((x(k) - p.x).abs() * 10.) as i32)
            {
                if (x(k) - p.x).abs() <= 6. {
                    self.selected = k;
                } else {
                    self.insert(l, time(p.x));
                }
                self.dragging =
                    !matches!(self.selected, 0 | 1000) && (x(self.selected) - p.x).abs() <= 6.;
            }
        }
        if self.dragging
            && response.dragged()
            && let Some(p) = response.interact_pointer_pos()
        {
            self.move_to(l, time(p.x));
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.dragging = false;
        }
        let p = ui.painter();
        let mut mesh = Mesh::default();
        for (i, (&stop, &color)) in l.stops.iter().enumerate() {
            mesh.colored_vertex(pos2(x(stop), strip.top() + 2.), swatch(color));
            mesh.colored_vertex(pos2(x(stop), y), swatch(color));
            let i = (i * 2) as u32;
            if i > 0 {
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i, i - 1, i + 1);
            }
        }
        p.add(Shape::mesh(mesh));
        for (&stop, &c) in &l.stops {
            let a = pos2(x(stop), y + 8.);
            let color = if stop == self.selected { GREEN } else { SOFT };
            p.circle_filled(a, 6., Color32::BLACK);
            p.circle_filled(a, 3.5, swatch(c));
            p.circle_stroke(a, 6., Stroke::new(1.5, color));
        }
        response
            .on_hover_and_drag_cursor(CursorIcon::PointingHand)
            .on_hover_text(tr(
                "Click to add a color stop. Drag an interior stop to move it.",
            ));
    }

    pub(super) fn show(&mut self, ui: &mut Ui, l: &mut Layer, position: u32) {
        if l.kind == Kind::Reactive {
            ui.add_enabled_ui(!l.motion.random_color, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("Color"));
                    let mut color = l.gradient(0);
                    if ui.color_edit_button_srgb(&mut color).changed() {
                        l.stops = BTreeMap::from([(0, color), (1000, color)]);
                    }
                });
            });
            return;
        }
        if l.kind == Kind::Battery || l.kind.has_gradient() && !l.motion.palette {
            return;
        }
        if l.kind == Kind::Static
            || matches!(l.kind, Kind::Fire | Kind::Tidal | Kind::Audio) && !l.motion.palette
        {
            ui.horizontal(|ui| {
                ui.label(tr("Color"));
                if let Some(rgb) = l.stops.get_mut(&0) {
                    ui.color_edit_button_srgb(rgb);
                }
                if l.kind != Kind::Static {
                    let mut alt = l.gradient(500);
                    if ui.color_edit_button_srgb(&mut alt).changed() {
                        l.stops.insert(500, alt);
                    }
                }
            });
            return;
        }
        if !l.stops.contains_key(&self.selected) {
            self.selected = 0;
        }
        ui.label(tr("Color"));
        self.bar(ui, l);
        ui.horizontal(|ui| {
            if let Some(c) = l.stops.get_mut(&self.selected) {
                ui.color_edit_button_srgb(c);
            }
            let editable = !matches!(self.selected, 0 | 1000);
            let mut value = self.selected as f32 / 10.;
            if ui
                .add_enabled(
                    editable,
                    DragValue::new(&mut value)
                        .range(0.0..=100.)
                        .fixed_decimals(1)
                        .speed(0.1)
                        .suffix("%"),
                )
                .changed()
            {
                self.move_to(l, (value * 10.).round() as u16);
            }
            if ui
                .add_enabled(editable, Button::new(tr("Remove")))
                .clicked()
            {
                l.stops.remove(&self.selected);
                self.selected = 0;
            }
        });
        let t = ((position.saturating_sub(l.start) as u64 * 1000) / (l.end - l.start) as u64)
            .min(1000) as u16;
        if ui
            .add_enabled(
                l.stops.len() < 64 && !l.stops.contains_key(&t),
                Button::new(tr("Add color at playhead")),
            )
            .clicked()
        {
            self.insert(l, t);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn add_and_drag_preserve_endpoint_colors_and_never_overwrite_a_stop() {
        let mut l = Layer::new(Kind::Gradient, 4000);
        let mut s = Stops::default();
        let c = l.gradient(250);
        s.insert(&mut l, 250);
        s.move_to(&mut l, 1000);
        s.move_to(&mut l, 500);
        assert_eq!(s.selected, 250);
        s.move_to(&mut l, 710);
        assert_eq!(l.stops[&710], c);
        assert!(!l.stops.contains_key(&250));
        assert!(l.stops.contains_key(&1000));
    }
}
