//! Local speaker selection is deliberately session-scoped. Profiles store
//! levels, delay and EQ, but cannot start playback or choose a monitor.
use super::*;
use crate::catalog::levels::{
    outputs::List,
    surround::{Mix, Mode, Route, Session},
};
use eframe::egui;

const MODE: &str = "Speaker Mode";
const VOLUME: &str = "Volume Mixer";
const EQ: &str = "Equalizer Adjustments";
const DELAY: &str = "Time Alignment";
const COPY: &str = "Replicate Front Stereo";
use crate::catalog::levels::surround::SPEAKERS as DEMO;
const BANDS: [[&str; 3]; 2] = [
    ["Front Low", "Front Mid", "Front High"],
    ["Rear Low", "Rear Mid", "Rear High"],
];
fn field_key(group: &str, label: &str) -> String {
    key("Surround", group, label)
}
fn fallback(label: &str, pid: u16) -> Preference {
    match label {
        MODE => Preference::Choice("Primary".into()),
        COPY => Preference::Toggle(false),
        "Enabled" => Preference::Toggle(true),
        "Master" | "Front Speakers" => Preference::Number(100),
        "Rear Speakers" => Preference::Number(if pid == 3942 { 50 } else { 80 }),
        _ => Preference::Number(0),
    }
}
fn surround(form: &Form) -> bool {
    matches!(form.get(&field_key(MODE,MODE)),Some(Preference::Choice(v)) if v=="Surround")
}
fn mix(form: &Form, pid: u16) -> Mix {
    let n = |g: &str, l: &str, lo: i32, hi: i32| match form
        .get(&field_key(g, l))
        .cloned()
        .unwrap_or_else(|| fallback(l, pid))
    {
        Preference::Number(n) => n.clamp(lo, hi),
        _ => 0,
    };
    Mix {
        speaker_curve: [0; 10],
        headphones: None,
        mic: None,
        blade: None,
        master: n(VOLUME, "Master", 0, 100) as u8,
        front: n(VOLUME, "Front Speakers", 0, 100) as u8,
        rear: n(VOLUME, "Rear Speakers", 0, 100) as u8,
        mute: matches!(
            form.get(&field_key(VOLUME, "Enabled")),
            Some(Preference::Toggle(false))
        ),
        duplicate: matches!(
            form.get(&field_key(MODE, COPY)),
            Some(Preference::Toggle(true))
        ),
        delay: n(DELAY, DELAY, -100, 100) as i16,
        eq: BANDS.map(|labels| labels.map(|b| n(EQ, b, -6, 6) as i8)),
    }
}
fn fields(
    ui: &mut Ui,
    form: &mut Form,
    g: &Group,
    pid: u16,
    direct: bool,
    header: Option<(&str, CardHeaderSwitch)>,
) {
    for f in &g.fields {
        let label = f.label.as_str();
        if label == COPY && !surround(form) {
            continue;
        }
        let k = field_key(g.name, label);
        let default = fallback(label, pid);
        let enabled = !(direct && label.starts_with("Front "))
            && (g.name != VOLUME || label == "Enabled" || !mix(form, pid).mute);
        ui.push_id(&k, |ui| {
            if let Some((master, slot)) = header
                && master == label
                && f.kind == "toggle"
            {
                let mut on = matches!(form.get(&k).unwrap_or(&default), Preference::Toggle(true));
                if ui
                    .add_enabled_ui(enabled, |ui| slot.show(ui, &mut on, tr(label)))
                    .inner
                    .changed()
                {
                    form.set(k.clone(), Preference::Toggle(on));
                }
                return;
            }
            ui.add_space(5.);
            if let Some(v) = ui
                .add_enabled_ui(enabled, |ui| {
                    edit(
                        ui,
                        f,
                        Some(form.get(&k).unwrap_or(&default)),
                        label == g.name,
                    )
                })
                .inner
            {
                form.set(k.clone(), v);
            }
        });
    }
    if g.name == EQ && command(ui, tr("Reset equalizer")).clicked() {
        for b in BANDS.into_iter().flatten() {
            form.set(field_key(EQ, b), Preference::Number(0));
        }
    }
}
fn route_options(ui: &mut Ui, list: &List, r: &mut Route) {
    let mut matching = list.available.iter().filter(|o| o.pid == Some(r.pid));
    r.rear = r.rear.or_else(|| {
        matching
            .next()
            .filter(|_| matching.next().is_none())
            .map(|o| o.key)
    });
    r.front = r.front.or_else(|| {
        list.available
            .iter()
            .find(|o| o.key == list.active && o.pid != Some(r.pid))
            .map(|o| o.key)
    });
    for (n, label, value) in [
        (0, "Front speakers", &mut r.front),
        (1, "Rear speakers", &mut r.rear),
        (2, "Playback source", &mut r.source),
    ] {
        ui.label(tr(label));
        let placeholder = if n == 2 {
            "Use front speaker output"
        } else {
            "Select device"
        };
        card_combo(
            ui,
            ("surround-output", n),
            value.map_or(tr(placeholder), |key| list.label(key)),
        )
        .show_ui(ui, |ui| {
            if n == 2 {
                ui.selectable_value(value, None, tr(placeholder));
            }
            for o in &list.available {
                if (o.pid == Some(r.pid)) == (n == 1) {
                    ui.selectable_value(value, Some(o.key), &o.label);
                }
            }
        });
    }
    if !r.ready(list) {
        caption(
            ui,
            tr(
                "Choose separate connected outputs for the front and rear speakers. An independent source must be a third output.",
            ),
        );
    }
}
impl App {
    pub(in crate::ui) fn processing_apps(&self) -> bool {
        !self.app_audio.is_empty()
    }
    pub(in crate::ui) fn routing_audio(&self) -> bool {
        self.surround.is_some()
            || self.processing_apps()
            || self.audio_route.active()
            || self.product.mic_check.is_some()
    }
    pub(in crate::ui) fn poll_surround(&mut self, ctx: &egui::Context) {
        self.poll_mic_check(ctx);
        let Some(s) = &mut self.surround else { return };
        let owner = crate::catalog::PRODUCTS
            .get(&s.route.pid)
            .and_then(|p| self.library.products.get(&p.model))
            .map_or("Default", |v| v.selected.as_str());
        let mic = s.mode.captures_mic();
        let sidetone = s.mode == Mode::Sidetone;
        let on_mic = self.page == Screen::Product
            && self.product.pid == Some(s.route.pid)
            && self.hardware.selected == Some(s.route.pid)
            && self.hardware.connected.contains(&s.route.pid)
            && (sidetone
                || crate::catalog::PRODUCTS
                    .get(&s.route.pid)
                    .is_some_and(|p| p.tabs().get(self.product.section) == Some(&"Mic")))
            && !ctx.input(|i| i.viewport().minimized == Some(true));
        if owner != s.profile
            || (mic && !on_mic)
            || (sidetone
                && (self.product.preview
                    || !self.hardware.mixer.mic_still_selected(Route {
                        rear: None,
                        ..s.route
                    })
                    || self
                        .hardware
                        .mixer
                        .preview_channel(s.route.pid)
                        .is_some_and(|m| m.muted == Some(true))))
        {
            s.stop();
        }
        if let Some(result) = s.poll() {
            self.surround = None;
            if let Err(e) = result {
                if sidetone {
                    self.info(format!(
                        "{} · {}",
                        tr("Local sidetone"),
                        notice(e.to_string())
                    ));
                    return;
                }
                let feature = if mic {
                    "Mic preview"
                } else {
                    "Surround playback"
                };
                self.info(format!("{feature} stopped. {e}"));
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(if mic { 40 } else { 150 }));
        }
    }
    pub(super) fn speaker_mix(&self, form: &Form, pid: u16, mode: Mode) -> Mix {
        let base = mix(form, pid);
        if mode == Mode::Live
            && let Some((pair, style)) = self.game_curves(pid)
            && let Some(mixes) = base.speaker_title_pair([pair.immersive, pair.competitive])
        {
            return mixes[usize::from(style == crate::catalog::game_audio::Style::Competitive)];
        }
        base
    }
    fn speaker_titles(&mut self, ui: &mut Ui, p: &Product) {
        use crate::catalog::game_audio::{Mode as GameMode, Output};
        self.game_profile_card(ui, p, Output);
        let Some((pair, style)) = self.game_curves(p.model) else {
            return;
        };
        caption(
            ui,
            format!("{} · {}", tr(GameMode::Title(style).label()), pair.name),
        );
        if let Some(s) = &self.surround
            && s.route.pid == p.pid
            && s.mode == Mode::Live
            && s.opened()
            && let (Some(front), Some(rear)) = (s.route.front, s.route.rear)
            && let Some(Ok(list)) = self.output_list()
        {
            let label = |k| list.label_or(k, tr("Unavailable"));
            if let Some(src) = s.route.source {
                caption(
                    ui,
                    format!("{} → {} + {}", label(src), label(front), label(rear)),
                );
            } else {
                caption(ui, format!("{} → {}", label(front), label(rear)));
            }
        }
    }
    pub(super) fn surround_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        g: &Group,
        header: Option<(&str, CardHeaderSwitch)>,
    ) {
        let pid = p.pid;
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |v| v.selected.as_str())
            .to_owned();
        let id = egui::Id::new(("surround-configuration", pid, &profile));
        let mut route = ui.data(|d| d.get_temp::<Route>(id)).unwrap_or(Route {
            pid,
            ..Default::default()
        });
        let demo = g.name == DEMO;
        let ours = self
            .surround
            .as_ref()
            .filter(|s| s.route.pid == pid && s.profile == profile);
        let playing = ours.map(|s| s.mode);
        let direct = playing == Some(Mode::Live) && route.source.is_none();
        if !demo {
            self.local_gesture(ui, p, form, |ui, f| fields(ui, f, g, pid, direct, header));
            if let Some(s) = &self.surround
                && s.route.pid == pid
                && s.profile == profile
            {
                if !surround(form) && s.mode == Mode::Live {
                    s.stop();
                } else {
                    s.update(self.speaker_mix(form, pid, s.mode));
                }
            }
        }
        if !matches!(g.name, MODE | DEMO | DELAY) {
            return;
        }
        if g.name == MODE {
            self.speaker_titles(ui, p);
        }
        let show = demo || surround(form) || playing.is_some();
        if !show {
            if g.name == MODE {
                caption(
                    ui,
                    tr("Choose Surround to use this device as the rear speakers."),
                );
            }
            return;
        }
        if g.name == DELAY {
            caption(
                ui,
                tr(
                    "Positive values delay the rear speakers. Negative values delay the front speakers when using a separate source.",
                ),
            );
        } else {
            if self.output_list().is_none() {
                self.refresh_speakers();
            }
            match self.output_list() {
                None => caption(ui, tr("Reading playback devices…")),
                Some(Err(message)) => caption(ui, notice(message)),
                Some(Ok(list)) => {
                    ui.add_enabled_ui(playing.is_none(), |ui| route_options(ui, list, &mut route));
                }
            }
            ui.data_mut(|d| d.insert_temp(id, route));
            if playing.is_none() && command(ui, tr("Refresh playback devices")).clicked() {
                self.refresh_speakers();
            }
            if demo {
                caption(
                    ui,
                    tr(
                        "Play a quiet tone through front left, front right, rear left and rear right twice. Check your volume first.",
                    ),
                );
            } else {
                caption(
                    ui,
                    tr(
                        "Start to mirror the selected playback locally. No audio is saved. Use a multichannel source for rear channels or Replicate Front Stereo to copy both front channels.",
                    ),
                );
                if route.source.is_none() {
                    caption(
                        ui,
                        tr("With the front speakers as source, only the rear output is processed."),
                    );
                } else {
                    caption(
                        ui,
                        tr(
                            "Both speaker pairs are processed. The original source remains audible on its own output.",
                        ),
                    );
                }
            }
        }
        if self.processing_apps() {
            caption(ui, tr("Stop app audio before starting speaker playback."));
            return;
        }
        if self.audio_route.active() {
            caption(ui, tr("Stop the other playback or mic preview first."));
            return;
        }
        if self.mixer.session.is_some() {
            caption(ui, tr("Stop Stream Mixer before starting playback."));
            return;
        }
        if let Some(s) = &self.surround {
            let status = if !s.opened() {
                "Opening speakers…"
            } else {
                match s.mode {
                    Mode::Audition { .. } | Mode::Test => "Testing speakers",
                    Mode::Align => "Playing alignment clicks",
                    Mode::Live => "Surround is playing",
                    Mode::Mic => "Listening to mic preview",
                    Mode::Sidetone => "Local sidetone",
                }
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(status));
                if command(ui, tr("Stop playback")).clicked() {
                    s.stop();
                }
            });
            return;
        }
        let (mode, label) = if demo {
            (Mode::Test, "Test speakers")
        } else if g.name == DELAY {
            (Mode::Align, "Test alignment")
        } else {
            (Mode::Live, "Start surround")
        };

        let current = self.speaker_mix(form, pid, mode);
        let ready = self
            .output_list()
            .is_some_and(|s| s.as_ref().is_ok_and(|list| route.ready(list)));
        let delay_ok = mode != Mode::Live || route.source.is_some() || current.delay >= 0;
        if current.mute {
            caption(ui, tr("Enable the volume mixer to listen."));
        }
        if !delay_ok {
            caption(
                ui,
                tr("Select a separate playback source or set a nonnegative delay."),
            );
        }
        if ui
            .add_enabled_ui(ready && !current.mute && delay_ok, |ui| {
                command(ui, tr(label))
            })
            .inner
            .clicked()
        {
            match Session::start(route, profile, current, mode) {
                Ok(session) => self.surround = Some(session),
                Err(e) => self.info(e.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clio_and_soma_keep_their_dual_speaker_routes_and_preview_levels() {
        use crate::catalog::game_audio::{Curves, Mode as GameMode, Output, Profiles, Style};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let form = Form::default();
        for pid in [0x570, 0x5a2, 0xf66] {
            let p = &crate::catalog::PRODUCTS[&pid];
            let mut profiles = Profiles::default();
            profiles.set(Output, Some(GameMode::Current));
            let curves = Curves {
                name: "Weekend".into(),
                immersive: [4; 10],
                competitive: [-3; 10],
            };
            assert!(profiles.select_curves(curves, Style::Competitive));
            assert!(profiles.valid(pid));
            app.simulate_title_audio(pid, profiles);
            let base = mix(&form, pid);
            let live = app.speaker_mix(&form, pid, Mode::Live);
            assert_eq!(live.speaker_curve, [-3; 10]);
            assert_eq!(live.rear, base.rear);
            assert!(live.headphones.is_none() && live.mic.is_none() && live.valid());
            for mode in [Mode::Test, Mode::Align] {
                assert_eq!(app.speaker_mix(&form, pid, mode), base);
            }
            let _ = crate::ui::offscreen_frame(&ctx, Default::default(), |ui| {
                ui.set_width(275.);
                app.speaker_titles(ui, p);
            });
            assert!(app.surround.is_none());
        }
    }
    #[test]
    fn surround_volume_master_uses_header_without_changing_default() {
        let panel = panels::for_tab(1392, "Surround")
            .iter()
            .find(|panel| panel.title == VOLUME)
            .expect("surround volume fixture");
        let group = Group {
            name: VOLUME,
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        };
        let ctx = Context::default();
        let mut form = Form::default();
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            let slot = CardHeaderSwitch::reserve(ui, tr(VOLUME), None);
            fields(ui, &mut form, &group, 1392, false, Some(("Enabled", slot)));
        });
        assert!(!frame.shapes.iter().any(|item| matches!(
            &item.shape, Shape::Text(text) if text.galley.text() == tr("Enabled")
        )));
        assert!(form.draft.is_empty());
        assert!(!mix(&form, 1392).mute);
    }
}
