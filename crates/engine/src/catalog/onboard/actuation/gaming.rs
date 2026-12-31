//! Keyboard Gaming Mode. The LED and the blocked keys are independent.
//! Read the complete selection before a write. The high nibble is macOS
//! state, and the extension can contain settings this version doesn't edit.
use super::*;

const SELECTION: u8 = 0x5a;
const CUSTOM: u8 = 0x5d;
pub fn available(pid: u16) -> bool {
    switch_feature(pid, "gameModeSelection")
}
pub fn custom(pid: u16) -> bool {
    active_table_only(pid) || (available(pid) && switch_feature(pid, "customGameMode"))
}
fn combinations_at(pid: u16, slot: u8) -> bool {
    custom(pid) && (!active_table_only(pid) || slot == 1)
}
pub fn space(pid: u16) -> bool {
    available(pid) && switch_feature(pid, "gameModeSelectionExt")
}
pub(super) fn packet(op: u8) -> bool {
    matches!(op, SELECTION | CUSTOM)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Combo {
    pub first: u8,
    pub second: Option<u8>,
}
pub type Combos = [Option<Combo>; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub tab: Option<bool>,
    pub f4: Option<bool>,
    pub space: Option<bool>,
    pub combos: Option<Combos>,
}
impl Filter {
    pub fn empty(&self) -> bool {
        *self == Self::default()
    }
    pub fn patch(&mut self, delta: &Self) {
        self.tab = delta.tab.or(self.tab);
        self.f4 = delta.f4.or(self.f4);
        self.space = delta.space.or(self.space);
        self.combos = delta.combos.or(self.combos);
    }
    pub fn validate(&self, pid: u16, ids: &BTreeMap<u8, &str>) -> Result<()> {
        if self.empty() {
            return Ok(());
        }
        ensure!(
            (self.tab.is_none() && self.f4.is_none()) || available(pid),
            "This keyboard has no Gaming Mode filter table"
        );
        ensure!(
            self.space.is_none() || space(pid),
            "This route has no Alt + Space filter"
        );
        if let Some(combos) = self.combos {
            ensure!(
                custom(pid),
                "This keyboard has no custom Gaming Mode filter"
            );
            let mut pairs = std::collections::BTreeSet::new();
            for combo in combos.into_iter().flatten() {
                let a = combo.first;
                let b = combo.second.unwrap_or(0);
                ensure!(
                    ids.contains_key(&a)
                        && combo.second.is_none_or(|k| ids.contains_key(&k) && k != a),
                    "Choose one or two different keys for each combination"
                );
                ensure!(
                    pairs.insert((a.min(b), a.max(b))),
                    "That combination is already selected"
                );
            }
        }
        Ok(())
    }
    pub(super) fn local(p: &Product, prefs: &Preferences) -> Self {
        if !available(p.pid) {
            return Self::default();
        }
        let get = |name| {
            ["Gaming Mode", "Gaming mode"]
                .into_iter()
                .find_map(|group| {
                    match prefs.get(&crate::product::preference_key("Customize", group, name)) {
                        Some(Preference::Toggle(on)) => Some(*on),
                        _ => None,
                    }
                })
        };
        let tab = get("Disable Alt + Tab");
        let f4 = get("Disable Alt + F4");
        // A legacy shortcut choice describes the PC shortcut policy.
        // Do not inherit an old block for its unselected counterpart.
        let explicit = tab.is_some() || f4.is_some();
        Self {
            tab: explicit.then_some(tab.unwrap_or(false)),
            f4: explicit.then_some(f4.unwrap_or(false)),
            space: get("Disable Alt + Space").filter(|_| space(p.pid)),
            combos: None,
        }
    }
    fn selection(&self, pid: u16, prior: &[u8]) -> Result<Vec<u8>> {
        // Preserve the Mac shortcuts and any unedited PC flags. The Windows
        // preset always includes the Windows and context-menu keys.
        let mut next = prior.to_vec();
        if self.tab.is_some() || self.f4.is_some() || self.space.is_some() {
            next[1] |= 3;
            for (flag, mask) in [(self.tab, 4), (self.f4, 8)] {
                if let Some(on) = flag {
                    bit(&mut next[1], mask, on);
                }
            }
        }
        if let Some(on) = self.space {
            ensure!(
                space(pid) && next.len() == 3,
                "No extended Gaming Mode reply"
            );
            bit(&mut next[2], 1, on);
        }
        if let Some(combos) = self.combos {
            ensure!(
                custom(pid) && next.len() == 3,
                "No custom Gaming Mode flags"
            );
            for (index, combo) in combos.iter().enumerate() {
                bit(&mut next[2], 2 << index, combo.is_some());
            }
        }
        Ok(next)
    }
}
fn bit(value: &mut u8, mask: u8, on: bool) {
    if on {
        *value |= mask;
    } else {
        *value &= !mask;
    }
}
fn encode(slot: u8, choices: Combos) -> Vec<u8> {
    let mut data = vec![slot];
    for entry in choices {
        data.extend(match entry {
            None => [0, 0, 0],
            Some(Combo { first, second }) => {
                [1 + u8::from(second.is_some()), first, second.unwrap_or(0)]
            }
        });
    }
    data
}
fn decode(row: &[u8], flags: u8) -> Result<Combos> {
    ensure!(row.len() == 10, "Incomplete Gaming Mode key table");
    let mut result = [None; 3];
    for (i, entry) in row[1..].chunks_exact(3).enumerate() {
        result[i] = match entry {
            [0, 0, 0] => None,
            [1, a, 0] => Some(Combo {
                first: *a,
                second: None,
            }),
            [2, a, b] => Some(Combo {
                first: *a,
                second: Some(*b),
            }),
            _ => bail!("Unknown key combination {}", i + 1),
        };
        ensure!(
            (flags & (2 << i) != 0) == result[i].is_some(),
            "Combination {} differs from its activation flag",
            i + 1
        );
    }
    Ok(result)
}
pub(super) fn read(l: &mut Link, slot: u8, op: u8) -> Result<Vec<u8>> {
    let combos = combinations_at(l.pid, slot);
    let len = match op {
        SELECTION if available(l.pid) || combos => 3,
        CUSTOM if combos => 10,
        CUSTOM | SELECTION if active_table_only(l.pid) && slot != 1 => bail!(ACTIVE_TABLE),
        _ => bail!("No such Gaming Mode control"),
    };
    let row = l.request(tx(l, slot)?, 0, op | 128, len, &[slot])?;
    ensure!(
        row.first() == Some(&slot)
            && (row.len() == len as usize
                || (op == SELECTION
                    && row.len() == 2
                    && available(l.pid)
                    && !space(l.pid)
                    && (!combos || active_table_only(l.pid)))),
        "Gaming Mode reply has a different slot or length"
    );
    Ok(row)
}
pub(super) fn payload<'a>(pid: u16, op: u8, prior: &[u8], next: &[u8], data: &'a [u8]) -> &'a [u8] {
    // Some devices only accept a third byte for changes to combo flags.
    if op == SELECTION && !space(pid) && prior.get(2) == next.get(2) {
        &data[..2]
    } else {
        data
    }
}
fn read_combos(
    l: &mut Link,
    slot: u8,
    ids: &BTreeMap<u8, &str>,
    selection: &[u8],
) -> Result<(Combos, Vec<u8>)> {
    let flags = *selection.get(2).context("No custom Gaming Mode flags")?;
    let raw = read(l, slot, CUSTOM)?;
    let combos = decode(&raw, flags)?;
    Filter {
        combos: Some(combos),
        ..Default::default()
    }
    .validate(l.pid, ids)?;
    Ok((combos, raw))
}
impl Plan {
    pub(super) fn review_gaming(&mut self, l: &mut Link, ids: &BTreeMap<u8, &str>) -> Result<()> {
        let target = self.requested.gaming;
        if target.empty() {
            return Ok(());
        }
        let prior = read(l, self.slot, SELECTION)?;
        if let Some(combos) = target.combos {
            let (_, raw) = read_combos(l, self.slot, ids, &prior)?;
            self.packets.push(Packet {
                op: CUSTOM,
                prior: raw,
                next: encode(self.slot, combos),
            });
            self.summary.push(format!(
                "Gaming Mode · {} custom combinations",
                combos.iter().flatten().count()
            ));
        }
        let next = target.selection(l.pid, &prior)?;
        if target.tab.is_some() || target.f4.is_some() || target.space.is_some() {
            let mut shortcuts = vec!["Windows", "Menu"];
            if next[1] & 4 != 0 {
                shortcuts.push("Alt + Tab");
            }
            if next[1] & 8 != 0 {
                shortcuts.push("Alt + F4");
            }
            if space(l.pid) && next[2] & 1 != 0 {
                shortcuts.push("Alt + Space");
            }
            self.summary
                .push(format!("Gaming Mode · Block {}", shortcuts.join(", ")));
        }
        self.packets.push(Packet {
            op: SELECTION,
            prior,
            next,
        });
        Ok(())
    }
}
impl Snapshot {
    pub(super) fn load_gaming(&mut self, l: &mut Link, ids: &BTreeMap<u8, &str>) {
        let slot = self.slot.id;
        let combos = combinations_at(l.pid, slot);
        if custom(l.pid) && !combos {
            self.combo_error = Some(ACTIVE_TABLE.into());
        }
        if !available(l.pid) && !combos {
            return;
        }
        let row = match read(l, slot, SELECTION) {
            Ok(v) => v,
            Err(e) => {
                self.gaming_error = Some(format!("{e:#}"));
                return;
            }
        };
        let filter = &mut self.values.gaming;
        if available(l.pid) {
            filter.tab = Some(row[1] & 4 != 0);
            filter.f4 = Some(row[1] & 8 != 0);
        }
        if space(l.pid) {
            filter.space = Some(row[2] & 1 != 0);
        }
        if combos {
            match read_combos(l, slot, ids, &row) {
                Ok((c, raw)) => {
                    filter.combos = Some(c);
                    self.raw.insert((CUSTOM, 0, 0), raw);
                }
                Err(e) => self.combo_error = Some(format!("{e:#}")),
            }
        }
        self.raw.insert((SELECTION, 0, 0), row);
    }
}
