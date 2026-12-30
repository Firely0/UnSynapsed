//! Save activates the selected device-specific replacements. Manual testing
//! remains available separately. Imported data does not start a listener.
mod automatic;
use super::{
    PRODUCTS, Product, cooling,
    inputs::{self, Route},
    keypad, output, pod, reports, stick, wheel,
};
use crate::hotkeys::{Chord, DeviceHold, Registry};
use crate::{bindings::Sequence, game_keys::depth::Mappings, model::Library, product::Assignment};
use anyhow::{Context, Result, ensure};
pub use automatic::Automatic;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use std::{collections::BTreeSet, sync::Mutex};
mod diagnostic;
#[cfg(target_os = "linux")]
pub(crate) mod dpi;
#[cfg(target_os = "linux")]
mod linux_input;
mod listener;
pub use diagnostic::special_input_diagnostic;
pub(in crate::catalog) use listener::BladeInput;
pub mod map_light;
mod maps;
pub mod mouse_shift;
pub mod record_switch;
mod travel;
pub use listener::{
    MagneticInput, SpeakerInput, StandEvent, StandInput, SurfaceEvent, SurfaceInput, TapGesture,
    TapInput, TravelInput,
};
mod player;
pub use player::desktop;
#[cfg(windows)]
pub mod mouse_buttons;
#[cfg(windows)]
pub mod raw_wheel;
mod replacement;
#[cfg(target_os = "linux")]
pub use replacement::physical;
#[cfg(test)]
mod tests;
pub use super::output::{supports as supports_key, supports_media};
use listener::{Listener, Sample, Signal};
use player::{Player, Program};
#[cfg(test)]
use replacement::Plan;
#[cfg(windows)]
pub(crate) use replacement::check_desktop;
use replacement::{Capture, Selection};
#[cfg(windows)]
pub use replacement::{WindowsSupport, windows_support};

/// Only the Windows desktop check raises this interruption. A driver or
/// output failure with similar diagnostic text must never grant a retry.
#[derive(Debug)]
struct DesktopChanged;
impl std::fmt::Display for DesktopChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The Windows desktop changed. Local playback stopped.")
    }
}
impl std::error::Error for DesktopChanged {}

pub fn supported(pid: u16) -> bool {
    inputs::mode_tx(pid).is_some()
        || crate::catalog::switchblade::supported(pid)
        || keypad::supported(pid)
        || cooling::supported(pid)
        || pid == pod::PID
}

/// Descriptor and access check only. Do not read or replay any key events.
pub(crate) fn check_switchblade(pid: u16) -> Result<()> {
    ensure!(
        crate::catalog::switchblade::supported(pid),
        "Unsupported Switchblade product"
    );
    let key = Trigger::Dynamic(0x50);
    Listener::open(pid, std::iter::once(key))?.require_vendor(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trigger {
    Special(u8),
    Dynamic(u8),
    Cooling(cooling::Button),
    Pod(pod::Gesture),
    Keypad(u8),
    Volume { up: bool, increment: bool },
    Stick(&'static str),
}
/// Keep the presentation separate from the compiled program. Only the
/// program authorizes playback. A macro name can contain an arrow, a line
/// break or the name of a built-in action in any language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caption {
    Travel(crate::game_keys::depth::Rule, Option<Box<Caption>>),
    Assignment(Assignment),
    Pad(crate::game_keys::pad::Destination),
    Default(Option<u8>),
    Layers(Box<[Caption; 2]>),
    Bank(Vec<(u8, Caption)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub input: &'static str,
    pub caption: Caption,
    trigger: Trigger,
    program: Program,
}

fn compile(route: Route, a: &Assignment, macros: &[Sequence]) -> Result<Program> {
    ensure!(
        !route.pulse()
            || (a.binding.kind != crate::bindings::ActionKind::MacroHeld
                && !a.binding.kind.is_turbo()),
        "This control cannot be held. Choose a single action, repeat or toggle."
    );
    if let Some(action) = crate::bindings::keymaps::Action::from_binding(&a.binding) {
        ensure!(
            a.name.is_none()
                && matches!(route, Route::Keypad(_) | Route::Stick(_))
                && !(route.pulse() && matches!(action, crate::bindings::keymaps::Action::Hold(_))),
            "Choose a keypad button for this switch."
        );
        return Ok(Program::Navigate(action));
    }
    let program = Program::compile(a, macros)?;
    program.check_trigger(route.pulse())?;
    Ok(program)
}

fn compile_layer(
    model: u16,
    route: Route,
    shift: bool,
    a: &Assignment,
    macros: &[Sequence],
) -> Result<Program> {
    use crate::bindings::ActionKind;
    if a.binding.kind == ActionKind::HyperShift {
        ensure!(
            !shift && route.local_modifier(model) && a.name.is_none(),
            "Choose an action supported by local playback"
        );
        a.binding.encode()?;
        return Ok(Program::Modifier);
    }
    ensure!(
        (!shift || route.local_layers(model))
            && (a.binding.kind != ActionKind::LocalKeymap
                || !shift && crate::product::keymaps::isolated(model)),
        "Choose an action supported by local playback"
    );
    compile(route, a, macros)
}

pub fn validate_layer(
    p: &Product,
    route: Route,
    shift: bool,
    a: &Assignment,
    macros: &[Sequence],
) -> Result<()> {
    compile_layer(p.model, route, shift, a, macros).map(drop)
}

pub fn validate(route: Route, a: &Assignment, macros: &[Sequence]) -> Result<()> {
    compile(route, a, macros).map(drop)
}

#[cfg(test)]
pub fn rules(p: &Product, lib: &Library, eight: bool) -> (Vec<Rule>, Vec<String>) {
    profile_rules(p, lib, eight, None)
}

fn profile_rules(
    p: &Product,
    lib: &Library,
    eight: bool,
    auto: Option<&Automatic>,
) -> (Vec<Rule>, Vec<String>) {
    let Some(set) = lib.products.get(&p.model) else {
        return Default::default();
    };
    let name = playback_profile(set, auto);
    if !set.entries.contains_key(name) {
        return Default::default();
    }
    let (mut rules, mut warnings) = rules_for(p, set, name, &lib.macros, eight, auto);
    rules.retain(|r| {
        if let Program::Navigate(action) = r.program.standard() {
            warnings.push(format!(
                "{} → {} · Choose a local keymap bank first.",
                r.input,
                action.label()
            ));
            false
        } else {
            true
        }
    });
    (rules, warnings)
}
fn trigger(
    p: &Product,
    b: &'static crate::product::Input,
    eight: bool,
) -> Option<(Route, Trigger)> {
    let route = inputs::route(p, b)?;
    let trigger = match route {
        Route::Volume(increment) => Trigger::Volume {
            up: b.input == "ScrollUp",
            increment,
        },
        Route::Special(code) => {
            if crate::catalog::switchblade::supported(p.pid) {
                Trigger::Dynamic(code)
            } else {
                Trigger::Special(code)
            }
        }
        Route::Stick(mode) if mode == eight => Trigger::Stick(&b.id),
        Route::Keypad(i) => Trigger::Keypad(i),
        Route::Cooling(button) => Trigger::Cooling(button),
        Route::Pod(gesture) => Trigger::Pod(gesture),
        _ => return None,
    };
    Some((route, trigger))
}

fn rules_for(
    p: &Product,
    set: &crate::product::Profiles,
    name: &str,
    macros: &[Sequence],
    eight: bool,
    auto: Option<&Automatic>,
) -> (Vec<Rule>, Vec<String>) {
    let (mut rules, mut issues) = rules_for_layer(p, set, name, macros, eight, auto, false);
    // The modifier may be local or linked. Each shifted key still needs
    // its own approval, independent of the source of the modifier.
    if rules.iter().any(|r| r.program == Program::Modifier)
        || auto.is_some_and(Automatic::linked) && inputs::layer_target(p.model)
    {
        let (secondary, errors) = rules_for_layer(p, set, name, macros, eight, auto, true);
        issues.extend(errors);
        for alt in secondary {
            let label = alt.input;
            if let Err(e) = maps::add_shift(p.model, &mut rules, alt) {
                issues.push(format!("{label} · {e}"));
            }
        }
        // A key may have no target left after clearance, a profile change
        // or an imported action losing approval. Leave its native action alone.
        if !rules
            .iter()
            .any(|r| matches!(r.program, Program::Layers(_)))
        {
            rules.retain(|r| {
                !matches!(
                    (r.trigger, &r.program),
                    (Trigger::Special(_), Program::Modifier)
                )
            });
        }
    }
    (rules, issues)
}

fn rules_for_layer(
    p: &Product,
    set: &crate::product::Profiles,
    name: &str,
    macros: &[Sequence],
    eight: bool,
    auto: Option<&Automatic>,
    shift: bool,
) -> (Vec<Rule>, Vec<String>) {
    let mut rules = Vec::new();
    let mut warnings = Vec::new();
    {
        for b in &p.layout().buttons {
            if auto.is_some_and(|a| !a.contains(name, &b.id, shift)) {
                continue;
            }
            let Some((route, trigger)) = trigger(p, b, eight) else {
                continue;
            };
            if shift
                && (!route.local_layers(p.model)
                    || set.entries[name][0]
                        .get(&b.id)
                        .is_some_and(|a| a.binding.kind == crate::bindings::ActionKind::HyperShift))
            {
                continue;
            }
            let mut push = |rule: Rule| {
                if auto.is_none_or(|a| a.matches(p, name, &b.id, shift, &rule.program)) {
                    rules.push(rule)
                }
            };
            if !shift
                && let Some(m) = set
                    .preferences
                    .get(name)
                    .and_then(Mappings::get)
                    .and_then(|m| m.0.get(&b.id))
                    .and_then(|r| r.mapping())
                && (crate::game_keys::pad::digital(p, b) || m.uses_legacy_button_curve(p.model))
                && m.target.port().available(p, b)
                && m.validate(p.model).is_ok()
            {
                push(Rule {
                    input: &b.label,
                    caption: Caption::Pad(m.target),
                    trigger,
                    program: Program::Direct(player::Key::Pad(m.target)),
                });
                continue;
            }
            let Some(a) = set.entries[name][usize::from(shift)].get(&b.id) else {
                continue;
            };
            // Older profiles and imports can contain explicit copies of
            // the keyboard's own volume actions. Keep those native too.
            if a.name.is_none() && route.native_volume(&a.binding) {
                continue;
            }
            match compile_layer(p.model, route, shift, a, macros) {
                Ok(program) => push(Rule {
                    input: &b.label,
                    caption: Caption::Assignment(a.clone()),
                    trigger,
                    program,
                }),
                Err(e) => warnings.push(format!("{} · {e}", b.label)),
            }
        }
    }
    (rules, warnings)
}

/// Digital direction mode and Control Pod playback change a whole group.
/// Test the defaults along with custom rules, never write them to a profile.
pub fn playback_rules(p: &Product, lib: &Library, eight: bool) -> (Vec<Rule>, Vec<String>, u32) {
    selected_rules(p, lib, eight, None)
}
fn playback_profile<'a>(set: &'a crate::product::Profiles, auto: Option<&'a Automatic>) -> &'a str {
    auto.map_or(set.selected.as_str(), |a| a.target(set))
}
fn selected_rules(
    p: &Product,
    lib: &Library,
    eight: bool,
    auto: Option<&Automatic>,
) -> (Vec<Rule>, Vec<String>, u32) {
    if let Some(a) = auto
        && (a.paused
            || !lib
                .products
                .get(&p.model)
                .is_some_and(|set| set.entries.contains_key(a.target(set))))
    {
        return Default::default();
    }
    if crate::product::keymaps::isolated(p.model)
        && let Some(set) = lib.products.get(&p.model)
        && crate::product::keymaps::member(set, playback_profile(set, auto)).is_some()
    {
        return match maps::build(p, set, eight, &lib.macros, auto) {
            Ok(rules) => (rules, Vec::new(), 0),
            Err(e) => (Vec::new(), vec![format!("{e:#}")], 0),
        };
    }
    let (mut rules, warnings) = profile_rules(p, lib, eight, auto);
    let mut defaults = 0;
    if let Some(set) = lib.products.get(&p.model)
        && rules.iter().any(|r| matches!(r.trigger, Trigger::Stick(_)))
    {
        for b in &p.layout().buttons {
            if inputs::route(p, b) != Some(Route::Stick(eight))
                || (auto.is_none() && set.entries[&set.selected][0].contains_key(&b.id))
                || rules.iter().any(|r| r.trigger == Trigger::Stick(&b.id))
            {
                continue;
            }
            if let Some(key) = stick::navigation(&b.id) {
                defaults |= 1u32.checked_shl(rules.len() as u32).unwrap_or_default();
                rules.push(Rule {
                    input: &b.label,
                    caption: Caption::Default(Some(key)),
                    trigger: Trigger::Stick(&b.id),
                    program: Program::Chord(vec![key]),
                });
            }
        }
    }
    if p.pid == pod::PID
        && !rules.is_empty()
        && let Some(set) = lib.products.get(&p.model)
    {
        for b in &p.layout().buttons {
            let g = if b.id == "ControlPodClick" {
                pod::Gesture::Mute
            } else if let Some(Route::Pod(g)) = inputs::route(p, b)
                && (auto.is_some() || !set.entries[&set.selected][0].contains_key(&b.id))
                && !rules.iter().any(|r| r.trigger == Trigger::Pod(g))
            {
                g
            } else {
                continue;
            };
            if let Some((_, usage)) = g.media() {
                defaults |= 1 << rules.len();
                rules.push(Rule {
                    input: &b.label,
                    caption: Caption::Default(None),
                    trigger: Trigger::Pod(g),
                    program: Program::Direct(player::Key::Media(usage)),
                });
            }
        }
    }
    (rules, warnings, defaults)
}

/// The keypad player checks releases directly, including when the window
/// is hidden. Dropping a session discards its holds. Multiple shortcuts
/// may be held together without releasing one another.
struct ShiftLinks {
    allowed: BTreeSet<Chord>,
    mouse: Option<mouse_shift::Hold>,
    holds: Mutex<BTreeMap<Chord, DeviceHold>>,
    started: Instant,
}
impl ShiftLinks {
    fn new(plan: &Automatic) -> Self {
        Self {
            allowed: plan.shortcuts.clone(),
            mouse: plan.mouse_hold.clone(),
            holds: Mutex::default(),
            started: Instant::now(),
        }
    }
    fn press(&self, registry: &Registry, key: Chord, at: Instant) {
        if self.allowed.contains(&key)
            && at >= self.started
            && let Some(hold) = registry.device_hold(key, at)
            && let Ok(mut holds) = self.holds.lock()
        {
            holds.insert(key, hold);
        }
    }
    fn shifted(&self) -> bool {
        let Ok(mut holds) = self.holds.lock() else {
            return false;
        };
        holds.retain(|_, hold| hold.pressed());
        !holds.is_empty()
            || self
                .mouse
                .as_ref()
                .is_some_and(|mouse| mouse.pressed(self.started))
    }
}

#[derive(Default)]
struct Control {
    automatic: u32,
    links: Option<ShiftLinks>,
    inactive: std::sync::OnceLock<Vec<(u32, &'static str)>>,
    identifying: AtomicBool,
    active_map: AtomicU32,
    steps: Option<maps::Steps>,
    seen: AtomicU32,
    pulses: AtomicU32,
    media: AtomicU32,
    replace: AtomicU32,
    isolated: AtomicBool,
    verified: AtomicU32,
    held: AtomicU32,
    armed: AtomicU32,
    playing: AtomicBool,
    cancel: AtomicBool,
}
pub struct Session {
    model: u16,
    name: String,
    approval: Option<Automatic>,
    assignments: crate::product::Layers,
    bank: Option<Box<crate::product::Profiles>>,
    switches: Option<Mappings>,
    macros: Vec<Sequence>,
    pub rules: Vec<Rule>,
    pub eight: bool,
    pub checked: u32,
    travel: u32,
    pub defaults: u32,
    pub keep_native: bool,
    pub checked_native: bool,
    state: Arc<Control>,
    worker: Option<JoinHandle<Result<()>>>,
}
impl Session {
    pub fn start(
        pid: u16,
        lib: &Library,
        eight: bool,
        mode: crate::input_mode::Host,
        arrival: Option<crate::catalog::units::Unit>,
    ) -> Result<Self> {
        Self::open(pid, lib, eight, mode, arrival, None)?
            .context("Save a supported Standard assignment first")
    }
    pub fn resume(
        pid: u16,
        lib: &Library,
        eight: bool,
        mode: crate::input_mode::Host,
        arrival: Option<crate::catalog::units::Unit>,
        approved: &Automatic,
    ) -> Result<Option<Self>> {
        if approved.paused {
            return Ok(None);
        }
        Self::open(pid, lib, eight, mode, arrival, Some(approved))
    }
    fn open(
        pid: u16,
        lib: &Library,
        eight: bool,
        mode: crate::input_mode::Host,
        arrival: Option<crate::catalog::units::Unit>,
        auto: Option<&Automatic>,
    ) -> Result<Option<Self>> {
        let p = PRODUCTS.get(&pid).context("Unknown input device")?;
        ensure!(
            supported(pid),
            "This connection does not support local input testing"
        );
        let set = lib
            .products
            .get(&p.model)
            .context("Save a local assignment first")?;
        let (rules, warnings, defaults) = selected_rules(p, lib, eight, auto);
        if rules.is_empty()
            && let Some(reason) = warnings.first()
        {
            anyhow::bail!("{reason}")
        }
        if rules.is_empty() {
            return Ok(None);
        }
        let name = playback_profile(set, auto);
        let bank = if crate::product::keymaps::isolated(p.model)
            && crate::product::keymaps::member(set, name).is_some()
        {
            Some(Box::new(set.clone()))
        } else {
            None
        };
        ensure!(
            (1..=32).contains(&rules.len()),
            "Save a supported Standard assignment first"
        );
        let checked = rules.iter().enumerate().fold(0, |mask, (i, r)| {
            mask | (u32::from(matches!(r.trigger, Trigger::Stick(_) | Trigger::Pod(_))) << i)
        });
        let automatic = if auto.is_some() {
            u32::MAX >> (32 - rules.len())
        } else {
            0
        };
        let travel = travel::required(&rules);
        ensure!(
            travel == 0
                || (arrival.is_some_and(|u| u.pid == pid && !u.bluetooth)
                    && pid == travel::PID
                    && auto.is_none()),
            "Connect this keyboard directly by USB"
        );
        let checked = checked | automatic | travel;
        let mut control = Control::automatic(automatic);
        if bank.is_some()
            && let Some(unit) = arrival.filter(|u| u.pid == pid && !u.bluetooth)
        {
            control.steps = Some(maps::Steps::new(unit));
        }
        if let Some(plan) = auto
            && plan.linked()
            && inputs::layer_target(p.model)
        {
            control.links = Some(ShiftLinks::new(plan));
        }
        let state = Arc::new(control);
        let ctl = state.clone();
        let input = rules.clone();
        let worker = thread::Builder::new().name("local controls".into()).spawn(
            crate::catalog::units::scoped(move || run(pid, &input, eight, &ctl, mode)),
        )?;
        Ok(Some(Self {
            model: p.model,
            name: name.to_owned(),
            approval: auto.cloned(),
            assignments: set.entries[name].clone(),
            bank,
            switches: set.preferences.get(name).and_then(Mappings::get).cloned(),
            macros: lib.macros.clone(),
            eight,
            checked,
            travel,
            defaults,
            keep_native: false,
            checked_native: false,
            rules,
            state,
            worker: Some(worker),
        }))
    }
    pub fn links_current(&self, keys: &BTreeSet<Chord>, mouse: Option<&mouse_shift::Hold>) -> bool {
        self.state
            .links
            .as_ref()
            .map_or(keys.is_empty() && mouse.is_none(), |l| {
                l.allowed == *keys && l.mouse.as_ref() == mouse
            })
    }
    pub fn hold_shift(&self, registry: &Registry, key: Chord, at: Instant) {
        if self.playing()
            && let Some(links) = &self.state.links
        {
            links.press(registry, key, at);
        }
    }
    pub fn automatic(&self) -> bool {
        self.state.automatic != 0
    }
    pub fn still_approved(&self, plan: &Automatic) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|a| a.same_approval(plan))
    }
    pub fn profile(&self) -> &str {
        &self.name
    }
    /// Masks use the original rule indices. A skipped source is still
    /// saved, but was never enabled for this session.
    pub fn inactive(&self) -> &[(u32, &'static str)] {
        self.state.inactive.get().map_or(&[], Vec::as_slice)
    }
    pub fn identifying(&self) -> bool {
        self.state.identifying.load(Ordering::Acquire)
    }
    pub fn keymap(&self) -> Option<u8> {
        let p = self.bank.as_ref()?;
        let initial = crate::product::keymaps::member(p, &self.name)?;
        let active = self.state.active_map.load(Ordering::Acquire) as u8;
        Some(if active == 0 { initial.id } else { active })
    }
    pub fn current(&self, lib: &Library) -> bool {
        lib.products.get(&self.model).is_some_and(|p| {
            let name = playback_profile(p, self.approval.as_ref());
            name == self.name
                && p.entries.contains_key(name)
                && (!crate::product::keymaps::isolated(self.model)
                    || self.bank.as_deref() == crate::product::keymaps::member(p, name).map(|_| p))
                && p.entries[name][0] == self.assignments[0]
                && (!inputs::layer_target(self.model) || p.entries[name][1] == self.assignments[1])
                && p.preferences.get(name).and_then(Mappings::get) == self.switches.as_ref()
                && inputs::stick_preference_for(&PRODUCTS[&self.model], p, name)
                    .is_none_or(|mode| mode == self.eight)
        }) && self.macros == lib.macros
    }
    /// A completed automatic session can resume only after a clean stop.
    pub fn completed(&mut self) -> Option<Result<()>> {
        self.worker.as_ref()?.is_finished().then(|| self.stop())
    }
    pub fn stop(&mut self) -> Result<()> {
        if !self.state.cancel.swap(true, Ordering::AcqRel) {
            self.state.wake_map();
        }
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Local playback stopped unexpectedly"))??;
        }
        Ok(())
    }
    pub fn seen(&self) -> u32 {
        self.state.seen.load(Ordering::Acquire)
    }
    pub fn armed(&self) -> u32 {
        self.state.armed.load(Ordering::Acquire)
    }
    pub fn playing(&self) -> bool {
        self.state.playing.load(Ordering::Acquire)
    }
    /// A listener can test or replace only a subset of the saved controls.
    /// Match the device's report code, never its translated button label.
    pub fn playing_special(&self, lib: &Library, id: &str, shift: bool) -> bool {
        let Some(code) = reports::code(self.model, id) else {
            return false;
        };
        let armed = self.armed();
        self.playing()
            && !self.state.cancel.load(Ordering::Acquire)
            && self.worker.as_ref().is_some_and(|w| !w.is_finished())
            && self.rules.iter().enumerate().any(|(i, rule)| {
                armed & (1 << i) != 0
                    && rule.trigger == Trigger::Special(code)
                    && match &rule.caption {
                        Caption::Layers(layers) => {
                            !matches!(layers[usize::from(shift)], Caption::Default(_))
                        }
                        _ => !shift,
                    }
            })
            && self.current(lib)
    }
    pub fn wheels(&self) -> u32 {
        replacement::wheel_mask(&self.rules)
    }
    pub fn replacing(&self) -> u32 {
        self.state.replace.load(Ordering::Acquire)
    }
    pub fn isolated(&self) -> bool {
        self.state.isolated.load(Ordering::Acquire)
    }
    pub fn verified(&self) -> u32 {
        self.state.verified.load(Ordering::Acquire)
    }
    pub fn needs_mode(&self) -> bool {
        if crate::catalog::switchblade::supported(self.model) {
            return false;
        }
        (self.automatic() && self.wheels() != 0)
            || self.checked & !self.wheels() != 0
            || (cfg!(any(windows, target_os = "macos"))
                && self.state.media.load(Ordering::Acquire) & self.checked & self.wheels() != 0)
    }
    /// The Windows Tartarus V2 can report lighting in either input mode.
    /// This exception applies to a control refresh only, never to writes.
    pub fn blocks_inspect(&self) -> bool {
        self.replacing() != 0 && self.needs_mode() && !(cfg!(windows) && self.model == 0x022b)
    }
    pub fn missing_modifier(&self) -> bool {
        maps::missing_modifier(&self.rules, self.checked)
    }
    pub fn ready_to_test(&self) -> bool {
        // A key can have no vendor report until the switch. In particular,
        // don't make a user trigger Screen Lock to select a replacement.
        self.checked != 0
            && self.checked & self.travel == self.travel
            && !self.missing_modifier()
            && self.checked & self.wheels() & !self.seen() == 0
            && !self.keep_native
            && self.armed() == 0
            && self.replacing() == 0
    }
    pub fn required_travel(&self) -> u32 {
        self.travel
    }
    pub fn permits_native(&self) -> bool {
        !keypad::supported(self.model)
            && !matches!(self.model, cooling::PID | pod::PID)
            && !self
                .rules
                .iter()
                .enumerate()
                .any(|(i, r)| self.checked & (1 << i) != 0 && r.program == Program::Disabled)
    }
    pub fn test_replacement(&self) {
        if self.ready_to_test() {
            let _ = self.state.replace.compare_exchange(
                0,
                self.checked,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
    pub fn ready_to_enable(&self) -> bool {
        if self.checked == 0
            || self.missing_modifier()
            || self.armed() != 0
            || self.state.cancel.load(Ordering::Acquire)
            || self.state.held.load(Ordering::Acquire) & self.checked != 0
        {
            return false;
        }
        if self.keep_native {
            return self.checked & self.defaults == 0
                && self.permits_native()
                && self.replacing() == 0
                && self.seen() & self.checked == self.checked;
        }
        self.replacing() == self.checked
            && self.isolated()
            && self.verified() == self.checked
            && (self.checked & !self.wheels() == 0 || self.checked_native)
    }
    pub fn enable(&self, checked: u32) {
        if checked == self.checked && self.ready_to_enable() {
            let _ =
                self.state
                    .armed
                    .compare_exchange(0, checked, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[derive(Default)]
struct Gate {
    signal: Option<Signal>,
    down: bool,
}
impl Gate {
    // Choose a single collection even when a device sends both consumer
    // and vendor reports for the same input. Don't emit a held test press.
    fn edge(&mut self, kind: Signal, down: bool) -> bool {
        if down && self.signal.is_none() {
            self.signal = Some(kind);
        }
        if self.signal != Some(kind) || self.down == down {
            return false;
        }
        self.down = down
            && !matches!(
                kind,
                Signal::Wheel | Signal::Replaced | Signal::Cooling | Signal::Pod
            );
        true
    }
}

fn dispatch<S: player::Sink>(
    rules: &[Rule],
    gates: &mut [Gate],
    ctl: &Control,
    mut player: Option<&mut Player<S>>,
    kind: Signal,
    sample: Sample<'_>,
) -> Result<()> {
    if ctl.cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let enabled = ctl.armed.load(Ordering::Acquire);
    let replacing = ctl.replace.load(Ordering::Acquire);
    let isolated = ctl.isolated.load(Ordering::Acquire);
    // Process releases first, then modifiers before ordinary presses from
    // the same physical report. Preserve input order within each group.
    let mut presses = [0u32; 2];
    for down in [false, true] {
        for (i, rule) in rules.iter().enumerate() {
            let bit = 1 << i;
            let Some((kind, sample)) = sample.for_input(kind, rule.trigger) else {
                continue;
            };
            if sample.pressed(rule.trigger) != Some(down) {
                continue;
            }
            let selected = replacing & bit != 0;
            if selected {
                if !isolated {
                    continue;
                }
                // An ordinary consumer press would still reach the OS.
                ensure!(
                    !(down
                        && matches!(
                            (rule.trigger, sample),
                            (Trigger::Special(_) | Trigger::Pod(_), Sample::Media(_))
                        )),
                    "{}\nThe device still sends the original media action. Replacement stopped.",
                    rule.input
                );
                if !matches!(
                    (rule.trigger, kind, sample),
                    (
                        Trigger::Special(_) | Trigger::Dynamic(_),
                        Signal::Special,
                        Sample::Keys(_)
                    ) | (Trigger::Cooling(_), Signal::Cooling, Sample::Cooling(_))
                        | (Trigger::Pod(_), Signal::Pod, Sample::Pod(_))
                        | (Trigger::Keypad(_), Signal::Keypad, Sample::Button(..))
                        | (Trigger::Stick(_), Signal::Stick, Sample::Dirs(_))
                        | (Trigger::Volume { .. }, Signal::Replaced, Sample::Pulse(_))
                ) {
                    continue;
                }
            } else if kind == Signal::Replaced {
                continue;
            }
            if enabled == 0 && down && matches!(rule.trigger, Trigger::Volume { .. }) {
                match kind {
                    Signal::Wheel => {
                        ctl.pulses.fetch_or(bit, Ordering::Release);
                    }
                    Signal::Consumer => {
                        ctl.media.fetch_or(bit, Ordering::Release);
                    }
                    _ => {}
                }
            }
            if !gates[i].edge(kind, down) {
                continue;
            }
            if enabled == 0 {
                // Require the entire press/release sequence, or one wheel detent.
                if gates[i].down {
                    ctl.held.fetch_or(bit, Ordering::Release);
                } else {
                    ctl.held.fetch_and(!bit, Ordering::Release);
                    if selected {
                        ctl.verified.fetch_or(bit, Ordering::Release);
                    } else {
                        ctl.seen.fetch_or(bit, Ordering::Release);
                    }
                }
            } else if enabled & (1 << i) != 0
                && let Some(p) = player.as_deref_mut()
            {
                if down {
                    let modifier = match &rule.program {
                        Program::Modifier => true,
                        Program::Bank(bank) => bank.selects_layer(p.active_map())?,
                        _ => false,
                    };
                    presses[usize::from(!modifier)] |= bit;
                } else {
                    p.event(i, &rule.program, false)?;
                    ctl.set_active_map(p.active_map());
                }
            }
        }
    }
    if let Some(p) = player {
        for mut group in presses {
            while group != 0 {
                let i = group.trailing_zeros() as usize;
                group &= group - 1;
                let program = &rules[i].program;
                p.event(i, program, true)?;
                p.tick(i, program, Instant::now())?;
                if matches!(
                    sample,
                    Sample::Pulse(_) | Sample::Cooling(_) | Sample::Pod(_)
                ) {
                    p.event(i, program, false)?;
                }
                ctl.set_active_map(p.active_map());
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Playback {
    travel: Option<travel::Input>,
    capture: Option<Capture>,
    player: Option<Player<player::Devices>>,
}

fn run(
    pid: u16,
    rules: &[Rule],
    eight: bool,
    ctl: &Control,
    mode: crate::input_mode::Host,
) -> Result<()> {
    #[cfg(windows)]
    let mut device = ctl.open_inputs(
        pid,
        rules,
        replacement::missing_wheel_filter,
        |triggers| Listener::open(pid, triggers.into_iter()),
        Listener::missing_key_report,
    )?;
    #[cfg(not(windows))]
    let mut device = Listener::open(pid, rules.iter().map(|r| r.trigger))?;
    let mut playback = Playback::default();
    let result = listen(pid, rules, eight, ctl, &mode, &mut device, &mut playback);
    ctl.playing.store(false, Ordering::Release);
    ctl.wake_map();
    // Release playback keys before returning the device to normal use.
    let released = playback.player.as_mut().map_or(Ok(()), Player::release_all);
    ctl.active_map.store(0, Ordering::Release);
    let restored = playback
        .travel
        .map_or(Ok(()), travel::Input::finish)
        .and(playback.capture.map_or(Ok(()), Capture::finish));
    finish_playback(ctl.automatic != 0, result, released, restored)
}

fn finish_playback(
    automatic: bool,
    result: Result<()>,
    released: Result<()>,
    restored: Result<()>,
) -> Result<()> {
    if released.is_ok() && restored.is_ok() {
        // Only a clean interruption can be retried automatically.
        return match result {
            Err(e) if automatic && e.is::<DesktopChanged>() => Ok(()),
            other => other,
        };
    }
    // Keep each error on its own line for translation. An interrupted
    // session with failed cleanup is always a failure, never a retry.
    let mut messages = Vec::new();
    if let Err(e) = restored {
        messages.push(format!(
            "Could not verify restoration of the original input mode. Reconnect the device before trying again. {e:#}"
        ));
    }
    for e in [released, result].into_iter().filter_map(Result::err) {
        messages.push(format!("{e:#}"));
    }
    Err(anyhow::Error::msg(messages.join("\n")))
}

// HID collections are enumerated in either order. If the keyboard also
// emits an ordinary consumer action, detect it before delivering the private
// snapshots from this same bounded drain. Never replay a rejected batch.
fn check_media_first(
    read: impl FnOnce(&mut dyn FnMut(Signal, Sample<'_>) -> Result<()>) -> Result<()>,
    mut send: impl FnMut(Signal, Sample<'_>) -> Result<()>,
) -> Result<()> {
    let mut pending = Vec::new();
    read(&mut |kind, sample| {
        if let (Signal::Special, Sample::Keys(keys)) = (kind, sample) {
            pending.push(keys.to_vec());
            Ok(())
        } else {
            send(kind, sample)
        }
    })?;
    for keys in pending {
        send(Signal::Special, Sample::Keys(&keys))?;
    }
    Ok(())
}

// Check the device stream against the replacement filter before delivering
// captured events, in the same order during the dry run and live playback.
fn drain_events(
    device: &mut Listener,
    capture: &mut Option<Capture>,
    eight: bool,
    media_keys: bool,
    mut send: impl FnMut(Signal, Sample<'_>) -> Result<()>,
) -> Result<()> {
    let checked = |kind, sample: Sample<'_>| {
        if let Some(filter) = capture.as_ref() {
            filter.check(sample)?;
        }
        send(kind, sample)
    };
    if capture.is_some() && media_keys {
        check_media_first(|read| device.drain(eight, read), checked)?;
    } else {
        device.drain(eight, checked)?;
    }
    if let Some(filter) = capture.as_mut() {
        filter.drain(send)?;
    }
    Ok(())
}

fn listen(
    pid: u16,
    rules: &[Rule],
    eight: bool,
    ctl: &Control,
    mode: &crate::input_mode::Host,
    device: &mut Listener,
    playback: &mut Playback,
) -> Result<()> {
    let Playback {
        capture,
        player,
        travel,
    } = playback;
    let media_keys = rules.iter().any(
        |rule| matches!(rule.trigger, Trigger::Special(code) if reports::media(code).is_some()),
    );
    let wheels = replacement::wheel_mask(rules) & ctl.available();
    ctl.select_auto(
        wheels,
        if wheels != 0 {
            device.wheel_source()?
        } else {
            None
        },
    );
    let mut gates: Vec<Gate> = rules.iter().map(|_| Gate::default()).collect();
    let mut deadline = None;
    let mut prepared = None;
    while !ctl.cancel.load(Ordering::Acquire) {
        #[cfg(windows)]
        replacement::check_desktop()?;
        if ctl.identifying.load(Ordering::Acquire) {
            let mut source = None;
            device.drain(eight, |kind, sample| {
                let media = match (kind, sample) {
                    (Signal::Wheel, Sample::Pulse(n)) if n != 0 => false,
                    (Signal::Consumer, Sample::Media(-1 | 1)) => true,
                    _ => return Ok(()),
                };
                ensure!(
                    source.is_none_or(|old| old == media),
                    "The wheel sent both scroll and volume. Try Test inputs in Local playback."
                );
                source = Some(media);
                Ok(())
            })?;
            ctl.select_auto(wheels, source);
            if source.is_none() {
                thread::sleep(Duration::from_millis(3));
                continue;
            }
        }
        let replace = ctl.replace.load(Ordering::Acquire);
        if replace != 0 && capture.is_none() && travel.is_none() {
            let (digital, positions) = travel::split(rules, replace)?;
            let selection = (digital != 0)
                .then(|| Selection::new(rules, digital, ctl, eight))
                .transpose()?;
            for (i, rule) in rules.iter().enumerate() {
                if replace & (1 << i) != 0 {
                    device.require_vendor(rule.trigger)?;
                    if matches!(rule.trigger, Trigger::Special(_))
                        && rule.program == Program::Modifier
                    {
                        device.require_simultaneous_keys()?;
                    }
                }
            }
            prepared = Some(player::prepare(rules, replace)?);
            // Both Save and manual testing require output preflight.
            // Discard everything queued before isolation.
            device.drain(eight, |_, _| Ok(()))?;
            if ctl.cancel.load(Ordering::Acquire) {
                break;
            }
            if let Some(selection) = selection {
                let _filter = capture.insert(Capture::open(pid, selection, device, mode)?);
                if ctl.cancel.load(Ordering::Acquire) {
                    break;
                }
                #[cfg(windows)]
                _filter.route_keypad(mode)?;
            }
            if let Some(positions) = positions {
                ensure!(
                    pid == travel::PID && ctl.automatic == 0,
                    "Unknown keypad switch"
                );
                let unit = ctl.steps.as_ref().context("Input connection changed")?.unit;
                *travel = Some(travel::Input::open(mode, positions, unit)?);
            }
            device.drain(eight, |_, _| Ok(()))?;
            if let Some(filter) = capture.as_mut() {
                filter.drain(|_, _| Ok(()))?;
                filter.discard_pending();
            }
            #[cfg(windows)]
            replacement::check_desktop()?;
            for (i, g) in gates.iter_mut().enumerate() {
                if replace & (1 << i) != 0 {
                    *g = Gate::default();
                }
            }
            deadline = Some(Instant::now() + Duration::from_secs(60));
            ctl.held.fetch_and(!replace, Ordering::Release);
            ctl.isolated.store(true, Ordering::Release);
        }
        if let Some(c) = capture.as_ref() {
            c.verify()?;
            if player.is_none() {
                ctl.activate_auto();
            }
        }
        ensure!(
            deadline.is_none_or(|d| Instant::now() < d),
            "Replacement test expired. Start a new test to retry."
        );
        if ctl.armed.load(Ordering::Acquire) != 0 && player.is_none() {
            // Test events must never become the first live shortcut.
            drain_events(device, capture, eight, media_keys, |kind, sample| {
                dispatch(rules, &mut gates, ctl, player.as_mut(), kind, sample)
            })?;
            if let Some(c) = capture.as_mut() {
                c.discard_pending();
            }
            if ctl.cancel.load(Ordering::Acquire) {
                break;
            }
            let output = match prepared.take() {
                Some(o) => o,
                None => player::prepare(rules, ctl.armed.load(Ordering::Acquire))?,
            };
            if let Some(input) = travel.as_mut() {
                input.begin()?;
            }
            *player = Some(Player::new(output, rules.len()));
            deadline = None;
            if let Some(steps) = &ctl.steps {
                steps.activate();
            }
            ctl.playing.store(true, Ordering::Release);
            ctl.wake_map();
        }
        if let Some(p) = player.as_mut() {
            ctl.advance_keymap(rules, p)?;
        }
        if let (Some(links), Some(p)) = (&ctl.links, player.as_mut()) {
            p.external_shift(links.shifted())?;
        }
        drain_events(device, capture, eight, media_keys, |kind, sample| {
            dispatch(rules, &mut gates, ctl, player.as_mut(), kind, sample)
        })?;
        if let Some(input) = travel.as_mut() {
            input.drain(rules, &mut gates, ctl, player.as_mut())?;
        }
        if let Some(p) = player.as_mut()
            && !ctl.cancel.load(Ordering::Acquire)
        {
            let now = Instant::now();
            for (i, rule) in rules.iter().enumerate() {
                p.tick(i, &rule.program, now)?;
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
    Ok(())
}
