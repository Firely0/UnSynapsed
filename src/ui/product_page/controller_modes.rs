//! The original Xbox V3 has two physical shortcuts and a one-shot
//! return on a checked cable. V4's three-way mode editor is separate.
use super::*;
use crate::catalog::{
    gamepad::xbox::{self, Request, Status},
    units::Unit,
};

const RECOVERY: &str = "Connect by USB. Press Function + Menu + X for Xbox mode or Function + Menu + A for PC Tournament mode.";
const ONE: &str = "Connect only the wired controller and unplug its receiver.";

impl App {
    /// 0A4C can also be a receiver. The live polling read requires a
    /// positive cable probe. The worker probes again before calibration.
    pub(super) fn controller_cable_ready(&self, pid: u16) -> bool {
        use crate::catalog::Value;
        if pid != 0x0a4c {
            return true;
        }
        let h = &self.hardware;
        if h.selected != Some(pid)
            || !h.connected.contains(&pid)
            || h.pending_read(pid)
            || h.radios.contains_key(&pid)
            || h.arrival(pid).is_none_or(|unit| {
                unit.pid != pid
                    || unit.bluetooth
                    || unit == unit.persistent()
                    || h.units.iter().any(|u| u.pid == pid && *u != unit)
            })
        {
            return false;
        }
        let mut polling = h.readings.iter().filter(|(c, _, _)| c.polling_control());
        matches!(polling.next(), Some((c, Ok(Value::Polling(hz)), _)) if c.rates_for(pid).contains(hz))
            && polling.next().is_none()
    }

    pub(super) fn controller_connection(&self, ui: &mut Ui, p: &Product) {
        if p.controller_mode_only()
            && xbox::route(p.pid).is_none()
            && p.pc_routes().next().is_none()
        {
            caption(
                ui,
                tr("Connect the controller by USB in PC mode to edit settings."),
            );
            return;
        }
        let Some(rates) = p.controls.iter().find_map(|c| {
            matches!(c, crate::catalog::Control::Gamepad(_))
                .then(|| c.rates_for(p.pid))
                .filter(|rates| !rates.is_empty())
        }) else {
            return;
        };
        let label = if p.variant == "Receiver" {
            caption(
                ui,
                tr("Connect by USB to calibrate the controller or change its sleep timer."),
            );
            tr("Polling Rate")
        } else {
            tr("Wired Polling Rate")
        };
        if self.hardware.connected.contains(&p.pid) && !self.controller_cable_ready(p.pid) {
            caption(ui, tr(ONE));
            return;
        }
        let rates = rates
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" / ");
        caption(ui, format!("{label} · {rates} Hz"));
    }

    fn xbox_review(&self, pid: u16) -> Option<Request> {
        let pair = xbox::route(pid)?;
        let h = &self.hardware;
        let unit = h.arrival(pid)?;
        if pair.pc != pid
            || self.page != Screen::Product
            || !self.product.opened(pid)
            || self.product.preview
            || self.catalog_preview(pid)
            || self.product.memory.open
            || !self.scene_ready()
            || !self.inventory_available()
            || h.pending_read(pid)
            || h.selected != Some(pid)
            || h.radios.contains_key(&pid)
            || !h.connected.contains(&pid)
            || h.connected.contains(&pair.xbox)
            || unit.pid != pid
            || self.devices.primary.contains(&pair.xbox)
            || h.units
                .iter()
                .chain(self.devices.cards.iter().map(|card| &card.unit))
                .any(|&u| [pid, pair.xbox].contains(&u.pid) && u != unit)
        {
            return None;
        }
        let mut candidates = h.readings.iter().filter_map(|(c, v, draft)| {
            let value = *v.as_ref().ok()?;
            if *draft != Some(value) {
                return None;
            }
            Request::review(unit, *c, value)
        });
        let request = candidates.next()?;
        candidates.next().is_none().then_some(request)
    }
    pub(super) fn v3_controller_modes(&mut self, ui: &mut Ui, p: &Product, customize: bool) {
        let Some(pair) = xbox::route(p.pid) else {
            return;
        };
        card(ui, |ui| {
            heading(ui, tr("Controller Modes"));
            caption(ui, tr(RECOVERY));
            if pair.xbox == p.pid {
                caption(
                    ui,
                    tr(
                        "Xbox mode supports input tests only. Switch to PC Tournament mode to edit settings.",
                    ),
                );
            } else if customize {
                caption(ui, tr(ONE));
                let action = self.xbox_review(p.pid);
                if primary(ui, tr("Switch to Xbox mode…"), action.is_some())
                    && let Some(action) = action
                {
                    self.product.stop_previews();
                    self.confirmation = Some(Job::ReturnXbox(action));
                }
            }
        });
    }
    // The dedicated mouse can be offline throughout a controller review.
    pub(in crate::ui) fn controller_confirmation_ready(&self, job: &Job) -> bool {
        let unit = match job {
            Job::ReturnXbox(request) => request.unit(),
            Job::ControllerLed(request)
                if request.writing() && self.hardware.allows_lighting(request.unit().pid) =>
            {
                request.unit()
            }
            _ => return false,
        };
        !self.closing
            && !self.stopped
            && self.pending.is_none()
            && self.inventory_available()
            && self.page == Screen::Product
            && self.product.opened(unit.pid)
            && !self.catalog_preview(unit.pid)
            && self.hardware.arrival(unit.pid) == Some(unit)
            && self.hardware.selected == Some(unit.pid)
            && self.hardware.connected.contains(&unit.pid)
    }
    pub(in crate::ui) fn approve_xbox_return(&mut self, request: &mut Request) -> bool {
        if self
            .xbox_review(request.unit().pid)
            .is_none_or(|current| !request.same_review(&current))
        {
            self.info(format!(
                "{}\n\n{}",
                tr("Controller or active profile changed. Read controls again"),
                tr(RECOVERY)
            ));
            return false;
        }
        request.approve();
        true
    }
    pub(in crate::ui) fn xbox_return_confirmation(request: &Request) -> String {
        format!(
            "{}\n\n{}",
            trf!(
                "Switch {0} to Xbox mode? The controller will disconnect and PC settings will become unavailable.",
                PRODUCTS[&request.unit().pid].name
            ),
            tr(RECOVERY)
        )
    }

    pub(in crate::ui) fn xbox_return_received(
        &mut self,
        unit: Unit,
        result: Result<Status, String>,
    ) {
        let pid = unit.pid;
        let Some(pair) = xbox::route(pid).filter(|r| r.pc == pid) else {
            return;
        };
        let message = match result {
            Ok(Status::Checking) => {
                if self.hardware.arrival(pid) == Some(unit) {
                    self.hardware.received(pid, Ok(vec![]));
                    if self.hardware.selected == Some(pid) {
                        self.hardware.message =
                            "Checking for Xbox mode on the same USB port…".into();
                    }
                }
                return;
            }
            Ok(Status::Confirmed) => trf!(
                "Xbox mode confirmed on the same USB port · {0}",
                format!("1532:{:04X}", pair.xbox)
            ),
            Ok(Status::Unverified) => {
                tr("Xbox mode could not be confirmed. Check the controller before trying again.")
                    .into()
            }
            Err(error) => notice(error),
        };
        if self.hardware.selected == Some(pid) && self.hardware.arrival(pid) == Some(unit) {
            self.hardware.message = message.clone();
        }
        self.info(format!("{message}\n\n{}", tr(RECOVERY)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected(app: &mut App, pid: u16) -> Unit {
        let unit = Unit::new(pid, b"cable", 1);
        app.page = Screen::Product;
        app.product.select(&PRODUCTS[&pid]);
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        app.hardware.selected = Some(pid);
        let (control, value) = xbox::sample_polling(pid);
        app.hardware.readings = vec![(control, Ok(value), Some(value))];
        unit
    }

    #[test]
    fn shared_controller_cable_requires_a_current_unique_polling_read() {
        let ctx = Context::default();
        let mut app = Box::new(App::workspace(&ctx));
        let pid = 0xa4c;
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        connected(&mut app, pid);
        assert!(app.controller_cable_ready(pid));
        app.hardware.units.push(Unit::new(pid, b"receiver", 2));
        assert!(!app.controller_cable_ready(pid));
        app.hardware.units.clear();
        app.hardware.readings[0].1 = Err("No cable".into());
        assert!(!app.controller_cable_ready(pid));
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            for pid in [0xa4c, 0xa59, 0xa74, 0x1027, 0x1012, 0x1033, 0x1013] {
                app.controller_connection(ui, &PRODUCTS[&pid]);
            }
        });
        connected(&mut app, pid);
        app.hardware.queue_read(pid);
        assert!(!app.controller_cable_ready(pid));
        assert!(script.next_request().is_none());
    }

    #[test]
    fn xbox_physical_recovery_is_available_without_authorizing_a_return() {
        let ctx = Context::default();
        let mut app = Box::new(App::workspace(&ctx));
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        for pid in [0xa43, 0xa3f, 0xa74, 0xa57, 0xa59, 0x1013] {
            connected(&mut app, pid);
            assert!(app.xbox_review(pid).is_none());
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.v3_controller_modes(ui, &PRODUCTS[&pid], false);
            });
        }
        assert!(script.next_request().is_none());
    }

    #[test]
    fn xbox_return_needs_a_live_review_and_confirmation_after_each_attachment() {
        let ctx = Context::default();
        for pid in [0xa45, 0xa4c] {
            let mut app = Box::new(App::workspace(&ctx));
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let unit = connected(&mut app, pid);
            let before = app.library.clone();
            let request = app.xbox_review(pid).unwrap();
            let text = App::xbox_return_confirmation(&request);
            assert!(text.contains("Function + Menu + X") && text.contains("Function + Menu + A"));
            app.confirmation = Some(Job::ReturnXbox(request));
            assert!(!app.online);
            assert!(app.controller_confirmation_ready(app.confirmation.as_ref().unwrap()));
            app.resolve_confirmation(false);
            assert!(script.next_request().is_none());

            let request = app.xbox_review(pid).unwrap();
            app.confirmation = Some(Job::ReturnXbox(request));
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"cable", 2));
            app.resolve_confirmation(true);
            assert!(script.next_request().is_none());
            app.hardware.arrivals.insert(pid, unit);
            app.product.preview = true;
            assert!(app.xbox_review(pid).is_none());
            app.product.preview = false;
            app.hardware.units.push(Unit::new(pid, b"receiver", 2));
            assert!(app.xbox_review(pid).is_none());
            app.hardware.units.clear();
            let reading = app.hardware.readings.pop().unwrap();
            assert!(app.xbox_review(pid).is_none());
            app.hardware.readings.push(reading);
            app.confirmation = Some(Job::ReturnXbox(app.xbox_review(pid).unwrap()));
            app.resolve_confirmation(true);
            let Some((id, Job::ReturnXbox(action), arrival)) = script.next_request() else {
                panic!("missing single approved request")
            };
            assert_eq!((arrival, action.unit()), (Some(unit), unit));
            script.deliver(Some(id), Reply::XboxReturn(unit, Ok(Status::Checking)));
            app.replies();
            assert!(app.hardware.readings.is_empty());
            assert!(app.xbox_review(pid).is_none());
            script.deliver(None, Reply::XboxReturn(unit, Ok(Status::Unverified)));
            app.replies();
            assert!(script.next_request().is_none());
            assert_eq!(app.library, before);
        }
    }
}
