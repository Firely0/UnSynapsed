//! Only this visible control starts a preview. No user input or output
//! from a different product may be substituted on a reconnect.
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
};
const MIC: &str = "Mic";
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
        ) || g
            .fields
            .iter()
            .any(|f| f.label == GATE || f.label == "Mic AI Noise Cancellation"))
}
// Use the same capability check as the panel. A saved setting for a
// hardware switch must not add a second, invisible filter to the mic.
pub(super) fn local_effect(p: &Product, group: &str, label: &str) -> bool {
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
            if master_switch(
                ui,
                header
                    .filter(|(label, _)| *label == name)
                    .map(|(_, slot)| slot),
                &mut on,
                tr(name),
            )
            .changed()
            {
                if name == GATE && matches!(form.get(&k), Some(Preference::Choice(_))) {
                    let old = read(form, g.name, LEVEL, 2);
                    form.set(key(MIC, g.name, LEVEL), Preference::Number(old));
                }
                form.set(k.clone(), Preference::Toggle(on));
            }
            let label = format!("{name} Level");
            if let Some(f) = g.fields.iter().find(|f| f.label == label) {
                let mut value = read(form, g.name, &label, if name == GATE { 2 } else { 55 })
                    .clamp(f.min, f.max);
                if amount(
                    ui,
                    "mic-level",
                    &mut value,
                    f.min..=f.max,
                    f.step,
                    &unit(f),
                    on,
                ) {
                    form.set(key(MIC, g.name, &label), Preference::Number(value));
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
            tr(
                "Listen to these effects in Mic Preview. They do not change the microphone feed in other apps.",
            )
        },
    );
}
pub(super) fn mix(p: &Product, form: &Form) -> Mix {
    let mut plan = Plan::default();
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
                GATE if enabled(form, &g.title, GATE) => {
                    plan.gate = read(form, &g.title, LEVEL, 2).clamp(1, 5) as u8 * 20;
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
        rear: 40,
        mic: Some(plan),
        ..Mix::default()
    }
}

fn preview_meter(ui: &mut Ui, p: &Product, meter: f32, opened: bool) {
    use crate::catalog::valkyrie::SIDE;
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

impl App {
    pub(super) fn mic_preview(&mut self, ui: &mut Ui, p: &Product, form: &Form) {
        let pid = p.pid;
        ui.add_space(10.);
        ui.label(tr("Mic Preview"));
        if self.audio_route.active() {
            caption(ui, tr("Stop the other playback or mic preview first."));
            return;
        }
        if self.mixer.session.is_some() {
            caption(ui, tr("Stop Stream Mixer before listening to this mic."));
            return;
        }
        if crate::catalog::levels::binding(p, crate::catalog::levels::Flow::Capture).is_none() {
            let ready = self.confirmation.is_none() && self.pending.is_none() && ui.is_enabled();
            if let Some(r) = self.hardware.mixer.preview_input(ui, pid, ready) {
                self.send(Job::SystemAudio(r));
            } else {
                self.channel_report_button(ui, pid, crate::catalog::levels::Flow::Capture);
            }
        }
        let mic = self.hardware.mixer.preview_channel(pid);
        if self.processing_apps() {
            caption(ui, tr("Stop app processing to use Mic Preview."));
            return;
        }
        if let Some(s) = &self.surround {
            if s.mode == Mode::Mic && s.route.pid == pid {
                if !mic.is_some_and(|m| {
                    m.muted != Some(true)
                        && s.route
                            .rear
                            .is_some_and(|out| voice::route(pid, m, out) == s.route)
                }) {
                    s.stop();
                }
                let peak = f32::from(s.peak()) / 100.;
                let id = ui.make_persistent_id(("mic-peaks", pid));
                let meter = ui.data_mut(|d| {
                    let held = d.get_temp::<f32>(id).unwrap_or(0.);
                    let now = peak.max(held * 0.90);
                    d.insert_temp(id, now);
                    now
                });
                preview_meter(ui, p, meter, s.opened());
                if command(ui, tr("Stop mic preview")).clicked() {
                    s.stop();
                }
            } else if command(ui, tr("Stop playback")).clicked() {
                s.stop();
            }
            return;
        }
        let Some(input) = mic.cloned() else {
            caption(ui, tr("Select a connected headset microphone to listen."));
            return;
        };
        if input.muted == Some(true) {
            caption(ui, tr("Unmute the microphone to listen."));
            return;
        }
        if self.output_list().is_none() {
            self.refresh_speakers();
        }
        let id = ui.make_persistent_id(("mic-output", pid));
        let mut output = ui.data(|d| d.get_temp::<outputs::Key>(id));
        match self.output_list() {
            Some(Ok(list)) => {
                let mut devices = list.available.iter().filter(|o| o.pid == Some(pid));
                output = output.filter(|id| devices.clone().any(|o| o.key == *id));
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
                    caption(ui, tr("Connect the headset output to listen."));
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
            caption(
                ui,
                tr(
                    "Hear this mic in your headset for up to 60 seconds. Leaving Mic stops the preview.",
                ),
            );
            if command(ui, tr("Start mic preview")).clicked() {
                let profile = self
                    .library
                    .products
                    .get(&p.model)
                    .map_or("Default", |v| v.selected.as_str())
                    .to_owned();
                match Session::start(
                    voice::route(pid, &input, out),
                    profile,
                    mix(p, form),
                    Mode::Mic,
                ) {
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
                    gate: 80,
                    ..Plan::default()
                }
            );
            form.set(setting("Vocal Clarity Level"), Preference::Number(100));
            form.set(setting(GATE), Preference::Toggle(false));
            let changed = Plan {
                clarity: 100,
                gate: 0,
                ..plan
            };
            assert_eq!(mix(p, &form).mic, Some(changed));
            #[cfg(target_os = "linux")]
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
        assert_eq!((plan.clarity, plan.normalize, plan.gate), (64, 0, 100));
        f.draft
            .insert(key(MIC, title, LEVEL), Preference::Number(3));
        assert_eq!(mix(p, &f).mic.unwrap().gate, 60);
    }
}
