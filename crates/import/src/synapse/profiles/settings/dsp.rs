//! Microphone DSP settings are stored outside the legacy model sliders.
//! Validate each independent block and retain inactive EQ presets by name.
use super::*;
use crate::catalog::dsp::{
    self, CompressorSettings, Curve, Field, Filter, GateSettings, Preset, Presets, Setting as Dsp,
};

fn scaled<T: TryFrom<i64>>(n: &Value, scale: i64) -> Option<T> {
    let value = n.as_f64()? * scale as f64;
    (value.is_finite() && (value.round() - value).abs() < 1e-6)
        .then(|| T::try_from(value.round() as i64).ok())
        .flatten()
}
fn integer<T: TryFrom<i64>>(n: &Value) -> Option<T> {
    scaled(n, 1)
}
fn flag(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| match v.as_u64() {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    })
}
fn curve(v: &Value, d: &Value) -> Option<Curve> {
    let name = Preset::parse(v["eqName"].as_str()?)?;
    let mut c = Curve::new(name);
    let mut seen = [false; 8];
    for b in v["parametricEqSettings"].as_array()? {
        let i = integer::<usize>(&b["band"])?;
        if *seen.get(i)? || b.get("direction").is_some_and(|d| d.as_u64() != Some(0)) {
            return None;
        }
        seen[i] = true;
        let band = &mut c.bands[i];
        band.on = flag(b.get("status").unwrap_or(&b["bandStatus"]))?;
        band.frequency = integer(&b["freq"])?;
        band.gain = scaled(&b["gain"], 10)?;
        band.q = scaled(&b["qFactor"], 10)?;
        band.filter = Filter::from_id(integer(&b["filterType"])?)?;
    }
    if !seen.into_iter().all(|v| v) {
        return None;
    }
    let filter = &v["highPassFilter"];
    c.cutoff = if flag(&filter["isEnabled"])? {
        match filter["value"].as_u64()? {
            1 => 40,
            3 => 80,
            5 => 160,
            _ => return None,
        }
    } else {
        0
    };
    for (field, voice) in [("vocalBass", &mut c.bass), ("vocalExciter", &mut c.exciter)] {
        if let Some(v) = d.get(field) {
            voice.on = flag(&v["isEnabled"])?;
            voice.level = integer(&v["value"])?;
        }
    }
    c.valid().then_some(c)
}
fn setting(f: Field, v: &Value) -> Option<Dsp> {
    use Field::*;
    let enabled = || flag(&v["isEnabled"]);
    Some(match f {
        Dial => Dsp::HeadphoneDial(flag(v)?),
        Multi | Automatic | Headphones | Input => Dsp::Switch(flag(v)?),
        MuteLight | Peak | Limiter => Dsp::Switch(enabled()?),
        Suppression => Dsp::Suppression {
            enabled: enabled()?,
            level: integer(&v["value"])?,
        },
        DeEsser => Dsp::DeEsser(if enabled()? { integer(&v["value"])? } else { 0 }),
        Reverb => Dsp::Reverb {
            enabled: enabled()?,
            room: integer(&v["roomMode"])?,
            level: integer(&v["intensity"])?,
        },
        Gate => Dsp::Gate(GateSettings {
            enabled: enabled()?,
            attack: integer(&v["atTime"])?,
            hold: integer(&v["holdTime"])?,
            release: integer(&v["rlTime"])?,
            threshold: integer(&v["thresholdDB"])?,
            decay: scaled(&v["decayDB"], 10)?,
        }),
        Compressor => Dsp::Compressor(CompressorSettings {
            enabled: enabled()?,
            attack: integer(&v["atTime"])?,
            ratio: scaled(&v["ratio"], 10)?,
            release: integer(&v["rlTime"])?,
            threshold: integer(&v["db"])?,
        }),
        Eq => return None,
    })
}

impl Settings {
    pub(super) fn broadcaster(&mut self, d: &Value) {
        use crate::catalog::seiren::{Field as F, PID};
        // The dial's protocol enum is in the reverse order to the UI.
        for (f, key, reverse) in [
            (F::Dial, "dialControl", true),
            (F::Tap, "isMultiFunctionEnabled", false),
        ] {
            if let Some(v) = d.get(key) {
                if let Some(b) = flag(v) {
                    self.field(
                        f.tab(),
                        f.group(),
                        "Function",
                        Preference::Choice(f.options()[usize::from(b ^ reverse)].into()),
                    );
                } else {
                    self.skipped += 1;
                }
            }
        }
        self.property(
            "Lighting",
            F::Mute.group(),
            "Enabled",
            &d["indicatorEffect"]["mute"]["isEnabled"],
        );
        // The older panel remembered only on/off. An enabled toggle is
        // insufficient to distinguish automatic gain from the limiter.
        if let Some(v) = d.get("advanceGainSettings") {
            let mode = match flag(&v["isEnabled"]) {
                Some(false) => Some(0),
                Some(true) => integer::<u8>(&v["module"])
                    .filter(|n| *n <= 1)
                    .map(|n| n + 1),
                None => None,
            };
            if let Some(n) = mode {
                self.connections
                    .entry(PID)
                    .or_default()
                    .insert(F::Gain.label().into(), F::Gain.value(n));
            } else {
                self.skipped += 1;
            }
        }
    }

    pub(super) fn microphone_dsp(&mut self, d: &Value) {
        use Field::*;
        let pid = self.model;
        if !dsp::supported(pid) {
            return;
        }
        for (path, toggle, level) in [
            ("micVolume", "Microphone On", "Gain"),
            ("volume", "Headphones On", "Headphone Volume"),
            ("micSideTone", "Monitoring On", "Monitoring"),
        ] {
            let Some(row) = d.get(path) else {
                continue;
            };
            if let Some(enabled) = row["isEnabled"].as_bool() {
                self.field("EQ", "Microphone", toggle, Preference::Toggle(enabled));
            }
            if let Some(raw) = row.get("value") {
                let Some(n) = integer::<u8>(raw).filter(|n| *n <= 100) else {
                    self.skipped += 1;
                    continue;
                };
                let reading = if level == "Gain" {
                    self.local.insert(
                        crate::product::preference_key("EQ", "Microphone", "Input Level"),
                        Preference::Number(n.into()),
                    );
                    crate::catalog::levels::gain_db(n)
                } else {
                    n
                };
                self.field(
                    "EQ",
                    "Microphone",
                    level,
                    Preference::Number(reading.into()),
                );
            }
        }
        for (f, path) in [
            (Dial, "/dialControl"),
            (Multi, "/isMultiFunctionEnabled"),
            (Automatic, "/micAGC"),
            (MuteLight, "/indicatorEffect/mute"),
            (Peak, "/indicatorEffect/peaking"),
            (Headphones, "/indicatorEffect/headphoneAdjustment"),
            (Input, "/indicatorEffect/microphoneAdjustment"),
            (Suppression, "/AINoiseSuppression"),
            (DeEsser, "/micDeEsser"),
            (Gate, "/noiseGate"),
            (Compressor, "/micCompressor"),
            (Reverb, "/micReverb"),
            (Limiter, "/micLimiter"),
        ] {
            if !f.available(pid) {
                continue;
            }
            if let Some(v) = d.pointer(path) {
                if let Some(s) = setting(f, v).filter(|s| f.accepts(pid, *s)) {
                    self.connections
                        .entry(pid)
                        .or_default()
                        .insert(f.group().into(), Setting::Processor(s));
                } else {
                    self.skipped += 1
                }
            }
        }
        let Some(eq) = d.get("parametricEQ") else {
            return;
        };
        let Some(rows) = eq["presetsEQ"].as_array() else {
            self.skipped += 1;
            return;
        };
        let mut presets = Presets::default();
        let mut seen = [false; 5];
        for row in rows {
            if let Some(c) = curve(row, d).filter(|c| !seen[c.preset.index()]) {
                presets.insert(c);
                seen[c.preset.index()] = true;
            } else {
                self.skipped += 1
            }
        }
        if seen.iter().any(|v| *v) {
            presets.save(&mut self.local);
        }
        if let Some(p) = eq["activePresetEQName"]
            .as_str()
            .and_then(Preset::parse)
            .filter(|p| seen[p.index()])
        {
            self.connections.entry(pid).or_default().insert(
                Eq.group().into(),
                Setting::Processor(Dsp::Eq(presets.selected(p))),
            );
        } else {
            self.skipped += 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn importing_preserves_inactive_named_banks_and_separates_dsp_errors() {
        let bank = |name: &str| {
            json!({"eqName":name,"highPassFilter":{"isEnabled":true,"value":3},
            "parametricEqSettings":(0..8).rev().map(|n|json!({"direction":0,"band":n,"bandStatus":1,"filterType":5,"freq":400+n,"gain":-2.4,"qFactor":1.7})).collect::<Vec<_>>()})
        };
        let d = json!({"micVolume":{"value":51,"isEnabled":false},"micSideTone":{"value":18,"isEnabled":true},"volume":{"value":36,"isEnabled":true},"micCompressor":{"isEnabled":true,"atTime":20,"rlTime":150,"ratio":2.5,"db":-18},
            "noiseGate":{"isEnabled":true,"atTime":400},"parametricEQ":{"activePresetEQName":"fpscallout",
            "presetsEQ":[bank("podcast"),bank("fpscallout")]},"vocalBass":{"isEnabled":true,"value":79}});
        for pid in [0x58e, 0x5a6] {
            let p = &PRODUCTS[&pid];
            assert!(supported(p));
            let imported = Settings::read(p, &d);
            let saved = |s| &imported.local[&crate::product::preference_key("EQ", "Microphone", s)];
            assert_eq!(saved("Gain"), &Preference::Number(14));
            assert_eq!(saved("Input Level"), &Preference::Number(51));
            assert_eq!(saved("Microphone On"), &Preference::Toggle(false));
            assert_eq!(saved("Headphone Volume"), &Preference::Number(36));
            assert_eq!(saved("Monitoring"), &Preference::Number(18));
            let fields = &imported.connections[&pid];
            assert!(!fields.contains_key(Field::Gate.group()));
            let Setting::Processor(Dsp::Compressor(c)) = fields[Field::Compressor.group()] else {
                panic!()
            };
            assert_eq!(c.ratio, 25);
            let Setting::Processor(Dsp::Eq(active)) = fields[Field::Eq.group()] else {
                panic!()
            };
            assert_eq!(active.preset, Preset::Callout);
            assert_eq!(active.bands[7].frequency, 407);
            assert_eq!(active.bass.level, 79);
            let b = Presets::get(pid, Some(&imported.local)).selected(Preset::Podcast);
            assert_eq!((b.bands[3].gain, b.bands[3].q), (-24, 17));
            assert!(imported.skipped >= 1);
        }
    }
}

#[test]
fn seiren_broadcaster_import_distinguishes_dial_and_both_gain_modules() {
    use crate::catalog::seiren::{Field as F, PID};
    let p = &PRODUCTS[&PID];
    let mut d = serde_json::json!({
        "dialControl":0,"isMultiFunctionEnabled":false,"radioVoiceEQ":true,"noiseGate":false,
        "isHighPassFilterEnabled":true,
        "indicatorEffect":{"peaking":{"isEnabled":true},"mute":{"isEnabled":false},"microphoneAdjustment":true,"headphoneAdjustment":false},
        "advanceGainSettings":{"isEnabled":true,"module":1}
    });
    let got = Settings::read(p, &d);
    assert_eq!(got.skipped, 0);
    for (f, n) in [
        (F::Dial, 1),
        (F::Tap, 0),
        (F::Gain, 2),
        (F::Radio, 1),
        (F::Gate, 0),
        (F::HighPass, 1),
        (F::Peak, 1),
        (F::Mute, 0),
        (F::Mic, 1),
        (F::Headphones, 0),
    ] {
        assert_eq!(got.connections[&PID][f.label()], f.value(n));
    }
    for (v, want) in [
        (serde_json::json!({"isEnabled":true,"module":0}), Some(1)),
        (serde_json::json!({"isEnabled":false}), Some(0)),
        (serde_json::json!({"isEnabled":true}), None),
        (serde_json::json!({"isEnabled":true,"module":4}), None),
    ] {
        d["advanceGainSettings"] = v;
        let read = Settings::read(p, &d);
        assert_eq!(
            read.connections[&PID].get(F::Gain.label()).copied(),
            want.map(|n| F::Gain.value(n))
        );
        assert_eq!(read.skipped, usize::from(want.is_none()));
    }
}
