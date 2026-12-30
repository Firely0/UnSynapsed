//! Local headphone audition, spatial calibration and playback effects.
use super::*;
mod soundbar;
use crate::catalog::game_audio::{self, Mode as AudioProfile};
use crate::catalog::{
    Control,
    levels::{
        outputs::List,
        surround::{
            HEADPHONES, Mix, Mode, Route, Session, blade,
            spatial::{self, CALIBRATION, POINTS, Plan},
        },
    },
};
use crate::ui::speakers::{self, Focus};
use eframe::egui;
const ENHANCE: &str = "Enhancement";
const COMBO: &str = "Audio Enhancement";
const SPATIAL: &str = "Enabled";

/// Demo and calibration edit the same existing spatial preference. The
/// master is implicit in the editor, not a separate field in the card data.
pub(super) fn spatial_master(p: &Product, section: &str, name: &str) -> bool {
    spatial::supported(p.pid)
        && matches!(
            (section, name),
            ("Demo", HEADPHONES) | ("Calibration", CALIBRATION)
        )
}

pub(super) fn enhancement(name: &str) -> bool {
    matches!(
        name,
        COMBO | "Bass Boost" | "Sound Normalization" | "Voice Clarity"
    )
}
fn yes(form: &Form, key: &str, fallback: bool) -> bool {
    if let Some(Preference::Toggle(value)) = form.get(key) {
        *value
    } else {
        fallback
    }
}
fn num(form: &Form, key: &str, fallback: i32) -> i32 {
    if let Some(Preference::Number(value)) = form.get(key) {
        *value
    } else {
        fallback
    }
}
fn angle(form: &Form, n: usize) -> i16 {
    let p = POINTS[n];
    num(form, &spatial::field(p.code), p.azimuth.into()).clamp(p.min.into(), p.max.into()) as i16
}
fn toggle_key(group: &str, label: &str) -> String {
    key(
        ENHANCE,
        group,
        if group == COMBO { label } else { "Enabled" },
    )
}
const FOCUS: &str = "Center Focus";
const SOUND: &str = "Sound";

pub(super) fn local_eq(p: &Product) -> bool {
    !p.controls.contains(&Control::PlaybackEq)
        && (blade::supported(p.pid)
            || (matches!(p.pid, 0x532 | 0x5a3) && game_audio::Output.available(p.model)))
}

pub(super) fn monitored(p: &Product, title: &str) -> bool {
    matches!(title, FOCUS | "Sound Normalization" | "Voice Clarity")
        && game_audio::Output.available(p.model)
        && panels::for_tab(p.model, SOUND).iter().any(|panel| {
            panel.title == title
                && panel
                    .fields
                    .iter()
                    .any(|f| f.label == "Enabled" && f.kind == "toggle")
                && (title == FOCUS
                    || panel
                        .fields
                        .iter()
                        .any(|f| f.label == title && f.kind == "range"))
        })
}

fn strength(form: &Form, p: &Product, label: &str) -> u8 {
    // The soundbar's Center Focus switch is a full-strength voice-clarity
    // event. Speaker processing is local and leaves hardware EQ untouched.
    if label == "Voice Clarity" && monitored(p, FOCUS) {
        return if yes(form, &key(SOUND, FOCUS, "Enabled"), false) {
            100
        } else {
            0
        };
    }
    if monitored(p, label) {
        return if yes(form, &key(SOUND, label, "Enabled"), false) {
            num(form, &key(SOUND, label, label), 55).clamp(0, 100) as u8
        } else {
            0
        };
    }
    let combined = panels::for_tab(p.model, ENHANCE)
        .iter()
        .any(|g| g.title == COMBO);
    let group = if combined { COMBO } else { label };
    if !yes(
        form,
        &toggle_key(group, label),
        combined && yes(form, &toggle_key(COMBO, "Enabled"), false),
    ) {
        return 0;
    }
    let name = if combined {
        format!("{label} Level")
    } else {
        label.into()
    };
    num(form, &key(ENHANCE, group, &name), 55).clamp(10, 100) as u8
}
fn profile_mix(p: &Product, form: &Form, game: Option<&AudioProfile>) -> Mix {
    let mut port = None;
    let mut plan = Plan {
        enabled: yes(form, &spatial::field(SPATIAL), true),
        angles: std::array::from_fn(|i| angle(form, i)),
        distance: num(form, &spatial::field("Speaker Distance"), 50).clamp(1, 100) as u8,
        competitive: yes(form, &spatial::field("Competitive Mode"), false),
        bass: strength(form, p, "Bass Boost"),
        voice: strength(form, p, "Voice Clarity"),
        normalize: strength(form, p, "Sound Normalization"),
        ..Plan::default()
    };
    if !spatial::supported(p.pid) {
        plan.enabled = false;
    }
    if let Some(AudioProfile::Immersive | AudioProfile::Competitive) = game {
        plan.enabled = spatial::supported(p.pid);
        plan.competitive = game == Some(&AudioProfile::Competitive);
    }
    // Do not duplicate the device EQ. Only layer a separately selected
    // local game preset when hardware recall would change saved settings.
    if (!p.controls.contains(&Control::PlaybackEq)
        || (matches!(game, Some(AudioProfile::Preset(_))) && !game_audio::Output.native(p)))
        && let Some((section, panel)) = game_audio::equalizer(p.model)
        && let Some(mut eq) = crate::equalizer::Editor::open(section, panel, |k| form.get(k))
    {
        if let Some(AudioProfile::Preset(name)) = game {
            let group = eq.group().name.clone();
            if !eq.select(&group, name) {
                eq.select("", name);
            }
        }
        if blade::supported(p.pid) {
            port = Some(if eq.group().name == "Headphones" {
                blade::Port::Headphones
            } else {
                blade::Port::Speakers
            });
        }
        // Some internal speakers begin at 250 Hz. Match by frequency,
        // otherwise every band on the seven-band models is three octaves low.
        const LABELS: [&str; 10] = [
            "31Hz", "63Hz", "125Hz", "250Hz", "500Hz", "1kHz", "2kHz", "4kHz", "8kHz", "16kHz",
        ];
        for (field, gain) in eq.bands.iter().zip(eq.gains()) {
            if let Some(i) = LABELS
                .iter()
                .position(|s| field.label.eq_ignore_ascii_case(s))
            {
                plan.eq[i] = (*gain).clamp(-12, 12) as i8;
            }
        }
    }
    Mix {
        rear: 100,
        headphones: Some(plan),
        blade: port,
        ..Mix::default()
    }
}

fn title_mix(p: &Product, base: Mix, curves: &game_audio::Curves, style: game_audio::Style) -> Mix {
    let Some(pair) = base.title_pair(
        spatial::supported(p.pid),
        [curves.immersive, curves.competitive],
    ) else {
        return base;
    };
    pair[usize::from(style == game_audio::Style::Competitive)]
}

fn enhance(
    ui: &mut Ui,
    g: &Group,
    form: &mut Form,
    section: &str,
    header: Option<CardHeaderSwitch>,
) {
    let header = header
        .filter(|_| g.name != COMBO && g.fields.iter().filter(|f| f.kind == "range").count() == 1);
    for f in &g.fields {
        if f.kind != "range" {
            continue;
        }
        let name = f.label.strip_suffix(" Level").unwrap_or(&f.label);
        let k = if section == SOUND {
            key(SOUND, g.name, "Enabled")
        } else {
            toggle_key(g.name, name)
        };
        let mut enabled = yes(
            form,
            &k,
            g.name == COMBO && yes(form, &toggle_key(COMBO, "Enabled"), false),
        );
        let amount_key = key(section, g.name, &f.label);
        let mut value = num(form, &amount_key, 55).clamp(f.min, f.max);
        ui.push_id(&k, |ui| {
            if master_switch(
                ui,
                header,
                &mut enabled,
                if g.name == COMBO {
                    tr(name)
                } else {
                    tr("Enabled")
                },
            )
            .changed()
            {
                form.set(k.clone(), Preference::Toggle(enabled));
            }
            if ui
                .add_enabled_ui(enabled, |ui| {
                    amount(
                        ui,
                        "strength",
                        &mut value,
                        f.min..=f.max,
                        f.step,
                        &unit(f),
                        true,
                    )
                })
                .inner
            {
                form.set(amount_key, Preference::Number(value));
            }
        });
    }
    if section == ENHANCE {
        caption(
            ui,
            if cfg!(target_os = "linux") {
                tr("Use UnSynapsed Audio in your app or listen in Demo.")
            } else {
                tr("Use Demo to listen with these settings or start local playback.")
            },
        );
    }
}

fn switch(ui: &mut Ui, form: &mut Form, key: &str, title: &str, default: bool) {
    let mut on = yes(form, key, default);
    if field_switch(ui, &mut on, tr(title)).changed() {
        form.set(key.into(), Preference::Toggle(on));
    }
}
fn panel(
    ui: &mut Ui,
    g: &Group,
    form: &mut Form,
    height: bool,
    focus: &mut Focus,
    playing: Option<u8>,
    header: Option<CardHeaderSwitch>,
) {
    let key = spatial::field(SPATIAL);
    let mut on = yes(form, &key, true);
    if master_switch(ui, header, &mut on, tr("Spatial Audio")).changed() {
        form.set(key, Preference::Toggle(on));
    }
    caption(
        ui,
        tr("Spatial Audio only affects the demo and audio routed through UnSynapsed."),
    );
    if height {
        if let Some(i) = option_strip(
            ui,
            &[tr("Surround"), tr("Overhead")],
            usize::from(focus.upper),
        ) {
            focus.upper = i == 1;
            focus.selected = if focus.upper { 7 } else { 0 };
        }
        caption(
            ui,
            tr("Drag a speaker to adjust its angle. Front is at the top."),
        );
    }
    let angles = std::array::from_fn(|i| angle(form, i));
    if let Some((i, new)) =
        speakers::diagram(ui, &angles, height, focus, |i| playing == Some(i as u8))
    {
        form.set(
            spatial::field(POINTS[i].code),
            Preference::Number(new.into()),
        );
    }
    let i = focus.selected;
    let position = POINTS[i];
    ui.label(tr(position.name));
    if height {
        let mut a = angle(form, i);
        if amount(
            ui,
            "angle",
            &mut a,
            position.min..=position.max,
            1,
            "°",
            true,
        ) {
            form.set(spatial::field(position.code), Preference::Number(a.into()));
        }
        if g.name == CALIBRATION {
            if g.fields.iter().any(|f| f.label == "Competitive Mode") {
                switch(
                    ui,
                    form,
                    &spatial::field("Competitive Mode"),
                    "Competitive Mode",
                    false,
                );
            }
            let k = spatial::field("Speaker Distance");
            let mut distance = num(form, &k, 50).clamp(1, 100);
            ui.label(tr("Speaker Distance"));
            if amount(ui, "distance", &mut distance, 1..=100, 1, "", true) {
                form.set(k, Preference::Number(distance));
            }
            if card_action_row(ui, None, &[tr("Reset calibration")]) == Some(0) {
                for pos in POINTS {
                    form.set(
                        spatial::field(pos.code),
                        Preference::Number(pos.azimuth.into()),
                    );
                }
                form.set(spatial::field("Speaker Distance"), Preference::Number(50));
            }
        }
    }
}
fn devices(ui: &mut Ui, list: &List, r: &mut Route) {
    let target = *r;
    let software = !spatial::supported(r.pid);
    let mut targets = list.available.iter().filter(|o| target.render_output(o));
    r.rear = r.rear.or_else(|| {
        targets
            .next()
            .filter(|_| targets.next().is_none())
            .map(|o| o.key)
    });
    for (n, title, slot) in [
        (
            0,
            if software {
                "Playback output"
            } else {
                "Headphones"
            },
            &mut r.rear,
        ),
        (1, "Playback source", &mut r.source),
    ] {
        ui.label(tr(title));
        card_combo(
            ui,
            ("headphone-route", n),
            slot.map_or(
                if n == 0 {
                    tr("Choose output")
                } else {
                    if software {
                        tr("Choose source")
                    } else {
                        tr("Test sounds only")
                    }
                },
                |id| list.label(id),
            ),
        )
        .show_ui(ui, |ui| {
            if n == 1 {
                ui.selectable_value(
                    slot,
                    None,
                    if software {
                        tr("Choose source")
                    } else {
                        tr("Test sounds only")
                    },
                );
            }
            for o in &list.available {
                if if n == 0 {
                    target.render_output(o)
                } else {
                    target.monitor_source(o)
                } {
                    ui.selectable_value(slot, Some(o.key), &o.label);
                }
            }
        });
    }
    if !list.available.iter().any(|o| target.render_output(o)) {
        caption(
            ui,
            if target.blade.is_some() {
                tr(
                    "This Blade’s audio port could not be verified. Check the output and refresh devices.",
                )
            } else {
                tr("Connect this device to select a playback output.")
            },
        );
    }
}
impl App {
    pub(in crate::ui) fn follow_game_monitor(&self) {
        let session = self.surround.as_ref().filter(|s| s.mode == Mode::Live);
        let session = self
            .app_audio
            .get(&crate::catalog::levels::Flow::Playback)
            .map(std::ops::Deref::deref)
            .or(session);
        let Some(session) = session else {
            return;
        };
        let Some(p) = crate::catalog::PRODUCTS.get(&session.route.pid) else {
            return;
        };
        let saved = self
            .library
            .products
            .get(&p.model)
            .and_then(|v| v.preferences.get(&v.selected))
            .cloned()
            .unwrap_or_default();
        if session.route.front.is_some() {
            let form = Form {
                saved,
                ..Default::default()
            };
            session.update(self.speaker_mix(&form, p.pid, session.mode));
        } else {
            self.headphone_adjustments(p, &saved);
        }
    }
    pub(super) fn tuned(&self, p: &Product, form: &Form, mode: Mode) -> Mix {
        let active = (mode == Mode::Live)
            .then(|| self.game_tone(p.model))
            .flatten();
        let base = profile_mix(p, form, active);
        if matches!(active, Some(AudioProfile::Title(_)))
            && let Some((curves, style)) = self.game_curves(p.model)
        {
            return title_mix(p, base, curves, style);
        }
        base
    }
    pub(super) fn game_audio_controls(&mut self, ui: &mut Ui, p: &Product, form: &Form) {
        if let Some(mode) = self.game_tone(p.model) {
            if let Some((curves, _)) = self.game_curves(p.model) {
                caption(ui, format!("{} · {}", tr(mode.label()), curves.name));
            } else if matches!(mode, AudioProfile::Immersive | AudioProfile::Competitive) {
                caption(ui, format!("{} · {}", tr("Generic"), tr(mode.label())));
            }
        }
        if self.processing_apps() {
            if let Some(s) = self.app_audio.get(&crate::catalog::levels::Flow::Playback)
                && s.route.pid == p.pid
                && s.opened()
            {
                #[cfg(target_os = "linux")]
                let source = "UnSynapsed Audio";
                #[cfg(any(windows, target_os = "macos"))]
                let source = s.cable.as_ref().map_or(tr("App audio"), |c| c.output());
                caption(ui, format!("{source} → {}", s.device));
                return;
            }
            caption(
                ui,
                tr("Stop app processing before starting a separate monitor."),
            );
            return;
        }
        let software = !game_audio::Output.native(p);
        let rendered = self.game_tone(p.model).is_some_and(|p| match p {
            AudioProfile::Current => false,
            AudioProfile::Preset(_) => software,
            _ => true,
        });
        let active = self
            .surround
            .as_ref()
            .filter(|s| s.route.pid == p.pid && s.mode == Mode::Live && s.route.front.is_none());
        if local_eq(p) {
            if let Some(AudioProfile::Preset(name)) = self.game_tone(p.model) {
                caption(ui, format!("{} · {}", tr("Linked Games"), tr(name)));
            }
            if active.is_none() && !self.hardware.connected.contains(&p.pid) {
                caption(ui, tr("Disconnected"));
            }
        }
        let active_effect = [FOCUS, "Voice Clarity", "Sound Normalization"]
            .into_iter()
            .any(|g| monitored(p, g) && yes(form, &key(SOUND, g, "Enabled"), false));
        if software || rendered || active_effect {
            caption(
                ui,
                if let Some(session) = active {
                    if session.opened() {
                        tr("Processing the selected playback source.")
                    } else {
                        tr("Connecting…")
                    }
                } else {
                    tr("Start local monitoring to hear software presets and effects.")
                },
            );
        }
        if let Some(session) = active {
            if let Some(Ok(list)) = self.output_list()
                && let (Some(src), Some(out)) = (session.route.source, session.route.rear)
            {
                let name = |key| list.label_or(key, tr("Unavailable"));
                caption(ui, format!("{} → {}", name(src), name(out)));
            }
            soundbar::compare(ui, self, p, form, session);
            if command(ui, tr("Stop local monitoring")).clicked()
                && let Some(s) = &self.surround
            {
                s.stop();
            }
            return;
        }
        ui.push_id("linked-monitor", |ui| {
            ui.collapsing(tr("Local audio processing"), |ui| {
                if self.surround.is_some() || self.mixer.session.is_some() || self.audio_route.active() {
                    caption(ui, tr("Stop the other playback or mic preview first."));
                    return;
                }
                caption(
                    ui,
                    if blade::supported(p.pid) {
                        tr("Monitor a separate source through this Blade’s speakers or headphone jack. The source stays audible. Switching ports stops playback.")
                    } else {
                        tr("Monitor a separate playback output. The source stays audible. The latest linked program sets the mix for this output. Audio stays in memory.")
                    },
                );
                let profile = self.library.products.get(&p.model).map_or("Default", |v| v.selected.as_str()).to_owned();
                let mix=self.tuned(p, form, Mode::Live);
                let id = egui::Id::new(("spatial-demo", p.pid, &profile, mix.blade));
                let mut route = ui.data(|d| d.get_temp::<Route>(id)).unwrap_or(Route {
                    pid: p.pid,
                    blade: mix.blade,
                    ..Default::default()
                });
                if self.output_list().is_none() {
                    self.refresh_speakers();
                }
                let ready = match self.output_list() {
                    Some(Ok(list)) => {
                        devices(ui, list, &mut route);
                        route.source.is_some() && route.ready(list)
                    }
                    Some(Err(e)) => {
                        caption(ui, notice(e));
                        false
                    }
                    None => {
                        caption(ui, tr("Reading playback devices…"));
                        false
                    }
                };
                ui.data_mut(|d| d.insert_temp(id, route));
                ui.horizontal_wrapped(|ui| {
                    if small(ui, tr("Refresh devices")).clicked() {
                        self.refresh_speakers();
                    }
                    if primary(ui, tr("Start local monitoring"), ready) {
                        match Session::start(route, profile, mix, Mode::Live) {
                            Ok(s) => self.surround = Some(s),
                            Err(e) => self.info(format!("{e:#}")),
                        }
                    }
                });
            });
        });
    }
    pub(super) fn headphone_adjustments(&self, p: &Product, preferences: &Preferences) {
        for s in self.app_audio.values().filter(|s| s.route.pid == p.pid) {
            let form = Form {
                saved: preferences.clone(),
                ..Default::default()
            };
            s.update(self.app_mix(p, &form, s.mode));
        }
        if let Some(session) = &self.surround
            && session.route.pid == p.pid
            && session.route.front.is_none()
        {
            let form = Form {
                saved: preferences.clone(),
                ..Default::default()
            };
            if session.mode == Mode::Sidetone {
                session.update(super::voice::sidetone(&form));
            } else if session.mode == Mode::Mic {
                session.update(super::voice::mix(p, &form));
            } else {
                session.update(self.tuned(p, &form, session.mode));
            }
        }
    }
    pub(super) fn playback_effect(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        g: &Group,
        header: Option<CardHeaderSwitch>,
    ) {
        self.local_gesture(ui, p, form, |ui, form| {
            if g.name == FOCUS {
                let k = key(SOUND, FOCUS, "Enabled");
                let mut enabled = yes(form, &k, false);
                if master_switch(ui, header, &mut enabled, tr("Enabled")).changed() {
                    form.set(k, Preference::Toggle(enabled));
                }
            } else {
                enhance(ui, g, form, SOUND, header);
            }
        });
        caption(
            ui,
            tr("Applies to the monitored audio. Start local audio processing under Game Profiles."),
        );
    }
    pub(super) fn headphone_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        g: &Group,
        header: Option<CardHeaderSwitch>,
    ) {
        if enhancement(g.name) {
            self.local_gesture(ui, p, form, |ui, f| enhance(ui, g, f, ENHANCE, header));
            return;
        }
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |v| v.selected.as_str())
            .to_owned();
        let id = egui::Id::new(("spatial-demo", p.pid, &profile));
        let mut route = ui.data(|d| d.get_temp::<Route>(id)).unwrap_or(Route {
            pid: p.pid,
            ..Default::default()
        });
        let mut focus = ui.data(|d| d.get_temp::<Focus>(id)).unwrap_or_default();
        let height = spatial::height(p.pid);
        let playing = self
            .surround
            .as_ref()
            .filter(|s| s.route.pid == p.pid)
            .and_then(|s| s.channel());
        self.local_gesture(ui, p, form, |ui, f| {
            panel(ui, g, f, height, &mut focus, playing, header)
        });
        ui.data_mut(|d| d.insert_temp(id, focus));
        if self.processing_apps() {
            caption(
                ui,
                tr("Stop app processing before playing a demo or starting a separate monitor."),
            );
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
            if let Some(pos) = playing.map(|n| POINTS[n as usize]) {
                ui.label(tr(pos.name));
            } else if s.opened() {
                ui.label(tr("Playback active"));
            } else {
                ui.label(tr("Opening playback device…"));
            }
            if command(ui, tr("Stop playback")).clicked() {
                s.stop();
            }
            return;
        }
        if self.output_list().is_none() {
            self.refresh_speakers();
        }
        let ready = match self.output_list() {
            Some(Ok(list)) => {
                devices(ui, list, &mut route);
                route.ready(list)
            }
            Some(Err(e)) => {
                caption(ui, notice(e));
                false
            }
            None => {
                caption(ui, tr("Reading playback devices…"));
                false
            }
        };
        ui.data_mut(|d| d.insert_temp(id, route));
        if command(ui, tr("Refresh playback devices")).clicked() {
            self.refresh_speakers();
        }
        let mut start = None;
        ui.add_enabled_ui(ready, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, channel) in [
                    (tr("Play selected"), Some(focus.selected as u8)),
                    (tr("Play all"), None),
                ] {
                    if command(ui, label).clicked() {
                        start = Some(Mode::Audition { height, channel });
                    }
                }
            });
            if route.source.is_some() && command(ui, tr("Start local monitoring")).clicked() {
                start = Some(Mode::Live);
            }
        });
        if g.name == HEADPHONES {
            caption(
                ui,
                tr(
                    "Local headphone rendering uses MIT KEMAR measurements. Check your volume before playing test sounds.",
                ),
            );
            caption(
                ui,
                tr(
                    "Choose another output as the source. It stays audible. Start at low volume. If stereo sounds louder, check for upmixing in the player or system mixer. No audio is saved.",
                ),
            );
        }
        if let Some(mode) = start {
            match Session::start(route, profile, self.tuned(p, form, mode), mode) {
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
    fn only_base_leviathans_get_a_local_eq_and_their_own_monitor() {
        use crate::{
            catalog::{PRODUCTS, levels::outputs::Output},
            equalizer::Editor,
        };
        for pid in [0x532, 0x5a3, 0x548, 0x54a] {
            let p = &PRODUCTS[&pid];
            let local = matches!(pid, 0x532 | 0x5a3);
            assert_eq!(local_eq(p), local);
            let (section, panel) = game_audio::equalizer(p.model).unwrap();
            let mut eq = Editor::open(section, panel, |_| None).unwrap();
            assert!(eq.set_curve(vec![2; 10]));
            let form = Form {
                saved: eq.preferences(),
                ..Default::default()
            };
            let mix = profile_mix(p, &form, None);
            assert_eq!(mix.headphones.unwrap().eq, [if local { 2 } else { 0 }; 10]);
            if !local {
                continue;
            }
            let route = Route {
                pid,
                rear: Some([1; 32]),
                source: Some([2; 32]),
                ..Default::default()
            };
            let mut list = List {
                active: [1; 32],
                available: vec![
                    Output {
                        key: [1; 32],
                        pid: Some(pid),
                        label: "Speaker".into(),
                        blade: None,
                    },
                    Output {
                        key: [2; 32],
                        pid: None,
                        label: "Source".into(),
                        blade: None,
                    },
                ],
            };
            assert!(route.ready(&list));
            assert!(
                !Route {
                    source: route.rear,
                    ..route
                }
                .ready(&list)
            );
            list.available[1].pid = Some(pid);
            assert!(!route.ready(&list));
            list.available[1].pid = None;
            for wrong in [Some(0x548), None] {
                list.available[0].pid = wrong;
                assert!(!route.ready(&list));
            }
        }
        for pid in [0x54c, 0x53e] {
            assert!(!local_eq(&PRODUCTS[&pid]));
        }
    }

    #[test]
    fn blade_dual_output_import_and_saved_monitor_keep_all_bands() {
        use crate::{
            catalog::PRODUCTS, equalizer::Editor, model::Library, synapse::profiles::fixtures,
        };
        use serde_json::json;
        for pid in [0x2b6, 0x2b7, 0x2b8, 0x2c5, 0x2c6, 0x2c7, 0x2e0, 0x2e1] {
            let p = &PRODUCTS[&pid];
            let path = format!("/fixture/devices/{pid}/");
            let curve = [4, -3, 2, 5, -4, 3, -2, 1, -1, 0];
            let data = json!({
                "guid":"id", "name":"Both outputs",
                "audioEqualizer":{"selectedMode":"headphones","presets":{
                    "selectedPreset":{"headphones":"custom","standard":"music"},
                    "headphones":[{"name":"custom","current":curve}],
                    "standard":[{"name":"music","current":[0,0,0,-2,-1,0,1,2,3,4]}]
                }}
            });
            let docs = [
                json!({"path":format!("{path}profiles/"),"common":{"itemsMap":{"id":true}}}),
                fixtures::doc(&format!("{path}profiles/id"), data),
                fixtures::doc(
                    &format!("{path}deviceMetadatas/1"),
                    json!({"activeProfileGuid":"id"}),
                ),
            ];
            let (library, report) = fixtures::convert(&Library::default(), &docs, &[]).unwrap();
            assert!(!report.contains("skipped"), "{pid:04X} {report}");
            let mut form = Form {
                saved: library.products[&pid].preferences["Both outputs"].clone(),
                ..Default::default()
            };
            let (section, panel) = game_audio::equalizer(pid).unwrap();
            for (current, next, expected) in [
                (1, 0, curve),
                (0, 1, [0, 0, 0, -2, -1, 0, 1, 2, 3, 4]),
                (1, 0, curve),
            ] {
                let mut eq = Editor::open(section, panel, |k| form.get(k)).unwrap();
                assert_eq!(eq.mode(), current);
                let mix = profile_mix(p, &form, None);
                assert!(mix.valid());
                assert_eq!(
                    mix.blade,
                    Some(if current == 1 {
                        blade::Port::Headphones
                    } else {
                        blade::Port::Speakers
                    })
                );
                assert_eq!(mix.headphones.unwrap().eq, expected);
                eq.set_mode(next);
                form.saved.extend(eq.preferences());
            }
        }
    }

    #[test]
    fn title_switches_change_only_live_mix_and_never_start_monitoring() {
        use game_audio::{Curves, Profiles, Style};
        let mut app = App::workspace(&Context::default());
        let p = &crate::catalog::PRODUCTS[&0x532];
        let form = Form::default();
        let baseline = app.tuned(p, &form, Mode::Live);
        let mut profiles = Profiles::default();
        profiles.set(game_audio::Output, Some(AudioProfile::Current));
        let curves = Curves {
            name: "Game".into(),
            immersive: [3; 10],
            competitive: [-2; 10],
        };
        for (style, eq) in [(Style::Competitive, -2), (Style::Immersive, 3)] {
            assert!(profiles.select_curves(curves.clone(), style));
            app.simulate_title_audio(p.model, profiles.clone());
            app.follow_game_monitor();
            assert!(app.surround.is_none() && !app.processing_apps());
            assert_eq!(
                app.tuned(p, &form, Mode::Live).headphones.unwrap().eq,
                [eq; 10]
            );
            assert_eq!(app.tuned(p, &form, Mode::Test), baseline);
        }
        profiles.set(game_audio::Output, Some(AudioProfile::Current));
        app.simulate_title_audio(p.model, profiles);
        assert_eq!(app.tuned(p, &form, Mode::Live), baseline);
    }
    #[test]
    fn title_curves_reach_every_local_playback_path_and_keep_device_guards() {
        use game_audio::{Curves, Style};
        let form = Form::default();
        let curves = Curves {
            name: "My title".into(),
            immersive: [3; 10],
            competitive: [-3; 10],
        };
        let mut count = 0;
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| p.pid == p.model && game_audio::Output.available(p.model))
        {
            if crate::catalog::levels::surround::supported(p.pid) {
                // Dual-speaker links use the separate Surround monitor.
                continue;
            }
            count += 1;
            let base = profile_mix(p, &form, None);
            let a = title_mix(p, base, &curves, Style::Immersive);
            let b = title_mix(p, base, &curves, Style::Competitive);
            assert!(
                a.valid() && b.valid() && a.master < b.master && b.master <= base.master,
                "{:04X}",
                p.pid
            );
            assert_eq!(a.blade, base.blade);
            assert_eq!(b.blade, base.blade);
            for (mix, expected, competitive) in [(a, 3, false), (b, -3, true)] {
                let plan = mix.headphones.unwrap();
                assert_eq!(plan.enabled, spatial::supported(p.pid));
                assert_eq!(plan.competitive, competitive && plan.enabled);
                assert_eq!(plan.eq[3..], [expected; 7]);
                assert_eq!(
                    plan.eq[..3],
                    if mix.blade == Some(blade::Port::Speakers) {
                        [0; 3]
                    } else {
                        [expected; 3]
                    }
                );
            }
        }
        assert_eq!(count, 36);
    }
    #[test]
    fn linked_programs_use_their_own_curve_at_the_right_frequencies() {
        let form = Form::default();
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| p.pid == p.model && game_audio::Output.available(p.model))
        {
            for mode in game_audio::Output.choices(p) {
                let plan = profile_mix(p, &form, Some(&mode)).headphones.unwrap();
                assert!(plan.valid());
                match mode {
                    AudioProfile::Competitive => assert!(plan.enabled && plan.competitive),
                    AudioProfile::Immersive => assert!(plan.enabled && !plan.competitive),
                    AudioProfile::Preset(name) if !game_audio::Output.native(p) => {
                        let (_, panel) = game_audio::equalizer(p.model).unwrap();
                        let values = &panel
                            .equalizer
                            .as_ref()
                            .unwrap()
                            .modes
                            .iter()
                            .flat_map(|m| &m.curves)
                            .find(|(n, _)| n == &name)
                            .unwrap()
                            .1;
                        let offset = 10 - values.len();
                        assert!(plan.eq[..offset].iter().all(|&v| v == 0));
                        let expected: Vec<_> =
                            values.iter().map(|v| (*v).clamp(-12, 12) as i8).collect();
                        assert_eq!(&plan.eq[offset..], expected, "{} · {name}", p.pid);
                    }
                    _ if game_audio::Output.native(p) => assert_eq!(plan.eq, [0; 10]),
                    _ => {}
                }
            }
        }
    }
    #[test]
    fn spatial_master_in_header_preserves_the_shared_preference() {
        let p = &crate::catalog::PRODUCTS[&1398];
        assert!(spatial_master(p, "Demo", HEADPHONES));
        assert!(spatial_master(p, "Calibration", CALIBRATION));
        assert!(!spatial_master(p, "Enhancement", "Bass Boost"));
        let group = Group {
            name: HEADPHONES,
            hardware: None,
            fields: vec![],
            model_fields: vec![],
        };
        let ctx = Context::default();
        let mut form = Form::default();
        let mut focus = Focus::default();
        let center = std::cell::Cell::new(Pos2::ZERO);
        let mut draw = |form: &mut Form, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 600., 500.)),
                    ..Default::default()
                },
                |ui| {
                    let mut card =
                        child(ui, rect(Pos2::ZERO, 0., 0., 350., 500.), "spatial-master");
                    let slot = CardHeaderSwitch::reserve(&mut card, tr(HEADPHONES), None);
                    center.set(slot.switch_center());
                    panel(&mut card, &group, form, false, &mut focus, None, Some(slot));
                },
            )
        };
        let first = draw(&mut form, vec![]);
        assert!(form.draft.is_empty());
        assert!(yes(&form, &spatial::field(SPATIAL), true));
        let title = crate::i18n::uppercase(tr(HEADPHONES));
        assert_eq!(
            first
                .shapes
                .iter()
                .filter(|item| matches!(
                    &item.shape, Shape::Text(t)
                        if t.galley.text() == title || t.galley.text() == tr("Spatial Audio")
                ))
                .count(),
            1
        );
        let pos = center.get();
        draw(&mut form, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                &mut form,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert_eq!(
            form.get(&spatial::field(SPATIAL)),
            Some(&Preference::Toggle(false))
        );
        assert_eq!(form.draft.len(), 1);
    }

    #[test]
    fn speaker_cards_drive_local_processing_without_changing_headphone_profiles() {
        let mut form = Form::default();
        for (g, n) in [("Voice Clarity", 43), ("Sound Normalization", 90)] {
            form.set(key(SOUND, g, "Enabled"), Preference::Toggle(true));
            form.set(key(SOUND, g, g), Preference::Number(n));
        }
        let plan = |pid: u16, form: &Form| {
            profile_mix(&crate::catalog::PRODUCTS[&pid], form, None)
                .headphones
                .unwrap()
        };
        for pid in [694, 695, 696] {
            let active = plan(pid, &form);
            assert_eq!(
                (active.voice, active.normalize, active.enabled),
                (43, 90, false)
            );
        }
        form.set(key(SOUND, FOCUS, "Enabled"), Preference::Toggle(true));
        for pid in [1330, 1443] {
            let active = plan(pid, &form);
            assert_eq!(
                (active.voice, active.normalize, active.enabled),
                (100, 0, false)
            );
        }
        let normal = plan(1398, &form);
        assert_eq!((normal.voice, normal.normalize), (0, 0));
        form.set(key(SOUND, FOCUS, "Enabled"), Preference::Toggle(false));
        form.set(
            key(SOUND, "Voice Clarity", "Enabled"),
            Preference::Toggle(false),
        );
        form.set(
            key(SOUND, "Sound Normalization", "Sound Normalization"),
            Preference::Number(0),
        );
        for pid in [694, 1330] {
            let off = plan(pid, &form);
            assert_eq!((off.voice, off.normalize), (0, 0));
        }
    }
    #[test]
    fn independent_boost_and_voice_keep_the_legacy_master_as_fallback() {
        let p = &crate::catalog::PRODUCTS[&1398];
        let mut form = Form::default();
        form.saved
            .insert(key(ENHANCE, COMBO, "Enabled"), Preference::Toggle(true));
        assert_eq!(strength(&form, p, "Voice Clarity"), 55);
        form.set(
            key(ENHANCE, COMBO, "Voice Clarity"),
            Preference::Toggle(false),
        );
        form.set(
            key(ENHANCE, COMBO, "Bass Boost Level"),
            Preference::Number(40),
        );
        let plan = profile_mix(p, &form, None).headphones.unwrap();
        assert_eq!((plan.voice, plan.bass, plan.normalize), (0, 40, 55));
    }
}
