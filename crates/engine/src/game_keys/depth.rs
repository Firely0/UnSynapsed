//! Local analogue switch actions. Switch addresses, keyboard usages and
//! distances are different namespaces. Never encode this as an onboard mapping.
use super::*;
use crate::{
    bindings::{ActionKind, Binding, key_name},
    catalog::onboard::actuation,
    product::{Input, Preferences, defaults},
};
use anyhow::Context;

pub mod stages;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    Mapping(Action),
    Switch(actuation::Key),
}
impl Rule {
    pub fn stages(&self) -> Option<&stages::Pair> {
        if let Self::Mapping(m) = self {
            m.stages()
        } else {
            None
        }
    }
    pub fn targets(&self) -> impl Iterator<Item = pad::Destination> + '_ {
        self.mapping()
            .map(|m| m.target)
            .into_iter()
            .chain(self.stages().into_iter().flat_map(stages::Pair::targets))
    }
    pub fn keyboard_rows(&self) -> impl Iterator<Item = Row> + '_ {
        self.keys()
            .into_iter()
            .flat_map(|s| s.rows)
            .filter(|row| row.key != 0)
            .chain(
                self.stages()
                    .into_iter()
                    .flat_map(|p| p.stages)
                    .filter_map(|s| s.output.row()),
            )
    }
    pub fn mapping(&self) -> Option<pad::Mapping> {
        match self {
            Self::Mapping(m) => m.mapping(),
            Self::Switch(_) => None,
        }
    }
    pub fn keys(&self) -> Option<&Stroke> {
        match self {
            Self::Mapping(m) => m.keys(),
            Self::Switch(_) => None,
        }
    }
    pub fn output(&self, original: u8, row: usize) -> Result<Vec<u8>> {
        match self {
            Self::Switch(_) => Ok(vec![original]),
            Self::Mapping(m) => Ok(m
                .keyboard_row(row)
                .context("Missing key output")?
                .keys()
                .collect()),
        }
    }
}
/// Tartarus Pro position reports cover its 20 main keys in physical order.
pub fn keypad_positions(report: &[u8]) -> Result<Option<[u16; 20]>> {
    if report.first() != Some(&6) {
        return Ok(None);
    }
    ensure!(
        matches!(report.len(), 21 | 22 | 23 | 24 | 32 | 64),
        "Invalid keypad position report"
    );
    Ok(Some(std::array::from_fn(|i| {
        u16::from(report[i + 1]) * 257
    })))
}

pub const TITLE: &str = "Dynamic Keystroke";
/// A keypad switch position in the live stream is independent of the
/// addresses used for writing onboard keyboard assignments.
pub fn sensor(p: &Product, b: &Input) -> Option<u8> {
    if p.pid == 0x244 {
        return crate::catalog::onboard::keypad::switches(p.pid)
            .iter()
            .take(20)
            .position(|&(id, usage, _)| id == b.input && usage != 57 && usage < 224 && b.enabled)
            .map(|i| i as u8 + 1);
    }
    actuation::address(p, b)
}
pub fn available(p: &Product, b: &Input) -> bool {
    b.layer_editable(p, false)
        && sensor(p, b).is_some()
        && defaults::menu(p.model, &b.id).is_some_and(|menu| menu.has("DYNAMIC_KEY_STROKE"))
}
/// The saved switch table can be reachable over a receiver even though
/// the separate stream of live key distances is only available over USB.
pub fn live(p: &Product) -> bool {
    p.pid == p.model && !p.bluetooth && pad::supported(p.pid)
}
pub fn editable(p: &Product, b: &Input) -> bool {
    live(p) && available(p, b) && original(p, b).is_ok()
}
pub fn original(p: &Product, b: &Input) -> Result<u8> {
    ensure!(
        available(p, b)
            || pad::Port::Controller.available(p, b)
            || pad::Port::Joystick.available(p, b),
        "No analogue action on this input"
    );
    let binding = defaults::binding(p.model, &b.id, false).context("No standard action")?;
    let usage = u8::try_from(binding.value)?;
    ensure!(
        binding.kind == ActionKind::Shortcut
            && binding.mods == 0
            && super::assignments::ordinary_key(usage),
        "Use an ordinary keyboard key for live depth actions"
    );
    Ok(usage)
}
fn field() -> String {
    preference_key("Customize", TITLE, "Mappings")
}
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mappings(pub BTreeMap<String, Action>);

// The original plain four-row object remains a valid file without migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Action {
    Keys(Stroke),
    Pad(pad::Mapping),
    Stages(stages::Pair),
}
impl Action {
    pub fn stages(&self) -> Option<&stages::Pair> {
        if let Self::Stages(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn keyboard_row(&self, row: usize) -> Option<Row> {
        match self {
            Self::Stages(s) => s.stages.get(row)?.output.row(),
            Self::Keys(s) => s.rows.get(row).copied(),
            _ => None,
        }
    }
    pub fn targets(&self) -> impl Iterator<Item = pad::Destination> + '_ {
        self.mapping()
            .map(|m| m.target)
            .into_iter()
            .chain(self.stages().into_iter().flat_map(stages::Pair::targets))
    }
    pub fn keys(&self) -> Option<&Stroke> {
        if let Self::Keys(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn mapping(&self) -> Option<pad::Mapping> {
        if let Self::Pad(m) = self {
            Some(*m)
        } else {
            None
        }
    }
    pub fn title(&self) -> &'static str {
        match self {
            Self::Keys(_) => TITLE,
            Self::Pad(m) => m.target.port().title(),
            Self::Stages(_) => stages::TITLE,
        }
    }
    pub fn summary(&self) -> String {
        match self {
            Self::Keys(s) => s.summary(),
            Self::Pad(m) => m.summary(),
            Self::Stages(s) => s.summary(),
        }
    }
    pub fn available(&self, p: &Product, b: &Input) -> bool {
        match self {
            Self::Keys(_) => available(p, b),
            Self::Pad(m) => m.target.port().available(p, b),
            Self::Stages(s) => s.available(p, b),
        }
    }
    fn validate(&self, model: u16) -> Result<()> {
        match self {
            Self::Keys(s) => s.validate(model),
            Self::Pad(m) => m.validate(model),
            Self::Stages(s) => s.validate(model),
        }
    }
}
impl Mappings {
    pub fn get(prefs: &Preferences) -> Option<&Self> {
        match prefs.get(&field()) {
            Some(Preference::Strokes(map)) => Some(map),
            _ => None,
        }
    }
    pub fn save(self, prefs: &mut Preferences) {
        if self.0.is_empty() {
            prefs.remove(&field());
        } else {
            prefs.insert(field(), Preference::Strokes(self));
        }
    }
    pub fn from_set(set: &Profiles) -> Option<&Self> {
        Self::get(set.preferences.get(&set.selected)?)
    }
    pub fn sensor_rules(&self, p: &Product) -> Self {
        let mut result = self.clone();
        for b in &p.layout().buttons {
            if (pad::digital(p, b) && !matches!(self.0.get(&b.id), Some(Action::Stages(_))))
                || self
                    .0
                    .get(&b.id)
                    .and_then(Action::mapping)
                    .is_some_and(|m| m.uses_legacy_button_curve(p.model))
            {
                result.0.remove(&b.id);
            }
        }
        result
    }
    pub fn validate(&self, p: &Product) -> Result<()> {
        ensure!(
            self.0.len() <= p.layout().buttons.len(),
            "Too many switch assignments"
        );
        let mut addresses = BTreeSet::new();
        let mut outputs = BTreeSet::new();
        for (id, rule) in &self.0 {
            let input = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == *id && rule.available(p, b))
                .context("This key doesn’t support dynamic actions")?;
            if !pad::digital(p, input) || rule.stages().is_some() {
                ensure!(
                    addresses.insert(sensor(p, input).context("Unknown switch")?),
                    "Duplicate dynamic switch"
                );
            }
            rule.validate(p.model)?;
            for target in rule.targets() {
                ensure!(
                    outputs.insert(target),
                    "{} is already assigned to a different key",
                    target.name()
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    #[default]
    None,
    Tap,
    /// Hold from this point until the next one. Adjacent spans join.
    Hold,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub key: u8,
    pub mods: u8,
    pub points: [Trigger; 4],
}
impl Row {
    pub fn binding(&self) -> Binding {
        Binding {
            kind: ActionKind::Shortcut,
            value: self.key.into(),
            mods: self.mods,
            ..Default::default()
        }
    }
    pub fn keys(self) -> impl Iterator<Item = u8> {
        (0..8)
            .filter(move |&i| self.mods & (1 << i) != 0)
            .map(|i| 224 + i)
            .chain([self.key])
    }
    pub fn label(&self) -> String {
        if self.key == 0 {
            return "Choose key".into();
        }
        self.keys().map(key_name).collect::<Vec<_>>().join(" + ")
    }
    pub fn span(&mut self, a: usize, b: usize) {
        let (lo, hi) = (a.min(b), a.max(b));
        if hi >= 4 {
            return;
        }
        if lo == hi {
            self.points[lo] = if self.points[lo] == Trigger::Tap {
                Trigger::None
            } else {
                Trigger::Tap
            };
        } else {
            let remove = self.points[lo..hi].iter().all(|&t| t == Trigger::Hold);
            self.points[lo..hi].fill(if remove { Trigger::None } else { Trigger::Hold });
        }
    }
    fn validate(&self) -> Result<()> {
        if *self == Self::default() {
            return Ok(());
        }
        ensure!(
            self.key != 0 && key_name(self.key) != "?",
            "Choose a keyboard action"
        );
        self.binding().encode()?;
        ensure!(
            self.key < 224 || self.mods & (1 << (self.key - 224)) == 0,
            "Duplicate modifier"
        );
        ensure!(self.points[3] != Trigger::Hold, "A hold needs an end point");
        ensure!(
            self.points != [Trigger::None; 4],
            "Add at least one tap or hold to {}",
            self.label()
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    /// In tenths of a millimetre, ordered by a full press and return.
    pub levels: [u8; 4],
    pub rows: [Row; 4],
}
impl Stroke {
    pub fn new(model: u16) -> Self {
        Self {
            levels: if actuation::maximum(model) == 28 {
                [10, 25, 25, 10]
            } else {
                [12, 35, 35, 12]
            },
            rows: Default::default(),
        }
    }
    pub fn validate(&self, model: u16) -> Result<()> {
        let [a, b, c, d] = self.levels;
        ensure!(
            a < b
                && d < c
                && self
                    .levels
                    .iter()
                    .all(|n| (1..=actuation::maximum(model)).contains(n)),
            "Depths must be in order on each side"
        );
        ensure!(
            self.rows.iter().any(|row| row.key != 0),
            "Choose an output key first"
        );
        for r in &self.rows {
            r.validate()?
        }
        Ok(())
    }
    pub fn summary(&self) -> String {
        self.rows
            .iter()
            .filter(|r| r.key != 0)
            .map(Row::label)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Transitions are pure. The preview cannot emit OS events. A live session
/// can only translate these transitions for a reviewed set of physical keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Press,
    Release,
    Tap,
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Travel {
    pub position: u16,
    pub held: [bool; 4],
}
impl Travel {
    pub fn update_mapping(
        &mut self,
        model: u16,
        action: &Action,
        value: u16,
        mut edge: impl FnMut(usize, Edge),
    ) {
        match action {
            Action::Keys(s) => self.update(s, value, edge),
            Action::Stages(pair) => {
                self.position = value;
                pair.update(model, &mut self.held, value, |i, e| {
                    if pair.stages[i].output.row().is_some() {
                        edge(i, e);
                    }
                });
            }
            Action::Pad(_) => {}
        }
    }
    pub fn buttons<'a>(
        &'a self,
        pair: &'a stages::Pair,
    ) -> impl Iterator<Item = pad::Destination> + 'a {
        pair.stages
            .iter()
            .zip(self.held)
            .filter(|(_, held)| *held)
            .filter_map(|(s, _)| s.output.target())
    }
    pub fn update(&mut self, rule: &Stroke, value: u16, mut edge: impl FnMut(usize, Edge)) {
        let old = std::mem::replace(&mut self.position, value);
        for (i, level) in rule.levels.iter().enumerate() {
            let threshold = u16::from(*level) * actuation::TENTH;
            let crossed = if i < 2 {
                old < threshold && value >= threshold
            } else {
                old >= threshold && value < threshold
            };
            if !crossed {
                continue;
            }
            // Finish the previous chord before starting a new one. If
            // a partial stroke skipped the down-side end of a hold, end
            // it on the first later crossing instead of leaving it down.
            for (row, r) in rule.rows.iter().enumerate() {
                if self.held[row] && r.points[i] != Trigger::Hold {
                    edge(row, Edge::Release);
                    self.held[row] = false;
                }
            }
            for (row, r) in rule.rows.iter().enumerate() {
                if !self.held[row]
                    && r.points[i] == Trigger::Hold
                    && (i == 0 || r.points[i - 1] != Trigger::Hold)
                {
                    self.held[row] = true;
                    edge(row, Edge::Press);
                }
            }
            for (row, r) in rule.rows.iter().enumerate() {
                if r.points[i] == Trigger::Tap {
                    edge(row, Edge::Tap)
                }
            }
        }
        if value == 0 {
            for (row, held) in self.held.iter_mut().enumerate() {
                if std::mem::take(held) {
                    edge(row, Edge::Release)
                }
            }
        }
    }
}
#[cfg(test)]
mod tests;
