//! Session-only PipeWire devices. A profile contains DSP settings, never
//! consent to start a microphone or a remembered destination.
use super::*;
use crate::catalog::{
    Control, game_audio,
    levels::{
        Flow, outputs,
        surround::{Mix, Mode, Route, Session, spatial, voice as input},
    },
};
use eframe::egui;

fn offered(p: &Product, tab: &str) -> Option<Flow> {
    if p.bluetooth || !matches!(p.family, "Audio" | "Earbuds" | "Audio earphones") {
        return None;
    }
    match tab {
        "Mic"
            if voice::has_preview(p)
                && panels::for_tab(p.model, "Mic").iter().any(|g| {
                    (g.title == "Mic Equalizer" && !p.controls.contains(&Control::MicEq))
                        || g.fields
                            .iter()
                            .any(|f| voice::local_effect(p, &g.title, &f.label))
                }) =>
        {
            Some(Flow::Capture)
        }
        "Sound" | "Enhancement" | "EQ" | "Demo"
            if spatial::supported(p.pid)
                || (game_audio::equalizer(p.model).is_some()
                    && !p.controls.contains(&Control::PlaybackEq))
                || (game_audio::Output.available(p.model)
                    && (!game_audio::Output.native(p)
                        || ["Center Focus", "Voice Clarity", "Sound Normalization"]
                            .iter()
                            .any(|t| headphones::monitored(p, t)))) =>
        {
            Some(Flow::Playback)
        }
        _ => None,
    }
}

/// The offline inventory only includes cards on reachable settings tabs.
pub(crate) fn app_audio_routes(p: &Product, tabs: &[&str]) -> Vec<&'static str> {
    [(Flow::Playback, "playback"), (Flow::Capture, "microphone")]
        .into_iter()
        .filter(|(flow, _)| tabs.iter().any(|tab| offered(p, tab) == Some(*flow)))
        .map(|(_, name)| name)
        .collect()
}

fn choose_output(ui: &mut Ui, list: &outputs::List, pid: u16) -> Option<Route> {
    let id = egui::Id::new(("app-output", pid));
    let mut choices = list.available.iter().filter(|o| o.pid == Some(pid));
    let Some(first) = choices.next() else {
        caption(
            ui,
            tr("Connect the headset by USB or its receiver to select a playback device."),
        );
        return None;
    };
    let rear = if choices.next().is_none() {
        ui.label(&first.label);
        Some(first.key)
    } else {
        let mut selected = ui.data(|d| d.get_temp::<outputs::Key>(id)).filter(|key| {
            list.available
                .iter()
                .any(|o| o.pid == Some(pid) && o.key == *key)
        });
        egui::ComboBox::from_id_salt(id)
            .width(ui.available_width().min(350.))
            .truncate()
            .selected_text(selected.map_or(tr("Choose output"), |key| list.label(key)))
            .show_ui(ui, |ui| {
                for device in list.available.iter().filter(|o| o.pid == Some(pid)) {
                    ui.selectable_value(&mut selected, Some(device.key), &device.label);
                }
            });
        if let Some(selected) = selected {
            ui.data_mut(|d| d.insert_temp(id, selected));
        }
        selected
    };
    rear.map(|key| Route {
        pid,
        rear: Some(key),
        ..Default::default()
    })
}

impl App {
    pub(super) fn app_mix(&self, p: &Product, form: &Form, mode: Mode) -> Mix {
        if mode == Mode::Mic {
            // Preview attenuates the live mic in the user's headphones.
            // A virtual mic feeds another app at normal gain instead.
            Mix {
                rear: 100,
                ..voice::mix(p, form)
            }
        } else {
            self.tuned(p, form, Mode::Live)
        }
    }
    pub(in crate::ui) fn poll_app_audio(&mut self, ctx: &Context) {
        if self.app_audio.is_empty() {
            return;
        }
        let mut errors = vec![];
        self.app_audio.retain(|flow, s| {
            let pid = s.route.pid;
            let profile = PRODUCTS
                .get(&pid)
                .and_then(|p| self.library.products.get(&p.model))
                .map_or("Default", |p| p.selected.as_str());
            if profile != s.profile
                || !self.hardware.connected.contains(&pid)
                || (*flow == Flow::Capture && !self.hardware.mixer.mic_still_selected(s.route))
            {
                s.stop();
            }
            match s.poll() {
                Some(Err(e)) => {
                    errors.push(format!("{} processing stopped. {e:#}", flow.label()));
                    false
                }
                Some(Ok(())) => false,
                None => true,
            }
        });
        if !errors.is_empty() {
            self.info(errors.join("\n"));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }

    pub(super) fn app_audio_card(&mut self, ui: &mut Ui, p: &Product, tab: &str, form: &Form) {
        let Some(flow) = offered(p, tab) else {
            return;
        };
        let mic = flow == Flow::Capture;
        let mode = if mic { Mode::Mic } else { Mode::Live };
        card(ui, |ui| {
            heading(
                ui,
                if mic {
                    tr("Mic processing for apps")
                } else {
                    tr("Audio processing for apps")
                },
            );
            caption(
                ui,
                if mic {
                    tr(
                        "Start your microphone, then select UnSynapsed Mic in your voice app for mic EQ and effects. Closing the window stops this input.",
                    )
                } else if p.controls.contains(&Control::PlaybackEq) {
                    tr(
                        "Select UnSynapsed Audio in your game or music app for local effects. Device EQ still runs on the headset.",
                    )
                } else {
                    tr(
                        "Select UnSynapsed Audio as the output in your game or music app to hear local effects.",
                    )
                },
            );
            if let Some(session) = self.app_audio.get(&flow) {
                ui.horizontal_wrapped(|ui| {
                    if command(
                        ui,
                        if mic {
                            tr("Stop app mic")
                        } else {
                            tr("Stop app audio")
                        },
                    )
                    .clicked()
                    {
                        session.stop();
                    }
                    if session.route.pid != p.pid {
                        caption(ui, tr("Processing another device."));
                    } else if session.opened() {
                        caption(
                            ui,
                            if mic {
                                tr("UnSynapsed Mic is active.")
                            } else {
                                tr("UnSynapsed Audio is active.")
                            },
                        );
                    } else {
                        ui.spinner();
                    }
                });
                return;
            }
            if self.surround.is_some() || self.mixer.session.is_some() || self.audio_route.active()
            {
                caption(ui, tr("Stop the preview or audio mixer before starting."));
                return;
            }
            let route = if mic {
                match self.hardware.mixer.preview_channel(p.pid) {
                    Some(channel) if channel.muted != Some(true) => {
                        ui.label(&channel.label);
                        Some(input::input_route(p.pid, channel))
                    }
                    Some(_) => {
                        caption(ui, tr("Unmute your headset microphone first."));
                        None
                    }
                    None => {
                        caption(ui, tr("Select the USB microphone under Microphone below."));
                        None
                    }
                }
            } else {
                if self.output_list().is_none() {
                    self.refresh_speakers();
                }
                match self.output_list() {
                    Some(Ok(list)) => choose_output(ui, list, p.pid),
                    Some(Err(e)) => {
                        caption(ui, notice(e));
                        None
                    }
                    None => {
                        ui.spinner();
                        None
                    }
                }
            };
            ui.horizontal_wrapped(|ui| {
                let ready =
                    route.is_some() && self.confirmation.is_none() && self.pending.is_none();
                if primary(
                    ui,
                    if mic {
                        tr("Start app mic")
                    } else {
                        tr("Start app audio")
                    },
                    ready,
                ) && let Some(route) = route
                {
                    let profile = self
                        .library
                        .products
                        .get(&p.model)
                        .map_or("Default", |v| v.selected.as_str())
                        .to_owned();
                    match Session::start_processed(route, profile, self.app_mix(p, form, mode)) {
                        Ok(s) => {
                            self.app_audio.insert(flow, s);
                        }
                        Err(e) => self.info(format!("{e:#}")),
                    }
                }
                if !mic && command(ui, tr("Refresh outputs")).clicked() {
                    self.refresh_speakers();
                }
            });
            caption(ui, tr("Requires PipeWire, pipewire-pulse and pw-cat."));
        });
        ui.add_space(12.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_routes_use_real_panels_and_never_duplicate_hardware_eq() {
        let mut counts = [0; 2];
        let app = App::workspace(&Context::default());
        for p in PRODUCTS.values() {
            if p.bluetooth {
                assert!(offered(p, "Sound").is_none() && offered(p, "Mic").is_none());
            }
            if offered(p, "Sound") == Some(Flow::Playback) {
                counts[0] += 1;
                let mix = app.app_mix(p, &Form::default(), Mode::Live);
                assert!(mix.valid());
                if p.controls.contains(&Control::PlaybackEq) {
                    assert_eq!(mix.headphones.unwrap().eq, [0; 10]);
                }
            }
            if offered(p, "Mic") == Some(Flow::Capture) {
                counts[1] += 1;
                assert!(input::supported(p.pid));
                let mix = app.app_mix(p, &Form::default(), Mode::Mic);
                assert!(mix.valid() && mix.mic.is_some() && mix.rear == 100);
            }
        }
        assert!(counts.iter().all(|n| *n > 10));
        for pid in [
            0x057c, 0x057d, 0x0a54, 0x0a5b, 0x1021, 0x1022, 0x05a4, 0x05b6, 0x05b2, 0x05b3,
        ] {
            assert_eq!(offered(&PRODUCTS[&pid], "Mic"), None, "{pid:04x}");
        }
    }

    #[test]
    fn pro_2023_applies_both_enhancement_pages_and_mic_curve_only_on_request() {
        let app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x555];
        assert_eq!(offered(p, "Enhancement"), Some(Flow::Playback));
        assert_eq!(offered(p, "Mic"), Some(Flow::Capture));
        let mut form = Form::default();
        form.set(
            key("Enhancement", "Bass Boost", "Enabled"),
            Preference::Toggle(true),
        );
        form.set(
            key("Enhancement", "Bass Boost", "Bass Boost"),
            Preference::Number(65),
        );
        form.set(
            key("Mic", "Enhancements", "Vocal Clarity"),
            Preference::Toggle(true),
        );
        form.set(
            key("Mic", "Enhancements", "Vocal Clarity Level"),
            Preference::Number(40),
        );
        let panel = panels::for_tab(p.model, "Mic")
            .iter()
            .find(|g| g.title == "Mic Equalizer")
            .unwrap();
        let mut eq = crate::equalizer::Editor::open("Mic", panel, |_| None).unwrap();
        assert!(eq.select("", "Broadcast"));
        for (k, v) in eq.preferences() {
            form.set(k, v);
        }
        let playback = app.app_mix(p, &form, Mode::Live).headphones.unwrap();
        assert_eq!(playback.bass, 65);
        assert_eq!(playback.eq, [0; 10]);
        let mic = app.app_mix(p, &form, Mode::Mic).mic.unwrap();
        assert_eq!(mic.clarity, 40);
        assert!(mic.eq.iter().any(|v| *v != 0));
        assert!(app.app_audio.is_empty());
    }
}
