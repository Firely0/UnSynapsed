use super::*;
use screens::{Action, Request, View, hz};

fn rates(ui: &mut Ui, v: &View) -> Option<Action> {
    let screen = &v.panel;
    let mut action = None;
    ui.label(format!(
        "{} × {}  ·  {}",
        screen.size.0,
        screen.size.1,
        hz(screen.rate)
    ));
    if let Some(until) = v.testing {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
        let secs = until
            .saturating_duration_since(std::time::Instant::now())
            .as_secs_f32()
            .ceil() as u64;
        ui.label(trf!("Keep this refresh rate? Reverting in {0} s.", secs));
        ui.horizontal_wrapped(|ui| {
            if primary(ui, tr("Keep"), secs > 0) {
                action = Some(Action::Keep)
            }
            if command(ui, tr("Revert")).clicked() {
                action = Some(Action::Revert)
            }
        });
        return action;
    }
    ui.add_enabled_ui(!v.battery, |ui| {
        ui.horizontal_wrapped(|ui| {
            for &n in &screen.rates {
                if ui.selectable_label(n == screen.rate, hz(n)).clicked() && n != screen.rate {
                    action = Some(Action::Try(n));
                }
            }
        });
    });
    if screen.rates.len() == 1 {
        caption(ui, tr("Only one rate is available at this resolution."));
    }
    if screens::handles(v.pid, screens::DISPLAY)
        && let Some(low) = screen.battery()
    {
        let mut battery = v.battery;
        ui.add_enabled_ui(screen.rate > low || v.battery, |ui| {
            if ui
                .checkbox(&mut battery, trf!("Use {0} on battery", hz(low)))
                .changed()
            {
                action = Some(Action::Battery(battery));
            }
        });
        if v.battery {
            caption(
                ui,
                tr("Returns to the desktop rate on AC power. Turn off the rule to change rates."),
            );
        } else if screen.rate <= low {
            caption(
                ui,
                tr("Select a higher refresh rate to use a separate battery setting."),
            );
        }
    }
    action
}

fn colors(ui: &mut Ui, v: &View) -> Option<Action> {
    let profiles = match &v.panel.colors {
        Ok(list) => list,
        Err(e) => {
            caption(ui, notice(e));
            return None;
        }
    };
    let mut action = None;
    ui.label(tr("Display profile"));
    ui.add_enabled_ui(v.testing.is_none(), |ui| {
        ComboBox::from_id_salt("display-profiles")
            .selected_text(screens::friendly(&profiles.current))
            .truncate()
            .width(ui.available_width().min(380.))
            .show_ui(ui, |ui| {
                ui.set_max_width(360.);
                for (idx, name) in profiles.names.iter().enumerate() {
                    let active = name == &profiles.current;
                    if ui
                        .selectable_label(active, screens::friendly(name))
                        .on_hover_text(name)
                        .clicked()
                        && !active
                    {
                        action = Some(Action::Profile(idx))
                    }
                }
            });
    });
    if profiles.names.len() == 1 {
        caption(
            ui,
            tr("This is the only profile associated with this display."),
        )
    }
    action
}

impl App {
    fn open_display_settings(&mut self, ui: &mut Ui) {
        let pane = crate::launcher::properties::Pane::Display;
        if ui.link(tr(pane.label())).clicked()
            && let Err(err) = pane.open()
        {
            self.info(format!("Could not open display settings. {err}"));
        }
    }

    pub(super) fn display_card(&mut self, ui: &mut Ui, p: &Product, name: &str) {
        let laptop = screens::laptop_rate(p.pid) == Some(name);
        let online = self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid)
            && !self.product.preview
            && !self.catalog_preview(p.pid);
        let may_change = online && self.pending.is_none();
        if laptop
            && online
            && !self.hardware.readings.is_empty()
            && ui
                .add_enabled_ui(may_change && !self.hardware.pending_read(p.pid), |ui| {
                    small(ui, tr("Refresh display modes"))
                })
                .inner
                .clicked()
        {
            self.hardware.queue_read(p.pid);
            return;
        }
        let v = match self
            .hardware
            .screen
            .as_ref()
            .filter(|_| self.hardware.selected == Some(p.pid))
        {
            Some(Ok(v)) if v.pid == p.pid => v,
            Some(Err(e)) => {
                caption(ui, notice(e));
                if laptop {
                    self.open_display_settings(ui);
                }
                return;
            }
            _ => {
                caption(ui, tr("Read controls to check this display."));
                return;
            }
        };
        let choice = ui
            .add_enabled_ui(may_change, |ui| match name {
                screens::DISPLAY | screens::RATE | screens::MONITOR_RATE => rates(ui, v),
                _ => colors(ui, v),
            })
            .inner;
        if laptop && choice.is_none() && v.panel.rates.len() == 1 {
            self.open_display_settings(ui);
            return;
        }
        if let Some(action) = choice {
            let job = Job::Screen(Box::new(Request {
                action,
                before: *v.clone(),
            }));
            if matches!(action, Action::Profile(_) | Action::Battery(true)) {
                self.confirmation = Some(job);
            } else {
                self.send(job);
            }
        }
    }
}
