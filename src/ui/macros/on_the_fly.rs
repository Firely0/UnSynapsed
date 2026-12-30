//! On-the-fly takes are isolated until the recording switch is pressed
//! twice. Losing the foreground cancels, and choosing a key never writes it.
use super::*;
use crate::catalog::{PRODUCTS, Product, onboard::local::record_switch};

pub(in crate::ui) struct Armed {
    input: record_switch::Switch,
    since: f64,
    pub(in crate::ui) started: Option<f64>,
    events: Vec<Step>,
}

pub(super) struct Target {
    pub pid: u16,
    pub usage: Option<u8>,
    row: crate::product::function_row::Row,
    note: Option<String>,
    until: f64,
}
impl Target {
    pub(super) fn choose(&mut self, ui: &mut Ui) {
        let Some(p) = PRODUCTS.get(&self.pid) else {
            return;
        };
        ui.add_space(6.);
        ui.label(p.name);
        if ui.input(|i| i.time <= self.until && i.focused) {
            if let Some(k) = press(ui) {
                self.usage = crate::recorder::usage(k)
                    .filter(|&id| key_binds::unique_input(p, false, id, self.row).is_some());
                self.note = Some(
                    match self
                        .usage
                        .and_then(|id| key_binds::unique_input(p, false, id, self.row))
                    {
                        Some(i) => trf!(
                            "Assigned Key  ·  {0}",
                            input_caption(&p.layout().buttons[i].label)
                        ),
                        None => {
                            tr("Choose an assignable key, or use the list in Key Binds.").into()
                        }
                    },
                );
            }
            ui.label(
                RichText::new(
                    self.note
                        .as_deref()
                        .unwrap_or(tr("Press the destination key in this window.")),
                )
                .color(GREEN),
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        } else if let Some(text) = &self.note {
            ui.label(text);
        }
        ui.add_space(6.);
    }
}

fn press(ui: &Ui) -> Option<Key> {
    ui.input(|s| {
        s.events.iter().find_map(|e| {
            if let Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } = e
                && *key != Key::Escape
                && !modifiers.alt
                && !modifiers.command
            {
                return Some(physical_key.unwrap_or(*key));
            }
            None
        })
    })
}

impl App {
    pub(super) fn record_keyboards(&self) -> Vec<(&'static Product, record_switch::Shortcut)> {
        self.hardware
            .connected
            .iter()
            .filter_map(|pid| {
                let p = PRODUCTS.get(pid)?;
                Some((p, record_switch::key(p)?))
            })
            .collect()
    }
    pub(super) fn record_arms(
        &mut self,
        ui: &mut Ui,
        boards: &[(&Product, record_switch::Shortcut)],
    ) {
        ui.separator();
        overline(ui, tr("ON-THE-FLY RECORDING"));
        let start = !self.dirty() && self.load_error.is_none();
        if !start {
            caption(ui, tr("Save this macro first."));
        } else {
            caption(
                ui,
                tr("Arm one take in this window. Press the shortcut twice, then choose a key."),
            );
        }
        for &(board, key) in boards {
            ui.add(Label::new(board.name).truncate())
                .on_hover_text(board.name);
            if ui
                .add_enabled(start, Button::new(trf!("Arm {0}", key.name)))
                .clicked()
            {
                match record_switch::Switch::open(board) {
                    Ok(input) => {
                        self.editor.armed = Some(Armed {
                            input,
                            since: ui.input(|i| i.time),
                            started: None,
                            events: Vec::new(),
                        });
                        self.recorder = Some(Recorder::new(0));
                        Popup::close_all(ui.ctx());
                        ui.ctx().request_repaint();
                    }
                    Err(e) => self.info(format!("Cannot open the recording key. {e:#}")),
                }
            }
        }
    }
    pub(in crate::ui) fn on_the_fly(&mut self, root: &mut Ui) {
        let (Some(mut a), Some(mut r)) = (self.editor.armed.take(), self.recorder.take()) else {
            return;
        };
        let (now, focus_lost, escape) = root.input(|i| {
            (
                i.time,
                !i.focused
                    || i.viewport().close_requested()
                    || i.viewport().minimized == Some(true)
                    || i.events.contains(&Event::WindowFocused(false)),
                i.key_pressed(Key::Escape),
            )
        });
        if focus_lost || escape || now - a.started.unwrap_or(a.since) >= 120. {
            let reason = if focus_lost {
                tr("Window lost focus.")
            } else if escape {
                "Esc"
            } else {
                tr("Two-minute limit reached.")
            };
            self.msg = trf!("Recording canceled. {0}", reason);
            return;
        }
        if !self.hardware.connected.contains(&a.input.pid) {
            self.info("Keyboard disconnected. The recording was canceled.");
            return;
        }
        let physical = press(root).and_then(crate::recorder::usage) == Some(a.input.key.usage);
        let hit = match a.input.poll(physical) {
            Ok(hit) => hit,
            Err(e) => {
                self.info(format!("Recording canceled. {e:#}"));
                return;
            }
        };
        let key = a.input.key.name;
        let done = hit && a.started.is_some_and(|t| now - t >= 0.12);
        if hit && a.started.is_none() {
            a.started = Some(now);
        }
        if a.started.is_some() {
            r.clock((now * 1000.).round() as u64);
        }
        let mut abort = false;
        CentralPanel::default().show(root, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(108.);
                heading(ui, tr("On-the-fly macro recording"));
                ui.label(PRODUCTS[&a.input.pid].name);
                ui.add_space(24.);
                if a.started.is_some() {
                    ui.heading(
                        RichText::new(trf!("Recording  ·  {0} events", a.events.len()))
                            .color(GREEN),
                    );
                    ui.label(trf!(
                        "Press {0} to stop, then choose the destination key.",
                        key
                    ));
                } else {
                    ui.heading(trf!("Press {0} to start", key));
                    ui.label(tr(
                        "This records keystrokes, clicks and scrolling in this window only.",
                    ));
                }
                ui.label(tr(
                    "Press Esc or switch windows to cancel. Two-minute limit.",
                ));
                ui.add_space(20.);
                abort = command(ui, tr("Cancel")).clicked();
            });
        });
        if abort {
            self.msg = "On-the-fly recording canceled.".into();
            return;
        }
        let capture = a.started.is_some() && !hit && !done;
        if done || capture && !r.capture(root.ctx(), &mut a.events, Movement::Off) {
            if done {
                r.outcome.reason = crate::recorder::End::Shortcut;
            }
            r.stop(&mut a.events);
            if a.events.is_empty() {
                self.msg = recording::status(&r.outcome, 0);
                if !r.outcome.complete() {
                    self.info(self.msg.clone());
                }
                return;
            }
            let product = &PRODUCTS[&a.input.pid];
            let row = self.function_row(product, None);
            self.execute(Intent::New);
            self.editor.rename = None;
            self.editor.record_start = 0;
            self.seq.steps = a.events;
            let timing = std::mem::replace(&mut self.editor.record.timing, 0);
            self.recorder = Some(r);
            let complete = self.finish_recording();
            self.editor.record.timing = timing;
            if complete && !self.seq.steps.is_empty() {
                self.editor.take_target = Some(Target {
                    pid: a.input.pid,
                    usage: None,
                    row,
                    note: None,
                    until: now + 15.,
                });
                self.editor.pending = Some(Intent::AssignTake);
            }
            root.ctx().request_repaint();
            return;
        }
        self.editor.armed = Some(a);
        self.recorder = Some(r);
        root.ctx()
            .request_repaint_after(std::time::Duration::from_millis(12));
    }
}
