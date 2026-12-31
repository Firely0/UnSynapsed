//! Mainboard profiles contain a drawing only. Never stage a count,
//! color or mode change here, including after a profile import.
use super::*;
use crate::catalog::board_ports::{self as board, Layout as BoardLayout};

/// Each dot is one LED, in header order. Only show a color when the
/// session has read back an independent static color for this header.
fn draw_header(ui: &mut Ui, port: &Port, color: Option<[u8; 3]>) {
    let points = port.points();
    if points.is_empty() {
        return;
    }
    let mut bounds = Rect::NOTHING;
    for &[x, y] in &points {
        bounds.extend_with(pos2(x, y));
    }
    let width = ui.available_width().max(1.);
    let scale = ((width - 20.).max(1.) / bounds.width().max(1.))
        .min(92. / bounds.height().max(1.))
        .min(13.);
    let height = (bounds.height() * scale + 20.).max(36.);
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(area, 5., Color32::from_gray(30));
    let ink = color.map_or(Color32::from_gray(150), |[r, g, b]| {
        Color32::from_rgb(r, g, b)
    });
    let radius = (scale * 0.37).clamp(0.85, 4.);
    for (i, [x, y]) in points.into_iter().enumerate() {
        let point = area.center() + (pos2(x, y) - bounds.center()) * scale;
        painter.circle_filled(point, radius, ink);
        if ink == Color32::BLACK || i == 0 {
            painter.circle_stroke(
                point,
                radius + if i == 0 { 1. } else { 0. },
                Stroke::new(0.8, Color32::LIGHT_GRAY),
            );
        }
    }
    if let Some([r, g, b]) = color {
        caption(
            ui,
            format!("{} · #{r:02X}{g:02X}{b:02X}", tr("Static color")),
        );
    }
}

fn previous_fans(form: &Form, n: u8) -> Option<(u8, usize)> {
    let Preference::Choice(text) = form.get(&key("Customize", "ARGB Port", "LEDs per Fan"))? else {
        return None;
    };
    let count = text.parse::<u8>().ok()?;
    if !board::confirmed(n) || !FANS.contains(&count) || !n.is_multiple_of(count) {
        return None;
    }
    Some((count, usize::from(n / count)))
}

impl App {
    fn board_reading(&self, control: Control) -> Option<Value> {
        let mut rows = self
            .hardware
            .readings
            .iter()
            .filter(|(c, _, _)| *c == control);
        let (_, value, _) = rows.next()?;
        if rows.next().is_some() {
            return None;
        }
        value.as_ref().ok().copied()
    }

    fn board_counts(&self, p: &Product) -> Option<[u8; 2]> {
        if p.pid != board::PID
            || self.hardware.selected != Some(p.pid)
            || !self.hardware.connected.contains(&p.pid)
            || self.catalog_preview(p.pid)
            || self.hardware.pending_read(p.pid)
        {
            return None;
        }
        let Value::BoardLeds(counts) = self.board_reading(Control::BoardLeds)? else {
            return None;
        };
        counts.iter().all(|&n| n <= board::LIMIT).then_some(counts)
    }

    pub(in crate::ui::product_page::settings) fn board_port_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
    ) {
        if p.pid != board::PID || !p.controls.contains(&Control::BoardLeds) {
            return;
        }
        let counts = self.board_counts(p);
        let idle = !self.hardware.pending_read(p.pid)
            && self.pending.is_none()
            && self.confirmation.is_none();
        let read = idle
            && self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid);
        let scope = ui
            .id()
            .with(("mainboard-layout", self.card_scope(p), counts));
        ui.horizontal_wrapped(|ui| {
            heading(ui, tr("ARGB Port"));
            if ui
                .push_id(scope, |ui| primary(ui, tr("Read controls"), read))
                .inner
            {
                self.send(Job::Inspect(p.pid));
            }
        });
        let Some(counts) = counts.filter(|_| !self.hardware.pending_read(p.pid)) else {
            caption(ui, tr("Read the mainboard to check configured LED counts."));
            return;
        };
        caption(
            ui,
            tr(
                "Layouts save locally. Match the mainboard LED count for each header. Change static color in Lighting.",
            ),
        );
        let mut layout = match form.get(board::KEY) {
            Some(Preference::BoardLayout(layout)) if layout.valid(p.model) => (**layout).clone(),
            _ => BoardLayout::default(),
        };
        for (i, n) in counts.into_iter().enumerate() {
            ui.add_space(10.);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                heading(ui, &format!("ARGB {}", i + 1));
                if board::confirmed(n) {
                    caption(ui, trf!("Controller · {0} LEDs", n));
                }
            });
            if !board::confirmed(n) {
                caption(ui, tr("ARGB header unavailable or LED count ambiguous"));
                continue;
            }
            let saved = &layout.0[i];
            let draft_id = scope.with((i, &saved.name, saved.fan, &saved.lengths));
            let initial = layout.matching(i, n).cloned().unwrap_or_else(|| Port {
                name: saved.name.clone(),
                lengths: vec![n],
                ..Port::default()
            });
            if !saved.lengths.is_empty() && initial != *saved {
                caption(
                    ui,
                    trf!(
                        "The saved layout has {0} LEDs. Save a new layout to replace it.",
                        saved.count()
                    ),
                );
            }
            let mut changed = ui
                .data(|d| d.get_temp::<Port>(draft_id))
                .unwrap_or_else(|| initial.clone());
            let color = match self.board_reading(Control::BoardColor(board::ZONES[i])) {
                Some(Value::BoardColor(rgb)) => Some(rgb),
                _ => None,
            };
            ui.push_id(draft_id, |ui| {
                ui.add(
                    TextEdit::singleline(&mut changed.name)
                        .char_limit(64)
                        .hint_text(tr("Edit port name"))
                        .desired_width(180.),
                );
                layout_fields(ui, &mut changed, n, n);
                if let Some((count, fans)) = previous_fans(form, n)
                    && small(ui, format!("{} · {count} × {fans}", tr("LEDs per Fan"))).clicked()
                {
                    changed.fan = true;
                    changed.lengths = vec![count; fans];
                }
                caption(
                    ui,
                    format!("{} · {} / {n}", tr("Total LED Count"), changed.count()),
                );
                let mut candidate = layout.clone();
                candidate.0[i] = changed.clone();
                let valid = candidate.valid(p.model) && candidate.matching(i, n).is_some();
                if valid {
                    draw_header(ui, &changed, color);
                } else if !changed.fan && changed.crosses() {
                    caption(
                        ui,
                        tr("Shorten the final section so the strip doesn’t cross itself."),
                    );
                } else {
                    caption(ui, tr("Check the ARGB layout"));
                }
                let mut reset = false;
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, tr("Save locally"), idle && valid && candidate != layout) {
                        let before = form.draft.clone();
                        form.set(
                            board::KEY.into(),
                            Preference::BoardLayout(Box::new(candidate.clone())),
                        );
                        if self.save_completed_preferences(p, form, &[board::KEY.into()]) {
                            layout = candidate;
                            reset = true;
                        } else {
                            form.draft = before;
                        }
                    }
                    if changed != initial && small(ui, tr("Revert layout")).clicked() {
                        reset = true;
                    }
                });
                if reset || changed == initial {
                    ui.data_mut(|d| d.remove::<Port>(draft_id));
                } else {
                    ui.data_mut(|d| d.insert_temp(draft_id, changed));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connect(app: &mut App, counts: [u8; 2]) {
        let pid = board::PID;
        app.product.select(&PRODUCTS[&pid]);
        app.hardware.selected = Some(pid);
        app.hardware.connected = vec![pid];
        app.hardware.received(
            pid,
            Ok(vec![
                (Control::BoardLeds, Ok(Value::BoardLeds(counts))),
                (Control::BoardColor(2), Ok(Value::BoardColor([33, 60, 128]))),
                (Control::BoardColor(3), Err("not static".into())),
            ]),
        );
    }

    #[test]
    fn only_current_board_counts_enable_the_editor_and_a_legacy_fan_count_must_fit() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&board::PID];
        connect(&mut app, [24, 80]);
        assert_eq!(app.board_counts(p), Some([24, 80]));
        assert_eq!(app.board_counts(&PRODUCTS[&strips::USB]), None);
        app.hardware.connected.clear();
        assert!(app.board_counts(p).is_none());
        connect(&mut app, [24, 81]);
        assert!(app.board_counts(p).is_none());
        connect(&mut app, [24, 80]);
        app.hardware.readings.push(app.hardware.readings[0].clone());
        assert!(app.board_counts(p).is_none());
        app.hardware
            .readings
            .retain(|(c, _, _)| *c != Control::BoardLeds);
        let cards = groups(&app, p, "Customize");
        let ports: Vec<_> = cards.iter().filter(|g| g.name == "ARGB Port").collect();
        assert_eq!(ports.len(), 1);
        assert_eq!(ports[0].hardware, Some("ARGB Port"));
        assert!(ports[0].fields.is_empty() && ports[0].model_fields.is_empty());
        let mut form = Form::default();
        let previous = key("Customize", "ARGB Port", "LEDs per Fan");
        form.saved
            .insert(previous.clone(), Preference::Choice("12".into()));
        assert_eq!(previous_fans(&form, 24), Some((12, 2)));
        assert_eq!(previous_fans(&form, 25), None);
        form.saved
            .insert(previous.clone(), Preference::Choice("6".into()));
        assert_eq!(previous_fans(&form, 30), None);
        form.saved.insert(previous, Preference::Choice("0".into()));
        assert_eq!(previous_fans(&form, 24), None);
    }

    #[test]
    fn board_profile_previews_only_confirmed_headers_without_staging_controller_writes() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&board::PID];
        let mut form = Form::default();
        let plan = BoardLayout([
            Port {
                name: "Front".into(),
                fan: true,
                lengths: vec![12, 12],
            },
            Port {
                lengths: vec![12, 16],
                ..Port::default()
            },
        ]);
        form.saved.insert(
            board::KEY.into(),
            Preference::BoardLayout(Box::new(plan.clone())),
        );
        let saved = form.saved.clone();
        let previous = Language::current();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            for (counts, visible) in [([24, 80], 2), ([30, 0], 0), ([24, 0], 1)] {
                connect(&mut app, counts);
                let readings = app.hardware.readings.clone();
                let output = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(430., 2600.))),
                        ..Default::default()
                    },
                    |ui| app.board_port_card(ui, p, &mut form),
                );
                let labels = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let count = |s: &str| labels.iter().filter(|&&text| text == s).count();
                assert_eq!(count(tr("Save locally")), visible, "{lang:?} {labels:?}");
                assert_eq!(
                    count(tr("ARGB header unavailable or LED count ambiguous")),
                    2 - visible
                );
                assert_eq!(
                    count(&trf!(
                        "The saved layout has {0} LEDs. Save a new layout to replace it.",
                        28
                    )),
                    usize::from(visible == 2)
                );
                assert_eq!(labels.iter().any(|s| s.contains("#213C80")), visible != 0);
                for action in ["Review LED counts", "Use layout count", "Open Studio"] {
                    assert_eq!(count(tr(action)), 0);
                }
                assert_eq!(app.hardware.readings, readings);
                assert!(app.pending.is_none() && app.confirmation.is_none());
                assert_eq!(form.saved, saved);
                assert!(form.draft.is_empty());
            }
        }
        previous.activate();
    }
}
