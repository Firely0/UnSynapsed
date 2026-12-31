//! A mic check belongs to one visible editor. It never runs from the tray,
//! an imported setting or a reconnect. Playback requires its own selection.
use super::*;
use crate::catalog::levels::{
    outputs,
    rates::{self, Format},
    surround::recording::{self, Level},
};
use crate::catalog::units::Unit;
use eframe::egui::ProgressBar;
use std::time::Duration;

pub(in crate::ui::product_page) struct Check {
    scope: Id,
    session: recording::Session,
    output: Option<outputs::Key>,
}
fn focused(ctx: &Context) -> bool {
    ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
}
fn feedback(level: Level) -> &'static str {
    match level {
        Level::Silent => "No signal. Check the mic and its mute switch.",
        Level::Quiet => "Quiet signal. Move closer or increase the mic gain.",
        Level::Hot => "Near clipping. Lower the mic gain and try again.",
        Level::Usable => "Usable level. Listen to the sample to check the sound.",
    }
}
#[cfg(target_os = "linux")]
fn stream_rate(ui: &mut Ui, pid: u16, scope: Id) -> u32 {
    let id = scope.with("mic-test-rate");
    let mut rate = ui
        .data(|d| d.get_temp(id))
        .filter(|n| rates::rates(pid).contains(n))
        .unwrap_or(48_000);
    caption(
        ui,
        tr("Test stream rate only. The audio server may resample the microphone."),
    );
    ui.horizontal_wrapped(|ui| {
        for &hz in rates::rates(pid) {
            ui.selectable_value(&mut rate, hz, rates::label(hz));
        }
    });
    ui.data_mut(|d| d.insert_temp(id, rate));
    rate
}
impl App {
    fn mic_test_busy(&self) -> bool {
        self.surround.is_some()
            || self.processing_apps()
            || self.mixer.session.is_some()
            || self.audio_route.active()
    }

    fn test_source(&self, p: &Product) -> Option<(Unit, &Format)> {
        let unit = self.hardware.arrival(p.pid)?;
        if !recording::supported(p.pid)
            || unit.pid != p.pid
            || unit.bluetooth
            || self.hardware.radios.contains_key(&p.pid)
            || self.page != Screen::Product
            || self.product.pid != Some(p.pid)
            || p.tabs().get(self.product.section) != Some(&"Mic")
            || self.product.preview
            || !self.system_levels_visible(p)
        {
            return None;
        }
        Some((unit, self.hardware.rates.1.as_ref()?.as_ref().ok()?))
    }

    pub(super) fn poll_mic_check(&mut self, ctx: &Context) {
        let Some(test) = self.product.mic_check.as_ref() else {
            return;
        };
        let valid = self
            .product
            .pid
            .and_then(|pid| PRODUCTS.get(&pid))
            .is_some_and(|p| {
                self.test_source(p)
                    .is_some_and(|(unit, input)| test.session.matches(unit, input))
                    && self.card_scope(p) == test.scope
            });
        if !valid || self.mic_test_busy() || !focused(ctx) || test.session.expired() {
            self.product.mic_check = None;
            return;
        }
        let test = self.product.mic_check.as_mut().unwrap();
        if let Err(e) = test.session.poll() {
            self.product.mic_check = None;
            self.info(e.to_string());
            return;
        }
        let ms = if test.session.progress().is_some() {
            40
        } else {
            500
        };
        ctx.request_repaint_after(Duration::from_millis(ms));
    }

    pub(super) fn mic_check_card(&mut self, ui: &mut Ui, p: &Product) {
        if crate::catalog::onboard::local::TapInput::supported(p.pid)
            && self.product.mic_check.is_none()
            && !self.product.preview
            && let Some(index) = p
                .tabs()
                .iter()
                .position(|t| t.eq_ignore_ascii_case("Stream Mixer"))
            && ui
                .link(format!("{} · {}", tr("Stream Mixer"), tr("Tap shortcuts")))
                .clicked()
        {
            self.open_section(index);
            return;
        }
        let Some((unit, input)) = self.test_source(p) else {
            return;
        };
        let input = input.clone();
        let scope = self.card_scope(p);
        if self
            .product
            .mic_check
            .as_ref()
            .is_some_and(|test| test.scope != scope || !test.session.matches(unit, &input))
        {
            self.product.mic_check = None;
            return;
        }
        let ready = focused(ui.ctx())
            && ui.is_enabled()
            && self.pending.is_none()
            && self.confirmation.is_none();
        card(ui, |ui| {
            heading(ui, tr("Mic test"));
            ui.label(format!("{} · {}", input.name, rates::label(input.hz)));
            caption(
                ui,
                tr(
                    "Record five seconds in memory. Switching apps or leaving Mic clears the sample. It expires after two minutes.",
                ),
            );
            if self.product.mic_check.is_some() {
                self.mic_sample(ui, ready);
                return;
            }
            if self.mic_test_busy() {
                caption(ui, tr("Stop the preview or audio mixer before starting."));
                return;
            }
            #[cfg(target_os = "linux")]
            let hz = stream_rate(ui, p.pid, scope);
            #[cfg(not(target_os = "linux"))]
            let hz = input.hz;
            let known = rates::rates(p.pid).contains(&hz);
            if !known {
                caption(ui, tr("Choose a supported rate."));
            }
            let record = ui.push_id((scope, "record", &input.id, &input.signature, hz), |ui| {
                primary(ui, tr("Record 5 seconds"), ready && known)
            });
            if record.inner {
                ui.ctx().request_repaint();
                match recording::Session::record(unit, &input, hz) {
                    Ok(session) => {
                        self.product.mic_check = Some(Box::new(Check {
                            scope,
                            session,
                            output: None,
                        }))
                    }
                    Err(e) => self.info(e.to_string()),
                }
            }
        });
        ui.add_space(12.);
    }

    fn mic_sample(&mut self, ui: &mut Ui, ready: bool) {
        let Some(test) = self.product.mic_check.as_ref() else {
            return;
        };
        let report = test.session.report();
        if let Some(progress) = test.session.progress() {
            let text = if report.is_some() {
                tr("Playback")
            } else {
                tr("Recording")
            };
            ui.add(ProgressBar::new(progress).text(format!("{text} · {:.1} s", progress * 5.)));
            if command(ui, tr("Discard")).clicked() {
                self.product.mic_check = None;
            }
            return;
        }
        let Some(report) = report else { return };
        ui.label(format!(
            "{} · {} dBFS · RMS {} dBFS · {}",
            tr("Peak"),
            report.peak,
            report.rms,
            rates::label(test.session.rate())
        ));
        caption(ui, tr(feedback(report.level)));
        let mut selected = test.output;
        if command(ui, tr("Clear sample")).clicked() {
            self.product.mic_check = None;
            return;
        }
        caption(
            ui,
            tr(
                "Choose headphones for playback. The sample plays at up to 15% of its recorded level.",
            ),
        );
        if command(ui, tr("Refresh playback devices")).clicked() {
            self.refresh_speakers();
        }
        let list = match self.output_list() {
            Some(Ok(list)) => list,
            Some(Err(e)) => {
                caption(ui, notice(e));
                return;
            }
            None => return,
        };
        selected = selected.filter(|key| list.available.iter().any(|o| o.key == *key));
        ComboBox::from_id_salt("mic-sample-output")
            .width(ui.available_width().min(380.))
            .truncate()
            .selected_text(selected.map_or(tr("Choose headphones"), |key| list.label(key)))
            .show_ui(ui, |ui| {
                for o in &list.available {
                    ui.selectable_value(&mut selected, Some(o.key), &o.label);
                }
            });
        let test = self.product.mic_check.as_mut().unwrap();
        test.output = selected;
        let play = ui.push_id((test.scope, "play", selected), |ui| {
            primary(ui, tr("Play sample"), ready && selected.is_some())
        });
        if play.inner
            && let Some(output) = selected
            && let Err(e) = test.session.play(output)
        {
            self.info(e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, RawInput, Rect, vec2};

    fn open(ctx: &Context, pid: u16) -> (App, Format) {
        let mut app = App::workspace(ctx);
        let p = &PRODUCTS[&pid];
        app.page = Screen::Product;
        app.product.pid = Some(pid);
        app.product.section = p.tabs().iter().position(|t| *t == "Mic").unwrap();
        app.hardware.selected = Some(pid);
        app.hardware.connected = vec![pid];
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"left", 1));
        let input = Format {
            id: "selected-capture".into(),
            name: "Studio".into(),
            hz: 48_000,
            supported: vec![48_000],
            signature: vec![1],
        };
        app.hardware.rates.1 = Some(Ok(input.clone()));
        assert_eq!(
            app.test_source(p),
            Some((app.hardware.arrival(pid).unwrap(), &input))
        );
        (app, input)
    }
    fn simulated(app: &mut App, pid: u16, input: &Format) {
        app.product.mic_check = Some(Box::new(Check {
            scope: app.card_scope(&PRODUCTS[&pid]),
            session: recording::Session::simulated(
                app.hardware.arrival(pid).unwrap(),
                input.clone(),
            ),
            output: None,
        }));
    }

    #[test]
    fn opening_the_mic_tab_never_starts_a_sample_and_clear_is_local() {
        let ctx = Context::default();
        for pid in [0x56a, 0x56f, 0x58e, 0x5a6] {
            let (mut app, input) = open(&ctx, pid);
            let p = &PRODUCTS[&pid];
            let draw = |app: &mut App, events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        focused: true,
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 980.))),
                        ..Default::default()
                    },
                    |ui| app.mic_check_card(ui, p),
                )
            };
            draw(&mut app, vec![]);
            assert!(app.pending.is_none() && app.product.mic_check.is_none());
            simulated(&mut app, pid, &input);
            app.poll_mic_check(&ctx);
            assert!(app.product.mic_check.as_ref().unwrap().output.is_none());
            super::super::tests::click_label(&mut |e| draw(&mut app, e), "Clear sample");
            assert!(app.product.mic_check.is_none() && app.pending.is_none());
            assert!(app.library.products.is_empty());
        }
    }

    #[test]
    fn mic_check_never_crosses_profile_focus_endpoint_or_usb_arrival() {
        let pid = 0x58e;
        for fault in 0..14 {
            let ctx = Context::default();
            let (mut app, input) = open(&ctx, pid);
            simulated(&mut app, pid, &input);
            match fault {
                0 => app.product.stop_previews(),
                1 => app.product.profile_selected(),
                2 => app.product.switch(1),
                3 => app.hardware.connected.clear(),
                4 => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"left", 2));
                }
                5 => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"right", 1));
                }
                6 => app.hardware.rates.1.as_mut().unwrap().as_mut().unwrap().id = "changed".into(),
                7 => app.product.preview = true,
                9 => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::paired(pid, b"left"));
                }
                10 => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(0x5a6, b"left", 1));
                }
                11 => {
                    app.hardware
                        .rates
                        .1
                        .as_mut()
                        .unwrap()
                        .as_mut()
                        .unwrap()
                        .signature = vec![2];
                }
                12 => app.close_audio_inputs(false),
                13 => app.close_audio_inputs(true),
                _ => {}
            }
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    focused: fault != 8,
                    ..Default::default()
                },
                |_| app.poll_mic_check(&ctx),
            );
            assert!(app.product.mic_check.is_none(), "{fault}");
        }
    }
}
