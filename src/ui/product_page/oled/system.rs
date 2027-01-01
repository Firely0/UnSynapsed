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
#[derive(Clone, Copy)]
struct Drag {
    scope: Id,
    layout: Slides,
    token: Token,
}
impl Panel {
    pub(super) fn for_device(pid: u16) -> Self {
        // Match the hub's CPU / Memory tile. Both readings are available
        // without optional temperature or GPU sensor providers.
        if pid == oled::RECEIVER {
            Self {
                layout: Slides::basic(),
                ..Self::default()
            }
        } else {
            Self::default()
        }
    }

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
        let scope = ui.id().with(pid);
        let start = |response: &Response, token: Token| {
            if primary_pointer(response) && response.drag_started() {
                response.dnd_set_drag_payload(Drag {
                    scope,
                    layout: previous,
                    token,
                });
            }
        };
        ui.horizontal_wrapped(|ui| {
            for field in Field::ALL.into_iter().filter(|f| f.allowed(pid)) {
                let token = Token {
                    origin: None,
                    field,
                };
                let r = ui.add(Button::new(tr(field.name())).sense(Sense::click_and_drag()));
                start(&r, token);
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
                                Button::selectable(self.target == id, tr(field.name()))
                                    .sense(Sense::click_and_drag())
                                    .wrap(),
                            );
                            start(
                                &r,
                                Token {
                                    origin: Some(id),
                                    field,
                                },
                            );
                            if r.clicked() {
                                self.target = id;
                            }
                            // The drag payload can outlive its source editor.
                            if r.enabled()
                                && let Some(d) = r.dnd_hover_payload::<Drag>()
                                && d.scope == scope
                                && d.layout == self.layout
                                && d.token.field.allowed(pid)
                            {
                                ui.painter().rect_stroke(
                                    r.rect,
                                    3,
                                    Stroke::new(1.4, GREEN),
                                    StrokeKind::Inside,
                                );
                                if primary_drop(ui) && r.dnd_release_payload::<Drag>().is_some() {
                                    change = Some((id, d.token));
                                }
                            }
                        }
                    });
                });
            }
        });
        if let Some((at, token)) = change {
            self.pick(at, token);
        }
        let interval_and_date = |ui: &mut Ui, layout: &mut Slides| {
            ui.label(tr("Slide interval"));
            preset_choices(ui, &mut layout.seconds, &[3, 5, 10], |n| trf!("{0} sec", n));
            ui.label(tr("Date"));
            preset_choices(
                ui,
                &mut layout.day,
                &[Date::Month, Date::Day, Date::Year],
                |date| {
                    tr(match date {
                        Date::Month => "mm/dd/yyyy",
                        Date::Day => "dd/mm/yyyy",
                        Date::Year => "yyyy/mm/dd",
                    })
                    .into()
                },
            );
        };
        let units_and_time = |ui: &mut Ui, layout: &mut Slides| {
            ui.label(tr("Temperature"));
            preset_choices(ui, &mut layout.fahrenheit, &[false, true], |v| {
                if v { "°F".into() } else { "°C".into() }
            });
            ui.label(tr("Time"));
            preset_choices(ui, &mut layout.full_day, &[false, true], |v| {
                if v { "24h".into() } else { "12h".into() }
            });
        };
        if ui.available_width() >= 600. {
            ui.columns(2, |cols| {
                interval_and_date(&mut cols[0], &mut self.layout);
                units_and_time(&mut cols[1], &mut self.layout);
            });
        } else {
            interval_and_date(ui, &mut self.layout);
            units_and_time(ui, &mut self.layout);
        }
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
                    if !missing.contains(&tr(f.name())) {
                        missing.push(tr(f.name()));
                    }
                    tr("Unavailable").into()
                });
                cells.push(format!("{}   {data}", tr(f.name())));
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
fn kraken_hub_starts_with_the_advertised_readings_without_starting_a_monitor() {
    let mut editor = Editor::default();
    editor.device(oled::RECEIVER);
    assert_eq!(editor.system.layout, Slides::basic());
    assert!(editor.system.sample.is_none());
    editor.system.layout.seconds = 10;
    editor.device(oled::RECEIVER);
    assert_eq!(editor.system.layout.seconds, 10);
    editor.device(0x2b3);
    assert_eq!(editor.system.layout, Slides::default());
    assert!(editor.system.sample.is_none());
}

#[test]
fn slide_drops_require_the_original_editor_and_supported_reading() {
    use crate::ui::test_input::{button, frame, label};
    let pid = 0x2b3;
    for (mouse_button, destination, hidden) in [
        (PointerButton::Primary, pid, false),
        (PointerButton::Primary, oled::RECEIVER, false),
        (PointerButton::Secondary, pid, false),
        (PointerButton::Primary, pid, true),
    ] {
        let ctx = Context::default();
        let draw = |editor: &mut Panel, pid, events| {
            frame(&ctx, 900., events, |ui| editor.slides(ui, pid))
        };
        let mut editor = Panel::for_device(pid);
        let from = label(&draw(&mut editor, pid, vec![]), tr(Field::Keyboard.name()));
        let press = button(from, mouse_button, true);
        draw(&mut editor, pid, vec![Event::PointerMoved(from), press]);
        let start = Event::PointerMoved(from + vec2(20., 0.));
        draw(&mut editor, pid, vec![start]);
        if hidden {
            frame(&ctx, 900., vec![], |_| {});
        }
        if destination != pid {
            editor = Panel::for_device(destination);
        }
        let to = label(
            &draw(&mut editor, destination, vec![]),
            tr(Field::Cpu.name()),
        );
        draw(&mut editor, destination, vec![Event::PointerMoved(to)]);
        let release = button(to, mouse_button, false);
        draw(&mut editor, destination, vec![release]);
        let accepted = !hidden && mouse_button == PointerButton::Primary && destination == pid;
        assert_eq!(
            editor.layout.contains(Field::Keyboard),
            accepted,
            "{mouse_button:?} {destination:#x}"
        );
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
