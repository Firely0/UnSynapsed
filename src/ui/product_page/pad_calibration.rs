use super::{App, Job, PRODUCTS, Product, Screen};
use crate::catalog::gamepad::calibration::{Action, Part, Spec, State, bumper};
use crate::catalog::units::Unit;
use crate::i18n::{tr, trf};
use crate::ui::style::*;
use eframe::egui::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Editor {
    arrival: Option<Unit>,
    state: Option<State>,
    waiting: Option<Action>,
    queued: Option<Action>,
    read_after: Option<Instant>,
    bumper: Option<bumper::Listener>,
    bumper_error: bool,
    message: String,
}
impl Editor {
    pub(super) fn stop(&mut self) {
        // Begin, Read and Next collect samples only. Discard the listener,
        // measurements and unsubmitted clicks, including a queued Finish.
        // A Save already sent to the worker still reports its result.
        let waiting = self.waiting.filter(|a| matches!(a, Action::Save(_)));
        *self = Self {
            arrival: waiting.and(self.arrival),
            waiting,
            ..Self::default()
        };
    }

    fn bumper_released(&mut self) -> bool {
        match self.bumper.as_ref().map(bumper::Listener::poll) {
            Some(bumper::Event::Released) => true,
            Some(bumper::Event::Unavailable) => {
                self.bumper = None;
                self.bumper_error = true;
                false
            }
            _ => false,
        }
    }

    fn retain_arrival(&mut self, arrival: Option<Unit>) {
        if self.arrival != arrival {
            *self = Self {
                arrival,
                ..Default::default()
            };
        }
    }

    // A sample may have completed while the user clicked Next or Finish.
    // Apply that click only to the same, still-ready measurement.
    fn take_action(&mut self) -> Option<Action> {
        self.queued.take().filter(|action| {
            self.arrival.is_some()
                && match action {
                    Action::Begin(_) => self.state.is_none_or(|s| s.part.is_none()),
                    Action::Next(token) => self.state.is_some_and(|s| {
                        s.token == *token
                            && !s.saved
                            && s.ready
                            && s.step < 4
                            && s.part.is_some_and(|part| !part.trigger())
                    }),
                    Action::Save(token) => self.state.is_some_and(|s| {
                        s.token == *token
                            && !s.saved
                            && s.ready
                            && s.part
                                .is_some_and(|part| s.step == if part.trigger() { 2 } else { 4 })
                    }),
                    Action::Read(_) | Action::Test => false,
                }
        })
    }
}
impl App {
    fn controller_unit(&self, pid: u16) -> Option<Unit> {
        self.hardware
            .arrival(pid)
            .filter(|u| u.pid == pid && !u.bluetooth)
    }
    fn controller_page_live(&self, ctx: &Context) -> bool {
        self.page == Screen::Product
            && !self.product.preview
            && !self.closing
            && !self.exit_after_io
            && !self.stopped
            && !self.product.memory.open
            && !self.product.manage
            && self.confirmation.is_none()
            && !self.import_modal()
            && !self.updates.modal()
            && self.onboard.is_none()
            && ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
            && self.hardware.selected == self.product.pid
            && self.product.pid.is_some_and(|id| {
                self.hardware.connected.contains(&id)
                    && !self.catalog_preview(id)
                    && self.controller_cable_ready(id)
                    && crate::catalog::gamepad::calibration::spec(id).is_some()
                    && PRODUCTS[&id].tabs().get(self.product.section) == Some(&"Calibration")
            })
    }
    pub(in crate::ui) fn guard_controller(&mut self, ctx: &Context) {
        if !self.controller_page_live(ctx) {
            self.product.calibration.stop();
        } else {
            let arrival = self.product.pid.and_then(|pid| self.controller_unit(pid));
            self.product.calibration.retain_arrival(arrival);
        }
    }
    pub(in crate::ui) fn pad_result(&mut self, pid: u16, result: Result<State, String>) {
        if self.product.pid != Some(pid) {
            return;
        }
        let arrival = self.controller_unit(pid);
        let e = &mut self.product.calibration;
        e.retain_arrival(arrival);
        let Some(action) = e.waiting.take() else {
            return;
        };
        if let Action::Save(token) = action
            && e.state.is_none()
        {
            // The wizard closed while the worker was verifying a write.
            // Show the outcome only for the original controller.
            if self.hardware.selected == Some(pid) {
                match result {
                    Ok(State {
                        token: id,
                        saved: true,
                        part: Some(part),
                        ..
                    }) if id == token => {
                        self.hardware.message = format!("{} calibration verified.", part.name());
                    }
                    Err(message) => self.hardware.message = message,
                    _ => {}
                }
            }
            return;
        }
        match result {
            Ok(s) => {
                if let Some(part) = s.part {
                    if s.saved {
                        e.bumper = None;
                        self.hardware.message = format!("{} calibration verified.", part.name());
                    } else if matches!(action, Action::Next(_)) && s.step < 4 {
                        // Discard a second press from the previous step.
                        e.bumper_released();
                    } else if s.step >= 4 {
                        e.bumper = None
                    }
                }
                e.state = Some(s);
                e.read_after = Some(Instant::now() + Duration::from_millis(14));
            }
            Err(msg) => {
                *e = Editor {
                    arrival,
                    message: msg,
                    ..Default::default()
                };
            }
        }
    }
    pub(super) fn controller_calibration(&mut self, ui: &mut Ui, p: &Product, spec: Spec) {
        let connected = self.controller_page_live(ui.ctx());
        let ready =
            connected && self.hardware.reading.is_none() && !self.hardware.readings.is_empty();
        let arrival = self.controller_unit(p.pid);
        let e = &mut self.product.calibration;
        e.retain_arrival(arrival);
        let active = e.state.filter(|s| s.part.is_some());
        let mut reset = false;
        scroll_page(ui, ("pad-calibration", p.pid), |ui| {
            ui.add_space(20.);
            ui.vertical_centered(|ui| {
                ui.set_max_width(600.);
                card(ui, |ui| {
                    if spec.triggers() {
                        heading(ui, tr("Calibration"));
                        ui.label(tr("Select a control to calibrate. Follow the steps with the controller connected by USB."));
                        let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 240.), Sense::hover());
                        ui.painter().rect_filled(bounds, 2., BG);
                        self.photos.draw(ui, p.model, bounds.shrink(8.));
                    } else {
                        heading(ui, tr("Test the performance of your thumbstick"));
                        let draw = |ui: &mut Ui, i: usize| {
                            ui.vertical_centered(|ui| {
                                stick(ui, e.state.map(|s| s.sticks[i]), None);
                                caption(ui, tr(Part::STICKS[i].name()));
                            });
                        };
                        if ui.available_width() >= 376. {
                            ui.columns(2, |cols| {
                                for (i, col) in cols.iter_mut().enumerate() {
                                    draw(col, i);
                                }
                            });
                        } else {
                            for i in 0..2 {
                                draw(ui, i);
                            }
                        }
                        ui.add_space(22.);
                        ui.label(tr("Would you like to recalibrate your thumbsticks?"));
                    }
                    ui.add_space(10.);
                    let can_start = ready
                        && arrival.is_some()
                        && e.message.is_empty()
                        && e.queued.is_none()
                        && active.is_none()
                        && !matches!(e.waiting, Some(Action::Begin(_) | Action::Save(_)));
                    for parts in [Part::TRIGGERS, Part::STICKS] {
                        if !spec.triggers() && parts[0].trigger() {
                            continue;
                        }
                        if let Some(part) = calibration_pair(ui, parts, can_start) {
                            e.queued = Some(Action::Begin(part));
                        }
                    }
                    if !e.message.is_empty() {
                        ui.label(crate::i18n::notice(&e.message));
                        if command(ui, tr("Try again")).clicked() {
                            reset = true;
                            self.hardware.queue_read(p.pid);
                        }
                    } else if !ready || arrival.is_none() {
                        caption(ui, tr("Connect the controller by USB and open its live settings to calibrate."));
                    }
                });
            });
        });
        if connected
            && let Some(s) = active
            && let Some(part) = s.part
        {
            reset = e.wizard(ui.ctx(), s, part);
        }
        if reset {
            *e = Editor::default();
            return;
        }
        if !ready || !e.message.is_empty() || e.state.is_some_and(|s| s.saved) {
            return;
        }
        let poll = if let Some(s) = active {
            if s.part.is_some_and(Part::trigger) && s.step == 2 {
                None
            } else {
                Some(Action::Read(s.token))
            }
        } else if !spec.triggers() {
            Some(Action::Test)
        } else {
            None
        };
        if poll.is_none() && e.queued.is_none() {
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        if self.pending.is_none()
            && e.waiting.is_none()
            && let Some(a) = e
                .take_action()
                .or_else(|| poll.filter(|_| e.read_after.is_none_or(|t| t <= Instant::now())))
        {
            self.send(Job::Controller(p.pid, a));
            if self.pending.is_some() {
                self.product.calibration.waiting = Some(a);
            }
        }
    }
}
impl Editor {
    fn wizard(&mut self, ctx: &Context, s: State, part: Part) -> bool {
        // A late Begin can arrive while another workspace is visible.
        // Open the input collection only from the visible stick wizard.
        if !s.saved
            && !part.trigger()
            && s.step < 4
            && self.bumper.is_none()
            && !self.bumper_error
            && let Some(unit) = self.arrival
        {
            match bumper::Listener::start(unit) {
                Ok(listener) => self.bumper = listener,
                Err(_) => self.bumper_error = true,
            }
        }
        let mut close = false;
        let lb = self.bumper_released();
        let saving = matches!(self.waiting, Some(Action::Save(_)));
        let modal = Modal::new(Id::new("controller-calibration")).show(ctx, |ui| {
            ui.set_width(620.);
            ui.vertical_centered(|ui| {
                heading(ui, &trf!("{0} calibration", tr(part.name())));
                ui.separator();
                let trigger = part.trigger();
                let last = if trigger { 2 } else { 5 };
                let complete = s.ready && s.step == if trigger { 2 } else { 4 };
                let (rect, _) = ui.allocate_exact_size(vec2(340., 42.), Sense::hover());
                let step = rect.width() / last as f32;
                for i in 0..last {
                    let pos = rect.left_center() + vec2((i as f32 + 0.5) * step, 0.);
                    let color = if i <= s.step { GREEN } else { EDGE };
                    if i != 0 {
                        ui.painter()
                            .line_segment([pos - vec2(step - 12., 0.), pos - vec2(12., 0.)], Stroke::new(1., color));
                    }
                    ui.painter().circle_filled(pos, 12., color);
                    text(ui, pos, Align2::CENTER_CENTER, i + 1, 13., BG);
                }
                if s.saved {
                    ui.label(tr("Calibration saved and verified on your controller."));
                    ui.add_space(15.);
                    close = primary(ui, tr("DONE"), true);
                    return;
                }
                if trigger {
                    trigger_meter(ui, s);
                    ui.label(match s.step {
                        0 => tr("Unlock both trigger stops. Press the trigger fully and hold for 2 seconds."),
                        1 => tr("Release the trigger and leave it at rest for 3 seconds."),
                        _ => tr("Both positions recorded. Save to calibrate this trigger."),
                    });
                } else {
                    let i = usize::from(part == Part::Right);
                    stick(ui, Some(s.sticks[i]), Some(s.step));
                    if s.step < 4 {
                        let instruction = [
                            tr("Move the thumbstick all the way right, then slowly return it to center."),
                            tr("Move the thumbstick all the way down, then slowly return it to center."),
                            tr("Move the thumbstick all the way left, then slowly return it to center."),
                            tr("Move the thumbstick all the way up, then slowly return it to center."),
                        ][s.step];
                        ui.label(instruction);
                        caption(ui, if self.bumper_error {
                            tr("Left bumper unavailable. Use Next.")
                        } else {
                            tr("Press and release the left bumper or select Next to record the center point.")
                        });
                    } else {
                        ui.label(tr("Rotate the stick slowly around its full outer edge, then return to center."));
                        caption(
                            ui,
                            if complete {
                                tr("Full travel recorded. Finish to save the calibration.")
                            } else {
                                tr("Reach the outer edge in all four directions.")
                            },
                        );
                    }
                }
                ui.add_space(18.);
                ui.horizontal(|ui| {
                    if primary(ui, tr("CANCEL"), !saving) {
                        close = true;
                    }
                    if trigger || s.step == 4 {
                        if primary(ui, if saving { tr("SAVING…") } else { tr("FINISH") }, complete && !saving) {
                            self.queued = Some(Action::Save(s.token));
                        }
                    } else if (primary(ui, tr("NEXT"), s.ready) || lb) && s.ready && !matches!(self.waiting, Some(Action::Next(_)))
                    {
                        self.queued = Some(Action::Next(s.token));
                    }
                });
            });
        });
        close || (!saving && modal.should_close())
    }
}
fn stick(ui: &mut Ui, pos: Option<[f32; 2]>, step: Option<usize>) {
    let (area, _) = ui.allocate_exact_size(vec2(178., 178.), Sense::hover());
    let c = area.center();
    let p = ui.painter();
    p.circle_stroke(c, 74., Stroke::new(1.5, EDGE));
    for dir in [Vec2::X, Vec2::Y] {
        p.line_segment([c - dir * 73., c + dir * 73.], Stroke::new(1., BG));
    }
    if let Some(i) = step {
        if i == 4 {
            p.circle_stroke(c, 65., Stroke::new(9., EDGE));
        } else {
            p.arrow(
                c,
                [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y][i] * 59.,
                Stroke::new(5., EDGE),
            );
        }
    }
    if let Some([x, y]) = pos {
        p.circle_filled(c + vec2(x, y) * (69. / x.hypot(y).max(1.)), 5., GREEN);
    }
}
fn trigger_meter(ui: &mut Ui, s: State) {
    let (rect, _) = ui.allocate_exact_size(vec2(180., 164.), Sense::hover());
    let c = rect.center();
    let point = |v: f32| c + Vec2::angled(-std::f32::consts::PI * (0.5 + v)) * 66.;
    let p = ui.painter();
    p.add(Shape::line(
        (0..=48).map(|i| point(i as f32 / 48.)).collect(),
        Stroke::new(10., EDGE),
    ));
    p.circle_filled(point(s.pressure), 6., GREEN);
    let secs = if s.step == 0 { 2. } else { 3. };
    text(
        ui,
        c,
        Align2::CENTER_CENTER,
        format!("{:.1} s", secs * (1. - s.progress)),
        19.,
        if s.progress > 0. { GREEN } else { INK },
    );
}

// Keep left and right under their respective sides of the controller.
// Stack a pair when a translation cannot fit in half of the card.
fn calibration_pair(ui: &mut Ui, parts: [Part; 2], enabled: bool) -> Option<Part> {
    let labels = parts.map(|part| crate::i18n::uppercase(tr(part.name())));
    let half = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
    let inline = labels
        .iter()
        .all(|s| text_width(ui, s, 14.).ceil() + 2. * ui.spacing().button_padding.x + 6. <= half);
    let mut clicked = None;
    let mut draw = |ui: &mut Ui, index: usize| {
        ui.vertical_centered(|ui| {
            if primary(ui, &labels[index], enabled) {
                clicked = Some(parts[index]);
            }
        });
    };
    if inline {
        ui.columns(2, |cols| {
            for (i, col) in cols.iter_mut().enumerate() {
                draw(col, i);
            }
        });
    } else {
        draw(ui, 0);
        draw(ui, 1);
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_and_right_targets_align_or_stack_in_each_language() {
        let old = crate::i18n::Language::current();
        let ctx = Context::default();
        for &lang in crate::i18n::Language::ALL {
            lang.activate();
            crate::ui::style::configure(&ctx);
            for width in [238., 528.] {
                for pair in [Part::TRIGGERS, Part::STICKS] {
                    let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        ui.set_width(width);
                        assert_eq!(calibration_pair(ui, pair, true), None);
                    });
                    let labels: Vec<_> = frame
                        .shapes
                        .iter()
                        .filter_map(|s| {
                            let Shape::Text(t) = &s.shape else {
                                return None;
                            };
                            let rect = t.visual_bounding_rect();
                            assert!(!t.galley.elided && s.clip_rect.expand(2.).contains_rect(rect));
                            Some(rect)
                        })
                        .collect();
                    assert_eq!(labels.len(), 2, "{}", lang.code());
                    let (a, b) = (labels[0], labels[1]);
                    if a.bottom() >= b.top() {
                        assert!(
                            a.right() < width * 0.5 && b.left() > width * 0.5,
                            "{}",
                            lang.code()
                        );
                    } else {
                        assert!((a.center().x - b.center().x).abs() < 3.);
                    }
                }
            }
        }
        old.activate();
    }

    fn sample(part: Part, step: usize) -> State {
        State {
            token: 42,
            part: Some(part),
            sticks: [[0.; 2]; 2],
            step,
            ready: true,
            saved: false,
            pressure: 0.,
            progress: 0.,
        }
    }

    #[test]
    fn hiding_or_switching_drops_the_listener_and_unsent_clicks() {
        use crate::ui::units::Destination;
        let ctx = Context::default();
        let pid = 0xa75;
        for switch in [false, true] {
            let mut app = App::workspace(&ctx);
            let unit = Unit::new(pid, b"pad", 1);
            app.product.pid = Some(pid);
            app.hardware.arrivals.insert(pid, unit);
            let (listener, reading) = bumper::Listener::simulated();
            app.product.calibration = Editor {
                arrival: Some(unit),
                state: Some(sample(Part::Left, 2)),
                queued: Some(Action::Next(42)),
                bumper: Some(listener),
                ..Default::default()
            };
            assert!(reading());
            if switch {
                let other = Unit::new(pid, b"other", 2);
                app.change_device(Destination::Device(other, pid));
            } else {
                app.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
                let out = ctx.run_logic(&RawInput::default(), |ctx| app.close_window(ctx));
                assert!(
                    out.viewport_commands[&ViewportId::ROOT]
                        .contains(&ViewportCommand::Visible(false))
                );
            }
            assert!(!reading());
            let e = &mut app.product.calibration;
            assert!(e.state.is_none() && e.waiting.is_none() && e.queued.is_none());
        }
    }

    #[test]
    fn tray_exit_discards_unsent_finish_and_ignores_a_late_sample() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xa75;
        let unit = Unit::new(pid, b"pad", 1);
        app.product.pid = Some(pid);
        app.page = Screen::Product;
        app.product.section = PRODUCTS[&pid]
            .tabs()
            .iter()
            .position(|t| *t == "Calibration")
            .unwrap();
        app.hardware.selected = Some(pid);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, unit);
        app.product.calibration = Editor {
            arrival: Some(unit),
            state: Some(sample(Part::Left, 4)),
            queued: Some(Action::Save(42)),
            waiting: Some(Action::Read(42)),
            ..Default::default()
        };
        // Simulate an outstanding request without reading a controller.
        app.pending = Some(app.worker.submit(Job::StopPairing).unwrap());
        app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
        let input = RawInput {
            focused: true,
            ..Default::default()
        };
        crate::ui::offscreen_frame(&ctx, input.clone(), |ui| {
            assert!(app.controller_page_live(ui.ctx()));
        });
        let _ = ctx.run_logic(&input, |ctx| app.poll_tray(ctx));
        assert!(app.exit_after_io && !app.closing);
        assert!(!app.controller_page_live(&ctx));
        app.pad_result(pid, Ok(sample(Part::Left, 4)));
        let e = &app.product.calibration;
        assert!(e.state.is_none() && e.waiting.is_none() && e.queued.is_none());
        app.exit_after_io = false;
        app.closing = true;
        assert!(!app.controller_page_live(&ctx));
    }

    #[test]
    fn a_hidden_save_still_reports_verification_without_reopening_the_wizard() {
        let pid = 0xa75;
        for success in [false, true] {
            let mut app = App::workspace(&Context::default());
            let unit = Unit::new(pid, b"pad", 1);
            app.product.pid = Some(pid);
            app.hardware.selected = Some(pid);
            app.hardware.arrivals.insert(pid, unit);
            let state = sample(Part::Left, 4);
            app.product.calibration = Editor {
                arrival: Some(unit),
                state: Some(state),
                waiting: Some(Action::Save(state.token)),
                ..Default::default()
            };
            app.product.stop_previews();
            app.product.stop_previews();
            let result = if success {
                Ok(State {
                    saved: true,
                    ..state
                })
            } else {
                Err("Unconfirmed".into())
            };
            app.pad_result(pid, result);
            let expected = if success {
                "Left Thumbstick calibration verified."
            } else {
                "Unconfirmed"
            };
            assert_eq!(app.hardware.message, expected);
            let e = &app.product.calibration;
            assert!(e.state.is_none() && e.waiting.is_none() && e.bumper.is_none());
        }
    }

    #[test]
    fn replacement_discards_pending_steps_and_late_controller_replies() {
        let mut app = App::workspace(&Context::default());
        let pid = 0xa75;
        app.product.pid = Some(pid);
        app.product.calibration = Editor {
            arrival: Some(Unit::new(pid, b"usb", 1)),
            state: Some(sample(Part::Left, 4)),
            queued: Some(Action::Save(42)),
            waiting: Some(Action::Read(42)),
            ..Default::default()
        };
        let replacement = Unit::new(pid, b"usb", 2);
        app.hardware.arrivals.insert(pid, replacement);
        app.pad_result(pid, Ok(sample(Part::Left, 4)));
        let editor = &mut app.product.calibration;
        assert_eq!(editor.arrival, Some(replacement));
        assert!(editor.state.is_none() && editor.waiting.is_none() && editor.queued.is_none());
        assert_eq!(editor.take_action(), None);
    }

    #[test]
    fn queued_steps_require_the_current_ready_part_and_never_promote_to_save() {
        let mut editor = Editor {
            queued: Some(Action::Begin(Part::Left)),
            ..Default::default()
        };
        assert_eq!(editor.take_action(), None);
        editor.retain_arrival(Some(Unit::new(0xa75, b"usb", 1)));
        for (part, step) in [(Part::Left, 4), (Part::RightTrigger, 2)] {
            editor.state = Some(sample(part, step));
            editor.queued = Some(Action::Next(42));
            assert_eq!(editor.take_action(), None);
            editor.queued = Some(Action::Save(41));
            assert_eq!(editor.take_action(), None);
            editor.queued = Some(Action::Save(42));
            assert_eq!(editor.take_action(), Some(Action::Save(42)));
            assert_eq!(editor.take_action(), None);
            editor.state = Some(State {
                ready: false,
                ..sample(part, step)
            });
            editor.queued = Some(Action::Save(42));
            assert_eq!(editor.take_action(), None);
            editor.state = Some(sample(part, step - 1));
            editor.queued = Some(Action::Save(42));
            assert_eq!(editor.take_action(), None);
            editor.queued = Some(Action::Next(42));
            assert_eq!(
                editor.take_action(),
                (!part.trigger()).then_some(Action::Next(42))
            );
        }
    }
}
