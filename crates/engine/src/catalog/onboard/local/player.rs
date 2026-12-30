//! Cooperative playback of selected, validated controls. Never run a
//! command, open a file, or start another program from a profile.
pub mod desktop;
mod hold;
#[cfg(test)]
mod tests;
use super::{Result, Rule, ensure, output};
use crate::{
    bindings::{
        ActionKind, MacroPart, Sequence, Step,
        parts::{Layout, layout},
    },
    product::Assignment,
};
use anyhow::{Context, bail};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub(super) enum Key {
    Keyboard(u8),
    Mouse(u8),
    Media(u16),
    Cursor(u16, u16),
    Pad(crate::game_keys::pad::Destination),
}
impl Key {
    fn pulse(self) -> bool {
        matches!(self, Self::Mouse(9 | 10 | 104 | 105) | Self::Cursor(..))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(super) enum Program {
    // A linked profile only runs the subset accepted by Program::compile.
    // Never issue a remembered approval for a device-specific map bank.
    #[serde(skip)]
    Bank(super::maps::Bank),
    #[serde(skip)]
    Layers(Box<[Program; 2]>),
    Modifier,
    Navigate(crate::bindings::keymaps::Action),
    Disabled,
    Chord(Vec<u8>),
    Direct(Key),
    Turbo(Vec<Key>, u8),
    Macro(ActionKind, u8, Vec<Step>),
}

impl Program {
    pub(super) fn standard(&self) -> &Self {
        self.layer(false)
    }
    pub(super) fn layer(&self, shift: bool) -> &Self {
        match self {
            Self::Layers(pair) => &pair[usize::from(shift)],
            other => other,
        }
    }
    pub(super) fn compile(a: &Assignment, macros: &[Sequence]) -> Result<Self> {
        use ActionKind::*;
        let b = &a.binding;
        if !b.kind.is_macro() {
            b.encode()?;
            ensure!(
                a.name.is_none(),
                "Clear the old macro name before assigning a different action"
            );
        }
        if b.kind.is_turbo() {
            ensure!(
                (1..=30).contains(&b.count),
                "Choose 1–30 presses per second"
            );
        }
        match b.kind {
            Disabled => Ok(Self::Disabled),
            Shortcut | TurboKey => {
                let mut keys = (0..8)
                    .filter(|i| b.mods & (1 << i) != 0)
                    .map(|i| 224 + i)
                    .collect::<Vec<u8>>();
                let key = u8::try_from(b.value)?;
                ensure!(
                    output::supports(key) && !keys.contains(&key),
                    "Unsupported shortcut key"
                );
                keys.push(key);
                if b.kind == TurboKey {
                    Ok(Self::Turbo(
                        keys.into_iter().map(Key::Keyboard).collect(),
                        b.count,
                    ))
                } else {
                    Ok(Self::Chord(keys))
                }
            }
            Mouse | TurboMouse => {
                let key = Key::Mouse(u8::try_from(b.value)?);
                if b.kind == TurboMouse {
                    Ok(Self::Turbo(vec![key], b.count))
                } else {
                    Ok(Self::Direct(key))
                }
            }
            DoubleClick => {
                let seq = Sequence {
                    name: String::new(),
                    steps: vec![Step::DoubleClick(true), Step::DoubleClick(false)],
                };
                Ok(Self::Macro(
                    MacroRepeat,
                    1,
                    seq.local_steps(&[], validate_steps)?,
                ))
            }
            Media => {
                ensure!(
                    output::supports_media(b.value),
                    "Unsupported media key on this system"
                );
                Ok(Self::Direct(Key::Media(b.value)))
            }
            MacroRepeat | MacroHeld | MacroToggle | MacroQueue => {
                ensure!(b.count > 0 || b.kind != MacroRepeat, "Invalid repeat count");
                ensure!(
                    b.kind != MacroQueue || (b.count == 1 && b.value == 0 && b.mods == 0),
                    "Invalid queued assignment"
                );
                let name = a.name.as_deref().context("Choose a macro")?;
                let events = mapping_steps(named_macro(name, macros)?, macros)?;
                ensure!(
                    layout(&events)? == Layout::Standard || (b.kind == MacroRepeat && b.count == 1),
                    "Choose Play once. This macro defines its own press and release behavior."
                );
                Ok(Self::Macro(b.kind, b.count, events))
            }
            _ => bail!("Choose an action supported by local playback"),
        }
    }
    /// A phased macro uses the ordinary play-once binding. Check the
    /// compiled rows too, otherwise a wheel pulse can be assigned a hold.
    pub(super) fn check_trigger(&self, pulse: bool) -> Result<()> {
        if pulse && let Self::Macro(_, _, steps) = self {
            ensure!(
                !matches!(steps.first(), Some(Step::Part(MacroPart::Press))),
                "Choose a control that can be held for a phased macro."
            );
        }
        Ok(())
    }
    fn absolute(&self) -> bool {
        matches!(self, Self::Macro(_, _, steps) if steps.iter().any(|s|matches!(s, Step::Cursor(..)|Step::Offset(..)|Step::Foreground(..))))
    }
    fn pointer(&self) -> bool {
        match self {
            Self::Direct(Key::Mouse(_)) => true,
            Self::Turbo(keys, _) => keys.iter().any(|k| matches!(k, Key::Mouse(_))),
            Self::Macro(_, _, steps) => steps.iter().any(|s| {
                matches!(
                    s,
                    Step::Buttons(_)
                        | Step::Wheel(_)
                        | Step::HorizontalWheel(_)
                        | Step::Cursor(..)
                        | Step::Offset(..)
                        | Step::Foreground(..)
                )
            }),
            _ => false,
        }
    }
}

fn named_macro<'a>(name: &str, macros: &'a [Sequence]) -> Result<&'a Sequence> {
    let mut found = macros.iter().filter(|s| s.name == name);
    let root = found.next().context("Missing macro")?;
    ensure!(found.next().is_none(), "Ambiguous macro name");
    Ok(root)
}
fn macro_steps(name: &str, macros: &[Sequence]) -> Result<Vec<Step>> {
    named_macro(name, macros)?.local_steps(macros, validate_steps)
}
fn mapping_steps(draft: &Sequence, macros: &[Sequence]) -> Result<Vec<Step>> {
    // A per-device mapping cannot gain permission to use the clipboard
    // or a desktop service from a macro edit.
    let events = draft.mapped_steps(macros, validate_steps)?;
    ensure!(
        !events
            .iter()
            .any(|s| matches!(s, Step::Text(_) | Step::Audio(_) | Step::Switch(_))),
        "Text, microphone and device controls need a desktop macro shortcut."
    );
    Ok(events)
}
fn validate_steps(events: &[Step], rows: &[usize]) -> Result<()> {
    let row = |i| rows.get(i).copied().unwrap_or(i + 1);
    let span = |start, end| (start..end).map(|i| (row(i), &events[i]));
    let mut units = 0;
    for (i, event) in events.iter().enumerate() {
        if let Step::Text(t) = event {
            units += t.encode_utf16().count();
            ensure!(
                units <= 4096,
                "Row {} · Use at most 4096 Unicode text units after expanding loops and nested macros.",
                row(i)
            );
        }
    }
    match layout(events)? {
        Layout::Standard => validate_section(span(0, events.len())),
        Layout::Sequence => {
            let mut at = 1;
            for section in events[1..].split(|s| matches!(s, Step::Part(_))) {
                ensure!(
                    !section.is_empty(),
                    "Row {} · Each sequence step needs a command.",
                    row(at - 1)
                );
                validate_section(span(at, at + section.len()))?;
                at += section.len() + 1;
            }
            Ok(())
        }
        Layout::Phased => {
            let mut sections = events[1..].split(|s| matches!(s, Step::Part(_)));
            let (press, hold, release) = (
                sections.next().unwrap(),
                sections.next().unwrap(),
                sections.next().unwrap(),
            );
            ensure!(
                press.len() + hold.len() + release.len() > 0,
                "Add a command to a phase."
            );
            // A key may be held from Press to Release. Hold must finish each
            // pass without releasing or taking over the controls from Press.
            let hold_start = press.len() + 2;
            let release_start = hold_start + hold.len() + 1;
            if !press.is_empty() || !release.is_empty() {
                validate_section(span(1, hold_start - 1).chain(span(release_start, events.len())))?;
            }
            if !hold.is_empty() {
                validate_section(span(hold_start, release_start - 1))?;
                let mut held = [false; 256];
                let mut buttons = false;
                let mut media = false;
                for e in press {
                    match *e {
                        Step::Down(k) => held[k as usize] = true,
                        Step::Up(k) => held[k as usize] = false,
                        Step::Buttons(mask) => buttons = mask != 0,
                        Step::Media(code) => media = code != 0,
                        _ => (),
                    }
                }
                if let Some(i) = hold.iter().position(|e| match *e {
                    Step::Down(k) | Step::Up(k) => held[k as usize],
                    Step::Buttons(_) => buttons,
                    Step::Media(_) => media,
                    Step::Text(_) | Step::Audio(_) | Step::Switch(_) => {
                        buttons || media || held.contains(&true)
                    }
                    _ => false,
                }) {
                    bail!(
                        "Row {} · Hold cannot take over an input held between Press and Release.",
                        row(hold_start + i)
                    );
                }
            }
            Ok(())
        }
    }
}
fn validate_section<'a>(events: impl Iterator<Item = (usize, &'a Step)>) -> Result<()> {
    let mut held = [0; 256];
    let mut buttons = [0; 5];
    let mut media = 0;
    let mut action = false;
    for (row, step) in events {
        match *step {
            Step::Down(k) | Step::Up(k) if output::supports(k) => {
                let down = matches!(step, Step::Down(_));
                ensure!(
                    (held[k as usize] != 0) != down,
                    "Unmatched key event on row {row}"
                );
                held[k as usize] = if down { row } else { 0 };
                action = true;
            }
            Step::Buttons(mask @ 0..=31) => {
                for (bit, pressed) in buttons.iter_mut().enumerate() {
                    if mask & (1 << bit) == 0 {
                        *pressed = 0;
                    } else if *pressed == 0 {
                        *pressed = row;
                    }
                }
                action |= mask != 0;
            }
            Step::Media(code) if code == 0 || output::supports_media(code) => {
                media = if code == 0 { 0 } else { row };
                action |= code != 0;
            }
            Step::Wheel(_)
            | Step::HorizontalWheel(_)
            | Step::Cursor(..)
            | Step::Offset(..)
            | Step::Foreground(..) => action = true,
            Step::Text(_) | Step::Audio(_) | Step::Switch(_) => {
                ensure!(
                    held == [0; 256] && media == 0 && buttons == [0; 5],
                    "Release all keys and buttons before the desktop action on row {row}"
                );
                action = true;
            }
            Step::Delay(ms) if ms <= 60_000 => (),
            Step::RandomDelay(low, high) if low <= high && high <= 5000 => (),
            _ => bail!(
                "Row {row} cannot run locally. Use keys, mouse buttons, cursor positions, scrolling, media keys and delays of up to 60 seconds."
            ),
        }
    }
    if let Some(row) = held
        .into_iter()
        .chain(buttons)
        .chain([media])
        .filter(|&r| r != 0)
        .min()
    {
        bail!("Row {row} · Use matched key and button presses and releases");
    }
    ensure!(action, "Use matched key and button presses and releases");
    Ok(())
}

pub(super) struct Devices {
    keyboard: Option<output::Output>,
    pads: crate::game_keys::pad::Digital,
}
impl Sink for Devices {
    fn pressure(&mut self, values: &super::travel::Axes) -> Result<()> {
        #[cfg(windows)]
        if !values.is_empty() {
            super::check_desktop()?;
        }
        self.pads.travel(values)
    }
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        #[cfg(windows)]
        if down {
            super::check_desktop()?;
        }
        match key {
            Key::Pad(d) => self.pads.send(d, down),
            other => self.keyboard.send(other, down),
        }
    }
}
pub(super) fn prepare(rules: &[Rule], selected: u32) -> Result<Devices> {
    let mut programs = rules
        .iter()
        .enumerate()
        .filter(|(i, _)| selected & (1 << i) != 0)
        .flat_map(|(_, r)| match &r.program {
            Program::Bank(bank) => bank.commands.as_slice(),
            other => std::slice::from_ref(other),
        })
        .flat_map(|p| match p {
            Program::Layers(pair) => pair.as_slice(),
            other => std::slice::from_ref(other),
        })
        .filter(|p| !matches!(p, Program::Navigate(_) | Program::Modifier));
    let axes = super::travel::outputs(rules, selected);
    let pads = crate::game_keys::pad::Digital::open(axes.chain(programs.clone().filter_map(
        |p| match p {
            Program::Direct(Key::Pad(target)) => Some(*target),
            _ => None,
        },
    )))?;
    let keyboard = if programs
        .clone()
        .all(|p| matches!(p, Program::Disabled | Program::Direct(Key::Pad(_))))
    {
        None
    } else {
        Some(output::Output::open(
            programs.clone().any(Program::pointer),
            programs.any(Program::absolute),
        )?)
    };
    Ok(Devices { keyboard, pads })
}

pub(super) trait Sink {
    fn send(&mut self, key: Key, down: bool) -> Result<()>;
    fn pressure(&mut self, values: &super::travel::Axes) -> Result<()> {
        ensure!(values.is_empty(), "No controller selected");
        Ok(())
    }
}
impl Sink for Option<output::Output> {
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        let output = self.as_mut().context("No output was selected")?;
        match key {
            Key::Pad(_) => bail!("Controller output unavailable in macros"),
            Key::Keyboard(k) => output.key(k, down),
            Key::Mouse(k) => output.mouse(k, down),
            Key::Media(k) => output.media(k, down),
            Key::Cursor(x, y) => output.cursor(x, y),
        }
    }
}
#[derive(Default)]
struct Voice {
    /// The next sequence command survives a completed press on this voice.
    next_command: usize,
    phase: Option<MacroPart>,
    phase_end: usize,
    physical: bool,
    press_held: Vec<Key>,
    origin: Option<crate::pointer::Geometry>,
    running: bool,
    // A delay can advance the cursor before a held shortcut sends anything.
    // Keep this through repeated iterations until the voice is released.
    dispatched: bool,
    index: usize,
    remaining: u8,
    cancel_on_switch: bool,
    due: Option<Instant>,
    held: Vec<Key>,
}
pub(super) struct Player<S: Sink> {
    sink: S,
    voices: Vec<Voice>,
    owners: BTreeMap<Key, usize>,
    maps: super::maps::Navigation,
    /// Indices, never copies of a potentially large recording. The front
    /// owns playback until its last event, including a trailing delay.
    queue: std::collections::VecDeque<usize>,
}
impl<S: Sink> Player<S> {
    pub(super) fn new(sink: S, count: usize) -> Self {
        Self {
            sink,
            voices: (0..count).map(|_| Voice::default()).collect(),
            owners: BTreeMap::new(),
            maps: Default::default(),
            queue: Default::default(),
        }
    }
    fn change(&mut self, i: usize, key: Key, down: bool) -> Result<()> {
        let voice = &mut self.voices[i];
        if key.pulse() {
            if down {
                self.sink.send(key, true)?;
                voice.dispatched = true;
            }
            return Ok(());
        }
        let count = self.owners.entry(key).or_default();
        let held = &mut voice.held;
        if down {
            if held.contains(&key) {
                return Ok(());
            }
            if *count == 0 {
                self.sink.send(key, true)?;
                voice.dispatched = true;
            }
            *count += 1;
            held.push(key);
        } else if let Some(pos) = held.iter().position(|&k| k == key) {
            if *count == 1 {
                self.sink.send(key, false)?
            }
            *count -= 1;
            held.remove(pos);
        }
        Ok(())
    }
    fn release(&mut self, i: usize) -> Result<()> {
        while let Some(&key) = self.voices[i].held.last() {
            self.change(i, key, false)?;
        }
        self.voices[i] = Voice::default();
        Ok(())
    }
    fn start_part(&mut self, i: usize, steps: &[Step], first: MacroPart, down: bool) -> Result<()> {
        if !down {
            self.voices[i].physical = false;
            let v = &mut self.voices[i];
            if v.phase == Some(MacroPart::Press) && hold::is_chord(steps, v.phase_end) {
                let remaining = &steps[v.index..v.phase_end];
                let last_press = remaining
                    .iter()
                    .rposition(|s| matches!(s, Step::Down(_) | Step::Buttons(_)));
                if let Some(last) = last_press {
                    // A staggered chord must not press another key after
                    // release. An immediate tap can still be waiting for
                    // its first tick when both edges arrive together.
                    if v.index > 1
                        || remaining[..last]
                            .iter()
                            .any(|s| matches!(s, Step::Delay(1..) | Step::RandomDelay(_, 1..)))
                    {
                        return self.release(i);
                    }
                } else {
                    // Only trailing waits remain. Keep the user's release order.
                    v.index = v.phase_end;
                    v.due = None;
                }
            }
            if v.phase == Some(MacroPart::Hold) {
                self.end_hold(i, steps.len())?;
            }
            return Ok(());
        }
        if self.voices[i].physical {
            return Ok(());
        }
        let start = if first == MacroPart::Sequence {
            self.voices[i].next_command
        } else {
            0
        };
        self.release(i)?;
        let end = boundary(steps, start + 1);
        let origin = steps
            .iter()
            .any(|s| matches!(s, Step::Offset(..) | Step::Foreground(..)))
            .then(crate::pointer::current)
            .transpose()?;
        self.voices[i] = Voice {
            origin,
            running: true,
            physical: true,
            index: start + 1,
            phase: Some(first),
            next_command: if end == steps.len() { 0 } else { end },
            phase_end: end,
            ..Default::default()
        };
        Ok(())
    }
    fn end_hold(&mut self, i: usize, end: usize) -> Result<()> {
        let voice = &self.voices[i];
        let extra = voice
            .held
            .iter()
            .copied()
            .filter(|k| !voice.press_held.contains(k))
            .collect::<Vec<_>>();
        for key in extra.into_iter().rev() {
            self.change(i, key, false)?;
        }
        let v = &mut self.voices[i];
        v.running = true;
        v.phase = Some(MacroPart::Release);
        v.index = v.phase_end + 1;
        v.phase_end = end;
        v.due = None;
        Ok(())
    }
    pub(super) fn active_map(&self) -> u8 {
        self.maps.current()
    }
    pub(super) fn shifted(&self) -> bool {
        self.maps.shifted()
    }
    pub(super) fn pressure(&mut self, values: &super::travel::Axes) -> Result<()> {
        self.sink.pressure(values)
    }
    pub(super) fn depth_edge(
        &mut self,
        i: usize,
        row: Option<crate::game_keys::depth::Row>,
    ) -> Result<()> {
        if i >= self.voices.len() {
            if row.is_none() {
                return Ok(());
            }
            self.voices.resize_with(i + 1, Voice::default);
        }
        self.release(i)?;
        if let Some(row) = row {
            for key in row.keys() {
                self.change(i, Key::Keyboard(key), true)?;
            }
        }
        Ok(())
    }

    pub(super) fn step(
        &mut self,
        bank: &super::maps::Bank,
        action: crate::bindings::keymaps::Action,
    ) -> Result<()> {
        if self.maps.step(bank, action)? {
            self.cancel_switched(|_| true)?;
        }
        Ok(())
    }
    fn start_macro(&mut self, i: usize, kind: ActionKind, count: u8, steps: &[Step]) -> Result<()> {
        self.voices[i] = Voice {
            running: true,
            remaining: count,
            cancel_on_switch: matches!(kind, ActionKind::MacroToggle | ActionKind::MacroQueue),
            origin: steps
                .iter()
                .any(|s| matches!(s, Step::Offset(..) | Step::Foreground(..)))
                .then(crate::pointer::current)
                .transpose()?,
            ..Default::default()
        };
        Ok(())
    }
    // Stop latched playback only on keys that just changed meaning.
    // Held keys still belong to their press, and one-shots may finish.
    fn cancel_switched(&mut self, affected: impl Fn(usize) -> bool) -> Result<()> {
        self.queue.retain(|&i| !affected(i));
        for i in 0..self.voices.len() {
            if self.voices[i].cancel_on_switch && affected(i) {
                self.release(i)?;
            }
        }
        Ok(())
    }
    fn layer_changed(&mut self, before: bool) -> Result<()> {
        if before != self.maps.shifted() {
            let layered = self.maps.layered;
            self.cancel_switched(|i| layered & (1 << i) != 0)?;
        }
        Ok(())
    }
    pub(super) fn external_shift(&mut self, down: bool) -> Result<()> {
        let before = self.maps.shifted();
        self.maps.external = down;
        self.layer_changed(before)
    }
    pub(super) fn event(&mut self, i: usize, program: &Program, down: bool) -> Result<()> {
        let program = if matches!(
            program,
            Program::Bank(_) | Program::Layers(_) | Program::Modifier
        ) {
            let was = self.maps.current();
            let shifted = self.maps.shifted();
            let (chosen, changed) = self.maps.key(i, program, down)?;
            if was != 0 && self.maps.current() != was {
                self.cancel_switched(|_| true)?;
            } else {
                self.layer_changed(shifted)?;
            }
            if changed {
                self.release(i)?;
            }
            chosen
        } else {
            program
        };
        match program {
            Program::Bank(_) | Program::Layers(_) => bail!("Nested keymap bank"),
            Program::Navigate(_) | Program::Modifier | Program::Disabled => (),
            Program::Direct(key) => self.change(i, *key, down)?,
            Program::Chord(keys) => {
                if down {
                    for &key in keys {
                        self.change(i, Key::Keyboard(key), true)?;
                    }
                } else {
                    self.release(i)?;
                }
            }
            Program::Turbo(..) => {
                if down {
                    self.voices[i].running = true;
                } else {
                    self.release(i)?;
                }
            }
            Program::Macro(kind, count, steps) => {
                if *kind == ActionKind::MacroQueue {
                    if down {
                        ensure!(self.queue.len() < 32, "Macro queue full. Playback stopped.");
                        self.queue.push_back(i);
                    }
                    return Ok(());
                }
                if let Some(Step::Part(first)) = steps.first() {
                    return self.start_part(i, steps, *first, down);
                }
                if (!down && *kind == ActionKind::MacroHeld)
                    || (down && *kind == ActionKind::MacroToggle && self.voices[i].running)
                {
                    self.release(i)?;
                } else if down && !self.voices[i].running {
                    self.start_macro(i, *kind, *count, steps)?;
                }
            }
        }
        Ok(())
    }

    fn buttons(&mut self, i: usize, mask: u8) -> Result<()> {
        // A row is the complete mouse state for *this* macro. Avoid an
        // accidental chord when going directly from one button to another.
        for down in [false, true] {
            for id in 1..=5 {
                if (mask & (1 << (id - 1)) != 0) == down {
                    self.change(i, Key::Mouse(id), down)?;
                }
            }
        }
        Ok(())
    }

    fn media(&mut self, i: usize, usage: u16) -> Result<()> {
        let current = self.voices[i]
            .held
            .iter()
            .copied()
            .find(|k| matches!(k, Key::Media(_)));
        if let Some(key) = current.filter(|&k| k != Key::Media(usage)) {
            self.change(i, key, false)?;
        }
        if usage != 0 {
            self.change(i, Key::Media(usage), true)?;
        }
        Ok(())
    }

    pub(super) fn tick(&mut self, i: usize, program: &Program, now: Instant) -> Result<()> {
        self.tick_with(i, program, now, |_| {
            bail!("Choose a desktop macro shortcut to type Unicode text.")
        })
    }
    fn tick_with(
        &mut self,
        i: usize,
        program: &Program,
        now: Instant,
        mut desktop: impl FnMut(&Step) -> Result<()>,
    ) -> Result<()> {
        let program = self.maps.pinned(i, program)?;
        if let Program::Turbo(keys, rate) = program {
            let v = &mut self.voices[i];
            if v.running && v.due.is_none_or(|t| now >= t) {
                let down = v.index == 0;
                v.index = usize::from(down);
                // Anchor to the intended half-cycle. Skip missed time after
                // a long pause instead of emitting a burst to catch up.
                let half = Duration::from_nanos(500_000_000 / u64::from(*rate));
                v.due = Some(
                    v.due
                        .map(|t| t + half)
                        .filter(|&t| t > now)
                        .unwrap_or(now + half),
                );
                for index in 0..keys.len() {
                    self.change(
                        i,
                        keys[if down { index } else { keys.len() - 1 - index }],
                        down,
                    )?;
                }
            }
            return Ok(());
        }
        let Program::Macro(kind, _, steps) = program else {
            return Ok(());
        };
        if *kind == ActionKind::MacroQueue {
            if self.queue.front() != Some(&i) {
                return Ok(());
            }
            if !self.voices[i].running {
                self.start_macro(i, *kind, 1, steps)?;
            }
        }
        // Bound work per report so stop, disconnect and other keys stay responsive.
        for _ in 0..32 {
            let v = &mut self.voices[i];
            if !v.running || v.due.is_some_and(|t| now < t) {
                break;
            }
            if let Some(phase) = v.phase
                && v.index == v.phase_end
            {
                match phase {
                    MacroPart::Sequence | MacroPart::Release => {
                        v.running = false;
                        break;
                    }
                    MacroPart::Press => {
                        v.press_held.clone_from(&v.held);
                        v.phase = Some(MacroPart::Hold);
                        v.index += 1;
                        v.phase_end = boundary(steps, v.index);
                        v.next_command = v.index;
                        if !v.physical {
                            self.end_hold(i, steps.len())?;
                        }
                        continue;
                    }
                    MacroPart::Hold => {
                        if v.next_command == v.phase_end {
                            v.running = false;
                        } else {
                            v.index = v.next_command;
                            v.due = Some(now + Duration::from_millis(10));
                        }
                        break;
                    }
                }
            }
            if v.index == steps.len() {
                if *kind == ActionKind::MacroQueue {
                    self.queue.pop_front();
                    self.release(i)?;
                    break;
                }
                if *kind == ActionKind::MacroRepeat {
                    v.remaining -= 1;
                    if v.remaining == 0 {
                        v.running = false;
                        break;
                    }
                }
                v.index = 0;
                v.due = Some(now + Duration::from_millis(10));
                break;
            }
            let event = &steps[v.index];
            v.index += 1;
            match *event {
                Step::Down(k) => self.change(i, Key::Keyboard(k), true)?,
                Step::Up(k) => self.change(i, Key::Keyboard(k), false)?,
                Step::Buttons(mask) => self.buttons(i, mask)?,
                Step::Media(key) => self.media(i, key)?,
                Step::Cursor(x, y) => self.change(i, Key::Cursor(x, y), true)?,
                Step::Foreground(..) | Step::Offset(..) => {
                    let origin = v.origin.context("Missing pointer origin")?;
                    let (x, y) = match steps[v.index - 1] {
                        Step::Foreground(x, y) => origin.foreground(x, y)?,
                        Step::Offset(x, y) => origin.offset(x, y)?,
                        _ => unreachable!(),
                    };
                    self.change(i, Key::Cursor(x, y), true)?;
                }
                Step::Wheel(up) => self.change(i, Key::Mouse(if up { 9 } else { 10 }), true)?,
                Step::HorizontalWheel(right) => {
                    self.change(i, Key::Mouse(if right { 105 } else { 104 }), true)?
                }
                Step::Switch(_) | Step::Audio(_) | Step::Text(_) => {
                    ensure!(v.held.is_empty(), "Release all keys before desktop actions");
                    desktop(&steps[v.index - 1])?;
                    v.dispatched = true;
                    // Return to the foreground/cancellation checks between rows.
                    if cfg!(target_os = "linux") {
                        v.due = Some(Instant::now() + Duration::from_millis(100));
                    }
                    break;
                }
                Step::Delay(1..) | Step::RandomDelay(_, 1..)
                    if !v.physical
                        && v.phase == Some(MacroPart::Press)
                        && hold::is_chord(steps, v.phase_end) =>
                {
                    // A quick chord tap made it to its trailing wait before
                    // the next tick. The trigger is already up.
                    v.index = v.phase_end;
                }
                Step::Delay(ms) => v.due = Some(now + Duration::from_millis(ms.into())),
                Step::RandomDelay(min, max) => v.due = Some(now + random_delay(min, max)?),
                _ => bail!("Invalid local macro"),
            }
        }
        Ok(())
    }
}

fn boundary(steps: &[Step], from: usize) -> usize {
    steps[from..]
        .iter()
        .position(|s| matches!(s, Step::Part(_)))
        .map_or(steps.len(), |n| n + from)
}
fn random_delay(min: u32, max: u32) -> Result<Duration> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; 4];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot choose a random delay"))?;
    let offset = (u64::from(u32::from_le_bytes(bytes)) * u64::from(max - min + 1)) >> 32;
    Ok(Duration::from_millis(u64::from(min) + offset))
}

impl<S: Sink> Player<S> {
    // Finish the worker before returning even when it stopped mid-tick.
    // Drop remains a last resort for unwinding. A failed release must
    // never be converted into a normal focus or cancellation result.
    fn run_checked<T>(mut self, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let result = run(&mut self);
        self.release_all()
            .context("Could not release all keys or buttons after playback.")?;
        result
    }

    pub(super) fn release_all(&mut self) -> Result<()> {
        // The last owner releases shared keys. Continue even when sending
        // one release fails, so a failing button cannot strand a modifier.
        let mut result = self.pressure(&Default::default());
        for voice in &mut self.voices {
            for key in voice.held.drain(..).rev() {
                let Some(owners) = self.owners.get_mut(&key) else {
                    continue;
                };
                if *owners > 1 {
                    *owners -= 1;
                    continue;
                }
                self.owners.remove(&key);
                let mut sent = self.sink.send(key, false);
                if sent.is_err() && !matches!(key, Key::Pad(_)) {
                    // Cancellation has no later tick to retry a declined key-up.
                    sent = self.sink.send(key, false);
                }
                result = result.and(sent);
            }
        }
        result
    }
}
impl<S: Sink> Drop for Player<S> {
    fn drop(&mut self) {
        let _ = self.release_all();
    }
}
