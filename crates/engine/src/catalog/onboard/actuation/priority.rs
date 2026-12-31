//! Pair priority, single-key alternate actions and simultaneous-key priority.
//! Pair members are physical switch numbers. A Snap Flex release is a
//! keyboard usage, even when its make key has the same printed legend.
use super::*;
use std::collections::BTreeSet;

mod session;
pub use session::{GamingGate, GateLease, GateRequest, GateStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Feature {
    Tap,
    Flex,
    Dual,
}
pub const FEATURES: [Feature; 3] = [Feature::Tap, Feature::Flex, Feature::Dual];
pub const MODES: [&str; 5] = [
    "Last Input",
    "Left Priority",
    "Right Priority",
    "Neutral",
    "Compare Level",
];
impl Feature {
    pub fn title(self) -> &'static str {
        match self {
            Self::Tap => "Snap Tap",
            Self::Flex => "Snap Flex",
            Self::Dual => "Dual-Keypress Priority",
        }
    }
    pub fn single(self, pid: u16) -> bool {
        self == Self::Tap
            && spec(pid).is_some_and(|s| s.feature("killSwitch") && !s.feature("snapTap"))
    }
    pub fn available(self, pid: u16) -> bool {
        switch_feature(
            pid,
            match self {
                Self::Tap => "snapTap",
                Self::Flex => "singleKeySnapTap",
                Self::Dual => "dualKeypressPriority",
            },
        ) || self.single(pid)
            || (self == Self::Dual && active_table_only(pid))
    }
    fn wire(self, pid: u16) -> Result<(u8, u8)> {
        ensure!(
            self.available(pid),
            "{} is unavailable on this connection",
            self.title()
        );
        Ok(match self {
            Self::Tap if self.single(pid) => (0x21, 4),
            Self::Tap => (0x27, 15),
            Self::Flex => (0x2c, 11),
            Self::Dual => (0x31, 7),
        })
    }
    pub fn modes(self, pid: u16) -> &'static [&'static str] {
        // Compare Level uses analog travel data. Mechanical pairs use
        // the remaining four directional policies.
        if self.single(pid) {
            &MODES[..1]
        } else if rapid(pid) {
            &MODES
        } else {
            &MODES[..4]
        }
    }
    pub fn limit(self, pid: u16) -> usize {
        if self.single(pid) { 1 } else { 4 }
    }
    pub fn default_rule(self, keys: &BTreeMap<u8, &str>) -> Rule {
        let mut rule = Rule::default();
        if self == Self::Tap && keys.contains_key(&31) && keys.contains_key(&33) {
            rule.rows.push(Row {
                first: 31,
                second: 33,
                mode: 0,
            });
        }
        rule
    }
    fn read(self, l: &mut Link, slot: u8) -> Result<Vec<u8>> {
        ensure!(
            self != Self::Dual || !active_table_only(l.pid) || slot == 1,
            ACTIVE_TABLE
        );
        let (op, len) = self.wire(l.pid)?;
        let data = l.request(tx(l, slot)?, 2, op | 128, len, &[slot])?;
        ensure!(
            data.len() == len as usize && data[0] == slot,
            "Invalid {} slot or report size",
            self.title()
        );
        Ok(data)
    }
    fn decode(self, pid: u16, keys: &BTreeMap<u8, &str>, data: &[u8]) -> Result<Rule> {
        let (_, len) = self.wire(pid)?;
        ensure!(
            data.len() == usize::from(len),
            "Invalid {} report size",
            self.title()
        );
        let mut rule = Rule::default();
        let single = self.single(pid);
        let (enabled, count) = if single {
            (data[1], usize::from(data[2..] != [0, 0]))
        } else {
            (data[2], usize::from(data[1]))
        };
        ensure!(
            enabled <= 1 && count <= self.limit(pid),
            "Invalid {} count or state",
            self.title()
        );
        rule.enabled = enabled != 0;
        let start = if single { 2 } else { 3 };
        let stride = match self {
            Self::Tap if !single => 3,
            Self::Tap | Self::Flex => 2,
            Self::Dual => 1,
        };
        for r in data[start..].chunks_exact(stride).take(count) {
            rule.rows.push(Row {
                first: r[0],
                second: r.get(1).copied().unwrap_or(0),
                mode: r.get(2).copied().unwrap_or(0),
            });
        }
        // Preserve unknown occupied records rather than treating them as
        // padding. An unrecognized table must never be overwritten.
        ensure!(
            data[start + count * stride..].iter().all(|n| *n == 0),
            "{} includes unrecognized rows",
            self.title()
        );
        rule.validate(self, pid, keys)?;
        Ok(rule)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub first: u8,
    pub second: u8,
    pub mode: u8,
}
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub enabled: bool,
    pub rows: Vec<Row>,
}

impl Rule {
    pub fn validate(&self, kind: Feature, pid: u16, keys: &BTreeMap<u8, &str>) -> Result<()> {
        ensure!(kind.available(pid), "{} is unavailable", kind.title());
        ensure!(
            self.rows.len() <= kind.limit(pid) && (!self.enabled || !self.rows.is_empty()),
            "Choose keys before enabling {}",
            kind.title()
        );
        let mut seen = BTreeSet::new();
        for row in &self.rows {
            ensure!(
                keys.contains_key(&row.first) && seen.insert(row.first),
                "Choose a different switch for each entry"
            );
            match kind {
                Feature::Tap => {
                    ensure!(
                        keys.contains_key(&row.second) && seen.insert(row.second),
                        "Use each switch in only one pair"
                    );
                    ensure!(
                        usize::from(row.mode) < kind.modes(pid).len(),
                        "Unknown key priority"
                    );
                }
                Feature::Flex => ensure!(
                    row.mode == 0 && crate::bindings::key_name(row.second) != "?",
                    "Choose a keyboard key for release"
                ),
                Feature::Dual => {
                    ensure!(row.mode == 0 && row.second == 0, "Unexpected priority key")
                }
            }
        }
        Ok(())
    }
    fn encode(
        &self,
        kind: Feature,
        pid: u16,
        slot: u8,
        keys: &BTreeMap<u8, &str>,
    ) -> Result<Vec<u8>> {
        self.validate(kind, pid, keys)?;
        let (_, len) = kind.wire(pid)?;
        let mut data = vec![slot];
        if !kind.single(pid) {
            data.push(self.rows.len() as u8);
        }
        data.push(self.enabled.into());
        for row in &self.rows {
            data.push(row.first);
            if kind != Feature::Dual {
                data.push(row.second);
            }
            if kind == Feature::Tap && !kind.single(pid) {
                data.push(row.mode);
            }
        }
        data.resize(len as usize, 0);
        Ok(data)
    }
}

pub(super) fn current(l: &mut Link, slot: u8, op: u8) -> Option<Result<Vec<u8>>> {
    FEATURES
        .into_iter()
        .find(|k| k.wire(l.pid).is_ok_and(|r| r.0 == op))
        .map(|k| k.read(l, slot))
}
impl Plan {
    pub(super) fn review_priority(
        &mut self,
        l: &mut Link,
        keys: &BTreeMap<u8, &str>,
    ) -> Result<()> {
        for (&kind, rule) in &self.requested.priority {
            let (op, _) = kind.wire(l.pid)?;
            let next = rule.encode(kind, l.pid, self.slot, keys)?;
            let prior = kind.read(l, self.slot)?;
            kind.decode(l.pid, keys, &prior)?;
            self.summary.push(format!(
                "{} · {} · {} entries",
                kind.title(),
                if rule.enabled { "On" } else { "Off" },
                rule.rows.len()
            ));
            self.packets.push(Packet { op, prior, next });
        }
        Ok(())
    }
}
impl Snapshot {
    pub(super) fn load_priority(&mut self, l: &mut Link, ids: &BTreeMap<u8, &str>) {
        for kind in FEATURES {
            let Ok((op, _)) = kind.wire(l.pid) else {
                continue;
            };
            // Older firmware can lack a particular optional table. A failure
            // here must not disable independent press depth controls.
            match kind
                .read(l, self.slot.id)
                .and_then(|data| Ok((kind.decode(l.pid, ids, &data)?, data)))
            {
                Ok((rule, data)) => {
                    self.values.priority.insert(kind, rule);
                    self.raw.insert((op, 0, 0), data);
                }
                Err(e) => {
                    self.unavailable.insert(kind, format!("{e:#}"));
                }
            }
        }
    }
}
