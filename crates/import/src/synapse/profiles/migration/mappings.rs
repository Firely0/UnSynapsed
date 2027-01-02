//! Convert a reviewed subset of Synapse 3 mapping records. The normal
//! per-model importer still checks every input, output, layer and panel.
use super::{doc::*, *};
use crate::bindings::keycodes;
use roxmltree::Node;
mod analog;

fn assignment_key(key: Node<'_, '_>) -> Result<u8> {
    let extended = opt(key, "ExtendedKey")?
        .map(flag)
        .transpose()?
        .unwrap_or(false);
    let scan = opt(key, "Scancode")?
        .filter(|v| *v != "0")
        .map(|v| keycodes::scan(v.parse()?, extended))
        .transpose()?;
    let vk = opt(key, "VirtualKey")?
        .filter(|v| *v != "0")
        .map(|v| -> Result<u8> {
            let vk = v.parse()?;
            Ok(match (vk, extended) {
                (13, true) => 88,
                (16, false) if scan == Some(229) => 229,
                (17, true) => 228,
                (18, true) => 230,
                // Num Lock changes the virtual key without moving the
                // switch. Require the corresponding keypad scan code.
                (12, false) if scan == Some(93) => 93,
                (33..=40, false) if scan.is_some() => {
                    [97, 91, 89, 95, 92, 96, 94, 90][usize::from(vk - 33)]
                }
                (45, false) if scan.is_some() => 98,
                (46, false) if scan.is_some() => 99,
                _ => xml::virtual_key(vk)?,
            })
        })
        .transpose()?;
    ensure!(scan.zip(vk).is_none_or(|(a, b)| a == b), INVALID);
    scan.or(vk).context(INVALID)
}

pub(super) fn key_input(p: &Product, input: Node<'_, '_>) -> Result<String> {
    let hid = if one(input, "HID_Page")?.is_some() || one(input, "HID_Id")?.is_some() {
        ensure!(number(input, "HID_Page")? == 7, INVALID);
        Some(u8::try_from(number(input, "HID_Id")?)?)
    } else {
        None
    };
    let scan = one(input, "keyAssignment")?
        .map(assignment_key)
        .transpose()?;
    ensure!(scan.zip(hid).is_none_or(|(a, b)| a == b), INVALID);
    let usage = scan.or(hid).context(INVALID)?;
    key_usage_input(p, usage)
}

pub(super) fn key_usage_input(p: &Product, usage: u8) -> Result<String> {
    // Different aliases for a single usage need a reviewed physical ID.
    // Repeated button IDs on separate Naga plates use inputType below.
    let mut names = BTreeSet::new();
    for b in &p.layout().buttons {
        if keyboard_usage(&b.input).ok() == Some(usage) {
            names.insert(b.input.as_str());
        }
    }
    ensure!(names.len() == 1, INVALID);
    Ok(names.pop_first().unwrap().to_owned())
}

fn input(p: &Product, row: Node<'_, '_>) -> Result<Value> {
    let mut kind = field(row, "InputType")?;
    let shift = opt(row, "IsHyperShift")?
        .map(flag)
        .transpose()?
        .unwrap_or(false);
    let key = match kind {
        "KeyInput" => key_input(p, section(row, kind)?)?,
        "MouseInput" => match field(row, kind)? {
            "Button6" => "RepeatScrollLeft",
            "Button7" => "RepeatScrollRight",
            value => value,
        }
        .to_owned(),
        "DKMInput" => match field(row, kind)? {
            "DKM_RZR" => "KEY_1",
            "DKM_GAME" => "KEY_2",
            "DKM_MACRO" => "KEY_3",
            "DKM_DISP_INT_EXT" => "KEY_4",
            "DKM_DISP_BRIGHT_UP" => "KEY_5",
            "DKM_DISP_BRIGHT_DOWN" => "KEY_6",
            "DKM_BACKLIGHT_BRIGHT_UP" => "KEY_7",
            "DKM_57" => "DKM_SB_08",
            "DKM_54" => "DKM_M_106",
            "DKM_59" => "DKM_FN",
            value => value,
        }
        .to_owned(),
        "DPADInput" => {
            kind = "KeyInput";
            match field(row, "DPADInput")? {
                "BUTTON_UP" => "KEY_UP_DPAD",
                "BUTTON_DOWN" => "KEY_DOWN_DPAD",
                "BUTTON_RIGHT" => "KEY_RIGHT_DPAD",
                "BUTTON_LEFT" => "KEY_LEFT_DPAD",
                _ => bail!(INVALID),
            }
            .to_owned()
        }
        _ => bail!(INVALID),
    };
    Ok(json!({"inputID":key,"isHyperShift":shift,"inputType":kind}))
}

fn turbo(group: Node<'_, '_>, target: &mut Value) -> Result<()> {
    if let Some(t) = one(group, "TurboMode")?
        && flag(field(t, "IsTurbo")?)?
    {
        let rate = match opt(t, "KeysPerSecond")? {
            Some(s) => s.parse::<u16>()?,
            None => 7,
        };
        target["turboMode"] = json!({"isTurbo":true,"keysPerSecond":rate});
    }
    Ok(())
}

fn specific(group: Node<'_, '_>) -> Result<Value> {
    Ok(
        json!({"profileNavigationAssignment":"Specific","guid":id(section(group,"ProfileGroup")?,"ProfileId")?}),
    )
}

fn output(row: Node<'_, '_>, target: &mut Value) -> Result<()> {
    let (kind, group) = match field(row, "MappingGroup")? {
        "Keyboard" => {
            let group = section(row, "KeyGroup")?;
            let key = section(group, "KeyAssignment")?;
            let modifiers = opt(key, "Modifier")?
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>();
            ensure!(
                modifiers.len() <= 8 && modifiers.iter().all(|m| keycodes::modifier(m).is_some()),
                INVALID
            );
            let mut data =
                json!({"key":{"pageID":7,"HID":assignment_key(key)?},"modifiers":modifiers});
            turbo(group, &mut data)?;
            ("keyboardGroup", data)
        }
        "Mouse" => {
            let group = section(row, "MouseGroup")?;
            let mut data = json!({"mouseAssignment":field(group,"MouseAssignment")?});
            turbo(group, &mut data)?;
            ("mouseGroup", data)
        }
        "Multimedia" => (
            "multimediaGroup",
            json!({"multimediaAssignment":field(section(row,"MultimediaGroup")?,"MultimediaAssignment")?}),
        ),
        "Disable" => ("disableGroup", json!({})),
        "HyperShift" => ("hyperShiftGroup", json!({})),
        "Sensitivity" => {
            let group = section(row, "SensitivityGroup")?;
            let action = field(group, "SensitivityAssignment")?;
            let mut data = json!({"sensitivityAssignment":action});
            if action == "DPI_Clutch" {
                data["x"] = number(group, "X")?.into();
                data["y"] = number(group, "Y")?.into();
                data["independent"] = flag(field(group, "Independent")?)?.into();
            }
            ("sensitivityGroup", data)
        }
        "Macro" => {
            let group = section(row, "MacroGroup")?;
            let mut data = json!({"guid":id(group,"Id")?,"macroPlaybackOption":field(group,"MacroPlaybackOption")?});
            if let Some(v) = opt(group, "RepeatCount")? {
                data["repeatCount"] = v.parse::<u16>()?.into();
            }
            ("macroGroup", data)
        }
        "ProfileNavigation" => (
            "profileNavigationGroup",
            json!({"profileNavigationAssignment":
            field(section(row,"ProfileNavigationGroup")?,"ProfileNavigationAssignment")?}),
        ),
        "Profile" => ("profileNavigationGroup", specific(row)?),
        "Scrolling" => {
            let group = section(row, "ScrollingGroup")?;
            let action = match field(group, "ScrollingAssignment")? {
                "Cycle_Up_Scroll_Wheel_Stages" => "SCROLL_CycleUp",
                "Cycle_Down_Scroll_Wheel_Stages" => "SCROLL_CycleDown",
                _ => bail!(INVALID),
            };
            ("scrollingGroup", json!({"scrollingAssignment":action}))
        }
        "Keymap" => {
            let group = section(row, "KeymapGroup")?;
            let hold = opt(group, "IsClutch")?
                .map(flag)
                .transpose()?
                .unwrap_or(false);
            let kind = match opt(group, "KeymapAssignmentType")? {
                Some("Next") => "nextKeymap",
                Some("Previous") => "previousKeymap",
                Some("CycleUp") => "cycleUpKeymap",
                Some("CycleDown") => "cycleDownKeymap",
                None | Some("Specific") => "specificKeymap",
                _ => bail!(INVALID),
            };
            let mut data = json!({"type":kind,"isClutch":hold});
            if kind == "specificKeymap" {
                data["guid"] = id(group, "Id")?.into();
            } else {
                ensure!(!hold, INVALID);
            }
            ("keymapGroup", data)
        }
        "Interdevice" => {
            let group = section(row, "InterDeviceGroup")?;
            let mut profile = specific(group)?;
            match field(group, "InterDeviceType")? {
                "SwitchProfile" => {}
                "Profile_Lightpac" => profile["lightpacId"] = id(group, "LightpackGuid")?.into(),
                _ => bail!(INVALID),
            }
            (
                "interDeviceGroup",
                json!({"interPID":number(group,"PID")?,
                "interDeviceType":"profileNavigationGroup","profileNavigationGroup":profile}),
            )
        }
        _ => bail!(INVALID),
    };
    target["outputType"] = kind.into();
    target[kind] = group;
    Ok(())
}

fn mapping(p: &Product, row: Node<'_, '_>) -> Result<Option<Value>> {
    ensure!(row.has_tag_name("Mapping"), INVALID);
    if let Some(kind @ ("KeyInputAnalog" | "AnalogInputV2")) = opt(row, "InputType")? {
        return analog::mapping(p, row, kind);
    }
    if flag(field(row, "IsDefault")?)? {
        return Ok(None);
    }
    let mut mapping = input(p, row)?;
    output(row, &mut mapping)?;
    Ok(Some(mapping))
}

pub(super) fn rows(p: &Product, root: Node<'_, '_>, skipped: &mut usize) -> Result<Value> {
    let list = section(root, "MappingList")?;
    let mut result = Vec::new();
    for (i, row) in list.children().filter(Node::is_element).enumerate() {
        ensure!(i < 2048, INVALID);
        match mapping(p, row) {
            Ok(Some(m)) => result.push(m),
            Ok(None) => {}
            Err(_) => *skipped += 1,
        }
    }
    Ok(Value::Array(result))
}
