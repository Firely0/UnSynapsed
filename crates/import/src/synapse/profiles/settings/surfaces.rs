//! Synapse stores the gallery as a list with a separate selected GUID. A
//! stale selection must not turn into Default or another surface on import.
use super::*;
use crate::catalog::calibration::surfaces::{self, Bank, Mat, Sample, Spec};

fn get_sample(s: &Spec, v: &Value) -> Option<Sample> {
    if s.focus() {
        return Some(Sample::Focus([num(&v["A"]).ok()?, num(&v["B"]).ok()?]));
    }
    if !s.laser() {
        return Some(Sample::Optical {
            shutter: [num(&v["Param0"]).ok()?, num(&v["Param1"]).ok()?],
            quality: num(&v["Param7"]).ok()?,
        });
    }
    let fields = [
        "xOffset",
        "xSwing",
        "xTIAGain",
        "xReferenceHeightA",
        "xReferenceHeightB",
        "temperatureVarA",
        "temperatureVarB",
        "yOffset",
        "ySwing",
        "yTIAGain",
        "yReferenceHeightA",
        "yReferenceHeightB",
    ];
    let mut base = [0; 12];
    for (slot, key) in base.iter_mut().zip(fields) {
        *slot = num(&v[key]).ok()?
    }
    let mean = v["mean"].as_f64()?;
    let deviation = v["standardDeviation"].as_f64()?;
    let strength = v["VPower"].as_f64()?;
    if !(0.0..=8160.).contains(&mean)
        || !(0.0..=8160.).contains(&deviation)
        || !(0.0..=4294967296.).contains(&strength)
    {
        return None;
    }
    // The hardware guard also compares all eight untouched coefficients
    // and the relative reference heights with the actual sensor before use.
    Some(Sample::Laser {
        base,
        mean: mean as i32,
        thresholds: surfaces::thresholds(deviation, strength),
    })
}
fn decode(s: &Spec, row: &Value, cal: &Value) -> Option<Mat> {
    let (key, sample) = match row["type"].as_str()? {
        "preset" => {
            let raw = row["surfaceId"].as_str()?;
            let key = raw.replace('_', "").to_ascii_lowercase();
            if !s.mats.contains(&key) {
                return None;
            }
            let sample = if s.laser() {
                Some(get_sample(s, &cal["presetSensorData"])?)
            } else {
                None
            };
            (key, sample)
        }
        "custom" if s.custom => {
            let name = row["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Custom");
            let data = if s.focus() && row.get("sensorData").is_none() {
                &row["data"]
            } else {
                &row["sensorData"]
            };
            (name.to_owned(), Some(get_sample(s, data)?))
        }
        _ => return None,
    };
    let preset = &cal["presetTracking"];
    let (level, landing) = if s.focus() || s.smart() && preset["isAsymmetric"].is_boolean() {
        match preset.get("isAsymmetric") {
            Some(Value::Bool(true)) if s.separate_landing() => (
                num(&preset["liftOffDistance"]).ok()?,
                Some(num(&preset["landingDistance"]).ok()?),
            ),
            None | Some(Value::Bool(false)) => (num(&preset["surfaceDistance"]).ok()?, None),
            _ => return None,
        }
    } else {
        (num(&cal["liftOffRangeValue"]).ok()?, None)
    };
    let mat = Mat {
        landing,
        key,
        level,
        sample,
    };
    s.setting(&mat).ok()?;
    Some(mat)
}
impl Settings {
    pub(super) fn calibration(&mut self, cal: &Value) -> (Option<Setting>, Option<Setting>) {
        let tracking = self.tracking(&cal["smartTracking"]);
        let surface = self.surfaces(cal, tracking);
        if !surfaces::spec(self.model).is_some_and(Spec::focus) {
            return (tracking, surface);
        }
        // The inactive Smart Tracking fields remain populated when a mat is
        // selected. Never substitute them for missing or malformed mat data.
        let active = match cal.get("calibrationTrackingMode") {
            Some(Value::Bool(false)) => tracking,
            Some(Value::Bool(true)) => surface,
            None if cal.get("selectedProfile").is_none() => tracking,
            None => surface,
            _ => None,
        };
        if active.is_none() && !cal.is_null() {
            self.skipped += 1;
        }
        (active, None)
    }
    fn surfaces(&mut self, cal: &Value, tracking: Option<Setting>) -> Option<Setting> {
        let s = surfaces::spec(self.model)?;
        let list = cal["profiles"].as_array().filter(|v| v.len() <= 65)?;
        let guid = cal["selectedProfile"]["guid"]
            .as_str()
            .filter(|s| !s.is_empty());
        let mut selected = None;
        let mut bank = Bank::default();
        if let Some(guid) = guid
            && list.iter().filter(|r| r["guid"] == guid).count() > 1
        {
            return None;
        }
        if s.focus()
            && let Some(Setting::Tracking(d)) = tracking
        {
            bank.tracking = Some(d);
        }
        for row in list {
            let active = guid.is_some_and(|key| row["guid"] == key);
            if row["type"] == "default" {
                if active
                    || guid.is_none()
                        && (cal["selectedProfile"]["type"] == "default" || list.len() == 1)
                {
                    selected = Some(surfaces::Setting::Automatic)
                }
                continue;
            }
            if let Some(mat) = decode(s, row, cal) {
                if active {
                    if selected.is_some() {
                        return None;
                    }
                    selected = Some(s.setting(&mat).ok()?);
                    bank.selected = Some(bank.mats.len());
                }
                bank.mats.push(mat);
            } else {
                self.skipped += 1;
            }
        }
        if self.model == 0xb9 && cal["calibrationTrackingMode"] != true
            || s.focus()
                && cal
                    .get("calibrationTrackingMode")
                    .is_some_and(|v| *v != true)
        {
            bank.select(None);
            selected = None;
        }
        if !bank.mats.is_empty() {
            bank.validate(self.model).ok()?;
            self.local
                .insert(surfaces::KEY.into(), Preference::Surfaces(Box::new(bank)));
        }
        if s.focus() && selected == Some(surfaces::Setting::Automatic) {
            tracking
        } else {
            selected.and_then(|v| v.profile_value(self.model))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn selected_mat_replaces_smart_tracking_only_with_complete_data() {
        use crate::catalog::calibration::Distances;
        let mut cal = json!({
            "calibrationTrackingMode":true,
            "smartTracking":{"isAsymmetric":false,"trackingDistance":3},
            "presetTracking":{"isAsymmetric":true,"surfaceDistance":4,"liftOffDistance":8,"landingDistance":3},
            "profiles":[{"type":"default","guid":"a"},{"type":"preset","guid":"b","surfaceId":"Acari"},
                {"type":"custom","name":"Desk","guid":"c","sensorData":{"A":47,"B":3}}],
            "selectedProfile":{"guid":"c"}
        });
        let apply = |cal: &Value| Settings::read(&PRODUCTS[&0x7a], &json!({"calibration":cal}));
        let key = Control::Tracking.label();
        let set = apply(&cal);
        let Preference::Surfaces(bank) = &set.local[surfaces::KEY] else {
            unreachable!()
        };
        let mat = bank.current().unwrap();
        assert_eq!(
            (mat.level, mat.landing, mat.sample),
            (8, Some(3), Some(Sample::Focus([47, 3])))
        );
        assert_eq!(bank.tracking, Some(Distances::Standard(3)));
        for pid in [0x7a, 0x7b] {
            assert_eq!(
                set.connections[&pid][key],
                bank.validate(0x7a).unwrap().profile_value(0x7a).unwrap()
            );
        }
        cal["profiles"][2]["sensorData"]["A"] = json!(0);
        assert!(
            !apply(&cal)
                .connections
                .values()
                .any(|m| m.contains_key(key))
        );
        cal["selectedProfile"]["guid"] = json!("b");
        assert!(matches!(
            apply(&cal).connections[&0x7a][key],
            Setting::Tracking(Distances::Surface(_))
        ));
        cal["calibrationTrackingMode"] = json!(false);
        let set = apply(&cal);
        assert_eq!(
            set.connections[&0x7a][key],
            Setting::Tracking(Distances::Standard(3))
        );
        let Preference::Surfaces(bank) = &set.local[surfaces::KEY] else {
            unreachable!()
        };
        assert!(bank.current().is_none());
        assert_eq!(bank.mats.len(), 1);
    }
    #[test]
    fn single_byte_lift_import_respects_disabled_presets_and_default_guid() {
        let mut cal = json!({
            "profiles":[{"type":"default","guid":"A"},{"type":"preset","guid":"B","surfaceId":"Goliathus_Speed"}],
            "selectedProfile":{"guid":"B"},"liftOffRangeValue":6,
            "calibrationTrackingMode":false,"smartTracking":{"trackingDistance":2,"liftOffDistance":3}
        });
        let check = |cal: &Value, expected: Option<u8>| {
            let set = Settings::read(&PRODUCTS[&0xb9], &json!({"calibration":cal}));
            let Preference::Surfaces(bank) = &set.local[surfaces::KEY] else {
                unreachable!()
            };
            assert_eq!(bank.mats.len(), 1);
            assert_eq!(bank.current().map(|m| m.level), expected);
            assert_eq!(
                set.connections[&0xb9][Control::SurfaceTracking.label()],
                Setting::SurfaceTracking(expected)
            );
        };
        check(&cal, None);
        cal["calibrationTrackingMode"] = json!(true);
        check(&cal, Some(6));
        cal["selectedProfile"]["guid"] = json!("A");
        check(&cal, None);
    }
    #[test]
    fn surfaces_follow_guid_and_sensor_across_cable_and_receiver() {
        let mut cal = json!({"profiles":[{"type":"default","guid":"A"},{"type":"preset","guid":"B","surfaceId":"Goliathus_Speed"},{"type":"custom","name":"Desk","guid":"C","sensorData":{"Param0":11,"Param1":15,"Param7":50}}],"selectedProfile":{"guid":"C"},"liftOffRangeValue":5});
        let apply = |cal: &Value| Settings::read(&PRODUCTS[&112], &json!({"calibration":cal}));
        let set = apply(&cal);
        let Preference::Surfaces(bank) = &set.local[surfaces::KEY] else {
            unreachable!()
        };
        assert_eq!(bank.mats.len(), 2);
        assert_eq!(bank.current().unwrap().key, "Desk");
        for pid in [111, 112] {
            assert_eq!(
                set.connections[&pid][Control::Surface.label()],
                Setting::Mat(surfaces::Setting::Optical([10, 16, 131, 0, 0, 0, 0, 30]))
            );
        }
        cal["profiles"].as_array_mut().unwrap().swap(1, 2);
        let sorted = apply(&cal);
        assert_eq!(sorted.connections, set.connections);
        let Preference::Surfaces(reordered) = &sorted.local[surfaces::KEY] else {
            unreachable!()
        };
        assert_eq!(reordered.current(), bank.current());
        cal["selectedProfile"]["guid"] = json!("disappeared");
        assert!(
            !apply(&cal)
                .connections
                .values()
                .any(|x| x.contains_key(Control::Surface.label()))
        );
        cal["selectedProfile"]["guid"] = json!("A");
        assert_eq!(
            apply(&cal).connections[&112][Control::Surface.label()],
            Setting::Mat(surfaces::Setting::Automatic)
        );
    }
}
