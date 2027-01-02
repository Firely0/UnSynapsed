//! Opt in to foreground-only game rules for one profile and executable.
//! Linked Games can remember explicitly reviewed mappings. Device tests are temporary.
pub(super) mod labels;
mod linked;
#[cfg(target_os = "linux")]
mod wayland;
pub(super) use linked::follow as follow_profile;
mod workspaces;
use super::*;
use crate::catalog::onboard::actuation::priority::{GateLease, GateStatus};
#[cfg(windows)]
use crate::game_input::hybrid::physical::Approval;
use crate::{
    catalog::{PRODUCTS, Product},
    game_input::{Config, Session},
};
use std::time::{Duration, Instant};
pub(super) use workspaces::DesktopAccess;

pub(super) const LEGACY_MACRO_HINT: &str = "M1–M5 normally send F13–F17 during playback. Those keys on other keyboards may trigger the same actions. Some Fn shortcuts may change while the program has focus.";
pub(super) const TILT_SIGNAL: &str = "Tilt needs a separate button or horizontal scroll signal. Vertical scrolling alone won't trigger it.";
pub(super) const WHEEL_SCOPE: &str = "Local button playback disables the selected scroll directions on all mice while the chosen program has focus.";
const WHEEL_STOP: &str = "Switch away to scroll normally. Stop or unplug the receiver to end the session. Your other assignments stay saved.";
const WHEEL_ENABLE: &str = "Disable for all mice this session";

/// A separately reviewed, computer-local start permission. The USB arrival
/// token is never serialized; each launch must resolve and verify it again.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(in crate::ui) struct HybridStartup {
    pid: u16,
    connection: String,
    profile: String,
    slot: crate::model::Slot,
    tab: bool,
    close: bool,
}

impl HybridStartup {
    pub(super) fn references(&self, group: crate::ui::profiles::Group, name: &str) -> bool {
        group.owns_connection(self.pid) && self.profile == name
    }

    pub(in crate::ui) fn valid_all<'a>(mut grants: impl Iterator<Item = &'a Self>) -> bool {
        let mut keys = std::collections::BTreeSet::new();
        grants.all(|grant| {
            keys.insert((grant.pid, grant.connection.as_str(), grant.profile.as_str()))
                && keys.len() <= 512
        })
    }

    #[cfg(windows)]
    fn same_profile(&self, unit: crate::catalog::units::Unit, profile: &str) -> bool {
        self.pid == unit.pid && self.connection == unit.folder() && self.profile == profile
    }

    #[cfg(windows)]
    fn new(
        scope: &crate::catalog::gaming::hybrid::session::Scope,
        slot: &crate::model::Slot,
        tab: bool,
        close: bool,
    ) -> Self {
        Self {
            pid: scope.unit.pid,
            connection: scope.unit.folder(),
            profile: scope.profile.clone(),
            slot: slot.clone(),
            tab,
            close,
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HybridTransition {
    AwaitAck {
        request: Option<crate::worker::RequestId>,
        require_off: bool,
    },
    Settling {
        after: Instant,
        deadline: Instant,
        require_off: bool,
    },
    AwaitFresh {
        after: Instant,
        unavailable_at: Instant,
        require_off: bool,
    },
    ReadUnavailable {
        after: Instant,
        require_off: bool,
    },
    RestoreFailed,
}

#[cfg(windows)]
impl HybridTransition {
    fn settle(now: Instant, require_off: bool) -> Self {
        Self::Settling {
            after: now + Duration::from_millis(600),
            deadline: now + Duration::from_secs(4),
            require_off,
        }
    }

    fn await_fresh(now: Instant, require_off: bool) -> Self {
        Self::AwaitFresh {
            after: now,
            unavailable_at: now + Duration::from_secs(4),
            require_off,
        }
    }

    fn advance(self, now: Instant, sample: Option<(Instant, bool)>) -> Option<Self> {
        let (after, require_off) = match self {
            Self::Settling {
                after, require_off, ..
            }
            | Self::AwaitFresh {
                after, require_off, ..
            }
            | Self::ReadUnavailable { after, require_off } => (after, require_off),
            _ => return Some(self),
        };
        let read_window = Duration::from_secs(4);
        let fresh = sample.filter(|(at, _)| *at >= after && *at + read_window > now);
        if fresh.is_some_and(|(_, active)| !require_off || !active) {
            return None;
        }
        match self {
            Self::Settling { deadline, .. } if now >= deadline => Some(Self::AwaitFresh {
                after,
                unavailable_at: now + Duration::from_secs(4),
                require_off,
            }),
            // A valid ON read is not a communication failure. Explicit OFF
            // remains required; do not open a new Guard on mere timeout.
            Self::AwaitFresh { unavailable_at, .. } => {
                if let Some((at, _)) = fresh {
                    Some(Self::AwaitFresh {
                        after,
                        // Cached ON observations do not refresh their own
                        // lifetime. A new worker timestamp alone extends it.
                        unavailable_at: unavailable_at.max(at + read_window),
                        require_off,
                    })
                } else if now >= unavailable_at {
                    Some(Self::ReadUnavailable { after, require_off })
                } else {
                    Some(self)
                }
            }
            Self::ReadUnavailable { .. } => fresh.map_or(Some(self), |(at, _)| {
                Some(Self::AwaitFresh {
                    after,
                    unavailable_at: at + read_window,
                    require_off,
                })
            }),
            _ => Some(self),
        }
    }

    fn blocks_controls(self) -> bool {
        !matches!(self, Self::AwaitFresh { .. } | Self::ReadUnavailable { .. })
    }
}

#[cfg(windows)]
struct HybridRecovery {
    deadline: Instant,
    reply: std::sync::mpsc::Receiver<Result<(), String>>,
}

// On the Tartarus Pro (0244), reading even one switch changes the output
// of the entire 20-key grid. A regular key link never enters this mode.
// https://github.com/openrazer/openrazer/issues/2916
const KEYPAD_TRAVEL_WARNING: &str = "Travel mode can disable normal input from all 20 main keys, even outside the game. Stop the test or playback to restore them. Reconnect the keypad if needed.";
pub(super) fn keypad_travel_warning(ui: &mut Ui) {
    ui.colored_label(Color32::from_rgb(243, 185, 76), tr(KEYPAD_TRAVEL_WARNING));
}

#[derive(Default)]
pub(super) struct State {
    #[cfg(target_os = "linux")]
    wayland: wayland::Check,
    access: DesktopAccess,
    selected: Option<String>,
    armed: Option<Session>,
    shortcut: Option<linked::Active>,
    linked: Vec<Session>,
    session_only: bool,
    retry_link: Option<(String, Instant)>,
    last_mouse_open: Option<(u16, Instant)>,
    failed_link: Option<String>,
    release_error: Option<String>,
    release_acknowledged: bool,
    tester: Option<PadTest>,
    check: Option<Instant>,
    pub(super) blocks: Option<crate::game_input::blocking::Session>,
    // Scoped Hybrid commands must run outside the hardware worker.
    #[cfg(windows)]
    pub(super) hybrid: crate::game_input::hybrid::physical::Owner,
    #[cfg(windows)]
    hybrid_poll: Option<(crate::catalog::units::Unit, Instant)>,
    #[cfg(windows)]
    hybrid_retry: std::collections::BTreeMap<crate::catalog::units::Unit, Instant>,
    #[cfg(windows)]
    hybrid_transition: std::collections::BTreeMap<crate::catalog::units::Unit, HybridTransition>,
    #[cfg(windows)]
    hybrid_recovery: std::collections::BTreeMap<crate::catalog::units::Unit, HybridRecovery>,
    #[cfg(any(windows, target_os = "macos"))]
    hybrid_power_blocked: bool,
    #[cfg(any(windows, target_os = "macos"))]
    hybrid_power_generation: u64,
    #[cfg(windows)]
    hybrid_approval: Option<Approval>,
    #[cfg(windows)]
    // One attempt per observed profile on an exact arrival. A different
    // verified profile may use its own permission; a reconnect is not a switch.
    hybrid_startup_attempted:
        std::collections::BTreeMap<u16, (crate::catalog::units::Unit, String)>,
    #[cfg(windows)]
    hybrid_legacy_startup_consumed: bool,
    #[cfg(windows)]
    // A failed preferences save must not rearm a revoked permission this run.
    hybrid_startup_suppressed: Vec<HybridStartup>,
    #[cfg(windows)]
    hybrid_startup_inspected: Option<crate::catalog::units::Unit>,
    pub(super) native_tap: std::collections::BTreeMap<u16, (String, GateLease)>,
    native_exit_started: Option<Instant>,
}
impl App {
    pub(in crate::ui) fn foreground_inputs(&self, pid: u16) -> bool {
        self.game_keys
            .armed
            .iter()
            .filter(|s| self.game_keys.access.permits(&s.config, false))
            .chain(self.game_keys.linked.iter().filter(|s| {
                self.owns_link(s)
                    && (s.active()
                        || (!self.local_links_paused()
                            && self
                                .games
                                .focus
                                .as_deref()
                                .is_some_and(|p| crate::programs::same_path(p, &s.path))))
            }))
            .any(|s| s.pid == pid || s.config.includes(pid))
            || self.game_keys.tester.as_ref().is_some_and(|t| t.pid == pid)
    }
    fn stop_local_keys(&mut self) {
        self.game_keys.shortcut = None;
        if let Some(mut s) = self.game_keys.armed.take()
            && let Err(e) = s.stop()
        {
            self.key_release_failed(format!("Keyboard session ended. {e:#}"));
        }
    }
    fn local_links_paused(&self) -> bool {
        self.game_keys.release_error.is_some() || self.linked_inputs_paused()
    }
    fn key_release_failed(&mut self, message: String) {
        self.game_keys.release_error = Some(message.clone());
        self.game_keys.release_acknowledged = false;
        self.info(message);
    }
    #[cfg(test)]
    pub(super) fn simulate_failed_key_release(&mut self) {
        self.key_release_failed("Failed release".into());
    }
    fn key_session_failed(&mut self, error: anyhow::Error) {
        let message = format!("Local key playback stopped. {error:#}");
        if error.is::<crate::game_input::ReleaseError>() {
            self.key_release_failed(message);
        } else {
            self.info(message);
        }
    }
    fn conflicting_shortcut(&self, c: &Config) -> Option<String> {
        self.shortcut_using(|u| c.conflicts_with(u))
    }
    fn manual_profile(&self, p: &Product, physical: bool) -> anyhow::Result<Config> {
        let set = self.library.products.get(&p.model);
        if physical {
            Config::physical_buttons(p, set, &self.library.macros)
        } else {
            Config::reviewed(p, set, &self.library.macros)
        }
    }
    fn manual_input_config(&self, p: &Product, config: Config) -> anyhow::Result<Config> {
        if config.requires_physical_buttons() {
            anyhow::ensure!(
                cfg!(windows) || crate::game_keys::mouse_ports::wayland(p.pid),
                "These buttons need Windows to identify the correct USB input."
            );
            anyhow::ensure!(
                cfg!(windows) || crate::game_input::device_scoped(),
                "These buttons need Windows or a Wayland session with device access."
            );
        }
        if config.requires_physical_buttons() || config.disabled_wheel_session() {
            let arrival = self
                .hardware
                .arrival(p.pid)
                .filter(|u| {
                    u.pid == p.pid
                        && !u.bluetooth
                        && !self.hardware.radios.contains_key(&p.pid)
                        && *u != u.persistent()
                        && self.hardware.inventory_current
                        && !self.hardware.inventory_failed()
                        && self
                            .hardware
                            .connected
                            .iter()
                            .filter(|&&id| id == p.pid)
                            .count()
                            == 1
                })
                .ok_or_else(|| {
                    anyhow::anyhow!("The selected device changed. Refresh the device list.")
                })?;
            let mut selected = config;
            selected.bind_input(p.pid, arrival, None)?;
            #[cfg(target_os = "linux")]
            selected.wayland_inputs()?;
            return Ok(selected);
        }
        #[cfg(target_os = "linux")]
        if crate::game_input::device_scoped() && config.needs_filter() {
            let arrival = self
                .hardware
                .arrival(p.pid)
                .ok_or_else(|| anyhow::anyhow!("Input device changed"))?;
            let radio = if self.hardware.radios.contains_key(&p.pid) {
                Some(
                    self.hardware
                        .receiver_slots
                        .get(&arrival.pid)
                        .ok_or_else(|| anyhow::anyhow!("Input device changed"))?,
                )
            } else {
                None
            };
            return config.for_wayland(p.pid, arrival, radio);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = p;
        Ok(config)
    }
    fn applicable(&self, session: &Session) -> bool {
        if self.closing
            || self.exit_after_io
            || self.hardware.inventory_failed()
            || self.game_keys.release_error.is_some()
            || self.conflicting_shortcut(&session.config).is_some()
            || self.stopped
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.playback.contains_key(&session.pid)
            || !self.hardware.connected.contains(&session.pid)
            || self.catalog_inactive(session.pid, false)
        {
            return false;
        }
        if !self
            .game_links()
            .get(&session.game)
            .is_some_and(|g| !g.removed && g.program.as_ref() == Some(&session.path))
        {
            return false;
        }
        let product = &PRODUCTS[&session.pid];
        let set = self.library.products.get(&product.model);
        set.is_some_and(|s| s.selected == session.profile)
            && self
                .manual_profile(product, session.config.requires_physical_buttons())
                .and_then(|config| self.manual_input_config(product, config))
                .is_ok_and(|c| c == session.config)
    }
    /// The watch is keyed by logical keyboard, physical arrival and active slot.
    /// A paired keyboard reports through the receiver, not its own USB interface.
    pub(super) fn gaming_indicator_target(
        &self,
        pid: u16,
    ) -> Option<(crate::catalog::units::Unit, Option<u8>)> {
        let unique = |id| self.hardware.connected.iter().filter(|&&p| p == id).count() == 1;
        if !self.inventory_available() || !self.hardware.inventory_current || !unique(pid) {
            return None;
        }
        let receiver = self.hardware.radios.get(&pid).copied();
        let unit = self.hardware.arrival(pid)?;
        if unit.bluetooth
            || unit.pid != receiver.unwrap_or(pid)
            || receiver.is_some_and(|id| !unique(id) || !crate::pairing::carries(id, pid))
        {
            return None;
        }
        let slot = if crate::catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1) {
            Some(self.active_catalog_slot(pid)?)
        } else {
            None
        };
        Some((unit, slot))
    }

    /// A software-only selector follows the same policy as Gaming Mode.
    /// Where there is a native indicator, require a fresh worker read for
    /// the current physical device and slot instead of trusting the draft.
    fn input_gaming_active(&self, config: &Config) -> bool {
        use crate::catalog::{Value, gaming};
        let Some(pid) = config.gaming_only else {
            return true;
        };
        let Some(p) = PRODUCTS.get(&pid) else {
            return false;
        };
        if !self.hardware.connected.contains(&pid) || self.switching_busy() {
            return false;
        }
        if gaming::control(p).is_some() {
            let Some((unit, slot)) = self.gaming_indicator_target(pid) else {
                return false;
            };
            return self.worker.gaming_active(pid, unit, slot);
        }
        let Some(mode) = config.local_gaming else {
            return false;
        };
        let game = match mode {
            Value::FullscreenOnly => crate::foreground::gaming::automatic_active() == Some(true),
            Value::GameOnly => self.games.keyboard_game_open(),
            _ => false,
        };
        gaming::desired(mode, game) == Some(true)
    }
    pub(super) fn shortcut_session_allowed(&self) -> bool {
        self.input_generation().is_some()
            && self.game_keys.access == DesktopAccess::Selected
            && !self.closing
            && !self.stopped
            && !self.exit_after_io
            && self.game_keys.release_error.is_none()
            && !self.hardware.inventory_failed()
            && self.load_error.is_none()
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
    }

    pub(super) fn keyboard_block_status(&self) -> Option<(&'static str, String)> {
        let blocked = |active, keys| {
            let label = if active {
                tr("Key blocking")
            } else {
                tr("Waiting")
            };
            (
                label,
                if crate::game_input::device_scoped() {
                    trf!(
                        "Stop blocking shortcuts on this keyboard · {0}",
                        labels::blocked(keys)
                    )
                } else {
                    trf!(
                        "Stop blocking shortcuts on all keyboards · {0}",
                        labels::blocked(keys)
                    )
                },
            )
        };
        #[cfg(windows)]
        if let Some(approval) = &self.game_keys.hybrid_approval {
            if approval.keys() == crate::game_input::blocking::Keys::default() {
                return Some((
                    tr("Gaming Mode"),
                    tr("Stop Advanced Shortcut Control").to_owned(),
                ));
            }
            return Some(blocked(
                self.game_keys.hybrid.running()
                    && self.game_keys.hybrid.owns_scope(approval.scope()),
                approval.keys(),
            ));
        }
        self.game_keys
            .blocks
            .as_ref()
            .map(|s| blocked(s.active(), s.keys))
    }

    pub(super) fn stop_keyboard_blocks(&mut self) {
        let _ = self.release_keyboard_blocks();
    }

    /// Explicit Stop revokes only this profile's remembered permission.
    /// Internal releases must not erase permissions for other profiles.
    pub(super) fn user_stop_keyboard_blocks(&mut self) {
        #[cfg(windows)]
        let original = self
            .game_keys
            .hybrid_approval
            .as_ref()
            .map(|approval| approval.scope().clone());
        self.stop_keyboard_blocks();
        #[cfg(windows)]
        if let Some(scope) = original {
            self.revoke_hybrid_permissions(|grant| grant.same_profile(scope.unit, &scope.profile));
        }
    }

    #[cfg(windows)]
    pub(super) fn revoke_hybrid_startup(&mut self, pid: u16, profile: &str) {
        if let Some(unit) = self.hardware.arrival(pid) {
            self.revoke_hybrid_permissions(|grant| grant.same_profile(unit, profile));
        }
    }

    #[cfg(windows)]
    fn revoke_hybrid_permissions(&mut self, revoke: impl Fn(&HybridStartup) -> bool) -> bool {
        let (mut removed, keep): (Vec<_>, Vec<_>) = self
            .hybrid_profile_startups()
            .iter()
            .cloned()
            .partition(&revoke);
        let mut legacy = self.hybrid_legacy_startup().cloned();
        if legacy.as_ref().is_some_and(revoke) {
            removed.extend(legacy.take());
        }
        if removed.is_empty() {
            return true;
        }
        // Suppress first, even when the file cannot be written.
        for grant in removed {
            if !self.game_keys.hybrid_startup_suppressed.contains(&grant) {
                self.game_keys.hybrid_startup_suppressed.push(grant);
            }
        }
        self.save_hybrid_startups(legacy, keep)
    }

    fn release_keyboard_blocks(&mut self) -> anyhow::Result<()> {
        let result = self
            .game_keys
            .blocks
            .take()
            .map_or(Ok(()), |mut session| session.stop());
        if let Err(error) = &result {
            self.key_release_failed(format!("Shortcut blocking stopped. {error:#}"));
        }
        #[cfg(windows)]
        {
            self.game_keys.hybrid_approval = None;
            self.game_keys.hybrid.cancel_deferred();
            self.stop_hybrid();
        }
        result
    }

    pub(super) fn retire_native_tap(&mut self, pid: u16) {
        if self
            .game_keys
            .native_tap
            .get(&pid)
            .is_some_and(|(_, lease)| lease.status() == GateStatus::Done)
        {
            self.game_keys.native_tap.remove(&pid);
        }
    }

    pub(super) fn stop_native_taps(&self) {
        for (_, lease) in self.game_keys.native_tap.values() {
            lease.stop();
        }
    }

    pub(super) fn native_tap_current(
        &self,
        unit: crate::catalog::units::Unit,
        slot: &crate::model::Slot,
        profile: &str,
    ) -> bool {
        let pid = unit.pid;
        !self.closing
            && !self.exit_after_io
            && !self.stopped
            && !self.hardware.inventory_failed()
            && !self.hardware.radios.contains_key(&pid)
            && self.hardware.arrival(pid) == Some(unit)
            && self.hardware.connected.iter().filter(|&&id| id == pid).count() == 1
            && !self.catalog_inactive(pid, false)
            && self.active_catalog_slot(pid).is_none_or(|id| id == slot.id)
            // A switch snapshot can precede the first profile observation.
            // Once the worker has reported a bank, a lost identity or a
            // replacement with the same bank number revokes the session.
            && (!self.switching.observed.contains_key(&pid)
                || self.switching.identities.get(&pid) == Some(slot))
            && PRODUCTS
                .get(&pid)
                .and_then(|p| self.library.products.get(&p.model))
                .map_or(profile == "Default", |set| {
                    set.selected == profile && set.entries.contains_key(profile)
                })
    }

    pub(super) fn native_exit_needs_check(&self) -> bool {
        self.game_keys
            .native_tap
            .values()
            .any(|(_, lease)| lease.status() != GateStatus::Done)
    }

    pub(super) fn native_exit_status(&mut self) -> Option<bool> {
        self.stop_native_taps();
        let pending = self.game_keys.native_tap.values().any(|(_, lease)| {
            matches!(
                lease.status(),
                GateStatus::Starting
                    | GateStatus::Running
                    | GateStatus::Stopping
                    | GateStatus::Restoring
            )
        });
        // The worker owns HID and can still be finishing a verified write.
        // Keep painting the window until its reply, even during tray exit.
        if pending
            && !self.stopped
            && self
                .game_keys
                .native_exit_started
                .get_or_insert_with(Instant::now)
                .elapsed()
                < Duration::from_secs(8)
        {
            return None;
        }
        self.game_keys.native_exit_started = None;
        Some(!self.native_exit_needs_check())
    }

    /// A press and release must agree even across a profile, choice or
    /// power change between two UI frames.
    #[cfg(windows)]
    pub(super) fn hybrid_start_id(
        &self,
        pid: u16,
        profile: &str,
        keys: crate::game_input::blocking::Keys,
    ) -> Id {
        let identity = self
            .switching
            .identities
            .get(&pid)
            .map(|s| (s.id, s.label.as_str(), s.identity));
        Id::new((
            "hybrid-start",
            pid,
            self.hardware.arrival(pid),
            profile,
            identity,
            keys,
            self.game_keys.hybrid_power_generation,
        ))
    }

    /// Start grants a live authorization. Remembering a launch requires a
    /// separate gesture and a successful local preferences save.
    #[cfg(windows)]
    pub(super) fn arm_hybrid(
        &mut self,
        pid: u16,
        shown_profile: &str,
        shown_keys: crate::game_input::blocking::Keys,
    ) -> anyhow::Result<()> {
        self.arm_hybrid_choice(pid, shown_profile, shown_keys, false)
    }

    #[cfg(windows)]
    pub(super) fn arm_hybrid_choice(
        &mut self,
        pid: u16,
        shown_profile: &str,
        shown_keys: crate::game_input::blocking::Keys,
        remember: bool,
    ) -> anyhow::Result<()> {
        use anyhow::ensure;
        ensure!(
            self.hardware.selected == Some(pid),
            "Read or save the current Gaming Mode choices first."
        );
        let (approval, grant) = self.prepare_hybrid(pid)?;
        ensure!(
            approval.keys() == shown_keys && approval.scope().profile == shown_profile,
            "Read or save the current Gaming Mode choices first."
        );
        let scope = approval.scope();
        if remember {
            let mut grants = self
                .hybrid_profile_startups()
                .iter()
                .filter(|grant| !grant.same_profile(scope.unit, shown_profile))
                .cloned()
                .collect::<Vec<_>>();
            grants.push(grant);
            // Only this explicit gesture upgrades an old launch-only grant
            // to a permission that can also follow profile changes.
            let legacy = self
                .hybrid_legacy_startup()
                .filter(|grant| !grant.same_profile(scope.unit, shown_profile))
                .cloned();
            ensure!(
                self.save_hybrid_startups(legacy, grants),
                "Could not save preferences."
            );
            self.game_keys
                .hybrid_startup_suppressed
                .retain(|grant| !grant.same_profile(scope.unit, shown_profile));
        } else {
            ensure!(
                self.revoke_hybrid_permissions(|grant| {
                    grant.same_profile(scope.unit, shown_profile)
                }),
                "Could not save preferences."
            );
        }
        self.install_hybrid_approval(approval);
        Ok(())
    }

    #[cfg(windows)]
    fn prepare_hybrid(&self, pid: u16) -> anyhow::Result<(Approval, HybridStartup)> {
        use anyhow::{Context as _, ensure};
        ensure!(
            self.keyboard_block_status().is_none()
                && self.pending.is_none()
                && !self.hybrid_transition_busy(pid)
                && self.game_keys.hybrid.active_unit().is_none()
                && self.game_keys.hybrid.available()
                && !self.game_keys.hybrid.restoration_uncertain(),
            "Stop the other input session first"
        );
        let (scope, tab, close) = self
            .hybrid_for_connection(pid)
            .context("Read or save the current Gaming Mode choices first.")?;
        let identity = self.switching.identities.get(&pid).context(
            "Connect the device and read the active profile to start shortcut blocking.",
        )?;
        let grant = HybridStartup::new(&scope, identity, tab, close);
        let approval = Approval::arm(
            scope,
            identity.clone(),
            tab,
            close,
            self.game_keys.hybrid_power_generation,
        )?;
        if let Some(label) = self.shortcut_using(|u| approval.keys().sources().any(|key| key == u))
        {
            anyhow::bail!("Disable the global shortcut {label} first");
        }
        Ok((approval, grant))
    }

    #[cfg(windows)]
    fn install_hybrid_approval(&mut self, approval: Approval) {
        let scope = approval.scope();
        let pid = scope.unit.pid;
        self.game_keys
            .hybrid_startup_attempted
            .insert(pid, (scope.unit, scope.profile.clone()));
        self.game_keys.hybrid_legacy_startup_consumed = true;
        self.game_keys.hybrid_approval = Some(approval);
        self.game_keys.hybrid_poll = None;
        self.hardware.queue_read(pid);
    }

    #[cfg(windows)]
    pub(super) fn hybrid_startup_remembered(&self, pid: u16, profile: &str) -> bool {
        self.hardware.arrival(pid).is_some_and(|unit| {
            self.hybrid_startups()
                .any(|grant| grant.same_profile(unit, profile))
        })
    }

    #[cfg(windows)]
    pub(super) fn hybrid_choices_changed(&mut self, pid: u16, profile: &str, mask_changed: bool) {
        if self.hybrid_opted_in(pid) {
            self.stop_keyboard_blocks();
        }
        // Both routes share a shortcut mask, but each has its own opt-in.
        self.revoke_hybrid_permissions(|grant| {
            grant.profile == profile
                && (grant.pid == pid
                    || mask_changed
                        && PRODUCTS.get(&pid).is_some_and(|p| {
                            grant.references(crate::ui::profiles::Group::Catalog(p.model), profile)
                        }))
        });
    }

    #[cfg(windows)]
    fn poll_hybrid_startup(&mut self, ctx: &Context) {
        if self.game_keys.hybrid_approval.is_some() {
            return;
        }
        // The hook has one owner. Do not choose arbitrarily between two
        // simultaneously connected, remembered keyboards in this workspace.
        let units = self
            .hybrid_startups()
            .filter(|grant| !self.game_keys.hybrid_startup_suppressed.contains(grant))
            .filter_map(|grant| {
                let pid = grant.pid;
                self.hardware.arrival(pid).filter(|unit| {
                    crate::catalog::gaming::hybrid::test_connection(pid)
                        && unit.pid == pid
                        && !unit.bluetooth
                        && unit.folder() == grant.connection
                        && self
                            .hardware
                            .connected
                            .iter()
                            .filter(|&&id| id == pid)
                            .count()
                            == 1
                })
            })
            .collect::<std::collections::BTreeSet<_>>();
        if units.len() != 1 {
            return;
        }
        let Some(unit) = units.into_iter().next() else {
            return;
        };
        let pid = unit.pid;
        if self
            .game_keys
            .hybrid_startup_attempted
            .get(&pid)
            .is_some_and(|(previous, _)| *previous != unit)
        {
            // A reconnect/replacement is not evidence of a profile change.
            return;
        }
        if !self.shortcut_session_allowed()
            || self.devices.desktop_unavailable
            || !self.hardware.inventory_current
            || !self.inventory_available()
            || self.welcome.is_some()
            || self.pending.is_some()
            || self.keyboard_block_status().is_some()
            || self.game_keys.hybrid_transition.contains_key(&unit)
            || self.game_keys.hybrid.active_unit().is_some()
            || !self.game_keys.hybrid.available()
            || self.game_keys.hybrid.restoration_uncertain()
            || self.confirmation.is_some()
            || self.switching_busy()
            || self.resume.waiting(pid)
            || self.pair.busy()
            || self.edits_pending()
            || self.import_modal()
            || self.writes.in_progress()
            || self.onboard.is_some()
            || self.product.memory_busy()
            || ctx.input(|i| i.pointer.primary_down())
        {
            ctx.request_repaint_after(Duration::from_secs(1));
            return;
        }
        // Request the current bank once, never infer its identity from saved
        // data or from a profile selected in a preview.
        if !self.switching.identities.contains_key(&pid) {
            if self.game_keys.hybrid_startup_inspected != Some(unit) {
                self.game_keys.hybrid_startup_inspected = Some(unit);
                if !unsynapsed_engine::TEST_SUPPORT {
                    self.send(Job::Inspect(pid));
                }
            }
            return;
        }
        // Unlike profile permissions, a legacy grant gets only the first
        // verified arrival attempt, even if the selected profile is ineligible.
        let legacy_attempt = !self.game_keys.hybrid_legacy_startup_consumed;
        self.game_keys.hybrid_legacy_startup_consumed = true;
        let Some(scope) = self.hybrid_profile_scope(pid) else {
            return;
        };
        if !self
            .switching
            .identities
            .get(&pid)
            .is_some_and(|identity| scope.slot == Some(identity.id) && identity.identifies_bank())
        {
            return;
        }
        if self
            .game_keys
            .hybrid_startup_attempted
            .get(&pid)
            .is_some_and(|(_, previous)| previous == &scope.profile)
        {
            return;
        }
        // Observe even an unapproved/disabled destination, so returning to
        // a previously approved profile is a new attempt. Failed starts do
        // not retry in a loop while that same profile stays selected.
        self.game_keys
            .hybrid_startup_attempted
            .insert(pid, (unit, scope.profile.clone()));
        let Ok((approval, current)) = self.prepare_hybrid(pid) else {
            return;
        };
        let remembered = self.hybrid_profile_startups().contains(&current)
            || legacy_attempt && self.hybrid_legacy_startup() == Some(&current);
        if remembered && !self.game_keys.hybrid_startup_suppressed.contains(&current) {
            self.install_hybrid_approval(approval);
        }
    }

    /// Resolve a local authorization against the current physical arrival,
    /// bank identity, local profile and exact mask on every poll.
    #[cfg(windows)]
    pub(super) fn hybrid_desired(&self) -> Option<Approval> {
        let approval = self.game_keys.hybrid_approval.as_ref()?;
        let pid = approval.scope().unit.pid;
        let (scope, tab, close) = self.hybrid_for_connection(pid)?;
        let key = self.switching.identities.get(&pid);
        (approval.matches(
            &scope,
            key,
            tab,
            close,
            self.game_keys.hybrid_power_generation,
        ) && self
            .shortcut_using(|u| approval.keys().sources().any(|key| key == u))
            .is_none())
        .then(|| approval.clone())
    }
    #[cfg(windows)]
    fn review_hybrid_approval(&mut self) {
        if self.game_keys.hybrid_approval.is_some() && self.hybrid_desired().is_none() {
            // A deliberately requested profile switch can itself make the
            // old scope ineligible. Revoke the old approval, leaving that
            // single transition to the worker's checked handover.
            let switching = self.game_keys.hybrid.active_unit().is_some_and(|unit| {
                self.hybrid_present(unit)
                    && self.shortcut_session_allowed()
                    && matches!(
                        self.game_keys.hybrid_transition.get(&unit),
                        Some(HybridTransition::AwaitAck { .. })
                    )
            });
            if switching {
                self.game_keys.hybrid_approval = None;
                self.stop_hybrid();
            } else {
                self.stop_keyboard_blocks();
            }
        }
    }
    #[cfg(windows)]
    fn hybrid_for_connection(
        &self,
        pid: u16,
    ) -> Option<(crate::catalog::gaming::hybrid::session::Scope, bool, bool)> {
        use crate::catalog::gaming::hybrid;
        let scope = self.hybrid_profile_scope(pid)?;
        let product = PRODUCTS.get(&pid)?;
        let set = self.library.products.get(&product.model)?;
        let prefs = set.preferences.get(&scope.profile)?;
        if !hybrid::enabled_for(pid, prefs) {
            return None;
        }
        let (tab, close) = hybrid::shortcuts(prefs);
        Some((scope, tab, close))
    }

    #[cfg(windows)]
    fn hybrid_profile_scope(
        &self,
        pid: u16,
    ) -> Option<crate::catalog::gaming::hybrid::session::Scope> {
        use crate::catalog::gaming::hybrid::session::Scope;
        if !self.shortcut_session_allowed()
            || self.game_keys.hybrid_power_blocked
            || self.switching_busy()
            || self.playback.contains_key(&pid)
            || self.hardware.radios.contains_key(&pid)
            || self
                .hardware
                .connected
                .iter()
                .filter(|&&id| id == pid)
                .count()
                != 1
            || self.catalog_inactive(pid, false)
            || (self.product.opened(pid) && self.catalog_preview(pid))
        {
            return None;
        }
        let unit = self.hardware.arrival(pid)?;
        if unit.pid != pid || unit.bluetooth {
            return None;
        }
        let product = PRODUCTS.get(&pid)?;
        let set = self.library.products.get(&product.model)?;
        if set.selected.is_empty() || !set.entries.contains_key(&set.selected) {
            return None;
        }
        let slot = if crate::catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1) {
            Some(self.active_catalog_slot(pid)?)
        } else {
            None
        };
        Some(Scope {
            unit,
            profile: set.selected.clone(),
            slot,
        })
    }
    #[cfg(windows)]
    pub(super) fn hybrid_opted_in(&self, pid: u16) -> bool {
        self.game_keys
            .hybrid_approval
            .as_ref()
            .is_some_and(|a| a.scope().unit.pid == pid)
    }

    #[cfg(windows)]
    pub(super) fn hybrid_change_relevant(&self, pid: u16) -> bool {
        self.game_keys
            .hybrid
            .active_unit()
            .is_some_and(|unit| unit.pid == pid)
            || (self.hardware.arrival(pid).is_some() && self.hybrid_opted_in(pid))
    }

    #[cfg(windows)]
    pub(super) fn hybrid_waiting_for_off(&self, pid: u16) -> bool {
        self.hybrid_opted_in(pid)
            && self.hardware.arrival(pid).is_some_and(|unit| {
                matches!(
                    self.game_keys.hybrid_transition.get(&unit),
                    Some(
                        HybridTransition::AwaitFresh {
                            require_off: true,
                            ..
                        } | HybridTransition::ReadUnavailable {
                            require_off: true,
                            ..
                        }
                    )
                )
            })
    }

    /// Presentation only: distinguish a pending activation from a saved opt-in.
    /// Do not block editing while waiting for a game or after a failed start.
    pub(super) fn hybrid_ui_loading(&self, pid: u16) -> bool {
        #[cfg(windows)]
        {
            if !self.hybrid_opted_in(pid) || self.closing || self.stopped {
                return false;
            }
            if self.switching_busy() {
                return true;
            }
            let Some(unit) = self.hardware.arrival(pid) else {
                return false;
            };
            if self.game_keys.hybrid_retry.contains_key(&unit)
                || self.game_keys.hybrid.restoration_uncertain()
            {
                return false;
            }
            if self.hybrid_switch_waiting(pid) {
                return true;
            }
            if self.game_keys.hybrid_transition.contains_key(&unit) {
                return false;
            }
            self.hybrid_desired().is_some_and(|approval| {
                approval.scope().unit == unit
                    && self.game_keys.blocks.is_none()
                    && self.game_keys.hybrid.available()
                    && !self.game_keys.hybrid.owns_scope(approval.scope())
                    && approval.indicator_on(self.hybrid_sample(unit))
            })
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            false
        }
    }

    pub(super) fn hybrid_transition_busy(&self, pid: u16) -> bool {
        #[cfg(windows)]
        {
            self.game_keys.hybrid.stopping()
                && self
                    .game_keys
                    .hybrid
                    .active_unit()
                    .is_some_and(|unit| unit.pid == pid)
                || self
                    .hardware
                    .arrival(pid)
                    .and_then(|unit| self.game_keys.hybrid_transition.get(&unit))
                    .is_some_and(|transition| transition.blocks_controls())
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            false
        }
    }
    pub(super) fn hybrid_blocks_startup(&self, unit: crate::catalog::units::Unit) -> bool {
        #[cfg(windows)]
        {
            self.game_keys.hybrid.active_unit() == Some(unit)
                || self.game_keys.hybrid.unresolved_unit() == Some(unit)
                || self
                    .game_keys
                    .hybrid_transition
                    .get(&unit)
                    .is_some_and(|transition| transition.blocks_controls())
        }
        #[cfg(not(windows))]
        {
            let _ = unit;
            false
        }
    }
    pub(super) fn hybrid_switch_waiting(&self, pid: u16) -> bool {
        #[cfg(windows)]
        {
            self.hardware.arrival(pid).is_some_and(|unit| {
                if self.game_keys.hybrid.active_unit() == Some(unit)
                    && !self.game_keys.hybrid.running()
                {
                    return true;
                }
                matches!(
                    self.game_keys.hybrid_transition.get(&unit),
                    Some(HybridTransition::AwaitAck { .. } | HybridTransition::Settling { .. })
                )
            })
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            false
        }
    }

    #[cfg(windows)]
    pub(super) fn hybrid_status(&self, pid: u16) -> Option<&'static str> {
        let unit = self.hardware.arrival(pid)?;
        if self.game_keys.hybrid_recovery.contains_key(&unit) {
            return Some("Waiting for device…");
        }
        match self.game_keys.hybrid_transition.get(&unit)? {
            HybridTransition::RestoreFailed => Some(
                "Retry checks the original keyboard and restores its native mode if the app still owns it. You can also reconnect the keyboard.",
            ),
            HybridTransition::ReadUnavailable { .. } => {
                Some("Gaming Mode readback unavailable. Retry to refresh.")
            }
            HybridTransition::AwaitFresh {
                require_off: true, ..
            } => Some("Switch Gaming Mode off to rearm Advanced Shortcut Control."),
            HybridTransition::AwaitFresh { .. } => {
                Some("Read the device to check its current settings.")
            }
            _ => Some("Waiting for device…"),
        }
    }

    #[cfg(windows)]
    pub(super) fn hybrid_can_retry(&self, pid: u16) -> bool {
        !self.stopped
            && !self.closing
            && self.pending.is_none()
            && self.hardware.arrival(pid).is_some_and(|unit| {
                !self.game_keys.hybrid_recovery.contains_key(&unit)
                    && matches!(
                        self.game_keys.hybrid_transition.get(&unit),
                        Some(
                            HybridTransition::RestoreFailed
                                | HybridTransition::ReadUnavailable { .. }
                                | HybridTransition::AwaitFresh { .. }
                        )
                    )
            })
    }

    #[cfg(windows)]
    pub(super) fn retry_hybrid(&mut self, pid: u16) {
        if !self.hybrid_can_retry(pid) {
            return;
        }
        let Some(unit) = self.hardware.arrival(pid) else {
            return;
        };
        if !self.hybrid_present(unit) {
            return;
        }
        match self.game_keys.hybrid_transition.get(&unit).copied() {
            Some(HybridTransition::RestoreFailed) => {
                // Recovery may restore a retained, previously owned lease on
                // the original arrival; unknown modes remain read-only.
                match self.worker.input_mode().verify_hybrid_native(unit) {
                    Ok(reply) => {
                        self.game_keys.hybrid_recovery.insert(
                            unit,
                            HybridRecovery {
                                deadline: Instant::now() + Duration::from_secs(5),
                                reply,
                            },
                        );
                    }
                    Err(e) => self.info(format!("{e:#}")),
                }
            }
            Some(
                HybridTransition::AwaitFresh { require_off, .. }
                | HybridTransition::ReadUnavailable { require_off, .. },
            ) => {
                self.game_keys.hybrid_transition.insert(
                    unit,
                    HybridTransition::await_fresh(Instant::now(), require_off),
                );
                self.hardware.queue_read(pid);
            }
            _ => {}
        }
    }

    #[cfg(windows)]
    fn advance_hybrid_recovery(&mut self, ctx: &Context) {
        use std::sync::mpsc::TryRecvError;
        let old = std::mem::take(&mut self.game_keys.hybrid_recovery);
        for (unit, check) in old {
            if !self.hybrid_present(unit)
                || self.game_keys.hybrid_transition.get(&unit)
                    != Some(&HybridTransition::RestoreFailed)
            {
                continue;
            }
            match check.reply.try_recv() {
                Ok(Ok(())) if Instant::now() <= check.deadline => {
                    // Only positive native readback removes the fault. A
                    // fresh OFF is still required before we may rearm.
                    self.game_keys.hybrid.resolve_restoration(unit);
                    self.game_keys
                        .hybrid_transition
                        .insert(unit, HybridTransition::await_fresh(Instant::now(), true));
                    self.hardware.queue_read(unit.pid);
                }
                Ok(Err(e)) => self.info(trf!(
                    "Advanced Shortcut Control cleanup failed. {0}",
                    notice(&e)
                )),
                Err(TryRecvError::Empty) if Instant::now() < check.deadline => {
                    ctx.request_repaint_after(Duration::from_millis(125));
                    self.game_keys.hybrid_recovery.insert(unit, check);
                }
                _ => self.info(
                    "Advanced Shortcut Control restoration unconfirmed. Reconnect the device.",
                ),
            }
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn hybrid_power_changed(&mut self, blocked: bool, generation: u64) {
        let new_generation = self.game_keys.hybrid_power_generation != generation;
        let changed = new_generation || self.game_keys.hybrid_power_blocked != blocked;
        self.game_keys.hybrid_power_generation = generation;
        self.game_keys.hybrid_power_blocked = blocked;
        if changed {
            self.shortcuts.sensitivity_power_changed();
            #[cfg(windows)]
            {
                self.game_keys.hybrid_poll = None;
            }
            // Release the software hook first; the original worker-owned
            // lease handles restoration. Never wait for UI from the worker.
            self.stop_keyboard_blocks();
        }
    }

    pub(super) fn input_generation(&self) -> Option<u64> {
        #[cfg(any(windows, target_os = "macos"))]
        {
            (!self.game_keys.hybrid_power_blocked).then_some(self.game_keys.hybrid_power_generation)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            Some(0)
        }
    }

    #[cfg(windows)]
    pub(super) fn retire_hybrid_arrival(&mut self, unit: crate::catalog::units::Unit) {
        // Called only when the main inventory removed this exact split
        // arrival. Close input first; never restore to a replacement.
        if self
            .game_keys
            .hybrid_approval
            .as_ref()
            .is_some_and(|a| a.scope().unit == unit)
        {
            self.game_keys.hybrid_approval = None;
        }
        if self.game_keys.hybrid.deferred_unit() == Some(unit) {
            self.game_keys.hybrid.cancel_deferred();
        }
        if self.game_keys.hybrid.active_unit() == Some(unit) {
            let _ = self.game_keys.hybrid.finish();
            self.game_keys.hybrid_poll = None;
        }
        self.game_keys.hybrid.resolve_restoration(unit);
        self.game_keys.hybrid_transition.remove(&unit);
        self.game_keys.hybrid_retry.remove(&unit);
        self.game_keys.hybrid_recovery.remove(&unit);
    }

    #[cfg(windows)]
    pub(super) fn disconnect_hybrid(&mut self, pid: u16) {
        if self.hybrid_opted_in(pid) {
            self.game_keys.hybrid_approval = None;
        }
        // Inventory has already proved this old connection is gone or
        // replaced, even though the editor still contains its old arrival.
        if self
            .game_keys
            .hybrid
            .deferred_unit()
            .is_some_and(|unit| unit.pid == pid)
        {
            self.game_keys.hybrid.cancel_deferred();
        }
        if let Some(unit) = self
            .game_keys
            .hybrid
            .active_unit()
            .filter(|unit| unit.pid == pid)
        {
            let _ = self.game_keys.hybrid.finish();
            self.game_keys.hybrid.resolve_restoration(unit);
            self.game_keys.hybrid_transition.remove(&unit);
            self.game_keys.hybrid_retry.remove(&unit);
            self.game_keys.hybrid_recovery.remove(&unit);
            self.game_keys.hybrid_poll = None;
        }
        if let Some(unit) = self.hardware.arrival(pid) {
            self.game_keys.hybrid.resolve_restoration(unit);
            self.game_keys.hybrid_transition.remove(&unit);
            self.game_keys.hybrid_retry.remove(&unit);
            self.game_keys.hybrid_recovery.remove(&unit);
        }
    }

    // Check unresolved restorations as well as a live owner. Normal window
    // close and tray exit must use the same confirmation.
    #[cfg(windows)]
    pub(super) fn hybrid_exit_needs_check(&self) -> bool {
        self.game_keys.hybrid_approval.is_some()
            || self.game_keys.hybrid.active_unit().is_some()
            || self.game_keys.hybrid.unresolved_unit().is_some()
            || self
                .game_keys
                .hybrid_transition
                .iter()
                .any(|(unit, state)| {
                    self.hybrid_present(*unit) && *state == HybridTransition::RestoreFailed
                })
    }

    #[cfg(windows)]
    pub(super) fn hybrid_exit_ready(&mut self, ctx: &Context) -> Option<bool> {
        self.stop_keyboard_blocks();
        self.advance_hybrid_recovery(ctx);
        if self.game_keys.hybrid.stopping() || !self.game_keys.hybrid_recovery.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(30));
            return None;
        }
        Some(!self.hybrid_exit_needs_check())
    }

    #[cfg(windows)]
    pub(super) fn stop_hybrid(&mut self) -> bool {
        let Some(unit) = self.game_keys.hybrid.active_unit() else {
            return true;
        };
        self.stop_hybrid_unit(unit)
    }

    #[cfg(windows)]
    pub(super) fn stop_hybrid_for_connection(&mut self, pid: u16) -> bool {
        let Some(unit) = self
            .game_keys
            .hybrid
            .active_unit()
            .filter(|unit| unit.pid == pid)
        else {
            return true;
        };
        self.stop_hybrid_unit(unit)
    }

    #[cfg(windows)]
    pub(super) fn stop_hybrid_before_change(
        &mut self,
        pid: u16,
        next: crate::catalog::Value,
    ) -> bool {
        if !self.stop_hybrid_for_connection(pid) && !self.game_keys.hybrid.stopping() {
            return false;
        }
        if let Some(unit) = self.hardware.arrival(pid) {
            self.game_keys.hybrid_transition.insert(
                unit,
                HybridTransition::AwaitAck {
                    request: None,
                    require_off: next == crate::catalog::Value::Toggle(false),
                },
            );
        }
        true
    }

    /// Only the job that requested this stop may take the barrier. Other
    /// requests follow their ordinary checked route.
    #[cfg(windows)]
    pub(super) fn hybrid_after(
        &mut self,
        job: &crate::worker::Job,
    ) -> Option<crate::game_input::hybrid::physical::AfterHybrid> {
        let unit = self.game_keys.hybrid.active_unit()?;
        if job.profile_pid() == Some(unit.pid)
            && matches!(
                self.game_keys.hybrid_transition.get(&unit),
                Some(HybridTransition::AwaitAck { request: None, .. })
            )
        {
            if job.hybrid_profile_change_pid().is_some() {
                self.game_keys.hybrid_approval = None;
            }
            self.game_keys.hybrid.after()
        } else {
            None
        }
    }

    #[cfg(windows)]
    pub(super) fn bind_hybrid_request(&mut self, pid: u16, id: crate::worker::RequestId) {
        if let Some(unit) = self.hardware.arrival(pid)
            && let Some(HybridTransition::AwaitAck { request, .. }) =
                self.game_keys.hybrid_transition.get_mut(&unit)
        {
            *request = Some(id);
        }
    }

    #[cfg(windows)]
    fn hybrid_present(&self, unit: crate::catalog::units::Unit) -> bool {
        self.hardware.arrival(unit.pid) == Some(unit) && self.hardware.connected.contains(&unit.pid)
    }

    #[cfg(windows)]
    fn hybrid_gone(&self, unit: crate::catalog::units::Unit) -> bool {
        // A failed enumeration or an ambiguous arrival is not removal.
        !self.hardware.inventory_failed()
            && (self
                .hardware
                .arrival(unit.pid)
                .is_some_and(|other| other != unit)
                || !self.hardware.connected.contains(&unit.pid)
                    && !self.hardware.units.contains(&unit))
    }

    #[cfg(windows)]
    fn stop_hybrid_unit(&mut self, unit: crate::catalog::units::Unit) -> bool {
        // Only the caller's original lease can be released.
        if self.game_keys.hybrid.active_unit() != Some(unit) {
            return true;
        }
        self.game_keys.hybrid_poll = None;
        let result = self.game_keys.hybrid.finish();
        if matches!(result, Ok(false)) {
            return false;
        }
        if self.hybrid_gone(unit) {
            // The original arrival disappeared; do not issue restoration
            // writes to its replacement or claim the mode was restored.
            self.game_keys.hybrid.resolve_restoration(unit);
            self.game_keys.hybrid_transition.remove(&unit);
            self.game_keys.hybrid_retry.remove(&unit);
            return true;
        }
        match result {
            Ok(_) => {
                self.game_keys
                    .hybrid_transition
                    .entry(unit)
                    .or_insert_with(|| HybridTransition::settle(Instant::now(), false));
                self.hardware.queue_read(unit.pid);
                true
            }
            Err(e) => {
                self.game_keys
                    .hybrid_transition
                    .insert(unit, HybridTransition::RestoreFailed);
                self.info(trf!(
                    "Advanced Shortcut Control cleanup failed. {0}",
                    notice(format!("{e:#}"))
                ));
                false
            }
        }
    }

    #[cfg(windows)]
    fn hybrid_sample(&self, unit: crate::catalog::units::Unit) -> Option<(Instant, bool)> {
        let slot = if crate::catalog::onboard::spec(unit.pid).is_some_and(|s| s.slots > 1) {
            Some(self.active_catalog_slot(unit.pid)?)
        } else {
            None
        };
        self.worker.gaming_sample(unit.pid, unit, slot)
    }

    #[cfg(windows)]
    fn advance_hybrid_transitions(&mut self, ctx: &Context) {
        let now = Instant::now();
        let pending = self.pending;
        let old = std::mem::take(&mut self.game_keys.hybrid_transition);
        for (unit, transition) in old {
            if self.hybrid_gone(unit) {
                self.game_keys.hybrid.resolve_restoration(unit);
                continue;
            }
            if !self.hybrid_present(unit) {
                self.game_keys.hybrid_transition.insert(unit, transition);
                continue;
            }
            // Failed restoration is not equivalent to a slow read. Only
            // verified native mode or a new arrival clears the fault.
            // Opting out cannot authorize writes into an unknown mode.
            if transition == HybridTransition::RestoreFailed {
                self.game_keys.hybrid_transition.insert(unit, transition);
                continue;
            }
            if !self.hybrid_opted_in(unit.pid)
                && !self
                    .hybrid_startups()
                    .any(|grant| grant.pid == unit.pid && grant.connection == unit.folder())
            {
                continue;
            }
            ctx.request_repaint_after(Duration::from_millis(250));
            let transition = match transition {
                HybridTransition::AwaitAck {
                    request,
                    require_off,
                } if request.is_none() || pending != request => {
                    HybridTransition::settle(now, require_off)
                }
                other => other,
            };
            let sample = self.hybrid_sample(unit);
            let next = transition.advance(now, sample);
            if let Some(next) = next {
                if matches!(transition, HybridTransition::Settling { .. })
                    && matches!(next, HybridTransition::AwaitFresh { .. })
                {
                    self.hardware.queue_read(unit.pid);
                }
                self.game_keys.hybrid_transition.insert(unit, next);
            } else {
                self.hardware.queue_read(unit.pid);
            }
        }
        // Retry deadlines are not polling timestamps, and stop cannot
        // accidentally erase them while the same physical unit is present.
        let old_retry = std::mem::take(&mut self.game_keys.hybrid_retry);
        for (unit, deadline) in old_retry {
            if now < deadline && self.hybrid_present(unit) {
                self.game_keys.hybrid_retry.insert(unit, deadline);
            }
        }
    }

    #[cfg(windows)]
    fn poll_hybrid(&mut self, ctx: &Context) {
        self.review_hybrid_approval();
        if let Some(unit) = self.game_keys.hybrid.deferred_unit()
            && (!self.hybrid_present(unit)
                || !self.shortcut_session_allowed()
                || self.hardware.radios.contains_key(&unit.pid))
        {
            self.game_keys.hybrid.cancel_deferred();
        }
        if self.game_keys.hybrid.stopping() {
            self.stop_hybrid();
            ctx.request_repaint_after(Duration::from_millis(30));
            return;
        }
        // A split workspace may have disappeared during uncertain cleanup.
        // Reattach its quarantine only to an inventory-confirmed identity.
        for &pid in &self.hardware.connected {
            if let Some(unit) = self.hardware.arrival(pid)
                && self.game_keys.hybrid.recover_orphan(unit)
            {
                self.game_keys
                    .hybrid_transition
                    .insert(unit, HybridTransition::RestoreFailed);
                break;
            }
        }
        self.advance_hybrid_recovery(ctx);
        self.advance_hybrid_transitions(ctx);
        if let Some(unit) = self.game_keys.hybrid.unresolved_unit() {
            if !self.hybrid_gone(unit) {
                return;
            }
            self.game_keys.hybrid.resolve_restoration(unit);
        }
        // Native automatic activation is queued by the worker, not written
        // while this lease is protected. Close input/HID/Guard first.
        if let Some(unit) = self.game_keys.hybrid.active_unit()
            && self.worker.hybrid_automatic_pending(unit)
        {
            self.stop_hybrid();
            ctx.request_repaint_after(Duration::from_millis(125));
            return;
        }
        // Only an existing active Hybrid owner uses the faster LED cadence.
        // Idle polling and normal Native Gaming Mode are unchanged.
        let interval = if self.game_keys.hybrid.active_unit().is_some() {
            Duration::from_millis(125)
        } else {
            Duration::from_millis(250)
        };
        self.poll_hybrid_startup(ctx);
        let desired = self
            .hybrid_desired()
            .filter(|_| self.game_keys.blocks.is_none());
        let Some(approval) = desired.as_ref() else {
            self.stop_hybrid();
            return;
        };
        let scope = approval.scope();
        ctx.request_repaint_after(interval);
        let unit = scope.unit;
        let active_unit = self.game_keys.hybrid.active_unit();
        if active_unit.is_some() && !self.game_keys.hybrid.owns_scope(scope) {
            self.stop_hybrid();
            return;
        }
        // Only the selected arrival is inhibited. A disconnected or faulted
        // USB instance cannot freeze a different receiver instance.
        if self.game_keys.hybrid_transition.contains_key(&unit)
            || self.game_keys.hybrid_retry.contains_key(&unit)
            || self.worker.hybrid_automatic_pending(unit)
        {
            return;
        }
        if active_unit.is_none()
            && (!self.game_keys.hybrid.available()
                || self.pending.is_some()
                || self.hardware.pending_read(unit.pid)
                || !approval.indicator_on(self.hybrid_sample(unit)))
        {
            return;
        }
        let now = Instant::now();
        if self.game_keys.hybrid_poll.is_some_and(|(last_unit, last)| {
            last_unit == unit && now.duration_since(last) < interval
        }) {
            return;
        }
        self.game_keys.hybrid_poll = Some((unit, now));
        let host = self.worker.input_mode();
        match self.game_keys.hybrid.reconcile(&host, Some(approval)) {
            Ok(true) => {
                // The existing control refresh path carries the actual LED
                // into the card; do not mutate the stored profile preference.
                if active_unit.is_none() {
                    self.hardware.queue_read(unit.pid);
                }
            }
            Ok(false) => {
                // OFF and successful hook/HID/Guard restoration have
                // already been verified. The next fresh sample may be ON
                // (a real Fn+F10 toggle); do not demand another OFF.
                self.game_keys
                    .hybrid_transition
                    .insert(unit, HybridTransition::settle(Instant::now(), false));
                self.game_keys.hybrid_poll = None;
                self.hardware.queue_read(unit.pid);
            }
            Err(e) => {
                self.game_keys.hybrid_approval = None;
                self.game_keys.hybrid_poll = None;
                if self.hybrid_gone(unit) {
                    self.game_keys.hybrid.resolve_restoration(unit);
                    return;
                }
                if self.game_keys.hybrid.restoration_uncertain() {
                    self.game_keys
                        .hybrid_transition
                        .insert(unit, HybridTransition::RestoreFailed);
                } else {
                    // A clean rejection or a verified rollback can retry,
                    // but never before the cooldown and a fresh LED sample.
                    let now = Instant::now();
                    self.game_keys
                        .hybrid_retry
                        .insert(unit, now + Duration::from_secs(3));
                    self.game_keys
                        .hybrid_transition
                        .insert(unit, HybridTransition::settle(now, false));
                }
                self.info(trf!(
                    "Advanced Shortcut Control stopped. {0}",
                    notice(format!("{e:#}"))
                ));
            }
        }
    }
    pub(super) fn poll_game_keys(&mut self, ctx: &Context) {
        #[cfg(windows)]
        self.poll_hybrid(ctx);
        let mut native = std::mem::take(&mut self.game_keys.native_tap);
        native.retain(|&pid, (profile, lease)| {
            if lease.status() == GateStatus::Done {
                self.product.switches.gate_stopped(pid);
                return false;
            }
            if !self.native_tap_current(lease.unit(), lease.slot(), profile) {
                lease.stop();
            }
            match lease.status() {
                GateStatus::Detached | GateStatus::Recovery => {
                    self.product.switches.gate_stopped(pid);
                }
                GateStatus::Starting | GateStatus::Stopping | GateStatus::Restoring => {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
                // Running checks and their wake-ups belong to the device worker.
                GateStatus::Running | GateStatus::Done => {}
            }
            true
        });
        self.game_keys.native_tap = native;
        if self.game_keys.native_tap.is_empty() {
            self.game_keys.native_exit_started = None;
        }
        self.poll_keyboard_blocks(ctx);
        self.poll_pad_test(ctx);
        if self.poll_local_shortcut(ctx) {
            return;
        }
        self.poll_linked_keys(ctx);
        let Some(s) = self.game_keys.armed.as_ref() else {
            return;
        };
        if !self.applicable(s) {
            self.stop_local_keys();
            return;
        }
        if !self.game_keys.access.permits(&s.config, false) {
            return;
        }
        let (pid, name) = (s.pid, s.profile.clone());
        if crate::game_input::typing::supported(pid) {
            let flip = s.typing_requested();
            let mut typing = self
                .library
                .products
                .get(&pid)
                .and_then(|set| set.preferences.get(&name))
                .is_some_and(|prefs| {
                    crate::game_input::typing::enabled(
                        prefs.get(&crate::game_input::typing::field()),
                    )
                });
            if flip {
                typing = !typing;
                let mut next = self.library.clone();
                let prefs = next
                    .products
                    .entry(pid)
                    .or_default()
                    .preferences
                    .entry(name)
                    .or_default();
                let label = crate::game_input::typing::mode(typing);
                prefs.insert(
                    crate::game_input::typing::field(),
                    crate::product::Preference::Choice(label.into()),
                );
                if !self.update_library(next) {
                    self.stop_local_keys();
                    return;
                }
                self.notify_typing(pid, label);
            }
            if let Some(s) = &mut self.game_keys.armed
                && let Err(e) = s.set_typing(typing)
            {
                self.stop_local_keys();
                self.key_release_failed(format!("Local key playback stopped. {e:#}"));
                return;
            }
        }
        let delay = Duration::from_millis(120);
        ctx.request_repaint_after(delay);
        if self.game_keys.check.is_some_and(|at| at.elapsed() < delay) {
            return;
        }
        self.game_keys.check = Some(Instant::now());
        let gaming = self
            .game_keys
            .armed
            .as_ref()
            .is_some_and(|session| self.input_gaming_active(&session.config));
        if let Some(session) = self.game_keys.armed.as_mut()
            && let Err(e) = session.poll(gaming)
        {
            self.stop_local_keys();
            self.key_session_failed(e);
        }
    }
    pub(in crate::ui) fn game_key_status(&mut self, ui: &mut Ui) {
        if let Some(s) = &self.game_keys.armed {
            let testing = s.testing();
            let title = self
                .game_links()
                .get(&s.game)
                .map_or(s.game.as_str(), |g| g.title(&s.game));
            let status = if testing.is_some() {
                tr("Testing switches")
            } else if s.typing_mode() {
                tr("Typing Mode")
            } else if s.active() && s.waiting_gaming() {
                tr("Snap Tap waiting for Gaming Mode")
            } else if s.active() {
                tr("On")
            } else {
                tr("Waiting for focus")
            };
            let desc = trf!(
                "Local key playback · {0} · {1} · {2}",
                title,
                s.profile,
                status
            );
            let mut stop = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(GREEN, desc);
                if command(ui, tr("Stop")).clicked() {
                    stop = true;
                }
            });
            if stop {
                self.stop_local_keys();
                return;
            }
            if s.pid == 0x0244 && s.config.travel.is_some() {
                keypad_travel_warning(ui);
            }
            if let Some(test) = testing {
                caption(
                    ui,
                    tr(
                        "Press and release each key below. Playback stays off until you enable it. The test ends after 90 seconds.",
                    ),
                );
                ui.horizontal_wrapped(|ui| {
                    for (name, verified, raw) in &test {
                        let mm = f32::from(crate::game_keys::pad::physical(s.pid, *raw)) / 10000.;
                        let text = if *verified {
                            trf!("{0}   Ready", name)
                        } else {
                            format!("{name}   {mm:.1} mm")
                        };
                        ui.colored_label(if *verified { GREEN } else { SOFT }, text);
                        ui.add_space(8.);
                    }
                });
                if ui
                    .add_enabled(
                        test.iter().all(|(_, ok, _)| *ok),
                        Button::new(tr("Enable for this session")),
                    )
                    .clicked()
                    && let Some(s) = &mut self.game_keys.armed
                {
                    s.enable();
                }
            }
        }
    }
    pub(in crate::ui) fn key_session_card(&mut self, ui: &mut Ui, p: &Product) {
        if crate::game_keys::mouse_ports::model(p) {
            // Keep the separate opt-ins for the identified mouse and
            // desktop playback (on docks, only disabled wheel directions).
            let active = self
                .game_keys
                .armed
                .as_ref()
                .filter(|s| s.pid == p.pid)
                .map(|s| s.config.requires_physical_buttons());
            if active != Some(false) {
                ui.push_id("local-mouse-buttons", |ui| self.session_card(ui, p, true));
            }
            if active == Some(true) {
                return;
            }
        }
        self.session_card(ui, p, false);
    }
    fn session_card(&mut self, ui: &mut Ui, p: &Product, physical: bool) {
        let mouse = crate::game_keys::assignments::mouse(p);
        if self.game_keys.tester.is_some()
            || !(mouse || matches!(p.family, "Keyboard" | "Keypad" | "Laptop"))
        {
            return;
        }
        let set = self.library.products.get(&p.model);
        let config = match self.manual_profile(p, physical) {
            Ok(c) if c.empty() && c.skipped().is_empty() => return,
            Ok(c) => c,
            Err(e) => {
                caption(ui, trf!("Local key playback · {0}", notice(e.to_string())));
                return;
            }
        };
        let Some(set) = set else {
            return;
        };
        let profile = set.selected.clone();
        let wheel = config.disabled_wheel_session();
        let all_mice = wheel && !crate::game_input::device_scoped();
        let content = |ui: &mut Ui| {
            heading(
                ui,
                if physical {
                    tr("Buttons on this mouse")
                } else if mouse {
                    tr("Local button playback")
                } else {
                    tr("Local key playback")
                },
            );
            if !self.game_keys.linked.is_empty() || self.game_keys.release_error.is_some() {
                self.linked_key_status(ui);
                return;
            }
            if wheel && self.game_keys.armed.as_ref().is_none_or(|s| s.pid == p.pid) {
                // Keep both the directions and the scope visible, even
                // after starting. A collapsed list could conceal a change.
                for label in config.assigned() {
                    ui.label(labels::assignment(label));
                }
                if all_mice {
                    ui.colored_label(Color32::from_rgb(243, 185, 76), tr(WHEEL_SCOPE));
                } else {
                    caption(ui, notice(config.warning(mouse)));
                }
                caption(ui, tr(WHEEL_STOP));
            }
            if self.game_keys.armed.is_some() {
                self.game_key_status(ui);
                return;
            }
            if !wheel && !config.assigned().is_empty() {
                let count = config.assigned().len();
                CollapsingHeader::new(trf!("Key assignments  ·  {0}", count))
                    .default_open(count <= 6)
                    .show(ui, |ui| {
                        for label in config.assigned() {
                            ui.label(labels::assignment(label));
                        }
                    });
            }
            if !config.skipped().is_empty() {
                ui.collapsing(
                    trf!("Unavailable assignments  ·  {0}", config.skipped().len()),
                    |ui| {
                        for msg in config.skipped() {
                            caption(ui, labels::skipped(msg));
                        }
                    },
                );
                if config.empty() {
                    return;
                }
            }
            if let Some(label) = self.conflicting_shortcut(&config) {
                caption(
                    ui,
                    trf!(
                        "Change or disable the global shortcut {0} before using these keys.",
                        label
                    ),
                );
                return;
            }
            if self.playback.contains_key(&p.pid) {
                caption(ui, tr("Stop the other local input session before testing."));
                return;
            }
            let summary = if config.pairs.is_empty() {
                String::new()
            } else {
                let rows = config
                    .pairs
                    .iter()
                    .map(|[a, b]| {
                        format!(
                            "{} + {}",
                            crate::bindings::key_name(*a),
                            crate::bindings::key_name(*b)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("    ·    ");
                format!("Snap Tap    {rows}")
            };
            if !summary.is_empty() {
                ui.label(summary);
            }
            if let Some(plan) = &config.travel {
                let ports = plan.ports();

                if !ports.is_empty() {
                    caption(
                        ui,
                        tr(
                            "Testing opens the selected virtual devices in neutral. Only the focused game receives movement after you enable playback.",
                        ),
                    );
                    let mut hints = std::collections::BTreeSet::new();
                    for port in ports {
                        if hints.insert(port.backend()) {
                            caption(ui, tr(port.backend()));
                        }
                    }
                }
                let rows = plan.rules().map(|(name, rule)| labels::travel(name, rule));
                if rows.len() > 5 {
                    CollapsingHeader::new(trf!(
                        "{0}  ·  {1} switches",
                        tr(plan.label()),
                        rows.len()
                    ))
                    .id_salt(("local-travel", p.pid))
                    .show(ui, |ui| {
                        ScrollArea::vertical()
                            .id_salt("switches")
                            .max_height(240.)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for line in rows {
                                    ui.label(line);
                                }
                            });
                    });
                } else {
                    ui.label(tr(plan.label()));
                    for line in rows {
                        ui.label(line);
                    }
                }
                if p.pid == 0x0244 {
                    keypad_travel_warning(ui);
                } else {
                    caption(
                        ui,
                        tr(
                            "Testing temporarily reads switch travel. Stop to return to onboard mode. Saved keys stay on the keyboard.",
                        ),
                    );
                }
                let quiet = plan
                    .quiet_keys()
                    .map(crate::bindings::key_name)
                    .collect::<Vec<_>>();
                if !quiet.is_empty() {
                    ui.colored_label(Color32::from_rgb(243,185,76),if crate::game_input::device_scoped() {
                        tr("Mutes ordinary keys on this device while the selected game has focus.")
                    } else {
                        tr("Keyboard Input Passthrough is off. This also mutes ordinary keys on other keyboards while the game has focus.")
                    });
                    ui.collapsing(trf!("Show {0} additional muted keys", quiet.len()), |ui| {
                        ui.label(quiet.join("   "));
                    });
                }
            }
            #[cfg(any(windows, target_os = "linux"))]
            if let Some(labels) = config.blocked_labels() {
                ui.label(trf!("Disabled    {0}", labels));
            }
            if physical {
                if !Self::physical_button_notice(ui, p.pid) {
                    return;
                }
                use crate::game_keys::pointer::Button;
                if config.uses(Button::LeftTilt as u8) || config.uses(Button::RightTilt as u8) {
                    caption(ui, tr(TILT_SIGNAL));
                }
            } else if !wheel {
                caption(ui, notice(config.warning(mouse)));
            }
            #[cfg(target_os = "macos")]
            if config.needs_filter() {
                super::desktop::mac_permissions::local_input(ui);
            }
            if config.legacy_macros().is_some() {
                caption(ui, tr(LEGACY_MACRO_HINT));
            }
            caption(
                ui,
                tr(
                    "Games using raw input may ignore these changes. Editing these rules, switching profiles or quitting stops playback.",
                ),
            );
            if !self.hardware.connected.contains(&p.pid) || self.catalog_preview(p.pid) {
                caption(
                    ui,
                    tr("Connect the device and select the active profile first."),
                );
                return;
            }
            let config = match self.manual_input_config(p, config) {
                Ok(c) => c,
                Err(e) => {
                    caption(ui, notice(e.to_string()));
                    return;
                }
            };
            let links = self.game_links();
            let mut games = links
                .iter()
                .filter_map(|(id, game)| {
                    let path = game.program.as_ref()?;
                    (!game.removed && path.is_absolute())
                        .then(|| (id.clone(), game.title(id).to_owned(), path.clone()))
                })
                .collect::<Vec<_>>();
            games.sort_by_cached_key(|g| g.1.to_lowercase());
            if games.is_empty() {
                if command(ui, tr("Add an executable in Linked Games")).clicked() {
                    self.go(Screen::Games);
                }
                return;
            }
            let current = &mut self.game_keys.selected;
            let selection = |id: &Option<String>| games.iter().find(|g| id.as_ref() == Some(&g.0));
            let mut start = false;
            ui.horizontal_wrapped(|ui| {
                ComboBox::from_id_salt(("game-key-target", p.pid))
                    .width(248.)
                    .truncate()
                    .selected_text(selection(current).map_or(tr("Choose a game"), |g| &g.1))
                    .show_ui(ui, |ui| {
                        for (id, title, path) in &games {
                            ui.selectable_value(current, Some(id.clone()), title)
                                .on_hover_text(path.display().to_string());
                        }
                    });
                if !wheel {
                    start = ui
                        .add_enabled(
                            selection(current).is_some() && self.game_keys.release_error.is_none(),
                            Button::new(if physical && cfg!(windows) {
                                tr("Enable extra actions for this session")
                            } else if config.travel.is_some() {
                                tr("Test switches")
                            } else {
                                tr("Enable for this session")
                            }),
                        )
                        .clicked();
                }
            });
            if wheel {
                use crate::game_keys::pointer::Button as Mouse;
                // A press begun before a reconnect, program change or
                // different direction selection cannot approve the new scope.
                let target = selection(current);
                let review = (
                    "disable-scroll",
                    self.hardware.arrival(p.pid),
                    &profile,
                    target,
                    config.uses(Mouse::Up as u8),
                    config.uses(Mouse::Down as u8),
                );
                let text = if all_mice {
                    tr(WHEEL_ENABLE)
                } else {
                    tr("Enable for this session")
                };
                start = ui
                    .push_id(review, |ui| {
                        ui.add_enabled(
                            target.is_some() && self.game_keys.release_error.is_none(),
                            Button::new(text).wrap(),
                        )
                    })
                    .inner
                    .clicked();
            }
            if let Some((id, _, path)) = selection(current) {
                caption(ui, path.display().to_string());
                #[cfg(target_os = "linux")]
                self.game_keys.wayland.show(ui, path, &config);
                if start {
                    match Session::new(
                        p.pid,
                        profile,
                        id.clone(),
                        path.clone(),
                        config,
                        &self.worker,
                    ) {
                        Ok(s) => {
                            self.game_keys.armed = Some(s);
                            self.game_keys.check = None;
                        }
                        Err(e) => self.info(e.to_string()),
                    }
                }
            }
        };
        if super::product_page::oled_keyboard(p) {
            content(ui);
        } else {
            card(ui, content);
        }
        ui.add_space(12.);
    }

    pub(in crate::ui) fn physical_button_notice(ui: &mut Ui, pid: u16) -> bool {
        let scoped = crate::game_keys::mouse_ports::wayland(pid);
        let wayland = scoped && crate::game_input::device_scoped();
        let message = if wayland {
            "Wayland temporarily routes the selected Razer inputs through evdev and /dev/uinput while this program is focused. Other controls pass through."
        } else if cfg!(windows) {
            "Windows keeps the original click, scroll or keystroke. Only this mouse triggers the extra action while the selected program has focus."
        } else if !scoped {
            "These buttons need Windows to identify the correct USB input."
        } else {
            "These buttons need Windows or a Wayland session with device access."
        };
        caption(ui, tr(message));
        if crate::game_keys::mouse_ports::basic_switch(pid) {
            caption(
                ui,
                tr(
                    "Set the switch under the mouse to 123. The thumb buttons use the number row in this mode.",
                ),
            );
        }
        cfg!(windows) || wayland
    }
}

// A short test can run with no linked executable and no virtual driver. It is
// held here rather than by the page so it shuts down before the device worker.
struct PadTest {
    pid: u16,
    profile: String,
    sensor: crate::game_input::Tester,
    frame: crate::game_keys::pad::Frame,
}
impl App {
    fn end_pad_test(&mut self) {
        if let Some(mut test) = self.game_keys.tester.take()
            && let Err(e) = test.sensor.stop()
        {
            self.key_release_failed(format!("Controller test stopped. {e:#}"));
        }
    }

    fn poll_pad_test(&mut self, ctx: &Context) {
        let Some(test) = &self.game_keys.tester else {
            return;
        };
        let pid = test.pid;
        let valid = ctx.input(|i| i.focused)
            && self.page == Screen::Product
            && self.product.shows_controller(pid)
            && !self.stopped
            && !self.closing
            && !self.exit_after_io
            && !self.hardware.inventory_failed()
            && self.game_keys.release_error.is_none()
            && self.game_keys.armed.is_none()
            && self.game_keys.linked.is_empty()
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.hardware.connected.contains(&pid)
            && !self.catalog_inactive(pid, false)
            && !self.playback.contains_key(&pid)
            && self
                .library
                .products
                .get(&PRODUCTS[&pid].model)
                .is_some_and(|set| {
                    set.selected == test.profile
                        && Config::saved(&PRODUCTS[&pid], Some(set)).is_ok_and(|c| {
                            c.travel.as_ref().is_some_and(|p| test.sensor.matches(p))
                        })
                });
        if !valid {
            self.end_pad_test();
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(24));
        let test = self.game_keys.tester.as_mut().unwrap();
        match test.sensor.sample() {
            Ok(f) => test.frame = f,
            Err(e) => {
                self.game_keys.tester = None;
                self.info(format!("Controller test stopped. {e:#}"));
            }
        }
    }

    pub(super) fn pad_observation(&self, pid: u16) -> Option<crate::game_keys::pad::Frame> {
        self.game_keys
            .tester
            .as_ref()
            .filter(|t| t.pid == pid)
            .map(|t| t.frame)
    }

    pub(super) fn controller_test(&mut self, ui: &mut Ui, p: &Product) {
        use crate::game_keys::pad::Port;
        if let Some(test) = &self.game_keys.tester {
            if test.pid == 0x0244 {
                keypad_travel_warning(ui);
            }
            if command(ui, tr("Stop test")).clicked() {
                self.end_pad_test();
            }
            caption(
                ui,
                tr("Press the assigned keys. Leaving this view or switching apps ends the test."),
            );
            return;
        }
        let Some(set) = self.library.products.get(&p.model) else {
            caption(ui, tr("Assign a controller action to a key to test it."));
            return;
        };
        let plan = match Config::saved(p, Some(set)) {
            Ok(c) => c.travel,
            Err(e) => {
                caption(ui, notice(e.to_string()));
                return;
            }
        };
        let Some(plan) = plan.filter(|v| v.ports().contains(&Port::Controller)) else {
            caption(ui, tr("Assign a controller action to a key to test it."));
            return;
        };
        if !self.hardware.connected.contains(&p.pid)
            || self.catalog_preview(p.pid)
            || self.catalog_inactive(p.pid, false)
        {
            caption(
                ui,
                tr("Connect the keyboard by USB and select the active profile to test it."),
            );
            return;
        }
        if self.game_keys.armed.is_some()
            || !self.game_keys.linked.is_empty()
            || self.playback.contains_key(&p.pid)
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
        {
            caption(
                ui,
                tr("Stop playback or recording before starting the test."),
            );
            return;
        }
        if p.pid == 0x0244 {
            keypad_travel_warning(ui);
            caption(
                ui,
                tr("Read key travel for up to 90 seconds. No virtual controller is opened."),
            );
        } else {
            caption(
                ui,
                tr(
                    "Read key travel for 90 seconds in temporary software mode. No virtual controller is opened. Stop restores onboard mode.",
                ),
            );
        }
        if ui
            .add_enabled(
                self.pending.is_none() && !self.product.assigning(),
                Button::new(tr("Start test")),
            )
            .clicked()
        {
            match crate::game_input::Tester::start(&plan, &self.worker) {
                Ok(sensor) => {
                    self.game_keys.tester = Some(PadTest {
                        pid: p.pid,
                        profile: set.selected.clone(),
                        sensor,
                        frame: Default::default(),
                    })
                }
                Err(e) => self.info(e.to_string()),
            }
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn dock_wheel_requires_its_own_review_after_a_change_or_reconnect() -> anyhow::Result<()> {
    use crate::{
        bindings::{ActionKind, Binding},
        catalog::units::Unit,
        game_keys::{mouse_ports::EPIC_DOCK as DOCK, pointer::Button as Mouse},
        games::Game,
        product::Assignment,
        ui::test_input::{drag, label},
    };
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    configure(&ctx);
    let (mut app, script) = App::scripted(&ctx);
    app.test_desktop(&dir);
    let path = dir.path().join("viewer.exe");
    std::fs::write(&path, [])?;
    assert!(
        app.save_game_links(
            [(
                "viewer.exe".into(),
                Game {
                    program: Some(path),
                    ..Game::new_link()
                }
            )]
            .into()
        )
    );
    let p = &PRODUCTS[&DOCK];
    app.hardware.inventory_current = true;
    app.hardware.connected = vec![DOCK];
    app.hardware.select(DOCK);
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"dock", 1));
    let set = app.library.products.entry(DOCK).or_default();
    let layer = &mut set.entries.get_mut("Default").unwrap()[0];
    let disabled = Assignment {
        binding: Binding::new(ActionKind::Disabled),
        name: None,
    };
    layer.insert("ScrollUp".into(), disabled.clone());
    for id in ["KEY_1", "ScrollDown"] {
        layer.insert(
            id.into(),
            Assignment {
                binding: Binding {
                    value: 8,
                    ..Binding::new(ActionKind::Shortcut)
                },
                name: None,
            },
        );
    }
    let saved = serde_json::to_vec(set)?;
    let frame = |app: &mut App, events, scale| {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(if scale == 1. { 420. } else { 354. }, 1440.),
            )),
            events,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(scale);
        crate::ui::offscreen_frame(&ctx, input, |ui| app.key_session_card(ui, p))
    };
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        for scale in [1., 1.5] {
            let output = frame(&mut app, vec![], scale);
            for phrase in [WHEEL_ENABLE, WHEEL_SCOPE, WHEEL_STOP] {
                let translated = tr(phrase);
                if language != Language::English {
                    assert_ne!(translated, phrase, "{language:?}");
                }
                let (clip, text) = output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == translated => Some((s.clip_rect, t)),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{language:?} {phrase}"));
                let bounds = text.visual_bounding_rect();
                assert!(
                    !text.galley.elided && clip.expand(1.).contains_rect(bounds),
                    "{language:?} {bounds:?} {clip:?}"
                );
                if phrase == WHEEL_ENABLE {
                    assert!(output.shapes.iter().any(|s| {
                        matches!(&s.shape, Shape::Rect(b) if b.rect.height() < 100. && b.rect.expand(1.).contains_rect(bounds))
                    }), "{language:?} {bounds:?}");
                }
            }
            assert!(label(&output, tr(WHEEL_SCOPE)).y < label(&output, tr(WHEEL_ENABLE)).y);
        }
    }
    Language::English.activate();
    let click = |app: &mut App, name| {
        let pos = label(&frame(app, vec![], 1.), name);
        frame(app, drag(pos, pos, PointerButton::Primary).into(), 1.);
    };
    click(&mut app, WHEEL_ENABLE);
    assert!(app.game_keys.armed.is_none()); // No program chosen.
    app.game_keys.selected = Some("viewer.exe".into());
    let pos = label(&frame(&mut app, vec![], 1.), WHEEL_ENABLE);
    let [hover, press, _, release] = drag(pos, pos, PointerButton::Primary);
    frame(&mut app, vec![hover, press], 1.);
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"dock", 2));
    frame(&mut app, vec![release], 1.);
    assert!(
        app.game_keys.armed.is_none(),
        "the old press cannot authorize a new receiver"
    );
    click(&mut app, WHEEL_ENABLE);
    let session = app.game_keys.armed.as_ref().unwrap();
    assert!(session.config.disabled_wheel_session() && app.applicable(session));
    assert!(session.config.uses(Mouse::Up as u8));
    assert!(!session.config.uses(Mouse::Down as u8) && !session.config.uses(30));
    click(&mut app, "Stop");
    assert!(app.game_keys.armed.is_none());
    assert_eq!(serde_json::to_vec(&app.library.products[&DOCK])?, saved);
    click(&mut app, "Enable extra actions for this session");
    let session = app.game_keys.armed.as_ref().unwrap();
    assert!(session.config.requires_physical_buttons() && app.applicable(session));
    assert!(!session.config.uses(Mouse::Up as u8));
    assert!(session.config.uses(Mouse::Down as u8) && session.config.uses(30));
    click(&mut app, "Stop");
    click(&mut app, WHEEL_ENABLE);
    assert!(app.game_keys.armed.is_some());
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"dock", 3));
    app.poll_game_keys(&ctx);
    assert!(app.game_keys.armed.is_none());
    click(&mut app, WHEEL_ENABLE);
    assert!(app.game_keys.armed.is_some());
    app.library
        .products
        .get_mut(&DOCK)
        .unwrap()
        .entries
        .get_mut("Default")
        .unwrap()[0]
        .insert("ScrollDown".into(), disabled);
    app.poll_game_keys(&ctx);
    assert!(app.game_keys.armed.is_none());
    app.library
        .products
        .insert(DOCK, serde_json::from_slice(&saved)?);
    frame(&mut app, vec![], 1.);
    assert!(app.game_keys.armed.is_none() && script.next_request().is_none());
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn epic_manual_session_stops_on_unplug_replug_or_profile_edit() -> anyhow::Result<()> {
    use crate::{
        bindings::{ActionKind, Binding},
        catalog::units::Unit,
        game_keys::mouse_ports::EPIC_DOCK as DOCK,
        games::Game,
        product::Assignment,
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("viewer.exe");
    std::fs::write(&path, [])?;
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    assert!(
        app.save_game_links(
            [(
                "viewer.exe".into(),
                Game {
                    program: Some(path.clone()),
                    ..Game::new_link()
                }
            )]
            .into()
        )
    );
    let p = &PRODUCTS[&DOCK];
    let set = app.library.products.entry(DOCK).or_default();
    set.entries.get_mut("Default").unwrap()[0].insert(
        "KEY_1".into(),
        Assignment {
            binding: Binding {
                value: 8,
                ..Binding::new(ActionKind::Shortcut)
            },
            name: None,
        },
    );
    app.hardware.inventory_current = true;
    app.hardware.connected = vec![DOCK];
    app.hardware.selected = Some(DOCK);
    let unit = Unit::new(DOCK, b"dock", 10);
    let config = app.manual_profile(p, true)?;
    assert!(app.manual_profile(p, false)?.empty());
    assert!(app.manual_input_config(p, config.clone()).is_err());
    app.hardware.arrivals.insert(DOCK, unit.persistent());
    assert!(app.manual_input_config(p, config.clone()).is_err());
    app.hardware.arrivals.insert(DOCK, unit);
    let session = Session::new(
        DOCK,
        "Default".into(),
        "viewer.exe".into(),
        path,
        app.manual_input_config(p, config)?,
        &app.worker,
    )?;
    assert!(app.applicable(&session));
    app.hardware.connected.clear();
    assert!(!app.applicable(&session));
    app.hardware.connected = vec![DOCK, DOCK];
    assert!(!app.applicable(&session));
    app.hardware.connected.pop();
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"dock", 11));
    assert!(!app.applicable(&session));
    app.hardware.arrivals.insert(DOCK, unit);
    app.hardware.inventory_current = false;
    assert!(!app.applicable(&session));
    app.hardware.inventory_current = true;
    assert!(app.applicable(&session));
    app.library
        .products
        .get_mut(&DOCK)
        .unwrap()
        .entries
        .get_mut("Default")
        .unwrap()[0]
        .clear();
    assert!(!app.applicable(&session));
    Ok(())
}

#[cfg(all(test, windows))]
pub(in crate::ui) mod hybrid_transition_tests {
    use super::*;
    use crate::catalog::{gaming, units::Unit};
    use crate::model::Slot;
    use crate::product::{Preference, preference_key};

    pub(in crate::ui) fn keyboard(pid: u16) -> App {
        let mut app = App::workspace(&Context::default());
        app.hardware.connected = vec![pid];
        app.hardware.selected = Some(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"keyboard", 1));
        app.switching.observe(
            pid,
            1,
            Some(Slot {
                id: 1,
                label: "Default".into(),
                identity: Some([1; 16]),
            }),
        );
        let set = app
            .library
            .products
            .entry(PRODUCTS[&pid].model)
            .or_default();
        let prefs = set.preferences.entry(set.selected.clone()).or_default();
        for label in [
            gaming::hybrid::opt_in_key(pid).unwrap(),
            gaming::hybrid::ALT_TAB,
        ] {
            prefs.insert(
                preference_key("Customize", gaming::TITLE, label),
                Preference::Toggle(true),
            );
        }
        app
    }

    fn inactive(app: &mut App, pid: u16) {
        app.poll_hybrid(&Context::default());
        assert!(!app.hybrid_opted_in(pid));
        assert!(app.hybrid_desired().is_none());
        assert!(app.game_keys.hybrid.active_unit().is_none());
        assert!(app.keyboard_block_status().is_none());
        assert!(app.pending.is_none());
    }

    fn start(app: &mut App, pid: u16) -> anyhow::Result<()> {
        app.arm_hybrid(
            pid,
            "Default",
            crate::game_input::blocking::hybrid::keys(true, false),
        )
    }

    #[test]
    fn remembered_hybrid_start_requires_review_once_and_survives_exit() -> anyhow::Result<()> {
        let pid = 0x02b4;
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let mut first = keyboard(pid);
        first.test_desktop(&dir);
        first.hardware.inventory_current = true;
        start(&mut first, pid)?;
        assert!(first.hybrid_startups().next().is_none());
        first.stop_keyboard_blocks();
        first.arm_hybrid_choice(
            pid,
            "Default",
            crate::game_input::blocking::hybrid::keys(true, false),
            true,
        )?;
        assert!(first.hybrid_startup_remembered(pid, "Default"));
        first.stop_keyboard_blocks();

        let mut next = keyboard(pid);
        next.test_desktop(&dir);
        next.hardware.inventory_current = true;
        next.hardware.selected = None;
        next.hardware.arrivals.clear();
        next.poll_hybrid_startup(&ctx);
        assert!(next.hybrid_desired().is_none());
        assert!(next.game_keys.hybrid_startup_attempted.is_empty());
        next.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"keyboard", 2));
        next.poll_hybrid_startup(&ctx);
        assert!(next.hybrid_desired().is_some());
        // Authorization alone does not start the physical input session.
        assert!(next.game_keys.hybrid.active_unit().is_none());
        next.user_stop_keyboard_blocks();
        assert!(next.hybrid_startups().next().is_none());

        let mut stopped = keyboard(pid);
        stopped.test_desktop(&dir);
        stopped.hardware.inventory_current = true;
        stopped.poll_hybrid_startup(&ctx);
        assert!(stopped.hybrid_desired().is_none());
        Ok(())
    }

    // Simulate the verified bank and local selection that the shared
    // switching::switched path publishes for both manual and game changes.
    fn selected_bank(app: &mut App, pid: u16, profile: &str, id: u8) {
        let set = app.library.products.get_mut(&PRODUCTS[&pid].model).unwrap();
        set.selected = profile.into();
        let slot = Slot {
            id,
            label: profile.into(),
            identity: Some([id; 16]),
        };
        set.link_slot(id, None, profile.into());
        set.stored_slots.insert(id, slot.clone());
        app.switching.observe(pid, id, Some(slot));
        app.review_changed_links();
    }

    #[test]
    fn reviewed_profiles_rearm_after_a_confirmed_switch_and_game_return() -> anyhow::Result<()> {
        use crate::game_input::blocking::hybrid::keys;
        let dir = tempfile::tempdir()?;
        let pid = 0x02b3;
        let ctx = Context::default();
        let mut app = keyboard(pid);
        app.test_desktop(&dir);
        app.hardware.inventory_current = true;
        app.arm_hybrid_choice(pid, "Default", keys(true, false), true)?;
        let model = PRODUCTS[&pid].model;
        let set = app.library.products.get_mut(&model).unwrap();
        set.copy_active("Game".into(), false);
        set.preferences.get_mut("Game").unwrap().insert(
            preference_key("Customize", gaming::TITLE, gaming::hybrid::ALT_TAB),
            Preference::Toggle(false),
        );
        set.preferences.get_mut("Game").unwrap().insert(
            preference_key("Customize", gaming::TITLE, gaming::hybrid::ALT_F4),
            Preference::Toggle(true),
        );
        set.copy_active("Unapproved".into(), false);
        selected_bank(&mut app, pid, "Game", 2);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_none());
        // A copied toggle is not a permission. Review this exact new bank.
        app.arm_hybrid_choice(pid, "Game", keys(false, true), true)?;
        assert_eq!(app.hybrid_profile_startups().len(), 2);
        assert!(app.hybrid_startup_remembered(pid, "Default"));
        assert!(app.hybrid_startup_remembered(pid, "Game"));

        selected_bank(&mut app, pid, "Default", 1);
        let unit = app.hardware.arrival(pid).unwrap();
        let now = Instant::now();
        let transition = HybridTransition::settle(now, false);
        app.game_keys.hybrid_transition.insert(unit, transition);
        app.advance_hybrid_transitions(&ctx);
        assert_eq!(
            app.game_keys.hybrid_transition.get(&unit),
            Some(&transition)
        );
        // No new authorization while cleanup/readback is pending.
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_none());
        let later = now + Duration::from_millis(600);
        assert_eq!(transition.advance(later, Some((later, true))), None);
        app.game_keys.hybrid_transition.remove(&unit);
        app.poll_hybrid_startup(&ctx);
        assert_eq!(app.hybrid_desired().unwrap().keys(), keys(true, false));

        selected_bank(&mut app, pid, "Unapproved", 3);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_none());
        selected_bank(&mut app, pid, "Game", 2);
        app.poll_hybrid_startup(&ctx);
        assert_eq!(app.hybrid_desired().unwrap().keys(), keys(false, true));
        // Stop removes only this profile's permission.
        app.user_stop_keyboard_blocks();
        assert!(!app.hybrid_startup_remembered(pid, "Game"));
        assert!(app.hybrid_startup_remembered(pid, "Default"));
        selected_bank(&mut app, pid, "Default", 1);
        app.poll_hybrid_startup(&ctx);
        assert_eq!(app.hybrid_desired().unwrap().keys(), keys(true, false));
        selected_bank(&mut app, pid, "Game", 2);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_none());
        assert!(app.game_keys.hybrid.active_unit().is_none());

        let mut reopened = keyboard(pid);
        reopened.test_desktop(&dir);
        assert_eq!(reopened.hybrid_profile_startups().len(), 1);
        assert!(reopened.hybrid_startup_remembered(pid, "Default"));
        Ok(())
    }

    #[test]
    fn launch_only_permission_requires_an_explicit_profile_upgrade() -> anyhow::Result<()> {
        use crate::game_input::blocking::hybrid::keys;
        let dir = tempfile::tempdir()?;
        let pid = 0x02b4;
        let ctx = Context::default();
        let mut app = keyboard(pid);
        app.test_desktop(&dir);
        app.hardware.inventory_current = true;
        let (_, old) = app.prepare_hybrid(pid)?;
        assert!(app.save_hybrid_startups(Some(old), Vec::new()));
        // Old files can still start exactly the reviewed bank on launch.
        let mut app = keyboard(pid);
        app.test_desktop(&dir);
        app.hardware.inventory_current = true;
        assert!(app.hybrid_legacy_startup().is_some());
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_some());
        app.library
            .products
            .get_mut(&PRODUCTS[&pid].model)
            .unwrap()
            .copy_active("Unapproved".into(), false);
        selected_bank(&mut app, pid, "Unapproved", 2);
        app.poll_hybrid_startup(&ctx);
        selected_bank(&mut app, pid, "Default", 1);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_none());
        // The new reviewed button explicitly permits profile reentry.
        app.arm_hybrid_choice(pid, "Default", keys(true, false), true)?;
        assert!(app.hybrid_legacy_startup().is_none());
        assert_eq!(app.hybrid_profile_startups().len(), 1);
        selected_bank(&mut app, pid, "Unapproved", 2);
        app.poll_hybrid_startup(&ctx);
        selected_bank(&mut app, pid, "Default", 1);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_some());
        Ok(())
    }

    #[test]
    fn a_failed_permission_revocation_cannot_rearm_on_profile_return() -> anyhow::Result<()> {
        use crate::game_input::blocking::hybrid::keys;
        let dir = tempfile::tempdir()?;
        let pid = 0x02b4;
        let ctx = Context::default();
        let mut app = keyboard(pid);
        app.test_desktop(&dir);
        app.hardware.inventory_current = true;
        app.arm_hybrid_choice(pid, "Default", keys(true, false), true)?;
        let set = app.library.products.get_mut(&PRODUCTS[&pid].model).unwrap();
        set.copy_active("Game".into(), false);
        selected_bank(&mut app, pid, "Game", 2);
        app.arm_hybrid_choice(pid, "Game", keys(true, false), true)?;
        let file = dir.path().join("desktop.json");
        let initial = std::fs::read(&file)?;
        std::fs::write(&file, b"{}")?;
        app.user_stop_keyboard_blocks();
        assert!(app.hybrid_startup_remembered(pid, "Game"));
        std::fs::write(&file, initial)?;
        selected_bank(&mut app, pid, "Default", 1);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_some());
        selected_bank(&mut app, pid, "Game", 2);
        app.poll_hybrid_startup(&ctx);
        assert!(app.hybrid_desired().is_none());
        Ok(())
    }

    #[test]
    fn stopping_a_remembered_session_does_not_require_a_writable_desktop_file() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let pid = 0x02b4;
        let mut app = keyboard(pid);
        app.test_desktop(&dir);
        app.arm_hybrid_choice(
            pid,
            "Default",
            crate::game_input::blocking::hybrid::keys(true, false),
            true,
        )?;
        let file = dir.path().join("desktop.json");
        let initial = std::fs::read(&file)?;
        std::fs::write(&file, b"{}")?;
        app.user_stop_keyboard_blocks();
        assert!(app.hybrid_desired().is_none());
        assert!(app.hybrid_startup_remembered(pid, "Default"));
        assert!(app.game_keys.hybrid_startup_attempted.contains_key(&pid));
        assert_eq!(std::fs::read(&file)?, b"{}");
        std::fs::write(&file, initial)?;
        app.revoke_hybrid_startup(pid, "Default");
        assert!(app.hybrid_startups().next().is_none());
        Ok(())
    }

    #[test]
    fn remembered_shortcuts_follow_neither_a_mask_edit_nor_a_later_undo() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let pid = 0x02b4;
        let mut app = keyboard(pid);
        app.test_desktop(&dir);
        app.arm_hybrid_choice(
            pid,
            "Default",
            crate::game_input::blocking::hybrid::keys(true, false),
            true,
        )?;
        app.hybrid_choices_changed(0x02b3, "Default", false);
        assert!(app.hybrid_startup_remembered(pid, "Default"));
        app.hybrid_choices_changed(0x02b3, "Default", true);
        assert!(app.hybrid_startups().next().is_none());
        let mut next = keyboard(pid);
        next.test_desktop(&dir);
        assert!(next.hybrid_startups().next().is_none());
        Ok(())
    }

    #[test]
    fn remembered_hybrid_start_rejects_changed_scope() -> anyhow::Result<()> {
        let pid = 0x02b3;
        let dir = tempfile::tempdir()?;
        let mut first = keyboard(pid);
        first.test_desktop(&dir);
        first.arm_hybrid_choice(
            pid,
            "Default",
            crate::game_input::blocking::hybrid::keys(true, false),
            true,
        )?;
        first.stop_keyboard_blocks();
        for change in ["slot", "profile", "mask", "connection", "receiver"] {
            let route = if change == "receiver" { 0x02b4 } else { pid };
            let mut next = keyboard(route);
            next.test_desktop(&dir);
            next.hardware.inventory_current = true;
            match change {
                "slot" => {
                    next.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16]);
                }
                "profile" => {
                    let set = next
                        .library
                        .products
                        .get_mut(&PRODUCTS[&pid].model)
                        .unwrap();
                    set.copy_active("Copied".into(), false);
                }
                "mask" => {
                    let set = next
                        .library
                        .products
                        .get_mut(&PRODUCTS[&pid].model)
                        .unwrap();
                    set.preferences.get_mut("Default").unwrap().insert(
                        preference_key("Customize", gaming::TITLE, gaming::hybrid::ALT_TAB),
                        Preference::Toggle(false),
                    );
                }
                "connection" => {
                    next.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"other keyboard", 2));
                }
                _ => {}
            }
            next.poll_hybrid_startup(&Context::default());
            assert!(next.hybrid_desired().is_none(), "{change}");
            assert!(next.game_keys.hybrid.active_unit().is_none(), "{change}");
        }
        Ok(())
    }

    #[test]
    fn stale_profile_or_shortcut_warning_cannot_authorize_different_choices() {
        use crate::game_input::blocking::hybrid::keys;
        for pid in [0x02b3, 0x02b4] {
            let mut app = keyboard(pid);
            assert!(app.arm_hybrid(pid, "Old", keys(true, false)).is_err());
            assert!(app.arm_hybrid(pid, "Default", keys(false, false)).is_err());
            assert!(app.arm_hybrid(pid, "Default", keys(false, true)).is_err());
            assert!(app.arm_hybrid(pid, "Default", keys(true, true)).is_err());
            inactive(&mut app, pid);
        }
    }

    #[test]
    fn imported_or_copied_shortcut_choices_never_authorize_a_session() -> anyhow::Result<()> {
        for pid in [0x02b3, 0x02b4] {
            let mut app = keyboard(pid);
            let model = PRODUCTS[&pid].model;
            let portable = app.library.products[&model].clone();
            let other = if pid == 0x02b3 { 0x02b4 } else { 0x02b3 };
            inactive(&mut app, pid);
            start(&mut app, pid)?;
            let approval = app
                .hybrid_desired()
                .expect("activation for this exact route");
            assert!(approval.keys().tab && !approval.keys().close && !approval.keys().meta);
            assert!(app.keyboard_block_status().is_some());
            assert!(app.game_keys.hybrid.active_unit().is_none());
            // Rechecking an unchanged profile can retain this local gesture.
            app.review_changed_links();
            assert!(app.hybrid_opted_in(pid));
            assert!(!app.hybrid_opted_in(other));
            let mut imported = keyboard(pid);
            imported.library.products.insert(model, portable.clone());
            inactive(&mut imported, pid);
            let mut receiver = keyboard(other);
            receiver.library.products.insert(model, portable);
            assert!(start(&mut receiver, other).is_err());
            inactive(&mut receiver, other);
            let set = app.library.products.get_mut(&model).unwrap();
            set.copy_active("Copied".into(), false);
            assert!(gaming::hybrid::enabled_for(pid, &set.preferences["Copied"]));
            app.review_changed_links();
            inactive(&mut app, pid);
            assert!(!app.hybrid_exit_needs_check());
        }
        Ok(())
    }

    #[test]
    fn changing_an_approved_scope_requires_another_local_gesture() -> anyhow::Result<()> {
        let pid = 0x02b3;
        let model = PRODUCTS[&pid].model;
        for change in [
            "mask",
            "slot",
            "identity",
            "arrival",
            "receiver",
            "split",
            "power",
            "inventory",
            "disconnect",
            "release",
            "exit",
        ] {
            let mut app = keyboard(pid);
            start(&mut app, pid)?;
            assert!(app.hybrid_exit_needs_check());
            match change {
                "mask" => {
                    let prefs = app
                        .library
                        .products
                        .get_mut(&model)
                        .unwrap()
                        .preferences
                        .get_mut("Default")
                        .unwrap();
                    prefs.insert(
                        preference_key("Customize", gaming::TITLE, gaming::hybrid::ALT_F4),
                        Preference::Toggle(true),
                    );
                }
                "slot" => {
                    app.switching
                        .observe(pid, 2, Some(Slot::named(2, "Player")));
                }
                "identity" => {
                    app.switching
                        .observe(pid, 1, Some(Slot::named(1, "Default")));
                }
                "arrival" => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"keyboard", 2));
                }
                "receiver" => {
                    app.hardware.radios.insert(pid, 0x02b4);
                }
                "split" => {
                    app.set_desktop_access(DesktopAccess::Hidden)?;
                    app.game_keys.select_workspace();
                }
                "power" => {
                    app.hybrid_power_changed(true, 1);
                    app.hybrid_power_changed(false, 2);
                }
                "inventory" => app
                    .hardware
                    .discovered(Err("Temporary inventory failure".into())),
                "disconnect" => app.disconnect_hybrid(pid),
                "release" => app.game_keys.release_error = Some("Release failed".into()),
                "exit" => assert_eq!(app.hybrid_exit_ready(&Context::default()), Some(true)),
                _ => unreachable!(),
            }
            app.review_changed_links();
            assert!(!app.hybrid_opted_in(pid), "{change}");
            inactive(&mut app, pid);
        }
        Ok(())
    }

    #[test]
    fn a_single_resume_notification_cancels_an_approval_and_allows_a_fresh_start()
    -> anyhow::Result<()> {
        for pid in [0x02b3, 0x02b4] {
            let mut app = keyboard(pid);
            start(&mut app, pid)?;
            let stale = app.hybrid_desired().unwrap();
            app.hybrid_power_changed(false, 2);
            inactive(&mut app, pid);
            // Even an earlier queued copy cannot authorize current settings.
            app.game_keys.hybrid_approval = Some(stale);
            assert!(app.hybrid_desired().is_none());
            app.review_changed_links();
            inactive(&mut app, pid);
            start(&mut app, pid)?;
            app.hybrid_power_changed(false, 2);
            assert!(app.hybrid_desired().is_some());
            app.hybrid_power_changed(true, 3);
            assert!(start(&mut app, pid).is_err());
            app.hybrid_power_changed(false, 4);
            inactive(&mut app, pid);
        }
        Ok(())
    }

    #[test]
    fn failed_inventory_does_not_prove_hybrid_arrival_removed() {
        let mut app = App::workspace(&Context::default());
        let unit = Unit::new(0x02b3, b"keyboard", 1);
        app.hardware.connected.push(unit.pid);
        app.hardware.units.push(unit);
        app.hardware.arrivals.insert(unit.pid, unit);
        assert!(!app.hybrid_gone(unit));
        app.hardware
            .discovered(Err("Temporary inventory failure".into()));
        assert!(!app.hybrid_gone(unit));
        app.hardware.discovered(Ok(vec![]));
        app.hardware.arrivals.clear();
        app.hardware.units.clear();
        assert!(app.hybrid_gone(unit));
    }

    #[test]
    fn confirmed_physical_off_allows_fresh_on_after_ordered_restoration() {
        let now = Instant::now();
        let transition = HybridTransition::settle(now, false);
        let later = now + Duration::from_millis(600);
        assert_eq!(transition.advance(now, Some((now, true))), Some(transition));
        assert_eq!(transition.advance(later, Some((later, true))), None);
        assert_eq!(transition.advance(later, Some((later, false))), None);
    }

    #[test]
    fn explicit_off_timeout_unlocks_native_but_not_hybrid() {
        let now = Instant::now();
        let transition = HybridTransition::settle(now, true);
        let later = now + Duration::from_millis(600);
        assert!(transition.blocks_controls());
        assert_eq!(
            transition.advance(later, Some((later, true))),
            Some(transition)
        );
        assert_eq!(transition.advance(later, Some((later, false))), None);
        let timeout = now + Duration::from_secs(5);
        let awaiting = transition.advance(timeout, None).unwrap();
        assert!(!awaiting.blocks_controls());
        assert!(matches!(
            awaiting.advance(timeout, Some((timeout, true))),
            Some(HybridTransition::AwaitFresh {
                require_off: true,
                ..
            })
        ));
        assert_eq!(awaiting.advance(timeout, Some((timeout, false))), None);
        let unavailable = awaiting
            .advance(timeout + Duration::from_secs(5), None)
            .unwrap();
        assert!(matches!(
            unavailable,
            HybridTransition::ReadUnavailable {
                require_off: true,
                ..
            }
        ));
        assert!(!unavailable.blocks_controls());
        assert!(
            unavailable
                .advance(
                    timeout + Duration::from_secs(5),
                    Some((timeout + Duration::from_secs(5), true))
                )
                .is_some()
        );
        assert_eq!(
            unavailable.advance(
                timeout + Duration::from_secs(5),
                Some((timeout + Duration::from_secs(5), false))
            ),
            None
        );
    }

    #[test]
    fn repeated_on_readback_cannot_extend_the_read_deadline() {
        let now = Instant::now();
        let stamp = now + Duration::from_millis(100);
        let waiting = HybridTransition::await_fresh(now, true);
        let observed = waiting.advance(stamp, Some((stamp, true))).unwrap();
        let deadline = stamp + Duration::from_secs(4);
        assert_eq!(
            observed,
            HybridTransition::AwaitFresh {
                after: now,
                unavailable_at: deadline,
                require_off: true,
            }
        );
        // Same timestamp, even though the UI has repainted many more times.
        let later = stamp + Duration::from_secs(3);
        assert_eq!(observed.advance(later, Some((stamp, true))), Some(observed));
        let unavailable = observed.advance(deadline, Some((stamp, true))).unwrap();
        assert!(matches!(
            unavailable,
            HybridTransition::ReadUnavailable {
                require_off: true,
                ..
            }
        ));
        assert_eq!(
            unavailable.advance(deadline, Some((stamp, false))),
            Some(unavailable)
        );
        assert_eq!(unavailable.advance(deadline, Some((deadline, false))), None);
    }

    #[test]
    fn unknown_restoration_cannot_be_cleared_by_an_led_sample() {
        let now = Instant::now();
        let failed = HybridTransition::RestoreFailed;
        assert_eq!(failed.advance(now, Some((now, false))), Some(failed));
        assert!(failed.blocks_controls());
        let acknowledgement = HybridTransition::AwaitAck {
            request: None,
            require_off: true,
        };
        assert_eq!(
            acknowledgement.advance(now, Some((now, false))),
            Some(acknowledgement)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_input::quick::Quick;

    #[test]
    fn native_snap_tap_needs_the_same_profile_and_physical_connection() {
        use crate::{catalog::units::Unit, model::Slot};
        let pid = 0x02d4;
        let unit = Unit::new(pid, b"keyboard", 1);
        let slot = Slot {
            id: 1,
            label: "Player".into(),
            identity: Some([1; 16]),
        };
        let mut app = App::workspace(&Context::default());
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        let current = |app: &App| app.native_tap_current(unit, &slot, "Default");
        assert!(current(&app));
        app.switching.observe(pid, 1, Some(slot.clone()));
        assert!(current(&app));
        app.switching.observe(pid, 1, None);
        assert!(!current(&app));
        app.switching.observe(
            pid,
            1,
            Some(Slot {
                identity: Some([2; 16]),
                ..slot.clone()
            }),
        );
        assert!(!current(&app));
        app.switching.observe(pid, 1, Some(slot.clone()));
        assert!(!app.native_tap_current(unit, &slot, "Copied"));
        app.hardware.radios.insert(pid, 0x02d2);
        assert!(!current(&app));
        app.hardware.radios.remove(&pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"keyboard", 2));
        assert!(!current(&app));
        app.hardware.arrivals.insert(pid, unit);
        assert!(current(&app));
        app.exit_after_io = true;
        assert!(!current(&app));
    }

    #[test]
    fn tartarus_grid_warning_is_visible_before_both_travel_tests() -> anyhow::Result<()> {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        for pid in [0x0244, 0x02cf] {
            let p = &PRODUCTS[&pid];
            app.hardware.connected = vec![pid];
            Quick::Movement.set(p, app.library.products.entry(pid).or_default(), true)?;
            for &language in Language::ALL {
                language.activate();
                configure_fonts(&ctx);
                let warning = tr(KEYPAD_TRAVEL_WARNING);
                assert_eq!(
                    warning == KEYPAD_TRAVEL_WARNING,
                    language == Language::English
                );
                for controller in [false, true] {
                    // The real controller tester sits in a card beside its
                    // preview. Keep 192 points of content after the padding.
                    let width = if controller { 240. } else { 460. };
                    let output = offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1240.))),
                            ..Default::default()
                        },
                        |ui| {
                            if controller {
                                card(ui, |ui| app.controller_test(ui, p))
                            } else {
                                app.key_session_card(ui, p)
                            }
                        },
                    );
                    let texts = output
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            Shape::Text(t) => Some(t),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    let find = |label: &str| {
                        texts
                            .iter()
                            .find(|t| t.galley.text() == label)
                            .map(|t| t.visual_bounding_rect())
                    };
                    let alert = find(warning);
                    assert_eq!(
                        alert.is_some(),
                        pid == 0x0244,
                        "{pid:04X} {language:?} controller={controller}"
                    );
                    if let Some(rect) = alert {
                        assert!(
                            rect.left() >= 0. && rect.right() <= width,
                            "{language:?} {rect:?}"
                        );
                        if controller {
                            let button = find(tr("Start test")).expect("missing controller test");
                            assert!(rect.bottom() < button.top());
                        }
                    }
                }
            }
        }
        Language::English.activate();
        assert!(app.game_keys.armed.is_none() && app.game_keys.tester.is_none());
        assert!(app.pending.is_none() && app.playback.is_empty());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_support_only_suggests_usable_tartarus_key_links() -> anyhow::Result<()> {
        let mut app = App::workspace(&Context::default());
        let report = "Keypad, wheel and thumbstick\nNo compatible filter found. This remap needs an installed Razer filter. UnSynapsed Controls is not available for download.";
        let suggested = |app: &App, pid| app.windows_input_report(pid, report.into()) != report;
        for pid in [0x022b, 0x0244, 0x02eb, 0x0113, 0x0053, 0x02d7] {
            app.hardware.connected = vec![pid];
            app.library.products.entry(pid).or_default();
            assert!(!suggested(&app, pid));
            for key in [
                "KEY_1",
                "KEY_CAPS_LOCK",
                "KEY_LEFT_SHIFT",
                "KEY_LEFT_ALT",
                "KEY_UP_ARROW",
                "ScrollButton",
                "ScrollDown",
            ] {
                let set = app.library.products.get_mut(&pid).unwrap();
                let keys = &mut set.entries.get_mut(&set.selected).unwrap()[0];
                keys.clear();
                keys.insert(
                    key.into(),
                    crate::product::Assignment {
                        binding: Binding::new(ActionKind::Shortcut),
                        name: None,
                    },
                );
                assert_eq!(
                    suggested(&app, pid),
                    matches!(pid, 0x022b | 0x0244) && key == "KEY_1",
                    "{pid:04X} {key}"
                );
            }
        }
        let pid = 0x0244;
        app.hardware.connected = vec![pid];
        let set = app.library.products.get_mut(&pid).unwrap();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "KEY_1".into(),
            crate::product::Assignment {
                binding: Binding::new(ActionKind::Shortcut),
                name: None,
            },
        );
        // A skipped wheel need not hide an ordinary key. Travel, in contrast,
        // requires a separate session and cannot be approved as a key link.
        assert!(suggested(&app, pid));
        app.hardware.connected.push(pid);
        assert!(!suggested(&app, pid));
        app.hardware.connected.clear();
        assert!(!suggested(&app, pid));
        app.hardware.connected.push(pid);
        Quick::Movement.set(
            &PRODUCTS[&pid],
            app.library.products.get_mut(&pid).unwrap(),
            true,
        )?;
        assert!(!suggested(&app, pid));
        assert!(app.game_links().is_empty() && app.game_keys.linked.is_empty());
        assert!(app.pending.is_none() && app.playback.is_empty());
        Ok(())
    }
}
