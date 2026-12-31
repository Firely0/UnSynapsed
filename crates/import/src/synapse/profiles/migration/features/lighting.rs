//! Lighting preferences only. A linked Studio project is reviewed separately.
use super::*;

fn color(row: Node<'_, '_>) -> Result<Value> {
    if opt(row, "IsBlank")?.map(flag).transpose()?.unwrap_or(false) {
        return Ok("no-color".into());
    }
    // The XML writer can omit a zero channel. Blank colors are distinct.
    let mut rgb = [0u8; 3];
    let mut present = false;
    for (v, key) in rgb.iter_mut().zip(["Red", "Green", "Blue"]) {
        if let Some(raw) = opt(row, key)? {
            *v = raw.parse()?;
            present = true;
        }
    }
    ensure!(present, INVALID);
    let [r, g, b] = rgb;
    Ok(format!("#{r:02x}{g:02x}{b:02x}").into())
}

fn wave(pid: u16, direction: &str) -> Result<u8> {
    match (pid, direction) {
        (781, "clock") => Ok(8),
        (781, "anticlock") => Ok(7),
        (781, "up") => Ok(3),
        (781, "down") => Ok(4),
        (778, "outward") => Ok(5),
        (778, "inward") => Ok(6),
        (_, "up" | "clock" | "out" | "left") => Ok(if pid == 780 { 2 } else { 1 }),
        (_, "down" | "anticlock" | "in" | "right") => Ok(if pid == 780 { 1 } else { 2 }),
        _ => bail!(INVALID),
    }
}

fn effect(pid: u16, row: Node<'_, '_>, basic: bool) -> Result<Value> {
    let name = field(row, "Effect")?;
    let id = match name {
        "static" => 1,
        "breathing" => 2,
        "spectrum" | "spectrumcycling" => 3,
        "wave" => 4,
        "reactive" => 5,
        "ripple" => 6,
        "starlight" => 7,
        "fire" => 8,
        "audiometer" => 12,
        "colorwheel" => 13,
        "batterylevel" => 14,
        _ => bail!(INVALID),
    };
    ensure!(!basic || id <= 3, INVALID);
    let mut params = json!({});
    match id {
        1 | 2 | 5 | 6 | 7 => {
            let list = section(row, "Colors")?;
            let colors = list
                .children()
                .filter(Node::is_element)
                .take(3)
                .collect::<Vec<_>>();
            ensure!(
                colors.iter().all(|n| n.has_tag_name("RzColor")) && (1..=2).contains(&colors.len()),
                INVALID
            );
            params["color1"] = color(colors[0])?;
            if matches!(id, 2 | 7) {
                params["color2"] = colors
                    .get(1)
                    .copied()
                    .map(color)
                    .transpose()?
                    .unwrap_or_else(|| "no-color".into());
                params["isRandom"] = opt(row, "RandomColor")?
                    .map(flag)
                    .transpose()?
                    .unwrap_or(false)
                    .into();
            } else {
                ensure!(colors.len() == 1 && params["color1"] != "no-color", INVALID);
            }
            if matches!(id, 5 | 7) {
                params["duration"] = match field(row, "Duration")? {
                    "short" => 1,
                    "medium" => 2,
                    "long" => 3,
                    _ => bail!(INVALID),
                }
                .into();
            }
        }
        4 => {
            params["direction"] = wave(pid, field(row, "Direction")?)?.into();
            if let Some(speed) = opt(row, "Speed")? {
                params["speed"] = match speed {
                    "1" => 1,
                    "3" => 2,
                    "5" => 3,
                    _ => bail!(INVALID),
                }
                .into();
            }
        }
        12 => {
            let boost = field(row, "BoostLevel")?.parse::<f64>()?;
            ensure!(boost.is_finite(), INVALID);
            params["colorBoost"] = boost.into();
        }
        13 => {
            params["direction"] = match field(row, "Direction")? {
                "clock" => 1,
                "anticlock" => 2,
                _ => bail!(INVALID),
            }
            .into()
        }
        _ => {}
    }
    Ok(json!({"selectedEffectId":id,"selectedEffectSetting":params}))
}

fn power(root: Node<'_, '_>) -> Result<Value> {
    let mut data = json!({"isDisplayOn":flag(field(root,"DisplayState")?)?,
        "isIdleEnabled":flag(field(root,"IdleState")?)?});
    if let Some(seconds) = opt(root, "IdleStateValue")? {
        let seconds = seconds.parse::<u32>()?;
        ensure!(seconds.is_multiple_of(60), INVALID);
        data["idleMinutes"] = (seconds / 60).into();
    }
    if let Some(v) = opt(root, "AutoPowerOffState")? {
        data["isShutdown"] = flag(v)?.into();
    }
    Ok(data)
}

fn system_power(root: Node<'_, '_>) -> Result<Value> {
    let mut data = json!({"isTwoMode":flag(field(root,"IsLinked")?)?});
    for (mode, settings, low) in [
        (
            "battery",
            "OnBatteryLedPowerSettings",
            "TurnOffOnBatteryLevel",
        ),
        (
            "plugged",
            "PluggedInLedPowerSettings",
            "TurnOffPluggedInLevel",
        ),
        (
            "twoMode",
            "LinkStateLedPowerSettings",
            "TurnOffLinkStateLevel",
        ),
    ] {
        if let Some(child) = one(root, settings)? {
            data[mode] = power(section(child, "LedPowerSettings")?)?;
        }
        if let Some(child) = one(root, low)? {
            data[mode]["isLowBatteryPercent"] = flag(field(child, "State")?)?.into();
            data[mode]["lowBatteryPercent"] = number(child, "Percentage")?.into();
        }
    }
    Ok(data)
}

fn system_light(root: Node<'_, '_>) -> Result<Fields> {
    let mut brightness = json!({"isTwoMode":flag(field(root,"IsLinked")?)?});
    let mut logo = json!({});
    for (mode, child) in [
        ("plugged", one(root, "PluggedInBrightness")?),
        ("battery", one(root, "OnBatteryBrightness")?),
        ("twoMode", Some(root)),
    ] {
        let Some(row) = child else {
            continue;
        };
        if let Some(value) = opt(row, "Brightness")? {
            brightness[mode]["value"] = value.parse::<u16>()?.into();
        }
        if let Some(value) = opt(row, "IsOn")? {
            brightness[mode]["isEnabled"] = flag(value)?.into();
        }
        if let Some(effect) = opt(row, "LogoEffect")? {
            logo[mode]["effectId"] = match effect {
                "off" => 0,
                "static" => 1,
                "breathing" => 2,
                _ => bail!(INVALID),
            }
            .into();
        }
    }
    let mut fields = vec![("brightness", brightness)];
    if logo != json!({}) {
        fields.push(("logoLighting", logo));
    }
    Ok(fields)
}

pub(super) fn convert(pid: u16, name: &str, root: Node<'_, '_>) -> Result<Fields> {
    let pair = match name {
        "LedBrightness" | "ChargingLedBrightness" => {
            let key = if name == "LedBrightness" {
                "brightness"
            } else {
                "chargingBrightness"
            };
            (
                key,
                json!({"isEnabled":flag(field(root,"State")?)?,"value":number(root,"Brightness")?}),
            )
        }
        "LedPowerSettings" => ("switchOffLighting", power(root)?),
        "SystemLedPowerSettings" => ("switchOffLighting", system_power(root)?),
        "SystemLighting" => return system_light(root),
        "LightingEffects" => ("quickEffects", effect(pid, root, false)?),
        "BasicLightingEffects" => (
            "quickEffects",
            effect(
                pid,
                section(section(root, "Effects")?, "BasicLightingEffect")?,
                true,
            )?,
        ),
        "SmartDimming" => {
            let value = match field(root, "SmartDimmingLevel")? {
                "Half" => 50,
                "Quarter" => 25,
                "Off" => 0,
                _ => bail!(INVALID),
            };
            (
                "smartDimming",
                json!({"isEnabled":flag(field(root,"State")?)?,"value":value}),
            )
        }
        "PreventChromaSDKControl" => (
            "preventChromaConnectLighting",
            flag(field(root, "State")?)?.into(),
        ),
        "ChargingForceChromaControl" => ("forceChromaCtrl", flag(field(root, "Enabled")?)?.into()),
        "LedState" => (
            "logoBrightness",
            json!({"isEnabled":flag(field(root,"State")?)?}),
        ),
        _ => bail!(INVALID),
    };
    Ok(vec![pair])
}
