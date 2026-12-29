//! Local headphone audition, spatial calibration and playback effects.
use super::*;
use crate::catalog::game_audio::{self, Mode as AudioProfile};
use crate::catalog::{
    Control,
    levels::{
        outputs::List,
        surround::{
            HEADPHONES, Mix, Mode, Route, Session,
            spatial::{self, CALIBRATION, POINTS, Plan},
        },
    },
};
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
        ..Mix::default()
    }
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

fn direction(degrees: f32) -> Vec2 {
    let (s, c) = degrees.to_radians().sin_cos();
    vec2(s, -c)
}
fn drag_angle(offset: Vec2, i: usize) -> i16 {
    let degrees = offset.x.atan2(-offset.y).to_degrees().round() as i16;
    let p = POINTS[i];
    // Continue a rear drag across the -180/180 seam instead of jumping
    // to the opposite end of the slider.
    let relative = (degrees - p.azimuth + 180).rem_euclid(360) - 180;
    (p.azimuth + relative).clamp(p.min, p.max)
}
#[derive(Default, Clone, Copy)]
struct Focus {
    upper: bool,
    selected: usize,
}
fn switch(ui: &mut Ui, form: &mut Form, key: &str, title: &str, default: bool) {
    let mut on = yes(form, key, default);
    if field_switch(ui, &mut on, tr(title)).changed() {
        form.set(key.into(), Preference::Toggle(on));
    }
}
fn diagram(ui: &mut Ui, form: &mut Form, adjust: bool, focus: &mut Focus, playing: Option<u8>) {
    let upper = adjust && focus.upper;
    let available = ui.available_width();
    let height = available.clamp(190., 348.);
    let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
    let center = rect.center();
    let radius = 0.5 * height.min(rect.width()) - 24.;
    let painter = ui.painter();
    for d in [0.4, 0.7, 1.] {
        painter.circle_stroke(center, radius * d, Stroke::new(1., Color32::from_gray(55)));
    }
    for t in (0..360).step_by(15) {
        let v = direction(t as f32);
        painter.line_segment(
            [center + v * (radius - 4.), center + v * radius],
            Stroke::new(1., SOFT),
        );
    }
    painter.circle_filled(center, 18., Color32::from_gray(43));
    painter.line_segment(
        [center - vec2(0., 7.), center - vec2(0., 25.)],
        Stroke::new(2., GREEN),
    );
    painter.circle_stroke(center, 18., Stroke::new(1.5, SOFT));
    let mut markers = Vec::<Pos2>::new();
    for (i, pos) in POINTS
        .iter()
        .enumerate()
        .filter(|(i, _)| (*i >= 7) == upper)
    {
        let a = angle(form, i);
        let unit = direction(f32::from(a));
        // Use an even ring until adjacent handles meet at their angle limits.
        let outside = center + unit * radius;
        let xy = if markers.iter().any(|p| p.distance(outside) < 36.) {
            center + unit * (radius - 37.)
        } else {
            outside
        };
        markers.push(xy);
        let bounds = Rect::from_center_size(xy, Vec2::splat(if upper { 40. } else { 32. }));
        let r = ui.interact(
            bounds,
            ui.id().with(("virtual-speaker", i)),
            if adjust {
                Sense::click_and_drag()
            } else {
                Sense::click()
            },
        );
        if r.clicked() || r.drag_started() {
            focus.selected = i;
        }
        if adjust
            && r.dragged()
            && let Some(at) = r
                .interact_pointer_pos()
                .filter(|v| v.distance(center) > 24.)
        {
            let new = drag_angle(at - center, i);
            if new != a {
                form.set(spatial::field(pos.code), Preference::Number(new.into()));
            }
        }
        let active = playing == Some(i as u8);
        let col = if active || r.hovered() || r.dragged() || focus.selected == i {
            GREEN
        } else {
            SOFT
        };
        let painter = ui.painter();
        painter.line_segment(
            [center + unit * 25., xy],
            Stroke::new(1., col.gamma_multiply(0.45)),
        );
        painter.circle(
            xy,
            bounds.width() * 0.5 - 1.,
            if active { GREEN } else { PANEL },
            Stroke::new(1.5, col),
        );
        painter.text(
            xy,
            Align2::CENTER_CENTER,
            pos.short,
            FontId::proportional(12.),
            if active { BLACK } else { col },
        );
        r.on_hover_text(format!("{} · {a}°", tr(pos.name)));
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
    diagram(ui, form, height, focus, playing);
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
    let mut targets = list
        .available
        .iter()
        .filter(|o| target.render_product(o.pid));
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
                    target.render_product(o.pid)
                } else {
                    o.pid != Some(target.pid) && target.rear != Some(o.key)
                } {
                    ui.selectable_value(slot, Some(o.key), &o.label);
                }
            }
        });
    }
    if !list.available.iter().any(|o| target.render_product(o.pid)) {
        caption(ui, tr("Connect this device to select a playback output."));
    }
}
impl App {
    pub(in crate::ui) fn follow_game_monitor(&self) {
        let session = self
            .surround
            .as_ref()
            .filter(|s| s.mode == Mode::Live && s.route.front.is_none());
        #[cfg(target_os = "linux")]
        let session = self
            .app_audio
            .get(&crate::catalog::levels::Flow::Playback)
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
        self.headphone_adjustments(p, &saved);
    }
    pub(super) fn tuned(&self, p: &Product, form: &Form, mode: Mode) -> Mix {
        let active = (mode == Mode::Live)
            .then(|| self.game_tone(p.model))
            .flatten();
        profile_mix(p, form, active)
    }
    pub(super) fn game_audio_controls(&mut self, ui: &mut Ui, p: &Product, form: &Form) {
        if self.processing_apps() {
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
        let active = self.surround.as_ref().is_some_and(|s| {
            s.route.pid == p.pid && s.mode == Mode::Live && s.route.front.is_none()
        });
        let active_effect = [FOCUS, "Voice Clarity", "Sound Normalization"]
            .into_iter()
            .any(|g| monitored(p, g) && yes(form, &key(SOUND, g, "Enabled"), false));
        if software || rendered || active_effect {
            caption(
                ui,
                if active {
                    tr("Processing the selected playback source.")
                } else {
                    tr("Start local monitoring to hear software presets and effects.")
                },
            );
        }
        if active {
            if command(ui, tr("Stop local monitoring")).clicked()
                && let Some(s) = &self.surround
            {
                s.stop();
            }
            return;
        }
        ui.push_id("linked-monitor", |ui| {
            ui.collapsing(tr("Local audio processing"), |ui| {
                if self.surround.is_some() || self.mixer.session.is_some() {
                    caption(ui, tr("Stop the other playback or mic preview first."));
                    return;
                }
                caption(
                    ui,
                    tr("Monitor a separate playback output. The source stays audible. The latest linked program sets the mix for this output. Audio stays in memory."),
                );
                let profile = self.library.products.get(&p.model).map_or("Default", |v| v.selected.as_str()).to_owned();
                let id = egui::Id::new(("spatial-demo", p.pid, &profile));
                let mut route = ui.data(|d| d.get_temp::<Route>(id)).unwrap_or(Route {
                    pid: p.pid,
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
                        match Session::start(route, profile, self.tuned(p, form, Mode::Live), Mode::Live) {
                            Ok(s) => self.surround = Some(s),
                            Err(e) => self.info(format!("{e:#}")),
                        }
                    }
                });
            });
        });
    }
    pub(super) fn headphone_adjustments(&self, p: &Product, preferences: &Preferences) {
        #[cfg(target_os = "linux")]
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
            if session.mode == Mode::Mic {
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
                    "To process other audio, select a separate playback output as the source. Monitoring keeps that output audible and never saves audio.",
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
    fn rear_angles_never_flip_across_the_seam() {
        assert_eq!(drag_angle(direction(-176.), 3), 180);
        assert_eq!(drag_angle(direction(174.), 4), -180);
        for (i, p) in POINTS.iter().enumerate() {
            assert_eq!(drag_angle(direction(f32::from(p.azimuth)), i), p.azimuth);
        }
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
