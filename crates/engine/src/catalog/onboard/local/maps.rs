//! Software maps share one verified set of physical inputs. Every possible
//! output is prepared before the first test. Actions are selected at press
//! time and keep their release even if another button changes the active map.
use super::*;
use crate::catalog::units::Unit;
use crate::{
    bindings::keymaps::Action,
    product::{Profiles, keymaps as maps},
};
use player::Key;
use std::{collections::VecDeque, sync::OnceLock};

// Keep shortcut events on the same worker that handles physical map keys. A
// freshly opened bank must never consume presses from the preceding session.
pub(super) struct Steps {
    pub(super) unit: Unit,
    active: OnceLock<Instant>,
    pub(super) wake: OnceLock<crate::wake::Wake>,
    pending: Mutex<VecDeque<(PressTime, Action)>>,
}
impl Steps {
    pub(super) fn new(unit: Unit) -> Self {
        Self {
            unit,
            active: OnceLock::new(),
            wake: OnceLock::new(),
            pending: Mutex::default(),
        }
    }
    pub(super) fn activate(&self) {
        self.active.get_or_init(Instant::now);
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn suspend_queue(&self, duration: Duration) {
        for (at, _) in self.pending.lock().unwrap().iter_mut() {
            *at = at.before_suspend(duration);
        }
    }

    fn timely(&self, at: PressTime) -> bool {
        let now = PressTime::now();
        self.active
            .get()
            .is_some_and(|&start| start <= at.instant())
            && at.instant() <= now.instant()
            && at.age_at(now) < Duration::from_millis(500)
    }
}

impl Session {
    pub fn keymap_unit_current(&self, unit: Option<Unit>) -> bool {
        self.state
            .steps
            .as_ref()
            .is_none_or(|q| Some(q.unit) == unit)
    }

    pub fn can_step(&self, unit: Unit) -> bool {
        self.state.steps.as_ref().is_some_and(|q| q.unit == unit)
            && self.playing()
            && self.armed() != 0
            && !self.state.cancel.load(Ordering::Acquire)
    }

    pub fn step_keymap(&self, lib: &Library, unit: Unit, at: PressTime, action: Action) -> bool {
        let Some(q) = &self.state.steps else {
            return false;
        };
        if !Action::STEPS.contains(&action)
            || !self.can_step(unit)
            || !q.timely(at)
            || !self.current(lib)
        {
            return false;
        }
        let Ok(mut queue) = q.pending.lock() else {
            return false;
        };
        if queue.len() >= 16 {
            return false;
        }
        queue.push_back((at, action));
        true
    }
}

impl Control {
    pub(super) fn wake_map(&self) {
        if let Some(wake) = self.steps.as_ref().and_then(|s| s.wake.get()) {
            wake.now();
        }
    }

    pub(super) fn set_active_map(&self, id: u8) {
        if self.active_map.swap(id.into(), Ordering::AcqRel) != u32::from(id) {
            self.wake_map();
        }
    }

    pub(super) fn advance_keymap(
        &self,
        rules: &[Rule],
        player: &mut Player<impl player::Sink>,
    ) -> Result<()> {
        let Some(steps) = &self.steps else {
            return Ok(());
        };
        // All rules are compiled from the same checked snapshot of the bank.
        let Some(Program::Bank(bank)) = rules.first().map(|r| &r.program) else {
            anyhow::bail!("Choose a local keymap bank first.")
        };
        for _ in 0..16 {
            let Some((at, action)) = steps.pending.lock().ok().and_then(|mut q| q.pop_front())
            else {
                break;
            };
            if !steps.timely(at)
                || !self.playing.load(Ordering::Acquire)
                || self.armed.load(Ordering::Acquire) == 0
                || self.cancel.load(Ordering::Acquire)
            {
                continue;
            }
            player.step(bank, action)?;
            self.set_active_map(player.active_map());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Bank {
    pub start: u8,
    pub order: Vec<u8>,
    pub commands: Vec<Program>,
    pub travel: Vec<Option<crate::game_keys::depth::Rule>>,
}
impl Bank {
    pub(super) fn active_command(&self, current: u8) -> Result<&Program> {
        self.select(if current == 0 { self.start } else { current })
    }
    fn select(&self, id: u8) -> Result<&Program> {
        self.order
            .iter()
            .position(|x| *x == id)
            .and_then(|i| self.commands.get(i))
            .context("Unknown local keymap.")
    }
}
// A replacement test only isolates the checked controls. A modifier
// from another map cannot activate this map's secondary assignments.
pub(super) fn missing_modifier(rules: &[Rule], checked: u32) -> bool {
    let (mut needed, mut selected) = (0u8, 0u8);
    for (i, rule) in rules.iter().take(32).enumerate() {
        if checked & (1 << i) == 0 {
            continue;
        }
        let maps = match &rule.program {
            Program::Bank(bank) => bank.commands.as_slice(),
            command => std::slice::from_ref(command),
        };
        for (j, command) in maps.iter().enumerate() {
            match command {
                Program::Layers(_) => needed |= 1 << j,
                Program::Modifier => selected |= 1 << j,
                _ => (),
            }
        }
    }
    needed & !selected != 0
}

pub(super) fn standard(model: u16, trigger: Trigger) -> Option<Program> {
    Some(match trigger {
        Trigger::Keypad(keypad::CLICK) => Program::Direct(Key::Mouse(3)),
        Trigger::Keypad(keypad::UP) => Program::Direct(Key::Mouse(9)),
        Trigger::Keypad(keypad::DOWN) => Program::Direct(Key::Mouse(10)),
        Trigger::Keypad(n) => Program::Chord(vec![keypad::switches(model).get(n as usize)?.1]),
        Trigger::Stick(name) => Program::Chord(vec![stick::navigation(name)?]),
        Trigger::Special(code) => {
            // Start only from an unambiguous factory key or media action.
            // DPI, system shortcuts and vendor-only defaults require the
            // user to save and approve a Standard action first.
            use crate::bindings::ActionKind::*;
            let (_, id) = inputs::special_keys(model).find(|&(key, _)| key == code)?;
            let binding = crate::product::defaults::binding(model, id, false)?;
            if binding.mods != 0 || !matches!(binding.kind, Disabled | Shortcut | Media | Mouse) {
                return None;
            }
            Program::compile(
                &Assignment {
                    binding,
                    name: None,
                },
                &[],
            )
            .ok()?
        }
        _ => return None,
    })
}

/// An alternate binding on an otherwise untouched key needs its factory
/// action for ordinary presses. Never replace a modifier with its own layer.
pub(super) fn add_shift(model: u16, rules: &mut Vec<Rule>, alt: Rule) -> Result<()> {
    let row = if let Some(row) = rules.iter_mut().find(|r| r.trigger == alt.trigger) {
        if row.program == Program::Modifier {
            return Ok(());
        }
        row
    } else {
        let program =
            standard(model, alt.trigger).context("Save a supported Standard assignment first")?;
        rules.push(Rule {
            input: alt.input,
            caption: fallback(alt.trigger),
            trigger: alt.trigger,
            program,
        });
        rules.last_mut().expect("appended default")
    };
    let base = std::mem::replace(&mut row.program, Program::Disabled);
    let caption = std::mem::replace(&mut row.caption, Caption::Default(None));
    row.program = Program::Layers(Box::new([base, alt.program]));
    row.caption = Caption::Layers(Box::new([caption, alt.caption]));
    Ok(())
}

/// Losing the last approved target must leave a modifier's native key alone.
/// Check the whole bank since an already held modifier can span a switch.
/// Keep isolated keypad and stick buttons available for explicit input tests.
pub(super) fn omit_unused_modifiers(layers: &mut [Vec<Rule>], automatic: bool) {
    if !layers
        .iter()
        .flatten()
        .any(|r| matches!(r.program, Program::Layers(_)))
    {
        for rules in layers {
            rules.retain(|r| {
                r.program != Program::Modifier
                    || !automatic && !matches!(r.trigger, Trigger::Special(_))
            });
        }
    }
}

fn fallback(trigger: Trigger) -> Caption {
    Caption::Default(match trigger {
        Trigger::Stick(id) => stick::navigation(id),
        _ => None,
    })
}

pub(super) fn build(
    p: &Product,
    set: &Profiles,
    eight: bool,
    macros: &[Sequence],
    auto: Option<&Automatic>,
) -> Result<Vec<Rule>> {
    let current =
        maps::member(set, playback_profile(set, auto)).context("Choose a local keymap.")?;
    let members = maps::members(set, &current.bank)?;
    ensure!(
        (2..=8).contains(&members.len()),
        "Add a second map to this bank to enable switching."
    );
    let order = members.keys().copied().collect::<Vec<_>>();
    let mut layers = Vec::new();
    let mut sensors = Vec::new();
    let mut triggers = Vec::new();
    for (id, name) in &members {
        ensure!(
            inputs::stick_preference_for(p, set, name).is_none_or(|m| m == eight),
            "Use the same thumbstick direction mode on every map. Check {name}."
        );
        let (mut rows, issues) = rules_for(p, set, name, macros, eight, auto);
        ensure!(issues.is_empty(), "Keymap {id} · {}", issues.join("\n"));
        let switches = travel::annotate(p, set, name, &mut rows)?;
        ensure!(
            switches.is_empty() || auto.is_none(),
            "Test all maps in Local playback before enabling switch travel."
        );
        sensors.push(switches);
        layers.push(rows);
    }
    omit_unused_modifiers(&mut layers, auto.is_some());
    for (id, rows) in order.iter().zip(&layers) {
        for r in rows {
            if let Program::Navigate(a) = r.program.standard() {
                a.target(*id, &order)
                    .with_context(|| format!("Keymap {id} · {} → {}", r.input, a.label()))?;
            }
            if !triggers.iter().any(|&(t, _)| t == r.trigger) {
                triggers.push((r.trigger, r.input));
            }
        }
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
        let travel = match trigger {
            Trigger::Keypad(n) if sensors.iter().any(|rows| rows.contains_key(&n)) => {
                sensors.iter().map(|rows| rows.get(&n).cloned()).collect()
            }
            _ => vec![],
        };
        let mut commands = Vec::new();
        let mut lines = Vec::new();
        for (&id, rows) in order.iter().zip(&layers) {
            if let Some(r) = rows.iter().find(|r| r.trigger == trigger) {
                lines.push((id, r.caption.clone()));
                commands.push(r.program.clone());
            } else {
                if matches!(trigger, Trigger::Stick(_)) {
                    lines.push((id, fallback(trigger)));
                }
                commands
                    .push(standard(p.model, trigger).context("Missing default keypad output.")?);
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
                travel,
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
    modifiers: u32,
    pub external: bool,
    pub layered: u32,
    pins: [Option<(u8, bool)>; 32],
}
impl Navigation {
    pub(super) fn step(&mut self, bank: &Bank, action: Action) -> Result<bool> {
        ensure!(Action::STEPS.contains(&action), "Unknown local keymap.");
        if self.permanent == 0 {
            self.permanent = bank.start;
        }
        let current = self.current();
        let target = action.target(current, &bank.order)?;
        bank.select(target)?;
        // Next on the last map and Previous on the first are no-ops.
        // Keep temporary selections so the original releases unwind.
        if current == target {
            return Ok(false);
        }
        self.held.clear();
        self.permanent = target;
        Ok(true)
    }
    pub fn current(&self) -> u8 {
        self.held.last().map_or(self.permanent, |&(_, id)| id)
    }
    pub fn shifted(&self) -> bool {
        self.external || self.modifiers != 0
    }

    // Pin both selections on the press. Releasing a modifier or a held map
    // must never change a running macro or release the wrong output key.
    pub fn key<'a>(
        &mut self,
        source: usize,
        program: &'a Program,
        down: bool,
    ) -> Result<(&'a Program, bool)> {
        ensure!(source < self.pins.len(), "Invalid keypad input.");
        if let Program::Bank(bank) = program
            && self.permanent == 0
        {
            self.permanent = bank.start;
        }
        let mut changed = false;
        if down {
            let map = self.current();
            let target = match program {
                Program::Bank(bank) => bank.select(map)?,
                _ => program,
            };
            let layered = matches!(target, Program::Layers(_));
            self.layered = (self.layered & !(1 << source)) | (u32::from(layered) << source);
            let pin = (map, layered && self.shifted());
            changed = self.pins[source].replace(pin).is_some_and(|old| old != pin);
        }
        let command = self.pinned(source, program)?;
        match command {
            Program::Modifier => {
                if down {
                    self.modifiers |= 1 << source;
                } else {
                    self.modifiers &= !(1 << source);
                }
            }
            Program::Navigate(action) => {
                let Program::Bank(bank) = program else {
                    anyhow::bail!("Choose a local keymap bank first.")
                };
                if !down {
                    self.held.retain(|&(i, _)| i != source);
                } else if Action::STEPS.contains(action) {
                    self.step(bank, *action)?;
                } else {
                    let id = action.target(self.current(), &bank.order)?;
                    if matches!(action, Action::Hold(_)) {
                        self.held.push((source, id));
                    } else {
                        self.held.clear();
                        self.permanent = id;
                    }
                }
            }
            _ => {}
        }
        Ok((command, changed))
    }

    pub fn pinned<'a>(&self, i: usize, program: &'a Program) -> Result<&'a Program> {
        if !matches!(
            program,
            Program::Bank(_) | Program::Layers(_) | Program::Modifier
        ) {
            return Ok(program);
        }
        let (id, shift) = self
            .pins
            .get(i)
            .context("Invalid keypad input.")?
            .unwrap_or_default();
        let command = match program {
            Program::Bank(bank) => bank.active_command(id)?,
            _ => program,
        };
        Ok(command.layer(shift))
    }
}
