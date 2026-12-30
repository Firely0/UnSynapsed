//! Controller and joystick actions share the normal assignment rail. The
//! draggable four-point graph, sensor range and preview use one evaluator.
use super::*;
use crate::game_keys::{
    depth::{Action, Mappings},
    pad::{self, Control, Curve, Destination, Direction, Mapping, PRESETS, Point, Port},
};
use std::collections::BTreeMap;

pub(in crate::ui) struct Editor {
    pub port: Port,
    selected: Option<Destination>,
    curve: Curve,
    preset: usize,
    point: Option<usize>,
    tracking: bool,
    threshold: u8,
    preview: u8,
    axes: bool,
}
fn mappings<'a>(lib: &'a Library, p: &Product) -> Option<&'a Mappings> {
    let set = lib.products.get(&p.model)?;
    Mappings::get(set.preferences.get(&set.selected)?)
}
fn assigned(lib: &Library, p: &Product, b: &Input) -> Option<Mapping> {
    mappings(lib, p)?.0.get(&b.id)?.mapping()
}
pub(super) fn saved(lib: &Library, p: &Product, b: &Input) -> Option<Editor> {
    let existing = assigned(lib, p, b)?;
    Some(Editor::new(existing.target.port(), lib, p, b))
}

impl Editor {
    pub(super) fn new(port: Port, lib: &Library, p: &Product, b: &Input) -> Self {
        let loaded = assigned(lib, p, b)
            .filter(|m| m.target.port() == port)
            .map(|m| {
                if m.uses_legacy_button_curve(p.model) {
                    Mapping::new(p.model, m.target)
                } else {
                    m
                }
            });
        let curve = loaded.map_or_else(|| Curve::preset(p.model, 0), |m| m.curve);
        let selected = loaded.map(|m| m.target);
        let point = || {
            let s = lib.products.get(&p.model)?;
            s.preferences
                .get(&s.selected)?
                .values()
                .find_map(|v| match v {
                    crate::product::Preference::Actuation(t) => t.keys.get(&b.id)?.point,
                    _ => None,
                })
        };
        Self {
            port,
            selected,
            curve,
            preset: curve.index(p.model),
            point: None,
            tracking: false,
            threshold: loaded
                .map(|m| m.threshold)
                .or_else(point)
                .unwrap_or_else(|| crate::catalog::onboard::actuation::standard(p.model)),
            preview: 0,
            axes: matches!(selected, Some(Destination::Axis(_))),
        }
    }
    pub(super) fn selected(c: Control, lib: &Library, p: &Product, b: &Input) -> Self {
        let mut editor = Self::new(Port::Controller, lib, p, b);
        editor.selected = Some(Destination::Controller(c));
        editor
    }

    fn rule(&self) -> Option<Mapping> {
        Some(Mapping {
            target: self.selected?,
            curve: self.curve,
            threshold: self.threshold,
        })
    }
    fn choose(&mut self, ui: &mut Ui, lib: &Library, p: &Product, b: &Input) {
        let used = mappings(lib, p)
            .into_iter()
            .flat_map(|m| &m.0)
            .filter(|(id, _)| **id != b.id)
            .flat_map(|(key, rule)| rule.targets().map(move |t| (t, key)))
            .collect::<BTreeMap<_, _>>();
        overline(ui, tr(self.port.title()));
        if self.port == Port::Joystick {
            let old = self.axes;
            ui.horizontal(|ui| {
                radio_value(ui, &mut self.axes, false, tr("Button"));
                radio_value(ui, &mut self.axes, true, tr("Direction"));
            });
            if self.axes != old {
                self.selected = None;
                self.preview = 0;
            }
        }
        let title = if self.port == Port::Controller {
            tr("Select controller action")
        } else if self.axes {
            tr("Select direction")
        } else {
            tr("Select button")
        };
        let label = self
            .selected
            .map(|d| notice(d.name()))
            .unwrap_or_else(|| title.into());
        ComboBox::from_id_salt(("controller-pick", self.port.title()))
            .selected_text(&label)
            .width(ui.available_width())
            .height(310.)
            .show_ui(ui, |ui| {
                let mut choice = |ui: &mut Ui, d: Destination| {
                    let disabled = used.get(&d);
                    let response = ui
                        .add_enabled_ui(disabled.is_none(), |ui| {
                            ui.selectable_label(Some(d) == self.selected, notice(d.name()))
                        })
                        .inner;
                    if let Some(key) = disabled {
                        response.on_disabled_hover_text(trf!("Already assigned to {0}", key));
                    } else if response.clicked() {
                        self.selected = Some(d);
                        self.preview = 0;
                        ui.close();
                    }
                };
                match self.port {
                    Port::Controller => {
                        for &c in Control::ALL {
                            if matches!(
                                c,
                                Control::Lu | Control::Ru | Control::A | Control::Up | Control::Ls
                            ) {
                                ui.separator();
                            }
                            choice(ui, Destination::Controller(c));
                        }
                    }
                    Port::Joystick if self.axes => {
                        for &d in Direction::ALL {
                            if matches!(d, Direction::Ne | Direction::Rx1) {
                                ui.separator();
                            }
                            choice(ui, Destination::Axis(d));
                        }
                    }
                    Port::Joystick => {
                        for i in 1..=24 {
                            choice(ui, Destination::Button(i));
                        }
                    }
                }
            })
            .response
            .on_hover_text(label);
    }
    fn sensitivity(&mut self, ui: &mut Ui, model: u16) {
        overline(ui, tr("Analog sensitivity"));
        let prev = self.preset;
        ComboBox::from_id_salt("pad response")
            .selected_text(tr(PRESETS[prev]))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (i, label) in PRESETS.iter().enumerate() {
                    ui.selectable_value(&mut self.preset, i, tr(label));
                }
            });
        if prev != self.preset {
            self.curve = Curve::preset(model, self.preset);
            self.point = None;
        }
        let (lo, hi) = pad::limits(model);
        let width = ui.available_width();
        let (canvas, response) = ui.allocate_exact_size(vec2(width, 146.), Sense::click_and_drag());
        let chart = canvas.shrink2(vec2(9., 10.));
        let xy = |p: Point| {
            pos2(
                chart.left() + chart.width() * f32::from(p.x - lo) / f32::from(hi - lo),
                chart.bottom() - f32::from(p.y) / 255. * chart.height(),
            )
        };
        let pos = response.interact_pointer_pos();
        if response.is_pointer_button_down_on()
            && !self.tracking
            && let Some(cursor) = pos
        {
            self.point = (0..4).min_by(|&i, &j| {
                xy(self.curve.0[i])
                    .distance_sq(cursor)
                    .total_cmp(&xy(self.curve.0[j]).distance_sq(cursor))
            });
            self.tracking = true;
        }
        if !response.is_pointer_button_down_on() {
            self.tracking = false;
        }
        let limits = |curve: &Curve, i: usize| {
            let left = if i == 0 { lo } else { curve.0[i - 1].x };
            let right = if i == 3 { hi } else { curve.0[i + 1].x };
            (left, right)
        };
        if self.tracking
            && response.dragged()
            && let Some(cursor) = pos
            && let Some(i) = self.point
        {
            let (left, right) = limits(&self.curve, i);
            let x = (f32::from(lo) + f32::from(hi - lo) * (cursor.x - chart.left()) / chart.width())
                .round() as u16;
            let y = (255. * (chart.bottom() - cursor.y) / chart.height()).round() as u8;
            self.curve.0[i] = Point {
                x: x.clamp(left, right),
                y,
            };
            self.preset = 4;
        }
        response
            .on_hover_cursor(if self.tracking {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            })
            .on_hover_text(tr("Drag a point to customize its response"));
        let draw = ui.painter();
        draw.rect_filled(canvas, 3, TILE);
        for i in 0..=4 {
            let t = i as f32 / 4.;
            let x = chart.left() + chart.width() * t;
            let y = chart.top() + chart.height() * t;
            line(ui, pos2(x, chart.top()), pos2(x, chart.bottom()), EDGE);
            line(ui, pos2(chart.left(), y), pos2(chart.right(), y), EDGE);
        }
        let points = self.curve.0.map(xy);
        for w in points.windows(2) {
            draw.line_segment([w[0], w[1]], Stroke::new(2., GREEN));
        }
        for (i, dot) in points.into_iter().enumerate() {
            draw.circle_filled(dot, 4., if self.point == Some(i) { INK } else { GREEN });
        }
        let x = u16::from(self.preview) * 1000;
        if x >= lo {
            let dot = xy(Point {
                x,
                y: self.curve.value(x),
            });
            line(ui, pos2(dot.x, chart.bottom()), dot, INK);
            draw.circle_stroke(dot, 6., Stroke::new(1.5, INK));
        }
        ui.horizontal(|ui| {
            caption(ui, format!("{:.1} mm", f32::from(lo) / 10000.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                caption(ui, format!("{:.1} mm", f32::from(hi) / 10000.));
            });
        });
        if let Some(i) = self.point {
            let (left, right) = limits(&self.curve, i);
            let p = &mut self.curve.0[i];
            ui.horizontal(|ui| {
                ui.label(format!("P{}", i + 1));
                let x = ui.add(
                    DragValue::new(&mut p.x)
                        .range(left..=right)
                        .speed(20.)
                        .custom_formatter(|v, _| format!("{:.3}", v / 10000.))
                        .custom_parser(|s| Some((s.parse::<f64>().ok()? * 10000.).round()))
                        .suffix(" mm"),
                );
                let y = ui.add(DragValue::new(&mut p.y).range(0..=255).suffix(" / 255"));
                if x.changed() || y.changed() {
                    self.preset = 4;
                }
            });
        }
        if small(ui, tr("Reset curve")).clicked() {
            self.curve = Curve::preset(model, 0);
            self.preset = 0;
            self.point = None;
        }
    }
    fn body(&mut self, ui: &mut Ui, lib: &Library, p: &Product, b: &Input) {
        self.choose(ui, lib, p, b);
        if pad::digital(p, b) {
            ui.separator();
            caption(
                ui,
                tr(
                    "This input has two positions. Press for full output and release to return to neutral.",
                ),
            );
            caption(
                ui,
                tr("Save starts local playback while UnSynapsed runs. Release the control first."),
            );
            caption(ui, tr(self.port.backend()));
            return;
        }
        let max = crate::catalog::onboard::actuation::maximum(p.model);
        if let Some(target) = self.selected {
            ui.add_space(4.);
            if target.analog() {
                if self.port == Port::Controller {
                    self.sensitivity(ui, p.model);
                }
            } else {
                overline(ui, tr("Actuation point"));
                let min = (pad::limits(p.model).0 / 1000) as u8;
                strokes::slider(
                    ui,
                    &mut self.threshold,
                    min,
                    max,
                    ui.available_width() - 88.,
                );
            }
            ui.separator();
            overline(ui, tr("Preview"));
            strokes::slider(ui, &mut self.preview, 0, max, ui.available_width() - 88.);
            if let Some(rule) = self.rule() {
                let value = rule.value(p.model, u16::from(self.preview) * 1000);
                let label = if !target.analog() {
                    if value > 0 {
                        tr("Pressed").into()
                    } else {
                        tr("Released").into()
                    }
                } else {
                    format!("{value} / 255")
                };
                let (bar, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 4.), Sense::hover());
                ui.painter().rect_filled(bar, 2, EDGE);
                if value != 0 {
                    let mut level = bar;
                    level.set_width(bar.width() * f32::from(value) / 255.);
                    ui.painter().rect_filled(level, 2, GREEN);
                }
                ui.horizontal(|ui| {
                    ui.colored_label(GREEN, label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if small(ui, tr("Release")).clicked() {
                            self.preview = 0;
                        }
                    });
                });
            }
        }
        ui.separator();
        caption(
            ui,
            tr(
                "Test switches and enable playback under Customize → Local key playback. Preview stays in this editor.",
            ),
        );
        caption(ui, tr(self.port.backend()));
    }
}

impl App {
    pub(super) fn pad_editor(
        &mut self,
        ui: &mut Ui,
        footer: &mut Ui,
        p: &Product,
        b: &Input,
        mut editor: Editor,
    ) -> bool {
        let saved = assigned(&self.library, p, b);
        let remove = saved.is_some() && command(ui, tr("Remove local action")).clicked();
        editor.body(ui, &self.library, p, b);
        let rule = editor.rule();
        let result = if pad::digital(p, b) {
            Ok(())
        } else {
            crate::game_keys::depth::original(p, b).map(|_| ())
        }
        .and_then(|_| {
            if let Some(rule) = rule {
                rule.validate(p.model)?;
            }
            Ok(())
        });
        if let Err(e) = &result {
            caption(ui, notice(e.to_string()));
        }
        let valid = (remove || rule.is_some() && result.is_ok()) && self.pending.is_none();
        let mut cancel = false;
        let mut save = false;
        footer.horizontal(|ui| {
            cancel = ui
                .add_sized([84., 26.], Button::new(tr("CANCEL")))
                .clicked();
            save = ui
                .add_enabled(
                    valid,
                    Button::new(RichText::new(tr("SAVE LOCALLY")).color(if valid {
                        BLACK
                    } else {
                        SOFT
                    }))
                    .min_size(vec2(121., 26.))
                    .fill(if valid { GREEN } else { TILE }),
                )
                .clicked();
        });
        self.desk.changes.note(
            &self.product.draft.binding,
            self.product.draft.name.as_deref(),
            rule.is_some() && rule != saved,
            valid,
        );
        if self.desk.changes.requested(save || remove, valid, false) {
            let mut next = self.library.clone();
            let profiles = next.products.entry(p.model).or_default();
            strokes::replace(
                profiles,
                &b.id,
                if remove { None } else { rule.map(Action::Pad) },
            );
            if self.update_library(next) {
                self.desk.changes.saved = true;
                if pad::digital(p, b) {
                    self.saved_local_inputs(p, &[&b.id]);
                    return true;
                }
                self.hardware.message = if remove {
                    "Removed local switch action."
                } else {
                    "Saved to the local profile. Test the switches in Local key playback."
                }
                .into();
                return true;
            }
        }
        self.product.pad = Some(editor);
        cancel
    }
}
