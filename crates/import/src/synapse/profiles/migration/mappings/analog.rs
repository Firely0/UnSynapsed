//! Keep press distances with their own action level. Never turn a second
//! depth action into a normal key or discard it to accept the first action.
use super::*;
use crate::catalog::onboard::actuation;

fn key(p: &Product, kind: &str, source: Node<'_, '_>) -> Result<String> {
    if kind == "KeyInputAnalog" {
        ensure!(p.family == "Keyboard", INVALID);
        return key_input(p, source);
    }
    ensure!(p.family == "Keypad", INVALID);
    const KEYS: [&str; 20] = [
        "KEY_1",
        "KEY_2",
        "KEY_3",
        "KEY_4",
        "KEY_5",
        "KEY_TAB",
        "KEY_Q",
        "KEY_W",
        "KEY_E",
        "KEY_R",
        "KEY_CAPS_LOCK",
        "KEY_A",
        "KEY_S",
        "KEY_D",
        "KEY_F",
        "KEY_LEFT_SHIFT",
        "KEY_Z",
        "KEY_X",
        "KEY_C",
        "KEY_SPACEBAR",
    ];
    let index = number(source, "Id")?.checked_sub(1).context(INVALID)?;
    Ok(KEYS.get(usize::from(index)).context(INVALID)?.to_string())
}

fn rapid(source: Node<'_, '_>, unit: u16) -> Result<Value> {
    let sensitivity = |name| -> Result<u16> {
        let n = number(source, name)?
            .checked_add(unit / 2)
            .context(INVALID)?
            / unit;
        ensure!((1..=10).contains(&n), INVALID);
        Ok(n)
    };
    let separate = flag(field(source, "SeparatedStroke")?)?;
    let down = sensitivity("DownStrokeValue")?;
    let up = sensitivity("UpstrokeValue")?;
    ensure!(separate || down == up, INVALID);
    Ok(
        json!({"continuous":true,"makeSensitivity":down,"breakSensitivity":up,"isEnableUpStroke":separate}),
    )
}

pub(super) fn mapping(p: &Product, row: Node<'_, '_>, kind: &str) -> Result<Option<Value>> {
    ensure!(actuation::supported(p.pid), INVALID);
    let old = actuation::legacy(p.pid);
    ensure!(old == matches!(p.model, 580 | 614 | 642), INVALID);
    let (unit, default) = if old { (12, 0) } else { (1638, 19656) };
    let source = section(row, kind)?;
    let name = key(p, kind, source)?;
    let shift = opt(row, "IsHyperShift")?
        .map(flag)
        .transpose()?
        .unwrap_or(false);
    let mut depths = Vec::new();
    for point in section(source, "Actuations")?
        .children()
        .filter(Node::is_element)
    {
        ensure!(
            point.has_tag_name("AnalogActuationPoint") && depths.len() < 2,
            INVALID
        );
        let value = number(point, "Value")?;
        ensure!(
            if old {
                value == 0 || (105..=255).contains(&value)
            } else {
                (unit..=65_520).contains(&value)
            },
            INVALID
        );
        depths.push(value);
    }
    let mut actions = Vec::new();
    let mut changed = false;
    let entries = section(row, "ActuationMappingList")?;
    for (i, action) in entries.children().filter(Node::is_element).enumerate() {
        ensure!(
            action.has_tag_name("Mapping") && usize::from(number(action, "Level")?) == i + 1,
            INVALID
        );
        let depth = *depths.get(i).context(INVALID)?;
        let mut data = json!({});
        if flag(field(action, "IsDefault")?)? {
            data["outputType"] = "defaultGroup".into();
        } else {
            ensure!(i == 0 || depth > depths[0], INVALID);
            output(action, &mut data)?;
            changed = true;
        }
        if depth != 0 {
            data["actuationPoint"] = json!({"0":depth,"1":depth.saturating_sub(unit)});
            changed |= i == 0 && depth != default;
        }
        actions.push(data);
    }
    ensure!(
        !actions.is_empty() && actions.len() == depths.len(),
        INVALID
    );
    if let Some(setting) = one(row, "RapidTriggerSetting")? {
        ensure!(actuation::rapid(p.pid), INVALID);
        actions[0]["rapidTrigger"] = rapid(setting, unit)?;
        changed = true;
    }
    Ok(changed.then(
        || json!({"inputID":name,"inputType":"AnalogInput","isHyperShift":shift,"mapping":actions}),
    ))
}
