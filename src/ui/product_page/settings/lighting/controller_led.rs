//! Local editor changes stay local. Read the actual active controller
//! slot, review one saved setting and compare it again on confirmation.
use super::*;
use crate::catalog::{
    gamepad::lighting::{PID, Request, Review, Source, View},
    units::Unit,
};

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}
fn effect(value: Value) -> String {
    match value {
        Value::Effect(0, _) => tr("Off").into(),
        Value::Effect(1, color) => format!("{} {}", tr("Static"), hex(color)),
        Value::Effect(3, _) | Value::Preset(presets::Preset::Spectrum(_)) => {
            let speed = match value {
                Value::Preset(presets::Preset::Spectrum(1)) => "Fast",
                Value::Preset(presets::Preset::Spectrum(3)) => "Slow",
                _ => "Medium",
            };
            format!("{} · {}", tr("Spectrum Cycling"), tr(speed))
        }
        _ => tr("Unavailable").into(),
    }
}

impl App {
    fn controller_led_source(&self) -> Option<Source> {
        let h = &self.hardware;
        let unit = h.arrival(PID)?;
        if self.page != Screen::Product
            || !self.product.opened(PID)
            || self.product.preview
            || self.catalog_preview(PID)
            || PRODUCTS[&PID].tabs().get(self.product.section) != Some(&"Lighting")
            || self.product.memory.open
            || !self.inventory_available()
            || h.pending_read(PID)
            || h.selected != Some(PID)
            || !h.connected.contains(&PID)
            || h.radios.contains_key(&PID)
            || !h.allows_lighting(PID)
        {
            return None;
        }
        let mut sources = h.readings.iter().filter_map(|(control, value, _)| {
            Source::from_reading(unit, *control, *value.as_ref().ok()?)
        });
        let source = sources.next()?;
        if sources.next().is_some()
            || self
                .active_catalog_slot(PID)
                .is_some_and(|id| id != source.slot())
        {
            return None;
        }
        Some(source)
    }

    fn controller_led_change(
        &self,
        view: View,
        level: bool,
        replace: Option<usize>,
    ) -> anyhow::Result<Option<Request>> {
        match self.saved_lighting(PID, level) {
            Some(Value::Brightness(raw)) if level => view.brightness(percent(raw)),
            Some(value) if !level => view.lighting(value, replace),
            _ => Ok(None),
        }
    }

    pub(in crate::ui::product_page::settings) fn controller_led_card(&mut self, ui: &mut Ui) {
        if self.catalog_preview(PID) || !self.hardware.connected.contains(&PID) {
            return;
        }
        card(ui, |ui| {
            heading(ui, tr("Device lighting"));
            let Some(source) = self.controller_led_source() else {
                self.product.controller_led = None;
                caption(ui, tr("Read controls first"));
                return;
            };
            let ready = self.scene_ready();
            ui.horizontal_wrapped(|ui| {
                caption(ui, trf!("Onboard slot {0} is active.", source.slot()));
                if primary(ui, tr("Read controller lighting"), ready) {
                    self.product.controller_led = None;
                    self.send(Job::ControllerLed(Request::read(source)));
                }
            });
            caption(
                ui,
                tr(
                    "Edit the local profile below, then review one saved setting for the active controller slot.",
                ),
            );
            let Some(view) = self.product.controller_led.filter(|v| v.source() == source) else {
                return;
            };
            if !view.fresh() {
                caption(ui, tr("Read the controller lighting again."));
                return;
            }
            for level in [true, false] {
                let (label, observed) = if level {
                    (tr("Brightness"), view.level().map(|n| format!("{n}%")))
                } else {
                    (tr("Effects"), view.effect().map(effect))
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    let Some(value) = observed else {
                        caption(ui, tr("Unavailable"));
                        return;
                    };
                    caption(ui, trf!("On device · {0}", value));
                    match self.controller_led_change(view, level, None) {
                        Ok(Some(request)) => {
                            let next = match request.review() {
                                Some(Review::Brightness(_, v)) => format!("{v}%"),
                                Some(Review::Effect(_, v)) => effect(v),
                                None => return,
                            };
                            if primary(ui, &trf!("Apply saved {0}", next), ready) {
                                self.confirmation = Some(Job::ControllerLed(request));
                            }
                        }
                        Err(error) => {
                            caption(ui, notice(error.to_string()));
                            if !level
                                && ready
                                && view.colors().is_some_and(|c| c.len() == 8)
                                && self
                                    .controller_led_change(view, false, Some(0))
                                    .ok()
                                    .flatten()
                                    .is_some()
                            {
                                ui.menu_button(tr("Review save"), |ui| {
                                    for (index, &color) in
                                        view.colors().unwrap_or_default().iter().enumerate()
                                    {
                                        if command(ui, format!("{} · {}", index + 1, hex(color)))
                                            .clicked()
                                            && let Ok(Some(request)) =
                                                self.controller_led_change(view, false, Some(index))
                                        {
                                            ui.close();
                                            self.confirmation = Some(Job::ControllerLed(request));
                                        }
                                    }
                                });
                            }
                        }
                        Ok(None) => {}
                    }
                });
            }
        });
    }

    pub(in crate::ui) fn controller_led_confirmation(request: &Request) -> String {
        let (label, before, after) = match request.review() {
            Some(Review::Brightness(a, b)) => (tr("Brightness"), format!("{a}%"), format!("{b}%")),
            Some(Review::Effect(a, b)) => (tr("Effects"), effect(a), effect(b)),
            None => return tr("Read the controller lighting again.").into(),
        };
        let mut message = format!(
            "{}\n\n{} · {} → {}",
            trf!(
                "Save this change to controller slot {0}?",
                request.source().slot()
            ),
            label,
            before,
            after
        );
        if let Some((_, color)) = request.replaced() {
            message.push_str(&format!(
                "\n\n{}",
                trf!("This replaces custom color {0}.", hex(color))
            ));
        }
        message
    }
    pub(in crate::ui) fn approve_controller_led(&mut self, request: &mut Request) -> bool {
        let level = matches!(request.review(), Some(Review::Brightness(..)));
        if self.scene_ready()
            && self.controller_led_source() == Some(request.source())
            && let Some(view) = self.product.controller_led
            && let Ok(Some(current)) =
                self.controller_led_change(view, level, request.replaced().map(|(index, _)| index))
            && request.same_review(&current)
            && request.approve(view)
        {
            self.product.controller_led = None;
            true
        } else {
            self.info("Read the controller lighting again.");
            false
        }
    }
    pub(in crate::ui) fn controller_led_received(
        &mut self,
        unit: Unit,
        writing: bool,
        result: Result<View, String>,
    ) {
        if self.hardware.arrival(PID) != Some(unit) {
            return;
        }
        match result {
            Ok(view) if self.controller_led_source() == Some(view.source()) => {
                self.product.controller_led = Some(view);
                if writing {
                    self.hardware.message = tr("Controller lighting verified.").into();
                }
            }
            Ok(_) => {}
            Err(error) => {
                self.product.controller_led = None;
                self.info(notice(error));
            }
        }
    }
}
