//! Only these visible controls start listening. No user input or output
//! from a different product may be substituted on a reconnect.
#[cfg(windows)]
mod headset;
use super::*;
use crate::catalog::{
    Control,
    levels::{
        outputs,
        surround::{
            Mix, Mode, Session,
            voice::{self, Plan},
        },
    },
    valkyrie::SIDE,
};
const MIC: &str = "Mic";
const LIMITER: &str = "Analog Gain Limiter";
const HIGH_PASS: &str = "High Pass Filter";
const BYPASS: &str = "Bypass local filters";
pub(super) const LOCAL_LIMITER: &str = "Local peak limiter";
pub(super) const LOCAL_HIGH_PASS: &str = "Local high-pass filter (80 Hz)";
const GATE: &str = "Voice Gate";
const LEVEL: &str = "Voice Gate Level";

pub(super) fn has_preview(p: &Product) -> bool {
    voice::supported(p.pid)
}
pub(super) fn enhancements(g: &Group) -> bool {
    !g.fields.is_empty()
        && (matches!(
            g.name,
            "Enhancements" | "Mic Enhancement" | "Mic Enhancements"
        ) || g.fields.iter().any(|f| {
            f.label == GATE || f.label == "Mic AI Noise Cancellation" || f.label == BYPASS
        }))
}
// Use the same capability check as the panel. A saved setting for a
// hardware switch must not add a second, invisible filter to the mic.
pub(super) fn local_effect(p: &Product, group: &str, label: &str) -> bool {
    if group == "Microphone" && voice::seiren_v2(p.pid) {
        return label == LIMITER || (p.pid == 0x542 && label == HIGH_PASS);
    }
    matches!(
        label,
        GATE | "Mic AI Noise Cancellation"
            | "Vocal Clarity"
            | "Mic Noise Cancellation"
            | "Volume Normalization"
    ) && !superseded(p, group, label, false)
}
fn read(form: &Form, group: &str, label: &str, default: i32) -> i32 {
    if let Some(Preference::Number(n)) = form.get(&key(MIC, group, label)) {
        return *n;
    }
    if label == LEVEL
        && let Some(Preference::Choice(old)) = form.get(&key(MIC, group, GATE))
    {
        return match old.as_str() {
            "Low" => 1,
            "Medium" => 3,
            "High" => 5,
            _ => default,
        };
    }
    default
}

fn gate_level(form: &Form, group: &str, field: &panels::Field) -> i32 {
    if !field.wide_gate() {
        return read(form, group, LEVEL, 2).clamp(1, 5);
    }
    let raw = read(form, group, LEVEL, 50);
    if (1..=5).contains(&raw)
        && form.get(&key(MIC, group, panels::GATE_SCALE)) != Some(&Preference::Number(100))
    {
        raw * 20
    } else {
        raw.clamp(0, 100)
    }
}

fn set_level(form: &mut Form, group: &str, field: &panels::Field, value: i32) {
    if field.wide_gate() {
        form.set(key(MIC, group, panels::GATE_SCALE), Preference::Number(100));
    }
    form.set(key(MIC, group, &field.label), Preference::Number(value));
}
fn enabled(form: &Form, group: &str, label: &str) -> bool {
    form.get(&key(MIC, group, label))
        .and_then(|p| {
            if let Preference::Toggle(on) = p {
                Some(*on)
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            matches!(group, "Mic Enhancement" | "Mic Enhancements")
                && matches!(
                    form.get(&key(MIC, group, "Enabled")),
                    Some(Preference::Toggle(true))
                )
        })
}
pub(super) fn settings(
    ui: &mut Ui,
    form: &mut Form,
    g: &Group,
    header: Option<(&str, CardHeaderSwitch)>,
) {
    let seiren = g.fields.iter().any(|f| f.label == BYPASS);
    if seiren {
        caption(
            ui,
            tr(
                "These filters affect Mic Preview and the app mic only. Direct USB capture and Stream Mixer bypass them.",
            ),
        );
    }
    let mut fields = g.fields.clone();
    if g.name == "Microphone" {
        // Main volume belongs immediately below the master. Voice effects keep
        // their own switch and level together beneath it.
        fields.sort_by_key(|f| match f.label.as_str() {
            "Enabled" => 0,
            "Microphone Volume" | "Mic Volume" => 1,
            _ => 2,
        });
    }
    for toggle in &fields {
        if toggle.kind == "range" && toggle.label.ends_with(" Level") {
            continue;
        }
        let name = toggle.label.as_str();
        let k = key(MIC, g.name, name);
        ui.push_id(&k, |ui| {
            if toggle.kind != "toggle" {
                if let Some(v) = edit(ui, toggle, form.get(&k), false) {
                    form.set(k.clone(), v);
                }
                return;
            }
            let mut on = enabled(form, g.name, name);
            let label = format!("{name} Level");
            let level = g.fields.iter().find(|f| f.label == label);
            if master_switch(
                ui,
                header
                    .filter(|(label, _)| *label == name)
                    .map(|(_, slot)| slot),
                &mut on,
                tr(match name {
                    LIMITER if seiren => LOCAL_LIMITER,
                    HIGH_PASS if seiren => LOCAL_HIGH_PASS,
                    _ => name,
                }),
            )
            .changed()
            {
                if name == GATE
                    && matches!(form.get(&k), Some(Preference::Choice(_)))
                    && let Some(field) = level
                {
                    set_level(form, g.name, field, gate_level(form, g.name, field));
                }
                form.set(k.clone(), Preference::Toggle(on));
            }
            if let Some(f) = level {
                let mut value = if name == GATE {
                    gate_level(form, g.name, f)
                } else {
                    read(form, g.name, &label, 55).clamp(f.min, f.max)
                };
                if amount(
                    ui,
                    "mic-level",
                    &mut value,
                    f.min..=f.max,
                    f.step,
                    &unit(f),
                    on,
                ) {
                    set_level(form, g.name, f, value);
                }
            }
        });
    }
    caption(
        ui,
        if cfg!(target_os = "linux") {
            tr(
                "Listen in Mic Preview or choose UnSynapsed Mic in your voice app when processing is active.",
            )
        } else {
            tr("Listen in Mic Preview or use a virtual cable for calls.")
        },
    );
}
pub(super) fn mix(p: &Product, form: &Form) -> Mix {
    let mut plan = Plan::default();
    let bypass = voice::seiren_v2(p.pid) && enabled(form, "Microphone", BYPASS);
    let strength = |title: &str, name: &str| {
        if enabled(form, title, name) {
            read(form, title, &format!("{name} Level"), 55).clamp(10, 100) as u8
        } else {
            0
        }
    };
    for g in panels::for_tab(p.model, MIC) {
        for f in &g.fields {
            let name = f.label.as_str();
            if !local_effect(p, &g.title, name) {
                continue;
            }
            match name {
                LIMITER => plan.limiter = !bypass && enabled(form, &g.title, name),
                HIGH_PASS => plan.high_pass = !bypass && enabled(form, &g.title, name),
                GATE if enabled(form, &g.title, GATE) => {
                    if let Some(field) = g.fields.iter().find(|f| f.label == LEVEL) {
                        let scale = if field.wide_gate() { 1 } else { 20 };
                        plan.gate = Some(gate_level(form, &g.title, field) as u8 * scale);
                    }
                }
                "Volume Normalization" => plan.normalize = strength(&g.title, name),
                "Vocal Clarity" => plan.clarity = strength(&g.title, name),
                "Mic Noise Cancellation" => plan.denoise = strength(&g.title, name),
                "Mic AI Noise Cancellation" if enabled(form, &g.title, name) => {
                    plan.denoise = 100;
                }
                _ => {}
            }
        }
        if g.title == "Mic Equalizer"
            && !p.controls.contains(&Control::MicEq)
            && let Some(eq) = crate::equalizer::Editor::open(MIC, g, |k| form.get(k))
        {
            for (i, (f, db)) in g
                .fields
                .iter()
                .filter(|f| f.kind == "range")
                .zip(eq.gains())
                .take(10)
                .enumerate()
            {
                let freq = f.label.trim_end_matches("Hz");
                let (num, mult) = freq.strip_suffix('k').map_or((freq, 1), |n| (n, 1000));
                if let Ok(hz) = num.parse::<u16>()
                    && let Some(hz) = hz.checked_mul(mult)
                    && (20..=20000).contains(&hz)
                {
                    plan.eq[i] = (*db).clamp(-12, 12) as i8;
                    plan.hz[i] = hz;
                }
            }
        }
    }
    Mix {
        // Seiren preview has an independent 15% safety cap in the renderer.
        rear: if voice::seiren_v2(p.pid) { 100 } else { 40 },
        mic: Some(plan),
        ..Mix::default()
    }
}

fn preview_meter(ui: &mut Ui, p: &Product, meter: f32, opened: bool) {
    ui.add(
        eframe::egui::ProgressBar::new(meter)
            .fill(GREEN)
            .desired_height(6.),
    );
    if !opened {
        caption(ui, tr("Opening microphone…"));
    } else if p
        .controls
        .iter()
        .any(|&c| hardware::control_group(c) == SIDE)
    {
        // The headset can also feed the dry mic directly into the headphones.
        caption(
            ui,
            trf!("If you hear your voice twice, lower {0}.", tr(SIDE)),
        );
    }
}

pub(super) fn sidetone(form: &Form) -> Mix {
    Mix::sidetone(read(form, SIDE, SIDE, 25).clamp(0, 100) as u8)
}

impl App {
    pub(super) fn mic_preview(&mut self, ui: &mut Ui, p: &Product, form: &Form) {
        ui.add_space(10.);
        ui.label(tr("Mic Preview"));
        self.listen(ui, p, mix(p, form), Mode::Mic);
    }

    pub(super) fn local_sidetone(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        // A verified adapter monitor has its own separate, reviewed
        // controls. Never hide Stop while a local session is ending.
        #[cfg(windows)]
        if headset::show(ui, self, p) && self.surround.is_none() {
            return;
        }
        // Persist a level only. An imported or remembered Enabled bit
        // never represents consent to reopen a microphone.
        ui.label(tr("Local sidetone"));
        self.local_gesture(ui, p, form, |ui, form| {
            let mut n = i32::from(sidetone(form).rear);
            if amount(ui, "sidetone-level", &mut n, 0..=100, 1, "%", true) {
                form.set(key(MIC, SIDE, SIDE), Preference::Number(n));
            }
        });
        caption(
            ui,
            tr(
                "Use headphones only. The monitor plays at up to 15% of the mic signal. It stops on sustained loud input, disconnect or leaving this device.",
            ),
        );
        if !self.hardware.connected.contains(&p.pid)
            || self.hardware.selected != Some(p.pid)
            || self.catalog_preview(p.pid)
        {
            caption(ui, tr("Connect the headset output to listen."));
            return;
        }
        let mix = sidetone(form);
        if let Some(session) = &self.surround
            && session.mode == Mode::Sidetone
            && session.route.pid == p.pid
        {
            session.update(mix);
        }
        self.listen(ui, p, mix, Mode::Sidetone);
    }

    fn listen(&mut self, ui: &mut Ui, p: &Product, mix: Mix, mode: Mode) {
        let pid = p.pid;
        let local = mode == Mode::Sidetone;
        if self.audio_route.active() {
            caption(ui, tr("Stop the other playback or mic preview first."));
            return;
        }
        if self.mixer.session.is_some() {
            caption(ui, tr("Stop Stream Mixer before listening to this mic."));
            return;
        }
        if !local
            && crate::catalog::levels::binding(p, crate::catalog::levels::Flow::Capture).is_none()
        {
            let ready = self.confirmation.is_none() && self.pending.is_none() && ui.is_enabled();
            if let Some(r) = self.hardware.mixer.preview_input(ui, pid, ready) {
                self.send(Job::SystemAudio(r));
            } else {
                self.channel_report_button(ui, pid, crate::catalog::levels::Flow::Capture);
            }
        }
        let mic = self.hardware.mixer.preview_channel(pid);
        if self.processing_apps() {
            caption(
                ui,
                if local {
                    tr("Stop app processing before starting a separate monitor.")
                } else {
                    tr("Stop app processing to use Mic Preview.")
                },
            );
            return;
        }
        if let Some(s) = &self.surround {
            if s.mode == mode && s.route.pid == pid {
                if !local
                    && !mic.is_some_and(|m| {
                        m.muted != Some(true)
                            && s.route
                                .rear
                                .is_some_and(|out| voice::route(pid, m, out) == s.route)
                    })
                {
                    s.stop();
                }
                let peak = f32::from(s.peak()) / 100.;
                let id = ui.make_persistent_id(("mic-peaks", pid, local));
                let meter = ui.data_mut(|d| {
                    let held = d.get_temp::<f32>(id).unwrap_or(0.);
                    let now = peak.max(held * 0.90);
                    d.insert_temp(id, now);
                    now
                });
                preview_meter(ui, p, meter, s.opened());
                if (local || voice::seiren_v2(pid))
                    && s.opened()
                    && let Some(input) = mic
                    && let Some(out) = s.route.rear
                {
                    let output = self
                        .output_list()
                        .and_then(|r| r.as_ref().ok())
                        .map_or(tr("Unavailable"), |list| {
                            list.label_or(out, tr("Unavailable"))
                        });
                    caption(ui, format!("{} · {} → {}", tr("Live"), input.label, output));
                }
                if command(
                    ui,
                    if local {
                        tr("Stop local sidetone")
                    } else {
                        tr("Stop mic preview")
                    },
                )
                .clicked()
                {
                    s.stop();
                }
            } else if command(
                ui,
                match s.mode {
                    Mode::Sidetone => tr("Stop local sidetone"),
                    Mode::Mic => tr("Stop mic preview"),
                    _ => tr("Stop playback"),
                },
            )
            .clicked()
            {
                s.stop();
            }
            return;
        }
        let Some(input) = mic.cloned() else {
            caption(
                ui,
                if voice::seiren_v2(pid) {
                    tr("Connect a USB microphone with an active input.")
                } else {
                    tr("Select a connected headset microphone to listen.")
                },
            );
            return;
        };
        #[cfg(windows)]
        if let Some(reason) = headset::blocked(&input) {
            caption(ui, tr(reason));
            return;
        }
        if input.muted == Some(true) {
            caption(ui, tr("Unmute the microphone to listen."));
            return;
        }
        if self.output_list().is_none() {
            self.refresh_speakers();
        }
        let id = ui.make_persistent_id(("mic-output", pid, local));
        let mut output = None;
        match self.output_list() {
            Some(Ok(list)) => {
                let mut devices = list.available.iter().filter(|o| o.pid == Some(pid));
                output = ui
                    .data(|d| d.get_temp::<outputs::Key>(id))
                    .filter(|id| devices.clone().any(|o| o.key == *id));
                if let Some(first) = devices.next() {
                    if devices.next().is_none() {
                        output = Some(first.key);
                        ui.label(&first.label);
                    } else {
                        ComboBox::from_id_salt(id)
                            .width(ui.available_width().min(380.))
                            .truncate()
                            .selected_text(
                                output.map_or(tr("Choose headphones"), |k| list.label(k)),
                            )
                            .show_ui(ui, |ui| {
                                for o in list.available.iter().filter(|o| o.pid == Some(pid)) {
                                    ui.selectable_value(&mut output, Some(o.key), &o.label);
                                }
                            });
                    }
                } else {
                    caption(
                        ui,
                        if voice::seiren_v2(pid) {
                            tr("Choose headphones")
                        } else {
                            tr("Connect the headset output to listen.")
                        },
                    );
                }
            }
            Some(Err(e)) => caption(ui, notice(e)),
            None => {
                caption(ui, tr("Reading playback devices…"));
                return;
            }
        }
        if let Some(out) = output {
            ui.data_mut(|d| d.insert_temp(id, out));
            if !local {
                caption(
                    ui,
                    if voice::seiren_v2(pid) {
                        tr(
                            "Use headphones on the microphone jack. Preview stops after 60 seconds or on sustained loud input.",
                        )
                    } else {
                        tr(
                            "Hear this mic in your headset for up to 60 seconds. Leaving Mic stops the preview.",
                        )
                    },
                );
            } else {
                caption(ui, format!("{} · {}", tr("Microphone"), input.label));
            }
            if primary(
                ui,
                if local {
                    tr("Start local sidetone")
                } else {
                    tr("Start mic preview")
                },
                mix.rear > 0 && self.confirmation.is_none() && self.pending.is_none(),
            ) {
                let profile = self
                    .library
                    .products
                    .get(&p.model)
                    .map_or("Default", |v| v.selected.as_str())
                    .to_owned();
                match Session::start(voice::route(pid, &input, out), profile, mix, mode) {
                    Ok(s) => self.surround = Some(s),
                    Err(e) => self.info(e.to_string()),
                }
            }
        } else if command(ui, tr("Refresh playback devices")).clicked() {
            self.refresh_speakers();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_playback_scan_offers_refresh_instead_of_starting_with_a_cached_output() {
        use crate::catalog::levels::{Channel, Flow};
        use crate::ui::offscreen_frame;
        use eframe::egui::Shape;

        let pid = 0x560;
        for (mode, start) in [
            (Mode::Mic, tr("Start mic preview")),
            (Mode::Sidetone, tr("Start local sidetone")),
        ] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let prepare = |app: &mut App| {
                offscreen_frame(&ctx, Default::default(), |ui| {
                    let _ = app.hardware.mixer.preview_input(ui, pid, false);
                });
            };
            prepare(&mut app);
            app.hardware.mixer.received(
                pid,
                Flow::Capture,
                Ok(vec![Channel {
                    id: "mic".into(),
                    label: "Headset mic".into(),
                    usb: Default::default(),
                    levels: vec![0.5],
                    muted: Some(false),
                }]),
            );
            prepare(&mut app);
            let output = |id| outputs::Output {
                key: [id; 32],
                pid: Some(pid),
                label: format!("Headset {id}"),
                blade: None,
            };
            let mut frame = |result| {
                app.speakers_received(false, result);
                offscreen_frame(&ctx, Default::default(), |ui| {
                    app.listen(ui, &PRODUCTS[&pid], Mix::sidetone(25), mode);
                })
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
            };
            let first = frame(Ok(outputs::List {
                active: [1; 32],
                available: vec![output(1)],
            }));
            assert!(first.iter().any(|s| s == start));
            let failed = frame(Err("No audio devices found.".into()));
            assert!(!failed.iter().any(|s| s == start));
            assert!(failed.iter().any(|s| s == tr("Refresh playback devices")));
            let recovered = frame(Ok(outputs::List {
                active: [2; 32],
                available: vec![output(2), output(1)],
            }));
            assert!(recovered.iter().any(|s| s == start));
            assert!(recovered.iter().any(|s| s == "Headset 1"));
            assert!(app.surround.is_none());
        }
    }

    #[test]
    fn local_sidetone_ignores_stored_consent_and_never_changes_voice_app_effects() {
        use crate::catalog::PRODUCTS;
        for pid in [0x521, 0x527, 0x529, 0x554, 0x560, 0x56d, 0x59f, 0x5b6] {
            let p = &PRODUCTS[&pid];
            assert!(has_preview(p) && voice::local_sidetone(pid));
            assert!(
                panels::for_tab(p.model, MIC)
                    .iter()
                    .any(|g| g.title == SIDE)
            );
            let mut form = Form::default();
            assert_eq!(sidetone(&form), Mix::sidetone(25));
            let preview = mix(p, &form);
            for enabled in [true, false] {
                form.set(key(MIC, SIDE, "Enabled"), Preference::Toggle(enabled));
                for level in [0, 1, 15, 50, 100] {
                    form.set(key(MIC, SIDE, SIDE), Preference::Number(level));
                    assert_eq!(sidetone(&form), Mix::sidetone(level as u8));
                    assert_eq!(mix(p, &form), preview);
                }
            }
        }
    }

    #[test]
    fn gate_import_keeps_units_off_state_and_low_raw_values_in_the_monitor() {
        use crate::{model::Library, synapse::profiles::fixtures};
        use serde_json::json;
        let import = |pid, on, value| {
            let root = format!("/fixture/devices/{pid}/");
            let docs = [
                json!({"path":format!("{root}profiles/"),"common":{"itemsMap":{"a":true}}}),
                fixtures::doc(
                    &format!("{root}profiles/a"),
                    json!({
                        "guid":"a", "name":"Gate", "micSensitivity":{"isEnabled":on,"value":value}
                    }),
                ),
                fixtures::doc(
                    &format!("{root}deviceMetadatas/1"),
                    json!({"activeProfileGuid":"a"}),
                ),
            ];
            let (library, report) = fixtures::convert(&Library::default(), &docs, &[]).unwrap();
            let saved = library.products[&pid].preferences["Gate"].clone();
            (
                Form {
                    saved,
                    ..Default::default()
                },
                report,
            )
        };
        let level = key(MIC, "Microphone", LEVEL);
        let enabled = key(MIC, "Microphone", GATE);
        for pid in [0x0520, 0x0554] {
            let p = &PRODUCTS[&pid];
            assert!(has_preview(p));
            for on in [true, false] {
                for raw in [0, 1, 5, 50, 100] {
                    let (form, report) = import(pid, on, raw);
                    assert!(!report.contains("skipped 1 settings"), "{report}");
                    assert_eq!(form.get(&level), Some(&Preference::Number(raw)));
                    assert_eq!(form.get(&enabled), Some(&Preference::Toggle(on)));
                    assert!(p.profile_values(&form.saved).next().is_none());
                    assert_eq!(mix(p, &form).mic.unwrap().gate, on.then_some(raw as u8));
                }
            }
            for raw in [-1, 101] {
                let (form, report) = import(pid, true, raw);
                assert!(report.contains("skipped 1 settings"), "{report}");
                assert!(form.get(&level).is_none());
            }
        }
        // The other ten factory profiles contain a disabled 50 but
        // their five-step microphone editors have no product override.
        for pid in [
            0x051a, 0x051c, 0x051e, 0x0521, 0x0527, 0x0528, 0x0529, 0x052d, 0x0533, 0x0549,
        ] {
            let p = &PRODUCTS[&pid];
            let (off, report) = import(pid, false, 50);
            assert!(report.contains("skipped 1 settings"), "{pid:04X} {report}");
            assert_eq!(off.get(&enabled), Some(&Preference::Toggle(false)));
            assert!(off.get(&level).is_none());
            assert_eq!(mix(p, &off).mic.unwrap().gate, None);
            for raw in 1..=5 {
                let (form, _) = import(pid, true, raw);
                assert_eq!(
                    mix(p, &form).mic.unwrap().gate,
                    Some(raw as u8 * 20),
                    "{pid:04X}"
                );
            }
        }
    }

    #[test]
    fn legacy_five_step_profiles_keep_strength_until_a_raw_edit() {
        for pid in [0x0520, 0x0554] {
            let p = &PRODUCTS[&pid];
            let mut form = Form::default();
            let group = "Microphone";
            let field = panels::for_tab(pid, MIC)
                .iter()
                .flat_map(|p| &p.fields)
                .find(|f| f.wide_gate())
                .unwrap();
            form.saved
                .insert(key(MIC, group, GATE), Preference::Toggle(true));
            for previous in 1..=5 {
                form.saved
                    .insert(key(MIC, group, LEVEL), Preference::Number(previous));
                assert_eq!(gate_level(&form, group, field), previous * 20);
                assert_eq!(mix(p, &form).mic.unwrap().gate, Some(previous as u8 * 20));
            }
            set_level(&mut form, group, field, 5);
            assert_eq!(mix(p, &form).mic.unwrap().gate, Some(5));
            form.saved.extend(std::mem::take(&mut form.draft));
            let json = serde_json::to_string(&form.saved).unwrap();
            form.saved = serde_json::from_str(&json).unwrap();
            assert_eq!(mix(p, &form).mic.unwrap().gate, Some(5));
        }
    }

    #[test]
    fn kraken_mic_preview_applies_enhancements_without_duplication_of_hardware_eq() {
        for pid in [0x567, 0x568] {
            let p = &PRODUCTS[&pid];
            assert!(has_preview(p) && p.controls.contains(&Control::MicEq));
            let panel = panels::for_tab(p.model, MIC)
                .iter()
                .find(|g| g.title == "Mic Equalizer")
                .unwrap();
            let mut eq = crate::equalizer::Editor::open(MIC, panel, |_| None).unwrap();
            assert!(eq.select("Mic", "Custom"));
            eq.edit(vec![6; 10]);
            let mut form = Form {
                saved: eq.preferences(),
                ..Default::default()
            };
            let setting = |label: &str| key(MIC, "Mic Enhancements", label);
            for (name, level) in [
                ("Vocal Clarity", 42),
                ("Volume Normalization", 77),
                ("Mic Noise Cancellation", 65),
                (GATE, 4),
            ] {
                form.saved.insert(setting(name), Preference::Toggle(true));
                form.saved
                    .insert(setting(&format!("{name} Level")), Preference::Number(level));
            }
            let plan = mix(p, &form).mic.unwrap();
            assert_eq!(
                plan,
                Plan {
                    clarity: 42,
                    normalize: 77,
                    denoise: 65,
                    gate: Some(80),
                    ..Plan::default()
                }
            );
            form.set(setting("Vocal Clarity Level"), Preference::Number(100));
            form.set(setting(GATE), Preference::Toggle(false));
            let changed = Plan {
                clarity: 100,
                gate: None,
                ..plan
            };
            assert_eq!(mix(p, &form).mic, Some(changed));
            {
                let app = App::workspace(&Context::default());
                assert_eq!(app.app_mix(p, &form, Mode::Mic).mic, Some(changed));
                assert!(app.app_audio.is_empty());
            }
        }
    }

    #[test]
    fn hardware_noise_cancellation_is_never_applied_to_monitor_audio_twice() {
        for pid in [0x057c, 0x05a4, 0x05b3] {
            let p = &crate::catalog::PRODUCTS[&pid];
            let mut f = Form::default();
            for (section, name) in [
                ("Mic Enhancements", "Mic Noise Cancellation"),
                ("Enhancements", "Mic Noise Cancellation"),
                ("Microphone", "Mic AI Noise Cancellation"),
            ] {
                f.saved
                    .insert(key(MIC, section, name), Preference::Toggle(true));
            }
            assert_eq!(mix(p, &f).mic.unwrap().denoise, 0, "{pid:04x}");
        }
    }
    #[test]
    fn imported_mic_toggles_and_legacy_gate_are_independent() {
        let p = &crate::catalog::PRODUCTS[&1398];
        let mut f = Form::default();
        let title = "Mic Enhancement";
        f.saved
            .insert(key(MIC, title, "Enabled"), Preference::Toggle(true));
        f.saved.insert(
            key(MIC, title, "Volume Normalization"),
            Preference::Toggle(false),
        );
        f.saved.insert(
            key(MIC, title, "Vocal Clarity Level"),
            Preference::Number(64),
        );
        f.saved
            .insert(key(MIC, title, GATE), Preference::Choice("High".into()));
        let plan = mix(p, &f).mic.unwrap();
        assert_eq!(
            (plan.clarity, plan.normalize, plan.gate),
            (64, 0, Some(100))
        );
        f.draft
            .insert(key(MIC, title, LEVEL), Preference::Number(3));
        assert_eq!(mix(p, &f).mic.unwrap().gate, Some(60));
    }
}
