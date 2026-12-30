//! Older keypads emit ordinary keyboard events. Compile just the maps
//! reachable from the chosen profile, under one foreground input review.
//! A selector never looks up names or runs profile settings at playback.
use super::*;
use crate::{bindings::keymaps::Action, product::keymaps};
use std::sync::Arc;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Bank {
    start: u8,
    maps: BTreeMap<u8, (String, Rows)>,
}

impl Table {
    pub(super) fn routes(&self) -> impl Iterator<Item = &Rows> {
        std::iter::once(&self.routing).chain(
            self.banks
                .values()
                .flat_map(|b| b.maps.values().map(|(_, rows)| rows)),
        )
    }

    pub(super) fn routes_mut(&mut self) -> impl Iterator<Item = &mut Rows> {
        std::iter::once(&mut self.routing).chain(
            self.banks
                .values_mut()
                .flat_map(|b| b.maps.values_mut().map(|(_, rows)| rows)),
        )
    }

    fn numbered(&mut self, id: u8) {
        for label in &mut self.labels {
            label.text = format!("{id} · {}", label.text);
        }
        for skipped in &mut self.skipped {
            *skipped = format!("{id} · {skipped}");
        }
        for (_, detail) in &mut self.skipped_devices {
            if let Some(text) = detail {
                *text = format!("{id} · {text}");
            }
        }
    }
}

pub(super) struct Profile<'a> {
    pub name: &'a str,
    map: Option<(u8, &'a [u8])>,
}
impl Profile<'_> {
    pub(super) fn navigation(&self, shift: bool, a: &Assignment) -> Result<Output> {
        ensure!(!shift && a.name.is_none(), "Unsupported keymap switch");
        let action = Action::from_binding(&a.binding).context("Unsupported keymap switch")?;
        let (current, order) = self
            .map
            .context("Add another map under Keymap to use local switching.")?;
        let id = action.target(current, order)?;
        // The trigger stays assigned at the boundary. Neither edge may
        // turn a temporary map into a permanent selection.
        if current == id && Action::STEPS.contains(&action) {
            return Ok(Output::EndOfBank);
        }
        Ok(Output::Navigate {
            id,
            hold: matches!(action, Action::Hold(_)),
        })
    }
}

pub(super) fn compile(
    p: &Product,
    set: &Profiles,
    build: impl Fn(Profile<'_>) -> Result<Table>,
) -> Result<Table> {
    let name = &set.selected;
    let single = || build(Profile { name, map: None });
    if !keymaps::desktop(p.model)
        || !set.entries[name][0]
            .values()
            .any(|a| a.binding.kind == ActionKind::LocalKeymap)
    {
        return single();
    }
    let Some(member) = keymaps::member(set, name) else {
        return single();
    };
    let names = keymaps::members(set, &member.bank)?;
    if names.len() < 2 {
        return single();
    }
    let order: Vec<_> = names.keys().copied().collect();
    let mut bank = Bank {
        start: member.id,
        maps: BTreeMap::new(),
    };
    let mut result = Table::default();
    let mut pending = BTreeSet::from([member.id]);
    // Each of the eight possible numbers is compiled at most once. A cycle,
    // missing destination or skipped rule cannot pull in unrelated profiles.
    while let Some(id) = pending.pop_first() {
        let name = names.get(&id).context("Keymap is missing.")?;
        let mut page = build(Profile {
            name,
            map: Some((id, &order)),
        })?;
        page.numbered(id);
        result.append(page);
        let rows = std::mem::take(&mut result.routing);
        for target in rows.values().flatten().flatten() {
            if let Output::Navigate { id: next, .. } = target
                && *next != id
                && !bank.maps.contains_key(next)
            {
                pending.insert(*next);
            }
        }
        bank.maps.insert(id, (name.clone(), rows));
    }
    // Reserve the union once for approval, overlap checks and device scope.
    // An input absent from the active map passes through, including repeats.
    for (_, rows) in bank.maps.values() {
        for &key in rows.keys() {
            result.routing.entry(key).or_default();
        }
    }
    result.banks.insert(p.pid, bank);
    Ok(result)
}

pub(super) struct Cursor {
    bank: Bank,
    held: Vec<(u8, u8)>,
    programs: Arc<[usize]>,
}
impl Cursor {
    pub(super) fn new(bank: &Bank) -> Self {
        let programs: Vec<_> = bank
            .maps
            .values()
            .flat_map(|(_, rows)| rows.values().flatten().flatten())
            .filter_map(|out| match *out {
                Output::Program(index) => Some(index),
                _ => None,
            })
            .collect();
        Self {
            bank: bank.clone(),
            held: Vec::new(),
            programs: programs.into(),
        }
    }

    fn current(&self) -> u8 {
        self.held.last().map_or(self.bank.start, |&(_, id)| id)
    }

    pub(super) fn outputs(&self, usage: u8) -> [Option<Output>; 2] {
        self.bank
            .maps
            .get(&self.current())
            .and_then(|(_, rows)| rows.get(&usage))
            .copied()
            .unwrap_or_default()
    }

    // Temporary selectors unwind by their source key, even out of order.
    // A permanent selection supersedes all temporary ones.
    pub(super) fn navigate(
        &mut self,
        key: u8,
        down: bool,
        id: u8,
        hold: bool,
        player: Option<&mut OutputBank>,
    ) {
        let before = self.current();
        if !down {
            self.held.retain(|&(source, _)| source != key);
        } else if hold {
            self.held.push((key, id));
        } else {
            self.held.clear();
            self.bank.start = id;
        }
        if before != self.current()
            && let Some(player) = player
        {
            player.map_changed(self.programs.clone());
        }
    }
}
