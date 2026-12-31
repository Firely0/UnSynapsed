//! Four physical crossing points, each with an independent distance.
//! Edits and previews stay in this dialog until saved to the local profile.
use super::*;
use crate::catalog::onboard::actuation::{TENTH, maximum};
use crate::game_keys::depth::{self, Edge, Mappings, Row, Travel, Trigger};
use depth::Stroke as Rule;
mod dual;

pub(super) fn existing<'a>(lib: &'a Library, p: &Product, b: &Input) -> Option<&'a depth::Action> {
    let profiles = lib.products.get(&p.model)?;
    Mappings::get(profiles.preferences.get(&profiles.selected)?)?
        .0
        .get(&b.id)
        .filter(|a| a.mapping().is_none())
}
pub(super) fn replace(set: &mut Profiles, id: &str, rule: Option<depth::Action>) {
    if rule.is_none()
        && !set
            .preferences
            .get(&set.selected)
            .and_then(Mappings::get)
            .is_some_and(|m| m.0.contains_key(id))
    {
        return;
    }
    let prefs = set.preferences.entry(set.selected.clone()).or_default();
    let mut current = Mappings::get(prefs).cloned().unwrap_or_default();
    if let Some(r) = rule {
        current.0.insert(id.to_owned(), r);
    } else {
        current.0.remove(id);
    }
    current.save(prefs);
    if prefs.is_empty() {
        set.preferences.remove(&set.selected);
    }
}

pub(super) struct Editor {
    rule: Rule,
    pair: Option<dual::Editor>,
    use_pair: bool,
    drag: Option<(usize, usize)>,
    selected: Option<usize>,
    travel: Travel,
    last: Vec<String>,
}
impl Editor {
    pub fn new(p: &Product, b: &Input, saved: Option<&depth::Action>) -> Self {
        let stages = saved.and_then(depth::Action::stages);
        Self {
            rule: saved
                .and_then(depth::Action::keys)
                .cloned()
                .unwrap_or_else(|| Rule::new(p.model)),
            pair: dual::Editor::new(p, b, stages),
            use_pair: stages.is_some() || !depth::available(p, b),
            drag: None,
            selected: None,
            travel: Travel::default(),
            last: vec![],
        }
    }
    fn header(&mut self, ui: &mut Ui, max: u8) {
        let names = [
            tr("↓  Upper"),
            tr("↓  Lower"),
            tr("↑  Lower"),
            tr("↑  Upper"),
        ];
        let width = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(width, 55.), Sense::hover());
        let dx = (width - 220.) / 4.;
        text(
            ui,
            r.left_center() + vec2(2., 0.),
            Align2::LEFT_CENTER,
            tr("KEYBOARD ACTION"),
            13.,
            SOFT,
        );
        for (i, name) in names.iter().enumerate() {
            let b = rect(r.left_top(), 220. + dx * i as f32 + 2., 2., dx - 4., 50.);
            let hit = hit(ui, b, ("depth", i));
            if hit.clicked() {
                self.selected = if self.selected == Some(i) {
                    None
                } else {
                    Some(i)
                };
            }
            let active = self.selected == Some(i);
            ui.painter()
                .rect_filled(b, 3, if active { SELECTED } else { BG });
            if active || hit.hovered() {
                border(ui, b, 3, GREEN);
            }
            text(
                ui,
                b.center() - vec2(0., 10.),
                Align2::CENTER_CENTER,
                *name,
                12.,
                INK,
            );
            text(
                ui,
                b.center() + vec2(0., 10.),
                Align2::CENTER_CENTER,
                distance(self.rule.levels[i]),
                14.,
                GREEN,
            );
            hit.on_hover_text(tr("Adjust this trigger point"));
        }
        if let Some(i) = self.selected {
            let [a, b, c, d] = self.rule.levels;
            let (lo, hi) = [(1, b - 1), (a + 1, max), (d + 1, max), (1, c - 1)][i];
            ui.horizontal(|ui| {
                let action = if i < 2 { tr("Press") } else { tr("Release") };
                ui.label(format!("{action}   {}", names[i]));
                // Each trigger has its own rail, focus and pending numeric edit.
                let id = [
                    "press-upper",
                    "press-lower",
                    "release-lower",
                    "release-upper",
                ][i];
                slider(ui, id, &mut self.rule.levels[i], lo, hi, width - 340.);
                if small(ui, tr("Done")).clicked() {
                    self.selected = None;
                }
            });
        }
    }
    fn line(&mut self, ui: &mut Ui, index: usize) {
        let row = &mut self.rule.rows[index];
        let width = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(width, 46.), Sense::hover());
        let dx = (width - 220.) / 4.;
        let x = |i: usize| r.left() + 220. + (i as f32 + 0.5) * dx;
        let point = |i| pos2(x(i), r.center().y);
        let dot = |i| Rect::from_center_size(point(i), vec2(dx - 3., 36.));
        let nearest = |p: Pos2| {
            (0..4)
                .min_by(|&a, &b| (x(a) - p.x).abs().total_cmp(&(x(b) - p.x).abs()))
                .unwrap()
        };
        let mut k = child(ui, rect(r.min, 1., 9., 146., 29.), ("keyboard", index));
        let label = if row.key == 0 {
            tr("Choose key").to_owned()
        } else {
            row.label()
        };
        if let Some((key, mods)) = keyboard::field(&mut k, &label, |k, _| key_name(k) != "?") {
            row.key = key;
            row.mods = mods;
        }
        let mut picker = child(ui, rect(r.min, 150., 9., 34., 29.), ("pick", index));
        let mut binding = row.binding();
        picker
            .menu_button("▼", |ui| {
                ui.set_width(250.);
                keyboard::assignment(ui, &mut binding, |key| key_name(key) != "?");
                if binding != row.binding() {
                    row.key = binding.value as u8;
                    row.mods = binding.mods;
                }
            })
            .response
            .on_hover_text(tr("Choose a key or modifier"));
        let clear = rect(r.min, 184., 9., 26., 28.);
        if *row != Row::default() {
            let del = hit(ui, clear, ("clear", index)).on_hover_text(tr("Clear this action"));
            text(
                ui,
                clear.center(),
                Align2::CENTER_CENTER,
                "×",
                19.,
                if del.hovered() { GREEN } else { SOFT },
            );
            if del.clicked() {
                *row = Row::default();
            }
        }
        let mut hovered = None;
        let pointer = ui.input(|i| i.pointer.interact_pos());
        for i in 0..4 {
            let response = ui.interact(
                dot(i),
                ui.id().with(("stroke", index, i)),
                Sense::click_and_drag(),
            );
            if response.hovered() {
                hovered = Some(i);
            }
            if response.drag_started() {
                self.drag = Some((index, i));
            }
            if response.clicked() {
                row.span(i, i);
            }
            if response.drag_stopped()
                && let Some((idx, start)) = self.drag.take()
                && idx == index
                && let Some(p) = pointer.filter(|p| r.expand(12.).contains(*p))
            {
                row.span(start, nearest(p));
            }
            response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Click to toggle a tap. Drag to another point to hold. Repeat the drag to clear it."));
        }
        let paint = ui.painter();
        paint.line_segment([r.left_bottom(), r.right_bottom()], (1., BG));
        for (i, trigger) in row.points.iter().take(3).enumerate() {
            let active = *trigger == Trigger::Hold;
            paint.line_segment(
                [point(i), point(i + 1)],
                if active { (5., GREEN) } else { (1., EDGE) },
            );
        }
        if let Some((idx, i)) = self.drag
            && idx == index
            && let Some(pos) = pointer
        {
            let end = nearest(pos);
            hovered = Some(end);
            paint.line_segment([point(i), point(end)], (5., INK));
        }
        for i in 0..4 {
            let p = point(i);
            let hot = hovered == Some(i);
            let ring = if hot { GREEN } else { EDGE };
            let active =
                row.points[i] == Trigger::Hold || i > 0 && row.points[i - 1] == Trigger::Hold;
            if row.points[i] == Trigger::Tap {
                paint.circle(p, 9., GREEN, (1., if hot { INK } else { GREEN }));
                paint.circle_filled(p, 3., PANEL);
            } else if active {
                paint.circle(p, 6., GREEN, (1., if hot { INK } else { GREEN }));
            } else {
                paint.circle(p, 10., PANEL, (1., ring));
                paint.line_segment([p - vec2(4., 0.), p + vec2(4., 0.)], (1., ring));
                paint.line_segment([p - vec2(0., 4.), p + vec2(0., 4.)], (1., ring));
            }
        }
    }
    fn preview(&mut self, ui: &mut Ui, max: u8) {
        let mut level = (self.travel.position / TENTH) as u8;
        ui.horizontal(|ui| {
            ui.label(tr("Preview"));
            slider(
                ui,
                "stroke-preview",
                &mut level,
                0,
                max,
                ui.available_width() - 180.,
            );
            if small(ui, tr("Release")).clicked() {
                level = 0;
            }
        });
        let mut actions = vec![];
        self.travel
            .update(&self.rule, u16::from(level) * TENTH, |index, edge| {
                let action = match edge {
                    Edge::Press => tr("Down"),
                    Edge::Release => tr("Up"),
                    Edge::Tap => tr("Tap"),
                };
                actions.push(format!("{}   {action}", self.rule.rows[index].label()));
            });
        if !actions.is_empty() {
            self.last = actions;
        }
        if self.last.is_empty() {
            caption(
                ui,
                tr("Drag the preview slider to test the stroke without sending any keys."),
            );
        } else {
            ui.colored_label(GREEN, self.last.join("    ·    "));
        }
    }
    fn body(&mut self, ui: &mut Ui, model: u16) {
        let max = maximum(model);
        let initial = self.rule.clone();
        ui.horizontal_wrapped(|ui| {
            caption(
                ui,
                tr("Click a point for a tap. Drag between points to hold."),
            );
            if small(ui, tr("Reset depths")).clicked() {
                self.rule.levels = Rule::new(model).levels;
            }
        });
        self.header(ui, max);
        for i in 0..4 {
            self.line(ui, i);
        }
        if initial != self.rule {
            self.travel = Travel::default();
            self.last.clear();
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.drag = None;
        }
        ui.add_space(6.);
        self.preview(ui, max);
    }
}
fn distance(tenths: u8) -> String {
    format!("{:.1} mm", f32::from(tenths) / 10.)
}
pub(super) fn slider(ui: &mut Ui, id: &str, level: &mut u8, lo: u8, hi: u8, w: f32) {
    if lo >= hi {
        ui.label(distance(*level));
        return;
    }
    let width = w.max(96.).min(ui.available_width().max(96.));
    ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        scaled_amount(ui, id, level, lo..=hi, 1, (" mm", 1), true);
    });
}
impl App {
    pub(super) fn edit_strokes(&mut self, ctx: &Context, p: &Product, input: &Input) {
        let mut ed = self.product.depth.take().unwrap();
        let mut save = None;
        let mut cancel = false;
        let saved = existing(&self.library, p, input).is_some();
        let dialog = Modal::new(Id::new(("depth", p.pid, &input.id))).show(ctx, |ui| {
            ui.set_width(620.);
            heading(ui, &format!("{}    ·    {}", tr(if ed.use_pair {depth::stages::TITLE} else {depth::TITLE}), input_caption(&input.label)));
            ScrollArea::vertical().max_height((ctx.content_rect().height() - 150.).max(205.)).show(ui, |ui| {
                if ed.pair.is_some() && depth::available(p,input) {
                    ui.horizontal_wrapped(|ui| {
                        radio_value(ui,&mut ed.use_pair,false,tr(depth::TITLE));
                        radio_value(ui,&mut ed.use_pair,true,tr(depth::stages::TITLE));
                    });
                    ui.separator();
                }
                if ed.use_pair && let Some(pair) = &mut ed.pair {
                    pair.body(ui,p,input);
                } else {
                    ed.body(ui, p.model);
                }
                ui.add_space(8.);
                caption(
                    ui,
                    tr("Local profile only. Choose a game and test the switches in Customize → Local key playback. The keyboard keeps its normal action when playback is off."),
                );
            });
            ui.separator();
            let action = if ed.use_pair && let Some(pair) = &ed.pair {
                depth::Action::Stages(pair.rule.clone())
            } else {
                depth::Action::Keys(ed.rule.clone())
            };
            let mut checked = self.library.products.get(&p.model)
                .and_then(Mappings::from_set).cloned().unwrap_or_default();
            checked.0.insert(input.id.clone(),action.clone());
            let valid = checked.validate(p);
            if let Err(e) = &valid {
                caption(ui, notice(e.to_string()));
            }
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Cancel")).clicked() {
                    cancel = true;
                }
                if saved && command(ui, tr("Remove local action")).clicked() {
                    save = Some(None);
                }
                if primary(ui, tr("SAVE LOCALLY"), valid.is_ok() && self.pending.is_none()) {
                    save = Some(Some(action));
                }
            });
        });
        if let Some(rule) = save {
            let mut next = self.library.clone();
            let set = next.products.entry(p.model).or_default();
            replace(set, &input.id, rule);
            if self.update_library(next) {
                self.product.close_assignment();
                self.reset_assignment_link();
                self.hardware.message = if ed.use_pair {
                    "Analogue assignments saved locally."
                } else {
                    "Dynamic keystroke settings saved locally."
                }
                .into();
                return;
            }
        }
        if !cancel && (!dialog.should_close() || keyboard::listening(ctx)) {
            self.product.depth = Some(ed);
        }
    }
}

#[test]
fn moving_the_preview_does_not_move_the_selected_trigger() {
    let ctx = Context::default();
    let p = &crate::catalog::PRODUCTS[&0x02cf];
    let b = p
        .layout()
        .buttons
        .iter()
        .find(|b| depth::editable(p, b))
        .unwrap();
    let mut editor = Editor::new(p, b, None);
    editor.selected = Some(1);
    let original = editor.rule.levels;
    let mut draw = |events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(780.);
                editor.body(ui, p.model);
            },
        )
    };
    let frame = draw(vec![]);
    // The preview is the last slider in the editor. Exercise its actual hit area.
    let pos = frame
        .shapes
        .iter()
        .rev()
        .find_map(|item| match &item.shape {
            Shape::Rect(r) if r.rect.width() > 300. && r.rect.height() == 6. => {
                Some(r.rect.center())
            }
            _ => None,
        })
        .unwrap();
    draw(vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        draw(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    assert!(editor.travel.position > 0);
    assert_eq!(editor.rule.levels, original);
}
