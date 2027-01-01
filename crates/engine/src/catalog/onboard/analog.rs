//! Slot-specific switch response and thumbstick options. These are separate
//! from the temporary reporting mode used during local input replacement.
use super::{Link, Product, actuation, joystick, spec};
use crate::product::{Preference, Profiles, preference_key};
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Setting {
    Bottom,
    Output,
    Orientation,
}

const SETTINGS: [Setting; 3] = [Setting::Bottom, Setting::Output, Setting::Orientation];

impl Setting {
    fn title(self) -> (&'static str, &'static str) {
        match self {
            Self::Bottom => ("Switch Dead-Zone", "Response"),
            Self::Output => ("Thumbstick Mapping", "Stick Assignment"),
            Self::Orientation => ("Thumbstick Mapping", "Orientation"),
        }
    }
    fn op(self) -> u8 {
        match self {
            Self::Bottom => 0x28,
            Self::Output => 0x44,
            Self::Orientation => 0x45,
        }
    }

    // Values are not an enum index. Two boards override all three defaults.
    fn choices(self, pid: u16) -> &'static [(&'static str, u8)] {
        let Some(s) = spec(pid).filter(|s| s.protocol == "rz25") else {
            return &[];
        };
        match self {
            Self::Bottom if s.feature("bottomDeadZone") => match super::PRODUCTS[&pid].model {
                0x2d0 | 0x2e6 => &[("Responsive", 10), ("Medium", 12), ("Stable", 14)],
                0x2cf | 0x2d1 | 0x2d8 | 0x2e4 | 0x2e5 | 0x2ea | 0x2eb | 0x2f4 => {
                    &[("Responsive", 3), ("Medium", 5), ("Stable", 8)]
                }
                _ => &[],
            },
            Self::Output if pid == joystick::PID => &[("Right Stick", 0), ("Left Stick", 1)],
            Self::Orientation if pid == joystick::PID => &[("Normal", 0), ("Rotated", 1)],
            _ => &[],
        }
    }

    fn label(self, pid: u16, raw: u8) -> Result<&'static str> {
        self.choices(pid)
            .iter()
            .find(|(_, value)| *value == raw)
            .map(|(label, _)| *label)
            .with_context(|| {
                format!(
                    "Unrecognized {} value {raw}. No safe baseline.",
                    self.title().0
                )
            })
    }

    fn read(self, l: &mut Link, slot: u8) -> Result<u8> {
        let tx = self.tx(l, slot)?;
        let reply = l.request(tx, 2, self.op() | 0x80, 2, &[slot])?;
        let &[echo, value] = reply.as_slice() else {
            bail!("Incomplete {} response", self.title().0)
        };
        ensure!(slot == echo, "Wrong profile in {} response", self.title().0);
        self.label(l.pid, value)?;
        Ok(value)
    }

    fn tx(self, l: &Link, slot: u8) -> Result<u8> {
        let s = spec(l.pid).context("Unsupported connection")?;
        ensure!(
            !self.choices(l.pid).is_empty() && (1..=s.slots).contains(&slot),
            "Unsupported option or profile"
        );
        Ok(s.tx)
    }

    fn write(self, l: &mut Link, slot: u8, value: u8, record: impl FnOnce()) -> Result<()> {
        let tx = self.tx(l, slot)?;
        self.label(l.pid, value)?;
        l.set_tracked(tx, (2, self.op()), &[slot, value], record)?;
        ensure!(
            self.read(l, slot)? == value,
            "{} did not match after saving",
            self.title().1
        );
        Ok(())
    }
}

pub fn fields(pid: u16) -> impl Iterator<Item = (&'static str, &'static str)> {
    SETTINGS
        .into_iter()
        .filter(move |s| !s.choices(pid).is_empty())
        .map(Setting::title)
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Options {
    settings: Vec<(Setting, String)>,
    switches: actuation::Tuning,
    pub(super) skipped: Vec<String>,
}
pub fn project(p: &Product, profiles: &Profiles) -> Options {
    let Some(prefs) = profiles.preferences.get(&profiles.selected) else {
        return Options::default();
    };
    let mut switches = actuation::Tuning::get(prefs).cloned().unwrap_or_default();
    let mut skipped = vec![];
    if actuation::active_table_only(p.pid) {
        let dual = actuation::priority::Feature::Dual;
        if switches.priority.remove(&dual).is_some() {
            skipped.push(dual.title().into());
        }
        if let Some(rows) = switches.gaming.combos.take() {
            skipped.push(format!(
                "Gaming Mode · {} custom combinations",
                rows.iter().flatten().count()
            ));
        }
    }
    Options {
        settings: SETTINGS
            .into_iter()
            .filter_map(|s| {
                if s.choices(p.pid).is_empty() {
                    return None;
                }
                let (group, label) = s.title();
                let Preference::Choice(choice) =
                    prefs.get(&preference_key("Customize", group, label))?
                else {
                    return None;
                };
                Some((s, choice.clone()))
            })
            .collect(),
        switches,
        skipped,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Change {
    key: Setting,
    prior: u8,
    wanted: u8,
    summary: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pid: u16,
    slot: u8,
    changes: Vec<Change>,
    switches: actuation::Plan,
}
impl Options {
    pub fn review(&self, l: &mut Link, slot: u8) -> Result<Plan> {
        let mut changes = vec![];
        for (key, value) in &self.settings {
            let wanted = key
                .choices(l.pid)
                .iter()
                .find(|(label, _)| *label == value)
                .map(|(_, val)| *val)
                .with_context(|| format!("Unsupported {} choice", key.title().1))?;
            let prior = key.read(l, slot)?;
            let (group, title) = key.title();
            let was = key.label(l.pid, prior)?;
            let summary = format!("{group} · {title} · {was} → {value}");
            changes.push(Change {
                key: *key,
                prior,
                wanted,
                summary,
            });
        }
        Ok(Plan {
            pid: l.pid,
            slot,
            changes,
            switches: actuation::Plan::review(l, slot, &self.switches)?,
        })
    }
}
impl Plan {
    pub(in crate::catalog) fn expect_press(
        &self,
        keys: &mut super::buttons::StoredKeys,
    ) -> Result<()> {
        self.switches.expect_press(keys)
    }
    pub fn included(&self) -> impl ExactSizeIterator<Item = &str> {
        self.changes
            .iter()
            .map(|c| c.summary.as_str())
            .chain(self.switches.summary.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .into_iter()
    }
    pub fn same_scope(&self, other: &Plan) -> bool {
        self.pid == other.pid
            && self.switches.same_scope(&other.switches)
            && self
                .changes
                .iter()
                .map(|c| (c.key, c.wanted))
                .eq(other.changes.iter().map(|c| (c.key, c.wanted)))
    }
    pub fn commit(
        &self,
        l: &mut Link,
        mut guard: impl FnMut(&mut Link) -> Result<()>,
    ) -> Result<()> {
        ensure!(self.pid == l.pid, "Different device for analog settings");
        let mut attempted = Vec::new();
        let result = (|| -> Result<()> {
            for c in &self.changes {
                guard(l)?;
                ensure!(
                    c.key.read(l, self.slot)? == c.prior,
                    "{} changed since review",
                    c.key.title().0
                );
                if c.wanted != c.prior {
                    c.key.write(l, self.slot, c.wanted, || attempted.push(c))?;
                }
            }
            self.switches.commit(l, &mut guard)
        })();
        if let Err(err) = result {
            // A SET timeout can be a lost acknowledgement. Restore only
            // values we attempted, and only if another editor hasn't intervened.
            let mut failed = Vec::new();
            for c in attempted.into_iter().rev() {
                let undo = (|| -> Result<()> {
                    guard(l)?;
                    let now = c.key.read(l, self.slot)?;
                    if now != c.prior {
                        ensure!(now == c.wanted, "Changed externally");
                        c.key.write(l, self.slot, c.prior, || {})?;
                    }
                    Ok(())
                })();
                if let Err(e) = undo {
                    failed.push(format!("Could not restore {}: {e:#}", c.key.title().1));
                }
            }
            if !failed.is_empty() {
                return Err(err.context(failed.join("\n")));
            }
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
