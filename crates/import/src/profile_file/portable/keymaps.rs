//! A local keypad switch is meaningful only inside its own numbered bank.
//! Resolve references within the selected file before considering local names.
use super::*;
use crate::{
    bindings::keymaps::Action,
    product::keymaps::{self as maps, Member},
};
#[cfg(test)]
mod tests;

const INCOMPLETE: &str = "Include the linked keymaps or uncheck the switches that use them.";

impl Controls {
    fn member(&self) -> Option<&Member> {
        match self.preferences.get(maps::FIELD)? {
            Preference::Keymap(m) => Some(m),
            _ => None,
        }
    }

    pub(super) fn check_banked_assignment(
        p: &crate::catalog::Product,
        profile: &str,
        shift: bool,
        key: &str,
        a: &crate::product::Assignment,
    ) -> Result<()> {
        let Some(action) = Action::from_binding(&a.binding) else {
            return Self::check_assignment(p, profile, shift, key, a);
        };
        let route = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == key && b.editable(p))
            .and_then(|b| crate::catalog::onboard::inputs::route(p, b));
        ensure!(
            maps::supported(p.model)
                && !shift
                && a.name.is_none()
                && route.is_some_and(|r| {
                    r.local_layers(p.model) && !(r.pulse() && matches!(action, Action::Hold(_)))
                }),
            "Unsupported keymap switch"
        );
        Ok(())
    }

    fn switches(&self) -> impl Iterator<Item = (&str, Action)> {
        self.buttons[0]
            .iter()
            .filter_map(|(input, a)| Some((input.as_str(), Action::from_binding(&a.binding)?)))
    }

    pub(super) fn keymap_options(&self, row: &mut Choice) {
        row.member = self.member().cloned();
        row.switches = self
            .switches()
            .map(|(input, action)| KeymapSwitch {
                input: input.into(),
                action,
                enabled: true,
            })
            .collect();
    }

    pub(super) fn omit_switches(&mut self, row: &Choice) {
        self.buttons[0].retain(|key, a| {
            Action::from_binding(&a.binding).is_none_or(|action| row.keep_switch(key, action))
        });
    }
}

impl Choice {
    pub(super) fn keep_switch(&self, key: &str, action: Action) -> bool {
        !self
            .switches
            .iter()
            .any(|s| !s.enabled && s.input == key && s.action == action)
    }
}

impl Item {
    pub(super) fn check_portable(&self, model: u16) -> Result<()> {
        if let Self::Controls(c) = self {
            for (key, preference) in &c.preferences {
                ensure!(
                    (key == maps::FIELD) == matches!(preference, Preference::Keymap(_)),
                    "Invalid keymap bank name."
                );
            }
            if let Some(m) = c.member() {
                ensure!(
                    maps::supported(model)
                        && !m.bank.trim().is_empty()
                        && m.bank.len() <= 512
                        && !m.bank.chars().any(char::is_control),
                    "Invalid keymap bank name."
                );
                ensure!(
                    (1..=8).contains(&m.id),
                    "Keymap numbers must be between 1 and 8."
                );
            }
            if maps::supported(model) {
                return self.check_on(
                    model,
                    PRODUCTS.get(&model),
                    Controls::check_banked_assignment,
                );
            }
        }
        self.check(model)
    }
}

impl Portable {
    /// Cycles are fine. Each edge takes another user action. Relative
    /// switches, unlike fixed numbers, need the original order and endpoints.
    pub(in crate::profile_file) fn check_links(&self, options: &Options) -> Result<()> {
        if !maps::supported(self.model) {
            return Ok(());
        }
        ensure!(self.profiles.len() == options.rows.len(), "{INCOMPLETE}");
        let rows = self.profiles.iter().zip(&options.rows);
        let mut selected = BTreeMap::<&str, BTreeSet<u8>>::new();
        let mut partial = BTreeSet::new();
        for (item, row) in rows.clone() {
            ensure!(item.name() == row.name, "{INCOMPLETE}");
            let Item::Controls(c) = item else { continue };
            if let Some(m) = c.member() {
                if row.enabled {
                    ensure!(
                        selected.entry(&m.bank).or_default().insert(m.id),
                        "Two profiles use keymap {}. Choose another number.",
                        m.id
                    );
                } else {
                    partial.insert(&m.bank);
                }
            }
        }
        for (index, (item, row)) in rows.enumerate().filter(|(_, (_, row))| row.enabled) {
            let Item::Controls(c) = item else { continue };
            for (_, action) in c.switches().filter(|(key, a)| row.keep_switch(key, *a)) {
                let m = c.member().context(INCOMPLETE)?;
                let ids = selected.get(m.bank.as_str()).context(INCOMPLETE)?;
                let valid = match action {
                    Action::Select(n) | Action::Hold(n) => ids.contains(&n),
                    _ => !partial.contains(&m.bank),
                };
                ensure!(ids.len() >= 2 && valid, "Row {} · {INCOMPLETE}", index + 1);
            }
        }
        Ok(())
    }

    /// Never add members to a local bank by name alone. An exact prior
    /// import can be reused, otherwise allocate one new bank for all members.
    pub(super) fn resolve_banks(
        &mut self,
        lib: &Library,
        messages: &mut Vec<String>,
    ) -> Result<()> {
        // Shared files carry no pending local profile switches. A bank
        // awaiting a decision is a different bank even if its keys match.
        let pending = lib
            .pending_switches
            .iter()
            .filter(|h| h.source.model == self.model)
            .map(|h| h.source.name.as_str())
            .collect::<BTreeSet<_>>();
        self.resolve_banks_with(
            lib,
            |_, name| !pending.contains(name),
            |base, bank| {
                messages.push(format!("Keymaps · {base} → {bank}"));
            },
        )
    }
    pub(super) fn resolve_banks_with(
        &mut self,
        lib: &Library,
        compatible: impl Fn(&str, &str) -> bool,
        mut renamed: impl FnMut(&str, &str),
    ) -> Result<()> {
        let Some(set) = lib
            .products
            .get(&self.model)
            .filter(|_| maps::supported(self.model))
        else {
            return Ok(());
        };
        let mut incoming = BTreeMap::<String, Vec<&mut Controls>>::new();
        for item in &mut self.profiles {
            if let Item::Controls(c) = item
                && let Some(m) = c.member()
            {
                incoming.entry(m.bank.clone()).or_default().push(c);
            }
        }
        let mut reserved: BTreeSet<_> = incoming.keys().cloned().collect();
        let existing = set
            .entries
            .keys()
            .filter_map(|name| maps::member(set, name).map(|m| &m.bank))
            .collect::<BTreeSet<_>>();
        for (base, group) in incoming {
            let mut matched = None;
            for bank in &existing {
                if !numbered_copy(bank, &base) || (**bank != base && reserved.contains(*bank)) {
                    continue;
                }
                let members = maps::members(set, bank)?;
                if members.len() == group.len()
                    && group.iter().all(|source| {
                        let Some(m) = source.member() else {
                            return false;
                        };
                        let Some(name) = members.get(&m.id) else {
                            return false;
                        };
                        if !numbered_copy(name, &source.name) || !compatible(&source.name, name) {
                            return false;
                        }
                        let mut candidate = (*source).clone();
                        candidate.set_bank(bank);
                        candidate.name.clone_from(name);
                        candidate.matches(set)
                    })
                {
                    matched = Some(((*bank).clone(), members));
                    break;
                }
            }
            let (bank, names) = if let Some(prior) = matched {
                prior
            } else {
                let mut bank = base.clone();
                let mut n = 2;
                while existing.contains(&bank) || (bank != base && reserved.contains(&bank)) {
                    bank = numbered(&base, n);
                    n += 1;
                }
                (bank, BTreeMap::new())
            };
            if bank != base {
                renamed(&base, &bank);
            }
            for c in group {
                if let Some(name) = c.member().and_then(|m| names.get(&m.id)) {
                    c.name.clone_from(name);
                }
                c.set_bank(&bank);
            }
            reserved.insert(bank);
        }
        Ok(())
    }
}

impl Controls {
    fn set_bank(&mut self, bank: &str) {
        if let Some(Preference::Keymap(m)) = self.preferences.get_mut(maps::FIELD) {
            m.bank = bank.to_owned();
        }
    }
}

pub(super) fn numbered(base: &str, n: usize) -> String {
    let suffix = format!(" ({n})");
    let end = base.floor_char_boundary(512 - suffix.len());
    format!("{}{suffix}", &base[..end])
}

fn numbered_copy(name: &str, base: &str) -> bool {
    name == base
        || name
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" ("))
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .is_some_and(|n| n >= 2 && name == numbered(base, n))
}
