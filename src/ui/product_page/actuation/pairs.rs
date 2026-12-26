//! Key pairs are entered on release. Keep partial pairs out of the profile
//! and discard an unfinished change on Escape, tab change or lost focus.
use super::*;
use std::collections::BTreeMap;
use table::priority::{Row, Rule};

/// Both editors use the same activation switch. The native worker and
/// the reviewed software input session implement the condition separately.
pub(in crate::ui) fn gaming_only_option(ui: &mut Ui, value: &mut bool) -> bool {
    ui.scope(|ui| {
        ui.separator();
        let width = ui.available_width();
        let title = tr("Apply only when Gaming Mode is active");
        let label = ui.painter().layout(
            title.to_owned(),
            FontId::proportional(14.),
            INK,
            (width - 54.).max(1.),
        );
        let height = (label.size().y + 16.).max(40.);
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter().galley(
            pos2(r.left() + 10., r.center().y - label.size().y / 2.),
            label,
            INK,
        );
        let area = Rect::from_min_size(pos2(r.right() - 42., r.center().y - 13.), vec2(32., 26.));
        field_switch(&mut child(ui, area, "snap-tap-gaming-only"), value, "")
            .on_hover_text(title)
            .changed()
    })
    .inner
}

/// Shared header for Gaming Mode and both Snap Tap editors.
/// Help is drawn at the outer card corner by the card owner.
pub(in crate::ui) fn card_header(
    ui: &mut Ui,
    title: &str,
    enabled: &mut bool,
    editable: bool,
) -> Response {
    card_header_disclosed(
        ui,
        title,
        enabled,
        editable,
        crate::ui::style::FeatureDisclosure::NATIVE,
    )
}

pub(in crate::ui) fn card_header_disclosed(
    ui: &mut Ui,
    title: &str,
    enabled: &mut bool,
    editable: bool,
    disclosure: crate::ui::style::FeatureDisclosure,
) -> Response {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 7.;
        ui.label(
            RichText::new(crate::i18n::uppercase(tr(title)))
                .size(15.)
                .color(GREEN),
        );
        let response = ui
            .add_enabled_ui(editable, |ui| {
                field_switch(ui, enabled, "").on_hover_text(tr(title))
            })
            .inner;
        disclosure.show(ui);
        response
    })
    .inner
}

fn remove_pair(ui: &mut Ui) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(26., 26.), Sense::click());
    let c = if response.hovered() { INK } else { SOFT };
    let center = rect.center();
    let painter = ui.painter();
    let stroke = Stroke::new(1.4, c);
    painter.line_segment([center + vec2(-7., -5.), center + vec2(7., -5.)], stroke);
    painter.line_segment([center + vec2(-3., -8.), center + vec2(3., -8.)], stroke);
    painter.line_segment([center + vec2(-5., -3.), center + vec2(-4., 7.)], stroke);
    painter.line_segment([center + vec2(-4., 7.), center + vec2(4., 7.)], stroke);
    painter.line_segment([center + vec2(4., 7.), center + vec2(5., -3.)], stroke);
    response.on_hover_text(tr("Remove")).clicked() && ui.is_enabled()
}

#[derive(Default)]
pub(in crate::ui) struct Capture {
    row: Option<usize>,
    first: Option<u8>,
    error: Option<&'static str>,
    frame: Option<u64>,
}
impl Capture {
    fn start(&mut self, index: usize, first: Option<u8>) {
        *self = Self {
            row: Some(index),
            first,
            ..Default::default()
        };
    }
    pub fn active(&self) -> bool {
        self.row.is_some()
    }
    pub fn cancel(&mut self) {
        *self = Self::default();
    }
    fn release(&mut self, rule: &mut Rule, id: Option<u8>) {
        let Some(i) = self.row else {
            return;
        };
        let Some(id) = id else {
            self.error = Some("Choose a key on this keyboard.");
            return;
        };
        if self.first == Some(id)
            || rule
                .rows
                .iter()
                .enumerate()
                .any(|(j, r)| i != j && (r.first == id || r.second == id))
        {
            self.error = Some("That key is already in a pair. Choose a different key.");
            return;
        }
        self.error = None;
        let Some(first) = self.first else {
            self.first = Some(id);
            return;
        };
        if i == rule.rows.len() {
            rule.rows.push(Row {
                first,
                second: id,
                mode: 0,
            });
        } else if let Some(pair) = rule.rows.get_mut(i) {
            pair.first = first;
            pair.second = id;
        }
        self.cancel();
    }
    fn events(
        &mut self,
        ui: &mut Ui,
        rule: &mut Rule,
        keys: &BTreeMap<u8, &str>,
        map: &impl Fn(u8) -> Option<u8>,
    ) {
        let frame = ui.ctx().cumulative_frame_nr();
        if self.frame.is_some_and(|n| frame > n + 1) || !ui.is_enabled() || !ui.input(|i| i.focused)
        {
            self.cancel();
        }
        self.frame = Some(frame);
        if !self.active() {
            return;
        }
        ui.input_mut(|input| {
            input.events.retain(|event| {
                if !self.active() {
                    return true;
                }
                match event {
                    Event::Key {
                        key: Key::Escape, ..
                    } => {
                        self.cancel();
                        false
                    }
                    Event::Key {
                        key,
                        physical_key,
                        pressed,
                        repeat,
                        ..
                    } => {
                        if !pressed && !repeat {
                            let id = crate::recorder::usage(physical_key.unwrap_or(*key))
                                .and_then(map)
                                .filter(|v| keys.contains_key(v));
                            self.release(rule, id);
                        }
                        false
                    }
                    Event::Text(_) => false,
                    _ => true,
                }
            });
        });
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rule: &mut Rule,
        keys: &BTreeMap<u8, &str>,
        modes: &[&str],
        limit: usize,
        map: impl Fn(u8) -> Option<u8>,
    ) {
        self.events(ui, rule, keys, &map);
        let mut remove = None;
        let mut manual = None;
        let mut cancel = false;
        ui.add_space(4.);
        ui.separator();
        let title = tr("Key pairs");
        let add = tr("+ Add pair");
        let available = ui.available_width().max(1.);
        let button_width = (text_width(ui, add, 14.) + 24.).max(108.).min(available);
        let allowed = ui.is_enabled() && !self.active() && rule.rows.len() < limit;
        let color = if allowed { GREEN } else { SOFT };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(title).size(14.).color(INK));
            let gap = ui.available_width() - button_width;
            if gap > 0. {
                ui.add_space(gap);
            }
            let response = ui.add_enabled(
                allowed,
                Button::new(RichText::new(add).size(14.).color(color))
                    .min_size(vec2(button_width, 32.))
                    .stroke(Stroke::new(1., color))
                    .corner_radius(5)
                    .wrap(),
            );
            if response.clicked() {
                self.start(rule.rows.len(), None);
            }
        });
        ui.add_space(8.);
        let count = rule.rows.len();
        let pending = self.row == Some(count);
        for i in 0..count + if pending { 1 } else { 0 } {
            let mut draft = Row {
                first: 0,
                second: 0,
                mode: 0,
            };
            let is_new = i == count;
            let row = if is_new {
                &mut draft
            } else {
                &mut rule.rows[i]
            };
            let recording = self.row == Some(i);
            ui.push_id(("pair", i), |ui| {
                Frame::new()
                    .fill(Color32::from_gray(41))
                    .corner_radius(5)
                    .stroke(if recording {
                        Stroke::new(1., GREEN)
                    } else {
                        Stroke::NONE
                    })
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if recording {
                                    crate::i18n::trf!(
                                        "Pair {0} · Recording",
                                        format!("{:02}", i + 1)
                                    )
                                } else {
                                    crate::i18n::trf!("Pair {0}", format!("{:02}", i + 1))
                                })
                                .size(12.)
                                .color(if recording {
                                    GREEN
                                } else {
                                    SOFT
                                }),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if recording {
                                    if ui
                                        .button("×")
                                        .on_hover_text(tr("Cancel recording"))
                                        .clicked()
                                    {
                                        cancel = true;
                                    }
                                } else if remove_pair(ui) {
                                    remove = Some(i);
                                }
                            });
                        });
                        ui.add_space(6.);
                        let width = ui.available_width();
                        let (r, _) = ui.allocate_exact_size(vec2(width, 56.), Sense::hover());
                        let gap = 38_f32.min(width * 0.2);
                        let w = ((width - gap) / 2.).max(1.);
                        let editing = self.row == Some(i);
                        for (j, k) in [row.first, row.second].into_iter().enumerate() {
                            let key_rect = Rect::from_min_size(
                                r.min + vec2(j as f32 * (w + gap), 0.),
                                vec2(w, 56.),
                            );
                            let response = hit(ui, key_rect, ("key", j));
                            let active = editing && (self.first.is_some() == (j == 1));
                            ui.painter()
                                .rect_filled(key_rect, 5, Color32::from_gray(53));
                            border(
                                ui,
                                key_rect,
                                5,
                                if active {
                                    GREEN
                                } else if response.hovered() {
                                    SOFT
                                } else {
                                    EDGE
                                },
                            );
                            let shown = if editing {
                                if j == 0 { self.first } else { None }
                            } else {
                                Some(k)
                            };
                            let name = if active {
                                tr("Press a key").to_owned()
                            } else {
                                input_caption(
                                    shown.and_then(|id| keys.get(&id).copied()).unwrap_or("—"),
                                )
                            };
                            fit_label(
                                ui,
                                key_rect.shrink(6.),
                                Align::Center,
                                &name,
                                if active { 14. } else { 18. },
                                if active { GREEN } else { INK },
                            );
                            if !self.active()
                                && ui.is_enabled()
                                && response
                                    .on_hover_text(tr("Press a new key for this position"))
                                    .clicked()
                            {
                                self.start(i, if j == 0 { None } else { Some(row.first) });
                            }
                        }
                        let c = r.center();
                        for y in [-4., 4.] {
                            line(ui, c + vec2(-8., y), c + vec2(8., y), SOFT);
                        }
                        line(ui, c + vec2(8., -4.), c + vec2(4., -8.), SOFT);
                        line(ui, c + vec2(8., -4.), c + vec2(4., 0.), SOFT);
                        line(ui, c + vec2(-8., 4.), c + vec2(-4., 0.), SOFT);
                        line(ui, c + vec2(-8., 4.), c + vec2(-4., 8.), SOFT);
                        if recording {
                            ui.add_space(8.);
                            ui.horizontal_wrapped(|ui| {
                                let room = ui.available_width();
                                let cancel_width = text_width(ui, tr("Cancel"), 14.)
                                    + 2. * ui.spacing().button_padding.x
                                    + ui.spacing().item_spacing.x
                                    + 4.;
                                let picker_width = text_width(ui, tr("Select key"), 14.)
                                    + ui.spacing().icon_width
                                    + ui.spacing().item_spacing.x
                                    + 2. * ui.spacing().button_padding.x;
                                let width = (room - cancel_width).max(picker_width).min(room);
                                ComboBox::from_id_salt("choose-pair-key")
                                    .width(width)
                                    .selected_text(tr("Select key"))
                                    .show_ui(ui, |ui| {
                                        for (&id, &label) in keys {
                                            if ui
                                                .selectable_label(false, input_caption(label))
                                                .clicked()
                                            {
                                                manual = Some(id);
                                                ui.close();
                                            }
                                        }
                                    });
                                if ui.button(tr("Cancel")).clicked() {
                                    cancel = true;
                                }
                            });
                            if let Some(error) = self.error {
                                caption(ui, notice(error));
                            }
                        } else if modes.len() > 1 && !is_new {
                            ui.add_space(6.);
                            ComboBox::from_id_salt("priority")
                                .width(ui.available_width())
                                .selected_text(tr(modes
                                    .get(usize::from(row.mode))
                                    .copied()
                                    .unwrap_or("Priority")))
                                .show_ui(ui, |ui| {
                                    for (i, &label) in modes.iter().enumerate() {
                                        ui.selectable_value(&mut row.mode, i as u8, tr(label));
                                    }
                                });
                        }
                    });
            });
            ui.add_space(8.);
        }
        if let Some(i) = remove {
            rule.rows.remove(i);
            self.cancel();
            if rule.rows.is_empty() {
                rule.enabled = false;
            }
        }
        if cancel {
            self.cancel();
        } else if let Some(id) = manual {
            self.release(rule, Some(id));
        }
        if self.active() {
            self.frame = Some(ui.ctx().cumulative_frame_nr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn localized_recording_controls_stay_inside_the_card() {
        let language = Language::current();
        let ctx = Context::default();
        configure(&ctx);
        let keys = BTreeMap::from([(31, "Key 14"), (33, "Num 2")]);
        let mut rule = Rule {
            enabled: true,
            rows: vec![Row {
                first: 31,
                second: 33,
                mode: 0,
            }],
        };
        for &lang in Language::ALL {
            lang.activate();
            configure_fonts(&ctx);
            for width in [232., 365.] {
                let mut capture = Capture::default();
                capture.start(1, None);
                let mut bounds = Rect::NOTHING;
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    bounds = ui.max_rect();
                    capture.show(ui, &mut rule, &keys, &[], 3, Some);
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{lang:?} · {width} · {:?}",
                        ui.min_rect()
                    );
                });
                for label in [
                    tr("+ Add pair").to_owned(),
                    tr("Cancel").to_owned(),
                    input_caption("Key 14"),
                    input_caption("Num 2"),
                ] {
                    assert!(frame.shapes.iter().any(|s| {
                        matches!(&s.shape, Shape::Text(t) if t.galley.text() == label
                            && bounds.expand(1.).contains_rect(t.galley.rect.translate(t.pos.to_vec2())))
                    }), "{lang:?} · {width} · {label}");
                }
            }
        }
        language.activate();
    }

    #[test]
    fn capture_waits_for_the_second_release_and_preserves_the_previous_pair() {
        let mut rule = Rule {
            enabled: true,
            rows: vec![Row {
                first: 31,
                second: 33,
                mode: 2,
            }],
        };
        let mut c = Capture::default();
        c.start(1, None);
        c.release(&mut rule, Some(31));
        assert!(c.error.is_some());
        c.release(&mut rule, Some(18));
        c.release(&mut rule, Some(18));
        assert_eq!(rule.rows.len(), 1);
        c.release(&mut rule, Some(32));
        assert_eq!(
            rule.rows[1],
            Row {
                first: 18,
                second: 32,
                mode: 0
            }
        );
        c.start(0, None);
        c.release(&mut rule, Some(12));
        c.cancel();
        assert_eq!(
            rule.rows[0],
            Row {
                first: 31,
                second: 33,
                mode: 2
            }
        );
        c.start(0, Some(31));
        c.release(&mut rule, Some(34));
        assert_eq!(
            rule.rows[0],
            Row {
                first: 31,
                second: 34,
                mode: 2
            }
        );
    }
}
