//! AudioInput rows name firmware actions rather than arbitrary keystrokes.
use super::*;
use crate::catalog::headset::{Setting as Field, input};

pub(in crate::synapse::profiles) fn audio_mapping(p: &Product, row: &Value) -> Option<Field> {
    input(p, row["inputID"].as_str()?)
}

fn mapping(field: Field, row: &Value) -> Option<Vec<(Field, u16)>> {
    if !matches!(row.get("isHyperShift"), None | Some(Value::Bool(false))) {
        return None;
    }
    let action = row["audioGroup"]["audioAssignment"].as_str();
    let raw = match (field, row["outputType"].as_str()?) {
        (Field::Button, "audioGroup") => match action? {
            "SwitchAudioEq" => 0,
            "ToggleMicMonitoring" => 1,
            _ => return None,
        },
        (Field::Roller, "audioGroup") => match action? {
            "GameChatBalance" => 0,
            "SidetoneLevel" => 1,
            "FootstepScaling" => 2,
            "BluetoothVolume" => 3,
            "NoFunction" => 47,
            _ => return None,
        },
        (Field::Roller, "disableGroup") => 47,
        (Field::Dial, "knobGroup") => return dial(row),
        _ => return None,
    };
    Some(vec![(field, raw)])
}

fn dial(row: &Value) -> Option<Vec<(Field, u16)>> {
    // Historical spelling of brightness in the source profile is significant.
    const NAMES: [(&str, &str); 9] = [
        ("Volume", "VOLUME"),
        ("SwitchAudioEq", "SWITCH_AUDIO_EQ"),
        ("HapticIntensity", "HAPTIC_INTENSITY"),
        ("SwitchInputSource", "SWITCH_INPUT_SOURCE"),
        ("MicMonitoring", "MIC_MONITORING"),
        ("ChatBalance", "CHAT_BALANCE"),
        ("LightingBrighness", "LIGHTING_BRIGHNESS"),
        ("OledBrighness", "OLED_BRIGHNESS"),
        ("HapticsProfile", "HAPTICS_PROFILE"),
    ];
    let active = row["knobGroup"]["controlKnobAssignment"].as_str()?;
    let index = NAMES.iter().position(|p| p.0 == active)?;
    let mut out = vec![(Field::Dial, crate::catalog::headset::DIAL[index].0)];
    if let Some(rows) = row.get("knobFunctions") {
        let mut mask = 0;
        let mut seen = 0;
        for r in rows.as_array()? {
            let content = r["content"].as_str()?;
            let bit = 1 << NAMES.iter().position(|p| p.1 == content)?;
            if seen & bit != 0 {
                return None;
            }
            seen |= bit;
            if r["isEnabled"].as_bool()? {
                mask |= bit;
            }
        }
        if mask & (1 << index) == 0 {
            return None;
        }
        // A partial list cannot authorize dropping an unknown mode.
        if seen == 0x1ff {
            out.push((Field::Cycle, mask));
        }
    }
    Some(out)
}

impl Settings {
    pub(super) fn headset_functions(&mut self, p: &Product, d: &Value) {
        let mut values = Vec::new();
        for row in d["mappings"].as_array().into_iter().flatten() {
            let Some(s) = audio_mapping(p, row) else {
                continue;
            };
            if let Some(entries) = mapping(s, row) {
                values.extend(entries);
            } else {
                self.skipped += 1;
            }
        }
        if p.model == 0x593
            && let Some(mappings) = d.get("mfbMappings")
        {
            if let Some(list) = mappings
                .as_array()
                .or_else(|| mappings["mappingList"].as_array())
            {
                // Product 1427, ON_SET_MFB_MAPPING restore task 3484.
                // An explicit empty list disables each trigger. An absent
                // field, malformed list or omitted trigger authorizes none.
                self.empty_headset_gestures = list.is_empty();
                let mut matched = 0;
                for (trigger, field) in [
                    ("singlepress", Field::Single),
                    ("doublepress", Field::Double),
                    ("longpress", Field::Hold),
                ] {
                    if list.is_empty() {
                        values.push((field, 255));
                        continue;
                    }
                    let mut rows = list.iter().filter(|row| row["trigger"] == trigger);
                    let Some(row) = rows.next() else { continue };
                    let duplicates = rows.count();
                    matched += 1 + duplicates;
                    let function = row["function"].as_u64().and_then(|x| u16::try_from(x).ok());
                    if let Some(v) = function.filter(|&v| duplicates == 0 && field.accepts(v)) {
                        values.push((field, v));
                    } else {
                        self.skipped += 1 + duplicates;
                    }
                }
                self.skipped += list.len() - matched;
            } else {
                self.skipped += 1;
            }
        }
        for field in Field::ALL {
            let mut candidates = values.iter().filter(|v| v.0 == field);
            let Some(&(_, v)) = candidates.next() else {
                continue;
            };
            if candidates.next().is_some() {
                self.skipped += 1;
                continue;
            }
            let control = Control::Headset(field);
            for device in PRODUCTS
                .values()
                .filter(|q| q.model == p.model && q.controls.contains(&control))
            {
                self.connections
                    .entry(device.pid)
                    .or_default()
                    .insert(control.label().into(), Setting::Headset(field, v));
            }
        }
    }
}
