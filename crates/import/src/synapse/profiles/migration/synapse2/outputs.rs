//! A closed set of Synapse 2 actions. Never reuse an old launch path,
//! global shortcut approval or program association from profile XML.
use super::*;

fn keyboard(action: Node<'_, '_>) -> Result<Value> {
    let key = usage(field(action, "HID")?)?;
    // Mod contains Windows scan-code metadata. Only Modifiers is a HID bitmask.
    let bits = opt(action, "Modifiers")?.unwrap_or("00");
    ensure!(
        bits.len() <= 8 && bits.bytes().all(|v| v.is_ascii_hexdigit()),
        INVALID
    );
    let mask = u8::from_str_radix(bits, 16)?;
    let modifiers = [
        "LEFTCTRL",
        "LEFTSHIFT",
        "LEFTALT",
        "LEFTGUI",
        "RIGHTCTRL",
        "RIGHTSHIFT",
        "RIGHTALT",
        "RIGHTGUI",
    ]
    .into_iter()
    .enumerate()
    .filter_map(|(bit, m)| (mask & (1 << bit) != 0).then_some(m))
    .collect::<Vec<_>>();
    Ok(json!({"key":{"pageID":7,"HID":key},"modifiers":modifiers}))
}

fn sequence(action: Node<'_, '_>) -> Result<Value> {
    let guid = uuid(field(action, "UUID")?)?;
    let mode = match field(action, "Playback")? {
        "ONCE" => "Once",
        "HOLD" => "WhilePressed",
        "TOGGLE" => "Toggle",
        "MULTIPLE" => "Repeat",
        _ => bail!(INVALID),
    };
    let mut group = json!({"guid":guid,"macroPlaybackOption":mode});
    if mode == "Repeat" {
        let count = u8::try_from(number(action, "Repeat")?)?;
        ensure!(count > 0, INVALID);
        group["repeatCount"] = count.into();
    }
    Ok(group)
}

fn mouse(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "CLICK" => ("Click", "LeftClick"),
        "RTCLICK" => ("RightClick", "RightClick"),
        "SCROLL" => ("ScrollButton", "ScrollButton"),
        "BACKWARD" => ("Previous", "Button4"),
        "FORWARD" => ("Next", "Button5"),
        "SCRUP" => ("ScrollUp", "ScrollUp"),
        "SCRDOWN" => ("ScrollDown", "ScrollDown"),
        "SCRLEFT" => ("ScrollLeft", "ScrollLeft"),
        "SCRRIGHT" => ("ScrollRight", "ScrollRight"),
        "DBLCLICK" => ("DoubleClick", ""),
        _ => return None,
    })
}

pub(super) fn convert(row: &mut Value, action: Node<'_, '_>) -> Result<bool> {
    let id = action.attribute("id").context(INVALID)?;
    let fields: &[&str] = match id {
        "DEFAULT" => return Ok(false),
        "SINGLEKEY" => &["HID", "Mod", "Modifiers"],
        "MACRO" => &["UUID", "Repeat", "Playback"],
        _ => &[],
    };
    ensure!(
        action
            .children()
            .filter(Node::is_element)
            .all(|n| fields.contains(&n.tag_name().name())),
        INVALID
    );
    let (kind, data) = if let Some((output, default)) = mouse(id) {
        if row["inputID"] == default {
            return Ok(false);
        }
        ("mouseGroup", json!({"mouseAssignment":output}))
    } else {
        match id {
            "SINGLEKEY" => {
                let key = keyboard(action)?;
                if key["modifiers"].as_array().is_some_and(Vec::is_empty)
                    && row["inputID"]
                        .as_str()
                        .and_then(|s| keyboard_usage(s).ok())
                        .is_some_and(|k| key["key"]["HID"] == k)
                {
                    return Ok(false);
                }
                ("keyboardGroup", key)
            }
            "MACRO" => ("macroGroup", sequence(action)?),
            "DISABLE" => ("disableGroup", json!({})),
            _ => {
                let name = match id {
                    "MUTEVOLUME" => "MuteVolume",
                    "VOLUMEUP" => "VolumeUp",
                    "VOLUMEDOWN" => "VolumeDown",
                    "PLAY" => "Play",
                    "NEXTTRACK" => "NextTrack",
                    "PREVTRACK" => "PrevTrack",
                    _ => bail!(INVALID),
                };
                ("multimediaGroup", json!({"multimediaAssignment":name}))
            }
        }
    };
    row["outputType"] = kind.into();
    row[kind] = data;
    Ok(true)
}
