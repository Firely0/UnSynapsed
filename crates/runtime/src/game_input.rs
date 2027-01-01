//! Foreground game key rules. A saved pair table never starts playback.
//! Only the selected switches matter. No typed text is collected, logged,
//! replayed later or sent to the application.
use crate::product::{Preference, preference_key};
use crate::{
    catalog::Product,
    foreground::Target,
    game_keys::{Pairs, depth, pad, pair_key, response},
    input_mode,
    pairing::radio::InputSource,
    product::Profiles,
};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

mod assignments;
pub mod blocking;
mod claims;
#[cfg(any(windows, target_os = "linux"))]
mod mask;
#[cfg(any(windows, target_os = "linux"))]
use mask::Block;
pub mod hybrid;
mod pointer;
pub mod quick;
#[cfg(feature = "test-support")]
pub mod script;
mod stream;
pub mod typing;
pub use stream::{Rule as TravelRule, Tester};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

/// Wayland routes only the reviewed physical inputs. Keep descriptions
/// and approval boundaries distinct from the seat-wide desktop backends.
pub fn device_scoped() -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::foreground::LINUX_SESSION.wayland
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub live_dpi: Option<(u16, [u16; 2])>,
    pub live_buttons: Option<crate::catalog::buttons::live::Plan>,
    pub pairs: Vec<[u8; 2]>,
    /// Connection whose Gaming Mode gates only the reviewed Snap Tap pairs.
    pub gaming_only: Option<u16>,
    /// Activation belongs to the reviewed keyboard profile, which can differ
    /// from the profile currently visible in the device editor.
    pub local_gaming: Option<crate::catalog::Value>,
    // A shortcut mask can require fullscreen even if the user chose
    // always-on pairs, or the hardware Gaming Mode lamp is off.
    fullscreen_shortcuts: bool,
    pub travel: Option<stream::Plan>,
    assignments: assignments::Table,
    // Both kinds require a separate opt-in per USB arrival and program.
    // Never merge them into a profile or persist them with a game.
    manual_mouse: Option<(u16, MouseSession)>,
    #[cfg(any(windows, target_os = "linux"))]
    block: Block,
    #[cfg(target_os = "linux")]
    keyboard: Option<u16>,
    // The owning connection disambiguates layer changes on every platform,
    // and the physical USB source of a reviewed Wayland input.
    owners: BTreeMap<u8, u16>,
    connections: BTreeMap<u16, InputSource>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseSession {
    Buttons,
    DisabledWheel,
}
impl MouseSession {
    fn allows(self, pid: u16, key: u8) -> bool {
        use crate::game_keys::{mouse_ports, pointer::Button};
        mouse_ports::eligible(pid, key)
            && (self == Self::Buttons || key == Button::Up as u8 || key == Button::Down as u8)
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Activation {
    pairs: bool,
    shortcuts: bool,
}

impl Config {
    fn check_mouse_session(&self, pid: u16) -> Result<()> {
        let Some((owner, session)) = self.manual_mouse else {
            return Ok(());
        };
        ensure!(
            owner == pid
                && (session == MouseSession::DisabledWheel
                    || cfg!(windows)
                    || (device_scoped() && crate::game_keys::mouse_ports::wayland(pid)))
                && self.connections.get(&pid).is_some_and(|source| {
                    source.arrival.pid == pid
                        && !source.arrival.bluetooth
                        && source.arrival != source.arrival.persistent()
                        && source.child.is_none()
                })
                && self.sources().all(|&key| session.allows(pid, key)),
            "The selected device changed. Refresh the device list."
        );
        Ok(())
    }
    pub fn bind_input(
        &mut self,
        pid: u16,
        arrival: crate::catalog::units::Unit,
        child: Option<(u16, &crate::pairing::Inventory)>,
    ) -> Result<()> {
        ensure!(
            self.includes(pid) && !self.connections.contains_key(&pid),
            "Choose one input profile per device."
        );
        self.attach_input(pid, arrival, child)
    }

    fn attach_input(
        &mut self,
        pid: u16,
        arrival: crate::catalog::units::Unit,
        child: Option<(u16, &crate::pairing::Inventory)>,
    ) -> Result<()> {
        let child = match child {
            Some((id, inventory)) => {
                let Some((slot, count)) = inventory
                    .awake_slot(id)
                    .filter(|_| inventory.receiver == arrival.pid)
                else {
                    anyhow::bail!("The selected device changed. Refresh the device list.");
                };
                Some((id, slot, count))
            }
            None => {
                ensure!(
                    arrival.pid == pid,
                    "The selected device changed. Refresh the device list."
                );
                None
            }
        };
        self.connections.insert(pid, InputSource { arrival, child });
        Ok(())
    }

    /// Only the digest is stored. The routing and compiled programs include
    /// both layers, playback modes and the expanded steps of nested macros.
    pub fn approval(&self, game: &crate::games::Game) -> Result<[u8; 32]> {
        use ring::digest::{SHA256, digest};
        ensure!(
            !game.removed
                && self.manual_mouse.is_none()
                && game.program.is_some()
                && game.local_inputs().next().is_some()
                && game.local_dpi == self.live_dpi.is_some()
                && (self.live_buttons.is_none() || game.mouse.is_some())
                && !self.empty()
                && self.travel.is_none(),
            "Choose a supported local profile and program first."
        );
        let reviewed = (
            "linked-inputs-v1",
            std::env::consts::OS,
            &game.program,
            &game.keyboard,
            &game.mouse,
            &self.assignments,
            &self.pairs,
            self.live_dpi,
            #[cfg(windows)]
            self.block,
        );
        // Preserve approvals for untouched links. Moving from a keyboard
        // filter to a device-specific overlay requires an explicit review.
        let bytes = match &self.live_buttons {
            Some(plan) => serde_json::to_vec(&("linked-buttons-v1", reviewed, plan))?,
            None => serde_json::to_vec(&reviewed)?,
        };
        let bytes = if let Some(package) = &game.package {
            serde_json::to_vec(&("linked-windows-package-v1", package, bytes))?
        } else {
            bytes
        };
        let bytes = if let Some(pid) = self.gaming_only {
            serde_json::to_vec(&("linked-snap-tap-gaming-v1", pid, self.local_gaming, bytes))?
        } else {
            bytes
        };
        let bytes = if self.fullscreen_shortcuts {
            serde_json::to_vec(&("linked-shortcuts-fullscreen-v1", bytes))?
        } else {
            bytes
        };
        // An X11 passive grab is not permission to take a physical node.
        // Bind a Wayland review to the exact source ownership as well.
        #[cfg(target_os = "linux")]
        let bytes = if crate::foreground::LINUX_SESSION.wayland && self.needs_filter() {
            // Only the receiver has an evdev identity. A prior approval
            // for a child PID alone must never authorize that wider scope.
            use crate::catalog::onboard::local::physical::record::Sources;
            let shared = self
                .wayland_inputs()
                .is_ok_and(|inputs| inputs.into_values().any(Sources::receiver));
            serde_json::to_vec(&(
                if shared {
                    "wayland-receiver-v1"
                } else {
                    "wayland-input-v1"
                },
                self.block,
                self.keyboard,
                &self.owners,
                bytes,
            ))?
        } else {
            bytes
        };
        let bytes = if !self.connections.is_empty() || !game.additional_keyboards.is_empty() {
            let connections: BTreeMap<_, _> = self
                .connections
                .iter()
                .map(|(&pid, source)| (pid, (source.arrival.folder(), source.child)))
                .collect();
            serde_json::to_vec(&(
                "linked-sources-v1",
                &game.additional_keyboards,
                connections,
                &self.owners,
                digest(&SHA256, &bytes).as_ref(),
            ))?
        } else {
            bytes
        };
        Ok(digest(&SHA256, &bytes).as_ref().try_into()?)
    }
    pub fn saved(p: &Product, store: Option<&Profiles>) -> Result<Self> {
        let mut result = Self::default();
        let Some(set) = store else {
            return Ok(result);
        };
        let Some(prefs) = set.preferences.get(&set.selected) else {
            return Ok(result);
        };
        if let Some(pairs) = crate::game_keys::active_pairs(p, prefs) {
            pairs.validate()?;
            result.pairs = pairs.0;
            if crate::game_keys::gaming_only(prefs) {
                result.gaming_only = Some(p.pid);
                if crate::catalog::gaming::control(p).is_none() {
                    result.local_gaming = crate::catalog::gaming::local(prefs);
                }
            }
        }
        #[cfg(any(windows, target_os = "linux"))]
        if platform::profile_shortcuts()
            && !crate::catalog::onboard::actuation::gaming::available(p.pid)
            && matches!(p.family, "Keyboard" | "Laptop" | "Keypad")
        {
            let enabled = set
                .settings
                .get(&set.selected)
                .and_then(|values| values.get(&p.pid))
                .and_then(|values| {
                    values
                        .get("Gaming mode")
                        .or_else(|| values.get("Gaming Mode"))
                });
            // A pair's conditional activation cannot grant permission to
            // block an older shortcut disabled in the linked profile.
            // Preserve the reviewed foreground policy even on a keyboard
            // that offers an optional, separate desktop-wide session.
            result.block = Block::saved(prefs, enabled);
            result.fullscreen_shortcuts = result.block != Block::default()
                && enabled
                    .copied()
                    .or_else(|| crate::catalog::gaming::local(prefs))
                    == Some(crate::catalog::Value::FullscreenOnly);
        }
        let mut travel = stream::Plan::configure(p, prefs, &result.pairs)?;
        if let Some(plan) = &mut travel {
            plan.keyboard(p, set, &result.pairs);
        }
        result.travel = travel;
        #[cfg(target_os = "linux")]
        if !result.empty() {
            result.keyboard = Some(p.pid);
        }
        Ok(result)
    }
    fn activation(&self, gaming: bool, fullscreen: bool) -> Activation {
        Activation {
            pairs: self.gaming_only.is_none() || gaming,
            shortcuts: !self.fullscreen_shortcuts || fullscreen,
        }
    }
    /// Typing Mode retains only the effective Gaming Mode shortcut mask.
    /// Wayland must still verify the physical owner of each blocked key.
    fn typing_mask(&self) -> Self {
        Self {
            #[cfg(any(windows, target_os = "linux"))]
            block: self.block,
            #[cfg(target_os = "linux")]
            keyboard: self.keyboard,
            #[cfg(target_os = "linux")]
            owners: self.owners.clone(),
            #[cfg(target_os = "linux")]
            connections: self.connections.clone(),
            ..Self::default()
        }
    }
    fn effective(&self, active: Activation) -> std::borrow::Cow<'_, Self> {
        if active.pairs && active.shortcuts {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut config = self.clone();
        if !active.pairs {
            config.pairs.clear();
        }
        #[cfg(any(windows, target_os = "linux"))]
        if !active.shortcuts {
            config.block = Block::default();
        }
        std::borrow::Cow::Owned(config)
    }
    fn sources(&self) -> impl Iterator<Item = &u8> {
        self.pairs
            .iter()
            .flatten()
            .chain(
                self.travel
                    .iter()
                    .flat_map(|p| p.sources())
                    .filter(|k| !self.pairs.iter().any(|p| p.contains(k))),
            )
            .chain(self.assignments.sources())
    }
    pub fn needs_filter(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        if self.block != Block::default() {
            return true;
        }
        self.sources().next().is_some()
    }
    pub fn empty(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        if self.block != Block::default() {
            return false;
        }
        self.live_dpi.is_none()
            && self.live_buttons.is_none()
            && self.pairs.is_empty()
            && self.travel.is_none()
            && self.assignments.is_empty()
    }
}

/// Last input wins. A repeat of a suppressed key is not a new press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Pass,
    Consume,
    Swap { up: u8, down: u8 },
}
#[derive(Default)]
struct State {
    pairs: Vec<Pair>,
    inherited: BTreeSet<u8>,
    suppressed: BTreeSet<u8>,
    routing: assignments::Routing,
}
#[derive(Debug, Default)]
struct Pair {
    keys: [u8; 2],
    held: [bool; 2],
    active: Option<usize>,
}
impl State {
    fn new(config: &Config) -> Self {
        Self {
            routing: Default::default(),
            inherited: BTreeSet::new(),
            suppressed: config
                .travel
                .iter()
                .flat_map(|p| p.sources().copied())
                .collect(),
            pairs: config
                .pairs
                .iter()
                .map(|&keys| Pair {
                    keys,
                    ..Default::default()
                })
                .collect(),
        }
    }
    fn open(config: &Config, target: &Target) -> Result<Self> {
        let mut state = Self::new(config);
        state.routing = assignments::Routing::begin(target, config)?;
        Ok(state)
    }
    fn change(&mut self, usage: u8, down: bool) -> Change {
        // The application received the press before this listener started.
        // Never turn a repeat into a new pair or assignment, or swallow its up.
        if self.inherited.contains(&usage) {
            if !down {
                self.inherited.remove(&usage);
            }
            return Change::Pass;
        }
        if let Some(change) = self.routing.change(usage, down) {
            return change;
        }
        if self.suppressed.contains(&usage) {
            return Change::Consume;
        }
        for p in &mut self.pairs {
            let Some(i) = p.keys.iter().position(|&k| k == usage) else {
                continue;
            };
            if p.held[i] == down {
                return if !down || p.active == Some(i) {
                    Change::Pass
                } else {
                    Change::Consume
                };
            }
            p.held[i] = down;
            let previous = p.active;
            if down {
                p.active = Some(i);
            } else if p.active == Some(i) {
                p.active = p.held[i ^ 1].then_some(i ^ 1);
            } else {
                return Change::Consume;
            }
            if let (Some(was), Some(now)) = (previous, p.active) {
                return Change::Swap {
                    up: p.keys[was],
                    down: p.keys[now],
                };
            }
            return Change::Pass;
        }
        Change::Pass
    }
    fn held(&self) -> impl Iterator<Item = u8> + '_ {
        self.pairs
            .iter()
            .filter_map(|p| p.active.map(|i| p.keys[i]))
    }
    fn finish_output(
        &mut self,
        uncertain: Option<u8>,
        mut release: impl FnMut(u8) -> Result<()>,
    ) -> Result<()> {
        // A failed swap can leave either key down. Try both releases, then
        // every other pair and the playback worker even on a declined retry.
        let mut result = Ok(());
        for key in uncertain.into_iter().chain(self.held()) {
            result = result.and(release(key).or_else(|_| release(key)));
        }
        self.pairs.clear();
        self.inherited.clear();
        result.and(self.routing.finish())
    }
}

/// A running input filter failed to shut down cleanly. Callers must not
/// automatically install a replacement until the failure is acknowledged.
#[derive(Debug)]
pub struct ReleaseError(pub anyhow::Error);
impl std::fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}
impl std::error::Error for ReleaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

fn guard_running(guard: &mut platform::Guard) -> Result<bool> {
    #[cfg(windows)]
    {
        // A failed observer and a failed key release have different
        // recovery paths. Windows reports the latter as ReleaseError.
        guard.running()
    }
    #[cfg(not(windows))]
    {
        Ok(guard.running().map_err(ReleaseError)?)
    }
}

pub struct Session {
    pub pid: u16,
    pub profile: String,
    pub game: String,
    pub path: std::path::PathBuf,
    pub config: Config,
    stream: Option<stream::Stream>,
    typing: bool,
    activation: Activation,
    active: Option<(Target, Option<platform::Guard>)>,
    filter_claim: Option<claims::Claim>,
    legacy_host: Option<input_mode::Host>,
    legacy: Option<input_mode::legacy::Guard>,
    dpi_lease: Option<std::sync::Arc<()>>,
    button_lease: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl Session {
    pub fn new(
        pid: u16,
        profile: String,
        game: String,
        path: std::path::PathBuf,
        config: Config,
        worker: &crate::worker::Worker,
    ) -> Result<Self> {
        ensure!(
            path.is_absolute() && path.is_file(),
            "Choose the game executable in Linked Games"
        );
        ensure!(
            !config.empty(),
            "Enable a gaming shortcut or a key pair first"
        );
        config.check_mouse_session(pid)?;
        Pairs(config.pairs.clone()).validate()?;
        // Check foreground eligibility before arming a link or entering
        // a switch travel test. Every per-process Mac filter needs AX,
        // including a plain mouse profile with no Snap Tap pairs.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if !unsynapsed_engine::TEST_SUPPORT
            && (!config.pairs.is_empty()
                || (device_scoped() || cfg!(target_os = "macos")) && config.needs_filter())
        {
            #[cfg(target_os = "linux")]
            if device_scoped() {
                config.wayland_inputs()?;
            }
            platform::preflight_pairs()?;
        }
        let stream = config
            .travel
            .as_ref()
            .map(|plan| {
                stream::Stream::start(plan.clone(), Some(path.clone()), worker.input_mode())
            })
            .transpose()?;
        Ok(Self {
            stream,
            typing: false,
            activation: config.activation(false, false),
            pid,
            profile,
            game,
            path,
            legacy_host: config.legacy_macros().map(|_| worker.input_mode()),
            legacy: None,
            config,
            active: None,
            filter_claim: None,
            dpi_lease: None,
            button_lease: None,
        })
    }
    pub fn active(&self) -> bool {
        self.active.is_some() && !self.typing
    }
    pub fn waiting_gaming(&self) -> bool {
        !self.activation.pairs
    }
    pub fn typing_mode(&self) -> bool {
        self.typing
    }
    pub fn typing_requested(&self) -> bool {
        self.stream.as_ref().is_some_and(|s| s.toggle_pending())
    }
    pub fn set_typing(&mut self, on: bool) -> Result<()> {
        if !typing::supported(self.pid) {
            return Ok(());
        }
        if self.typing != on || self.typing_requested() {
            if let Some(stream) = &self.stream {
                stream.type_instead(on);
            }
            self.release_focus()?;
            self.typing = on;
        }
        Ok(())
    }
    pub fn testing(&self) -> Option<Vec<(String, bool, u16)>> {
        self.stream.as_ref().and_then(stream::Stream::testing)
    }
    pub fn enable(&mut self) {
        if let Some(stream) = &mut self.stream {
            stream.enable();
        }
    }
    /// Drop old guards and live leases before installing any new mapping,
    /// including when tabbing backwards. The UI's active indicator also
    /// depends on typing mode and cannot tell us which leases are held.
    pub fn select_link(
        sessions: &mut [Self],
        focus: Option<&std::path::Path>,
    ) -> Result<Option<usize>> {
        let selected = focus.and_then(|path| {
            sessions
                .iter()
                .position(|s| crate::programs::same_path(path, &s.path))
        });
        // Attempt every release even if the first worker failed. A new game
        // must not gain a filter or a live lease on a failed handover.
        let mut released = Ok(());
        for (i, session) in sessions.iter_mut().enumerate() {
            if selected != Some(i) {
                released = released.and(session.release_focus());
            }
        }
        if released.is_err()
            && let Some(i) = selected
        {
            released = released.and(sessions[i].release_focus());
        }
        released.map(|()| selected)
    }
    fn release_live_leases(&mut self) {
        self.dpi_lease = None;
        self.button_lease = None;
        self.legacy = None;
    }
    fn reconcile_live_focus(&mut self, previous: Option<&Target>, next: Option<&Target>) {
        // Only an unchanged, concrete foreground target may retain live
        // mouse settings and the legacy M1–M5 mode when the filter is rebuilt.
        if next.is_none() || previous != next {
            self.release_live_leases();
        }
    }
    pub fn release_focus(&mut self) -> Result<()> {
        let filter = self.finish_filter();
        self.release_live_leases();
        filter.map(|_| ())
    }
    fn finish_filter(&mut self) -> Result<Option<Target>> {
        let _claim = self.filter_claim.take();
        let Some((target, guard)) = self.active.take() else {
            return Ok(None);
        };
        #[cfg(feature = "test-support")]
        script::finish(&self.profile)?;
        if let Some(mut guard) = guard {
            guard.finish().map_err(ReleaseError)?;
        }
        Ok(Some(target))
    }
    pub fn stop(&mut self) -> Result<()> {
        let filter = self.release_focus();
        if let Some(mut stream) = self.stream.take() {
            return filter.and(stream.stop());
        }
        filter
    }
    fn legacy_mode(&mut self, pid: Option<u16>, target: &Target) -> Result<()> {
        let (Some(pid), Some(host)) = (pid, &self.legacy_host) else {
            self.legacy = None;
            return Ok(());
        };
        // Rebuilding only the pair filter must not restore and re-enter
        // the same keyboard's temporary USB mode.
        if let Some(keys) = &self.legacy {
            keys.check()?;
        } else {
            self.legacy = Some(host.legacy_keys(pid, target)?);
        }
        Ok(())
    }
    /// Relinquish desktop-wide input when leaving a device workspace.
    /// Only a reviewed plan with no stream can be resumed after suspension.
    /// A mixed travel/filter session needs a fresh switch test.
    pub fn suspend_desktop(&mut self) -> Result<bool> {
        if !self.config.needs_filter() {
            return Ok(true);
        }
        let resume = self.config.travel.is_none();
        self.stop()?;
        Ok(resume)
    }
    pub fn local_sensitivity(
        &mut self,
        expected: Option<u8>,
    ) -> Option<crate::catalog::sensitivity::Request> {
        use crate::catalog::sensitivity::{Action, Request, Sensor, Trigger};
        // Typing mode may retain a foreground target for OS shortcuts,
        // but must not reacquire a live DPI lease.
        if self.typing {
            return None;
        }
        let (pid, pair) = self.config.live_dpi?;
        let source = *self.config.connections.get(&pid)?;
        let (target, _) = self.active.as_ref()?;
        if self.dpi_lease.is_some() {
            return None;
        }
        let lease = std::sync::Arc::new(());
        let trigger = Trigger::Focus(target.clone(), std::sync::Arc::downgrade(&lease), source);
        self.dpi_lease = Some(lease);
        Some(Request {
            sensor: Sensor::new(pid)?,
            action: Action::Clutch(pair),
            trigger,
            expected,
            expected_key: None,
            power_generation: 0,
        })
    }
    pub fn local_buttons(&mut self) -> Option<crate::catalog::buttons::live::Request> {
        if self.typing
            || self
                .button_lease
                .as_ref()
                .is_some_and(|active| active.load(std::sync::atomic::Ordering::Acquire))
        {
            return None;
        }
        let (target, _) = self.active.as_ref()?;
        let plan = self.config.live_buttons.as_ref()?.clone();
        let source = *self.config.connections.get(&plan.pid)?;
        let lease = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let focus = Some((target.clone(), std::sync::Arc::downgrade(&lease), source));
        self.button_lease = Some(lease);
        Some(crate::catalog::buttons::live::Request { plan, focus })
    }
    pub fn poll(&mut self, gaming_active: bool) -> Result<()> {
        self.poll_checked(gaming_active, None)
    }
    /// A shortcut is a one-shot request for the window at the original press.
    /// A second window of the same executable needs a new press.
    pub fn poll_window(&mut self, gaming_active: bool, expected: &Target) -> Result<bool> {
        self.poll_checked(gaming_active, Some(expected))?;
        Ok(self.active.as_ref().is_some_and(|(t, _)| t == expected))
    }
    fn poll_checked(&mut self, gaming_active: bool, expected: Option<&Target>) -> Result<()> {
        let result = self.poll_inner(gaming_active, expected);
        if result.is_err() {
            // A failed filter or stream transition must not retain live
            // mouse leases or an old keyboard guard until the next poll.
            self.release_focus()?;
        }
        result
    }
    fn poll_inner(&mut self, gaming_active: bool, expected: Option<&Target>) -> Result<()> {
        #[cfg(feature = "test-support")]
        if let Some(result) = script::poll(self) {
            return result;
        }
        let fullscreen = self.config.fullscreen_shortcuts
            && if self.config.local_gaming == Some(crate::catalog::Value::FullscreenOnly) {
                // Both features use the same fullscreen observation.
                gaming_active
            } else {
                crate::foreground::gaming::active() == Some(true)
            };
        let active = self.config.activation(gaming_active, fullscreen);
        self.poll_target(active, expected, crate::foreground::target, |t, path| {
            t.focused() && t.matches_program(path)
        })
    }

    fn poll_target(
        &mut self,
        active: Activation,
        expected: Option<&Target>,
        foreground: impl FnOnce() -> Option<Target>,
        current: impl Fn(&Target, &std::path::Path) -> bool,
    ) -> Result<()> {
        let gate_changed = self.activation != active;
        let previous_target = if gate_changed {
            // A gate change must not hide a failed release or a worker
            // error by dropping the guard before its normal health check.
            let had_target = self.active.is_some();
            let running = match &mut self.active {
                Some((_, Some(guard))) => guard_running(guard)?,
                _ => true,
            };
            let previous = self.finish_filter()?.filter(|target| {
                running && expected.is_none_or(|t| t == target) && current(target, &self.path)
            });
            if previous.is_none() {
                self.release_live_leases();
                if had_target && expected.is_some() {
                    return Ok(());
                }
            }
            self.activation = active;
            previous
        } else {
            None
        };
        if let Some(stream) = &mut self.stream {
            stream.pair_priority(active.pairs);
            stream.poll(None, false)?;
            if stream.testing().is_some() {
                // Testing bypasses the normal foreground reconciliation below.
                // Do not retain an old filter or live mouse leases in this mode.
                self.release_focus()?;
                return Ok(());
            }
        }
        if let Some((target, guard)) = &mut self.active {
            if expected.is_none_or(|t| t == target)
                && current(target, &self.path)
                && guard.as_mut().map_or(Ok(true), guard_running)?
            {
                if let Some(keys) = &self.legacy {
                    keys.check()?;
                }
                if let Some(s) = &mut self.stream {
                    s.poll(Some(target), true)?;
                }
                return Ok(());
            }
            if let Some(s) = &mut self.stream {
                s.poll(None, true)?;
            }
            self.release_focus()?;
            // The worker can observe a brief focus change between UI polls.
            // A window-bound shortcut needs another press even when the
            // original window is already in front again.
            if expected.is_some() {
                return Ok(());
            }
        }
        let Some(target) =
            foreground().filter(|t| expected.is_none_or(|v| t == v) && current(t, &self.path))
        else {
            self.release_focus()?;
            if let Some(stream) = &mut self.stream {
                stream.poll(None, true)?;
            }
            return Ok(());
        };
        if gate_changed {
            self.reconcile_live_focus(previous_target.as_ref(), Some(&target));
        }
        let effective = self.config.effective(active);
        let plain = self.typing.then(|| effective.typing_mask());
        let keys = plain.as_ref().unwrap_or(effective.as_ref());
        let (guard, claim) = if keys.needs_filter() {
            ensure!(
                !unsynapsed_engine::TEST_SUPPORT,
                "Local input is unavailable in test builds"
            );
            keys.check_mouse_session(self.pid)?;
            let claim = claims::Claim::foreground(keys)?;
            (Some(platform::Guard::start(&target, keys)?), Some(claim))
        } else {
            (None, None)
        };
        // hid-razer already exposes these switches on supported Linux
        // systems. Do not take over an interface the kernel has configured.
        #[cfg(target_os = "linux")]
        let native = guard
            .as_ref()
            .is_some_and(platform::Guard::legacy_macros_enabled);
        #[cfg(not(target_os = "linux"))]
        let native = false;
        let legacy = keys.legacy_macros().filter(|_| !native).map(|(pid, _)| pid);
        // A failing listener or legacy-mode start also needs a checked release.
        #[cfg(target_os = "linux")]
        if let Some(stream) = &self.stream {
            stream.bind(guard.as_ref());
        }
        self.active = Some((target.clone(), guard));
        self.filter_claim = claim;
        if let Some(s) = &mut self.stream {
            s.poll(Some(&target), true)?;
        }
        self.legacy_mode(legacy, &target)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Change::*, *};
    #[test]
    fn gaming_gate_removes_only_pairs_and_preserves_legacy_default() {
        let mut config = Config {
            pairs: vec![[4, 7]],
            live_dpi: Some((0x00ab, [800, 800])),
            ..Default::default()
        };
        assert!(config.activation(false, false).pairs);
        config.gaming_only = Some(0x0203);
        assert!(!config.activation(false, false).pairs);
        assert!(config.activation(true, false).pairs);
        let off = config.effective(config.activation(false, false));
        assert!(off.pairs.is_empty());
        assert_eq!(off.live_dpi, config.live_dpi);
        assert_eq!(off.assignments, config.assignments);
        assert_eq!(State::new(&off).change(4, true), Pass);
        assert_eq!(config.pairs, vec![[4, 7]]);
    }
    pub(super) fn leased_session() -> Session {
        Session {
            pid: 0x0203,
            profile: "Default".into(),
            game: "Example".into(),
            path: Default::default(),
            config: Config::default(),
            stream: None,
            typing: false,
            activation: Activation {
                pairs: true,
                shortcuts: true,
            },
            active: None,
            filter_claim: None,
            legacy_host: None,
            legacy: None,
            dpi_lease: Some(std::sync::Arc::new(())),
            button_lease: Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                true,
            ))),
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn failed_release_aborts_switching_and_pause_but_cleans_every_link() {
        for selected in [None, Some(0), Some(2)] {
            let mut links = std::array::from_fn::<_, 3, _>(|i| {
                let mut session = leased_session();
                session.path = std::env::temp_dir().join(format!("example-{i}"));
                session.active = Some((
                    Target {
                        app: "Example".into(),
                        window: 1,
                    },
                    None,
                ));
                session
            });
            let path = selected.map(|i: usize| links[i].path.clone());
            links[1].active.as_mut().unwrap().1 = Some(platform::declining_guard());
            let error = Session::select_link(&mut links, path.as_deref()).unwrap_err();
            assert!(error.is::<ReleaseError>());
            assert_eq!(error.to_string(), "declined release");
            assert!(
                links.iter().all(|s| s.active.is_none()
                    && s.dpi_lease.is_none()
                    && s.button_lease.is_none())
            );
            // A second pause has no stale guard to release.
            assert_eq!(Session::select_link(&mut links, None).unwrap(), None);
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_window_shortcut_cannot_reopen_a_finished_filter_after_brief_focus_loss() -> Result<()> {
        let target = Target {
            app: "Example".into(),
            window: 1,
        };
        for gate in [false, true] {
            for one_shot in [false, true] {
                for ended in [false, true] {
                    let mut session = leased_session();
                    let mut next = session.activation;
                    next.pairs ^= gate;
                    session.active = Some((target.clone(), ended.then(platform::finished_guard)));
                    session.poll_target(
                        next,
                        one_shot.then_some(&target),
                        || Some(target.clone()),
                        |t, _| t == &target,
                    )?;
                    assert_eq!(
                        session.active(),
                        !(one_shot && ended),
                        "gate={gate}, one shot={one_shot}, filter ended={ended}"
                    );
                    assert_eq!(session.dpi_lease.is_none(), ended);
                    assert_eq!(session.button_lease.is_none(), ended);
                    session.stop()?;
                }
            }
        }
        Ok(())
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn release_failure_reaches_typing_gate_and_stop_callers_without_a_live_lease() {
        for action in ["typing", "gate", "stop"] {
            let mut session = leased_session();
            session.pid = 0x266;
            session.config.gaming_only = Some(session.pid);
            session.active = Some((
                Target {
                    app: "Example".into(),
                    window: 1,
                },
                Some(platform::declining_guard()),
            ));
            let error = match action {
                "typing" => session.set_typing(true),
                "gate" => session.poll(false),
                _ => session.stop(),
            }
            .unwrap_err();
            assert!(error.is::<ReleaseError>());
            assert_eq!(error.to_string(), "declined release");
            assert!(!session.typing && session.active.is_none());
            assert!(session.dpi_lease.is_none() && session.button_lease.is_none());
            assert!(session.stop().is_ok());
        }
    }
    #[test]
    fn a_gate_change_keeps_legacy_macro_mode_only_on_the_same_target() -> Result<()> {
        let mut session = leased_session();
        let target = Target {
            app: "Example".into(),
            window: 1,
        };
        let other = Target {
            window: 2,
            ..target.clone()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        session.legacy_host = Some(input_mode::Host::new(move |command| {
            assert!(matches!(command, input_mode::Command::Legacy(_)));
            tx.send(()).is_ok()
        }));
        let pid = Some(0x011a);
        session.legacy_mode(pid, &target)?;
        assert!(rx.try_recv().is_ok());
        session.reconcile_live_focus(Some(&target), Some(&target));
        session.legacy_mode(pid, &target)?;
        assert!(rx.try_recv().is_err());
        session.reconcile_live_focus(Some(&target), Some(&other));
        assert!(rx.try_recv().is_ok());
        assert!(session.legacy.is_none());
        session.legacy_mode(pid, &other)?;
        assert!(rx.try_recv().is_ok());
        session.legacy_mode(None, &other)?;
        assert!(rx.try_recv().is_ok());
        assert!(session.legacy.is_none());
        Ok(())
    }
    #[test]
    fn rebuilding_gated_filter_keeps_leases_only_for_the_same_focus() {
        let target = Target {
            app: "Example".into(),
            window: 1,
        };
        let other = Target {
            app: "Example".into(),
            window: 2,
        };
        let mut session = leased_session();
        // Typing mode can have an active foreground target without a filter.
        // Neither live mouse feature may reacquire a lease in that state.
        session.release_live_leases();
        session.config.live_dpi = Some((0x00ab, [800, 800]));
        session.active = Some((target.clone(), None));
        session.typing = true;
        assert!(session.local_sensitivity(None).is_none());
        assert!(session.dpi_lease.is_none());
        session.typing = false;
        session.active = None;
        session.dpi_lease = Some(std::sync::Arc::new(()));
        session.button_lease = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )));
        let dpi = std::sync::Arc::downgrade(session.dpi_lease.as_ref().unwrap());
        let buttons = std::sync::Arc::downgrade(session.button_lease.as_ref().unwrap());
        session.reconcile_live_focus(Some(&target), Some(&target));
        assert!(dpi.upgrade().is_some() && buttons.upgrade().is_some());
        session.reconcile_live_focus(Some(&target), Some(&other));
        assert!(dpi.upgrade().is_none() && buttons.upgrade().is_none());
        session.dpi_lease = Some(std::sync::Arc::new(()));
        session.button_lease = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )));
        session.reconcile_live_focus(Some(&target), None);
        assert!(session.dpi_lease.is_none() && session.button_lease.is_none());
    }
    #[test]
    fn inherited_repeats_and_their_releases_stay_with_the_original_application() {
        let mut state = State::new(&Config {
            pairs: vec![[4, 7]],
            ..Default::default()
        });
        state.suppressed.insert(26);
        state.inherited.extend([4, 26]);
        for _ in 0..5 {
            assert_eq!(state.change(4, true), Pass);
            assert_eq!(state.change(26, true), Pass);
            assert!(state.held().next().is_none());
        }
        assert_eq!(state.change(7, true), Pass);
        assert_eq!(state.change(4, false), Pass);
        assert_eq!(state.change(26, false), Pass);
        assert_eq!(state.change(26, true), Consume);
        assert_eq!(state.change(4, true), Swap { up: 7, down: 4 });
        assert!(state.inherited.is_empty());
    }

    #[test]
    fn uncertain_swap_releases_both_keys_and_the_other_pairs_only_once() {
        let mut state = State::new(&Config {
            pairs: vec![[4, 7], [26, 22]],
            ..Default::default()
        });
        assert_eq!(state.change(4, true), Pass);
        assert_eq!(state.change(7, true), Swap { up: 4, down: 7 });
        assert_eq!(state.change(26, true), Pass);
        let mut attempts = Vec::new();
        assert!(
            state
                .finish_output(Some(4), |key| {
                    attempts.push(key);
                    ensure!(key != 4, "declined release");
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(attempts, [4, 4, 7, 26]);
        assert!(
            state
                .finish_output(None, |_| panic!("duplicate release"))
                .is_ok()
        );
    }

    #[test]
    fn repeats_do_not_revive_a_held_opposite_key() {
        let mut s = State::new(&Config {
            pairs: vec![[4, 7], [26, 22]],
            ..Default::default()
        });
        assert_eq!(s.change(4, true), Pass);
        assert_eq!(s.change(7, true), Swap { up: 4, down: 7 });
        assert_eq!(s.change(4, true), Consume);
        assert_eq!(s.change(26, true), Pass);
        assert_eq!(s.change(7, true), Pass);
        assert_eq!(s.change(7, false), Swap { up: 7, down: 4 });
        assert_eq!(s.held().collect::<Vec<_>>(), [4, 26]);
        assert_eq!(s.change(4, false), Pass);
        assert_eq!(s.change(22, true), Swap { up: 26, down: 22 });
        assert_eq!(s.change(26, false), Consume);
        assert_eq!(s.change(22, false), Pass);
        assert_eq!(s.held().count(), 0);
    }
    #[test]
    fn unrelated_input_cannot_become_a_pair_or_command() {
        for key in [0, 40, 41, 43, 58, 83, 101, 104, 224, 227, 255] {
            assert!(Pairs(vec![[4, key]]).validate().is_err());
            assert_eq!(State::default().change(key, true), Pass);
        }
        assert!(Pairs(vec![[4, 7], [7, 26]]).validate().is_err());
        assert!(
            Pairs(vec![[4, 7], [26, 22], [8, 9], [10, 11], [12, 13]])
                .validate()
                .is_err()
        );
    }
}
