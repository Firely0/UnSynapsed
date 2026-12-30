//! Keep switch response separate from the mapped output. A default key can
//! have an explicit press depth without having a custom assignment.
use super::*;
use crate::catalog::onboard::actuation::{
    self as switches, Key, MIN_RELEASE, Rapid, TENTH, Tuning,
    priority::{FEATURES, Feature, Row, Rule},
};

fn depth(p: &Product, data: &Value) -> Result<(u8, Option<u16>)> {
    let item = |n: usize| {
        data.get(n)
            .or_else(|| data.get(n.to_string()))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.)
            .context("Invalid actuation distance")
    };
    let make = item(0)?;
    let release = item(1)?;
    let old = switches::legacy(p.pid);
    let n = if old && !((1.5..=3.6).contains(&make) && release <= make) {
        // Analog V1 profiles store travel above a 1.5 mm offset as a
        // byte, even for shallow presses (including default 4 / 12).
        ensure!(
            make <= 255. && make.fract() == 0. && release.fract() == 0. && release <= make.max(12.),
            "Out-of-range press depth"
        );
        return Ok((
            crate::game_keys::depth::stages::tenths(p.model, make as u16),
            None,
        ));
    } else if (0.1..=4.).contains(&make) && (make * 10. - (make * 10.).round()).abs() < 0.00001 {
        make * 10.
    } else if !old && (f64::from(TENTH)..=65535.).contains(&make) {
        make / f64::from(TENTH)
    } else {
        bail!("Unknown actuation unit")
    };
    let point = n.round() as u8;
    ensure!(
        ((if old { 15 } else { 1 })..=switches::maximum(p.model)).contains(&point)
            && release <= make,
        "Out-of-range press depth"
    );
    let independent = if old || make <= 4. || make == release {
        None
    } else {
        ensure!(
            release.fract() == 0. && release >= f64::from(MIN_RELEASE),
            "Invalid break distance"
        );
        let normal = (u16::from(point) * TENTH)
            .saturating_sub(TENTH)
            .max(MIN_RELEASE);
        (release as u16 != normal).then_some((release as u16).min(u16::from(point) * TENTH))
    };
    Ok((point, independent))
}
fn at(p: &Product, name: &str) -> Result<u8> {
    p.layout()
        .buttons
        .iter()
        .find(|b| b.input == name)
        .and_then(|b| switches::address(p, b))
        .context("Unknown physical switch")
}
fn custom_game(p: &Product, data: &Value) -> Result<switches::gaming::Combos> {
    use switches::gaming::{Combo, Filter};
    let rows = data.as_array().context("Missing game mode combinations")?;
    ensure!(rows.len() == 3, "Incomplete game mode combinations");
    let parse = |key: &Value| -> Result<u8> {
        if let Some(n) = key.as_u64() {
            return Ok(n.try_into()?);
        }
        let s = key.as_str().context("Unknown combination key")?;
        s.parse::<u8>().or_else(|_| at(p, s))
    };
    let mut choices = [None; 3];
    for (i, entry) in rows.iter().enumerate() {
        if !entry["enabled"]
            .as_bool()
            .context("Missing combination state")?
        {
            continue;
        }
        let first = parse(&entry["key1"])?;
        let count = entry
            .get("keyNum")
            .map(|n| n.as_u64().context("Unknown game mode key count"))
            .transpose()?
            .unwrap_or_else(|| {
                if entry["key2"].is_null() || entry["key2"] == 0 || entry["key2"] == "" {
                    1
                } else {
                    2
                }
            });
        ensure!(count == 1 || count == 2, "Invalid combination");
        choices[i] = Some(Combo {
            first,
            second: if count == 2 {
                Some(parse(&entry["key2"])?)
            } else {
                None
            },
        });
    }
    let keys = p
        .layout()
        .buttons
        .iter()
        .filter_map(|b| Some((switches::address(p, b)?, b.id.as_str())))
        .collect();
    Filter {
        combos: Some(choices),
        ..Default::default()
    }
    .validate(p.pid, &keys)?;
    Ok(choices)
}
fn rule(p: &Product, kind: Feature, value: &Value) -> Result<Rule> {
    let enabled = value["isEnabled"]
        .as_bool()
        .context("Missing activation state")?;
    let row = |item: &Value| -> Result<Row> {
        let key = |field: &str| item[field].as_str().context("Missing switch");
        Ok(match kind {
            Feature::Tap => Row {
                first: at(p, key("key1")?)?,
                second: at(p, key("key2")?)?,
                mode: match item.get("mode").map(Value::as_str) {
                    None | Some(Some("LAST_INPUT")) => 0,
                    Some(Some("PRIO_LEFT")) => 1,
                    Some(Some("PRIO_RIGHT")) => 2,
                    Some(Some("NEUTRAL")) => 3,
                    Some(Some("COMPARE_LEVEL")) => 4,
                    _ => bail!("Unknown Snap Tap priority"),
                },
            },
            Feature::Flex => Row {
                first: at(p, key("keyMapMake")?)?,
                second: keyboard_usage(key("keyMapBreak")?)?,
                mode: 0,
            },
            Feature::Dual => Row {
                first: at(p, item.as_str().context("Missing priority key")?)?,
                ..Default::default()
            },
        })
    };
    let rows = if kind == Feature::Dual {
        &value["keys"]
    } else {
        &value["keyList"]
    };
    let entries = match rows {
        Value::Array(list) => list.iter().map(row).collect::<Result<Vec<_>>>()?,
        Value::Object(fields) if kind == Feature::Dual => {
            fields.values().map(row).collect::<Result<Vec<_>>>()?
        }
        _ => bail!("Missing priority key table"),
    };
    let result = Rule {
        enabled,
        rows: entries,
    };
    let keys = p
        .layout()
        .buttons
        .iter()
        .filter_map(|b| Some((switches::address(p, b)?, b.id.as_str())))
        .collect();
    result.validate(kind, p.pid, &keys)?;
    Ok(result)
}
fn interruption(p: &Product, data: &Value) -> Result<switches::behavior::Interrupt> {
    let enabled = data["isEnabled"]
        .as_bool()
        .context("Missing interruption flag")?;
    let names: Vec<&Value> = match &data["interrupts"] {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o.values().collect(),
        Value::Null if data["interruptionKey"] == "any" || !enabled => Vec::new(),
        _ => bail!("Missing interruption keys"),
    };
    let any = names.len() == 1 && names[0] == "KEY_ANY";
    let dedicated = match data.get("interruptionKey").map(Value::as_str) {
        // The reference editor keeps the previous dedicated list when
        // switching to Any. The active choice takes precedence.
        Some(Some("any")) => false,
        Some(Some("dedicated")) if !any => true,
        None => !any,
        _ => bail!("Unknown interruption mode"),
    };
    let mut keys = Vec::new();
    if dedicated {
        for name in names {
            keys.push(at(p, name.as_str().context("Invalid interruption key")?)?);
        }
    }
    let result = switches::behavior::Interrupt {
        enabled,
        dedicated,
        keys,
    };
    if crate::game_keys::interrupt::supported(p.pid) {
        crate::game_keys::interrupt::validate(p, &result)?;
    } else {
        result.validate(
            p.pid,
            &p.layout()
                .buttons
                .iter()
                .filter_map(|b| Some((switches::address(p, b)?, b.id.as_str())))
                .collect(),
        )?;
    }
    Ok(result)
}
fn trigger(row: &Value) -> Result<Rapid> {
    let sensitivity = |name: &str| {
        row[name]
            .as_u64()
            .filter(|n| (1..=10).contains(n))
            .map(|v| v as u8)
            .context("Invalid trigger distance")
    };
    Ok(Rapid {
        enabled: row["continuous"]
            .as_bool()
            .context("Missing trigger state")?,
        up: sensitivity("breakSensitivity")?,
        down: sensitivity("makeSensitivity")?,
    })
}
fn switch(p: &Product, row: &Value) -> Result<Key> {
    let mut result = Key::default();
    if let Some(v) = row.get("actuationPoint") {
        let (point, release) = depth(p, v)?;
        result.point = Some(point);
        result.release = release;
    }
    if let Some(rapid) = row.get("rapidTrigger").filter(|v| !v.is_null()) {
        ensure!(switches::rapid(p.pid), "No onboard trigger table");
        result.rapid = Some(trigger(rapid)?);
    }
    Ok(result)
}
impl Settings {
    pub(in crate::synapse::profiles) fn switches(
        &mut self,
        p: &Product,
        d: &Value,
        map: Option<&Value>,
    ) -> bool {
        if !switches::configurable(p.pid) {
            return false;
        }
        let mut desired = Tuning::default();
        if switches::modtap::available(p.pid) {
            desired.modtap = d["modTap"].as_bool();
        }
        let g = &d["gamingMode"];
        if switches::gaming::available(p.pid) {
            desired.gaming.tab = g["isAltTabDisabled"].as_bool();
            desired.gaming.f4 = g["isAltF4Disabled"].as_bool();
            desired.gaming.space = g["isAltSpaceDisabled"]
                .as_bool()
                .filter(|_| switches::gaming::space(p.pid));
        }
        if switches::gaming::custom(p.pid)
            && let Some(rows) = g
                .pointer("/customGameMode/payload/combos")
                .or_else(|| g.pointer("/customGameMode/combos"))
        {
            match custom_game(p, rows) {
                Ok(choices) => desired.gaming.combos = Some(choices),
                Err(_) => self.skipped += 1,
            }
        }
        if switches::behavior::zones(p.pid)
            && let Some(data) = d.pointer("/bottomDeadzone/value")
        {
            desired.dead_zone = data.as_str().and_then(switches::behavior::Zone::parse);
            if desired.dead_zone.is_none() {
                self.skipped += 1;
            }
        }
        if crate::game_keys::interrupt::supported(p.pid)
            && let Some(data) = d.get("interruptKey")
            && interruption(p, data)
                .and_then(|rule| crate::game_keys::interrupt::save(p, &mut self.local, rule))
                .is_err()
        {
            self.skipped += 1;
        }
        if switches::behavior::interrupts(p.pid)
            && let Some(data) = d.get("interruptKey")
        {
            match interruption(p, data) {
                Ok(rule) => desired.interruption = Some(rule),
                Err(_) => self.skipped += 1,
            }
        }
        if switches::supported(p.pid)
            && let Some(data) = d.get("actuationPoint")
        {
            match depth(p, data) {
                Ok((point, release)) => {
                    for key in p
                        .layout()
                        .buttons
                        .iter()
                        .filter(|k| switches::address(p, k).is_some())
                    {
                        desired.keys.insert(
                            key.id.clone(),
                            Key {
                                point: Some(point),
                                release,
                                rapid: None,
                            },
                        );
                    }
                }
                Err(_) => self.skipped += 1,
            }
        }
        if switches::rapid(p.pid) {
            desired.continuous = d["continuousRapidTrigger"].as_bool();
        }
        for (kind, field) in
            FEATURES
                .into_iter()
                .zip(["snapTap", "singleKeySnapTap", "dualKeypressPriority"])
        {
            if kind.available(p.pid)
                && let Some(v) = d.get(field)
            {
                match rule(p, kind, v) {
                    Ok(r) => {
                        desired.priority.insert(kind, r);
                    }
                    Err(_) => self.skipped += 1,
                }
            }
        }
        let mut custom = false;
        for (index, source) in std::iter::once(d).chain(map).enumerate() {
            if !switches::supported(p.pid) {
                break;
            }
            let mut overrides = BTreeMap::new();
            for item in source["mappings"].as_array().into_iter().flatten() {
                // An independent pair belongs to the local stage reader. Do
                // not also turn its first point into a single firmware edit,
                // even when an unsupported output made import skip the pair.
                if item["inputType"] == "AnalogInput" && catalog_action(item).is_none() {
                    continue;
                }
                let row = item["mapping"].get(0).unwrap_or(item);
                if row.get("actuationPoint").is_none() && row.get("rapidTrigger").is_none() {
                    continue;
                }
                let Some((_, id)) = input_for(p, item, None).filter(|(_, id)| at(p, id).is_ok())
                else {
                    self.skipped += 1;
                    continue;
                };
                match switch(p, row) {
                    Ok(k) if k != Key::default() => {
                        overrides
                            .entry(id)
                            .and_modify(|prior| {
                                if *prior != Some(k) {
                                    *prior = None;
                                }
                            })
                            .or_insert(Some(k));
                    }
                    Ok(_) => {}
                    Err(_) => {
                        overrides.insert(id, None);
                    }
                }
            }
            for (id, change) in overrides {
                if let Some(k) = change {
                    if index > 0 && desired.keys.get(id) != Some(&k) {
                        custom = true;
                    }
                    let dest = desired.keys.entry(id.to_string()).or_default();
                    if k.point.is_some() {
                        dest.point = k.point;
                        dest.release = k.release;
                    }
                    if k.rapid.is_some() {
                        dest.rapid = k.rapid;
                    }
                } else {
                    // Don't let a global value overwrite an ambiguous per-key edit.
                    desired.keys.remove(id);
                    self.skipped += 1;
                }
            }
        }
        if !desired.empty() {
            if desired.validate(p).is_ok() {
                desired.save(&mut self.local);
            } else {
                self.skipped += 1;
            }
        }
        custom
    }
}

impl Settings {
    pub(in crate::synapse::profiles) fn strokes(
        &mut self,
        source: crate::game_keys::depth::Mappings,
    ) {
        source.save(&mut self.local);
    }
}
pub(in crate::synapse::profiles) fn dynamic(
    p: &Product,
    id: &str,
    data: &Value,
) -> Result<crate::game_keys::depth::Stroke> {
    use crate::game_keys::depth::{self, Stroke, Trigger};
    ensure!(
        p.layout()
            .buttons
            .iter()
            .any(|b| b.id == id && depth::available(p, b)),
        "Unknown dynamic switch"
    );
    let mut result = Stroke::new(p.model);
    for (value, name) in result.levels.iter_mut().zip([
        "actuationDownPressTopValue",
        "actuationDownPressBottomValue",
        "actuationUpPressBottomValue",
        "actuationUpPressTopValue",
    ]) {
        let raw = data[name].as_u64().context("Missing trigger distance")?;
        ensure!((1..=65535).contains(&raw), "Invalid trigger distance");
        *value = ((raw + u64::from(TENTH / 2)) / u64::from(TENTH)).try_into()?;
    }
    for (i, row) in result.rows.iter_mut().enumerate() {
        let name = format!("key{}", i + 1);
        let v = &data[&name];
        if v.is_null() {
            continue;
        }
        for (point, name) in row.points.iter_mut().zip([
            "actuationDownTopState",
            "actuationDownBottomState",
            "actuationUpBottomState",
            "actuationUpTopState",
        ]) {
            *point = match &v["triggers"][name] {
                Value::Null => Trigger::None,
                s if s == "NONE" => Trigger::None,
                s if s == "ONCE" => Trigger::Tap,
                s if s == "CONTINUOUS" => Trigger::Hold,
                _ => bail!("Unknown trigger type"),
            };
        }
        let k = &v["keyboardGroup"];
        if (k["key"].is_null() || k["key"] == "") && row.points == [Trigger::None; 4] {
            continue;
        }
        let decoded = actions::shortcut(k)?;
        row.mods = decoded.mods;
        row.key = decoded.value.try_into()?;
    }
    result.validate(p.model)?;
    Ok(result)
}
