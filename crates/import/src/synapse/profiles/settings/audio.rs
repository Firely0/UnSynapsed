//! Local audio profile fields. Do not infer a gain from a mute flag or
//! copy a single preset into multiple output or microphone equalizers.
use super::*;

impl Settings {
    fn headphone_calibration(&mut self, d: &Value) {
        use crate::catalog::levels::surround::spatial as sp;
        if !sp::supported(self.model) {
            return;
        }
        if let Some(enabled) = d["thxSpatialAudio"]["isEnabled"].as_bool() {
            self.local
                .insert(sp::field("Enabled"), Preference::Toggle(enabled));
        }
        if sp::height(self.model) {
            self.copy_fields(
                d,
                "Calibration",
                sp::CALIBRATION,
                &[
                    ("Competitive Mode", "/thxCompetitiveMode/isEnabled"),
                    (
                        "Speaker Distance",
                        "/speakerCalibration/spatialDistance/distance",
                    ),
                ],
            );
            if let Some(rows) = d["speakerCalibration"]["speakers"]
                .as_array()
                .filter(|rows| rows.len() <= 32)
            {
                for pos in sp::POINTS {
                    let mut matching = rows.iter().filter(|e| e["id"] == pos.code);
                    if let Some(entry) = matching.next()
                        && matching.next().is_none()
                        && let Some(n) = entry["angle"].as_i64()
                        && (i64::from(pos.min)..=i64::from(pos.max)).contains(&n)
                    {
                        self.local
                            .insert(sp::field(pos.code), Preference::Number(n as i32));
                    }
                }
            }
        }
    }
    fn cosplay(&mut self, d: &Value) {
        use crate::catalog::{
            presets::{Palette, Preset},
            sound,
        };
        let control = Control::Sound(sound::Setting::Cosplay);
        let Some(opts) = d
            .get("cosplayEffects")
            .filter(|_| PRODUCTS[&self.model].controls.contains(&control))
        else {
            return;
        };
        let params = &opts["selectedEffectSetting"];
        let first = || effects::color(&params["color1"]).ok();
        let value = match opts["selectedEffectId"].as_u64() {
            Some(1) => first().map(|c| Setting::Effect(1, c)),
            Some(2) if params["isRandom"] == true => {
                Some(Setting::Preset(Preset::Breathing(Palette::Random)))
            }
            Some(2) => first().and_then(|c| {
                let second = &params["color2"];
                if second.is_null() || second == "no-color" {
                    Some(Setting::Effect(2, c))
                } else {
                    effects::color(second)
                        .ok()
                        .map(|other| Setting::Preset(Preset::Breathing(Palette::Pair(c, other))))
                }
            }),
            Some(3) => Some(Setting::Effect(3, [0; 3])),
            _ => None,
        };
        if let Some(effect) = value {
            self.connections
                .entry(self.model)
                .or_default()
                .insert(control.label().into(), effect);
        } else {
            self.skipped += 1;
        }
    }

    pub(super) fn audio(&mut self, d: &Value) {
        self.cosplay(d);
        if self.model == crate::catalog::speakers::nommo::PID {
            if let Some(nommo) = nommo_settings(&d["audioEnhancement"]) {
                self.connections.entry(self.model).or_default().insert(
                    Control::AudioEnhancement.label().into(),
                    Setting::AudioEnhancement(nommo),
                );
            } else if !d["audioEnhancement"].is_null() {
                self.skipped += 1;
            }
            self.property(
                "Sound",
                "Bass Boost",
                "Bass Boost",
                &d["bassBoost"]["value"],
            );
        }
        self.headphone_calibration(d);
        use crate::catalog::listening::{Field, Mode};
        if matches!(self.model, 0x567 | 0x59f) {
            self.copy_fields(
                d,
                "Haptics",
                "Haptic Intensity",
                &[
                    ("Enabled", "/audioHapticIntensity/isEnabled"),
                    ("Haptic Intensity", "/audioHapticIntensity/value"),
                ],
            );
            let group = "Audio-to-Haptics Profile";
            let profile = &d["audioToHaptics"];
            if let Ok(mode @ 1..=4) = num::<u8>(&profile["profileID"]) {
                self.property(
                    "Haptics",
                    group,
                    group,
                    &Value::from(
                        ["Controlled", "Balanced", "Dynamic", "Custom"][usize::from(mode - 1)],
                    ),
                );
                if mode == 4 && self.model == 0x567 && profile["band"]["min"] == 20 {
                    self.property("Haptics", group, "Upper frequency", &profile["band"]["max"]);
                    self.property("Haptics", group, "Gain", &profile["band"]["gain"]);
                }
            }
        }
        if Field::Spatial.supported(self.model) {
            for (f, key) in [
                (Field::Output, "audioOutputSource"),
                (Field::Spatial, "audioModeSelected"),
            ] {
                let Some(row) = d.get(key) else { continue };
                let mode = if f == Field::Output {
                    match row.as_str() {
                        Some("SOUNDBAR") => Some(Mode::Soundbar),
                        Some("HEADSET") => Some(Mode::Headset),
                        _ => None,
                    }
                } else {
                    match num::<u8>(row).ok().and_then(|n| f.decode(n)) {
                        Some(Setting::AudioMode(m)) => Some(m),
                        _ => None,
                    }
                };
                if let Some(m) = mode {
                    self.field(
                        f.tab(),
                        f.group(),
                        f.label(),
                        Preference::Choice(m.label().into()),
                    );
                } else {
                    self.skipped += 1;
                }
            }
            let f = Field::Normalize;
            self.property(
                f.tab(),
                f.group(),
                f.label(),
                d.get("soundNormalizationEnabled")
                    .unwrap_or(&d["soundNormalization"]["isEnabled"]),
            );
        }
        let anc = &d["noiseCancellation"];
        for field in [Field::Call, Field::Latency] {
            if !field.supported(self.model) {
                continue;
            }
            let mode = if field == Field::Call {
                num::<u8>(&d["simultaneousAudioOutput"]["mode"])
                    .ok()
                    .and_then(|v| field.decode(v))
            } else {
                match &d["ultraLowLatencyMode"] {
                    Value::String(m) => match m.as_str() {
                        "alwaysOn" => Some(Setting::AudioMode(Mode::Always)),
                        "alwaysOff" => Some(Setting::AudioMode(Mode::Range)),
                        "smartSwitcher" => Some(Setting::AudioMode(Mode::Smart)),
                        _ => None,
                    },
                    Value::Null => num::<u8>(&d["hyperSpeedMode"])
                        .ok()
                        .and_then(|v| field.decode(v)),
                    _ => None,
                }
            };
            if let Some(Setting::AudioMode(m)) = mode {
                self.property(
                    field.tab(),
                    field.group(),
                    field.label(),
                    &Value::String(m.label().into()),
                );
            }
        }
        let mode = num::<u8>(&anc["status"]).ok();
        if let Some(status) = mode
            && matches!(status, 1..=10 | 255)
        {
            let group = crate::catalog::noise::GROUP;
            self.property(
                "Enhancement",
                group,
                "Mode",
                &Value::String(if status == 255 { "Ambient" } else { "ANC" }.into()),
            );
            if crate::catalog::noise::adjustable(self.model) && status != 255 {
                let strength = if anc["level"].is_null() {
                    Value::from(status)
                } else {
                    anc["level"].clone()
                };
                self.property("Enhancement", group, "Level", &strength);
            }
        }
        self.copy_fields(
            d,
            "Mic",
            "Microphone",
            &[
                ("Enabled", "/micVolume/isEnabled"),
                ("Microphone Volume", "/micVolume/value"),
            ],
        );
        self.copy_fields(
            d,
            "Mic",
            "Mic Monitoring (Sidetone)",
            &[
                ("Enabled", "/micSideTone/isEnabled"),
                ("Mic Monitoring (Sidetone)", "/micSideTone/value"),
            ],
        );
        self.copy_fields(
            d,
            "Sound",
            "Volume",
            &[
                ("Enabled", "/speakerVolume/isEnabled"),
                ("Volume", "/speakerVolume/value"),
                ("Game/Chat Balance", "/gameChatBalance/balanceMode"),
            ],
        );
        if d["speakerVolume"].is_null() {
            self.copy_fields(
                d,
                "Sound",
                "Volume",
                &[
                    ("Enabled", "/volume/isEnabled"),
                    ("Volume", "/volume/value"),
                ],
            );
        }
        self.copy_fields(
            d,
            "Sound",
            "Subwoofer Level",
            &[("Subwoofer Level", "/subWoofer/level")],
        );
        self.copy_fields(
            d,
            "Calibration",
            "Spatial Audio Modes",
            &[
                ("Competitive Mode", "/thxCompetitiveMode/isEnabled"),
                (
                    "Speaker Distance",
                    "/speakerCalibration/spatialDistance/distance",
                ),
            ],
        );
        self.copy_fields(
            d,
            "Mic",
            "Audio Prompts",
            &[
                ("Mic Mute / Unmute", "/configurableVoicePrompt/micMute"),
                ("Prompt Volume", "/configurableVoicePrompt/volume"),
            ],
        );
        self.copy_fields(
            d,
            "Enhancement",
            "Audio Prompts",
            &[("Enabled", "/audioVoicePromptControl/isEnabled")],
        );
        self.copy_fields(
            d,
            "Power",
            "Power Saving",
            &[
                ("Enabled", "/powerSaving/isEnabled"),
                ("Timeout", "/powerSaving/value"),
            ],
        );
        self.copy_fields(
            d,
            "Power",
            "Wireless Power Saving",
            &[
                ("Enabled", "/powerSaving/isEnabled"),
                ("Timeout", "/powerSaving/value"),
            ],
        );
        self.copy_fields(
            d,
            "Sound",
            "Do Not Disturb",
            &[("Enabled", "/notDisturb/isEnabled")],
        );
        for device in PRODUCTS
            .values()
            .filter(|p| p.model == self.model && matches!(p.variant, "Main" | "Receiver"))
        {
            for &control in &device.controls {
                let value = match control {
                    Control::Cancellation if !anc.is_null() => {
                        let read = || {
                            let state = if anc["isEnabled"].as_bool()? {
                                match mode? {
                                    10 => crate::catalog::noise::ANC,
                                    255 => crate::catalog::noise::AMBIENT,
                                    _ => return None,
                                }
                            } else {
                                0
                            };
                            let level = if device.pid == 0x5b9 && anc["level"].is_null() {
                                1
                            } else {
                                num::<u8>(&anc["level"]).ok()?
                            };
                            crate::catalog::noise::valid(state, level)
                                .then_some(Setting::Cancellation { state, level })
                        };
                        read()
                    }
                    Control::SilenceTimeout
                    | Control::Sound(crate::catalog::sound::Setting::Idle)
                        if crate::catalog::power::zero_disables(device.pid)
                            && d["powerSaving"]["isEnabled"].as_bool() == Some(false) =>
                    {
                        Some(Setting::Sleep(0))
                    }
                    Control::SilenceTimeout
                    | Control::Sound(crate::catalog::sound::Setting::Idle)
                        if !d["powerSaving"]["value"].is_null() =>
                    {
                        num::<u16>(&d["powerSaving"]["value"])
                            .ok()
                            .and_then(|v| v.checked_mul(60))
                            .filter(|v| {
                                crate::catalog::power::valid_silence_timeout(device.pid, *v)
                            })
                            .map(Setting::Sleep)
                    }
                    Control::SilenceDetection if !d["powerSaving"]["isEnabled"].is_null() => {
                        d["powerSaving"]["isEnabled"].as_bool().map(Setting::Toggle)
                    }
                    Control::DoNotDisturb
                    | Control::Sound(crate::catalog::sound::Setting::DoNotDisturb)
                        if !d["notDisturb"]["isEnabled"].is_null() =>
                    {
                        d["notDisturb"]["isEnabled"].as_bool().map(Setting::Toggle)
                    }
                    _ => continue,
                };
                if let Some(value) = value {
                    self.connections
                        .entry(device.pid)
                        .or_default()
                        .insert(control.label().into(), value);
                } else {
                    self.skipped += 1;
                }
            }
        }
        for (panel, path) in [
            ("Active Noise Cancellation", "/noiseCancellation/isEnabled"),
            ("Auto Pause", "/audioAutoPauseControl/isEnabled"),
            ("Audio Prompts", "/audioVoicePromptControl/isEnabled"),
            ("Gestures", "/audioGestureControl/isEnabled"),
            ("Do Not Disturb", "/notDisturb/isEnabled"),
        ] {
            self.copy_fields(d, "Enhancement", panel, &[("Enabled", path)]);
        }
        self.property(
            "Sound",
            "Center Focus",
            "Enabled",
            &d["voiceClarity"]["isEnabled"],
        );
        for (group, key) in [
            ("Haptic Intensity", "hapticIntensity"),
            ("Sound Normalization", "soundNormalization"),
            ("Bass Boost", "bassBoost"),
            ("Voice Clarity", "voiceClarity"),
        ] {
            if matches!(group, "Sound Normalization" | "Voice Clarity") {
                self.property("Sound", group, "Enabled", &d[key]["isEnabled"]);
                self.property("Sound", group, group, &d[key]["value"]);
            }
            self.property("Enhancement", group, "Enabled", &d[key]["isEnabled"]);
            self.property(
                "Enhancement",
                "Audio Enhancement",
                group,
                &d[key]["isEnabled"],
            );
            self.property("Enhancement", group, group, &d[key]["value"]);
            self.property(
                "Enhancement",
                "Audio Enhancement",
                &format!("{group} Level"),
                &d[key]["value"],
            );
        }
        for (label, key) in [
            ("Volume Normalization", "micVolumeNormalization"),
            ("Vocal Clarity", "micVoiceClarity"),
            (
                "Mic Noise Cancellation",
                if d["micAmbientNoiseReduction"].is_null() {
                    "ambientNoiseReduction"
                } else {
                    "micAmbientNoiseReduction"
                },
            ),
        ] {
            for title in ["Enhancements", "Mic Enhancement", "Mic Enhancements"] {
                self.property("Mic", title, label, &d[key]["isEnabled"]);
                self.property("Mic", title, &format!("{label} Level"), &d[key]["value"]);
            }
        }

        for title in ["Microphone", "Mic Enhancement", "Mic Enhancements"] {
            self.property(
                "Mic",
                title,
                "Voice Gate",
                &d["micSensitivity"]["isEnabled"],
            );
            self.property(
                "Mic",
                title,
                "Voice Gate Level",
                &d["micSensitivity"]["value"],
            );
            if self
                .descriptor("Mic", title, "Voice Gate Level")
                .is_some_and(panels::Field::wide_gate)
                && self.local.contains_key(&crate::product::preference_key(
                    "Mic",
                    title,
                    "Voice Gate Level",
                ))
            {
                self.local.insert(
                    crate::product::preference_key("Mic", title, panels::GATE_SCALE),
                    Preference::Number(100),
                );
            }
        }
        self.equalizer_profiles(d);
    }

    fn equalizer_profiles(&mut self, d: &Value) {
        use crate::equalizer::Editor;
        for section in ["Mic", "Sound", "EQ"] {
            let Some(panel) = panels::for_tab(self.model, section)
                .iter()
                .find(|p| p.equalizer.is_some())
            else {
                continue;
            };
            let Some(mut eq) = Editor::open(section, panel, |_| None) else {
                continue;
            };
            let names = if section == "Mic" {
                &["micEqualizer", "captureEQData"][..]
            } else {
                &["audioEqualizer", "equalizer", "renderEQData"][..]
            };
            let Some(source) = names.iter().filter_map(|&k| d.get(k)).find(|v| {
                v.is_object()
                    && ["presets", "currentBands", "customBands", "mode", "current"]
                        .iter()
                        .any(|&k| v.get(k).is_some())
            }) else {
                continue;
            };
            match read_presets(&mut eq, source, self.model) {
                Some(count) => {
                    self.skipped += count;
                    self.local.extend(eq.preferences());
                }
                None => self.skipped += 1,
            }
        }
    }
}

// Synapse has used both arrays of gains and frequency-labelled objects.
// Reorder the latter by frequency and reject any missing or duplicated band.
fn curve(eq: &crate::equalizer::Editor<'_>, source: &Value, model: u16) -> Option<Vec<i32>> {
    let list = source.as_array()?;
    let gain = |v: &Value| i32::try_from(v.as_i64()?).ok();
    let speakers =
        PRODUCTS[&model].family == "Laptop" && eq.group().name == "Standard" && eq.bands.len() == 7;
    if list.iter().any(Value::is_object) {
        let padded = speakers && list.len() == 10;
        if !padded && list.len() != eq.bands.len() {
            return None;
        }
        let values = list
            .iter()
            .map(|v| Some((v["frequency"].as_u64()?, gain(&v["decibel"])?)))
            .collect::<Option<BTreeMap<_, _>>>()?;
        if values.len() != list.len()
            || (padded && ![31, 63, 125].iter().all(|hz| values.contains_key(hz)))
        {
            return None;
        }
        return eq
            .bands
            .iter()
            .map(|f| {
                let hz = if let Some(k) = f.label.strip_suffix("kHz") {
                    k.parse::<u64>().ok()?.checked_mul(1000)?
                } else {
                    f.label.strip_suffix("Hz")?.parse::<u64>().ok()?
                };
                values.get(&hz).copied()
            })
            .collect();
    }
    // Some Blade speakers omit the low end of the full ten-band model.
    let values = if speakers && matches!(list.len(), 10 | 13) {
        &list[list.len() - 7..]
    } else {
        list.as_slice()
    };
    if eq.bands.len() != values.len() {
        return None;
    }
    values.iter().map(gain).collect()
}

fn read_presets(
    eq: &mut crate::equalizer::Editor<'_>,
    source: &Value,
    model: u16,
) -> Option<usize> {
    let mut missed = 0;
    let table = &source["presets"];
    let update = |eq: &mut crate::equalizer::Editor<'_>, gains: &Value| {
        curve(eq, gains, model).is_some_and(|v| eq.set_curve(v))
    };
    if table.is_object() || table.is_array() {
        let mode = source["selectedMode"].as_str().unwrap_or("standard");
        let flat = table.as_array();
        let selected = if flat.is_some() {
            source["selectedPresetId"].as_str()
        } else {
            table["selectedPreset"][mode].as_str()
        }?;
        let mut active = false;
        let mut invalid = false;
        let mode_names = if flat.is_some() {
            vec![String::new()]
        } else {
            eq.spec
                .modes
                .iter()
                .map(|m| m.name.to_ascii_lowercase())
                .collect()
        };
        for name in mode_names {
            let Some(rows) = flat.or_else(|| table[&name].as_array()) else {
                continue;
            };
            if rows.len() > 256 {
                return None;
            }
            let mut seen = std::collections::BTreeSet::new();
            for row in rows {
                let Some(label) = row["id"].as_str().or_else(|| row["name"].as_str()) else {
                    missed += 1;
                    continue;
                };
                let on = (name.is_empty() || mode == name) && selected.eq_ignore_ascii_case(label);
                if !eq.select(&name, label)
                    || !seen.insert((eq.mode(), eq.index()))
                    || !update(eq, &row["current"])
                {
                    invalid |= on;
                    missed += 1;
                } else {
                    active |= on;
                }
            }
            if !name.is_empty()
                && let Some(label) = table["selectedPreset"][&name].as_str()
            {
                eq.select(&name, label);
            }
        }
        if invalid || !active || !eq.select(if flat.is_some() { "" } else { mode }, selected) {
            return None;
        }
    } else {
        let nonempty = |v: &Value| v.as_array().is_some_and(|v| !v.is_empty());
        let mode = source["mode"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or("Custom");
        let custom = &source["customBands"];
        if nonempty(custom)
            && !mode.eq_ignore_ascii_case("Custom")
            && (!eq.select("", "Custom") || !update(eq, custom))
        {
            missed += 1;
        }
        if !eq.select("", mode) {
            return None;
        }
        if let Some(current) = ["currentBands", "current"]
            .iter()
            .map(|&key| &source[key])
            .find(|v| nonempty(v))
        {
            if !update(eq, current) {
                return None;
            }
        } else if mode.eq_ignore_ascii_case("Custom") && !update(eq, custom) {
            return None;
        }
    }
    Some(missed)
}

fn nommo_settings(d: &Value) -> Option<crate::catalog::speakers::nommo::Equalizer> {
    use crate::catalog::speakers::nommo::{Equalizer, FREQUENCIES, Mode, Program};
    let program = |v: &Value| match v.as_str()? {
        "game" => Some(Program::Game),
        "music" => Some(Program::Music),
        "movie" => Some(Program::Movie),
        _ => None,
    };
    let mut eq = Equalizer::default();
    let selected = match d["mode"].as_str()? {
        "thx" => Mode::Thx,
        "dolby" => Mode::Dolby(program(&d["dolby"]["mode"])?),
        "preset" => match d["equalizer"]["mode"].as_str()? {
            "custom" => Mode::Custom,
            _ => Mode::Preset(program(&d["equalizer"]["mode"])?),
        },
        _ => return None,
    };
    if let Some(bands) = d["equalizer"]["customBands"]
        .as_array()
        .filter(|v| !v.is_empty())
    {
        let mut gains = [None; 8];
        for band in bands {
            let frequency = num::<u16>(&band["frequency"]).ok()?;
            let i = FREQUENCIES.iter().position(|&f| f == frequency)?;
            let db = i32::try_from(band["decibel"].as_i64()?).ok()?;
            if !(-9..=9).contains(&db) || gains[i].replace(db).is_some() {
                return None;
            }
        }
        if gains.iter().any(Option::is_none) {
            return None;
        }
        eq.edit(gains.map(Option::unwrap));
    } else if selected == Mode::Custom {
        return None;
    }
    eq.mode = selected;
    Some(eq)
}

#[test]
fn nommo_reads_frequency_tagged_presets_without_restoring_the_usb_source() {
    use crate::catalog::speakers::nommo::{FREQUENCIES, Mode, PID};
    use serde_json::json;
    let mut d = json!({"audioEnhancement":{"mode":"preset","equalizer":{"mode":"custom",
      "customBands":FREQUENCIES.into_iter().enumerate().rev().map(|(n,hz)|json!({"frequency":hz,"decibel":n as i32-2})).collect::<Vec<_>>()}},"bassBoost":{"value":53},"inputSource":"bluetooth"});
    let result = Settings::read(&PRODUCTS[&PID], &d);
    let stored = &result.connections[&PID];
    let Setting::AudioEnhancement(eq) = stored["Audio Enhancement"] else {
        panic!()
    };
    assert_eq!(eq.mode, Mode::Custom);
    assert_eq!(eq.gains(), [-2, -1, 0, 1, 2, 3, 4, 5]);
    assert_eq!(stored["Bass Boost"], Setting::Monitor(53));
    assert!(!stored.contains_key("Input Source"));
    d["audioEnhancement"]["equalizer"]["customBands"][0]["frequency"] = json!(250);
    assert!(nommo_settings(&d["audioEnhancement"]).is_none());
}

#[test]
fn spatial_speaker_keeps_the_output_separate_from_the_input() {
    use crate::catalog::listening::{Field, Mode};
    let s = Settings::read(
        &PRODUCTS[&0x548],
        &serde_json::json!({"audioOutputSource":"HEADSET","audioModeSelected":2,"soundNormalizationEnabled":true}),
    );
    assert_eq!(s.skipped, 0);
    let m = &s.connections[&0x548];
    assert_eq!(m[Field::Output.group()], Setting::AudioMode(Mode::Headset));
    assert_eq!(
        m[Field::Spatial.group()],
        Setting::AudioMode(Mode::VirtualSpeaker)
    );
    assert_eq!(m[Field::Normalize.group()], Setting::Toggle(true));
    assert!(!m.contains_key("Input Source"));
    let s = Settings::read(
        &PRODUCTS[&0x548],
        &serde_json::json!({"audioOutputSource":"OTHER","audioModeSelected":4}),
    );
    assert_eq!(s.skipped, 2);
}
