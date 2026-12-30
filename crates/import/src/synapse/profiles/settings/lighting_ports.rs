//! Synapse stores a controller-wide selection and a separate one on each port.
//! A saved port name and bend positions never imply a physical length write.
use super::*;
use crate::catalog::{
    board_ports, hanbo, presets,
    strips::{self, Port, Wiring},
};

fn component(d: &Value, limit: u8) -> Option<Port> {
    let argb = d.get("argb")?;
    let fan = !argb["isStripMode"].as_bool()?;
    let source = &argb["numberOfLeds"];
    let list = source[if fan { "fan" } else { "strip" }].as_array()?;
    if list.len() > usize::from(limit) {
        return None;
    }
    let mut lengths = list
        .iter()
        .map(|v| num::<u8>(&v["value"]).ok())
        .collect::<Option<Vec<_>>>()?;
    // A single 0 is the automatic/default layout, not a zero-sized fan.
    if lengths == [0] {
        lengths.clear()
    }
    let p = Port {
        name: d["name"].as_str().unwrap_or_default().trim().to_string(),
        fan,
        lengths,
    };
    p.validate(limit).then_some(p)
}
fn zone(pid: u16, id: u64) -> Option<u8> {
    if let Some((_, count, _)) = strips::spec(pid) {
        let id = u8::try_from(id).ok()?;
        return (26..26 + count).contains(&id).then_some(id);
    }
    match (pid, id) {
        (hanbo::PID, 4) => Some(4),
        (hanbo::PID, 0x80000001..=0x80000003) => Some(128 + (id as u8)),
        _ => None,
    }
}
impl Settings {
    pub(super) fn lighting_ports(&mut self, d: &Value) {
        let pid = self.model;
        if pid == board_ports::PID {
            self.mainboard_layout(d);
            return;
        }
        let spec = strips::spec(pid);
        if spec.is_none() && pid != hanbo::PID {
            return;
        }
        let global = &d["quickEffects"]["isGlobalQuickEffect"];
        if let Some(on) = global.as_bool() {
            self.local.insert(
                presets::port_key(None, presets::LINK_PORTS),
                Preference::Toggle(on),
            );
        }
        if pid == strips::WIRELESS
            && let Some(on) = d["brightness"]["isGlobalBrightness"].as_bool()
        {
            self.local.insert(
                preference_key("Lighting", "Brightness", "Adjust All Ports"),
                Preference::Toggle(on),
            );
        }
        let mut layout = Wiring::default();
        let mut seen = std::collections::BTreeSet::new();
        for port in d["ports"].as_array().into_iter().flatten() {
            let Some(zone) = port["id"].as_u64().and_then(|n| zone(pid, n)) else {
                continue;
            };
            if !seen.insert(zone) {
                self.skipped += 1;
                continue;
            }
            if let Some((_, _, max)) = spec
                && port.get("argb").is_some()
            {
                if let Some(p) = component(port, max) {
                    layout.0[(zone - 26) as usize] = p;
                } else {
                    self.skipped += 1;
                }
            }
            let q = &port["quickEffects"];
            let id = &q["selectedEffectId"];
            if id.is_null() {
                continue;
            }
            let mut local = Settings {
                model: pid,
                ..Default::default()
            };
            let settings = q["effectSettings"]
                .as_array()
                .and_then(|a| a.iter().find(|s| s["selectedEffectId"] == *id));
            if let Some(s) = settings.filter(|_| q["selectedEffectSetting"].is_null()) {
                local.effects(&serde_json::json!({"quickEffects":s}));
            } else {
                local.effects(port)
            }
            for label in presets::FIELDS {
                if let Some(v) = local.local.remove(&presets::port_key(None, label)) {
                    self.local.insert(presets::port_key(Some(zone), label), v);
                }
            }
            self.skipped += local.skipped;
        }
        if layout != Wiring::default() {
            if layout.validate(pid).is_ok() {
                self.local
                    .insert(strips::KEY.into(), Preference::Wiring(Box::new(layout)));
            } else {
                self.skipped += 1;
            }
        }
    }

    // These are 32-bit region IDs. The 129 drawing also includes a
    // third addressable header, which is outside the board we support.
    // Ignore all claimed detection data, colors, enables and modes.
    fn mainboard_layout(&mut self, d: &Value) {
        let Some(ports) = d["ports"].as_array() else {
            return;
        };
        let mut saved = board_ports::Layout::default();
        let mut seen = [false; 2];
        for port in ports {
            let id = port["id"].as_u64();
            let Some(i) = board_ports::REGIONS.iter().position(|&n| Some(n) == id) else {
                if !port["argb"].is_null() {
                    self.skipped += 1;
                }
                continue;
            };
            if std::mem::replace(&mut seen[i], true) {
                saved.0[i] = Port::default();
                self.skipped += 1;
                continue;
            }
            if let Some(p) = component(port, board_ports::LIMIT) {
                let list = &port["argb"]["numberOfLeds"][if p.fan { "fan" } else { "strip" }];
                // The profile editor renumbers components in wire order
                // after each deletion. Reject conflicting IDs.
                if p.count() != 0
                    && list.as_array().is_some_and(|list| {
                        list.iter().enumerate().all(|(j, v)| {
                            v.get("id").is_none_or(|id| id.as_u64() == Some(j as u64))
                        })
                    })
                {
                    saved.0[i] = p;
                    if saved.valid(board_ports::PID) {
                        continue;
                    }
                    saved.0[i] = Port::default();
                }
            }
            self.skipped += 1;
        }
        if saved != board_ports::Layout::default() {
            self.local.insert(
                board_ports::KEY.into(),
                Preference::BoardLayout(Box::new(saved)),
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn board_headers_import_only_ordered_local_geometry_from_known_regions() {
        let [one, two] = board_ports::REGIONS;
        let front = json!({"id":one,"name":"Front","argb":{"isStripMode":true,
            "numberOfLeds":{"detectedLedCount":55,"strip":[{"id":0,"value":8},{"id":1,"value":24}]}}});
        let rear = json!({"id":two,"argb":{"isStripMode":false,
            "numberOfLeds":{"fan":[{"id":0,"value":12},{"id":1,"value":16}]}},
            "quickEffects":{"selectedEffectId":1,"selectedEffectSetting":{"color1":"#cc0011"}}});
        let product = &PRODUCTS[&board_ports::PID];
        let read = |ports| Settings::read(product, &json!({"ports":ports}));
        let get = |s: Settings| {
            assert!(!s.local.contains_key(strips::KEY));
            assert!(!s.local.contains_key(&presets::port_key(Some(2), "Color")));
            assert!(
                s.connections
                    .values()
                    .all(|m| m.values().all(|v| !matches!(v, Setting::Ports(_))))
            );
            let Preference::BoardLayout(layout) = &s.local[board_ports::KEY] else {
                panic!()
            };
            (**layout).clone()
        };
        let both = get(read(json!([rear, {"id":2147483649u64}, front])));
        assert_eq!(both.matching(0, 32).unwrap().lengths, [8, 24]);
        assert_eq!(both.matching(0, 32).unwrap().name, "Front");
        assert!(both.matching(0, 55).is_none());
        assert!(both.matching(1, 28).unwrap().fan);
        for bad in [
            json!({"id":one,"argb":{}}),
            json!({"id":one,"argb":{"isStripMode":true,"numberOfLeds":{"strip":[{"id":1,"value":8}]}}}),
            json!({"id":one,"argb":{"isStripMode":true,"numberOfLeds":{"strip":[{"value":30}]}}}),
            json!({"id":one,"argb":{"isStripMode":true,"numberOfLeds":{"strip":[{"value":81}]}}}),
            json!({"id":2147483656u64,"argb":front["argb"]}),
        ] {
            let s = read(json!([rear, bad]));
            assert!(s.skipped > 0);
            let layout = get(s);
            assert_eq!(layout.0[0], Port::default());
            assert_eq!(layout.0[1], both.0[1]);
        }
        let duplicates = read(json!([front, rear, front]));
        assert_eq!(get(duplicates).0[0], Port::default());
        assert!(
            !read(json!([front, front]))
                .local
                .contains_key(board_ports::KEY)
        );
    }
    #[test]
    fn imports_port_ids_with_layout_and_their_own_colors() {
        let d = json!({"quickEffects":{"isGlobalQuickEffect":false,"selectedEffectId":3},"ports":[
          {"id":27,"name":"Rear","argb":{"isStripMode":false,"numberOfLeds":{"fan":[{"value":12},{"value":16}]}},"quickEffects":{"selectedEffectId":1,"effectSettings":[{"selectedEffectId":1,"selectedEffectSetting":{"color1":"#cc0011"}}]}},
          {"id":26,"name":"Desk","argb":{"isStripMode":true,"numberOfLeds":{"strip":[{"value":22},{"value":16}]}},"quickEffects":{"selectedEffectId":4,"selectedEffectSetting":{"direction":2}}}
        ]});
        for k in [strips::USB, strips::WIRELESS] {
            let s = Settings::read(&PRODUCTS[&k], &d);
            let layout = Wiring::get(&s.local);
            assert!(layout.0[1].fan);
            assert_eq!(layout.0[1].lengths, [12, 16]);
            assert_eq!(layout.0[0].name, "Desk");
            assert_eq!(layout.0[0].count(), 38);
            assert_eq!(
                s.local[&presets::port_key(None, presets::LINK_PORTS)],
                Preference::Toggle(false)
            );
            assert_eq!(
                s.local[&presets::port_key(Some(27), "Color")],
                Preference::Color([204, 0, 17])
            );
            assert_eq!(
                s.local[&presets::port_key(Some(26), "Wave Direction")],
                Preference::Number(2)
            );
            assert!(
                s.connections
                    .values()
                    .all(|m| m.values().all(|v| !matches!(v, Setting::Ports(_))))
            );
        }
    }
    #[test]
    fn split_cooler_brightness_and_lighting_ids_are_distinct() {
        let s = Settings::read(
            &PRODUCTS[&hanbo::PID],
            &json!({"ports":[
                {"id":1,"quickEffects":{"selectedEffectId":1}},
                {"id":2147483649u64,"quickEffects":{"selectedEffectId":8}},
                {"id":4,"quickEffects":{"selectedEffectId":19}}
            ]}),
        );
        assert_eq!(
            s.local[&presets::port_key(Some(129), "Quick Effect")],
            Preference::Choice("Fire".into())
        );
        assert_eq!(
            s.local[&presets::port_key(Some(4), "Quick Effect")],
            Preference::Choice("Tidal".into())
        );
        assert!(
            !s.local
                .contains_key(&presets::port_key(Some(1), "Quick Effect"))
        );
    }
}
