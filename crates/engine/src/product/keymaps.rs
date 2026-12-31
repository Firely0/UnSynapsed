//! Local keypad profiles may form a bank of up to eight maps. Numbers
//! stay fixed across renames and removals. Never infer a bank from a
//! name suffix or bind a different map in place of a missing number.
use super::{Preference, Profiles};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FIELD: &str = "Customize/Keymaps/Bank";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub bank: String,
    pub id: u8,
}
pub fn supported(model: u16) -> bool {
    isolated(model) || desktop(model)
}
/// Only these devices have a separate switch reader. A desktop bank
/// must never authorize an input mode, private report or global shortcut.
pub fn isolated(model: u16) -> bool {
    matches!(model, 0x22b | 0x244 | 0x2eb)
}
/// See the factory key diagrams and manual references in docs/legacy-usb.md.
pub fn desktop(model: u16) -> bool {
    matches!(model, 0x0111 | 0x0113 | 0x0201 | 0x0207 | 0x0208)
}
pub fn member<'a>(set: &'a Profiles, name: &str) -> Option<&'a Member> {
    match set.preferences.get(name)?.get(FIELD)? {
        Preference::Keymap(m) => Some(m),
        _ => None,
    }
}
pub fn members(set: &Profiles, bank: &str) -> Result<BTreeMap<u8, String>> {
    ensure!(
        !bank.trim().is_empty() && bank.len() <= 512 && !bank.chars().any(char::is_control),
        "Invalid keymap bank name."
    );
    let mut list = BTreeMap::new();
    for name in set.entries.keys() {
        if let Some(m) = member(set, name)
            && m.bank == bank
        {
            ensure!(
                (1..=8).contains(&m.id),
                "Keymap numbers must be between 1 and 8."
            );
            ensure!(
                list.insert(m.id, name.clone()).is_none(),
                "Two profiles use keymap {}. Choose another number.",
                m.id
            );
        }
    }
    Ok(list)
}
pub fn attach(set: &mut Profiles, name: &str, choice: Option<Member>) -> Result<()> {
    ensure!(
        set.entries.contains_key(name),
        "Choose a saved keypad profile."
    );
    if let Some(m) = choice {
        ensure!(
            (1..=8).contains(&m.id) && members(set, &m.bank)?.get(&m.id).is_none_or(|n| n == name),
            "Choose an unused keymap number."
        );
        set.preferences
            .entry(name.to_owned())
            .or_default()
            .insert(FIELD.into(), Preference::Keymap(m));
    } else {
        if let Some(message) = in_use(set, name) {
            anyhow::bail!(message);
        }
        if let Some(fields) = set.preferences.get_mut(name) {
            fields.remove(FIELD);
        }
    }
    Ok(())
}

pub fn in_use(set: &Profiles, name: &str) -> Option<String> {
    use crate::bindings::keymaps::Action;
    let target = member(set, name)?;
    for (source, layers) in &set.entries {
        if source == name || member(set, source).is_none_or(|m| m.bank != target.bank) {
            continue;
        }
        for (id, a) in &layers[0] {
            if let Some(Action::Select(n) | Action::Hold(n)) = Action::from_binding(&a.binding)
                && n == target.id
            {
                return Some(format!(
                    "{source} · {id} switches to this map. Reassign that button before removing {name}."
                ));
            }
        }
    }
    None
}
