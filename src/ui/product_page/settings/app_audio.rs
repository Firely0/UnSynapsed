//! Session-only app processing. A profile contains DSP settings, never
//! consent to start a microphone or a remembered destination.
use super::*;
use crate::catalog::{
    Control, game_audio,
    levels::{
        Flow, outputs,
        surround::{Mix, Mode, Route, Session, blade, clients, spatial, voice as input},
    },
};
use eframe::egui;

#[cfg(any(windows, target_os = "macos"))]
pub(in crate::ui) mod picker;

fn offered(p: &Product, tab: &str) -> Option<Flow> {
    if blade::supported(p.pid) {
        return (cfg!(any(windows, target_os = "linux"))
            && headphones::local_eq(p)
            && game_audio::equalizer(p.model).is_some_and(|(section, _)| section == tab))
        .then_some(Flow::Playback);
    }
    if p.bluetooth
        || !(matches!(p.family, "Audio" | "Earbuds" | "Audio earphones")
            || (tab == "Mic" && input::seiren_v2(p.pid)))
    {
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

fn choose_output(
    ui: &mut Ui,
    list: &outputs::List,
    pid: u16,
    blade: Option<blade::Port>,
) -> Option<(Route, String)> {
    let template = Route {
        pid,
        blade,
        ..Default::default()
    };
    let id = egui::Id::new(("app-output", pid, blade));
    let mut choices = list.available.iter().filter(|o| template.render_output(o));
    let Some(first) = choices.next() else {
        caption(
            ui,
            if blade::supported(pid) {
                tr(
                    "This Blade’s audio port could not be verified. Check the output and refresh devices.",
                )
            } else {
                tr("Connect the headset by USB or its receiver to select a playback device.")
            },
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
                .any(|o| template.render_output(o) && o.key == *key)
        });
        egui::ComboBox::from_id_salt(id)
            .width(ui.available_width().min(350.))
            .truncate()
            .selected_text(selected.map_or(tr("Choose output"), |key| list.label(key)))
            .show_ui(ui, |ui| {
                for device in list.available.iter().filter(|o| template.render_output(o)) {
                    ui.selectable_value(&mut selected, Some(device.key), &device.label);
                }
            });
        if let Some(selected) = selected {
            ui.data_mut(|d| d.insert_temp(id, selected));
        }
        selected
    };
    rear.map(|key| {
        (
            Route {
                rear: Some(key),
                ..template
            },
            list.label(key).to_owned(),
        )
    })
}

fn active_effects(mix: Mix) -> Vec<&'static str> {
    let gates = if let Some(p) = mix.mic {
        if p.limiter || p.high_pass {
            return [
                (p.high_pass, voice::LOCAL_HIGH_PASS),
                (p.limiter, voice::LOCAL_LIMITER),
            ]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
        }
        [
            (p.eq != [0; 10], "Mic Equalizer"),
            (p.denoise > 0, "Mic Noise Cancellation"),
            (p.gate.is_some(), "Voice Gate"),
            (p.clarity > 0, "Vocal Clarity"),
            (p.normalize > 0, "Volume Normalization"),
        ]
    } else if let Some(p) = mix.headphones {
        [
            (p.eq != [0; 10], "Audio Equalizer"),
            (p.enabled, "Spatial Audio"),
            (p.bass > 0, "Bass Boost"),
            (p.voice > 0, "Voice Clarity"),
            (p.normalize > 0, "Sound Normalization"),
        ]
    } else {
        return Vec::new();
    };
    gates
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect()
}

fn active_route(ui: &mut Ui, session: &mut crate::ui::levels::AppSession, flow: Flow) {
    let mic = flow == Flow::Capture;
    #[cfg(target_os = "linux")]
    let virtual_route = if mic {
        "UnSynapsed Mic"
    } else {
        "UnSynapsed Audio"
    };
    #[cfg(any(windows, target_os = "macos"))]
    let virtual_route = {
        let Some(c) = &session.cable else { return };
        caption(
            ui,
            if mic {
                trf!("Select {0} as the input in your voice app.", c.input())
            } else {
                trf!("Select {0} as the output in your app.", c.output())
            },
        );
        format!("{} → {}", c.output(), c.input())
    };
    if let Some(mix) = session.active_mix() {
        let effects = active_effects(mix);
        let dsp = if effects.is_empty() {
            tr("Flat").to_owned()
        } else {
            effects.into_iter().map(tr).collect::<Vec<_>>().join(" + ")
        };
        let usb = &session.device;
        ui.label(if mic {
            format!("{usb} → {dsp} → {virtual_route}")
        } else {
            format!("{virtual_route} → {dsp} → {usb}")
        });
    }
    let peak = f32::from(session.peak()) / 100.;
    let id = ui.make_persistent_id(("app-audio-meter", session.route.pid, flow));
    let meter = ui.data_mut(|d| {
        let level = peak.max(d.get_temp::<f32>(id).unwrap_or(0.) * 0.90);
        d.insert_temp(id, level);
        level
    });
    ui.add(egui::ProgressBar::new(meter).fill(GREEN).desired_height(6.));
    if session.clients.requested(ui) {
        #[cfg(any(windows, target_os = "macos"))]
        let Some(cable) = session.cable.clone() else {
            return;
        };
        session.clients.start(move || {
            clients::snapshot(
                flow,
                #[cfg(any(windows, target_os = "macos"))]
                &cable,
            )
        });
    }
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
        #[cfg(any(windows, target_os = "macos"))]
        self.audio_cables.expire(ctx);
        if self.app_audio.is_empty() {
            return;
        }
        let mut errors = vec![];
        self.app_audio.retain(|flow, s| {
            s.clients.expire();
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
            #[cfg(target_os = "linux")]
            caption(
                ui,
                if mic && self.app_audio.contains_key(&flow) {
                    tr("Select UnSynapsed Mic as the input in your voice app.")
                } else if mic {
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
            if let Some(session) = self.app_audio.get_mut(&flow) {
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
                        #[cfg(any(windows, target_os = "macos"))]
                        caption(ui, tr("Active"));
                        #[cfg(target_os = "linux")]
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
                if session.route.pid == p.pid && session.opened() {
                    active_route(ui, session, flow);
                }
                if mic && session.route.pid == p.pid && session.opened() && self.tray.is_some() {
                    check_option(
                        ui,
                        &mut session.keep_mic,
                        tr("Keep this mic active in the tray until I choose Stop app mic."),
                    );
                }
                return;
            }
            if self.surround.is_some() || self.mixer.session.is_some() || self.audio_route.active()
            {
                caption(ui, tr("Stop the preview or audio mixer before starting."));
                return;
            }
            #[cfg(any(windows, target_os = "macos"))]
            let Some(cable) = self.audio_cables.choose(ui, p.pid, flow, &self.app_audio) else {
                return;
            };
            let route = if mic {
                match self.hardware.mixer.preview_channel(p.pid) {
                    Some(channel) if channel.muted != Some(true) => {
                        ui.label(&channel.label);
                        Some((input::input_route(p.pid, channel), channel.label.clone()))
                    }
                    Some(_) => {
                        caption(ui, tr("Unmute the microphone first."));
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
                    Some(Ok(list)) => {
                        let port = if blade::supported(p.pid) {
                            self.app_mix(p, form, mode).blade
                        } else {
                            None
                        };
                        choose_output(ui, list, p.pid, port)
                    }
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
                ) && let Some((route, device)) = route
                {
                    let profile = self
                        .library
                        .products
                        .get(&p.model)
                        .map_or("Default", |v| v.selected.as_str())
                        .to_owned();
                    let mix = self.app_mix(p, form, mode);
                    let start = Session::start_processed(
                        route,
                        profile,
                        mix,
                        #[cfg(any(windows, target_os = "macos"))]
                        cable.clone(),
                    );
                    match start {
                        Ok(s) => {
                            let mut session = crate::ui::levels::AppSession::from(s);
                            session.device = device;
                            #[cfg(any(windows, target_os = "macos"))]
                            {
                                session.cable = Some(cable);
                                self.audio_cables = Default::default();
                            }
                            self.app_audio.insert(flow, session);
                            self.switching.last_menu = None;
                        }
                        Err(e) => self.info(format!("{e:#}")),
                    }
                }
                if !mic && command(ui, tr("Refresh outputs")).clicked() {
                    self.refresh_speakers();
                }
            });
            #[cfg(target_os = "linux")]
            caption(ui, tr("Requires PipeWire, pipewire-pulse and pw-cat."));
        });
        ui.add_space(12.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_audio_client_names_expire_and_reconnection_needs_new_consent() {
        let context = Context::default();
        let mut app = App::workspace(&context);
        let pid = 0x0555;
        let flow = Flow::Capture;
        let mut s = crate::ui::levels::AppSession::from(Session::simulated_app_mic(pid));
        s.keep_mic = true;
        s.device = "Test USB".into();
        #[cfg(any(windows, target_os = "macos"))]
        {
            s.cable = Some(crate::catalog::levels::surround::cable::Cable::simulated());
        }
        s.clients.checked = Some(std::time::Instant::now() - std::time::Duration::from_secs(9));
        s.clients.scan.result = Some(Ok(vec!["Test Voice".into()]));
        app.app_audio.insert(flow, s);
        let frame = crate::ui::offscreen_frame(&context, Default::default(), |ui| {
            ui.set_width(360.);
            app.app_audio_card(ui, &PRODUCTS[&pid], "Mic", &Form::default());
        });
        assert!(!frame.shapes.is_empty());
        assert!(app.app_audio[&flow].opened());
        app.poll_app_audio(&context);
        assert!(app.app_audio[&flow].clients.scan.result.is_none());
        assert!(!app.app_audio[&flow].opened());
        app.hardware.connected = vec![pid];
        app.poll_app_audio(&context);
        assert!(!app.app_audio[&flow].opened());
    }

    #[test]
    fn active_effects_identify_local_processing_even_at_the_lowest_gate_threshold() {
        assert_eq!(
            active_effects(Mix {
                mic: Some(input::Plan {
                    gate: Some(0),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ["Voice Gate"]
        );
        assert_eq!(
            active_effects(Mix {
                headphones: Some(spatial::Plan {
                    voice: 4,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ["Spatial Audio", "Voice Clarity"]
        );
        assert!(active_effects(Mix::sidetone(30)).is_empty());
    }

    #[test]
    fn seiren_preferences_feed_only_explicit_preview_and_app_sessions() {
        use crate::{model::Library, synapse::profiles::fixtures};
        use serde_json::json;
        let app = App::workspace(&Context::default());
        for pid in [0x542, 0x543] {
            let p = &PRODUCTS[&pid];
            assert_eq!(offered(p, "Mic"), Some(Flow::Capture));
            assert!(offered(p, "Sound").is_none());
            let root = format!("/fixture/devices/{pid}/profiles/");
            let docs = [
                json!({"path":root,"common":{"itemsMap":{"a":true}}}),
                fixtures::doc(
                    &format!("{root}a"),
                    json!({
                        "guid":"a","name":"Talk","isAnalogGainLimiterEnabled":true,
                        "isHighPassFilterEnabled":true,
                    }),
                ),
            ];
            let (library, _) = fixtures::convert(&Library::default(), &docs, &[]).unwrap();
            let mut form = Form {
                saved: library.products[&pid].preferences["Talk"].clone(),
                ..Default::default()
            };
            assert!(p.profile_values(&form.saved).next().is_none());
            let local = voice::mix(p, &form);
            assert_eq!(
                local.mic,
                Some(input::Plan {
                    limiter: true,
                    high_pass: pid == 0x542,
                    ..Default::default()
                })
            );
            assert_eq!(app.app_mix(p, &form, Mode::Mic).mic, local.mic);
            assert!(active_effects(local).contains(&voice::LOCAL_LIMITER));
            assert_eq!(
                active_effects(local).contains(&voice::LOCAL_HIGH_PASS),
                pid == 0x542
            );
            form.set(
                key("Mic", "Microphone", "Bypass local filters"),
                Preference::Toggle(true),
            );
            assert_eq!(voice::mix(p, &form).mic, Some(input::Plan::default()));
            assert!(active_effects(app.app_mix(p, &form, Mode::Mic)).is_empty());
            form.set(
                key("Mic", "Microphone", "Bypass local filters"),
                Preference::Toggle(false),
            );
            assert_eq!(voice::mix(p, &form), local);
        }
        assert!(app.app_audio.is_empty() && app.surround.is_none());
        for pid in [0x56a, 0x56f, 0x58e, 0x5a6] {
            assert_eq!(offered(&PRODUCTS[&pid], "Mic"), None);
        }
    }

    #[test]
    fn only_the_eight_verified_blades_offer_app_output_on_their_eq_page() {
        let app = App::workspace(&Context::default());
        let mut offered_pids = vec![];
        for p in PRODUCTS.values().filter(|p| p.family == "Laptop") {
            let tabs = p.tabs();
            if app_audio_routes(p, &tabs).is_empty() {
                continue;
            }
            offered_pids.push(p.pid);
            let (tab, _) = game_audio::equalizer(p.model).unwrap();
            assert_eq!(offered(p, tab), Some(Flow::Playback));
            assert_eq!(app_audio_routes(p, &tabs), ["playback"]);
            let mix = app.app_mix(p, &Form::default(), Mode::Live);
            assert!(mix.valid() && mix.blade.is_some());
            assert!(!mix.headphones.unwrap().enabled);
        }
        offered_pids.sort_unstable();
        if cfg!(any(windows, target_os = "linux")) {
            assert_eq!(
                offered_pids,
                [0x2b6, 0x2b7, 0x2b8, 0x2c5, 0x2c6, 0x2c7, 0x2e0, 0x2e1]
            );
        } else {
            assert!(offered_pids.is_empty());
        }
        assert!(app.app_audio.is_empty());
    }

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
