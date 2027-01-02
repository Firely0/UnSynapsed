use super::*;
use screens::{Action, Request, View, hz};

// The RZR video path and USB lighting stand can appear independently.
// These labels describe the last inspection. They are never edit targets.
pub(super) fn connections(ui: &mut Ui, links: &crate::catalog::display::Connections) {
    let status = |connected| {
        if connected {
            tr("Connected")
        } else {
            tr("Unavailable")
        }
    };
    compact_card(ui, |ui| {
        caption(
            ui,
            format!(
                "{} · {}",
                tr("OS display"),
                links.display.as_deref().unwrap_or(tr("Unavailable"))
            ),
        );
        caption(
            ui,
            format!(
                "{} · {}   |   DDC/CI · {}",
                tr("Video connection"),
                links.input.unwrap_or(tr("Unavailable")),
                status(links.picture)
            ),
        );
        caption(
            ui,
            format!("{} · {}", tr("USB lighting stand"), status(links.stand)),
        );
    });
}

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
    if v.check_panel_separately() {
        caption(
            ui,
            tr(
                "BOE panel detected. Ask Razer Support to check the panel firmware for this laptop separately.",
            ),
        );
    }
    ui.label(tr("OS refresh rates"));
    ui.add_enabled_ui(!v.battery, |ui| {
        ui.horizontal_wrapped(|ui| {
            for &n in &screen.rates {
                if ui
                    .add_enabled(
                        v.rate_allowed(n),
                        Button::selectable(n == screen.rate, hz(n)),
                    )
                    .clicked()
                    && n != screen.rate
                {
                    action = Some(Action::Try(n));
                }
            }
        });
    });
    if screen.rates.iter().any(|&n| !v.rate_allowed(n)) {
        caption(
            ui,
            tr("Rates outside the supported list for this panel are unavailable."),
        );
    }
    if let Some(rate) = v.panel_rate() {
        caption(ui, trf!("Panel variant rate · {0}", hz(rate)));
    }
    if screen.rates.len() == 1 {
        caption(ui, tr("Only one rate is available at this resolution."));
    }
    if screens::handles(v.pid, screens::DISPLAY)
        && let Some(low) = v.battery_rate()
    {
        let mut battery = v.battery;
        ui.add_enabled_ui(v.battery_ready() || v.battery, |ui| {
            if check_option(ui, &mut battery, trf!("Use {0} on battery", hz(low))).changed() {
                action = Some(Action::Battery(battery));
            }
        });
        if v.battery {
            caption(
                ui,
                tr("Returns to the desktop rate on AC power. Turn off the rule to change rates."),
            );
        } else if !v.battery_ready() {
            caption(
                ui,
                tr("Select a higher refresh rate to use a separate battery setting."),
            );
        }
    }
    action
}

fn colors(ui: &mut Ui, v: &View) -> Option<Action> {
    color_choices(
        ui,
        v.pid,
        v.panel.signal,
        v.panel.colors.as_ref().map_err(String::as_str),
        v.testing.is_none(),
    )
}
fn color_choices(
    ui: &mut Ui,
    pid: u16,
    signal: Option<screens::Signal>,
    profiles: Result<&screens::Profiles, &str>,
    ready: bool,
) -> Option<Action> {
    if screens::handles(pid, screens::ICC) {
        ui.strong(format!("{} · {}", tr("Panel preset"), tr("Unavailable")));
        caption(
            ui,
            tr(
                "Use the laptop’s calibration software to check which panel presets are available and active.",
            ),
        );
        ui.label(
            [
                tr("Native"),
                "DCI-P3",
                "sRGB",
                "Rec. 709",
                tr("Adobe RGB"),
                tr("Custom"),
            ]
            .join(" · "),
        );
        ui.separator();
    }
    if let Some(mode) = signal {
        ui.label(format!("{} · {}", tr("OS color mode"), tr(mode.label())));
    }
    ui.label(tr("Active ICC profile"));
    let profiles = match profiles {
        Ok(list) => list,
        Err(e) => {
            caption(ui, notice(e));
            return None;
        }
    };
    if let Some(reason) = profiles.read_only {
        ui.label(screens::friendly(&profiles.current));
        caption(ui, notice(reason));
        return None;
    }
    let mut action = None;
    ui.add_enabled_ui(ready, |ui| {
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

#[cfg(all(test, not(target_os = "macos")))]
#[test]
fn an_icc_filename_never_confirms_the_panel_preset() {
    let ctx = Context::default();
    let active = screens::Profiles {
        names: vec!["Native.icm".into()],
        current: "Native.icm".into(),
        read_only: Some("Use standard color mode for ICC profile switching."),
    };
    for (pid, presets) in [
        (0x02b6, true),
        (0x02c7, true),
        (0x02e1, true),
        (0x029e, false),
    ] {
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(320.);
            assert!(
                color_choices(ui, pid, Some(screens::Signal::Wide), Ok(&active), true).is_none()
            );
        });
        let has = |part: &str| {
            frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(part)))
        };
        assert_eq!(has(tr("Panel preset")), presets);
        assert_eq!(has(tr("Unavailable")), presets);
        assert!(has(tr("Active ICC profile")) && has("Native.icm"));
        assert!(has(tr("Wide color gamut")));
    }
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
            && !self.hardware.display_rows().is_empty()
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
        if laptop
            && choice.is_none()
            && v.panel.rates.iter().filter(|&&r| v.rate_allowed(r)).count() <= 1
        {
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

#[cfg(all(test, any(windows, target_os = "linux")))]
#[test]
fn raptor_picture_and_stand_labels_survive_independent_failures_and_reset_on_reselection() {
    use crate::catalog::display::{Connections, FAST, STANDARD};
    let ctx = Context::default();
    let mut app = Box::new(App::workspace(&ctx));
    app.hardware.connected = vec![FAST, STANDARD];
    app.hardware.select(FAST);
    for (panel, picture, stand) in [
        (true, true, false),
        (false, false, true),
        (true, false, true),
        (true, true, true),
    ] {
        let links = Connections {
            pid: FAST,
            display: panel.then(|| "DISPLAY4".into()),
            input: panel.then_some("HDMI"),
            picture,
            stand,
        };
        app.hardware.display_connections(links.clone());
        let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(300.);
            connections(ui, app.hardware.display_links.as_ref().unwrap());
        });
        let has = |part: &str| {
            output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(part)))
        };
        let label = |connected| {
            if connected {
                tr("Connected")
            } else {
                tr("Unavailable")
            }
        };
        assert_eq!(has("DISPLAY4"), panel);
        assert_eq!(has("HDMI"), panel);
        assert!(has(&format!("DDC/CI · {}", label(picture))));
        assert!(has(&format!(
            "{} · {}",
            tr("USB lighting stand"),
            label(stand)
        )));
        assert!(app.pending.is_none());
        app.hardware.select(STANDARD);
        app.hardware.display_connections(links);
        assert!(app.hardware.display_links.is_none());
        app.hardware.select(FAST);
    }
    app.hardware.display_connections(Connections {
        pid: FAST,
        display: None,
        input: None,
        picture: false,
        stand: true,
    });
    app.hardware
        .received(FAST, Err("Controller disconnected".into()));
    assert!(app.hardware.display_links.is_none());
}
