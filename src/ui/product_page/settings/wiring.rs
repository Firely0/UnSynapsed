//! Keep geometry in the selected profile. A wiring edit never implicitly changes the controller.
use super::*;
use crate::catalog::{
    Control, Value,
    strips::{self, FANS, KEY, Port, Wiring},
};
#[cfg(not(target_os = "macos"))]
mod board;

const PREVIEW_SIZE: f32 = 96.;
const PORT_COLUMN_GAP: f32 = 12.;

// A compact, drawn preview (not a hardware image). The strip follows its
// saved geometry; the fan symbol indicates the number of fans.
fn layout_preview(ui: &mut Ui, port: &Port) {
    let (area, _) = ui.allocate_exact_size(Vec2::splat(PREVIEW_SIZE), Sense::hover());
    let painter = ui.painter();
    let frame = area.shrink(4.);
    painter.rect_filled(frame, 5., Color32::from_gray(30));
    painter.rect_stroke(
        frame,
        5.,
        Stroke::new(1., Color32::from_gray(75)),
        StrokeKind::Inside,
    );
    let rainbow = |i: usize, count: usize| {
        Color32::from(eframe::egui::ecolor::Hsva::new(
            i as f32 / count.max(1) as f32,
            0.8,
            0.95,
            1.,
        ))
    };
    if port.fan {
        let center = frame.center();
        let radius = 31.;
        painter.circle_filled(center, radius + 3., Color32::from_gray(44));
        painter.circle_stroke(center, radius + 5., Stroke::new(1., Color32::from_gray(90)));
        for i in 0..48 {
            let angle = |j: usize| j as f32 * std::f32::consts::TAU / 48.;
            let point = |j| center + vec2(angle(j).cos(), angle(j).sin()) * (radius - 5.);
            painter.line_segment([point(i), point(i + 1)], Stroke::new(5., rainbow(i, 48)));
        }
        painter.circle_filled(center, 16., Color32::from_gray(49));
        for i in 0..5 {
            let a = i as f32 * std::f32::consts::TAU / 5.;
            painter.line_segment(
                [
                    center + vec2(a.cos(), a.sin()) * 5.,
                    center + vec2((a + 0.45).cos(), (a + 0.45).sin()) * 14.,
                ],
                Stroke::new(4., Color32::from_gray(68)),
            );
        }
        painter.circle_filled(center, 6., Color32::from_gray(24));
        if port.lengths.len() > 1 {
            painter.text(
                frame.right_bottom() - vec2(4., 3.),
                Align2::RIGHT_BOTTOM,
                format!("×{}", port.lengths.len()),
                FontId::proportional(11.),
                Color32::WHITE,
            );
        }
    } else {
        let pts = port.points();
        if pts.is_empty() {
            return;
        }
        let mut bounds = Rect::NOTHING;
        for &[x, y] in &pts {
            bounds.extend_with(pos2(x, y));
        }
        let scale = (68. / bounds.width().max(1.))
            .min(68. / bounds.height().max(1.))
            .min(12.);
        let points: Vec<_> = pts
            .iter()
            .map(|&[x, y]| frame.center() + (pos2(x, y) - bounds.center()) * scale)
            .collect();
        for (i, pair) in points.windows(2).enumerate() {
            painter.line_segment([pair[0], pair[1]], Stroke::new(6., Color32::from_gray(63)));
            painter.line_segment(
                [pair[0], pair[1]],
                Stroke::new(3., rainbow(i, points.len())),
            );
        }
        for (i, &point) in points.iter().enumerate() {
            painter.circle_filled(point, 1.8, rainbow(i, points.len()));
        }
    }
}

fn rename_icon(ui: &mut Ui) -> Response {
    let (r, response) = ui.allocate_exact_size(vec2(21., 21.), Sense::click());
    let color = if response.hovered() {
        Color32::WHITE
    } else {
        GREEN
    };
    let c = r.center();
    let p = ui.painter();
    p.line_segment(
        [c + vec2(-5., 5.), c + vec2(4., -4.)],
        Stroke::new(3., color),
    );
    p.line_segment(
        [c + vec2(3., -5.), c + vec2(5., -3.)],
        Stroke::new(2., color),
    );
    p.line_segment(
        [c + vec2(-6., 6.), c + vec2(-3., 5.)],
        Stroke::new(1., color),
    );
    response.on_hover_text(tr("Edit port name"))
}

fn divide(port: &mut Port) {
    let Some(last) = port.lengths.last_mut() else {
        return;
    };
    if *last > 1 {
        let size = *last / 2;
        *last -= size;
        port.lengths.push(size);
    }
}
fn straight(port: &mut Port, n: u8) {
    port.fan = false;
    port.lengths = vec![n];
}
fn change_kind(entry: &mut Port, fan: bool, n: u8) {
    if fan != entry.fan {
        if fan {
            entry.fan = true;
            entry.lengths = vec![if FANS.contains(&n) { n } else { 12 }];
        } else {
            straight(entry, n);
        }
    }
}
fn count_field(ui: &mut Ui, fan: bool, value: &mut u8, max: u8) {
    if fan {
        card_combo(ui, "leds", value.to_string())
            .width(62.)
            .wrap_mode(eframe::egui::TextWrapMode::Extend)
            .show_ui(ui, |ui| {
                for n in FANS {
                    ui.add_enabled_ui(n <= max, |ui| {
                        ui.selectable_value(value, n, n.to_string());
                    });
                }
            });
    } else {
        ui.add_sized(
            [70., 24.],
            DragValue::new(value)
                .range(1..=max.max(1))
                .clamp_existing_to_range(false),
        );
    }
}
fn kind_width(ui: &Ui) -> f32 {
    // Leave room for the arrow and padding of the shared card selector.
    let label = text_width(ui, tr("Fan"), 14.).max(text_width(ui, tr("LED Strip"), 14.));
    (label
        + ui.spacing().icon_width
        + ui.spacing().icon_spacing
        + 2. * ui.spacing().button_padding.x
        + 8.)
        .max(104.)
}

fn fields_width(ui: &Ui, entry: &Port) -> f32 {
    let count = text_width(ui, tr("No. of LEDs"), 14.).max(70.);
    let remove = if entry.lengths.len() > 1 {
        text_width(ui, tr("Remove"), 14.) + 28.
    } else {
        0.
    };
    kind_width(ui).max(text_width(ui, tr("Device type"), 14.)) + count + remove + 20.
}

fn layout_fields(ui: &mut Ui, entry: &mut Port, n: u8, limit: u8) {
    let compact = ui.available_width() < fields_width(ui, entry);
    let remove_button = |ui: &mut Ui| {
        let label = tr("Remove");
        if compact {
            let button = small(ui, "×").on_hover_text(label);
            button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
            button.clicked()
        } else {
            small(ui, label).clicked()
        }
    };
    let mut remove = None;
    // Grid reuses the previous frame's column widths. A language or layout
    // change must not position the new Remove button using the old headers.
    Grid::new(("port-layout", Language::current().code(), compact))
        .num_columns(3)
        .spacing(vec2(8., 5.))
        .show(ui, |ui| {
            ui.label(tr("Device type"));
            if compact {
                ui.label(tr("LEDs")).on_hover_text(tr("No. of LEDs"));
            } else {
                ui.label(tr("No. of LEDs"));
            }
            ui.end_row();
            let mut fan = entry.fan;
            card_combo(
                ui,
                "device-type",
                if fan { tr("Fan") } else { tr("LED Strip") },
            )
            .width(kind_width(ui))
            .wrap_mode(eframe::egui::TextWrapMode::Extend)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut fan, false, tr("LED Strip"));
                ui.add_enabled_ui(limit >= FANS[0], |ui| {
                    ui.selectable_value(&mut fan, true, tr("Fan"));
                });
            });
            change_kind(entry, fan, n);
            let count = entry.lengths.len();
            let total = entry.count();
            let max_for = |value: u8| {
                u32::from(limit)
                    .saturating_sub(total.saturating_sub(u32::from(value)))
                    .max(1) as u8
            };
            ui.push_id(0, |ui| {
                let max = max_for(entry.lengths[0]);
                count_field(ui, fan, &mut entry.lengths[0], max);
            });
            if count > 1 && remove_button(ui) {
                remove = Some(0);
            }
            ui.end_row();
            for (i, length) in entry.lengths.iter_mut().enumerate().skip(1) {
                ui.label(format!(
                    "{} {}",
                    if fan { tr("Fan") } else { tr("LED Strip") },
                    i + 1
                ));
                ui.push_id(i, |ui| {
                    let max = max_for(*length);
                    count_field(ui, fan, length, max);
                });
                if remove_button(ui) {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        let freed = entry.lengths.remove(i);
        if !entry.fan {
            let k = i.saturating_sub(1);
            entry.lengths[k] = entry.lengths[k].saturating_add(freed).min(limit);
        }
    }
    ui.horizontal_wrapped(|ui| {
        if entry.fan {
            let room = u32::from(limit).saturating_sub(entry.count());
            let size = *entry.lengths.last().unwrap_or(&12);
            if ui
                .add_enabled(
                    room >= u32::from(FANS[0]),
                    Button::new(tr("Add fan")).small(),
                )
                .clicked()
            {
                entry.lengths.push(if room >= u32::from(size) {
                    size
                } else {
                    FANS[0]
                });
            }
        } else if ui
            .add_enabled(
                entry.lengths.len() < 4 && entry.lengths.last().is_some_and(|v| *v > 1),
                Button::new(tr("Add 90° bend")).small(),
            )
            .clicked()
        {
            divide(entry);
        }
        if !entry.fan && entry.lengths.len() > 1 && small(ui, tr("Straight strip")).clicked() {
            let total = entry.count().clamp(1, u32::from(limit)) as u8;
            straight(entry, total);
        }
    });
}
fn edit_port(ui: &mut Ui, entry: &mut Port, n: u8, limit: u8) {
    // The first count belongs to the first fan/strip, like every later row.
    // The derived total is the only value eligible to stage for hardware.
    if entry.lengths.is_empty() {
        straight(entry, n);
    }
    // Account for the actual horizontal gap as well as the preview.
    // Stack on narrower cards so the editor cannot widen its column.
    let fields = ui.available_width() - PREVIEW_SIZE - ui.spacing().item_spacing.x;
    if fields >= fields_width(ui, entry).max(300.) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(fields);
                layout_fields(ui, entry, n, limit);
            });
            layout_preview(ui, entry);
        });
    } else {
        layout_fields(ui, entry, n, limit);
        ui.vertical_centered(|ui| layout_preview(ui, entry));
    }
}

fn staged_count(
    pid: u16,
    live: strips::Ports,
    draft: strips::Ports,
    i: usize,
    count: u32,
) -> Option<strips::Ports> {
    let (_, rows, limit) = strips::spec(pid)?;
    if i >= usize::from(rows)
        || live.physical != draft.physical
        || live.physical[i] == 0
        || count == 0
        || count > u32::from(limit)
        || live.limits(pid).is_err()
    {
        return None;
    }
    let mut proposed = draft;
    proposed.configured[i] = count as u8;
    proposed.limits(pid).ok()?;
    Some(proposed)
}

impl App {
    pub(super) fn port_card(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        if !argb_port_editor(p) {
            return;
        }
        let Some((_, rows, limit)) = strips::spec(p.pid) else {
            return;
        };
        let online = self.hardware.connected.contains(&p.pid) && !self.catalog_preview(p.pid);
        let row = self
            .hardware
            .readings
            .iter()
            .find(|(c, _, _)| *c == Control::Ports)
            .filter(|_| online && self.hardware.selected == Some(p.pid));
        let pair = match row {
            Some((_, Ok(Value::Ports(live)), Some(Value::Ports(draft))))
                if live.limits(p.pid).is_ok() && live.physical == draft.physical =>
            {
                Some((*live, *draft))
            }
            _ => None,
        };
        let ports = pair.map(|(live, _)| live);
        let reading = self.hardware.pending_read(p.pid);
        let idle = !reading && self.pending.is_none() && self.confirmation.is_none();
        let ready = pair.is_some() && idle;
        // A gesture may span two frames. Replacing a controller or its
        // detected strips must invalidate both the layout and count editors.
        let id = ui.id().with((
            "wiring",
            self.card_scope(p),
            ports.map(|live| (live.physical, live.configured)),
        ));
        let detected = ports.is_some_and(|p| p.total() > 0);
        if !detected {
            if ports.is_some() {
                caption(ui, tr("No connected LED ports detected."));
            } else {
                if let Some((_, Err(e), _)) = row {
                    caption(ui, notice(e));
                } else if let Some((_, Ok(Value::Ports(live)), _)) = row
                    && let Err(e) = live.limits(p.pid)
                {
                    caption(ui, notice(e.to_string()));
                }
                caption(
                    ui,
                    tr("Read the controller to see connected strips and their LED counts."),
                );
            }
            // Failed live reads offer a retry instead of local placeholder cards.
            if online
                && self.hardware.selected == Some(p.pid)
                && ui
                    .push_id((id, "ports-retry"), |ui| {
                        primary(ui, tr("Read controls"), idle)
                    })
                    .inner
            {
                self.send(Job::Inspect(p.pid));
            }
            if online && ports.is_none() {
                return;
            }
        }
        let mut layout = match form.get(KEY) {
            Some(Preference::Wiring(v)) if v.validate(p.pid).is_ok() => (**v).clone(),
            _ => Wiring::default(),
        };
        let connected = |i| ports.is_none_or(|v| v.length(i) > 0);
        let mut request = None;
        let mut open_studio = false;
        let mut render = |app: &mut App, ui: &mut Ui, indices: &[usize]| {
            for &i in indices {
                if i >= usize::from(rows) || !connected(i) {
                    continue;
                }
                ui.push_id(("port-card", i), |ui| {
                    compact_card(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.;
                        let title = trf!("Port {0}", i + 1);
                        let title = if ports.is_some() { title } else { trf!("Local only · {0}", title) };
                        let n = ports.map(|v| v.length(i) as u8)
                            .unwrap_or_else(|| (layout.0[i].count() as u8).max(1));
                        let draft_id = id.with(i);
                        ui.push_id((id, i), |ui| {
                            app.local_gesture(ui, p, form, |ui, form| {
                                let invalid = ui.data(|d| d.get_temp::<Port>(draft_id));
                                let had_invalid = invalid.is_some();
                                let mut change = invalid.unwrap_or_else(|| layout.0[i].clone());
                                if change.lengths.is_empty() {
                                    straight(&mut change, n);
                                }
                                let was = change.clone();
                                {
                                    let rename_id = ui.id().with("rename-port");
                                    let mut rename = ui.data(|d| d.get_temp::<bool>(rename_id)).unwrap_or(false);
                                    ui.horizontal_wrapped(|ui| {
                                        heading(ui, &title);
                                        if rename_icon(ui).clicked() {
                                            rename = !rename;
                                        }
                                        if !change.name.is_empty() && !rename {
                                            caption(ui, &change.name);
                                        }
                                    });
                                    if rename {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add(TextEdit::singleline(&mut change.name).char_limit(64).desired_width(160.));
                                            if small(ui, tr("Done")).clicked() {
                                                rename = false;
                                            }
                                        });
                                    }
                                    ui.data_mut(|d| d.insert_temp(rename_id, rename));
                                    edit_port(ui, &mut change, n, limit);
                                }
                                let leds = change.count();
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(tr("Total LED Count"));
                                    ui.label(RichText::new(leds.to_string()).strong());
                                });
                                // Validate a candidate without touching other ports. An invalid
                                // edit stays visible locally and never contaminates the profile.
                                let mut candidate = layout.clone();
                                candidate.0[i] = change.clone();
                                if let Err(err) = candidate.validate(p.pid) {
                                    if !change.fan && change.crosses() {
                                        caption(ui, tr("Shorten the final section so the strip doesn’t cross itself."));
                                    } else if leds > u32::from(limit) {
                                        caption(ui, trf!("Choose at most {0} LEDs for this port.", limit));
                                    } else {
                                        caption(ui, notice(err.to_string()));
                                    }
                                    if small(ui, tr("Revert layout")).clicked() {
                                        ui.data_mut(|d| d.remove::<Port>(draft_id));
                                    } else {
                                        ui.data_mut(|d| d.insert_temp(draft_id, change));
                                    }
                                    return;
                                }
                                ui.data_mut(|d| d.remove::<Port>(draft_id));
                                if (change != was || had_invalid) && candidate != layout {
                                    layout = candidate;
                                    form.set(KEY.into(), Preference::Wiring(Box::new(layout.clone())));
                                }

                            });
                        });
                    });
                });
            }
        };
        let width = ui.available_width();
        let content_width = width.min(1080.);
        ui.vertical_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(120., 110.), Sense::hover());
            self.photos.draw(ui, p.model, r.shrink(6.));
        });
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space((width - content_width) * 0.5);
            ui.vertical(|ui| {
                ui.set_width(content_width);
                let active: Vec<_> = (0..usize::from(rows)).filter(|&i| connected(i)).collect();
                if content_width >= 760. {
                    let w = (content_width - PORT_COLUMN_GAP) * 0.5;
                    for chunk in active.chunks(2) {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = PORT_COLUMN_GAP;
                            for &i in chunk {
                                ui.vertical(|ui| {
                                    ui.set_width(w);
                                    render(self, ui, &[i]);
                                });
                            }
                        });
                    }
                } else {
                    render(self, ui, &active);
                }
            });
        });
        if !detected {
            if crate::catalog::scenes::candidate(p.pid)
                && ui
                    .push_id((id, "local-studio"), |ui| {
                        command(ui, tr("Open Studio")).clicked()
                    })
                    .inner
            {
                self.open_studio(crate::studio::Output::Product(p.model));
            }
            return;
        }
        // The shared editor initializes its per-profile draft first. Stage
        // after it has run so a profile refresh cannot swallow the click.
        let pending = pair.is_some_and(|(live, draft)| live != draft);
        let mut review = |app: &mut App, ui: &mut Ui| {
            let studio = crate::catalog::scenes::candidate(p.pid);
            if studio && ui.available_width() >= 480. {
                ui.horizontal(|ui| {
                    heading(ui, tr("Controller LED counts"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        open_studio |= command(ui, tr("Open Studio")).clicked();
                    });
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    heading(ui, tr("Controller LED counts"));
                    if studio {
                        open_studio |= command(ui, tr("Open Studio")).clicked();
                    }
                });
            }
            if let Some((live, draft)) = pair {
                for i in 0..usize::from(rows) {
                    if !connected(i) {
                        continue;
                    }
                    let n = live.length(i);
                    let leds = if layout.0[i].lengths.is_empty() {
                        u32::from(n)
                    } else {
                        layout.0[i].count()
                    };
                    if live.physical[i] == n && leds == u32::from(n) && draft.length(i) == n {
                        continue;
                    }
                    ui.push_id((id, "count-summary", i), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            // The centered outer layout deliberately has zero
                            // horizontal spacing; restore it inside each row.
                            ui.spacing_mut().item_spacing.x = 12.;
                            overline(ui, &trf!("Port {0}", i + 1));
                            if draft.length(i) != n {
                                caption(ui, trf!("Controller {0} LEDs · Pending {1}", n, draft.length(i)));
                            } else {
                                caption(ui, trf!("Controller · {0} LEDs", n));
                            }
                            if live.physical[i] != n {
                                caption(ui, trf!("{0} detected", live.physical[i]));
                            }
                            if leds != u32::from(draft.length(i)) {
                                let possible = staged_count(p.pid, live, draft, i, leds).is_some();
                                if ui.add_enabled(ready && possible, Button::new(tr("Use layout count")).small())
                                    .on_hover_text(tr("Stage the total for review. The controller is unchanged until you confirm."))
                                    .clicked()
                                {
                                    request = Some((i, leds));
                                }
                                if ready && !possible {
                                    caption(ui, tr("The controller LED limit would be exceeded."));
                                }
                            }
                        });
                        if leds != u32::from(n) {
                            caption(ui, tr("Studio uses a straight strip until the controller count matches this layout."));
                        }
                    });
                }
            }
            if pending || request.is_some() {
                caption(
                    ui,
                    tr("LED count changes are pending. Select Review LED counts below to confirm."),
                );
            } else {
                caption(
                    ui,
                    tr(
                        "Layouts save locally. Review LED counts before writing them to the controller.",
                    ),
                );
            }
            // Keep the editor's widget IDs stable whether it is opened
            // manually or by a layout-count request. No animated first
            // frame can skip initialization of the shared edit buffer.
            let expanded_id = id.with("controller-counts-expanded");
            let forced = pending || request.is_some();
            let mut expanded = forced
                || ui
                    .data(|d| d.get_temp::<bool>(expanded_id))
                    .unwrap_or(false);
            let label = format!(
                "{} {}",
                if expanded { "▾" } else { "▸" },
                tr("Detected ports and manual LED counts")
            );
            if ui.selectable_label(expanded, label).clicked() && !forced {
                expanded = !expanded;
            }
            ui.data_mut(|d| d.insert_temp(expanded_id, expanded));
            if expanded {
                app.product_controls(ui, p.pid, Some(("Customize", "ARGB Port")));
            }
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space((width - content_width) * 0.5);
            ui.vertical(|ui| {
                ui.set_width(content_width);
                ui.push_id((id, "controller-counts"), |ui| {
                    compact_card(ui, |ui| review(self, ui));
                });
            });
        });
        if let Some((i, count)) = request
            && ready
            && self.pending.is_none()
            && self.confirmation.is_none()
            && let Some((_, Ok(Value::Ports(live)), Some(Value::Ports(draft)))) = self
                .hardware
                .readings
                .iter_mut()
                .find(|(c, _, _)| *c == Control::Ports)
            && let Some(next) = staged_count(p.pid, *live, *draft, i, count)
        {
            *draft = next;
            ui.ctx().request_repaint();
        }
        if open_studio {
            self.open_studio(crate::studio::Output::Product(p.model));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_strip_and_fan_choices_fit_the_port_card() {
        let prior = Language::current();
        let ctx = Context::default();
        configure(&ctx);
        for &lang in Language::ALL {
            lang.activate();
            configure_fonts(&ctx);
            for (fan, label) in [(false, tr("LED Strip")), (true, tr("Fan"))] {
                let mut port = Port {
                    fan,
                    lengths: vec![12, 12],
                    ..Default::default()
                };
                // The two-column breakpoint leaves 342 points after padding.
                for width in [342., 350., 460.] {
                    let mut area = Rect::NOTHING;
                    let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        ui.set_width(width);
                        area = Rect::from_min_size(ui.next_widget_position(), vec2(width, 500.));
                        edit_port(ui, &mut port, 24, 80);
                        assert!(
                            ui.min_rect().right() <= area.right() + 1.,
                            "{lang:?} {width} {:?}",
                            ui.min_rect()
                        );
                    });
                    let mut found = false;
                    for item in frame.shapes {
                        if let Shape::Text(t) = item.shape {
                            if t.galley.text() == label {
                                found = true;
                                assert!(!t.galley.elided, "{lang:?} {label} {width}");
                            }
                            assert!(
                                area.expand(1.).contains_rect(t.visual_bounding_rect()),
                                "{lang:?} {width} {} {:?}",
                                t.galley.text(),
                                t.visual_bounding_rect()
                            );
                        }
                    }
                    assert!(found, "{lang:?} {label}");
                    assert_eq!(port.lengths, [12, 12]);
                    assert_eq!(port.fan, fan);
                }
            }
        }
        prior.activate();
    }

    #[test]
    fn port_columns_keep_the_controller_card_edges() {
        for width in [760., 1080.] {
            let ctx = Context::default();
            let mut port = Port {
                fan: true,
                lengths: vec![6, 6, 6],
                ..Default::default()
            };
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.))),
                    ..Default::default()
                },
                |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = PORT_COLUMN_GAP;
                            for i in 0..2 {
                                ui.push_id(i, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width((width - PORT_COLUMN_GAP) * 0.5);
                                        compact_card(ui, |ui| edit_port(ui, &mut port, 18, 80));
                                    });
                                });
                            }
                        });
                        compact_card(ui, |ui| ui.label(tr("Controller LED counts")));
                    });
                },
            );
            let cards: Vec<_> = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Rect(r) if r.fill == PANEL => Some(r.rect),
                    _ => None,
                })
                .collect();
            assert_eq!(cards.len(), 3);
            let (left, right, bottom) = (cards[0], cards[1], cards[2]);
            assert!((left.left() - bottom.left()).abs() < 1.);
            assert!((right.right() - bottom.right()).abs() < 1.);
            assert!((bottom.width() - width).abs() < 1.);
        }
    }

    #[test]
    fn staging_changes_only_the_requested_active_port() {
        let live = strips::Ports {
            physical: [6, 0, 0, 8, 6, 40],
            configured: [0; 6],
        };
        let mut draft = live;
        draft.configured[0] = 12;
        let next = staged_count(strips::USB, live, draft, 3, 12).unwrap();
        assert_eq!(live.configured, [0; 6]);
        assert_eq!(next.configured, [12, 0, 0, 12, 0, 0]);
        assert_eq!(next.physical, live.physical);
        assert!(staged_count(strips::USB, live, draft, 1, 8).is_none());
        assert!(staged_count(strips::USB, live, draft, 3, 81).is_none());
        assert!(staged_count(strips::USB, live, draft, 6, 8).is_none());
        let saturated = strips::Ports {
            physical: [40; 6],
            configured: [0; 6],
        };
        assert!(staged_count(strips::USB, saturated, saturated, 0, 41).is_none());
    }

    #[test]
    fn changes_to_first_fan_and_strip_are_part_of_layout_total() {
        let mut port = Port {
            fan: true,
            lengths: vec![6, 6],
            ..Default::default()
        };
        port.lengths[0] = 8;
        assert_eq!(port.count(), 14);
        assert!(port.validate(80));
        change_kind(&mut port, false, 14);
        assert_eq!(port.lengths, [14]);
        port.lengths[0] = 20;
        assert_eq!(port.count(), 20);
    }

    #[test]
    fn bends_keep_every_led_in_wire_order() {
        let mut a = Port::default();
        straight(&mut a, 40);
        divide(&mut a);
        divide(&mut a);
        divide(&mut a);
        assert_eq!(a.lengths, [20, 10, 5, 5]);
        assert!(a.validate(80));
        assert_eq!(a.points().len(), 40);
    }
}
