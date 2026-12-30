//! Only a live, focused Customize tab owns this output-monitoring lease.
//! The worker revalidates the controller, slot and gains before each pulse.
use super::*;
use crate::catalog::gamepad::{
    lighting::PID,
    pulse::{AVAILABLE, Lease, Source, Status, Strength, Tag},
};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Panel {
    lease: Option<Lease>,
    strength: Strength,
    listening: bool,
    final_tag: Option<Tag>,
    error: Option<String>,
}
impl App {
    fn pulse_source(&self, ctx: &Context) -> Option<Source> {
        let h = &self.hardware;
        let unit = h.arrival(PID)?;
        if !AVAILABLE
            || self.page != Screen::Product
            || self.closing
            || self.exit_after_io
            || !self.inventory_available()
            || self.product.preview
            || self.catalog_preview(PID)
            || self.product.memory.open
            || self.product.manage
            || self.confirmation.is_some()
            || self.import_modal()
            || self.updates.modal()
            || self.onboard.is_some()
            || self.pair.busy()
            || self.switching_busy()
            || self.writes.in_progress()
            || !self.product.opened(PID)
            || PRODUCTS[&PID].tabs().get(self.product.section) != Some(&"Customize")
            || h.selected != Some(PID)
            || !h.connected.contains(&PID)
            || h.radios.contains_key(&PID)
            || h.pending_read(PID)
            || h.units.iter().any(|u| u.pid == PID && *u != unit)
            || !ctx.input(|i| {
                i.focused
                    && i.viewport().minimized != Some(true)
                    && i.viewport().focused != Some(false)
            })
        {
            return None;
        }
        Source::from_readings(
            unit,
            h.readings.iter().filter_map(|(control, reading, draft)| {
                let value = *reading.as_ref().ok()?;
                (*draft == Some(value)).then_some((*control, value))
            }),
        )
    }
    pub(in crate::ui) fn guard_controller_pulse(&mut self, ctx: &Context) {
        let panel = &self.product.controller_pulse;
        if let Some(lease) = panel.lease.as_ref() {
            if (panel.listening && self.pending.is_some())
                || self.pulse_source(ctx) != Some(lease.source())
            {
                self.stop_controller_pulse();
            } else if !lease.keep_focused() {
                // A worker failure can close the lease immediately before
                // its final status reaches the UI. Retain only that tag.
                let tag = lease.tag();
                self.stop_controller_pulse();
                self.product.controller_pulse.final_tag = Some(tag);
            } else {
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }
    }
    pub(in crate::ui) fn stop_controller_pulse(&mut self) {
        let panel = &mut self.product.controller_pulse;
        if panel.lease.take().is_some() {
            panel.listening = false;
            panel.error = Some(tr("Audio pulses stopped.").into());
        }
    }
    pub(in crate::ui) fn controller_pulse_received(
        &mut self,
        tag: Tag,
        result: Result<Status, String>,
    ) {
        let panel = &mut self.product.controller_pulse;
        if panel.lease.as_ref().is_none_or(|lease| lease.tag() != tag) {
            if panel.final_tag == Some(tag) && self.hardware.arrival(PID) == Some(tag.unit()) {
                panel.final_tag = None;
                if let Err(e) = result {
                    panel.error = Some(notice(e));
                }
            }
            return;
        }
        if self.hardware.arrival(PID) != Some(tag.unit()) {
            self.stop_controller_pulse();
            return;
        }
        match result {
            Ok(Status::Listening) => panel.listening = true,
            Ok(Status::Stopped) => self.stop_controller_pulse(),
            Err(e) => {
                self.stop_controller_pulse();
                self.product.controller_pulse.error = Some(notice(e));
            }
        }
    }

    pub(super) fn controller_pulse_card(&mut self, ui: &mut Ui, p: &Product) {
        if !AVAILABLE
            || p.pid != PID
            || self.catalog_preview(PID)
            || !self.hardware.connected.contains(&PID)
        {
            return;
        }
        self.guard_controller_pulse(ui.ctx());
        card(ui, |ui| {
            heading(ui, tr("Audio-reactive pulses"));
            caption(
                ui,
                tr(
                    "For 30 seconds, bass from the default audio output triggers short controller vibrations. No microphone or recording. Switching apps stops the test.",
                ),
            );
            if let Some(lease) = &self.product.controller_pulse.lease {
                let seconds = lease.remaining().as_millis().div_ceil(1000);
                let state = if self.product.controller_pulse.listening {
                    tr("Started monitoring the default audio output.")
                } else {
                    tr("Reading…")
                };
                caption(ui, format!("{state} · {seconds} {}", tr("seconds")));
                if command(ui, tr("Stop audio pulses")).clicked() {
                    self.stop_controller_pulse();
                }
                return;
            }
            if let Some(message) = &self.product.controller_pulse.error {
                caption(ui, message);
            }
            let source = self.pulse_source(ui.ctx());
            if source.is_none() {
                caption(
                    ui,
                    tr(
                        "Connect only the wired controller, read its controls and enable all four motors.",
                    ),
                );
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Intensity"));
                let selected = self.product.controller_pulse.strength;
                let choices = Strength::ALL.map(|s| format!("{}%", s.percent()));
                if let Some(index) = option_strip(
                    ui,
                    &choices.each_ref().map(String::as_str),
                    Strength::ALL
                        .iter()
                        .position(|s| *s == selected)
                        .unwrap_or(0),
                ) {
                    self.product.controller_pulse.strength = Strength::ALL[index];
                }
                if primary(
                    ui,
                    tr("Start audio pulses"),
                    source.is_some() && self.scene_ready(),
                ) && let Some(source) = source
                {
                    let (lease, request) =
                        Lease::begin(source, self.product.controller_pulse.strength);
                    let panel = &mut self.product.controller_pulse;
                    panel.lease = Some(lease);
                    panel.final_tag = None;
                    panel.listening = false;
                    panel.error = None;
                    self.send(Job::ControllerPulse(request));
                    ui.ctx().request_repaint_after(Duration::from_millis(80));
                }
            });
        });
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    use crate::catalog::{gamepad::pulse, units::Unit};
    use crate::ui::offscreen_frame;
    fn connect(ctx: &Context, unit: Unit) -> Box<App> {
        let mut app = Box::new(App::workspace(ctx));
        app.page = Screen::Product;
        app.product.select(&PRODUCTS[&PID]);
        app.product.switch(
            PRODUCTS[&PID]
                .tabs()
                .iter()
                .position(|s| *s == "Customize")
                .unwrap(),
        );
        app.hardware.connected = vec![PID];
        app.hardware.arrivals.insert(PID, unit);
        app.hardware.selected = Some(PID);
        app.hardware.readings = pulse::sample()
            .into_iter()
            .map(|(c, v)| (c, Ok(v), Some(v)))
            .collect();
        app
    }
    fn frame(ctx: &Context, app: &mut App, focused: bool, events: Vec<Event>) -> FullOutput {
        offscreen_frame(
            ctx,
            RawInput {
                focused,
                events,
                ..Default::default()
            },
            |ui| {
                app.controller_pulse_card(ui, &PRODUCTS[&PID]);
            },
        )
    }
    fn click(ctx: &Context, app: &mut App, label: &str) {
        let pos = frame(ctx, app, true, vec![])
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        for pressed in [true, false] {
            frame(
                ctx,
                app,
                true,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    },
                ],
            );
        }
    }
    #[test]
    fn controller_pulse_requires_explicit_focus_and_stop_revokes_even_a_queued_start() {
        let ctx = Context::default();
        let unit = Unit::new(PID, b"wired", 1);
        let mut app = connect(&ctx, unit);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        let before = app.library.clone();
        frame(&ctx, &mut app, true, vec![]);
        assert!(script.next_request().is_none());
        click(&ctx, &mut app, tr("Start audio pulses"));
        let Some((id, Job::ControllerPulse(start), arrival)) = script.next_request() else {
            panic!("missing pulse request")
        };
        assert_eq!(arrival, Some(unit));
        assert!(start.valid());
        click(&ctx, &mut app, tr("Stop audio pulses"));
        assert!(!start.valid());
        script.deliver(
            Some(id),
            Reply::ControllerPulse(start.tag(), Ok(Status::Listening)),
        );
        app.replies();
        assert!(app.product.controller_pulse.lease.is_none());
        click(&ctx, &mut app, tr("Start audio pulses"));
        let Some((id, Job::ControllerPulse(second), _)) = script.next_request() else {
            panic!("missing second preview")
        };
        script.deliver(
            Some(id),
            Reply::ControllerPulse(second.tag(), Ok(Status::Listening)),
        );
        app.replies();
        app.controller_pulse_received(start.tag(), Ok(Status::Stopped));
        assert!(app.product.controller_pulse.listening && second.valid());
        frame(&ctx, &mut app, false, vec![]);
        assert!(!second.valid());
        frame(&ctx, &mut app, true, vec![]);
        assert!(app.product.controller_pulse.lease.is_none() && script.next_request().is_none());
        assert_eq!(app.library, before);
    }

    #[test]
    fn controller_pulse_fails_closed_on_missing_gains_replacement_and_leaving_customize() {
        let ctx = Context::default();
        let unit = Unit::new(PID, b"controller", 1);
        let mut app = connect(&ctx, unit);
        frame(&ctx, &mut app, true, vec![]);
        let source = app.pulse_source(&ctx).unwrap();
        let (lease, start) = Lease::begin(source, Strength::Low);
        app.product.controller_pulse.lease = Some(lease);
        app.hardware
            .arrivals
            .insert(PID, Unit::new(PID, b"controller", 2));
        app.guard_controller_pulse(&ctx);
        assert!(!start.valid());
        app.hardware.arrivals.insert(PID, unit);
        let (lease, start) = Lease::begin(source, Strength::Low);
        app.product.controller_pulse.lease = Some(lease);
        app.product.switch(
            PRODUCTS[&PID]
                .tabs()
                .iter()
                .position(|s| *s == "Lighting")
                .unwrap(),
        );
        assert!(!start.valid() && app.pulse_source(&ctx).is_none());
        app.product.switch(
            PRODUCTS[&PID]
                .tabs()
                .iter()
                .position(|s| *s == "Customize")
                .unwrap(),
        );
        app.hardware.readings.pop();
        assert!(app.pulse_source(&ctx).is_none());
        app.hardware.readings = pulse::sample()
            .into_iter()
            .map(|(c, v)| (c, Ok(v), Some(v)))
            .collect();
        app.hardware.units.push(Unit::new(PID, b"receiver", 3));
        assert!(app.pulse_source(&ctx).is_none());
    }
}
