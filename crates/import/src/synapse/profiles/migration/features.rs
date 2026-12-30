//! Translate supported XML sections to the same typed input fields as a
//! current profile. The normal catalog checks values and connection support.
use super::{doc::*, *};
use roxmltree::Node;
mod audio;
mod lighting;

pub(super) type Fields = Vec<(&'static str, Value)>;

fn dpi(root: Node<'_, '_>) -> Result<Value> {
    let enabled = flag(field(root, "State")?)?;
    let active = usize::from(number(root, "Active")?) + 1;
    let mut stages = Vec::new();
    let mut hidden = false;
    let list = section(root, "Stages")?;
    for (i, row) in list.children().filter(Node::is_element).enumerate() {
        ensure!(i < 5 && row.has_tag_name("DPIStage"), INVALID);
        if !opt(row, "Active")?.map(flag).transpose()?.unwrap_or(true) {
            hidden = true;
            continue;
        }
        // The destination expects the first count levels to be visible.
        ensure!(!hidden, INVALID);
        let x = number(row, "X")?;
        let y = number(row, "Y")?;
        let split = opt(row, "Independent")?
            .map(flag)
            .transpose()?
            .unwrap_or(false);
        ensure!(split || x == y, INVALID);
        stages.push(json!({"x":x,"y":y,"independent":split}));
    }
    ensure!(active <= stages.len(), INVALID);
    Ok(json!({"stages":stages,"count":stages.len(),"active":active,"enable":enabled}))
}

fn dynamic(root: Node<'_, '_>) -> Result<Value> {
    let mode = |s| match s {
        "Classic" => Ok(0),
        "Natural" => Ok(1),
        "Jump" => Ok(2),
        "Custom" => Ok(3),
        _ => bail!(INVALID),
    };
    let mut data = json!({"mode":mode(field(root,"AccelerationMode")?)?,
        "state":u8::from(flag(field(root,"Enable")?)?)});
    if let Some(custom) = one(root, "CustomAcceleration")? {
        if let Some(template) = opt(custom, "AccelerationTemplate")? {
            data["templateId"] = mode(template)?.into();
        }
        if let Some(graph) = one(custom, "CustomUserGraphPoints")? {
            let mut points = Vec::new();
            for row in graph.children().filter(Node::is_element) {
                ensure!(row.has_tag_name("Point") && points.len() < 5, INVALID);
                let y = field(row, "Y")?.parse::<f64>()?;
                ensure!(y.is_finite(), INVALID);
                points.push(json!({"x":number(row,"X")?,"y":y}));
            }
            data["points"] = points.into();
        }
        if let Some(samples) = one(custom, "CustomAccelerationPoints")? {
            let mut values = Vec::new();
            for row in samples.children().filter(Node::is_element) {
                ensure!(
                    row.has_tag_name("double") && values.len() < 250 && row.children().count() == 1,
                    INVALID
                );
                let y = row.text().context(INVALID)?.trim().parse::<f64>()?;
                ensure!(y.is_finite(), INVALID);
                values.push(y);
            }
            data["customSensorAccelerations"] = values.into();
        }
    }
    Ok(data)
}

fn keymaps(p: &Product, root: Node<'_, '_>, skipped: &mut usize) -> Result<Fields> {
    ensure!(p.family == "Keypad", INVALID);
    let mut maps = Vec::new();
    let list = section(root, "KeymapList")?;
    for map in list.children().filter(Node::is_element) {
        ensure!(map.has_tag_name("Keymapping") && maps.len() < 8, INVALID);
        maps.push(json!({"guid":id(map,"Id")?,"name":label(map,"Name")?,
            "slot":number(map,"Slot")?,"mappings":mappings::rows(p,map,skipped)?}));
    }
    Ok(vec![
        ("keymaps", maps.into()),
        ("activeKeymapId", id(root, "ActiveKeymapId")?.into()),
    ])
}

fn ports(root: Node<'_, '_>) -> Result<Value> {
    let list = section(root, "FanSettings")?;
    let mut ports = Vec::new();
    for (i, row) in list.children().filter(Node::is_element).enumerate() {
        ensure!(i <= 8 && row.has_tag_name("FanSetting"), INVALID);
        if i == 0 {
            continue;
        } // Global record before ports 26 to 33.
        let mode = field(row, "FanMode")?;
        let choice = match mode {
            "Off" | "Silent" => "QUIET",
            "Normal" => "NORMAL",
            "Performance" => "PERFORMANCE",
            "Manual" => "MANUAL",
            "Advanced" => "ADVANCED",
            _ => bail!(INVALID),
        };
        let mut data = json!({"id":25+i,"thermal":{"activeThermalIndicator":{
            "isEnabled":mode!="Off","modeSelected":choice}}});
        if let Some(name) = opt(row, "FanName")? {
            data["name"] = name.into();
        }
        if let Some(v) = opt(row, "RPMPercentage")? {
            data["thermal"]["fanSpeedValue"] = v.parse::<u16>()?.into();
        }
        if let Some(curve) = one(row, "FanCurve")? {
            let mut points = Vec::new();
            for item in curve.children().filter(Node::is_element) {
                ensure!(item.has_tag_name("Item") && points.len() < 32, INVALID);
                points.push(json!({"temperature":number(section(item,"Key")?,"int")?,
                    "fanSpeedValue":number(section(item,"Value")?,"int")?}));
            }
            data["thermal"]["advancedSetting"] = points.into();
        }
        ports.push(data);
    }
    ensure!(!ports.is_empty(), INVALID);
    Ok(ports.into())
}

fn gaming(root: Node<'_, '_>) -> Result<Value> {
    let state = match field(root, "State")? {
        "Off" => 0,
        "On" => 1,
        "GameLaunched" => 2,
        _ => bail!(INVALID),
    };
    let mut data = json!({"state":state});
    for (source, dest) in [
        ("DisableWindowsKeyState", "isWindowsKeyDisabled"),
        ("DisableAltTabState", "isAltTabDisabled"),
        ("DisableAltF4State", "isAltF4Disabled"),
    ] {
        if let Some(value) = opt(root, source)? {
            data[dest] = flag(value)?.into();
        }
    }
    Ok(data)
}

fn in_game(root: Node<'_, '_>) -> Result<Value> {
    let mut data = json!({"state":u8::from(flag(field(root,"State")?)?)});
    for (source, dest) in [("WiredValue", "wired"), ("DongleValue", "wireless")] {
        if let Some(value) = opt(root, source)? {
            data[dest] = value.parse::<u16>()?.into();
        }
    }
    Ok(data)
}

pub(super) fn convert(p: &Product, root: Node<'_, '_>, skipped: &mut usize) -> Result<Fields> {
    ensure!(root.tag_name().namespace().is_none(), INVALID);
    let name = root.tag_name().name();
    let pair = match name {
        "Mappings" => ("mappings", mappings::rows(p, root, skipped)?),
        "Keymappings" => return keymaps(p, root, skipped),
        "DPIStages" => ("dpiStages", dpi(root)?),
        "GamingMode" => ("gamingMode", gaming(root)?),
        "PollingRate" => ("pollingRate", number(root, "Value")?.into()),
        "HighSpeedPollingRate" => ("pollingRateWireless", number(root, "Value")?.into()),
        "InGamePollingRate" => ("inGamePollingRate", in_game(root)?),
        "ScrollWheel" => {
            let mode = field(root, "Mode")?;
            ensure!(matches!(mode, "FreeSpin" | "Tactile"), INVALID);
            (
                "scrollWheel",
                json!({"scrollMode":mode,
                "accelerationEnabled":flag(field(root,"ScrollAcceleration")?)?,
                "smartReelEnabled":flag(field(root,"ScrollSmartReel")?)?}),
            )
        }
        "ModTap" => ("modTap", flag(field(root, "State")?)?.into()),
        "MouseRotation" => (
            "rotation",
            json!({"isEnabled":flag(field(root,"State")?)?,
            "value":field(root,"Value")?.parse::<i16>()?}),
        ),
        "SensorAcceleration" => ("dynamicSensitivity", dynamic(root)?),
        "PWM" => ("ports", ports(root)?),
        "KillSwitch" => {
            let mut pairs = Vec::new();
            for row in section(root, "PairedKeys")?
                .children()
                .filter(Node::is_element)
            {
                ensure!(row.has_tag_name("PairedKey") && pairs.len() < 32, INVALID);
                pairs.push(json!({"id":pairs.len()+1,"key1":mappings::key_input(p,section(row,"FirstKey")?)?,
                    "key2":mappings::key_input(p,section(row,"SecondKey")?)?}));
            }
            ensure!(!pairs.is_empty(), INVALID);
            (
                "snapTap",
                json!({"isEnabled":flag(field(root,"State")?)?,"keyList":pairs}),
            )
        }
        "LedBrightness"
        | "ChargingLedBrightness"
        | "LedPowerSettings"
        | "LightingEffects"
        | "BasicLightingEffects"
        | "PreventChromaSDKControl"
        | "ChargingForceChromaControl"
        | "SmartDimming"
        | "SystemLedPowerSettings"
        | "SystemLighting"
        | "LedState" => return lighting::convert(p.pid, name, root),
        _ => return audio::convert(name, root),
    };
    Ok(vec![pair])
}
