//! Two independent interrupt tables back the one Customize card. Include
//! both in the same reviewed write so a rejected second report restores
//! the exact first table, even if they originally differed.
use super::*;
use std::collections::BTreeSet;

const ZONE: u8 = 0x28;
const MACRO: u8 = 0x2d;
const DYNAMIC: u8 = 0x2e;

pub fn zones(pid: u16) -> bool {
    rapid(pid) && spec(pid).is_some_and(|s| s.feature("bottomDeadZone"))
}
pub fn interrupts(pid: u16) -> bool {
    switch_feature(pid, "interruptibleDynamicKeystroke")
        && switch_feature(pid, "interruptibleMacro")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Zone {
    Responsive,
    #[default]
    Medium,
    Stable,
}
impl Zone {
    pub const ALL: [Self; 3] = [Self::Responsive, Self::Medium, Self::Stable];
    pub fn label(self) -> &'static str {
        match self {
            Self::Responsive => "Responsive",
            Self::Medium => "Medium",
            Self::Stable => "Stable",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|v| v.label().eq_ignore_ascii_case(name))
    }
    fn code(self, model: u16) -> u8 {
        let levels = match model {
            720 | 742 => [10, 12, 14],
            _ => [3, 5, 8],
        };
        levels[self as usize]
    }
    fn decode(model: u16, row: &[u8]) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|z| Some(&z.code(model)) == row.get(1))
            .context("Unknown switch dead-zone value")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interrupt {
    pub enabled: bool,
    pub dedicated: bool,
    pub keys: Vec<u8>,
}
impl Interrupt {
    pub fn validate(&self, pid: u16, ids: &BTreeMap<u8, &str>) -> Result<()> {
        ensure!(
            interrupts(pid),
            "This profile has no hardware interruption tables"
        );
        self.validate_keys(ids)
    }
    pub(crate) fn validate_keys(&self, ids: &BTreeMap<u8, &str>) -> Result<()> {
        ensure!(
            self.keys.len() <= 4 && (self.dedicated || self.keys.is_empty()),
            "Choose Any or up to four dedicated keys"
        );
        ensure!(
            !self.dedicated || !self.enabled || !self.keys.is_empty(),
            "Choose at least one interruption key"
        );
        let mut seen = BTreeSet::new();
        ensure!(
            self.keys
                .iter()
                .all(|k| ids.contains_key(k) && seen.insert(*k)),
            "Each interruption key must be a different physical switch"
        );
        Ok(())
    }
    fn decode(pid: u16, ids: &BTreeMap<u8, &str>, row: &[u8]) -> Result<Self> {
        ensure!(
            row.len() == 7 && row[1] <= 1 && row[2] <= 1,
            "Invalid interruption response"
        );
        let state = Self {
            enabled: row[1] != 0,
            dedicated: row[2] != 0,
            keys: row[3..].iter().copied().filter(|v| *v != 0).collect(),
        };
        state.validate(pid, ids)?;
        Ok(state)
    }
    fn encode(&self, slot: u8) -> Vec<u8> {
        let mut data = vec![slot, self.enabled.into(), self.dedicated.into()];
        data.extend(&self.keys);
        data.resize(7, 0);
        data
    }
}

fn read(l: &mut Link, slot: u8, op: u8) -> Result<Vec<u8>> {
    let size = match op {
        ZONE if zones(l.pid) => 2,
        MACRO | DYNAMIC if interrupts(l.pid) => 7,
        _ => bail!("This switch option isn’t available on this keyboard"),
    };
    let row = l.request(tx(l, slot)?, 2, op | 128, size, &[slot])?;
    ensure!(
        row.len() == usize::from(size) && row[0] == slot,
        "Invalid switch profile or report length"
    );
    Ok(row)
}
pub(super) fn current(l: &mut Link, slot: u8, op: u8) -> Option<Result<Vec<u8>>> {
    matches!(op, ZONE | MACRO | DYNAMIC).then(|| read(l, slot, op))
}

impl Plan {
    pub(super) fn review_behavior(&mut self, l: &mut Link, ids: &BTreeMap<u8, &str>) -> Result<()> {
        if let Some(zone) = self.requested.dead_zone {
            let model = PRODUCTS[&l.pid].model;
            let prior = read(l, self.slot, ZONE)?;
            Zone::decode(model, &prior)?;
            self.summary
                .push(format!("Switch dead-zone · {}", zone.label()));
            self.packets.push(Packet {
                op: ZONE,
                prior,
                next: vec![self.slot, zone.code(model)],
            });
        }
        if let Some(rule) = &self.requested.interruption {
            for op in [MACRO, DYNAMIC] {
                let prior = read(l, self.slot, op)?;
                Interrupt::decode(l.pid, ids, &prior)?;
                self.packets.push(Packet {
                    op,
                    prior,
                    next: rule.encode(self.slot),
                });
            }
            let mode = if !rule.enabled {
                "Off".into()
            } else if !rule.dedicated {
                "Any key".into()
            } else {
                rule.keys
                    .iter()
                    .map(|k| ids[k])
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            self.summary
                .push(format!("Macro & keystroke interruption · {mode}"));
        }
        Ok(())
    }
}
impl Snapshot {
    pub(super) fn load_behavior(&mut self, l: &mut Link, ids: &BTreeMap<u8, &str>) {
        let slot = self.slot.id;
        if zones(l.pid) {
            match read(l, slot, ZONE)
                .and_then(|row| Ok((Zone::decode(PRODUCTS[&l.pid].model, &row)?, row)))
            {
                Ok((value, raw)) => {
                    self.values.dead_zone = Some(value);
                    self.raw.insert((ZONE, 0, 0), raw);
                }
                Err(e) => self.zone_error = Some(format!("{e:#}")),
            }
        }
        if interrupts(l.pid) {
            for op in [MACRO, DYNAMIC] {
                match read(l, slot, op)
                    .and_then(|row| Ok((Interrupt::decode(l.pid, ids, &row)?, row)))
                {
                    Ok((rule, raw)) => {
                        if self
                            .values
                            .interruption
                            .as_ref()
                            .is_some_and(|r| *r != rule)
                        {
                            self.mixed_interruption = true;
                        } else {
                            self.values.interruption = Some(rule);
                        }
                        self.raw.insert((op, 0, 0), raw);
                    }
                    Err(e) => {
                        self.interruption_error = Some(format!("{e:#}"));
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn dead_zone_encodings_are_model_specific() {
    for model in [719, 720, 742, 747] {
        let codes = Zone::ALL.map(|v| v.code(model));
        assert_eq!(
            codes,
            if matches!(model, 720 | 742) {
                [10, 12, 14]
            } else {
                [3, 5, 8]
            }
        );
        for (value, code) in Zone::ALL.into_iter().zip(codes) {
            assert_eq!(Zone::decode(model, &[1, code]).unwrap(), value);
        }
        assert!(Zone::decode(model, &[1, 0]).is_err());
    }
}
