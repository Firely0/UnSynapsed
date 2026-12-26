//! A Linked Games profile changes only explicitly saved live LED fields.
//! Never infer a permanent selector or manufacture a missing color or level.
use super::*;
use crate::catalog::{onboard_settings, presets, saved::setting_key};
use crate::product::{Profiles, preference_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fields {
    level: Option<u8>,
    effect: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileLighting {
    pid: u16,
    zones: BTreeMap<u8, Fields>,
    pub(super) battery: Option<dock::Watch>,
}

impl Panel {
    pub fn battery_level(&self, level: Option<u8>) -> Option<Program> {
        let program = Program::Catalog(ProfileLighting {
            pid: self.pid,
            zones: self
                .zones
                .keys()
                .map(|&id| {
                    (
                        id,
                        Fields {
                            level,
                            effect: None,
                        },
                    )
                })
                .collect(),
            battery: Some(dock::Watch::Starting),
        });
        self.supports(&program).then_some(program)
    }
    pub fn profile(&self, set: &Profiles, name: &str) -> Option<Program> {
        set.entries.get(name)?;
        let p = PRODUCTS.get(&self.pid)?;
        let saved = set.settings.get(name).and_then(|routes| routes.get(&p.pid));
        let mut common = Fields {
            level: None,
            effect: None,
        };
        let mut battery = None;
        if let Some(prefs) = set.preferences.get(name) {
            (common.level, common.effect) = onboard_settings::unified(p, prefs);
            if common.effect.is_none()
                && let Some(choice) =
                    prefs.get(&preference_key("Lighting", "Effects", "Quick Effect"))
                && presets::together(p.model, false, |key| prefs.get(key))
            {
                let crate::product::Preference::Choice(name) = choice else {
                    return None;
                };
                match name.as_str() {
                    "Battery Level" if dock::supported(self.pid) => {
                        battery = Some(dock::Watch::Starting);
                    }
                    // A game link may use explicitly saved brightness and
                    // zone fields. It cannot start the live screen effect.
                    "Ambient" => {}
                    _ => return None,
                }
            }
        }
        let mut zones = BTreeMap::new();
        for (&id, region) in &self.zones {
            let mut fields = common;
            if let Some(values) = saved {
                // Older drafts and profiles copied out of a slot can use the
                // named brightness control. Only the identical extended LED
                // address has a verified equivalent in the live bank.
                let named = Control::Brightness {
                    tx: region.tx,
                    zone: id,
                    extended: true,
                };
                let level = values.get(&setting_key(region.level())).or_else(|| {
                    if p.controls.contains(&named) {
                        values.get(&setting_key(named))
                    } else {
                        None
                    }
                });
                if let Some(&v) = level {
                    let Value::Brightness(raw) = v else {
                        return None;
                    };
                    fields.level = Some(raw);
                }
                if let Some(&v) = values.get(&setting_key(region.color())) {
                    fields.effect = Some(v);
                }
            }
            if fields.level.is_some() || fields.effect.is_some() || battery.is_some() {
                zones.insert(id, fields);
            }
        }
        // Frame-only players have no per-zone registers to read, edit and
        // restore. They can still render a complete uniform Studio preset.
        let program = if self.pid == hanbo::PID || nommo::supported(self.pid) {
            let first = *zones.values().next()?;
            if zones.len() != self.zones.len() || !zones.values().all(|v| *v == first) {
                return None;
            }
            let Value::Effect(effect, rgb) = first.effect? else {
                return None;
            };
            Program::Preset(Light {
                level: ((u16::from(first.level?) * 100 + 127) / 255) as u8,
                effect,
                rgb,
                ..Default::default()
            })
        } else {
            Program::Catalog(ProfileLighting {
                pid: self.pid,
                zones,
                battery,
            })
        };
        self.supports(&program).then_some(program)
    }
}

impl ProfileLighting {
    pub fn follows_battery(&self) -> bool {
        self.battery.is_some()
    }
    pub(super) fn supported(&self, panel: &Panel) -> bool {
        self.pid == panel.pid
            && self.pid != hanbo::PID
            && self.pid != kraken::HUB
            && !nommo::supported(self.pid)
            && !self.zones.is_empty()
            && (self.battery.is_none()
                || dock::supported(panel.pid) && self.zones.len() == panel.zones.len())
            && self.zones.iter().all(|(id, fields)| {
                panel.zones.get(id).is_some_and(|r| {
                    if self.battery.is_some() {
                        return fields.effect.is_none() && r.mask & 2 != 0;
                    }
                    fields
                        .effect
                        .is_none_or(|v| presets::supported_on(self.pid, r.mask, v, None))
                })
            })
    }
    pub(super) fn uses(&self, id: u8) -> bool {
        self.zones.contains_key(&id)
    }
    pub(super) fn set_level(&mut self, id: u8, raw: u8) -> Result<()> {
        self.zones
            .get_mut(&id)
            .context("Lighting zone changed")?
            .level = Some(raw);
        Ok(())
    }
    pub(super) fn frame(&self, id: u8, saved: Frame) -> Result<Frame> {
        let fields = self.zones.get(&id).context("Lighting zone changed")?;
        Ok(Frame {
            level: fields.level.map_or(saved.level, Value::Brightness),
            color: match self.battery {
                Some(watch) => watch.color()?,
                None => fields.effect.unwrap_or(saved.color),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_ambient_preference_keeps_independent_profile_fields_without_capture() {
        use crate::product::Preference;
        let panel = Panel {
            pid: 0x226,
            receiver: None,
            slot: None,
            zones: [(5, Region::new(0x1f, 5, 2))].into(),
            map: None,
            wiring: None,
        };
        let mut set = Profiles::default();
        let quick = preference_key("Lighting", "Effects", "Quick Effect");
        let level = preference_key("Lighting", "Brightness", "Brightness");
        set.preferences.insert(
            "Default".into(),
            [(quick.clone(), Preference::Choice("Ambient".into()))].into(),
        );
        // No physical fields means no player.
        assert!(panel.profile(&set, "Default").is_none());
        set.preferences
            .get_mut("Default")
            .unwrap()
            .insert(level, Preference::Number(40));
        let before = Frame {
            level: Value::Brightness(200),
            color: Value::Effect(1, [1, 2, 3]),
        };
        let frame = |set: &Profiles| {
            let program = panel.profile(set, "Default").unwrap();
            assert!(!program.screen());
            let Program::Catalog(profile) = program else {
                unreachable!()
            };
            profile.frame(5, before).unwrap()
        };
        assert_eq!(
            frame(&set),
            Frame {
                level: Value::Brightness(102),
                ..before
            }
        );
        let color = Value::Effect(1, [7, 8, 9]);
        set.settings
            .entry("Default".into())
            .or_default()
            .entry(panel.pid)
            .or_default()
            .insert(setting_key(panel.zones[&5].color()), color);
        assert_eq!(
            frame(&set),
            Frame {
                level: Value::Brightness(102),
                color
            }
        );
        set.preferences
            .get_mut("Default")
            .unwrap()
            .insert(quick, Preference::Choice("Unknown".into()));
        assert!(panel.profile(&set, "Default").is_none());
    }

    #[test]
    fn saved_brightness_only_reaches_its_matching_live_zone_and_connection() {
        let mut set = Profiles::default();
        let mut panel = Panel {
            pid: 0x28d,
            receiver: None,
            slot: None,
            zones: [(5, Region::new(0x1f, 5, 2))].into(),
            map: None,
            wiring: None,
        };
        let add = |set: &mut Profiles, pid, control, level| {
            set.settings
                .entry("Default".into())
                .or_default()
                .entry(pid)
                .or_default()
                .insert(setting_key(control), Value::Brightness(level));
        };
        let named = Control::Brightness {
            tx: 0x1f,
            zone: 5,
            extended: true,
        };
        add(&mut set, 0xa7, named, 17);
        assert!(panel.profile(&set, "Default").is_none());
        add(&mut set, panel.pid, named, 21);
        let original = Frame {
            level: Value::Brightness(118),
            color: Value::Effect(1, [201, 14, 67]),
        };
        let frame = |set: &Profiles, panel: &Panel| {
            let Program::Catalog(profile) = panel.profile(set, "Default").unwrap() else {
                panic!("missing lighting")
            };
            profile.frame(5, original).unwrap()
        };
        assert_eq!(
            frame(&set, &panel),
            Frame {
                level: Value::Brightness(21),
                ..original
            }
        );
        panel.zones.get_mut(&5).unwrap().tx = 0xff;
        assert!(panel.profile(&set, "Default").is_none());
        panel.zones.get_mut(&5).unwrap().tx = 0x1f;
        add(&mut set, panel.pid, panel.zones[&5].level(), 39);
        assert_eq!(
            frame(&set, &panel),
            Frame {
                level: Value::Brightness(39),
                ..original
            }
        );
    }
}
