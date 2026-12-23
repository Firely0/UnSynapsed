use super::*;
use crate::catalog::oled::stats::{Date, Field, Layout as Slides, Program, Source, Values};

#[derive(Default)]
pub(super) struct Panel {
    layout: Slides,
    target: usize,
    asked: bool,
    sample: Option<Source>,
    error: String,
}
#[derive(Clone, Copy)]
struct Token {
    origin: Option<usize>,
    field: Field,
}
impl Panel {
    pub(super) fn end_preview(&mut self) {
        self.sample = None;
        self.asked = false;
        self.error.clear();
    }
    fn pick(&mut self, at: usize, token: Token) {
        let flat = self.layout.pages.as_flattened_mut();
        if let Some(other) = token.origin {
            flat.swap(at, other);
        } else {
            flat[at] = token.field;
        }
        self.target = (at + 1) % 6;
    }

    fn slides(&mut self, ui: &mut Ui, pid: u16) {
        let previous = self.layout;
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Reset to default")).clicked() {
                self.layout = Slides::default();
            }
            if command(ui, tr("Basic layout"))
                .on_hover_text(tr("CPU, memory and time"))
                .clicked()
            {
                self.layout = Slides::basic();
            }
        });
        caption(
            ui,
            tr(
                "Drag a reading to a slide or click a slot and choose a reading. Drag between slots to swap.",
            ),
        );
        let mut change = None;
        ui.horizontal_wrapped(|ui| {
            for field in Field::ALL.into_iter().filter(|f| f.allowed(pid)) {
                let token = Token {
                    origin: None,
                    field,
                };
                let r = ui.add(Button::new(field.name()).sense(Sense::click_and_drag()));
                r.dnd_set_drag_payload(token);
                if r.clicked() {
                    change = Some((self.target, token));
                }
            }
        });
        let w = ((ui.available_width() - 36.) / 3.).clamp(177., 274.);
        ui.horizontal_wrapped(|ui| {
            for (i, row) in self.layout.pages.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.label(trf!("Slide {0}", i + 1));
                    ui.horizontal(|ui| {
                        for (j, &field) in row.iter().enumerate() {
                            let id = i * 2 + j;
                            let r = ui.add_sized(
                                [(w - ui.spacing().item_spacing.x) / 2., 54.],
                                Button::selectable(self.target == id, field.name())
                                    .sense(Sense::click_and_drag())
                                    .wrap(),
                            );
                            r.dnd_set_drag_payload(Token {
                                origin: Some(id),
                                field,
                            });
                            if r.clicked() {
                                self.target = id;
                            }
                            if r.dnd_hover_payload::<Token>().is_some() {
                                ui.painter().rect_stroke(
                                    r.rect,
                                    3,
                                    Stroke::new(1.4, GREEN),
                                    StrokeKind::Inside,
                                );
                            }
                            if let Some(v) = r.dnd_release_payload::<Token>() {
                                change = Some((id, *v));
                            }
                        }
                    });
                });
            }
        });
        if let Some((at, token)) = change {
            self.pick(at, token);
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Slide interval"));
            for n in [3, 5, 10] {
                ui.selectable_value(&mut self.layout.seconds, n, trf!("{0} sec", n));
            }
            ui.separator();
            ui.label(tr("Temperature"));
            ui.selectable_value(&mut self.layout.fahrenheit, false, "°C");
            ui.selectable_value(&mut self.layout.fahrenheit, true, "°F");
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Date"));
            for (kind, text) in [
                (Date::Month, "mm/dd/yyyy"),
                (Date::Day, "dd/mm/yyyy"),
                (Date::Year, "yyyy/mm/dd"),
            ] {
                ui.selectable_value(&mut self.layout.day, kind, tr(text));
            }
            ui.separator();
            ui.label(tr("Time"));
            ui.selectable_value(&mut self.layout.full_day, false, tr("12h"));
            ui.selectable_value(&mut self.layout.full_day, true, tr("24h"));
        });
        if self.layout != previous {
            self.sample = None;
            self.error.clear();
        }
        if cfg!(windows) && self.layout.contains(Field::Temperature) {
            caption(
                ui,
                tr("CPU temperature needs the local LibreHardwareMonitor sensor service."),
            );
        }
    }

    fn preview(&mut self, ui: &mut Ui, pid: u16) -> bool {
        let label = if self.sample.is_some() {
            tr("End preview")
        } else {
            tr("Preview live readings")
        };
        if command(ui, label).clicked() {
            self.error.clear();
            if self.sample.is_some() {
                self.sample = None;
            } else {
                match self
                    .layout
                    .check(pid)
                    .and_then(|()| Source::new(self.layout))
                {
                    Ok(s) => self.sample = Some(s),
                    Err(e) => self.error = e.to_string(),
                }
            }
        }
        if !self.error.is_empty() {
            caption(ui, &self.error);
        }
        let Some(s) = self.sample.as_ref() else {
            return false;
        };
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        match s.read().and_then(|v| Ok((v, crate::daytime::local()?))) {
            Err(e) => {
                caption(ui, notice(e.to_string()));
                false
            }
            Ok((values, clock)) => self.show_values(ui, values, clock),
        }
    }
    fn show_values(&self, ui: &mut Ui, v: Values, t: [i32; 7]) -> bool {
        let mut missing = Vec::new();
        let mut rows = Vec::new();
        for (i, row) in self.layout.pages.iter().enumerate() {
            if row == &[Field::Blank; 2] {
                continue;
            }
            let mut cells = Vec::new();
            for &f in row {
                if f == Field::Blank {
                    continue;
                }
                let data = self.layout.text(f, v, t).unwrap_or_else(|| {
                    if !missing.contains(&f.name()) {
                        missing.push(f.name());
                    }
                    tr("Unavailable").into()
                });
                cells.push(format!("{}   {data}", f.name()));
            }
            rows.push(trf!(
                "Slide {0}     {1}",
                i + 1,
                cells.join("      ·      ")
            ));
        }
        Frame::new()
            .fill(Color32::BLACK)
            .inner_margin(10)
            .show(ui, |ui| {
                for s in rows {
                    ui.label(s);
                }
            });
        if !missing.is_empty() {
            caption(
                ui,
                trf!("Choose another reading for {0}.", missing.join(", ")),
            );
        }
        missing.is_empty()
    }
}
impl Editor {
    pub(super) fn live_system(&mut self, ui: &mut Ui, ready: bool) -> Option<Request> {
        ui.separator();
        let mut close = false;
        let top = ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Edit System Info")).color(GREEN));
            close = command(ui, tr("Close editor")).clicked();
        });
        if self.jump {
            self.jump = false;
            top.response.scroll_to_me(Some(Align::Min));
        }
        if close {
            self.editing = None;
            self.reset_art();
            return None;
        }
        let stats = &mut self.system;
        let pid = self.pid;
        stats.slides(ui, pid);
        let available = stats.preview(ui, pid);
        let view = self.view.as_ref().filter(|v| v.has_slides());
        caption(
            ui,
            tr("Live readings require UnSynapsed. Stopping leaves the last values on the screen."),
        );
        let mut job = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(ready, Button::new(tr("Read slides")))
                .clicked()
                || (view.is_none() && ready && !stats.asked)
            {
                stats.asked = true;
                job = Some(Request::system(pid));
            }
            if primary(
                ui,
                tr("Apply System Info"),
                available && view.is_some() && ready,
            ) && let (Some(v), Some(s)) = (view, &stats.sample)
            {
                match Program::new(pid, s.clone(), |text| banner::render(ui, pid, text, 18.)) {
                    Ok(plan) => job = Some(Request::change(v.clone(), Edit::System(plan))),
                    Err(e) => stats.error = e.to_string(),
                }
            }
        });
        if !self.message.is_empty() {
            caption(ui, &self.message);
        }
        job
    }
    pub(in crate::ui) fn leave(&mut self) {
        self.system.end_preview();
        self.audio.stop();
    }
}
#[test]
fn dropping_moves_readings_and_inserting_advances_to_the_next_slot() {
    let mut editor = Panel::default();
    editor.pick(
        4,
        Token {
            origin: Some(1),
            field: Field::Temperature,
        },
    );
    assert_eq!(editor.layout.pages[2][0], Field::Temperature);
    assert_eq!(editor.layout.pages[0][1], Field::Date);
    assert_eq!(editor.target, 5);
    editor.pick(
        5,
        Token {
            origin: None,
            field: Field::Memory,
        },
    );
    assert_eq!(editor.layout.pages[2][1], Field::Memory);
    assert_eq!(editor.target, 0);
}
