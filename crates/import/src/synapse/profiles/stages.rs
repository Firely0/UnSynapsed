//! Preserve independent analog rows atomically. The secondary default
//! placeholder belongs to the existing single-action path in catalog_action.
use super::*;
use crate::game_keys::{
    depth::{
        self,
        stages::{self, Output, Pair, Stage},
    },
    pad::Mapping,
};

fn points(model: u16, first: &Value, second: &Value) -> Option<[[u16; 2]; 2]> {
    let read_pair = |data: &Value| {
        let read = |i: usize| {
            data.get(i)
                .or_else(|| data.get(i.to_string()))?
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.)
        };
        Some([read(0)?, read(1)?])
    };
    let a = read_pair(&first["actuationPoint"])?;
    let b = read_pair(&second["actuationPoint"])?;
    // Both stages share one unit. A raw first threshold of 3 on a byte
    // sensor would otherwise look like 3 mm next to a second threshold of 189.
    let [lo, hi] = if stages::byte_sensor(model) {
        [1.5, 3.6]
    } else {
        [0.1, 4.]
    };
    let mm = [a, b]
        .iter()
        .all(|&[press, release]| (lo..=hi).contains(&press) && (lo..=press).contains(&release));
    let convert = |n: f64| {
        if mm {
            let ticks = n * 10.;
            ((ticks - ticks.round()).abs() < 1e-6).then(|| stages::raw(model, ticks.round() as u8))
        } else {
            (n <= f64::from(u16::MAX) && n.fract() == 0.).then_some(n as u16)
        }
    };
    Some([
        [convert(a[0])?, convert(a[1])?],
        [convert(b[0])?, convert(b[1])?],
    ])
}

fn stage(
    p: &Product,
    action: &Value,
    original: Option<u8>,
    [press, release]: [u16; 2],
) -> Option<Stage> {
    if action
        .get("rapidTrigger")
        .is_some_and(|v| !v.is_null() && v["continuous"] != false)
        || action
            .get("delayInMs")
            .is_some_and(|d| !d.is_null() && d != 0)
        || action.get("isHyperShift").is_some_and(|v| v != false)
    {
        return None;
    }
    let output = match action["outputType"].as_str()? {
        "defaultGroup" => Output::Keyboard {
            key: original?,
            mods: 0,
        },
        "keyboardGroup" if action["keyboardGroup"].as_object()?.is_empty() => Output::Keyboard {
            key: original?,
            mods: 0,
        },
        "keyboardGroup" => {
            let a = actions::action(action, false).ok()?.binding;
            if a.kind != ActionKind::Shortcut {
                return None;
            }
            Output::Keyboard {
                key: a.value.try_into().ok()?,
                mods: a.mods,
            }
        }
        "controllerGroup" | "joystickGroup" => {
            Output::Button(Mapping::import(p.model, action).ok()?.target)
        }
        _ => return None,
    };
    Some(Stage {
        press,
        release,
        output,
    })
}

pub(super) fn import(
    p: &Product,
    id: &str,
    row: &Value,
    prev: &depth::Mappings,
) -> Option<depth::Action> {
    if row["inputType"] != "AnalogInput" {
        return None;
    }
    let [first, second] = row["mapping"].as_array()?.as_slice() else {
        return None;
    };
    let b = p.layout().buttons.iter().find(|b| b.id == id)?;
    let [a_points, b_points] = points(p.model, first, second)?;
    let pair = Pair {
        stages: [
            stage(p, first, Some(depth::original(p, b).ok()?), a_points)?,
            stage(p, second, None, b_points)?,
        ],
    };
    let action = depth::Action::Stages(pair);
    let mut check = prev.clone();
    check.0.insert(id.to_owned(), action.clone());
    check.validate(p).ok()?;
    Some(action)
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{convert, doc};
    use super::*;
    use crate::catalog::PRODUCTS;
    use serde_json::json;

    fn key(p: &Product) -> &crate::product::Input {
        p.layout()
            .buttons
            .iter()
            .find(|b| stages::available(p, b))
            .unwrap_or_else(|| panic!("missing analog source for {:04X}", p.pid))
    }
    fn example(p: &Product) -> Value {
        let (a, b) = if stages::byte_sensor(p.model) {
            ([4, 12], [189, 171])
        } else {
            ([19656, 256], [40954, 35920])
        };
        json!({"inputID":key(p).input,"inputType":"AnalogInput","mapping":[
            {"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_X","modifiers":["KEY_LEFT_CTRL"]},"actuationPoint":{"0":a[0],"1":a[1]}},
            {"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_Y"},"actuationPoint":b}
        ]})
    }

    #[test]
    fn two_stage_depths_use_one_unit_even_for_small_native_sensor_values() {
        for pid in [0x0244, 0x0266, 0x0282] {
            let p = &PRODUCTS[&pid];
            let parse = |first: Value, second: Value| {
                let mut row = example(p);
                row["mapping"][0]["actuationPoint"] = first;
                row["mapping"][1]["actuationPoint"] = second;
                let action = import(p, &key(p).id, &row, &depth::Mappings::default())?;
                Some(action.stages()?.stages.map(|s| [s.press, s.release]))
            };
            assert_eq!(
                parse(json!({"0":3,"1":2}), json!([189, 171])),
                Some([[3, 2], [189, 171]])
            );
            let raw = |mm| stages::raw(p.model, mm);
            assert_eq!(
                parse(json!([2, 2]), json!([3.5, 3.2])),
                Some([[raw(20), raw(20)], [raw(35), raw(32)]])
            );
            assert!(parse(json!([2.4, 2.3]), json!([189, 171])).is_none());
        }
    }

    #[test]
    fn analog_profiles_import_both_stages_at_native_precision_or_neither() -> Result<()> {
        for pid in [0x244, 0x266, 0x282, 0x2cf, 0x2eb, 0x2e6] {
            let p = &PRODUCTS[&pid];
            let input = key(p);
            let row = example(p);
            let docs = |v: &Value| {
                vec![
                    json!({"path":format!("/account/devices/{pid}/profiles/"),"common":{"itemsMap":{"id":true}}}),
                    doc(
                        &format!("/account/devices/{pid}/profiles/id"),
                        json!({"guid":"id","name":"Two stages","mappings":[v]}),
                    ),
                ]
            };
            assert!(
                import(p, &input.id, &row, &depth::Mappings::default()).is_some(),
                "failed import {pid:04X} {}",
                input.id
            );
            let (lib, report) = convert(&Library::default(), &docs(&row), &[])
                .with_context(|| format!("missing {pid:04X} {}", input.id))?;
            let profile = lib
                .products
                .get(&pid)
                .unwrap_or_else(|| panic!("{pid:04X} {report}"));
            let prefs = &profile.preferences["Two stages"];
            assert!(profile.entries["Two stages"][0].is_empty());
            assert!(
                crate::catalog::onboard::actuation::Tuning::local(p, prefs)
                    .keys
                    .is_empty()
            );
            let data = depth::Mappings::get(prefs).unwrap_or_else(|| panic!("{pid:04X} {report}"));
            let pair = data.0[&input.id].stages().unwrap();
            let [a, b] = pair.stages;
            assert_eq!(a.output, Output::Keyboard { key: 27, mods: 1 });
            assert_eq!(b.output, Output::Keyboard { key: 28, mods: 0 });
            assert_eq!(
                (a.press, a.release, b.press, b.release),
                if stages::byte_sensor(pid) {
                    (4, 12, 189, 171)
                } else {
                    (19656, 256, 40954, 35920)
                }
            );
            let encoded = serde_json::to_vec(prefs)?;
            let decoded = serde_json::from_slice(&encoded)?;
            assert_eq!(depth::Mappings::get(&decoded), Some(data));
            let (again, _) = convert(&lib, &docs(&row), &[])?;
            assert_eq!(again.products[&pid], *profile);
            for invalid in [
                json!({"outputType":"macroGroup","macroGroup":{"guid":"id"}}),
                json!({"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_Y","isTurbo":true,"keysPerSecond":7},"actuationPoint":[189,171]}),
                json!({"outputType":"keyboardGroup","keyboardGroup":{"key":"KEY_Y"},"actuationPoint":[65536,171]}),
            ] {
                let mut bad = row.clone();
                bad["mapping"][1] = invalid;
                assert!(import(p, &input.id, &bad, &depth::Mappings::default()).is_none());
                let Ok((after, _)) = convert(&Library::default(), &docs(&bad), &[]) else {
                    continue;
                };
                if let Some(result) = after.products.get(&pid) {
                    assert!(result.entries.values().all(|v| v[0].is_empty()));
                    assert!(result.preferences.values().all(|v| {
                        depth::Mappings::get(v).is_none()
                            && crate::catalog::onboard::actuation::Tuning::local(p, v)
                                .keys
                                .is_empty()
                    }));
                }
            }
        }
        Ok(())
    }
}
