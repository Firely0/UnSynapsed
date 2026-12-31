//! The Tartarus Pro reports all twenty positions together. Use one temporary
//! travel lease for the whole reviewed bank. Keep the thumb button, wheel and
//! stick on their separate capture path.
use super::*;
use crate::{
    catalog::onboard::actuation::{Key, travel::Selection},
    game_keys::{
        depth::{self, Edge, Rule as TravelRule},
        pad, response,
    },
    input_mode::{Guard, Host},
    product::Profiles,
};

pub(super) const PID: u16 = 0x0244;
pub(super) type Axes = BTreeMap<pad::Destination, u8>;

impl Rule {
    pub fn uses_travel(&self) -> bool {
        matches!(&self.program, Program::Bank(b) if !b.travel.is_empty())
    }
}

pub(super) fn required(rules: &[Rule]) -> u32 {
    rules
        .iter()
        .take(32)
        .enumerate()
        .fold(0, |m, (i, r)| m | (u32::from(r.uses_travel()) << i))
}

pub(super) fn outputs(
    rules: &[Rule],
    selected: u32,
) -> impl Iterator<Item = pad::Destination> + '_ {
    rules.iter().enumerate().flat_map(move |(i, r)| {
        let rows = match &r.program {
            Program::Bank(b) if selected & (1 << i) != 0 => b.travel.as_slice(),
            _ => &[],
        };
        rows.iter().flatten().flat_map(TravelRule::targets)
    })
}

pub(super) fn annotate(
    p: &Product,
    set: &Profiles,
    name: &str,
    rows: &mut Vec<Rule>,
) -> Result<BTreeMap<u8, TravelRule>> {
    let mut sensors = BTreeMap::new();
    let Some(prefs) = set.preferences.get(name).filter(|_| p.pid == PID) else {
        return Ok(sensors);
    };
    let mappings = Mappings::get(prefs)
        .map(|m| m.sensor_rules(p))
        .unwrap_or_default();
    let settings = response::Settings::read(prefs);
    if !mappings.0.is_empty() {
        mappings.validate(p)?;
    }
    if !settings.0.is_empty() {
        settings.validate(p)?;
    }
    let entries = mappings
        .0
        .into_iter()
        .map(|(id, a)| (id, TravelRule::Mapping(a)))
        .chain(
            settings
                .armed(p)
                .map(|(id, k)| (id.to_owned(), TravelRule::Switch(k))),
        );
    for (id, action) in entries {
        let b = p
            .layout()
            .buttons
            .iter()
            .find(|b| b.id == id)
            .context("Missing switch")?;
        let n = depth::sensor(p, b).context("Unknown keypad switch")? - 1;
        let trigger = Trigger::Keypad(n);
        ensure!(
            keypad::position(PID, &b.input) == Some(n)
                && sensors.insert(n, action.clone()).is_none(),
            "Invalid local switch response"
        );
        let original = depth::original(p, b)?;
        ensure!(
            output::supports(original),
            "{} has no native keyboard input here",
            b.label
        );
        for row in action.keyboard_rows() {
            ensure!(
                row.keys().all(output::supports),
                "{} is unavailable on this system",
                row.label()
            );
        }
        let position = rows.iter().position(|r| r.trigger == trigger);
        if matches!(action, TravelRule::Mapping(_)) {
            ensure!(
                !set.entries[name][0].contains_key(&id),
                "{} already has a game action. Choose one assignment or disable its local trigger.",
                b.label
            );
        }
        let row = if let Some(i) = position {
            &mut rows[i]
        } else {
            rows.push(Rule {
                trigger,
                input: &b.label,
                caption: Caption::Default(Some(original)),
                program: maps::standard(PID, trigger).context("Missing default keypad output.")?,
            });
            rows.last_mut().unwrap()
        };
        let target = if matches!(action, TravelRule::Mapping(_)) {
            match &mut row.caption {
                Caption::Layers(layers) => &mut layers[0],
                other => other,
            }
        } else {
            &mut row.caption
        };
        let output = matches!(action, TravelRule::Switch(_)).then(|| Box::new(target.clone()));
        *target = Caption::Travel(action, output);
    }
    Ok(sensors)
}

// Selected digital keys on the main grid come from the same position reports.
// The lease verifies only physical switches with a reviewed travel action.
pub(super) fn split(rules: &[Rule], selected: u32) -> Result<(u32, Option<Selection>)> {
    let mandatory = required(rules);
    if mandatory == 0 {
        return Ok((selected, None));
    }
    ensure!(
        selected & mandatory == mandatory,
        "Test all maps in Local playback before enabling switch travel."
    );
    let mut selection = Selection::default();
    let mut extra = selected;
    for (i, r) in rules.iter().enumerate() {
        let bit = 1 << i;
        if let Trigger::Keypad(n @ 0..=19) = r.trigger {
            extra &= !bit;
            if mandatory & bit != 0 {
                selection.include(n + 1);
            }
        } else {
            ensure!(mandatory & bit == 0, "Unknown keypad switch");
        }
    }
    Ok((extra, Some(selection)))
}

pub(super) struct Input {
    mode: Guard,
    sensor: TravelInput,
    live: Live,
}
impl Input {
    pub(super) fn open(
        host: &Host,
        selection: Selection,
        unit: crate::catalog::units::Unit,
    ) -> Result<Self> {
        ensure!(
            crate::catalog::units::unique_usb(PID)? == unit,
            "Input connection changed"
        );
        let sensor = TravelInput::open(PID)?;
        let mode = host.enter_travel(unit, selection)?;
        mode.check_unit(unit)?;
        Ok(Self {
            mode,
            sensor,
            live: Live::default(),
        })
    }
    pub(super) fn finish(mut self) -> Result<()> {
        self.mode.finish()
    }
    pub(super) fn begin(&mut self) -> Result<()> {
        self.mode.check()?;
        self.live = Live::default();
        let mut bytes = [0; 256];
        for _ in 0..128 {
            if self.sensor.read(&mut bytes)? == 0 {
                return Ok(());
            }
        }
        anyhow::bail!("Release all controls before testing.")
    }

    pub(super) fn drain<S: player::Sink>(
        &mut self,
        rules: &[Rule],
        gates: &mut [Gate],
        ctl: &Control,
        mut player: Option<&mut Player<S>>,
    ) -> Result<()> {
        self.mode.check()?;
        let mut buffer = [0; 256];
        for _ in 0..32 {
            if ctl.cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            let n = self.sensor.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            let Some(positions) = depth::keypad_positions(
                buffer.get(..n).context("Invalid keypad position report")?,
            )?
            else {
                continue;
            };
            self.live
                .frame(rules, gates, ctl, player.as_deref_mut(), positions)?;
        }
        if let Some(p) = player {
            self.live.sync(rules, p)?;
            self.live.expire(rules.len(), p, Instant::now())?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Position {
    motion: response::Motion,
    threshold: Option<Key>,
    strokes: depth::Travel,
    taps: [Option<Instant>; 4],
    wait_for_release: bool,
}
#[derive(Default)]
struct Live {
    active: Option<(u8, bool)>,
    positions: [Position; 20],
    previous: [u16; 20],
    last: Option<Instant>,
    axes: Axes,
    centered: bool,
}
fn selected(bank: &maps::Bank, state: (u8, bool)) -> Result<Option<&TravelRule>> {
    let id = if state.0 == 0 { bank.start } else { state.0 };
    let index = bank
        .order
        .iter()
        .position(|v| *v == id)
        .context("Unknown local keymap.")?;
    let data = bank.travel.get(index).and_then(Option::as_ref);
    if state.1
        && matches!(bank.commands[index], Program::Layers(_))
        && matches!(data, Some(TravelRule::Mapping(_)))
    {
        return Ok(None);
    }
    Ok(data)
}

impl Live {
    fn sync<S: player::Sink>(&mut self, rules: &[Rule], player: &mut Player<S>) -> Result<()> {
        let start = match rules.first().map(|r| &r.program) {
            Some(Program::Bank(b)) => b.start,
            _ => anyhow::bail!("Unknown local keymap."),
        };
        let map = if player.active_map() == 0 {
            start
        } else {
            player.active_map()
        };
        let shifted = player.shifted()
            && rules.iter().any(|r| {
                let Program::Bank(b) = &r.program else {
                    return false;
                };
                b.order.iter().position(|id| *id == map).is_some_and(|i| {
                    matches!(b.travel.get(i), Some(Some(TravelRule::Mapping(_))))
                        && matches!(b.commands[i], Program::Layers(_))
                })
            });
        let active = (map, shifted);
        if self.active == Some(active) {
            return Ok(());
        }
        let was = self.active.replace(active);
        if was.is_none() {
            return Ok(());
        }
        self.axes.clear();
        player.pressure(&self.axes)?;
        for (n, state) in self.positions.iter_mut().enumerate() {
            for row in 0..4 {
                if state.taps[row].is_some() || state.strokes.held[row] {
                    player.depth_edge(rules.len() + 4 * n + row, None)?;
                }
            }
            state.taps = [None; 4];
            state.strokes = depth::Travel::default();
            // A digital press belongs to its original map through key-up.
            // A newly selected axis must return to neutral before it can move.
            if !state.motion.held() {
                state.wait_for_release = self.previous[n] != 0;
                state.motion = response::Motion::default();
                state.threshold = None;
            }
        }
        Ok(())
    }

    fn expire<S: player::Sink>(
        &mut self,
        base: usize,
        player: &mut Player<S>,
        now: Instant,
    ) -> Result<()> {
        for (n, state) in self.positions.iter_mut().enumerate() {
            for (row, deadline) in state.taps.iter_mut().enumerate() {
                if deadline.is_some_and(|at| now >= at) {
                    player.depth_edge(base + n * 4 + row, None)?;
                    *deadline = None;
                }
            }
        }
        ensure!(
            self.last.is_none_or(
                |instant| now.saturating_duration_since(instant) < Duration::from_secs(30)
            ) || self.axes.is_empty()
                && !self
                    .positions
                    .iter()
                    .any(|s| s.motion.held() || s.strokes.held.contains(&true)),
            "Lost continuous switch data. All dynamic keys have been released."
        );
        Ok(())
    }

    fn frame<S: player::Sink>(
        &mut self,
        rules: &[Rule],
        gates: &mut [Gate],
        ctl: &Control,
        mut player: Option<&mut Player<S>>,
        values: [u16; 20],
    ) -> Result<()> {
        if !self.centered {
            self.centered = values.iter().all(|v| *v == 0);
            return Ok(());
        }
        if let Some(p) = player.as_deref_mut() {
            self.sync(rules, p)?;
        }
        let now = Instant::now();
        self.last = Some(now);
        let selected_mask = ctl.replace.load(Ordering::Acquire);
        let mut changed = 0;
        let mut held = 0;
        for (i, rule) in rules.iter().enumerate() {
            if selected_mask & (1 << i) == 0 {
                continue;
            }
            let (Trigger::Keypad(n @ 0..=19), Program::Bank(bank)) = (rule.trigger, &rule.program)
            else {
                continue;
            };
            let state = &mut self.positions[n as usize];
            let value = values[n as usize];
            if state.wait_for_release {
                state.wait_for_release = value != 0;
                continue;
            }
            let target = self
                .active
                .map(|active| selected(bank, active))
                .transpose()?
                .flatten();
            let key = if let Some(k) = state.threshold {
                k
            } else {
                match target {
                    Some(TravelRule::Mapping(_)) => continue,
                    Some(TravelRule::Switch(k)) => *k,
                    None => Key {
                        point: Some(15),
                        ..Default::default()
                    },
                }
            };
            if let Some(edge) = state.motion.update(key, pad::physical(PID, value)) {
                changed |= 1 << n;
                if edge == Edge::Press {
                    held |= 1 << n;
                    state.threshold = Some(key);
                } else {
                    state.threshold = None;
                    if value != 0 && matches!(target, Some(TravelRule::Mapping(_))) {
                        state.wait_for_release = true;
                    }
                }
            }
        }
        if changed != 0 {
            dispatch(
                rules,
                gates,
                ctl,
                player.as_deref_mut(),
                Signal::Keypad,
                Sample::KeypadFrame {
                    changed,
                    held,
                    dirs: None,
                },
            )?;
        }
        let Some(p) = player else {
            self.previous = values;
            return Ok(());
        };
        self.sync(rules, p)?;
        self.previous = values;
        for (state, value) in self.positions.iter_mut().zip(values) {
            if value == 0 {
                state.wait_for_release = false
            }
        }
        self.axes.clear();
        for (i, rule) in rules.iter().enumerate() {
            if selected_mask & (1 << i) == 0 {
                continue;
            }
            let (Trigger::Keypad(n @ 0..=19), Program::Bank(bank)) = (rule.trigger, &rule.program)
            else {
                continue;
            };
            let state = &mut self.positions[n as usize];
            if state.motion.held() || state.wait_for_release {
                continue;
            }
            let Some(TravelRule::Mapping(action)) = selected(bank, self.active.unwrap())? else {
                continue;
            };
            let value = values[n as usize];
            if let Some(mapping) = action.mapping() {
                let strength = mapping.value(PID, pad::physical(PID, value));
                if strength != 0 {
                    self.axes.insert(mapping.target, strength);
                }
            }
            if action.keys().is_some() || action.stages().is_some() {
                let mut events = Vec::new();
                state
                    .strokes
                    .update_mapping(PID, action, value, |row, edge| events.push((row, edge)));
                if let Some(pair) = action.stages() {
                    self.axes
                        .extend(state.strokes.buttons(pair).map(|d| (d, 255)));
                }
                for (row, edge) in events {
                    p.depth_edge(
                        rules.len() + 4 * n as usize + row,
                        if edge == Edge::Release {
                            None
                        } else {
                            action.keyboard_row(row)
                        },
                    )?;
                    state.taps[row] = (edge == Edge::Tap).then(|| now + Duration::from_millis(10));
                }
            }
        }
        p.pressure(&self.axes)
    }
}

#[cfg(test)]
mod tests;
