//! One draggable gradient on the same 0–1000 scale as the timeline.
use super::*;

const NEUTRAL_SHADE: u8 = 50;
pub(super) const MAX_SWATCHES: usize = 8;
pub(super) fn add_swatch(swatches: &mut Vec<Rgb>, rgb: Rgb) -> bool {
    if swatches.len() >= MAX_SWATCHES || swatches.contains(&rgb) {
        return false;
    }
    swatches.push(rgb);
    true
}
pub(super) fn remove_swatch(swatches: &mut Vec<Rgb>, index: usize) {
    if index < swatches.len() {
        swatches.remove(index);
    }
}
fn shaded(base: Rgb, value: u8) -> Rgb {
    let t = f32::from(value.abs_diff(NEUTRAL_SHADE)) / 50.;
    let target = if value < NEUTRAL_SHADE { 0. } else { 255. };
    std::array::from_fn(|i| {
        let c = f32::from(base[i]);
        (c + (target - c) * t).round().clamp(0., 255.) as u8
    })
}
#[derive(Clone, Copy)]
struct Shade {
    base: Rgb,
    value: u8,
}
#[derive(Default)]
pub(super) struct Stops {
    selected: u16,
    dragging: bool,
    layer: Option<(usize, Kind, bool)>,
    shades: BTreeMap<u16, Shade>,
    eyedropper: bool,
    /// The calling Ui's id, kept so the HEX field's focus id stays stable
    /// inside the enabled/disabled scope the solid color row adds.
    hex_root: Option<Id>,
}
impl Stops {
    pub(super) fn eyedropper_armed(&self) -> bool {
        self.eyedropper
    }
    fn color_key(&self, l: &Layer) -> Option<u16> {
        match l.kind {
            Kind::Battery => None,
            Kind::Reactive if l.motion.random_color => None,
            Kind::Reactive | Kind::Static => Some(0),
            Kind::Fire | Kind::Tidal | Kind::Audio if !l.motion.palette => {
                Some(if self.selected == 500 { 500 } else { 0 })
            }
            _ if l.kind.has_gradient() && !l.motion.palette => None,
            _ => Some(if l.stops.contains_key(&self.selected) {
                self.selected
            } else {
                0
            }),
        }
    }
    pub(super) fn active_color(&self, l: &Layer) -> Option<Rgb> {
        self.color_key(l).map(|key| l.gradient(key))
    }
    fn set_color(l: &mut Layer, key: u16, rgb: Rgb) -> bool {
        if l.kind == Kind::Reactive {
            if l.stops.get(&0) == Some(&rgb) && l.stops.get(&1000) == Some(&rgb) {
                return false;
            }
            l.stops = BTreeMap::from([(0, rgb), (1000, rgb)]);
        } else {
            if l.stops.get(&key) == Some(&rgb)
                || (l.stops.len() >= 64 && !l.stops.contains_key(&key))
            {
                return false;
            }
            l.stops.insert(key, rgb);
        }
        true
    }
    /// All three pickers edit the same stop, including an interpolated second color.
    pub(super) fn apply_picked(&mut self, l: &mut Layer, rgb: Rgb) -> bool {
        let Some(key) = self.color_key(l) else {
            return false;
        };
        self.shades.remove(&key);
        Self::set_color(l, key, rgb)
    }
    fn eyedropper_row(&mut self, ui: &mut Ui, preview_open: bool) {
        if !preview_open {
            self.eyedropper = false;
        }
        ui.horizontal_wrapped(|ui| {
            let response = ui.add_enabled(
                preview_open,
                Button::new(tr("Eyedropper")).selected(self.eyedropper),
            );
            let response = if preview_open {
                response.on_hover_text(tr("Click the preview to pick a color."))
            } else {
                response
                    .on_disabled_hover_text(tr("Open the Ambient preview to use the eyedropper."))
            };
            if preview_open && response.clicked() {
                self.eyedropper = !self.eyedropper;
            }
        });
        if !preview_open {
            caption(ui, tr("Open the Ambient preview to use the eyedropper."));
        } else if self.eyedropper {
            caption(ui, tr("Click the preview to pick a color."));
        }
    }
    fn swatch_row(&mut self, ui: &mut Ui, l: &mut Layer, swatches: &mut Vec<Rgb>) {
        let active = self.active_color(l);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            ui.label(tr("Swatches"));
            if ui
                .add_enabled(
                    swatches.len() < MAX_SWATCHES
                        && active.is_some_and(|rgb| !swatches.contains(&rgb)),
                    Button::new("+").small(),
                )
                .on_hover_text(tr("Save the active color as a swatch."))
                .on_disabled_hover_text(tr(
                    "Click a swatch to use its color. Right-click to remove it.",
                ))
                .clicked()
                && let Some(rgb) = active
            {
                add_swatch(swatches, rgb);
            }
            let mut remove = None;
            let mut select = None;
            for (i, &rgb) in swatches.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(vec2(20., 20.), Sense::click());
                let selected = active == Some(rgb);
                let painter = ui.painter();
                painter.circle_filled(rect.center(), 8., swatch(rgb));
                painter.circle_stroke(
                    rect.center(),
                    8.,
                    Stroke::new(
                        if selected { 2. } else { 1. },
                        if selected {
                            GREEN
                        } else if response.hovered() {
                            INK
                        } else {
                            SOFT
                        },
                    ),
                );
                let response = response.on_hover_text(tr(
                    "Click a swatch to use its color. Right-click to remove it.",
                ));
                if response.secondary_clicked() {
                    remove = Some(i);
                } else if response.clicked() {
                    select = Some(rgb);
                }
            }
            if let Some(i) = remove {
                remove_swatch(swatches, i);
            } else if let Some(rgb) = select {
                self.apply_picked(l, rgb);
            }
        });
    }
    fn sync_shade(&mut self, key: u16, rgb: Rgb) -> u8 {
        let state = self.shades.entry(key).or_insert(Shade {
            base: rgb,
            value: NEUTRAL_SHADE,
        });
        if shaded(state.base, state.value) != rgb {
            state.base = rgb;
            state.value = NEUTRAL_SHADE;
        }
        state.value
    }
    fn set_shade(&mut self, key: u16, rgb: &mut Rgb, value: u8) -> bool {
        self.sync_shade(key, *rgb);
        let state = self.shades.entry(key).or_insert(Shade {
            base: *rgb,
            value: NEUTRAL_SHADE,
        });
        state.value = value;
        let next = shaded(state.base, value);
        let changed = next != *rgb;
        *rgb = next;
        changed
    }
    fn shade_slider(&mut self, ui: &mut Ui, key: u16, rgb: &mut Rgb) -> bool {
        let mut value = self.sync_shade(key, *rgb);
        let mut changed = false;
        let layer = self.layer.map_or(0, |(layer, _, _)| layer);
        let hex_id = self
            .hex_root
            .unwrap_or_else(|| ui.id())
            .with(("stop-hex", layer, key));
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(tr("Shade"));
            // available_width() inside a wrapping row includes the space
            // already used by the label. Keep the value beside its track.
            if ui.available_size_before_wrap().x < 110. {
                ui.end_row();
            }
            ui.spacing_mut().slider_width = ui
                .spacing()
                .slider_width
                .min((ui.available_size_before_wrap().x - 64.).max(40.));
            if ui
                .add(numeric_slider(&mut value, 0..=100, |field| field))
                .labelled_by(label.id)
                .on_hover_text(tr(
                    "Drag to darken or lighten the active color. 50 keeps the selected color.",
                ))
                .changed()
            {
                self.selected = key;
                changed = self.set_shade(key, rgb, value);
            }
            if let Some(next) = crate::ui::preset::colors::hex_field(ui, hex_id, Some(*rgb))
                && *rgb != next
            {
                *rgb = next;
                self.shades.remove(&key);
                changed = true;
            }
        });
        changed
    }
    fn insert(&mut self, l: &mut Layer, x: u16) {
        if l.stops.len() < 64 && !l.stops.contains_key(&x) {
            l.stops.insert(x, l.gradient(x));
            self.shades.remove(&x);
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
            if let Some(shade) = self.shades.remove(&self.selected) {
                self.shades.insert(x, shade);
            }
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
        let primary = primary_pointer(&response);
        if primary && (response.drag_started() || response.clicked()) {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| edit_position(&response));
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
        if primary
            && self.dragging
            && (response.dragged() || response.drag_stopped())
            && let Some(p) = edit_position(&response)
        {
            self.move_to(l, time(p.x));
        }
        if !primary || !ui.input(|i| i.pointer.primary_down()) {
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

    fn solid(&mut self, ui: &mut Ui, l: &mut Layer, key: u16, pair: bool) {
        let mut rgb = l.gradient(key);
        ui.horizontal_wrapped(|ui| {
            if pair {
                let label = if key == 0 {
                    tr("Color 1")
                } else {
                    tr("Color 2")
                };
                if ui
                    .selectable_value(&mut self.selected, key, label)
                    .clicked()
                {
                    self.dragging = false;
                }
            } else {
                ui.label(tr("Color"));
            }
            let picker = ui.color_edit_button_srgb(&mut rgb);
            if picker.clicked() || picker.changed() {
                self.selected = key;
            }
            if picker.changed() {
                self.shades.remove(&key);
                Self::set_color(l, key, rgb);
            }
        });
        if self.shade_slider(ui, key, &mut rgb) {
            Self::set_color(l, key, rgb);
        }
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        l: &mut Layer,
        position: u32,
        layer: usize,
        swatches: &mut Vec<Rgb>,
        preview_open: bool,
    ) {
        let current = (layer, l.kind, l.motion.palette);
        if self.layer != Some(current) {
            *self = Self {
                layer: Some(current),
                ..Self::default()
            };
        }
        if !preview_open || self.color_key(l).is_none() {
            self.eyedropper = false;
        }
        self.hex_root = Some(ui.id().with((layer, l.kind.label(), l.motion.palette)));
        use super::panel::ColorMode;
        match super::panel::color(l.kind, l.motion.palette) {
            ColorMode::None => return,
            ColorMode::Solid => {
                let pair =
                    matches!(l.kind, Kind::Fire | Kind::Tidal | Kind::Audio) && !l.motion.palette;
                ui.add_enabled_ui(self.color_key(l).is_some(), |ui| {
                    self.solid(ui, l, 0, pair);
                    if pair {
                        if l.stops.len() < 64 || l.stops.contains_key(&500) {
                            self.solid(ui, l, 500, true);
                        } else {
                            self.selected = 0;
                            caption(ui, tr("Too many color stops."));
                        }
                    }
                    self.swatch_row(ui, l, swatches);
                    self.eyedropper_row(ui, preview_open);
                });
                return;
            }
            ColorMode::Gradient => {}
        }
        if !l.stops.contains_key(&self.selected) {
            self.selected = 0;
        }
        ui.label(tr("Color"));
        self.bar(ui, l);
        let selected = self.selected;
        ui.horizontal(|ui| {
            if let Some(c) = l.stops.get_mut(&selected)
                && ui.color_edit_button_srgb(c).changed()
            {
                self.shades.remove(&selected);
            }
            let editable = !matches!(selected, 0 | 1000);
            let mut value = selected as f32 / 10.;
            if ui
                .add_enabled(
                    editable,
                    numeric_drag(&mut value, 0.0..=100., |field| {
                        field.fixed_decimals(1).speed(0.1).suffix("%")
                    }),
                )
                .changed()
            {
                self.move_to(l, (value * 10.).round() as u16);
            }
            if ui
                .add_enabled(editable, Button::new(tr("Remove")))
                .clicked()
            {
                l.stops.remove(&selected);
                self.shades.remove(&selected);
                self.selected = 0;
            }
        });
        let key = self.selected;
        if let Some(c) = l.stops.get_mut(&key) {
            self.shade_slider(ui, key, c);
        }
        self.swatch_row(ui, l, swatches);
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
        self.eyedropper_row(ui, preview_open);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_input;
    fn draw_panel(
        ctx: &Context,
        stops: &mut Stops,
        layer: &mut Layer,
        swatches: &mut Vec<Rgb>,
        preview_open: bool,
        events: Vec<Event>,
    ) -> FullOutput {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 700.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(300.);
                stops.show(ui, layer, 0, 0, swatches, preview_open);
            },
        )
    }
    fn text_pos(frame: &FullOutput, text: &str) -> Pos2 {
        frame
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing label {text:?}"))
    }
    fn has_text(frame: &FullOutput, text: &str) -> bool {
        frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text))
    }
    #[allow(clippy::too_many_arguments)]
    fn click(
        ctx: &Context,
        stops: &mut Stops,
        layer: &mut Layer,
        swatches: &mut Vec<Rgb>,
        preview_open: bool,
        pos: Pos2,
        button: PointerButton,
    ) {
        draw_panel(
            ctx,
            stops,
            layer,
            swatches,
            preview_open,
            vec![
                Event::PointerMoved(pos),
                test_input::button(pos, button, true),
            ],
        );
        draw_panel(
            ctx,
            stops,
            layer,
            swatches,
            preview_open,
            vec![test_input::button(pos, button, false)],
        );
    }
    fn swatch_center(frame: &FullOutput, rgb: Rgb) -> Pos2 {
        frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Circle(c) if c.fill == swatch(rgb) => Some(c.center),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing swatch {rgb:?}"))
    }

    #[test]
    fn swatch_book_dedupes_caps_and_removes() {
        let mut sw: Vec<Rgb> = Vec::new();
        assert!(add_swatch(&mut sw, [1, 2, 3]));
        assert!(add_swatch(&mut sw, [4, 5, 6]));
        assert!(!add_swatch(&mut sw, [1, 2, 3]), "duplicate is ignored");
        assert_eq!(sw, vec![[1, 2, 3], [4, 5, 6]]);
        for i in 2..MAX_SWATCHES as u8 {
            assert!(add_swatch(&mut sw, [i, i, i]));
        }
        assert_eq!(sw.len(), MAX_SWATCHES);
        let saved = sw.clone();
        assert!(!add_swatch(&mut sw, [19, 19, 19]));
        assert_eq!(sw, saved, "a full palette keeps all saved colors");
        remove_swatch(&mut sw, 0);
        assert_eq!(sw.len(), MAX_SWATCHES - 1);
        assert_eq!(sw[0], [4, 5, 6]);
        remove_swatch(&mut sw, 99);
        assert_eq!(sw.len(), MAX_SWATCHES - 1);
    }

    #[test]
    fn swatch_row_adds_uses_and_removes_swatches() {
        let ctx = Context::default();
        let mut stops = Stops::default();
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.stops = BTreeMap::from([(0, [10, 20, 30]), (1000, [10, 20, 30])]);
        let mut swatches: Vec<Rgb> = Vec::new();
        let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        let plus = text_pos(&frame, "+");
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            plus,
            PointerButton::Primary,
        );
        assert_eq!(swatches, vec![[10, 20, 30]]);
        // Adding the same colour again does not duplicate it.
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            plus,
            PointerButton::Primary,
        );
        assert_eq!(swatches, vec![[10, 20, 30]]);
        // Selecting the swatch restores the active colour.
        layer.stops.insert(0, [200, 100, 50]);
        let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        let chip = swatch_center(&frame, [10, 20, 30]);
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            chip,
            PointerButton::Primary,
        );
        assert_eq!(layer.stops[&0], [10, 20, 30]);
        // Secondary-click removes the swatch.
        let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        let chip = swatch_center(&frame, [10, 20, 30]);
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            chip,
            PointerButton::Secondary,
        );
        assert!(swatches.is_empty());
    }

    #[test]
    fn eyedropper_disables_without_preview_and_toggles_when_open() {
        let ctx = Context::default();
        let mut stops = Stops::default();
        let mut layer = Layer::new(Kind::Static, 4000);
        let mut swatches: Vec<Rgb> = Vec::new();
        let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        assert!(has_text(
            &frame,
            tr("Open the Ambient preview to use the eyedropper.")
        ));
        let button = text_pos(&frame, tr("Eyedropper"));
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            button,
            PointerButton::Primary,
        );
        assert!(!stops.eyedropper_armed(), "disabled without a preview");
        draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, true, vec![]);
        let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, true, vec![]);
        let button = text_pos(&frame, tr("Eyedropper"));
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            true,
            button,
            PointerButton::Primary,
        );
        assert!(stops.eyedropper_armed());
        let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, true, vec![]);
        assert!(has_text(&frame, tr("Click the preview to pick a color.")));
        let button = text_pos(&frame, tr("Eyedropper"));
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            true,
            button,
            PointerButton::Primary,
        );
        assert!(!stops.eyedropper_armed());
        click(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            true,
            button,
            PointerButton::Primary,
        );
        assert!(stops.eyedropper_armed());
        draw_panel(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        assert!(
            !stops.eyedropper_armed(),
            "closing the preview disarms the eyedropper"
        );
    }

    #[test]
    fn picked_colors_apply_to_the_active_stop_for_each_color_kind() {
        let mut stops = Stops::default();
        let mut reactive = Layer::new(Kind::Reactive, 4000);
        assert!(stops.apply_picked(&mut reactive, [7, 8, 9]));
        assert_eq!(reactive.stops[&0], [7, 8, 9]);
        assert_eq!(reactive.stops[&1000], [7, 8, 9]);
        let mut static_layer = Layer::new(Kind::Static, 4000);
        assert!(stops.apply_picked(&mut static_layer, [4, 5, 6]));
        assert_eq!(static_layer.stops[&0], [4, 5, 6]);
        let mut wave = Layer::new(Kind::Wave, 4000);
        assert!(!stops.apply_picked(&mut wave, [1, 2, 3]), "no colour UI");
        wave.motion.palette = true;
        stops.selected = 500;
        assert!(stops.apply_picked(&mut wave, [1, 2, 3]));
        assert_eq!(wave.stops[&500], [1, 2, 3]);
        assert_eq!(wave.stops[&0], [68, 240, 30]);
    }

    #[test]
    fn two_color_effects_pick_and_save_the_selected_color_only() {
        for kind in [Kind::Fire, Kind::Tidal, Kind::Audio] {
            let ctx = Context::default();
            let mut stops = Stops::default();
            let mut layer = Layer::new(kind, 4000);
            layer.motion.palette = false;
            layer.stops.remove(&500);
            let primary = layer.gradient(0);
            let saved = [45, 33, 21];
            let mut sw = vec![saved];
            let frame = draw_panel(&ctx, &mut stops, &mut layer, &mut sw, true, vec![]);
            click(
                &ctx,
                &mut stops,
                &mut layer,
                &mut sw,
                true,
                text_pos(&frame, "Color 2"),
                PointerButton::Primary,
            );
            assert_eq!(stops.active_color(&layer), Some(layer.gradient(500)));
            assert!(!layer.stops.contains_key(&500));
            click(
                &ctx,
                &mut stops,
                &mut layer,
                &mut sw,
                true,
                swatch_center(&frame, saved),
                PointerButton::Primary,
            );
            assert_eq!(layer.stops[&500], saved);
            assert_eq!(layer.stops[&0], primary);
            stops.apply_picked(&mut layer, [12, 34, 56]);
            assert_eq!(layer.stops[&500], [12, 34, 56]);
            assert_eq!(layer.stops[&0], primary);
            click(
                &ctx,
                &mut stops,
                &mut layer,
                &mut sw,
                true,
                text_pos(&frame, "+"),
                PointerButton::Primary,
            );
            assert_eq!(sw, vec![saved, [12, 34, 56]]);
        }
    }

    #[test]
    fn moving_a_stop_keeps_its_original_shade_base() {
        let mut stops = Stops {
            selected: 500,
            ..Stops::default()
        };
        let mut l = Layer::new(Kind::Wave, 4000);
        let original = l.gradient(500);
        stops.set_shade(500, l.stops.get_mut(&500).unwrap(), 90);
        stops.move_to(&mut l, 450);
        assert_eq!(stops.sync_shade(450, l.gradient(450)), 90);
        stops.set_shade(450, l.stops.get_mut(&450).unwrap(), NEUTRAL_SHADE);
        assert_eq!(l.gradient(450), original);
        assert!(!stops.shades.contains_key(&500));
    }

    #[test]
    fn shade_darkens_and_lightens_from_the_selected_color() {
        let base = [68, 240, 30];
        assert_eq!(shaded(base, 50), base);
        assert_eq!(shaded(base, 0), [0, 0, 0]);
        assert_eq!(shaded(base, 100), [255, 255, 255]);
        assert!(shaded(base, 25)[1] < base[1]);
        assert!(shaded(base, 75)[1] > base[1]);
        let mut stops = Stops::default();
        let mut rgb = base;
        assert!(!stops.set_shade(0, &mut rgb, 50));
        assert_eq!(rgb, base);
        assert!(stops.set_shade(0, &mut rgb, 100));
        assert_eq!(rgb, [255, 255, 255]);
        assert!(stops.set_shade(0, &mut rgb, 25));
        assert_eq!(rgb, shaded(base, 25));
        // A new swatch from the colour field becomes the new base.
        rgb = [10, 20, 30];
        assert_eq!(stops.sync_shade(0, rgb), 50);
        assert!(stops.set_shade(0, &mut rgb, 75));
        assert_eq!(rgb, shaded([10, 20, 30], 75));
    }
    #[test]
    fn only_primary_drags_create_gradient_stops() {
        let ctx = Context::default();
        let mut layer = Layer::new(Kind::Gradient, 4000);
        let mut stops = Stops::default();
        let mut frame = |layer: &mut Layer, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(414.);
                    stops.bar(ui, layer);
                },
            );
        };
        frame(&mut layer, vec![]);
        let before = layer.stops.clone();
        let from = pos2(107., 15.);
        let to = pos2(147., 15.);
        let [hover, press, moved, _] = test_input::drag(from, to, PointerButton::Primary);
        frame(&mut layer, vec![hover, press]);
        frame(&mut layer, vec![moved]);
        let held = layer.stops.clone();
        frame(
            &mut layer,
            vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        );
        frame(&mut layer, vec![Event::PointerMoved(from)]);
        frame(
            &mut layer,
            vec![test_input::button(from, PointerButton::Primary, false)],
        );
        assert_eq!(layer.stops, held);
        layer.stops.clone_from(&before);
        for button in [
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Primary,
        ] {
            for event in test_input::drag(from, to, button) {
                frame(&mut layer, vec![event]);
            }
            if button == PointerButton::Primary {
                assert!(layer.stops.contains_key(&350));
            } else {
                assert_eq!(layer.stops, before);
            }
        }
        let color = layer.stops[&350];
        let end = pos2(247., 15.);
        for events in drag_with_release_motion(to, end) {
            frame(&mut layer, events);
        }
        assert_eq!(layer.stops.get(&600), Some(&color));
        assert_eq!(layer.stops.len(), before.len() + 1);
    }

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

    fn hex_frame(
        ctx: &Context,
        stops: &mut Stops,
        layer: &mut Layer,
        swatches: &mut Vec<Rgb>,
        focus: bool,
        events: Vec<Event>,
    ) {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 700.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(300.);
                if focus {
                    ui.memory_mut(|m| {
                        m.request_focus(
                            ui.id()
                                .with((0usize, layer.kind.label(), layer.motion.palette))
                                .with(("stop-hex", 0usize, 0u16))
                                .with("input"),
                        );
                    });
                }
                stops.show(ui, layer, 0, 0, swatches, false);
            },
        );
    }

    #[test]
    fn hex_entry_sets_the_active_stop_and_invalid_text_commits_nothing() {
        let ctx = Context::default();
        let mut stops = Stops::default();
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.stops = BTreeMap::from([(0, [10, 20, 30]), (1000, [10, 20, 30])]);
        let mut swatches: Vec<Rgb> = Vec::new();
        let enter = |pressed| Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let select_all = |pressed| Event::Key {
            key: Key::A,
            physical_key: Some(Key::A),
            pressed,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, true, vec![]);
        hex_frame(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            vec![
                select_all(true),
                select_all(false),
                Event::Paste("#12ABEF".into()),
            ],
        );
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        hex_frame(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            vec![enter(true)],
        );
        hex_frame(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            vec![enter(false)],
        );
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        assert_eq!(layer.stops[&0], [0x12, 0xAB, 0xEF]);
        // Invalid text commits nothing, and the colour stays unchanged.
        let before = layer.stops.clone();
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, true, vec![]);
        hex_frame(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            vec![
                select_all(true),
                select_all(false),
                Event::Paste("not-hex".into()),
            ],
        );
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        hex_frame(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            vec![enter(true)],
        );
        hex_frame(
            &ctx,
            &mut stops,
            &mut layer,
            &mut swatches,
            false,
            vec![enter(false)],
        );
        hex_frame(&ctx, &mut stops, &mut layer, &mut swatches, false, vec![]);
        assert_eq!(layer.stops, before);
    }
}
