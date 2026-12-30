//! Explain the selected source records without copying private values into
//! the report. The catalog compares its real local draft to that draft with
//! one source field set aside. No alternate draft reaches a merge or a device.

use super::*;
use crate::catalog::PRODUCTS;

#[derive(Default)]
pub struct FieldReview {
    pub profiles: Vec<ProfileReview>,
    pub omitted: usize,
    work: usize,
}

#[derive(Default, Debug)]
pub struct ProfileReview {
    pub model: u16,
    pub name: String,
    pub destination: Option<String>,
    pub assignments: usize,
    pub skipped: usize,
    pub converted: Vec<String>,
    pub unsupported: Vec<String>,
    pub incomplete: Vec<String>,
    pub inactive: Vec<String>,
    pub unexamined: usize,
}

// Limit extra UI preparation independently of the importer's own file limits.
// A large profile can still be imported after the explanation budget runs out.
const MAX_PROFILES: usize = 2048;
const MAX_FIELDS: usize = 96;
const MAX_WORK: usize = 16 * 1024 * 1024;

fn weight(value: &Value) -> usize {
    1 + match value {
        Value::Object(map) => map.iter().map(|(k, v)| k.len() / 32 + weight(v)).sum(),
        Value::Array(rows) => rows.iter().map(weight).sum(),
        Value::String(s) => s.len() / 32,
        _ => 0,
    }
}

struct Path<'a> {
    group: &'a str,
    part: Option<&'a str>,
}

// An older field can have exactly the same value as its replacement.
// Ignore it in every trial to isolate the field used by the real parser.
// Dual-transport mice still need both independent desktop rates.
fn overridden(key: &str, data: &Value, pid: u16) -> bool {
    match key {
        "powerSavingValue" => {
            data.pointer("/powerSaving/value").is_some()
                && PRODUCTS.get(&pid).is_some_and(|p| p.family == "Keyboard")
        }
        "pollingRate" => {
            data.get("pollingRateWireless").is_some()
                && PRODUCTS
                    .get(&pid)
                    .is_some_and(|p| p.variant == "Main" && p.mouse_receiver())
        }
        "lowPowerMode" => pid == 0x62 && data.get("lowBatteryEffects").is_some(),
        _ => false,
    }
}

impl Path<'_> {
    fn name(&self) -> String {
        match self.part {
            Some(part) => format!("{}.{part}", self.group),
            None => self.group.to_owned(),
        }
    }

    fn value<'a>(&self, data: &'a Value) -> &'a Value {
        let group = &data[self.group];
        self.part.map_or(group, |key| &group[key])
    }

    fn parent<'a, 'b>(
        &'b self,
        data: &'a mut Value,
    ) -> (&'a mut serde_json::Map<String, Value>, &'b str) {
        match self.part {
            Some(key) => (data[self.group].as_object_mut().unwrap(), key),
            None => (data.as_object_mut().unwrap(), self.group),
        }
    }

    fn inactive(&self, data: &Value, pid: u16) -> bool {
        let group = &data[self.group];
        match self.group {
            "inGamePollingRate" => group["state"] == 0 || group["state"] == false,
            key if overridden(key, data, pid) => true,
            "dpi" => data["dpiStages"]["enable"] == true,
            "quickEffects" if self.part == Some("selectedEffectSetting") => {
                matches!(group["selectedEffectId"].as_u64(), Some(0 | 3))
            }
            "switchOffLighting" if self.part == Some("idleMinutes") => {
                group["isIdleEnabled"] == false
            }
            _ => group["isEnabled"] == false || group["enable"] == false,
        }
    }
}

fn identifier(key: &str) -> bool {
    (1..=64).contains(&key.len())
        && key.as_bytes()[0].is_ascii_alphabetic()
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

impl ProfileReview {
    fn record(&mut self, data: &Value, path: &Path, used: bool, skipped: bool) {
        let name = path.name();
        let v = path.value(data);
        let incomplete = skipped
            || (!used
                && (v.is_null()
                    || v.as_str() == Some("")
                    || v.as_array().is_some_and(Vec::is_empty)
                    || v.as_object().is_some_and(serde_json::Map::is_empty)));
        let inactive = path.inactive(data, self.model);
        if used {
            self.converted.push(name.clone());
        }
        if incomplete {
            self.incomplete.push(name.clone());
        }
        if inactive {
            self.inactive.push(name.clone());
        }
        if !used && !incomplete && !inactive {
            self.unsupported.push(name);
        }
    }

    fn paths<'a>(&mut self, data: &'a Value) -> Vec<Path<'a>> {
        let mut paths = Vec::new();
        for (key, value) in data.as_object().into_iter().flatten() {
            let group = key.as_str();
            if matches!(
                group,
                "guid"
                    | "name"
                    | "productId"
                    | "appEngine"
                    | "profileId"
                    | "mappings"
                    | "sidePanelMappings"
                    | "keymaps"
                    | "activeKeymapId"
            ) {
                continue;
            }
            if !identifier(group) || paths.len() == MAX_FIELDS {
                self.unexamined += 1;
                continue;
            }
            // Identify transport-specific omissions and independent switches
            // even when a sibling in the same group survives.
            if (matches!(
                group,
                "inGamePollingRate"
                    | "brightness"
                    | "powerSaving"
                    | "dimLighting"
                    | "switchOffLighting"
                    | "smartDimming"
                    | "rotation"
                    | "quickEffects"
                    | "scrollWheel"
            ) || self.model == crate::catalog::emote::PID
                && matches!(group, "micVolume" | "volume"))
                && let Some(parts) = value.as_object().filter(|m| !m.is_empty())
            {
                for key in parts.keys() {
                    if !identifier(key) || paths.len() == MAX_FIELDS {
                        self.unexamined += 1;
                    } else {
                        paths.push(Path {
                            group,
                            part: Some(key),
                        });
                    }
                }
            } else {
                paths.push(Path { group, part: None });
            }
        }
        paths
    }
}

impl FieldReview {
    fn start(&mut self, model: u16, name: &str) -> Option<&mut ProfileReview> {
        if self.profiles.len() == MAX_PROFILES {
            self.omitted += 1;
            return None;
        }
        self.profiles.push(ProfileReview {
            model,
            name: name.to_owned(),
            ..Default::default()
        });
        self.profiles.last_mut()
    }

    pub(super) fn catalog(
        &mut self,
        p: &Product,
        view: &keymaps::View,
        imported: usize,
        skipped: usize,
    ) -> Option<&mut ProfileReview> {
        let work = self.work;
        let row = self.start(
            crate::profile_file::backup::catalog_pid(p.model),
            &view.name,
        )?;
        row.assignments = imported;
        row.skipped = skipped;
        let data = &view.record.data;
        let paths = row.paths(data);
        if data.get("keymaps").is_some() {
            let key = "keymaps".to_owned();
            if p.family != "Keypad" {
                row.unsupported.push(key);
            } else if view.map.is_some() {
                row.converted.push(key);
            } else {
                row.incomplete.push(key);
            }
            if view.primary && !data["activeKeymapId"].is_null() {
                let key = "activeKeymapId".to_owned();
                if view
                    .map
                    .is_some_and(|m| m["guid"] == data["activeKeymapId"])
                {
                    row.converted.push(key);
                } else {
                    row.incomplete.push(key);
                }
            }
        }
        if paths.is_empty() {
            return self.profiles.last_mut();
        }
        let cost = (256 + weight(data)).saturating_mul(paths.len() + 1);
        if cost > MAX_WORK - work {
            row.unexamined += paths.len();
            return self.profiles.last_mut();
        }
        let draft = |data: &Value| settings::Settings::draft(p, data, view.map).0;
        let full = draft(data);
        let mut trial = data.clone();
        trial
            .as_object_mut()?
            .retain(|key, _| !overridden(key, data, row.model));
        for path in paths {
            if overridden(path.group, data, row.model) {
                row.record(data, &path, false, false);
                continue;
            }
            let (parent, key) = path.parent(&mut trial);
            let value = parent.remove(key).unwrap();
            let reduced = draft(&trial);
            path.parent(&mut trial).0.insert(key.to_owned(), value);
            row.record(
                data,
                &path,
                full.retains_more_than(&reduced),
                full.skipped > reduced.skipped
                    || p.model == crate::product::hue::MODEL
                        && path.group == "brightness"
                        && full.skipped > 0
                    || p.model == crate::catalog::emote::PID
                        && matches!(path.group, "micVolume" | "volume")
                        && settings::emote_reference(&data[path.group]).is_none(),
            );
        }
        self.work += cost;
        self.profiles.last_mut()
    }

    pub(super) fn unsupported(&mut self, pid: u16, data: &Value) {
        if let Some(row) = self.start(pid, data["name"].as_str().unwrap_or_default()) {
            row.unsupported = row.paths(data).iter().map(Path::name).collect();
            row.skipped = assignments(data).count();
        }
    }

    // The dedicated parser validates the mouse as a unit. Its mandatory
    // fields, disabled DPI table and default values are meaningful even when
    // removing one would invalidate the record or produce an equal default.
    pub(super) fn dedicated(
        &mut self,
        pid: u16,
        target: Target,
        data: &Value,
        profile: Option<&Profile>,
    ) {
        let Some(row) = self.start(pid, data["name"].as_str().unwrap_or_default()) else {
            return;
        };
        let paths = row.paths(data);
        let Some(profile) = profile else {
            row.unexamined += paths.len();
            return;
        };
        row.destination = Some(profile.name.clone());
        let mouse = target == Target::Mouse;
        for entry in assignments(data) {
            if mouse && !standard_primary(entry) {
                // Pending switches have their own review, never count
                // them as active button assignments.
                row.assignments += usize::from(links::reference(pid, entry).is_none());
            } else {
                row.skipped += 1;
            }
        }
        for path in paths {
            let v = path.value(data);
            let valid = match (path.group, path.part) {
                ("brightness", Some("isEnabled")) => {
                    Some(v.is_boolean() && !profile.lights.is_empty())
                }
                ("quickEffects", Some("selectedEffectSetting")) if path.inactive(data, pid) => None,
                ("brightness", Some("value"))
                | ("quickEffects", Some("selectedEffectId" | "selectedEffectSetting")) => {
                    Some(!profile.lights.is_empty())
                }
                ("switchOffLighting", Some("isDisplayOn" | "isIdleEnabled"))
                | ("smartDimming", Some("isEnabled")) => Some(v.is_boolean()),
                ("switchOffLighting", Some("idleMinutes")) => Some(num::<u8>(v).is_ok()),
                ("smartDimming", Some("value")) => Some(matches!(v.as_u64(), Some(0 | 25 | 50))),
                _ if !mouse => None,
                (
                    "dpiStages"
                    | "lowPowerMode"
                    | "pollingRate"
                    | "pollingRateWireless"
                    | "powerSavingValue",
                    None,
                ) => Some(true),
                ("dpi", None) => (data["dpiStages"]["enable"] == false).then_some(true),
                ("calibration", None) => Some(
                    profile.has_tracking
                        || profile.tracking_standard.is_some()
                        || profile.tracking_asym.is_some(),
                ),
                ("inGamePollingRate", Some("wireless")) => Some(true),
                ("inGamePollingRate", Some("wired")) => profile.wired_rates.map(|_| true),
                ("inGamePollingRate", Some("state")) => Some(settings::polling_state(data).is_ok()),
                (
                    "scrollWheel",
                    Some("scrollMode" | "disabledModes" | "smartReelLevel" | "accelerationLevel"),
                ) => Some(true),
                ("scrollWheel", Some("smartReelEnabled" | "accelerationEnabled")) => {
                    Some(v.is_boolean())
                }
                _ => None,
            };
            row.record(data, &path, valid == Some(true), valid == Some(false));
        }
    }
}

fn assignments(data: &Value) -> impl Iterator<Item = &Value> {
    data["mappings"].as_array().into_iter().flatten().chain(
        data["sidePanelMappings"]
            .as_object()
            .into_iter()
            .flat_map(|panels| panels.values())
            .filter_map(Value::as_array)
            .flatten(),
    )
}

#[cfg(test)]
mod tests;
