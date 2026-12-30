//! Seat pulses are an independent approval. The meter card alone never
//! chooses a device, starts a pulse or changes a device setting.
use super::*;
use crate::catalog::{
    Control, PRODUCTS, Value,
    freyja::{IMPACT_ENABLED, ImpactTarget, Zone},
    units::Unit,
};

#[cfg(test)]
mod tests;

const FIRST: &str =
    "Start Audio Meter with Energy colors in Settings > Lighting. Wait for calibration.";
const WARNING: &str = "A sudden sound from any app can trigger a short pulse in one zone. This session ends after 15 minutes or when Audio Meter stops.";
const LIMITS: &str = "Choose a zone at 1–50% with device intensity 1–3 of 6. Up to four pulses in ten seconds. Settings stay unchanged.";
const START: &str = "Start impact pulses";
const STOP: &str = "Stop impact pulses";

impl hardware::Browser {
    fn checked_level(&self, control: Control) -> Option<Value> {
        let mut matches = self.readings.iter().filter(|(c, _, _)| *c == control);
        let (_, Ok(actual), Some(edit)) = matches.next()? else {
            return None;
        };
        (matches.next().is_none() && actual == edit).then_some(*actual)
    }

    fn impact_target(&self, unit: Unit, zone: Zone) -> Option<ImpactTarget> {
        let pid = unit.pid;
        if self.selected != Some(pid) || self.seat_arrival(pid) != Some(unit) {
            return None;
        }
        let Value::Haptics {
            enabled: true,
            level,
        } = self.checked_level(Control::Haptics)?
        else {
            return None;
        };
        let Value::Monitor(region) = self.checked_level(Control::HapticZone(zone))? else {
            return None;
        };
        let target = ImpactTarget {
            unit,
            zone,
            level,
            region,
        };
        target.eligible().then_some(target)
    }
}

fn levels(ui: &mut Ui, target: ImpactTarget) {
    ui.label(format!("{} · {} / 6", tr("Haptic intensity"), target.level));
    ui.label(format!("{} · {}%", tr(target.zone.name()), target.region));
}

impl App {
    pub(in crate::ui) fn live_impacts(&mut self, ui: &mut Ui, target: ImpactTarget) {
        // Leave room for accents above the first line of the live status.
        ui.add_space(4.);
        ui.strong(tr(IMPACT_ENABLED));
        ui.label(PRODUCTS[&target.unit.pid].name);
        if let Some(run) = &self.game_lights.meter.running {
            ui.label(&run.label);
        }
        levels(ui, target);
        caption(ui, tr(WARNING));
        if command(ui, tr(STOP)).clicked() {
            self.freyja.stop();
            self.hardware.message = "Audio pulses stopped.".into();
        }
    }

    pub(in crate::ui) fn impact_options(&mut self, ui: &mut Ui, unit: Unit, ready: bool) -> bool {
        FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show(ui);
        let can_start = ready
            && !self.freyja.active()
            && self.freyja.ready()
            && self.meter_visible(ui.ctx())
            && ui.input(|i| i.focused && i.viewport().focused != Some(false))
            && self.pending.is_none()
            && !self.writes.in_progress()
            && self.hardware.reading.is_none();
        let meter = &mut self.game_lights.meter;
        let Some(run) = meter
            .running
            .as_mut()
            .filter(|_| meter.mode == Mode::Energy)
        else {
            caption(ui, tr(FIRST));
            return false;
        };
        ui.strong(&run.label);
        let available = run.session.accepts_impacts();
        if !available {
            run.zone = None;
            let reason = match run.status {
                Status::Live { signal, .. } if signal.energy().is_some_and(|e| e.too_loud()) => {
                    meter::LOUD
                }
                Status::Live {
                    sounding: false, ..
                } => meter::QUIET,
                Status::Ended(reason) => reason,
                _ => FIRST,
            };
            caption(ui, tr(reason));
            return false;
        }
        caption(ui, tr(WARNING));
        caption(ui, tr(LIMITS));
        if let Some(t) = run.zone
            && self.hardware.impact_target(unit, t.zone) != Some(t)
        {
            run.zone = None;
        }
        for zone in Zone::ALL {
            let target = self.hardware.impact_target(unit, zone);
            let selected = target.is_some() && target == run.zone;
            if ui
                .add_enabled(
                    can_start && target.is_some(),
                    RadioButton::new(selected, tr(zone.name())),
                )
                .clicked()
            {
                run.zone = target;
            }
        }
        if let Some(target) = run.zone {
            levels(ui, target);
        }
        if primary(ui, tr(START), can_start && run.zone.is_some())
            && let Some(target) = run.zone.take()
        {
            match self.freyja.impact_request(&run.session, target) {
                Ok(request) => self.send(Job::Freyja(request)),
                Err(e) => self.hardware.message = e.to_string(),
            }
            return true;
        }
        false
    }
}
