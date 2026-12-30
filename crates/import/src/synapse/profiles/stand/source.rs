//! Normalize only observed representations of a sensor output. Target
//! identities borrow the source, exist only during deduplication and
//! cannot be serialized into the review.
use super::{Entry, Hint, Kind, Light, Problem, Value, effects};
use Problem::{Missing, Unsupported};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target<'a> {
    Quick(Light, bool),
    Scene(&'a str),
    Audio(Kind, &'a str, Option<&'a str>),
    Macro(&'a str),
    Launch(&'a str, &'a str),
    Pause,
    Shortcut(&'a str, &'a Value),
}

impl Target<'_> {
    pub(super) fn same_output(self, other: Self) -> bool {
        if let (
            Self::Shortcut("interDeviceGroup", source),
            Self::Shortcut("interDeviceGroup", flat),
        ) = (self, other)
            && let (Some(a), Some(b)) = (source.as_object(), flat.as_object())
            && !a.contains_key("name")
            && b.contains_key("name")
        {
            // A flattened inter-device shortcut adds a display name
            // alongside its unchanged device and assignment fields.
            return a.len() + 1 == b.len() && a.iter().all(|(k, v)| b.get(k) == Some(v));
        }
        self == other
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Candidate<'a> {
    pub(super) hint: Hint,
    pub(super) target: Target<'a>,
}
impl Candidate<'_> {
    pub(super) fn label(self, kind: Kind) -> &'static str {
        match self.hint {
            Hint::Quick(l) => match l.effect {
                0 => "Off",
                1 => "Static",
                2 | 6 => "Breathing",
                3 => "Spectrum Cycling",
                4 => "Wave",
                8 => "Fire",
                10 => "Audio Meter",
                11 => "Starlight",
                _ => "Unsupported",
            },
            Hint::Restore if kind == Kind::Game => "Pause game (Esc)",
            Hint::Restore => "Restore previous settings",
            Hint::Select => match kind {
                Kind::Chroma => "Advanced Effects",
                Kind::Game => "Launch a Game",
                Kind::Macro => "Select a macro",
                Kind::Playback | Kind::Mic => "Select a device",
                Kind::Shortcut => "Select a global shortcut",
            },
        }
    }
}

fn selected(target: Target<'_>) -> Candidate<'_> {
    Candidate {
        target,
        hint: Hint::Select,
    }
}

fn text(value: &Value) -> Result<&str, Problem> {
    value
        .as_str()
        .filter(|s| s.len() <= 4096 && !s.trim().is_empty() && !s.chars().any(char::is_control))
        .ok_or(Missing)
}

fn flag(value: &Value, key: &str) -> Result<bool, Problem> {
    value
        .get(key)
        .map_or(Ok(false), |v| v.as_bool().ok_or(Missing))
}

fn off() -> Candidate<'static> {
    let light = Light {
        effect: 0,
        level: 0,
        ..Light::default()
    };
    Candidate {
        hint: Hint::Quick(light),
        target: Target::Quick(light, false),
    }
}

fn chroma(data: &Value) -> Entry<'_> {
    let advanced = flag(data, "isAdvEffect")?;
    if flag(data, "isOff")? {
        return if advanced {
            Err(Problem::Conflict)
        } else {
            Ok(off())
        };
    }
    if advanced {
        return Ok(selected(Target::Scene(text(&data["id"])?)));
    }
    let id = data["selectedEffectId"].as_u64().ok_or(Missing)?;
    let setting = &data["setting"];
    if setting["effectId"] != id {
        return Err(Missing);
    }
    let mut light = Light {
        effect: match id {
            1..=4 | 8 => id as u8,
            7 => 11, // Starlight is a separate stand playback choice.
            12 => 10,
            _ => return Err(Unsupported),
        },
        ..Light::default()
    };
    let random = flag(setting, "isRandom")?;
    if random && id != 2 {
        return Err(Unsupported);
    }
    light.random = random;
    if matches!(id, 1 | 2 | 7) && !random {
        light.rgb = effects::color(&setting["color1"]).map_err(|_| Missing)?;
        if id != 1 {
            let alt = &setting["color2"];
            if !alt.is_null() && alt != "no-color" {
                light.alt = effects::color(alt).map_err(|_| Missing)?;
                if id == 2 {
                    light.effect = 6;
                }
            } else {
                light.alt = light.rgb;
            }
        }
    }
    if id == 4 {
        light.reverse = match setting["direction"].as_u64().ok_or(Missing)? {
            3 => false,
            4 => true,
            _ => return Err(Unsupported),
        };
    }
    // Never grant sync to other devices or translate unrelated timing
    // units into a local rate. Both are choices in the review editor.
    let sync = flag(data, "isApplyToOtherDevices")? || flag(data, "applyToAllChromaDevices")?;
    Ok(Candidate {
        hint: Hint::Quick(light),
        target: Target::Quick(light, sync),
    })
}

fn audio(kind: Kind, side: usize, data: &Value) -> Entry<'_> {
    let id = text(&data["id"])?;
    if id == "restore" {
        if side != 1 {
            return Err(Unsupported);
        }
        Ok(Candidate {
            hint: Hint::Restore,
            target: Target::Audio(kind, id, None),
        })
    } else {
        let container = text(&data["containerId"])?;
        Ok(selected(Target::Audio(kind, id, Some(container))))
    }
}

fn macro_action(data: &Value) -> Entry<'_> {
    if data.get("macroPlaybackOption").is_some_and(|v| v != "Once") {
        return Err(Unsupported);
    }
    Ok(selected(Target::Macro(text(&data["guid"])?)))
}

fn pause() -> Candidate<'static> {
    Candidate {
        hint: Hint::Restore,
        target: Target::Pause,
    }
}

fn game(data: &Value) -> Entry<'_> {
    let sig = &data["gameSignature"];
    if let Ok(url) = text(&sig["launch_url"]) {
        return Ok(selected(Target::Launch(url, "")));
    }
    let target = if let Ok(list) = text(&sig["launch_helper"]) {
        let excluded = sig["launch_helper_excludables"]
            .as_str()
            .unwrap_or_default();
        if excluded.len() > 4096 {
            return Err(Unsupported);
        }
        list.split('|')
            .find(|file| {
                !file.is_empty() && !excluded.split('|').any(|e| e.eq_ignore_ascii_case(file))
            })
            .ok_or(Unsupported)?
    } else {
        text(&sig["launch_exe"]).or_else(|_| text(&data["location"]))?
    };
    let params = sig["launch_params"].as_str().unwrap_or_default();
    Ok(selected(Target::Launch(target, params)))
}

// Compare quoted vs unquoted source references as data only. Never
// resolve, open, copy or execute a source application or URL.
fn launch(group: &Value) -> Entry<'_> {
    let raw = text(&group["url"])?;
    if let Some(quoted) = raw.strip_prefix('"') {
        let (target, params) = quoted.split_once('"').ok_or(Missing)?;
        if target.trim().is_empty() {
            return Err(Missing);
        }
        return Ok(selected(Target::Launch(target, params.trim_start())));
    }
    Ok(selected(Target::Launch(raw, "")))
}

fn shortcut<'a>(group: &'a str, data: &'a Value) -> Entry<'a> {
    if data.as_object().is_none_or(|map| map.is_empty()) {
        return Err(Missing);
    }
    let target = match group {
        "lightPacGroup" => Target::Scene(text(&data["ID"])?),
        "macroGroup" => macro_action(data)?.target,
        "launchGroup" => launch(data)?.target,
        "interDeviceGroup" | "textBlockGroup" | "multimediaGroup" | "win8ShortcutsGroup" => {
            Target::Shortcut(group, data)
        }
        _ => return Err(Unsupported),
    };
    Ok(selected(target))
}

pub(super) fn rule(kind: Kind, side: usize, edge: &Value) -> Entry<'_> {
    if kind == Kind::Game && side == 1 {
        return if edge["isMappingAgain"] == true {
            Ok(pause())
        } else {
            Err(Missing)
        };
    }
    // Other array entries retain older picker options. Only the first
    // element supplies the current action to the stand mapping.
    let data = edge["data"]
        .as_array()
        .and_then(|v| v.first())
        .ok_or(Missing)?;
    match kind {
        Kind::Chroma => chroma(data),
        Kind::Playback | Kind::Mic => audio(kind, side, data),
        Kind::Macro => macro_action(data),
        Kind::Game => game(data),
        Kind::Shortcut => {
            let group = match text(&data["assignment"])? {
                "SWITCH_LIGHTING" => "lightPacGroup",
                "SWITCH_DEVICE_PROFILE" | "SWITCH_DEVICE_SENSITIVITY" => "interDeviceGroup",
                "MACRO" => "macroGroup",
                "TEXT_FUNCTION" => "textBlockGroup",
                "LAUNCH_PROGRAM" => "launchGroup",
                "MULTIMEDIA" => "multimediaGroup",
                "WINDOWS_SHORTCUT" => "win8ShortcutsGroup",
                _ => return Err(Unsupported),
            };
            shortcut(group, &data["assignmentGroup"])
        }
    }
}

pub(super) struct Mapping<'a> {
    pub(super) kind: Option<Kind>,
    pub(super) entry: Entry<'a>,
}

pub(super) fn mapping(side: usize, row: &Value) -> Mapping<'_> {
    let Some(group) = row["outputType"].as_str() else {
        return Mapping {
            kind: None,
            entry: Err(Missing),
        };
    };
    if row["inputType"] != "DKMInput" || row.get("isHyperShift").is_some_and(|v| v != false) {
        return Mapping {
            kind: None,
            entry: Err(Unsupported),
        };
    }
    let data = &row[group];
    let (kind, entry) = match group {
        "specificQuickEffect" => (Kind::Chroma, chroma(data)),
        "lightPacGroup" => (Kind::Chroma, shortcut(group, data)),
        "offLightingGroup" if data["offLightingAssignment"] == "BrightnessToggle" => {
            (Kind::Chroma, Ok(off()))
        }
        "outputDeviceGroup" => (Kind::Playback, audio(Kind::Playback, side, data)),
        "inputDeviceGroup" => (Kind::Mic, audio(Kind::Mic, side, data)),
        "launchGroup" if side == 0 => (Kind::Game, launch(data)),
        "keyboardGroup"
            if side == 1
                && data["keyGroup"] == 0
                && data["key"] == "KEY_ESC"
                && data["modifiers"].as_array().is_some_and(Vec::is_empty) =>
        {
            (Kind::Game, Ok(pause()))
        }
        "macroGroup" => (Kind::Macro, macro_action(data)),
        "interDeviceGroup" | "textBlockGroup" | "multimediaGroup" | "win8ShortcutsGroup"
        | "launchGroup" => (Kind::Shortcut, shortcut(group, data)),
        _ => {
            return Mapping {
                kind: None,
                entry: Err(Unsupported),
            };
        }
    };
    Mapping {
        kind: Some(kind),
        entry,
    }
}
