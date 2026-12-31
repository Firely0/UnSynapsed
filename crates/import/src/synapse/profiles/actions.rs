//! Translate Synapse actions once for both the dedicated and catalog editors.
//! Keep macro GUIDs until conversion, so a renamed or colliding macro retains
//! its original sequence even when two Synapse records have the same name.
use super::*;
use crate::bindings::{
    Sequence,
    keycodes::modifier,
    parts::{Layout, layout},
};

pub(super) fn shortcut(keyboard: &Value) -> Result<Binding> {
    let mut mods = 0;
    for item in match keyboard.get("modifiers") {
        Some(value) => value.as_array().context("Invalid modifiers")?.as_slice(),
        None => &[],
    } {
        let bit = item
            .as_str()
            .and_then(modifier)
            .context("Unknown modifier")?;
        mods |= 1 << bit;
    }
    // Some profiles store the USB usage directly (page 7 is keyboard).
    if keyboard["key"].is_object() {
        let key = &keyboard["key"];
        let number = |value: &Value| {
            value
                .as_str()
                .and_then(|s| s.parse::<u8>().ok())
                .or_else(|| num::<u8>(value).ok())
        };
        ensure!(
            number(&key["pageID"]) == Some(7)
                && (key["flag"].is_null() || number(&key["flag"]) == Some(0)),
            "Unsupported HID key"
        );
        let value = number(&key["HID"]).context("Invalid key usage")?;
        return Ok(Binding {
            value: value.into(),
            mods,
            ..Default::default()
        });
    }
    let usage = keyboard_usage(keyboard["key"].as_str().context("Missing key")?)?;
    Ok(Binding {
        value: usage.into(),
        mods,
        ..Default::default()
    })
}

fn explicit_rate(value: &Value) -> Result<u8> {
    let rate = match value {
        Value::String(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => {
            text.parse::<u8>().ok()
        }
        Value::Number(n) if n.is_i64() || n.is_u64() => {
            n.as_u64().and_then(|n| u8::try_from(n).ok())
        }
        _ => bail!("Invalid turbo rate"),
    };
    rate.filter(|&n| n != 0).context("Turbo rate out of range")
}

// The mouse and gamepad firmware converter falls back to 1000 / 7 ms
// only on a missing keysPerSecond in this nested, boolean schema. A null,
// malformed value, flat legacy flag or combined software action differs.
fn keyboard_default(group: &Value) -> bool {
    let mode = &group["turboMode"];
    mode["isTurbo"] == true
        && mode.get("keysPerSecond").is_none()
        && mode.get("isTurboEnabled").is_none()
        && ["keysPerSecond", "isTurbo", "isTurboEnabled"]
            .iter()
            .all(|k| group.get(*k).is_none())
}

pub(super) fn default_notice(row: &Value, binding: &Binding, id: &str) -> Option<String> {
    (binding.kind == ActionKind::TurboKey && keyboard_default(&row["keyboardGroup"]))
        .then(|| format!("Button {id} · Keyboard Turbo rate missing. Using 7 per second."))
}

fn turbo(mut binding: Binding, group: &Value, device_keys: bool) -> Result<Binding> {
    let turbo = group.get("turboMode").unwrap_or(group);
    if ["isTurbo", "isTurboEnabled"]
        .iter()
        .any(|&key| turbo[key] == true || turbo[key] == "true")
    {
        binding.kind = match binding.kind {
            ActionKind::Mouse => ActionKind::TurboMouse,
            ActionKind::Shortcut => ActionKind::TurboKey,
            _ => bail!("Unsupported turbo assignment"),
        };
        binding.count = match turbo.get("keysPerSecond") {
            Some(rate) => explicit_rate(rate)?,
            None if binding.kind == ActionKind::TurboMouse => Binding::REPEAT_RATE,
            None if device_keys && keyboard_default(group) => Binding::REPEAT_RATE,
            None => bail!("Missing turbo rate"),
        };
    }
    Ok(binding)
}

pub(super) fn combined(row: &Value) -> Option<crate::bindings::combined::Combined> {
    if row["outputType"] != "keyboardGroup" {
        return None;
    }
    let k = &row["keyboardGroup"];
    if k["mouseGroup"].is_null() {
        return None;
    }
    let keyboard = turbo(shortcut(k).ok()?, k, false).ok()?;
    let mouse = action(
        &serde_json::json!({"outputType":"mouseGroup","mouseGroup":k["mouseGroup"]}),
        false,
    )
    .ok()?
    .binding;
    let c = crate::bindings::combined::Combined { keyboard, mouse };
    c.valid().then_some(c)
}
pub(super) fn action(row: &Value, device_keys: bool) -> Result<Assignment> {
    let simple = |kind, value| Binding {
        kind,
        value,
        ..Binding::default()
    };
    let binding = match row["outputType"].as_str() {
        Some("keyboardGroup") => {
            let k = &row["keyboardGroup"];
            ensure!(
                k["mouseGroup"].is_null(),
                "This action combines a keyboard and a mouse command."
            );
            turbo(shortcut(k)?, k, device_keys)?
        }
        Some("macroGroup") => {
            let m = &row["macroGroup"];
            let guid = m["guid"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Missing macro GUID")?;
            let (kind, count) = match m["macroPlaybackOption"].as_str() {
                Some("Once" | "Sequence" | "Phased" | "PhasedMacro") => {
                    (ActionKind::MacroRepeat, 1)
                }
                Some("Queue") => (ActionKind::MacroQueue, 1),
                Some("Repeat" | "NTimes") => {
                    (ActionKind::MacroRepeat, num::<u8>(&m["repeatCount"])?)
                }
                Some("WhilePressed" | "ContinuousHeld") => (ActionKind::MacroHeld, 1),
                Some("Toggle" | "ContinuousToggle") => (ActionKind::MacroToggle, 1),
                _ => bail!("Unknown macro playback option"),
            };
            ensure!(count != 0, "Invalid repeat count");
            return Ok(Assignment {
                binding: Binding {
                    kind,
                    count,
                    value: 0,
                    mods: 0,
                },
                name: Some(guid.to_owned()),
            });
        }
        Some("disableGroup") => Binding::new(ActionKind::Disabled),
        Some("hyperShiftGroup") => Binding::new(ActionKind::HyperShift),
        Some("scrollingGroup") => simple(
            ActionKind::ScrollStage,
            match row["scrollingGroup"]["scrollingAssignment"].as_str() {
                Some("SCROLL_Up") => 2,
                Some("SCROLL_Down") => 3,
                Some("SCROLL_CycleUp") => 4,
                Some("SCROLL_CycleDown") => 5,
                _ => bail!("Unsupported scroll wheel stage"),
            },
        ),
        Some("controllerGroup") => {
            let group = &row["controllerGroup"];
            let analog = &group["controllerMode"]["isAnalog"];
            ensure!(
                analog.is_null() || analog == false,
                "Analog controller mapping"
            );
            simple(
                ActionKind::Controller,
                group["controllerAssignment"]
                    .as_str()
                    .and_then(crate::bindings::input::controller_id)
                    .context("Unsupported controller function")?,
            )
        }
        Some("mouseGroup") => {
            let m = &row["mouseGroup"];
            let button = match m["mouseAssignment"].as_str() {
                Some("Click" | "LeftClick") => simple(ActionKind::Mouse, 1),
                Some("Menu" | "RightClick") => simple(ActionKind::Mouse, 2),
                Some("ScrollButton" | "ScrollClick") => simple(ActionKind::Mouse, 3),
                Some("Previous") => simple(ActionKind::Mouse, 4),
                Some("Next") => simple(ActionKind::Mouse, 5),
                Some("ScrollUp") => simple(ActionKind::Mouse, 9),
                Some("ScrollDown") => simple(ActionKind::Mouse, 10),
                Some("ScrollLeft") => simple(ActionKind::Mouse, 104),
                Some("ScrollRight") => simple(ActionKind::Mouse, 105),
                Some(
                    key @ ("RepeatScrollUp" | "RepeatScrollDown" | "RepeatScrollLeft"
                    | "RepeatScrollRight"),
                ) => Binding {
                    count: Binding::REPEAT_RATE,
                    ..simple(
                        ActionKind::TurboMouse,
                        match key {
                            "RepeatScrollUp" => 9,
                            "RepeatScrollDown" => 10,
                            "RepeatScrollLeft" => 104,
                            _ => 105,
                        },
                    )
                },
                Some("DoubleClick") => Binding::new(ActionKind::DoubleClick),
                Some("ScrollModeSwitch") => Binding::new(ActionKind::WheelMode),
                _ => bail!("Unsupported mouse function"),
            };
            if button.kind == ActionKind::TurboMouse {
                button
            } else {
                turbo(button, m, false)?
            }
        }
        Some("multimediaGroup") => simple(
            ActionKind::Media,
            match row["multimediaGroup"]["multimediaAssignment"].as_str() {
                Some("MuteVolume") => 0xe2,
                Some("VolumeUp") => 0xe9,
                Some("VolumeDown") => 0xea,
                Some("Play") => 0xcd,
                Some("NextTrack") => 0xb5,
                Some("PrevTrack") => 0xb6,
                Some("Stop" | "MediaStop") => 0xb7,
                Some("MediaEject") => 0xb8,
                Some("CycleApps") => 0x29f,
                Some("SpotlightSearch") => 0x221,
                Some("DisplayBrightnessUp") => 0x6f,
                Some("DisplayBrightnessDown") => 0x70,
                _ => bail!("Unsupported media function"),
            },
        ),
        Some("profileNavigationGroup")
            if row["profileNavigationGroup"]["profileNavigationAssignment"] == "Specific" =>
        {
            simple(
                ActionKind::ProfileSlot,
                num(&row["profileNavigationGroup"]["profileId"])?,
            )
        }
        Some("profileNavigationGroup") => simple(
            ActionKind::Profile,
            match row["profileNavigationGroup"]["profileNavigationAssignment"].as_str() {
                Some("NextProfile" | "Up") => 1,
                Some("PreviousProfile" | "Down") => 2,
                Some("CycleUp") => 4,
                Some("CycleDown") => 5,
                _ => bail!("Unsupported profile navigation"),
            },
        ),
        Some("sensitivityGroup") => {
            let s = &row["sensitivityGroup"];
            match s["sensitivityAssignment"].as_str() {
                Some("DPI_Up") => simple(ActionKind::Dpi, 1),
                Some("DPI_Down") => simple(ActionKind::Dpi, 2),
                Some("DPI_CycleUp") => simple(ActionKind::Dpi, 6),
                Some("DPI_CycleDown") => simple(ActionKind::Dpi, 7),
                Some("DPI_Clutch") => {
                    ensure!(
                        s["x"] == s["y"] || s["independent"] == false,
                        "Independent DPI clutch"
                    );
                    simple(ActionKind::DpiClutch, num(&s["x"])?)
                }
                _ => bail!("Unsupported sensitivity function"),
            }
        }
        _ => bail!("Unsupported assignment {}", row["outputType"]),
    };
    binding.encode()?;
    Ok(Assignment {
        binding,
        name: None,
    })
}

pub(super) fn resolve_macro(
    guid: &str,
    playback: Option<Layout>,
    macros: &[Value],
    names: &mut BTreeMap<String, String>,
    out: &mut Library,
    session: &mut reuse::Session,
) -> Result<String> {
    if let Some(local) = names.get(guid) {
        if let Some(expected) = playback {
            check_playback(expected, local, out)?;
        }
        return Ok(local.clone());
    }
    let mut matches = macros.iter().filter(|entry| entry["guid"] == guid);
    let record = matches.next().context("Missing macro")?;
    ensure!(matches.next().is_none(), "Ambiguous macro GUID");
    let local = import_macro(record, playback, macros, names, out, session)?;
    names.insert(guid.into(), local.clone());
    Ok(local)
}

/// Follow only this assignment's source GUIDs. Collect every reachable
/// record before merging so a failed child cannot leave a partial import.
pub(super) fn import_macro(
    record: &Value,
    playback: Option<Layout>,
    macros: &[Value],
    names: &mut BTreeMap<String, String>,
    out: &mut Library,
    session: &mut reuse::Session,
) -> Result<String> {
    let mut todo = vec![record];
    let mut visited = std::collections::BTreeSet::new();
    if let Some(guid) = record["guid"].as_str() {
        visited.insert(guid);
    }
    let mut drafts = Vec::new();
    let mut modes = crate::model::folders::Folders::default();
    let mut children = BTreeMap::new();
    while let Some(m) = todo.pop() {
        let name = m["name"].as_str().context("Unnamed macro")?;
        let seq = from_engine(name, m, macros).with_context(|| format!("Macro “{name}”"))?;
        // Check only the root, before adding it or its callees to the shared
        // library, GUID cache, delay modes or reuse session.
        if drafts.is_empty()
            && let Some(expected) = playback
        {
            check_layout(expected, &seq)?;
        }
        // from_engine verified each source GUID and its unique target name.
        let raw = crate::synapse::uses_editor(m);
        let groups = if raw {
            &[(None, "macroEvents")][..]
        } else {
            crate::synapse::engine_groups(crate::synapse::record_layout(m)?)
        };
        let source = if raw { m } else { &m["appEngine"] };
        for &(_, key) in groups {
            for event in source[key].as_array().context("Missing events")? {
                if if raw {
                    // Use the editor decoder's number rules so "7" and 7.0
                    // bring the same child into the reviewed import as 7.
                    crate::synapse::editor_rows::natural(&event["Type"]).ok() == Some(7)
                } else {
                    event["type"] == "macro"
                } {
                    let id = event["guid"]
                        .as_str()
                        .context("Missing nested macro GUID")?;
                    if visited.insert(id) {
                        let child = macros
                            .iter()
                            .find(|v| v["guid"] == id)
                            .context("Missing nested macro")?;
                        children
                            .insert(id, child["name"].as_str().context("Unnamed nested macro")?);
                        todo.push(child);
                    }
                }
            }
        }
        modes.set_delay_mode(name, crate::synapse::delay_mode(m));
        drafts.push(seq);
    }
    let first = out.macros.len();
    let local = out.merge_session(&drafts, session)?;
    out.folders
        .import(&modes, &out.macros[first..], Some(&local));
    for (id, original) in children {
        names.insert(id.into(), local[original].clone());
    }
    Ok(local[drafts[0].name.as_str()].clone())
}

/// An assignment can specify a multipart playback mode independently
/// of the macro file. Never turn a missing phase list into one long press.
pub(super) fn playback_layout(group: &Value) -> Option<Layout> {
    match group["macroPlaybackOption"].as_str()? {
        "Sequence" => Some(Layout::Sequence),
        "Phased" | "PhasedMacro" => Some(Layout::Phased),
        "Queue" | "ContinuousHeld" | "ContinuousToggle" | "NTimes" | "Repeat" | "WhilePressed"
        | "Toggle" => Some(Layout::Standard),
        _ => None,
    }
}

pub(super) fn check_playback(expected: Layout, name: &str, library: &Library) -> Result<()> {
    let m = library
        .macros
        .iter()
        .find(|m| m.name == name)
        .context("Missing macro")?;
    check_layout(expected, m)
}

fn check_layout(expected: Layout, m: &Sequence) -> Result<()> {
    ensure!(
        layout(&m.steps)? == expected,
        "“{}” has a different playback type. Check its original macro events.",
        m.name
    );
    Ok(())
}

pub(super) fn assignment(
    p: &Product,
    row: &Value,
    allowed: impl FnOnce(&Binding) -> bool,
    macros: &[Value],
    names: &mut BTreeMap<String, String>,
    out: &mut Library,
    session: &mut reuse::Session,
) -> Result<Assignment> {
    let mut item = action(row, matches!(p.family, "Mouse" | "Gamepad"))?;
    ensure!(allowed(&item.binding), "Unsupported assignment");
    if let Some(guid) = item.name.as_mut() {
        *guid = resolve_macro(
            guid,
            playback_layout(&row["macroGroup"]),
            macros,
            names,
            out,
            session,
        )?;
    }
    Ok(item)
}

// Older profiles can put detachable-panel assignments in the body list.
// KEY_1 through KEY_6 have two physical addresses. Synapse uses DKMInput
// for the smaller pad and KeyInput for the number row in this format.
pub(super) fn legacy_panel(row: &Value, small: usize) -> Option<&'static str> {
    let id = row["inputID"].as_str()?;
    if matches!(id, "Button4" | "Button5") {
        return Some("2ButtonSide");
    }
    let key = id.strip_prefix("KEY_")?;
    let n = match key {
        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
            usize::from(key.as_bytes()[0] - b'0')
        }
        "0" | "MINUS" | "HYPEN" | "HYPHEN" | "EQUAL" => return Some("12ButtonSide"),
        _ => return None,
    };
    match (row["inputType"].as_str(), small) {
        (Some("DKMInput"), 6) if n <= 6 => Some("6ButtonSide"),
        (Some("DKMInput"), 7) if n <= 7 => Some("7ButtonSide"),
        _ if n > small => Some("12ButtonSide"),
        (Some("KeyInput"), _) => Some("12ButtonSide"),
        _ => None,
    }
}

// These IDs are switch addresses, not the output's action codes. The same
// inputID can appear on different side plates with different physical IDs.
fn physical(panel: Option<&str>, id: &str) -> Result<u16> {
    match panel {
        None => Ok(match id {
            "LeftClick" => 1,
            "RightClick" => 2,
            "ScrollButton" => 3,
            "ScrollUp" => 9,
            "ScrollDown" => 10,
            "DKM_M_01" => 11,
            "DKM_M_02" => 12,
            "DKM_SB_01" => 14,
            "RepeatScrollLeft" | "ScrollLeft" => 52,
            "RepeatScrollRight" | "ScrollRight" => 53,
            "DKM_HYPERSHIFT" => naga_v3_pro::RING_FINGER.into(),
            "DKM_M_106" => 106,
            "DKM_SB_210" => 128,
            _ => bail!("Unknown body switch {id}"),
        }),
        Some("2ButtonSide") => match id {
            "Button4" => Ok(4),
            "Button5" => Ok(5),
            _ => bail!("Invalid two-button input"),
        },
        Some(panel) => {
            let (start, count) = match panel {
                "6ButtonSide" => (80, 6),
                "12ButtonSide" => (64, 12),
                _ => bail!("Unsupported plate {panel}"),
            };
            let i = match id.strip_prefix("KEY_").context("Unknown side key")? {
                "0" => 10,
                "MINUS" | "HYPEN" | "HYPHEN" => 11,
                "EQUAL" => 12,
                number => number.parse::<u16>()?,
            };
            ensure!((1..=count).contains(&i), "Invalid side button");
            Ok(start + i - 1)
        }
    }
}

pub(super) fn map_rows(
    p: &mut Profile,
    panel: Option<&str>,
    rows: &Value,
    notes: &mut Vec<String>,
    switches: &mut links::Draft,
) -> Result<()> {
    for row in rows.as_array().context("Invalid button assignments")? {
        let (id, panel) = input_identity(WIRED, row, panel).context("Unknown button or plate")?;
        let shift = match row.get("isHyperShift") {
            None => false,
            Some(value) => value.as_bool().context("Invalid layer")?,
        };
        let panel = panel.or_else(|| legacy_panel(row, 6));
        let key = physical(panel, id)? + if shift { 256 } else { 0 };
        // Only Standard left click is reserved. A spare click on a removable
        // plate cannot guarantee the user will be able to click later.
        if key == 1 {
            continue;
        }
        let address = switches::Button::Mouse(key);
        ensure!(
            !p.maps.contains_key(&key) && !switches.buttons.contains_key(&address),
            "Duplicate button"
        );
        if let Some(reference) = links::reference(WIRED, row) {
            switches.buttons.insert(address, reference);
            continue;
        }
        let assignment =
            action(row, p.target == Target::Mouse).with_context(|| format!("Button {id}"))?;
        ensure!(
            !matches!(
                assignment.binding.kind,
                ActionKind::Controller | ActionKind::NativeDefault
            ),
            "Invalid mouse assignment on {id}"
        );
        if let Some(guid) = assignment.name {
            p.macro_names.insert(key, guid);
        }
        notes.extend(default_notice(row, &assignment.binding, id));
        p.maps.insert(key, assignment.binding);
    }
    Ok(())
}

#[cfg(test)]
mod action_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_turbo_rate_is_not_inferred_for_other_device_schemas_or_combined_actions() {
        let mut row = json!({"outputType":"keyboardGroup","keyboardGroup":{
            "key":"KEY_A","turboMode":{"isTurbo":true}
        }});
        assert_eq!(
            action(&row, false).unwrap_err().to_string(),
            "Missing turbo rate"
        );
        assert_eq!(action(&row, true).unwrap().binding.count, 7);
        row["keyboardGroup"]["mouseGroup"] = json!({"mouseAssignment":"RightClick"});
        assert!(combined(&row).is_none());
    }

    #[test]
    fn controller_assignment_aliases_and_analog_exclusion() {
        for (id, key) in [
            (32, "A_BUTTON"),
            (32, "CROSS_BUTTON"),
            (17, "BUTTON_M2"),
            (59, "TOUCHPAD_BUTTON"),
            (135, "RIGHT_JS_RIGHT"),
        ] {
            let mut row = json!({"outputType":"controllerGroup","controllerGroup":{"controllerAssignment":key}});
            let binding = action(&row, true).unwrap().binding;
            assert_eq!(binding.encode().unwrap(), [16, 1, id, 0, 0, 0, 0]);
            row["controllerGroup"]["controllerMode"] = json!({"isAnalog":true});
            assert!(action(&row, true).is_err());
        }
    }
    #[test]
    fn profile_and_wheel_actions_have_distinct_payloads() {
        for (group, entry, command) in [
            (
                "scrollingGroup",
                json!({"scrollingAssignment":"SCROLL_CycleUp"}),
                [18, 1, 4, 0, 0, 0, 0],
            ),
            (
                "mouseGroup",
                json!({"mouseAssignment":"ScrollModeSwitch"}),
                [18, 1, 1, 0, 0, 0, 0],
            ),
            (
                "mouseGroup",
                json!({"mouseAssignment":"RepeatScrollRight"}),
                [14, 3, 105, 0, 142, 0, 0],
            ),
            (
                "mouseGroup",
                json!({"mouseAssignment":"ScrollLeft","turboMode":{"isTurbo":true,"keysPerSecond":"50"}}),
                [14, 3, 104, 0, 20, 0, 0],
            ),
            (
                "profileNavigationGroup",
                json!({"profileNavigationAssignment":"Specific","profileId":3}),
                [7, 2, 3, 3, 0, 0, 0],
            ),
            (
                "multimediaGroup",
                json!({"multimediaAssignment":"DisplayBrightnessUp"}),
                [10, 2, 0, 111, 0, 0, 0],
            ),
        ] {
            let mut row = json!({"outputType":group});
            row[group] = entry;
            let b = action(&row, true).unwrap().binding;
            assert_eq!(b.encode().unwrap(), command);
            assert_eq!(Binding::from_report(&command), Some(b));
        }
    }
}
