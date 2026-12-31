//! Imported fan profiles are recipes only. A local profile switch never
//! claims a fan port or a system temperature reader.
use super::*;
use crate::catalog::vent::{self, CORE, Curve, Mode, PAD, PWM, Plans, Program, Source};

impl Settings {
    pub(super) fn fan_plans(&mut self, d: &Value) {
        if self.model == crate::catalog::hanbo::PID {
            return self.cooler(d);
        }
        let pid = self.model;
        let mut s = Plans::default();
        if pid == PWM {
            let Some(list) = d["ports"].as_array() else {
                return;
            };
            let config = &d["portsConfig"];
            s.linked = config["isPortLinked"] == true;
            s.selected = number(&config["currentActivePort"])
                .and_then(|v| v.checked_sub(25))
                .filter(|n| vent::ports(pid).contains(n));
            for port in vent::ports(pid) {
                let mut entries = list.iter().filter(|e| e["id"] == port + 25);
                let Some(v) = entries.next() else { continue };
                if entries.next().is_some() {
                    self.skipped += 1;
                    continue;
                }
                if let Some(name) = v["name"].as_str().map(str::trim).filter(|x| {
                    !x.is_empty() && x.chars().count() <= 40 && !x.chars().any(char::is_control)
                }) {
                    s.names.insert(port, name.into());
                }
                if let Some(p) =
                    pwm(&v["thermal"], &mut self.skipped).filter(|p| p.validate(pid).is_ok())
                {
                    s.channels.insert(port, p);
                } else {
                    self.skipped += 1
                }
            }
            if s.channels.is_empty() {
                // Port labels do not grant a linked edit over eight fans.
                s.linked = false;
            }
        } else {
            let result = match pid {
                PAD if d["fanController"].is_object() => {
                    let v = &d["fanController"];
                    s.show_rpm = v["showInRPM"] == true;
                    pad(v, &mut self.skipped)
                }
                CORE if d["fiverFanController"].is_object() => {
                    s.show_rpm = true;
                    core(&d["fiverFanController"])
                }
                _ => return,
            };
            let Some(p) = result else {
                self.skipped += 1;
                return;
            };
            s.channels.insert(1, p);
        }
        if s.validate_saved(pid).is_ok() {
            self.local
                .insert(vent::key(pid), Preference::Fans(Box::new(s)));
        } else if !s.channels.is_empty() {
            self.skipped += 1;
        }
    }

    pub(in crate::synapse::profiles) fn fan_notes(&self, name: &str, notes: &mut Vec<String>) {
        if !matches!(self.model, PAD | PWM) {
            return;
        }
        let Some(Preference::Fans(s)) = self.local.get(&vent::key(self.model)) else {
            return;
        };
        for (&port, label) in &s.names {
            if !s.channels.contains_key(&port) {
                notes.push(format!(
                    "{name} · Fan {port} · {label} · Name only. No usable fan plan."
                ));
            }
        }
        if self.model == PAD
            && let Some(p) = s.channels.get(&1)
        {
            for (key, missing) in ["low", "mid", "high"].into_iter().zip(p.unset) {
                if missing {
                    notes.push(format!("{name} · Missing fixed fan speed · fixed.{key}"));
                }
            }
        }
    }
}
fn number(v: &Value) -> Option<u8> {
    v.as_u64()?.try_into().ok()
}
fn points(p: &mut Program, source: Source, index: u8, points: &Value) -> Option<()> {
    if points.is_null() {
        return Some(());
    }
    let rows = points.as_array()?;
    if !(2..=16).contains(&rows.len()) {
        return None;
    }
    let values = rows
        .iter()
        .map(|r| {
            let t = number(&r["temperature"])?;
            let speed = r["fanSpeedValue"].as_u64()?.try_into().ok()?;
            Some((t, speed))
        })
        .collect::<Option<Vec<_>>>()?;
    p.curves.push(Curve {
        source,
        index,
        points: values,
    });
    Some(())
}
// Curves are independent. Reject a bad inactive preset without losing a
// valid selected mode, or accidentally substituting a built-in curve.
fn add_curve(
    p: &mut Program,
    pid: u16,
    source: Source,
    index: u8,
    rows: &Value,
    skipped: &mut usize,
) {
    if rows.is_null() {
        return;
    }
    let before = p.curves.len();
    if points(p, source, index, rows).is_none() || p.validate_saved(pid).is_err() {
        p.curves.truncate(before);
        *skipped += 1;
    }
}
fn pwm(v: &Value, skipped: &mut usize) -> Option<Program> {
    let c = &v["activeThermalIndicator"];
    if c["isEnabled"] != true {
        return None;
    }
    let mut p = Program::default_for(PWM);
    match c["modeSelected"].as_str()? {
        "MANUAL" => p.mode = Mode::Fixed,
        "ADVANCED" => p.mode = Mode::Curve,
        "QUIET" => p.index = 0,
        "NORMAL" => p.index = 1,
        "PERFORMANCE" => p.index = 2,
        _ => return None,
    }
    if !v["fanSpeedValue"].is_null() || p.mode == Mode::Fixed {
        match number(&v["fanSpeedValue"]).filter(|v| (20..=100).contains(v)) {
            Some(value) => p.levels[0] = u16::from(value),
            None if p.mode == Mode::Fixed => return None,
            None => *skipped += 1,
        }
    }
    add_curve(&mut p, PWM, Source::Cpu, 0, &v["advancedSetting"], skipped);
    if p.mode == Mode::Curve && p.curves.is_empty() {
        return None;
    }
    Some(p)
}
fn pad(v: &Value, skipped: &mut usize) -> Option<Program> {
    let mut p = Program::default_for(PAD);
    p.mode = if v["isEnabled"] == false {
        Mode::Off
    } else {
        match number(&v["activeMode"])? {
            1 => Mode::Fixed,
            2 => Mode::Curve,
            _ => return None,
        }
    };
    let f = &v["fixed"];
    match number(&f["active"]).filter(|v| *v < 3) {
        Some(i) => p.fixed = i,
        None if p.mode == Mode::Fixed => return None,
        None if !f.is_null() => *skipped += 1,
        None => (),
    }
    for (i, key) in ["low", "mid", "high"].into_iter().enumerate() {
        if let Some(value) = f[key]
            .as_u64()
            .filter(|n| (500..=2700).contains(n) && n % 50 == 0)
        {
            p.levels[i] = value as u16;
        } else {
            p.levels[i] = 0;
            p.unset[i] = true;
            if !f.is_null() {
                *skipped += 1;
            }
        }
    }
    let smart = &v["smart"];
    if !smart.is_null() {
        let source = match smart["activeObject"].as_str() {
            Some("cpu") => Some(Source::Cpu),
            Some("gpu") => Some(Source::Gpu),
            Some("cpu_gpu") => Some(Source::Both),
            _ => None,
        };
        let active = number(&smart["active"]).filter(|v| (3..=5).contains(v));
        if let (Some(source), Some(active)) = (source, active) {
            p.source = source;
            p.index = active - 3;
        } else if p.mode == Mode::Curve {
            return None;
        } else {
            *skipped += 1;
        }
        for (key, sensor) in [
            ("cpu", Source::Cpu),
            ("gpu", Source::Gpu),
            ("cpu_gpu", Source::Both),
        ] {
            for (index, mode) in ["quiet", "balanced", "performance"].iter().enumerate() {
                add_curve(
                    &mut p,
                    PAD,
                    sensor,
                    index as u8,
                    &smart[key][*mode],
                    skipped,
                );
            }
        }
    }
    if p.mode == Mode::Curve
        && !p
            .curves
            .iter()
            .any(|c| c.source == p.source && c.index == p.index)
    {
        return None;
    }
    if p.mode == Mode::Fixed && p.unset.iter().all(|missing| *missing) && p.curves.is_empty() {
        return None;
    }
    Some(p)
}
fn core(v: &Value) -> Option<Program> {
    let mut p = Program::default_for(CORE);
    p.mode = match v["fanMode"].as_str()? {
        "Auto" => Mode::Auto,
        "Manual" => Mode::Curve,
        _ => return None,
    };
    let index = |s: &Value| match s.as_str()? {
        "quiet" => Some(0),
        "balanced" => Some(1),
        "performance" => Some(2),
        _ => None,
    };
    p.index = index(&v["activeManualPreset"])?;
    for item in v["manualPresets"].as_array()? {
        let i = index(&item["mode"])?;
        let t = &item["smartFanCurve"];
        if p.index == i {
            p.source = match t["activeTemperatureMode"].as_str()? {
                "gpu" => Source::Gpu,
                "chassis" => Source::Chassis,
                _ => return None,
            };
        }
        points(&mut p, Source::Gpu, i, &t["gpu"])?;
        points(&mut p, Source::Chassis, i, &t["chassis"])?;
    }
    if p.mode == Mode::Curve
        && !p
            .curves
            .iter()
            .any(|c| c.source == p.source && c.index == p.index)
    {
        return None;
    }
    Some(p)
}

impl Settings {
    fn cooler(&mut self, d: &Value) {
        use crate::catalog::hanbo::{Mode, PID, Part, Setting as Cooler};
        let rows = d["ports"].as_array().map_or(&[][..], Vec::as_slice);
        let lookup = |n: u8| {
            let mut iter = rows.iter().filter(|e| e["id"] == n);
            let first = iter.next()?;
            iter.next().is_none().then_some(first)
        };
        let brightness = || {
            let level = |x: &Value| number(&x["value"]).filter(|v| *v <= 100);
            let global = &d["brightness"];
            if global["isEnabled"] == false {
                return Some((0, 0));
            }
            if global["isGlobalBrightness"] == true {
                let n = level(global)?;
                Some((n, n))
            } else {
                Some((
                    level(&lookup(2)?["brightness"])?,
                    level(&lookup(1)?["brightness"])?,
                ))
            }
        };
        if let Some((x, y)) = brightness() {
            self.connections.entry(PID).or_default().insert(
                Control::CoolingLights.label().into(),
                Setting::CoolingLights(x, y),
            );
        } else if d["brightness"].is_object() {
            self.skipped += 1
        }
        for (id, part) in [(1, Part::Fan), (2, Part::Pump)] {
            let Some(thermal) = lookup(id).and_then(|p| p.get("thermal")) else {
                continue;
            };
            let mode = || {
                let label = thermal["activeThermalIndicator"]["modeSelected"].as_str()?;
                let choice = Mode::ALL
                    .into_iter()
                    .find(|m| m.label().eq_ignore_ascii_case(label))?;
                let mut s = Cooler::new(part, choice);
                if choice == Mode::Advanced {
                    let data = thermal["advancedSetting"].as_array()?;
                    if data.len() != part.count() {
                        return None;
                    }
                    for (n, v) in s.curve.iter_mut().zip(data) {
                        *n = number(v)?;
                    }
                }
                s.valid(part).then_some(s)
            };
            if let Some(v) = mode() {
                self.connections
                    .entry(PID)
                    .or_default()
                    .insert(Control::Cooler(part).label().into(), Setting::Cooler(v));
            } else {
                self.skipped += 1
            }
        }
    }
}
#[cfg(test)]
#[test]
fn cooler_import_preserves_the_correct_port_order_and_skips_malformed_curves() {
    use crate::catalog::hanbo::{Mode, PID, Part, Setting as Cooler};
    use serde_json::json;
    let mut d = json!({"brightness":{"isEnabled":true,"isGlobalBrightness":false},
  "ports":[{"id":1,"brightness":{"value":32},"thermal":{"activeThermalIndicator":{"modeSelected":"PERFORMANCE"}}},
  {"id":2,"brightness":{"value":72},"thermal":{"activeThermalIndicator":{"modeSelected":"ADVANCED"},"advancedSetting":[20,40,60,80,100]}},
  {"id":4,"quickEffects":{"selectedEffectId":3}}]});
    let get = |d: &Value| Settings::read(&PRODUCTS[&PID], d);
    let settings = get(&d);
    let map = &settings.connections[&PID];
    assert_eq!(
        map[Control::CoolingLights.label()],
        Setting::CoolingLights(72, 32)
    );
    assert_eq!(
        map["Pump"],
        Setting::Cooler(Cooler::new(Part::Pump, Mode::Advanced))
    );
    assert_eq!(
        map["Fan"],
        Setting::Cooler(Cooler::new(Part::Fan, Mode::Performance))
    );
    for (k, &v) in map {
        assert!(crate::catalog::saved::accepts(PID, k, v));
    }
    d["ports"][1]["thermal"]["advancedSetting"] = json!([20, 30, 40, 50, 60, 80, 100]);
    d["brightness"]["isGlobalBrightness"] = json!(true);
    d["brightness"]["value"] = json!(11);
    let result = get(&d);
    assert!(!result.connections[&PID].contains_key("Pump"));
    assert_eq!(
        result.connections[&PID][Control::CoolingLights.label()],
        Setting::CoolingLights(11, 11)
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn get(pid: u16, d: Value) -> Plans {
        assert!(supported(&PRODUCTS[&pid]));
        let s = Settings::read(&PRODUCTS[&pid], &d);
        let Preference::Fans(bank) = &s.local[&vent::key(pid)] else {
            panic!()
        };
        (**bank).clone()
    }
    #[test]
    fn sparse_pad_levels_do_not_replace_or_erase_valid_presets() {
        let curve = json!([{"temperature":27,"fanSpeedValue":1250},{"temperature":83,"fanSpeedValue":2350}]);
        let mut d = json!({"fanController":{"activeMode":2,"isEnabled":true,
            "smart":{"active":4,"activeObject":"gpu","gpu":{"balanced":curve,"quiet":[{}]},
            "cpu":{"performance":[{"temperature":62,"fanSpeedValue":1500},{"temperature":60,"fanSpeedValue":2300}]}}}});
        for fixed in [
            Value::Null,
            json!({"active":0}),
            json!({"active":1,"low":400,"mid":0,"high":2850}),
            json!({"active":2,"low":"not a number","mid":1222}),
        ] {
            d["fanController"]["fixed"] = fixed;
            let plan = get(PAD, d.clone());
            plan.validate(PAD).unwrap();
            let p = &plan.channels[&1];
            assert_eq!(p.mode, Mode::Curve);
            assert_eq!(p.levels, [0; 3]);
            assert_eq!(p.unset, [true; 3]);
            assert_eq!(p.curves.len(), 1);
            assert_eq!(p.points(PAD), [(27, 1250), (83, 2350)]);
        }
        d["fanController"]["activeMode"] = json!(1);
        d["fanController"]["fixed"] = json!({"active":1,"low":1350,"high":2450});
        let plan = get(PAD, d.clone());
        plan.validate_saved(PAD).unwrap();
        assert!(plan.validate(PAD).is_err());
        let p = &plan.channels[&1];
        assert_eq!(p.levels, [1350, 0, 2450]);
        assert_eq!(p.mode, Mode::Fixed);
        assert_eq!(p.fixed_speed(), None);
        assert_eq!(p.curves.len(), 1);
        let mut notes = vec![];
        Settings::read(&PRODUCTS[&PAD], &d).fan_notes("Paper", &mut notes);
        assert_eq!(notes, ["Paper · Missing fixed fan speed · fixed.mid"]);
        d["fanController"]["fixed"]["active"] = json!(2);
        let plan = get(PAD, d.clone());
        plan.validate(PAD).unwrap();
        assert_eq!(plan.channels[&1].fixed_speed(), Some(2450));
        d["fanController"]["activeMode"] = json!(2);
        d["fanController"]["smart"]["gpu"]["balanced"] = json!([]);
        let bad = Settings::read(&PRODUCTS[&PAD], &d);
        assert!(!bad.local.contains_key(&vent::key(PAD)));
        d["fanController"]["isEnabled"] = json!(false);
        let off = get(PAD, d);
        assert_eq!(off.channels[&1].mode, Mode::Off);
        off.validate(PAD).unwrap();
    }

    #[test]
    fn pwm_names_survive_missing_thermal_blocks_without_linking_or_inventing_a_channel() {
        let mut d = json!({"portsConfig":{"isPortLinked":true,"currentActivePort":28},"ports":[
            {"id":26,"name":"Intake"},
            {"id":27,"name":" Rear ","thermal":{"activeThermalIndicator":{"isEnabled":true,"modeSelected":"MANUAL"}}},
            {"id":28,"name":"Top","thermal":{"activeThermalIndicator":{"isEnabled":true,"modeSelected":"ADVANCED"},"advancedSetting":[]}},
            {"id":29,"name":"Dupe"},{"id":29,"name":"Dupe"},
            {"id":30,"name":"Control\nname"}
        ]});
        let plan = get(PWM, d.clone());
        assert_eq!(
            plan.names,
            BTreeMap::from([(1, "Intake".into()), (2, "Rear".into()), (3, "Top".into())])
        );
        assert!(!plan.linked && plan.channels.is_empty());
        assert_eq!(plan.selected, Some(3));
        assert!(plan.validate(PWM).is_err());
        let mut notes = vec![];
        Settings::read(&PRODUCTS[&PWM], &d).fan_notes("Slate", &mut notes);
        assert_eq!(notes.len(), 3);
        assert_eq!(
            notes[1],
            "Slate · Fan 2 · Rear · Name only. No usable fan plan."
        );
        d["ports"][1]["thermal"]["fanSpeedValue"] = json!(76);
        d["ports"][1]["thermal"]["advancedSetting"] = json!([{}]);
        let plan = get(PWM, d);
        assert_eq!(plan.channels.len(), 1);
        assert_eq!(plan.channels[&2].levels[0], 76);
        assert_eq!(plan.channels[&2].mode, Mode::Fixed);
        assert!(plan.channels[&2].curves.is_empty());
    }

    #[test]
    fn fan_profiles_keep_channel_ids_and_independent_curves() {
        let p = get(
            PWM,
            json!({"portsConfig":{"isPortLinked":true,"currentActivePort":32},"ports":[
               {"id":32,"name":"Intake","thermal":{"fanSpeedValue":45,"activeThermalIndicator":{"isEnabled":true,"modeSelected":"MANUAL"}}},
               {"id":26,"thermal":{"activeThermalIndicator":{"isEnabled":true,"modeSelected":"QUIET"}}},
               {"id":27,"thermal":{"activeThermalIndicator":{"isEnabled":false,"modeSelected":"NORMAL"}}}
            ]}),
        );
        assert!(p.linked);
        assert_eq!(p.selected, Some(7));
        assert_eq!(p.channels[&7].levels[0], 45);
        assert_eq!(p.names[&7], "Intake");
        assert_eq!(p.channels.len(), 2);
        let pts = json!([{"temperature":20,"fanSpeedValue":1300},{"temperature":80,"fanSpeedValue":2400}]);
        let q = get(
            PAD,
            json!({"fanController":{"activeMode":2,"isEnabled":true,"fixed":{"active":0,"low":1250,"mid":1500,"high":2250},"smart":{"active":4,"activeObject":"cpu_gpu","cpu_gpu":{"balanced":pts}}}}),
        );
        let h = get(
            CORE,
            json!({"fiverFanController":{"fanMode":"Manual","activeManualPreset":"performance","manualPresets":[{"mode":"performance","smartFanCurve":{"activeTemperatureMode":"chassis","chassis":pts}}]}}),
        );
        assert_eq!(q.channels[&1].source, Source::Both);
        assert_eq!(q.channels[&1].levels[0], 1250);
        assert_eq!(h.channels[&1].source, Source::Chassis);
        assert_eq!(q.channels[&1].points(PAD), h.channels[&1].points(CORE));
        assert_eq!(h.channels[&1].at(CORE, 500), 1850);
    }
}
