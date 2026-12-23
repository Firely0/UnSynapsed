//! Software maps share one verified set of physical inputs. Every possible
//! output is prepared before the first test. Actions are selected at press
//! time and keep their release even if another button changes the active map.
use super::*;
use crate::{
    bindings::keymaps::Action,
    product::{Profiles, keymaps as maps},
};
use player::Key;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Bank {
    pub start: u8,
    pub order: Vec<u8>,
    pub commands: Vec<Program>,
}
impl Bank {
    fn select(&self, id: u8) -> Result<&Program> {
        self.order
            .iter()
            .position(|x| *x == id)
            .and_then(|i| self.commands.get(i))
            .context("Unknown local keymap.")
    }
}
fn standard(trigger: Trigger) -> Option<Program> {
    Some(match trigger {
        Trigger::Keypad(keypad::CLICK) => Program::Direct(Key::Mouse(3)),
        Trigger::Keypad(keypad::UP) => Program::Direct(Key::Mouse(9)),
        Trigger::Keypad(keypad::DOWN) => Program::Direct(Key::Mouse(10)),
        Trigger::Keypad(n) => Program::Chord(vec![keypad::KEYS.get(n as usize)?.1]),
        Trigger::Stick(name) => Program::Chord(vec![stick::navigation(name)?]),
        _ => return None,
    })
}

pub(super) fn build(
    p: &Product,
    set: &Profiles,
    eight: bool,
    macros: &[Sequence],
    auto: Option<&Automatic>,
) -> Result<Vec<Rule>> {
    let current = maps::member(set, &set.selected).context("Choose a local keymap.")?;
    let members = maps::members(set, &current.bank)?;
    ensure!(
        (2..=8).contains(&members.len()),
        "Add a second map to this bank to enable switching."
    );
    let order = members.keys().copied().collect::<Vec<_>>();
    let mut layers = Vec::new();
    let mut triggers = Vec::new();
    for (id, name) in &members {
        ensure!(
            inputs::stick_preference_for(p, set, name).is_none_or(|m| m == eight),
            "Use the same thumbstick direction mode on every map. Check {name}."
        );
        let (rows, issues) = rules_for(p, set, name, macros, eight, auto);
        ensure!(issues.is_empty(), "Keymap {id} · {}", issues.join("\n"));
        for r in &rows {
            if let Program::Navigate(a) = r.program {
                a.target(*id, &order)
                    .with_context(|| format!("Keymap {id} · {} → {}", r.input, a.label()))?;
            }
            if !triggers.iter().any(|&(t, _)| t == r.trigger) {
                triggers.push((r.trigger, r.input));
            }
        }
        layers.push(rows);
    }
    if triggers.iter().any(|(t, _)| matches!(t, Trigger::Stick(_))) {
        for input in &p.layout().buttons {
            let t = Trigger::Stick(&input.id);
            if inputs::route(p, input) == Some(Route::Stick(eight))
                && !triggers.iter().any(|&(trigger, _)| trigger == t)
            {
                triggers.push((t, &input.label));
            }
        }
    }
    let mut rules = vec![];
    for (trigger, input) in triggers {
        let mut commands = Vec::new();
        let mut lines = Vec::new();
        for (&id, rows) in order.iter().zip(&layers) {
            if let Some(r) = rows.iter().find(|r| r.trigger == trigger) {
                lines.push((id, r.caption.clone()));
                commands.push(r.program.clone());
            } else {
                commands.push(standard(trigger).context("Missing default keypad output.")?);
            }
        }
        rules.push(Rule {
            input,
            caption: if lines.is_empty() {
                Caption::Default(None)
            } else {
                Caption::Bank(lines)
            },
            trigger,
            program: Program::Bank(Bank {
                start: current.id,
                order: order.clone(),
                commands,
            }),
        });
    }
    Ok(rules)
}

/// A new permanent selection supersedes any held maps. Nested temporary
/// maps are released by their own physical button, in either order.
#[derive(Default)]
pub(super) struct Navigation {
    permanent: u8,
    held: Vec<(usize, u8)>,
    pins: [u8; 32],
}
impl Navigation {
    pub fn current(&self) -> u8 {
        self.held.last().map_or(self.permanent, |&(_, id)| id)
    }
    pub fn key<'a>(
        &mut self,
        source: usize,
        bank: &'a Bank,
        down: bool,
    ) -> Result<(&'a Program, bool)> {
        ensure!(source < self.pins.len(), "Invalid keypad input.");
        if self.permanent == 0 {
            self.permanent = bank.start;
        }
        let changed = down && self.pins[source] != 0 && self.pins[source] != self.current();
        if down {
            self.pins[source] = self.current();
        }
        let id = self.pins[source];
        let command = bank.select(id)?;
        if let Program::Navigate(action) = command {
            if down {
                let id = action.target(self.current(), &bank.order)?;
                if matches!(action, Action::Hold(_)) {
                    self.held.push((source, id));
                } else {
                    self.held.clear();
                    self.permanent = id;
                }
            } else {
                self.held.retain(|&(i, _)| i != source);
            }
        }
        Ok((command, changed))
    }
    pub fn pinned<'a>(&self, i: usize, bank: &'a Bank) -> Result<&'a Program> {
        let id = *self.pins.get(i).context("Invalid keypad input.")?;
        bank.select(if id == 0 { bank.start } else { id })
    }
}
