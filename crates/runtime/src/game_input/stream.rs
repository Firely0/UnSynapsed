//! A depth test observes only explicitly chosen switches. It has no output
//! until every chosen key was seen moving and returning and the user arms it.
//! Window selection stays on the main thread. The sensor thread independently
//! checks focus before every output, including the game executable.
use super::{
    Product, Result, Target,
    depth::{self, Edge, Mappings, Travel},
    ensure, pad, quick, response,
};
use crate::{
    catalog::onboard::{
        actuation::{Key, travel::Selection},
        local::{TravelInput, desktop},
        output,
    },
    input_mode::{Host, Mode},
};
use anyhow::{Context, bail};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Action {
    name: String,
    scan: u8,
    original: u8,
    rule: Rule,
}
pub use depth::Rule;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pid: u16,
    switches: Selection,
    rows: Vec<Action>,
    keep_mapped: bool,
    quiet: BTreeSet<u8>,
    priority: Vec<[usize; 2]>,
    // Physical switch addresses, never virtual output keys. These samples
    // share the selected device's existing pressure report.
    interrupts: Vec<(u8, u16)>,
}
impl Plan {
    pub fn ports(&self) -> BTreeSet<pad::Port> {
        self.rows
            .iter()
            .flat_map(|a| a.rule.targets().map(|t| t.port()))
            .collect()
    }
    pub fn label(&self) -> &'static str {
        if self.rows.iter().all(|a| a.rule.keys().is_some()) {
            depth::TITLE
        } else if self.rows.iter().all(|a| matches!(a.rule, Rule::Switch(_))) {
            "Switch response"
        } else {
            "Analogue assignments"
        }
    }
    pub fn rules(&self) -> impl ExactSizeIterator<Item = (&str, &Rule)> + '_ {
        let mut rows = self.rows.iter().collect::<Vec<_>>();
        rows.sort_by_key(|a| a.scan);
        rows.into_iter().map(|a| (a.name.as_str(), &a.rule))
    }
    pub fn triggers(&self, usage: u8) -> bool {
        self.quiet.contains(&usage)
            || self.rows.iter().any(|a| {
                a.original == usage
                    || a.rule
                        .keyboard_rows()
                        .any(|row| row.keys().any(|key| key == usage))
            })
    }
    pub(super) fn sources(&self) -> impl Iterator<Item = &u8> {
        self.rows
            .iter()
            .filter(|a| {
                !self.keep_mapped
                    || a.rule.targets().next().is_none()
                    || a.rule.keyboard_rows().next().is_some()
            })
            .map(|a| &a.original)
            .chain(&self.quiet)
    }
    pub fn quiet_keys(&self) -> impl Iterator<Item = u8> + '_ {
        self.quiet.iter().copied()
    }
    pub(super) fn keyboard(&mut self, p: &Product, profile: &super::Profiles, pairs: &[[u8; 2]]) {
        let prefs = quick::Keyboard::get(profile);
        let pass = prefs.passthrough || !quick::can_toggle_input(p);
        self.keep_mapped = pass && !prefs.override_mapped;
        self.quiet.clear();
        if pass || self.ports().is_empty() {
            return;
        }
        // The filter is game-scoped. Never mute Escape, modifiers, Tab,
        // function keys, other remaps, a Snap Tap pair or a DKS output.
        // These are *not* additional depth sensors to read or record.
        let assignments = profile.entries.get(&profile.selected);
        for b in &p.layout().buttons {
            if let Ok(key) = depth::original(p, b)
                && super::pair_key(key)
                && output::supports(key)
                && !pairs.iter().flatten().any(|&k| k == key)
                && !assignments.is_some_and(|layers| layers.iter().any(|m| m.contains_key(&b.id)))
                && !self.triggers(key)
            {
                self.quiet.insert(key);
            }
        }
    }
    pub(super) fn configure(
        p: &Product,
        prefs: &crate::product::Preferences,
        pairs: &[[u8; 2]],
    ) -> Result<Option<Self>> {
        super::Pairs(pairs.to_vec()).validate()?;
        let map = Mappings::get(prefs)
            .map(|m| m.sensor_rules(p))
            .unwrap_or_default();
        let mut plan = if map.0.is_empty() {
            Self {
                pid: p.pid,
                switches: Selection::default(),
                rows: Vec::new(),
                keep_mapped: false,
                quiet: BTreeSet::new(),
                priority: Vec::new(),
                interrupts: Vec::new(),
            }
        } else {
            Self::new(p, &map, pairs)?
        };
        let settings = response::Settings::read(prefs);
        if !settings.0.is_empty() {
            settings.validate(p)?;
            for (id, key) in settings.armed(p) {
                let input = p
                    .layout()
                    .buttons
                    .iter()
                    .find(|b| b.id == id)
                    .context("Unknown local key")?;
                let original = depth::original(p, input)?;
                let scan = depth::sensor(p, input).context("Not a pressure switch")?;
                ensure!(
                    output::supports(original),
                    "{} has no local keyboard output",
                    input.label
                );
                ensure!(
                    !plan.triggers(original) && !plan.switches.selected(scan),
                    "{} already has a game action. Choose one assignment or disable its local trigger.",
                    input.label
                );
                plan.switches.include(scan);
                plan.rows.push(Action {
                    name: input.label.clone(),
                    original,
                    scan,
                    rule: Rule::Switch(key),
                });
            }
        }
        if !settings.0.is_empty() {
            let current = crate::catalog::onboard::actuation::Tuning::local(p, prefs);
            for &pair in pairs {
                if pair.iter().any(|&k| plan.switch_row(k).is_some()) {
                    // Both positions come from the same report, even if only
                    // one uses Rapid Trigger. Never combine synthetic edges
                    // with a competing digital event for the second key.
                    let mut rows = [0; 2];
                    for (slot, original) in rows.iter_mut().zip(pair) {
                        if let Some(i) = plan.switch_row(original) {
                            *slot = i;
                            continue;
                        }
                        let input = p
                            .layout()
                            .buttons
                            .iter()
                            .find(|b| depth::original(p, b).ok() == Some(original))
                            .context("Both Snap Tap keys need standard analogue inputs for Rapid Trigger")?;
                        let scan = depth::sensor(p, input).context("Unknown Snap Tap switch")?;
                        ensure!(
                            !plan.triggers(original)
                                && !plan.switches.selected(scan)
                                && output::supports(original),
                            "Snap Tap overlaps a different assignment"
                        );
                        let point = settings
                            .0
                            .get(&input.id)
                            .or_else(|| current.keys.get(&input.id))
                            .and_then(|k| k.point)
                            .unwrap_or_else(|| {
                                crate::catalog::onboard::actuation::standard(p.model)
                            });
                        *slot = plan.rows.len();
                        plan.switches.include(scan);
                        plan.rows.push(Action {
                            name: input.label.clone(),
                            original,
                            scan,
                            rule: Rule::Switch(Key {
                                point: Some(point),
                                ..Default::default()
                            }),
                        });
                    }
                    plan.priority.push(rows);
                }
            }
        }
        if plan.rows.iter().any(|a| a.rule.keys().is_some()) {
            plan.interrupts = crate::game_keys::interrupt::selected(p, prefs)?
                .into_iter()
                .map(|(scan, _, point)| {
                    (
                        scan,
                        u16::from(point) * crate::catalog::onboard::actuation::TENTH,
                    )
                })
                .collect();
        }
        Ok((!plan.rows.is_empty()).then_some(plan))
    }
    fn switch_row(&self, usage: u8) -> Option<usize> {
        self.rows
            .iter()
            .position(|a| a.original == usage && matches!(a.rule, Rule::Switch(_)))
    }
    pub(super) fn new(p: &Product, map: &Mappings, pairs: &[[u8; 2]]) -> Result<Self> {
        map.validate(p)?;
        ensure!(
            p.model == p.pid && !p.bluetooth,
            "Connect this keyboard directly by USB"
        );
        let mut blocked: BTreeSet<u8> = pairs.iter().flatten().copied().collect();
        let mut rows = Vec::new();
        let mut switches = Selection::default();
        for (key, rule) in &map.0 {
            let input = p
                .layout()
                .buttons
                .iter()
                .find(|b| b.id == *key)
                .context("Missing switch")?;
            let scan = depth::sensor(p, input).context("Unknown switch address")?;
            let original = depth::original(p, input)?;
            ensure!(
                blocked.insert(original),
                "{} is already used by another game key",
                input.label
            );
            switches.include(scan);
            rows.push(Action {
                name: input.label.clone(),
                scan,
                original,
                rule: Rule::Mapping(rule.clone()),
            });
        }
        ensure!(!rows.is_empty(), "Choose at least one switch");
        for a in &rows {
            ensure!(
                output::supports(a.original),
                "{} has no native keyboard input here",
                a.name
            );
            for r in a.rule.keyboard_rows() {
                ensure!(
                    r.keys().all(output::supports),
                    "{} is unavailable on this system",
                    r.label()
                );
                ensure!(
                    r.keys().all(|k| k == a.original || !blocked.contains(&k)),
                    "{} is also a game input. Choose a separate output key.",
                    r.label()
                );
            }
        }
        Ok(Self {
            pid: p.pid,
            switches,
            rows,
            keep_mapped: false,
            quiet: BTreeSet::new(),
            priority: Vec::new(),
            interrupts: Vec::new(),
        })
    }
}

/// Earlier boards send eleven byte-sized positions in report 7, newer
/// boards send fifteen big-endian 16-bit positions in report 11.
/// No unrelated switch position leaves this function.
fn decode(pid: u16, report: &[u8], wanted: Selection) -> Result<Option<[u16; 256]>> {
    if pid == 0x244 {
        let Some(positions) = depth::keypad_positions(report)? else {
            return Ok(None);
        };
        let mut values = [0; 256];
        for (index, value) in positions.into_iter().enumerate() {
            if wanted.selected(index as u8 + 1) {
                values[index + 1] = value;
            }
        }
        return Ok(Some(values));
    }
    let legacy = crate::catalog::onboard::actuation::legacy(pid);
    let (id, end, step, valid) = if legacy {
        (7, 23, 2, matches!(report.len(), 23 | 24 | 32 | 64))
    } else {
        (11, 46, 3, matches!(report.len(), 46 | 48 | 64))
    };
    if report.first() != Some(&id) {
        return Ok(None);
    }
    ensure!(valid, "Short or unrecognized depth report");
    let mut values = [0; 256];
    let mut seen = Selection::default();
    for triple in report[1..end].chunks_exact(step) {
        let id = triple[0];
        if id == 0 {
            break;
        }
        if !wanted.selected(id) {
            continue;
        }
        ensure!(!seen.selected(id), "Ambiguous analogue switch report");
        seen.include(id);
        values[usize::from(id)] = if legacy {
            u16::from(triple[1]) * 257
        } else {
            u16::from_be_bytes([triple[1], triple[2]])
        };
    }
    Ok(Some(values))
}
#[derive(Default, Clone, Copy)]
struct Test {
    held: [bool; 4],
    seen: bool,
    returned: bool,
    depth: u16,
}
impl Test {
    fn sample(&mut self, value: u16) {
        self.depth = value;
        self.seen |= value >= crate::catalog::onboard::actuation::TENTH;
        self.returned |= self.seen && value == 0;
    }
    fn ready(self) -> bool {
        self.returned && self.depth == 0
    }
}
struct Shared {
    #[cfg(target_os = "linux")]
    filter: Option<super::linux::wayland::Filter>,
    typing: bool,
    toggle: bool,
    results: Vec<Test>,
    connected: bool,
    stop: bool,
    target: Option<Target>,
    watch: Instant,
    enabled: bool,
    pair_priority: bool,
}
type Status = Arc<Mutex<Shared>>;
pub(super) struct Stream {
    status: Status,
    names: Vec<String>,
    thread: Option<JoinHandle<Result<()>>>,
}
impl Stream {
    pub(super) fn start(plan: Plan, path: Option<PathBuf>, host: Host) -> Result<Self> {
        let names = plan.rows.iter().map(|a| a.name.clone()).collect();
        let status = Arc::new(Mutex::new(Shared {
            #[cfg(target_os = "linux")]
            filter: None,
            typing: false,
            toggle: false,
            results: vec![Test::default(); plan.rows.len()],
            connected: false,
            stop: false,
            target: None,
            watch: Instant::now(),
            enabled: false,
            pair_priority: true,
        }));
        let copy = status.clone();
        let thread = thread::Builder::new()
            .name("game switch travel".into())
            .spawn(crate::catalog::units::scoped(move || {
                run(plan, path.as_deref(), host, copy)
            }))?;
        Ok(Self {
            status,
            names,
            thread: Some(thread),
        })
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn testing(&self) -> Option<Vec<(String, bool, u16)>> {
        let state = self.state();
        if state.enabled {
            return None;
        }
        Some(
            self.names
                .iter()
                .cloned()
                .zip(&state.results)
                .map(|(name, s)| (name, s.ready(), s.depth))
                .collect(),
        )
    }
    pub fn toggle_pending(&self) -> bool {
        self.state().toggle
    }
    pub fn type_instead(&self, typing: bool) {
        let mut s = self.state();
        s.target = None;
        s.typing = typing;
        s.toggle = false;
    }
    pub fn enable(&self) {
        let mut s = self.state();
        if s.connected && s.results.iter().all(|r| r.ready()) {
            s.enabled = true;
        }
    }
    pub(super) fn pair_priority(&self, allowed: bool) {
        self.state().pair_priority = allowed;
    }
    #[cfg(target_os = "linux")]
    pub(super) fn bind(&self, guard: Option<&super::linux::Guard>) {
        let mut s = self.state();
        s.target = None;
        s.filter = guard.and_then(|g| g.filter.clone());
    }
    pub fn poll(&mut self, target: Option<&Target>, update: bool) -> Result<()> {
        if self.thread.as_ref().is_some_and(|t| t.is_finished()) {
            self.stop()?;
            bail!("The keyboard listener ended.");
        }
        let mut s = self.state();
        s.watch = Instant::now();
        if update && s.enabled {
            s.target = target.cloned();
        }
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        self.state().stop = true;
        if let Some(handle) = self.thread.take() {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("Keyboard listener stopped unexpectedly"))??;
        }
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("Keyboard listener cleanup failed: {error:#}");
        }
    }
}

/// A preview has no executable, virtual device or playback target.
pub struct Tester {
    plan: Plan,
    stream: Stream,
}
impl Tester {
    pub fn start(plan: &Plan, worker: &crate::worker::Worker) -> Result<Self> {
        ensure!(
            plan.ports().contains(&pad::Port::Controller),
            "Assign a controller action first."
        );
        let stream = Stream::start(plan.clone(), None, worker.input_mode())?;
        Ok(Self {
            stream,
            plan: plan.clone(),
        })
    }
    pub fn matches(&self, plan: &Plan) -> bool {
        self.plan == *plan
    }
    pub fn stop(&mut self) -> Result<()> {
        self.stream.stop()
    }
    pub fn sample(&mut self) -> Result<pad::Frame> {
        self.stream.poll(None, false)?;
        let state = self.stream.state();
        Ok(self.plan.preview(&state.results))
    }
}
impl Plan {
    fn preview(&self, results: &[Test]) -> pad::Frame {
        let mut values = [0; 256];
        let mut controls = Vec::new();
        let mut buttons = Vec::new();
        for (a, t) in self.rows.iter().zip(results) {
            if let Some(pair) = a.rule.stages() {
                for (s, held) in pair.stages.iter().zip(t.held) {
                    if held {
                        buttons.extend(s.output.target());
                    }
                }
            }
            if let Some(m) = a
                .rule
                .mapping()
                .filter(|m| m.target.port() == pad::Port::Controller)
            {
                controls.push((a.scan, m));
                values[usize::from(a.scan)] = t.depth;
            }
        }
        pad::with_buttons(
            self.pid,
            pad::Port::Controller,
            &controls,
            &values,
            &buttons,
        )
    }
}
fn run(plan: Plan, path: Option<&Path>, host: Host, status: Status) -> Result<()> {
    let sensor = TravelInput::open(plan.pid)?;
    if status.lock().unwrap().stop {
        return Ok(());
    }
    let mut ports = if path.is_some() {
        pad::Output::open(
            plan.pid,
            plan.rows
                .iter()
                .filter_map(|a| a.rule.mapping().map(|m| (a.scan, m))),
            plan.rows
                .iter()
                .filter_map(|a| a.rule.stages())
                .flat_map(depth::stages::Pair::targets),
        )?
    } else {
        vec![]
    };
    let mut mode = host.enter(plan.pid, Mode::Travel(plan.switches))?;
    let result = read(&plan, path, &sensor, &mode, &status, &mut ports);
    drop(ports);
    let restore = mode.finish();
    if let Err(e) = restore {
        bail!("Could not restore keyboard mode. {e:#}");
    }
    result
}

#[derive(Default)]
struct Clock {
    observed: Vec<bool>,
    cancelled: Vec<bool>,
    positions: Vec<Travel>,
    motion: Vec<response::Motion>,
    winners: Vec<Option<usize>>,
    pair_outputs: Vec<[bool; 2]>,
    due: Vec<Option<Instant>>,
}
impl Clock {
    fn new(plan: &Plan) -> Self {
        Self {
            positions: vec![Travel::default(); plan.rows.len()],
            observed: vec![false; plan.interrupts.len()],
            cancelled: vec![false; plan.rows.len()],
            motion: vec![response::Motion::default(); plan.rows.len()],
            winners: vec![None; plan.priority.len()],
            pair_outputs: vec![[false; 2]; plan.priority.len()],
            due: vec![None; plan.rows.len() * 4],
        }
    }
    fn update(
        &mut self,
        plan: &Plan,
        frame: &[u16; 256],
        priority: bool,
        mut emit: impl FnMut(usize, Edge),
    ) {
        let mut rising = [None; 4];
        for (&(scan, threshold), held) in plan.interrupts.iter().zip(&mut self.observed) {
            let down = frame[scan as usize] >= threshold;
            if std::mem::replace(held, down) || !down {
                continue;
            }
            for (i, a) in plan.rows.iter().enumerate() {
                if a.scan == scan || a.rule.keys().is_none() {
                    continue;
                }
                let pos = &mut self.positions[i];
                self.cancelled[i] |= pos.position != 0;
                for (j, pressed) in pos.held.iter_mut().enumerate() {
                    let index = i * 4 + j;
                    if std::mem::take(pressed) || self.due[index].is_some() {
                        self.due[index] = None;
                        emit(index, Edge::Release);
                    }
                }
            }
        }
        for (index, (pos, action)) in self.positions.iter_mut().zip(&plan.rows).enumerate() {
            if self.cancelled[index] {
                if frame[usize::from(action.scan)] == 0 {
                    self.cancelled[index] = false;
                    *pos = Travel::default();
                }
                continue;
            }
            if let Rule::Switch(settings) = action.rule {
                let mm = pad::physical(plan.pid, frame[usize::from(action.scan)]);
                if let Some(edge) = self.motion[index].update(settings, mm) {
                    if let Some(i) = plan.priority.iter().position(|pair| pair.contains(&index)) {
                        if edge == Edge::Press {
                            rising[i] = Some(index);
                        }
                    } else {
                        emit(index * 4, edge);
                    }
                }
                continue;
            }
            if let Rule::Mapping(rule) = &action.rule {
                pos.update_mapping(plan.pid, rule, frame[usize::from(action.scan)], |row, e| {
                    emit(index * 4 + row, e)
                });
            }
        }
        for (i, [a, b]) in plan.priority.iter().copied().enumerate() {
            let held = [self.motion[a].held(), self.motion[b].held()];
            let next = match held {
                [false, false] => None,
                [true, false] => Some(a),
                [false, true] => Some(b),
                [true, true] => rising[i].or(self.winners[i]),
            };
            self.winners[i] = next;
            let desired = if priority {
                [next == Some(a), next == Some(b)]
            } else {
                held
            };
            // Release all losing outputs before making any new ones.
            let previous = self.pair_outputs[i];
            for (j, row) in [a, b].into_iter().enumerate() {
                if previous[j] && !desired[j] {
                    emit(row * 4, Edge::Release);
                }
            }
            for (j, row) in [a, b].into_iter().enumerate() {
                if !previous[j] && desired[j] {
                    emit(row * 4, Edge::Press);
                }
            }
            self.pair_outputs[i] = desired;
        }
    }
    fn event(&mut self, index: usize, edge: Edge, now: Instant) {
        self.due[index] = (edge == Edge::Tap).then(|| now + Duration::from_millis(10));
    }
    fn expire(&mut self, now: Instant, mut release: impl FnMut(usize) -> Result<()>) -> Result<()> {
        for (i, t) in self.due.iter_mut().enumerate() {
            if t.is_some_and(|v| v <= now) {
                release(i)?;
                *t = None;
            }
        }
        Ok(())
    }
}
fn read(
    plan: &Plan,
    path: Option<&Path>,
    sensor: &TravelInput,
    mode: &crate::input_mode::Guard,
    status: &Status,
    ports: &mut [pad::Output],
) -> Result<()> {
    let emits_keys = plan
        .rows
        .iter()
        .any(|a| matches!(a.rule, Rule::Switch(_)) || a.rule.keyboard_rows().next().is_some());
    let mut bank = None;
    let mut clock = Clock::new(plan);
    let mut events = Vec::new();
    let mut buttons = Vec::new();
    let mut current = None;
    let mut latest = [0; 256];
    let mut neutral = false;
    let start = Instant::now();
    let mut buffer = [0; 256];
    let mut last = Instant::now();
    let mut chord = super::typing::Chord::default();
    loop {
        let (target, paused, pair_priority) = {
            let s = status.lock().unwrap();
            if s.stop {
                return Ok(());
            }
            ensure!(
                s.watch.elapsed() < Duration::from_secs(4),
                "The app stopped responding"
            );
            ensure!(
                s.enabled || start.elapsed() < Duration::from_secs(90),
                "Depth test timed out. Press and release each selected switch."
            );
            let target = s.target.clone();
            #[cfg(target_os = "linux")]
            let target = target.filter(|_| s.filter.as_ref().is_none_or(|f| f.ready()));
            (target, s.typing || s.toggle, s.pair_priority)
        };
        mode.check()?;
        let focused = target.filter(|t| path.is_some() && t.focused());
        let watch = super::typing::supported(plan.pid) && focused.is_some();
        let mut selected = chord.observe(plan.switches, watch);
        if current.is_some() {
            for &(scan, _) in &plan.interrupts {
                selected.include(scan);
            }
        }
        let target = focused.as_ref().filter(|_| !paused).cloned();
        if target != current {
            bank = None;
            for port in ports.iter_mut() {
                port.clear()?;
            }
            clock = Clock::new(plan);
            neutral = false;
            if let Some(ref t) = target {
                ensure!(
                    path.is_some_and(|path| t.matches_program(path)),
                    "The game changed"
                );
                if emits_keys {
                    let muted = plan.sources().copied().collect::<Vec<_>>();
                    bank = Some(desktop::key_voices(plan.rows.len() * 4, t.window, &muted)?);
                }
            }
            current = target;
        }
        let mut idle = false;
        for _ in 0..32 {
            let n = sensor.read(&mut buffer)?;
            if n == 0 {
                idle = true;
                break;
            }
            let Some(mut frame) = decode(
                plan.pid,
                buffer.get(..n).context("Unknown keyboard report")?,
                selected,
            )?
            else {
                continue;
            };
            last = Instant::now();
            if watch
                && chord.take(&mut frame)
                && focused
                    .as_ref()
                    .is_some_and(|t| path.is_some_and(|path| t.matches_program(path)))
            {
                let mut s = status.lock().unwrap();
                if s.enabled && s.target == focused {
                    s.toggle = true;
                }
                break;
            }
            latest = frame;
            if current.is_some() && neutral {
                events.clear();
                clock.update(plan, &latest, pair_priority, |i, e| events.push((i, e)));
                buttons.clear();
                if !ports.is_empty() {
                    for (position, a) in clock.positions.iter().zip(&plan.rows) {
                        if let Some(pair) = a.rule.stages() {
                            buttons.extend(position.buttons(pair));
                        }
                    }
                }
                for port in ports.iter_mut() {
                    port.update(&latest, &buttons, || {
                        current
                            .as_ref()
                            .is_some_and(|t| path.is_some_and(|path| t.matches_program(path)))
                    })?;
                }
                let Some(output) = bank.as_mut() else {
                    continue;
                };
                for &(i, edge) in &events {
                    if edge == Edge::Release {
                        output(i, &[])?;
                    } else {
                        ensure!(
                            current
                                .as_ref()
                                .is_some_and(|t| path.is_some_and(|path| t.matches_program(path))),
                            "The game lost focus"
                        );
                        let a = &plan.rows[i / 4];
                        let keys = a.rule.output(a.original, i % 4)?;
                        output(i, &keys)?;
                    }
                    clock.event(i, edge, Instant::now());
                }
            } else if current.is_some() {
                neutral = plan.rows.iter().all(|a| latest[usize::from(a.scan)] == 0);
            } else {
                let mut s = status.lock().unwrap();
                if s.enabled {
                    continue;
                }
                s.connected = true;
                for (test, a) in s.results.iter_mut().zip(&plan.rows) {
                    test.sample(latest[usize::from(a.scan)]);
                    if let Some(pair) = a.rule.stages() {
                        pair.update(plan.pid, &mut test.held, test.depth, |_, _| {});
                    }
                }
            }
        }
        if let Some(output) = bank.as_mut() {
            clock.expire(Instant::now(), |i| output(i, &[]))?;
        }
        if current.is_some() {
            if idle && !neutral {
                neutral = plan.rows.iter().all(|a| latest[usize::from(a.scan)] == 0);
            }
            ensure!(
                last.elapsed() < Duration::from_secs(30)
                    || (!clock.positions.iter().any(|p| p.held.contains(&true))
                        && !clock.motion.iter().any(response::Motion::held)
                        && !ports.iter().any(pad::Output::active)),
                "Lost continuous switch data. All dynamic keys have been released."
            );
        }
        if idle {
            thread::park_timeout(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::PRODUCTS,
        game_input::{Change, Config, State},
        product::Profiles,
    };
    #[test]
    fn fixed_keypad_slots_and_huntsman_reports_drive_only_reviewed_switches() -> Result<()> {
        use crate::catalog::onboard::actuation::Rapid;
        for pid in [580, 614, 642] {
            let p = &PRODUCTS[&pid];
            let mut keys = response::Settings::default();
            keys.0.insert(
                "KEY_W".into(),
                Key {
                    point: Some(22),
                    rapid: Some(Rapid {
                        enabled: true,
                        up: 2,
                        down: 4,
                    }),
                    release: None,
                },
            );
            let mut set = Profiles::default();
            let prefs = set.preferences.entry(set.selected.clone()).or_default();
            keys.save(p, prefs)?;
            let duel = Plan::configure(p, prefs, &[[26, 4]])?.unwrap();
            assert_eq!(duel.priority.len(), 1);
            let [w, a] = duel.priority[0];
            let mut motion = Clock::new(&duel);
            let mut changes = Vec::new();
            for (u, v) in [
                (0, 0),
                (65535, 0),
                (65535, 65535),
                (65535, 65535),
                (65535, 0),
                (0, 0),
            ] {
                let mut frame = [0; 256];
                frame[usize::from(duel.rows[w].scan)] = u;
                frame[usize::from(duel.rows[a].scan)] = v;
                motion.update(&duel, &frame, true, |row, edge| {
                    changes.push((row / 4, edge))
                });
            }
            assert_eq!(
                changes,
                [
                    (w, Edge::Press),
                    (w, Edge::Release),
                    (a, Edge::Press),
                    (a, Edge::Release),
                    (w, Edge::Press),
                    (w, Edge::Release)
                ]
            );
            let mut clock = Clock::new(&duel);
            let mut frame = [0; 256];
            let mut edges = Vec::new();
            frame[usize::from(duel.rows[w].scan)] = 65535;
            clock.update(&duel, &frame, false, |r, e| edges.push((r / 4, e)));
            frame[usize::from(duel.rows[a].scan)] = 65535;
            clock.update(&duel, &frame, false, |r, e| edges.push((r / 4, e)));
            assert_eq!(edges, [(w, Edge::Press), (a, Edge::Press)]);
            edges.clear();
            clock.update(&duel, &frame, true, |r, e| edges.push((r / 4, e)));
            assert_eq!(edges, [(w, Edge::Release)]);
            edges.clear();
            clock.update(&duel, &frame, false, |r, e| edges.push((r / 4, e)));
            assert_eq!(edges, [(w, Edge::Press)]);
            edges.clear();
            clock.update(&duel, &[0; 256], false, |r, e| edges.push((r / 4, e)));
            assert_eq!(edges, [(w, Edge::Release), (a, Edge::Release)]);
            let plan = Config::saved(p, Some(&set))?.travel.unwrap();
            assert_eq!(plan.sources().copied().collect::<Vec<_>>(), vec![26]);
            let scan = plan.rows[0].scan;
            if pid == 580 {
                assert_eq!(scan, 8);
            }
            let mut timer = Clock::new(&plan);
            let mut events = Vec::new();
            for level in [0u8, 50, 160, 145, 120, 185, 0] {
                let mut bytes = vec![0; 32];
                if pid == 580 {
                    bytes[0] = 6;
                    bytes[1] = 250;
                    bytes[8] = level;
                    bytes[20] = 170;
                } else {
                    bytes[..3].copy_from_slice(&[7, scan, level]);
                }
                let pos = decode(pid, &bytes, plan.switches)?.unwrap();
                assert_eq!(
                    pos.iter().filter(|&&n| n > 0).count(),
                    usize::from(level > 0)
                );
                timer.update(&plan, &pos, true, |id, e| events.push((id, e)));
            }
            assert_eq!(
                events,
                [
                    (0, Edge::Press),
                    (0, Edge::Release),
                    (0, Edge::Press),
                    (0, Edge::Release)
                ]
            );
            assert_eq!(plan.rows[0].rule.output(26, 0)?, vec![26]);
        }
        let mut only = Selection::default();
        only.include(20);
        let mut report = [6u8; 21];
        report[20] = 255;
        assert_eq!(decode(580, &report, only)?.unwrap()[20], 65535);
        assert!(decode(580, &report[..20], only).is_err());
        assert!(decode(614, &report, only)?.is_none());
        Ok(())
    }
    fn plan() -> Plan {
        let mut map = Mappings::default();
        let mut rule = depth::Stroke::new(719);
        rule.rows[0].key = 7;
        rule.rows[0].span(0, 3);
        rule.rows[1].key = 8;
        rule.rows[1].span(1, 1);
        map.0.insert("KEY_A".to_string(), depth::Action::Keys(rule));
        Plan::new(&PRODUCTS[&719], &map, &[]).unwrap()
    }
    #[test]
    fn dynamic_interruption_ends_holds_and_taps_until_full_release() -> Result<()> {
        use crate::{catalog::onboard::actuation::behavior::Interrupt, game_keys::interrupt};
        let p = &PRODUCTS[&0x2eb];
        let keys = interrupt::keys(p);
        let input = p
            .layout()
            .buttons
            .iter()
            .find(|b| depth::available(p, b) && depth::original(p, b).is_ok())
            .unwrap();
        let scan = depth::sensor(p, input).unwrap();
        let mut others = keys.keys().copied().filter(|s| *s != scan);
        let selected = others.next().unwrap();
        let ignore = others.next().unwrap();
        let mut map = Mappings::default();
        let mut rule = depth::Stroke::new(p.pid);
        rule.rows[0].key = 27;
        rule.rows[0].span(0, 3);
        rule.rows[1].key = 28;
        rule.rows[1].span(1, 1);
        map.0.insert(input.id.clone(), depth::Action::Keys(rule));
        let mut prefs = crate::product::Preferences::default();
        map.save(&mut prefs);
        interrupt::save(
            p,
            &mut prefs,
            Interrupt {
                enabled: true,
                dedicated: true,
                keys: vec![selected],
            },
        )?;
        let plan = Plan::configure(p, &prefs, &[])?.unwrap();
        assert_eq!(plan.interrupts.len(), 1);
        assert!(!plan.switches.selected(selected));
        let mut clock = Clock::new(&plan);
        let mut read = |depth: u16, other: u8| {
            let mut frame = [0; 256];
            frame[scan as usize] = depth;
            if other != 0 {
                frame[other as usize] = 65535;
            }
            let mut events = vec![];
            clock.update(&plan, &frame, true, |i, edge| events.push((i, edge)));
            for &(i, edge) in &events {
                clock.event(i, edge, Instant::now())
            }
            events
        };
        assert_eq!(read(65535, 0), [(0, Edge::Press), (1, Edge::Tap)]);
        assert!(read(65535, ignore).is_empty());
        assert_eq!(
            read(65535, selected),
            [(0, Edge::Release), (1, Edge::Release)]
        );
        assert!(read(9000, 0).is_empty());
        assert!(read(65535, 0).is_empty());
        assert!(read(0, 0).is_empty());
        assert_eq!(read(65535, 0), [(0, Edge::Press), (1, Edge::Tap)]);
        Ok(())
    }

    #[test]
    fn second_stage_can_share_one_sample_with_keyboard_and_controller() -> Result<()> {
        use depth::stages::{Output, Pair};
        use pad::{Control, Destination};
        let p = &PRODUCTS[&719];
        let button = Destination::Controller(Control::A);
        let mut map = Mappings::default();
        let mut pair = Pair::new(p.model, 27);
        pair.stages[1].output = Output::Button(button);
        map.0
            .insert("KEY_W".into(), depth::Action::Stages(pair.clone()));
        let plan = Plan::new(p, &map, &[])?;
        assert_eq!(plan.ports(), BTreeSet::from([pad::Port::Controller]));
        assert!(plan.triggers(27));
        assert!(Plan::new(p, &map, &[[27, 28]]).is_err());
        let mut frame = [0; 256];
        let mut clock = Clock::new(&plan);
        let mut keys = vec![];
        let mut sample = Test::default();
        for (depth, expected) in [(0, 0), (22000, 0), (65535, Control::A.bit()), (0, 0)] {
            frame[plan.rows[0].scan as usize] = depth;
            clock.update(&plan, &frame, true, |i, e| keys.push((i, e)));
            let position = &clock.positions[0];
            let buttons = position.buttons(&pair).collect::<Vec<_>>();
            sample.sample(depth);
            pair.update(p.pid, &mut sample.held, depth, |_, _| {});
            let preview = plan.preview(&[sample]);
            assert_eq!(preview.buttons, u32::from(expected));
            assert_eq!(
                preview,
                pad::with_buttons(p.pid, pad::Port::Controller, &[], &frame, &buttons)
            );
        }
        assert_eq!(keys, [(0, Edge::Press), (0, Edge::Release)]);
        map.0.insert(
            "KEY_D".into(),
            depth::Action::Pad(pad::Mapping::new(p.model, button)),
        );
        assert!(Plan::new(p, &map, &[]).is_err());
        Ok(())
    }

    #[test]
    fn disabling_passthrough_does_not_change_the_override_or_watch_more_sensors() -> Result<()> {
        let p = &PRODUCTS[&719];
        let mut profile = Profiles::default();
        quick::Quick::Movement.set(p, &mut profile, true)?;
        let config = Config::saved(p, Some(&profile))?;
        let mut kept = quick::Keyboard::get(&profile);
        kept.override_mapped = false;
        kept.passthrough = false;
        kept.save(&mut profile);
        let mut quiet = Config::saved(p, Some(&profile))?;
        let plan = quiet.travel.as_mut().unwrap();
        assert_eq!(plan.switches, config.travel.as_ref().unwrap().switches);
        assert_eq!(plan.rows.len(), 4);
        plan.keyboard(p, &profile, &[[16, 17]]);
        assert!(plan.triggers(5) && plan.triggers(26));
        assert!(!plan.triggers(16) && !plan.triggers(17));
        for safe in [41, 43, 61, 76, 224, 226, 227] {
            assert!(!plan.triggers(safe));
        }
        let keys = quiet.sources().copied().collect::<BTreeSet<_>>();
        assert_eq!(keys.len(), quiet.sources().count());
        assert!(keys.len() > 30);
        assert_eq!(quick::Keyboard::get(&profile), kept);
        kept.passthrough = true;
        kept.save(&mut profile);
        assert!(!Config::saved(p, Some(&profile))?.needs_filter());
        Ok(())
    }

    #[test]
    fn preview_uses_the_same_curve_and_axes_as_the_game() -> Result<()> {
        let p = &PRODUCTS[&719];
        let mut profile = Profiles::default();
        for q in quick::Quick::ALL {
            q.set(p, &mut profile, true)?;
        }
        assert!(Config::saved(p, Some(&profile))?.needs_filter());
        quick::Keyboard {
            override_mapped: false,
            ..Default::default()
        }
        .save(&mut profile);
        let config = Config::saved(p, Some(&profile))?;
        assert!(!config.needs_filter());
        assert!(!config.empty());
        let plan = config.travel.unwrap();
        let render = |keys: &[(u8, u16)]| {
            let samples = plan
                .rows
                .iter()
                .map(|r| {
                    let mut test = Test::default();
                    if let Some((_, value)) = keys.iter().find(|(key, _)| *key == r.original) {
                        test.sample(*value);
                    }
                    test
                })
                .collect::<Vec<_>>();
            plan.preview(&samples)
        };
        assert_eq!(render(&[]), pad::Frame::default());
        let full = render(&[(26, 65535), (7, 65535), (20, 65535)]);
        assert!(full.axes[0] > 30000 && full.axes[1] > 30000);
        assert_eq!(full.triggers, [255, 0]);
        let half = render(&[(8, 32500)]);
        assert!(half.triggers[1] > 0 && half.triggers[1] < 255);
        let opposite = render(&[(26, 65535), (22, 65535), (4, 65535), (7, 65535)]);
        assert_eq!(opposite, pad::Frame::default());
        Ok(())
    }

    #[test]
    fn first_generation_reports_normalize_without_guessing_by_length() {
        let mut wanted = Selection::default();
        wanted.include(31);
        let mut data = [0; 24];
        data[..5].copy_from_slice(&[7, 31, 119, 43, 77]);
        let frame = decode(614, &data, wanted).unwrap().unwrap();
        assert_eq!(frame[31], 119 * 257);
        assert_eq!(frame[43], 0);
        assert!(decode(719, &data, wanted).unwrap().is_none());
        assert!(decode(642, &data[..22], wanted).is_err());
    }
    #[test]
    fn ignores_typing_and_unsupported_frames() {
        let p = plan();
        assert_eq!(p.rows[0].scan, 31);
        let mut data = [0; 48];
        data[..10].copy_from_slice(&[11, 31, 0x4c, 0xc8, 33, 0x42, 0, 0, 0, 0]);
        let frame = decode(719, &data, p.switches).unwrap().unwrap();
        assert_eq!(frame[31], 19656);
        assert_eq!(frame[33], 0);
        data[4] = 31;
        assert!(decode(719, &data, p.switches).is_err());
        assert!(decode(719, &data[..11], p.switches).is_err());
        data[0] = 4;
        assert!(decode(719, &data, p.switches).unwrap().is_none());
    }
    #[test]
    fn local_mute_is_limited_to_the_reviewed_key() {
        let mut set = Profiles::default();
        let p = plan();
        let mut map = Mappings::default();
        let Rule::Mapping(rule) = &p.rows[0].rule else {
            unreachable!()
        };
        map.0.insert("KEY_A".into(), rule.clone());
        let mut walk = map.clone();
        let Some(depth::Action::Keys(rule)) = walk.0.get_mut("KEY_A") else {
            panic!()
        };
        rule.rows[0].key = 4;
        let walk = Plan::new(&PRODUCTS[&719], &walk, &[]).unwrap();
        assert!(walk.triggers(4));
        assert!(!walk.triggers(5));
        assert!(Plan::new(&PRODUCTS[&719], &map, &[[4, 7]]).is_err());
        assert!(Plan::new(&PRODUCTS[&719], &map, &[[6, 7]]).is_err());
        map.save(set.preferences.entry(set.selected.clone()).or_default());
        let cfg = Config::saved(&PRODUCTS[&719], Some(&set)).unwrap();
        assert_eq!(cfg.travel, Some(p));
        let mut s = State::new(&cfg);
        assert_eq!(s.change(4, true), Change::Consume);
        assert_eq!(s.change(5, true), Change::Pass);
        assert_eq!(s.change(4, false), Change::Consume);
        assert_eq!(s.change(5, false), Change::Pass);
        assert_eq!(s.held().count(), 0);
    }
    #[test]
    fn no_ready_state_without_movement_and_return() {
        let mut test = Test::default();
        test.sample(0);
        test.sample(100);
        test.sample(0);
        assert!(!test.ready());
        test.sample(13333);
        assert!(!test.ready());
        test.sample(0);
        assert!(test.ready());
        test.sample(1);
        assert!(!test.ready());
    }
    #[test]
    fn taps_expire_even_if_no_new_report_arrives() -> Result<()> {
        let plan = plan();
        let mut frame = [0; 256];
        frame[31] = 65535;
        let mut clock = Clock::new(&plan);
        let mut actions = Vec::new();
        let now = Instant::now();
        clock.update(&plan, &frame, true, |i, e| actions.push((i, e)));
        assert_eq!(actions, [(0, Edge::Press), (1, Edge::Tap)]);
        for (i, edge) in actions {
            clock.event(i, edge, now);
        }
        clock.expire(now + Duration::from_millis(9), |_| panic!())?;
        let mut releases = Vec::new();
        clock.expire(now + Duration::from_millis(10), |i| {
            releases.push(i);
            Ok(())
        })?;
        assert_eq!(releases, [1]);
        clock.expire(now + Duration::from_secs(1), |_| panic!())?;
        frame[31] = 0;
        clock.update(&plan, &frame, true, |i, e| {
            assert_eq!((i, e), (0, Edge::Release))
        });
        Ok(())
    }
    #[test]
    fn a_plan_triggers_on_mapped_keys_and_their_outputs() {
        let p = &PRODUCTS[&719];
        let lt = pad::Destination::Controller(pad::Control::Lt);
        let mut stroke = depth::Stroke::new(p.model);
        stroke.rows[0].key = 9;
        stroke.rows[0].span(1, 3);
        let mut map = Mappings::default();
        map.0.insert(
            "KEY_A".into(),
            depth::Action::Pad(pad::Mapping::new(p.model, lt)),
        );
        map.0.insert("KEY_D".into(), depth::Action::Keys(stroke));
        let plan = Plan::new(p, &map, &[]).unwrap();
        assert!(plan.triggers(4));
        assert!(plan.triggers(9));
        assert!(!plan.triggers(10));
        assert_eq!(plan.ports().len(), 1);
    }
    #[test]
    fn a_keypad_stick_mapping_never_needs_a_travel_stream() -> Result<()> {
        for pid in [0x22b, 0x244, 0x2eb] {
            for key in ["KEY_LEFT_ARROW", "KEY_UP_LEFT_ARROW"] {
                let p = &PRODUCTS[&pid];
                let mut set = Profiles::default();
                let mut map = Mappings::default();
                let dest = pad::Destination::Axis(pad::Direction::Left);
                map.0.insert(
                    key.into(),
                    depth::Action::Pad(pad::Mapping::new(p.model, dest)),
                );
                map.save(set.preferences.entry(set.selected.clone()).or_default());
                assert!(Config::saved(p, Some(&set))?.travel.is_none());
            }
        }
        Ok(())
    }
}
