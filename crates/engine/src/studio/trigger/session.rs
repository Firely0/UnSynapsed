//! A button grant belongs to one visible Start action. A saved scene only
//! describes which drawing the user would like to use. Playback needs fresh
//! agreement on the exact source arrival, frame map and destination.
use super::*;
use crate::catalog::{
    PRODUCTS,
    units::{self, Unit},
};
use anyhow::Context;
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod inputs;
use inputs::Selected;
#[cfg(windows)]
pub use inputs::foreground_message;

#[cfg(test)]
mod tests;

pub const STOPPED: &str =
    "Button playback stopped. Check window focus and the selected input device.";
const LEASE: Duration = Duration::from_millis(500);

struct Guard {
    active: AtomicBool,
    last: Mutex<Instant>,
}
impl Guard {
    fn check(&self, renew: bool) -> Result<()> {
        ensure!(self.active.load(Ordering::Acquire), STOPPED);
        let mut last = self.last.lock().ok().context(STOPPED)?;
        if last.elapsed() >= LEASE {
            self.cancel();
            anyhow::bail!(STOPPED)
        }
        if renew {
            *last = Instant::now();
        }
        Ok(())
    }
    fn cancel(&self) {
        self.active.store(false, Ordering::Release);
    }
}

/// Keep this on the UI thread. The worker cannot renew its own permission.
/// A missing window update, focus loss or closing the window ends the grant.
pub struct Focus(Arc<Guard>);
impl Focus {
    pub fn begin(focused: bool) -> Result<Self> {
        ensure!(focused, INPUT_REVIEW);
        Ok(Self(Arc::new(Guard {
            active: AtomicBool::new(true),
            last: Mutex::new(Instant::now()),
        })))
    }
    pub fn update(&self, focused: bool) -> bool {
        if !focused || Arc::strong_count(&self.0) == 1 || self.0.check(true).is_err() {
            self.0.cancel();
            return false;
        }
        true
    }
}
impl Drop for Focus {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// A local service can test or revoke this grant, never renew it. It has
/// no access to the selected controls, device identity or trigger state.
pub(crate) struct Lease(Arc<Guard>);
impl Lease {
    pub(crate) fn valid(&self) -> bool {
        self.0.check(false).is_ok()
    }
    pub(crate) fn cancel(&self) {
        self.0.cancel();
    }
}
impl Focus {
    pub(crate) fn lease(&self) -> Lease {
        Lease(self.0.clone())
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Source {
    unit: Unit,
    layout: u8,
    usages: BTreeSet<u8>,
}
impl Source {
    fn resolve(layer: &Layer, resolve: &impl Fn(u16) -> Option<(Unit, u8)>) -> Result<Self> {
        if let Some(Trigger::Input {
            keys: keys @ (Keys::Mouse { model, .. } | Keys::Linked { model, .. }),
            ..
        }) = &layer.motion.trigger
        {
            let (unit, layout) = resolve(*model).context(INPUT_REVIEW)?;
            return Self::selected(unit, layout, keys);
        }
        let (model, saved, usages) = layer.trigger_keys().context(INPUT_REVIEW)?;
        let (unit, layout) = resolve(model).context(INPUT_REVIEW)?;
        Self::keyboard(unit, layout, model, saved, usages)
    }
    fn selected(unit: Unit, layout: u8, keys: &Keys) -> Result<Self> {
        match keys {
            Keys::Mouse { model, buttons } => {
                ensure!(
                    !unit.bluetooth
                        && mouse_model(unit.pid) == Some(*model)
                        && !buttons.is_empty()
                        && buttons.is_subset(&mouse_buttons(*model)),
                    INPUT_REVIEW
                );
                Ok(Self {
                    unit,
                    layout: 0,
                    usages: buttons.iter().map(|&button| button as u8).collect(),
                })
            }
            Keys::Linked { model, selection } => Self::keyboard(
                unit,
                layout,
                *model,
                selection.layout,
                linked_keys(*model, selection).context(INPUT_REVIEW)?,
            ),
            Keys::Any | Keys::Selected => anyhow::bail!(INPUT_REVIEW),
        }
    }
    fn keyboard(
        unit: Unit,
        layout: u8,
        model: u16,
        saved: u8,
        usages: BTreeSet<u8>,
    ) -> Result<Self> {
        ensure!(
            !unit.bluetooth
                && !usages.is_empty()
                && usages
                    .iter()
                    .copied()
                    .all(crate::catalog::onboard::output::supports)
                && PRODUCTS.get(&unit.pid).is_some_and(|p| {
                    p.model == model
                        && !p.bluetooth
                        && crate::catalog::scenes::candidate(unit.pid)
                        && matches!(p.variant, "Main" | "USB")
                })
                && layout::same_frame_map(model, saved, layout),
            INPUT_REVIEW
        );
        Ok(Self {
            unit,
            layout,
            usages,
        })
    }
    fn matches(&self, layer: &Layer) -> bool {
        Self::resolve(layer, &|_| Some((self.unit, self.layout))).is_ok_and(|other| other == *self)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Review {
    target: Output,
    sources: Vec<Source>,
}
impl Review {
    pub fn resolve(
        target: Output,
        program: &Program,
        resolve: impl Fn(u16) -> Option<(Unit, u8)>,
    ) -> Result<Self> {
        let mut sources = Vec::new();
        if let Program::Layers(t) = program {
            for layer in &t.layers {
                if layer.enabled()
                    && layer.button_trigger()
                    && layer.target.is_none_or(|out| out == target)
                {
                    sources.push(Source::resolve(layer, &resolve)?);
                }
            }
        }
        Ok(Self { target, sources })
    }
    pub fn sources(&self) -> impl Iterator<Item = (Unit, &BTreeSet<u8>)> {
        self.sources.iter().map(|s| (s.unit, &s.usages))
    }
    pub fn approve(&self, program: &mut Program, focus: &Focus) -> Result<()> {
        focus.0.check(false)?;
        let mut sources = self.sources.iter();
        if let Program::Layers(t) = program {
            t.select_output(self.target);
            for layer in t
                .layers
                .iter_mut()
                .filter(|l| l.enabled() && l.button_trigger())
            {
                let source = sources
                    .next()
                    .filter(|s| s.matches(layer))
                    .context(INPUT_REVIEW)?;
                layer.pulse = None;
                layer.binding = Some(Binding::grant(Permit {
                    target: self.target,
                    source: source.clone(),
                    guard: Mutex::new(Some(focus.0.clone())),
                }));
            }
        }
        ensure!(sources.next().is_none(), INPUT_REVIEW);
        Ok(())
    }
}

struct Permit {
    target: Output,
    source: Source,
    // UI and worker clone a program. Only the worker can take this grant
    // once. A game resume, automatic link or clone must ask again.
    guard: Mutex<Option<Arc<Guard>>>,
}

struct Clock {
    guard: Arc<Guard>,
    pulse: Mutex<Option<Press>>,
}

enum Stage {
    Approved(Permit),
    Live(Clock),
}

#[derive(Clone)]
pub(in crate::studio) struct Binding(Arc<Stage>);
impl Binding {
    fn grant(permit: Permit) -> Self {
        Self(Arc::new(Stage::Approved(permit)))
    }
    fn permit(&self) -> Result<&Permit> {
        match &*self.0 {
            Stage::Approved(p) => Ok(p),
            Stage::Live(_) => anyhow::bail!(INPUT_REVIEW),
        }
    }
    pub(super) fn pulse(&self) -> Result<Option<Press>> {
        let Stage::Live(clock) = &*self.0 else {
            anyhow::bail!(INPUT_REVIEW)
        };
        ensure!(clock.guard.active.load(Ordering::Acquire), STOPPED);
        Ok(*clock.pulse.lock().ok().context(STOPPED)?)
    }
}
impl PartialEq for Binding {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Binding {}
impl fmt::Debug for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Binding")
    }
}

impl Program {
    /// A preview without an input grant is fine in the editor. The same
    /// unbound layer must never switch a hardware target to a dark frame.
    pub(crate) fn require_live_buttons(&self) -> Result<()> {
        if let Program::Layers(t) = self {
            for layer in t
                .layers
                .iter()
                .filter(|l| l.enabled() && l.button_trigger())
            {
                let binding = layer.binding.as_ref().context(INPUT_REVIEW)?;
                let Stage::Live(clock) = &*binding.0 else {
                    anyhow::bail!(INPUT_REVIEW);
                };
                clock.guard.check(false)?;
            }
        }
        Ok(())
    }
}

impl Group {
    /// Before yielding a game overlay or stopping a running effect, reject
    /// pending input layers that have no manual confirmation for this route.
    pub fn check_buttons(&self, allow: impl Fn(Unit) -> bool) -> Result<()> {
        for (&target, program) in &self.targets {
            let Program::Layers(t) = program else {
                continue;
            };
            for layer in &t.layers {
                if !layer.enabled()
                    || !layer.button_trigger()
                    || layer.target.is_some_and(|out| out != target)
                {
                    continue;
                }
                let permit = layer.binding.as_ref().context(INPUT_REVIEW)?.permit()?;
                ensure!(
                    self.token != 0
                        && permit.target == target
                        && permit.source.matches(layer)
                        && allow(permit.source.unit),
                    INPUT_REVIEW
                );
                permit
                    .guard
                    .lock()
                    .ok()
                    .context(STOPPED)?
                    .as_ref()
                    .context(INPUT_REVIEW)?
                    .check(false)?;
            }
        }
        Ok(())
    }
    /// Call after routing and before any lighting changes.
    pub fn arm_buttons(&mut self, allow: impl Fn(Unit) -> bool) -> Result<Option<Monitor>> {
        self.monitor(&allow, |unit, keys, guard| open(unit, keys, guard, &allow))
    }

    #[cfg(feature = "test-support")]
    pub fn simulated_buttons(&mut self, source: Unit, press: u8) -> Result<Option<Monitor>> {
        self.monitor(
            |u| u == source,
            |_, keys, _| {
                ensure!(keys.contains(&press), INPUT_REVIEW);
                let mut state = inputs::State::new([false; 256]);
                state.set(press, true);
                Ok(Box::new(move || Ok(state.take())))
            },
        )
    }

    fn monitor(
        &mut self,
        allow: impl Fn(Unit) -> bool,
        open: impl Fn(Unit, &[u8], &Arc<Guard>) -> Result<Reader>,
    ) -> Result<Option<Monitor>> {
        self.check_buttons(allow)?;
        let Some(plan) = Plan::take(self)? else {
            return Ok(None);
        };
        let mut inputs = Vec::new();
        for (unit, links) in plan.links {
            let keys: BTreeSet<_> = links.keys().flatten().copied().collect();
            let keys: Vec<_> = keys.into_iter().collect();
            let reader = open(unit, &keys, &plan.guard)?;
            inputs.push(Input {
                unit,
                reader,
                links,
            });
        }
        Ok(Some(Monitor {
            token: self.token,
            outputs: plan.outputs,
            guard: plan.guard,
            inputs,
        }))
    }
}

struct OutputClock {
    edge: Edge,
    stop: Stop,
    binding: Binding,
}

#[derive(Default)]
struct Link {
    button: Button,
    clocks: Vec<OutputClock>,
}
type Links = BTreeMap<BTreeSet<u8>, Link>;

struct Plan {
    guard: Arc<Guard>,
    outputs: BTreeSet<Output>,
    links: BTreeMap<Unit, Links>,
}
impl Plan {
    fn take(group: &mut Group) -> Result<Option<Self>> {
        let mut plan = None;
        for (&target, program) in &mut group.targets {
            let Program::Layers(t) = program else {
                continue;
            };
            for layer in t
                .layers
                .iter_mut()
                .filter(|l| l.enabled() && l.button_trigger())
            {
                let Some(Trigger::Input { edge, stop, .. }) = layer.motion.trigger.as_ref() else {
                    anyhow::bail!(INPUT_REVIEW)
                };
                let approval = layer.binding.take().context(INPUT_REVIEW)?;
                let permit = approval.permit()?;
                let guard = permit
                    .guard
                    .lock()
                    .ok()
                    .context(STOPPED)?
                    .take()
                    .context(INPUT_REVIEW)?;
                let plan = plan.get_or_insert_with(|| Self {
                    guard: guard.clone(),
                    outputs: BTreeSet::new(),
                    links: BTreeMap::new(),
                });
                ensure!(Arc::ptr_eq(&plan.guard, &guard), INPUT_REVIEW);
                plan.outputs.insert(target);
                let binding = Binding(Arc::new(Stage::Live(Clock {
                    guard,
                    pulse: Mutex::new(None),
                })));
                plan.links
                    .entry(permit.source.unit)
                    .or_default()
                    .entry(permit.source.usages.clone())
                    .or_default()
                    .clocks
                    .push(OutputClock {
                        edge: *edge,
                        stop: *stop,
                        binding: binding.clone(),
                    });
                layer.binding = Some(binding);
                layer.pulse = None;
            }
        }
        Ok(plan)
    }
}

type Reader = Box<dyn FnMut() -> Result<inputs::State>>;

fn open(
    unit: Unit,
    keys: &[u8],
    guard: &Arc<Guard>,
    allow: impl Fn(Unit) -> bool,
) -> Result<Reader> {
    units::Scope::Device(unit).run(|| -> Result<Reader> {
        ensure!(
            allow(unit) && units::unique_usb(unit.pid)? == unit,
            INPUT_REVIEW
        );
        guard.check(false)?;
        let mut reader = Selected::open(unit, keys, guard)?;
        ensure!(units::unique_usb(unit.pid)? == unit && allow(unit), STOPPED);
        guard.check(false)?;
        Ok(Box::new(move || reader.sample()))
    })
}

/// The game lighting worker only needs a press across the selected set.
/// Never supply a key, timestamp or device handle to the game service.
pub(crate) struct Buttons(Source);
impl Buttons {
    pub(crate) fn review(unit: Unit, layout: u8, keys: &Keys) -> Result<Self> {
        Source::selected(unit, layout, keys).map(Self)
    }
    pub(crate) fn unit(&self) -> Unit {
        self.0.unit
    }
    pub(crate) fn open(&self, lease: &Lease, allow: impl Fn(Unit) -> bool) -> Result<Presses> {
        let keys = self.0.usages.iter().copied().collect::<Vec<_>>();
        let mut reader = open(self.unit(), &keys, &lease.0, allow)?;
        let guard = lease.0.clone();
        Ok(Presses(Box::new(move || {
            guard.check(false)?;
            let state = reader()?;
            guard.check(false)?;
            Ok(state.rising(&keys))
        })))
    }
}
pub(crate) struct Presses(Box<dyn FnMut() -> Result<bool>>);
impl Presses {
    pub(crate) fn sample(&mut self) -> Result<bool> {
        self.0()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn simulated(read: impl FnMut() -> Result<bool> + 'static) -> Self {
        Self(Box::new(read))
    }
}

struct Input {
    unit: Unit,
    reader: Reader,
    links: Links,
}

fn update(links: &mut Links, state: &inputs::State, now: Instant) -> Result<()> {
    for (keys, link) in links {
        state.apply(keys, &mut link.button, now);
        for out in &link.clocks {
            let Stage::Live(clock) = &*out.binding.0 else {
                anyhow::bail!(STOPPED)
            };
            *clock.pulse.lock().ok().context(STOPPED)? = link.button.press(out.edge, out.stop, now);
        }
    }
    Ok(())
}

/// Lives on the playback worker. Closing any input cancels every clock in
/// this grant. No other scene token shares this monitor.
pub struct Monitor {
    token: u64,
    guard: Arc<Guard>,
    inputs: Vec<Input>,
    outputs: BTreeSet<Output>,
}
impl Monitor {
    pub fn cancel(&self) {
        self.guard.cancel();
    }
    pub fn token(&self) -> u64 {
        self.token
    }
    pub fn outputs(&self) -> impl Iterator<Item = Output> + '_ {
        self.outputs.iter().copied()
    }
    pub fn sample(&mut self, allow: impl Fn(Unit) -> bool) -> Result<()> {
        self.guard.check(false)?;
        let now = Instant::now();
        for input in &mut self.inputs {
            ensure!(allow(input.unit), STOPPED);
            let state = (input.reader)()?;
            self.guard.check(false)?;
            update(&mut input.links, &state, now)?;
        }
        Ok(())
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.guard.cancel();
    }
}
