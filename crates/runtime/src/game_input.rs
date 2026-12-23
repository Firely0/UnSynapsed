//! Foreground game key rules. A saved pair table never starts playback.
//! Only the selected switches matter. No typed text is collected, logged,
//! replayed later or sent to the application.
use crate::{
    catalog::Product,
    foreground::Target,
    game_keys::{PANEL, Pairs, depth, field, pad, pair_key, response, section},
    input_mode,
    product::{Preference, Profiles, preference_key},
};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

mod assignments;
pub mod blocking;
mod pointer;
pub mod quick;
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub live_dpi: Option<(u16, [u16; 2])>,
    pub live_buttons: Option<crate::catalog::buttons::live::Plan>,
    pub pairs: Vec<[u8; 2]>,
    pub travel: Option<stream::Plan>,
    assignments: assignments::Table,
    #[cfg(windows)]
    block: windows::Block,
}
impl Config {
    /// Only the digest is stored. The routing and compiled programs include
    /// both layers, playback modes and the expanded steps of nested macros.
    pub fn approval(&self, game: &crate::games::Game) -> Result<[u8; 32]> {
        use ring::digest::{SHA256, digest};
        ensure!(
            !game.removed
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
        if let Some(tab) = section(p) {
            let rule = Pairs::from_fields(
                prefs.get(&field(tab)),
                prefs.get(&preference_key(tab, PANEL, "Enabled")),
            );
            if rule.enabled {
                let pairs = Pairs::from_rule(&rule);
                pairs.validate()?;
                result.pairs = pairs.0;
            }
        }
        #[cfg(windows)]
        if !crate::catalog::onboard::actuation::gaming::available(p.pid)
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
            result.block = windows::Block::saved(prefs, enabled);
        }
        let mut travel = stream::Plan::configure(p, prefs, &result.pairs)?;
        if let Some(plan) = &mut travel {
            plan.keyboard(p, set, &result.pairs);
        }
        result.travel = travel;
        Ok(result)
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
        #[cfg(windows)]
        if self.block != windows::Block::default() {
            return true;
        }
        self.sources().next().is_some()
    }
    pub fn empty(&self) -> bool {
        #[cfg(windows)]
        if self.block != windows::Block::default() {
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
    suppressed: BTreeSet<u8>,
    routing: assignments::Routing,
    #[cfg(any(windows, target_os = "macos", test))]
    residual: [i32; 2],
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
            #[cfg(any(windows, target_os = "macos", test))]
            residual: [0; 2],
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
}

pub struct Session {
    pub pid: u16,
    pub profile: String,
    pub game: String,
    pub path: std::path::PathBuf,
    pub config: Config,
    stream: Option<stream::Stream>,
    typing: bool,
    active: Option<(Target, Option<platform::Guard>)>,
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
        Pairs(config.pairs.clone()).validate()?;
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
            pid,
            profile,
            game,
            path,
            legacy_host: config.legacy_macros().map(|_| worker.input_mode()),
            legacy: None,
            config,
            active: None,
            dpi_lease: None,
            button_lease: None,
        })
    }
    pub fn active(&self) -> bool {
        self.active.is_some() && !self.typing
    }
    pub fn typing_mode(&self) -> bool {
        self.typing
    }
    pub fn typing_requested(&self) -> bool {
        self.stream.as_ref().is_some_and(|s| s.toggle_pending())
    }
    pub fn set_typing(&mut self, on: bool) {
        if !typing::supported(self.pid) {
            return;
        }
        if self.typing != on || self.typing_requested() {
            if let Some(stream) = &self.stream {
                stream.type_instead(on);
            }
            self.release_focus();
            self.typing = on;
        }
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
    pub fn select_link(sessions: &mut [Self], focus: Option<&std::path::Path>) -> Option<usize> {
        let selected = focus.and_then(|path| {
            sessions
                .iter()
                .position(|s| crate::programs::same_path(path, &s.path))
        });
        for (i, session) in sessions.iter_mut().enumerate() {
            if selected != Some(i) {
                session.release_focus();
            }
        }
        selected
    }
    pub fn release_focus(&mut self) {
        self.dpi_lease = None;
        self.button_lease = None;
        self.active = None;
        self.legacy = None;
    }
    pub fn stop(&mut self) -> Result<()> {
        self.release_focus();
        if let Some(mut stream) = self.stream.take() {
            stream.stop()?;
        }
        Ok(())
    }
    pub fn local_sensitivity(
        &mut self,
        expected: Option<u8>,
    ) -> Option<crate::catalog::sensitivity::Request> {
        use crate::catalog::sensitivity::{Action, Request, Sensor, Trigger};
        let (pid, pair) = self.config.live_dpi?;
        let (target, _) = self.active.as_ref()?;
        if self.dpi_lease.is_some() {
            return None;
        }
        let lease = std::sync::Arc::new(());
        let trigger = Trigger::Focus(target.clone(), std::sync::Arc::downgrade(&lease));
        self.dpi_lease = Some(lease);
        Some(Request {
            sensor: Sensor::new(pid)?,
            action: Action::Clutch(pair),
            trigger,
            expected,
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
        let lease = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let focus = Some((target.clone(), std::sync::Arc::downgrade(&lease)));
        self.button_lease = Some(lease);
        Some(crate::catalog::buttons::live::Request { plan, focus })
    }
    pub fn poll(&mut self) -> Result<()> {
        if let Some(stream) = &mut self.stream {
            stream.poll(None, false)?;
            if stream.testing().is_some() {
                return Ok(());
            }
        }
        if let Some((target, guard)) = &mut self.active {
            if target.focused()
                && target.matches_program(&self.path)
                && guard.as_mut().map_or(Ok(true), |g| g.running())?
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
            self.release_focus();
        }
        let Some(target) = crate::foreground::target().filter(|t| t.matches_program(&self.path))
        else {
            return Ok(());
        };
        // Gaming-mode OS shortcut blocks stay active in Typing Mode.
        let plain = Config {
            #[cfg(windows)]
            block: self.config.block,
            ..Config::default()
        };
        let keys = if self.typing { &plain } else { &self.config };
        let guard = keys
            .needs_filter()
            .then(|| platform::Guard::start(&target, keys))
            .transpose()?;
        if let Some(s) = &mut self.stream {
            s.poll(Some(&target), true)?;
        }
        // hid-razer already exposes these switches on supported Linux
        // systems. Do not take over an interface the kernel has configured.
        #[cfg(target_os = "linux")]
        let native = guard
            .as_ref()
            .is_some_and(platform::Guard::legacy_macros_enabled);
        #[cfg(not(target_os = "linux"))]
        let native = false;
        if !native
            && let Some((pid, _)) = keys.legacy_macros()
            && let Some(host) = &self.legacy_host
        {
            self.legacy = Some(host.legacy_keys(pid, &target)?);
        }
        self.active = Some((target, guard));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Change::*, *};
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
