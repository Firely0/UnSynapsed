//! Opt in to foreground-only game rules for one profile and executable.
//! Linked Games can remember explicitly reviewed mappings. Device tests are temporary.
pub(super) mod labels;
mod linked;
use super::*;
use crate::{
    catalog::{PRODUCTS, Product},
    game_input::{Config, Session},
};
use std::time::{Duration, Instant};

pub(super) const LEGACY_MACRO_HINT: &str = "M1–M5 normally send F13–F17 during playback. Those keys on other keyboards may trigger the same actions. Some Fn shortcuts may change while the program has focus.";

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

#[derive(Default)]
pub(super) struct State {
    selected: Option<String>,
    armed: Option<Session>,
    linked: Vec<Session>,
    session_only: bool,
    retry_link: Option<(String, Instant)>,
    last_mouse_open: Option<(u16, Instant)>,
    failed_link: Option<String>,
    release_error: Option<String>,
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
    #[cfg(windows)]
    hybrid_power_blocked: bool,
    #[cfg(windows)]
    hybrid_power_generation: u64,
    #[cfg(windows)]
    hybrid_exit_prompt: bool,
    #[cfg(windows)]
    hybrid_exit_override: bool,
    pub(super) native_tap:
        std::collections::BTreeMap<u16, (String, crate::catalog::units::Unit, std::sync::Arc<()>)>,
}
impl App {
    pub(in crate::ui) fn foreground_inputs(&self, pid: u16) -> bool {
        self.game_keys
            .armed
            .iter()
            .chain(self.game_keys.linked.iter().filter(|s| {
                s.active()
                    || (!self.local_links_paused()
                        && self
                            .games
                            .focus
                            .as_deref()
                            .is_some_and(|p| crate::programs::same_path(p, &s.path)))
            }))
            .any(|s| s.pid == pid || s.config.includes(pid))
            || self.game_keys.tester.as_ref().is_some_and(|t| t.pid == pid)
    }
    fn stop_local_keys(&mut self) {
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
        self.info(message);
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
    fn applicable(&self, session: &Session) -> bool {
        if self.closing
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
            && Config::reviewed(product, set, &self.library.macros)
                .is_ok_and(|c| c == session.config)
    }
    /// A software-only selector follows the same policy as Gaming Mode.
    /// Where there is a native indicator, require a fresh worker read for
    /// the current physical device and slot instead of trusting the draft.
    fn input_gaming_active(&self, config: &Config) -> bool {
        use crate::catalog::{Value, gaming, onboard};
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
            let Some(unit) = self.hardware.arrival(pid) else {
                return false;
            };
            let slot = if onboard::spec(pid).is_some_and(|s| s.slots > 1) {
                let Some(slot) = self.active_catalog_slot(pid) else {
                    return false;
                };
                Some(slot)
            } else {
                None
            };
            return self.worker.gaming_active(pid, unit, slot);
        }
        let Some(mode) = config.local_gaming else {
            return false;
        };
        let game = match mode {
            Value::FullscreenOnly => {
                crate::foreground::polling_active().is_some_and(|(full, _)| full)
            }
            Value::GameOnly => self.games.game_open(),
            _ => false,
        };
        gaming::desired(mode, game) == Some(true)
    }
    /// Resolve the saved opt-in against the current physical arrival and
    /// active profile. Never authorize a preview or a pending profile switch.
    #[cfg(windows)]
    pub(super) fn hybrid_desired(
        &self,
    ) -> Option<(crate::catalog::gaming::hybrid::session::Scope, bool, bool)> {
        use crate::catalog::gaming::hybrid::test_connection;
        // The Windows shortcut hook is shared. Refuse ambiguous simultaneous
        // opt-ins rather than choosing a keyboard merely by its PID.
        let mut candidates = self
            .hardware
            .connected
            .iter()
            .copied()
            .filter(|pid| test_connection(*pid))
            .filter_map(|pid| self.hybrid_for_connection(pid));
        let result = candidates.next()?;
        candidates.next().is_none().then_some(result)
    }
    #[cfg(windows)]
    fn hybrid_for_connection(
        &self,
        pid: u16,
    ) -> Option<(crate::catalog::gaming::hybrid::session::Scope, bool, bool)> {
        use crate::catalog::gaming::hybrid::{self, session::Scope};
        if self.game_keys.hybrid_power_blocked
            || self.game_keys.hybrid_exit_prompt
            || self.game_keys.hybrid_exit_override
            || self.closing
            || self.stopped
            || self.switching_busy()
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.playback.contains_key(&pid)
            || !self.hardware.connected.contains(&pid)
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
        let prefs = set.preferences.get(&set.selected)?;
        if !hybrid::enabled_for(pid, prefs) {
            return None;
        }
        let (tab, close) = hybrid::shortcuts(prefs);
        Some((
            Scope {
                unit,
                profile: set.selected.clone(),
                slot,
            },
            tab,
            close,
        ))
    }
    #[cfg(windows)]
    pub(super) fn hybrid_opted_in(&self, pid: u16) -> bool {
        PRODUCTS
            .get(&pid)
            .and_then(|product| self.library.products.get(&product.model))
            .and_then(|set| set.preferences.get(&set.selected))
            .is_some_and(|prefs| crate::catalog::gaming::hybrid::enabled_for(pid, prefs))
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
            self.hybrid_desired().is_some_and(|(scope, _, _)| {
                scope.unit == unit
                    && self.game_keys.blocks.is_none()
                    && self.game_keys.hybrid.available()
                    && !self.game_keys.hybrid.owns_scope(&scope)
                    && self.hybrid_sample(unit).is_some_and(|(_, active)| active)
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
            self.hardware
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
    pub(super) fn hybrid_switch_waiting(&self, pid: u16) -> bool {
        #[cfg(windows)]
        {
            self.hardware.arrival(pid).is_some_and(|unit| {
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
            HybridTransition::RestoreFailed => Some("Verify native mode or reconnect the device."),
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

    #[cfg(windows)]
    pub(super) fn hybrid_power_changed(&mut self, blocked: bool, generation: u64) {
        let changed = self.game_keys.hybrid_power_generation != generation
            || self.game_keys.hybrid_power_blocked != blocked;
        self.game_keys.hybrid_power_generation = generation;
        self.game_keys.hybrid_power_blocked = blocked;
        if changed {
            self.game_keys.hybrid_poll = None;
            // Release the software hook first; the original worker-owned
            // lease handles restoration. Never wait for UI from the worker.
            self.stop_hybrid();
        }
    }

    #[cfg(windows)]
    pub(super) fn retire_hybrid_arrival(&mut self, unit: crate::catalog::units::Unit) {
        // Called only when the main inventory removed this exact split
        // arrival. Close input first; never restore to a replacement.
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
        // Inventory has already proved this old connection is gone or
        // replaced, even though the editor still contains its old arrival.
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
    pub(super) fn hybrid_exit_needs_check(&self) -> bool {
        #[cfg(windows)]
        {
            self.game_keys.hybrid.active_unit().is_some()
                || self.game_keys.hybrid.unresolved_unit().is_some()
                || self
                    .game_keys
                    .hybrid_transition
                    .iter()
                    .any(|(unit, state)| {
                        self.hybrid_present(*unit) && *state == HybridTransition::RestoreFailed
                    })
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    #[cfg(windows)]
    pub(super) fn hybrid_exit_ready(&mut self, ctx: &Context) -> bool {
        let restored = self.stop_hybrid();
        let unresolved = self.hybrid_exit_needs_check();
        if self.game_keys.hybrid_exit_override || restored && !unresolved {
            self.game_keys.hybrid_exit_prompt = false;
            return true;
        }
        self.game_keys.hybrid_exit_prompt = true;
        self.desk.message = None;
        ctx.request_repaint();
        false
    }

    #[cfg(windows)]
    pub(super) fn hybrid_exit_dialog(&mut self, ctx: &Context) {
        if !self.game_keys.hybrid_exit_prompt {
            return;
        }
        let mut exit = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("hybrid-exit-recovery")).show(ctx, |ui| {
            ui.set_width(420.);
            heading(ui, tr("Gaming Mode"));
            ui.label(tr(
                "Advanced Shortcut Control restoration unconfirmed. Reconnect the device.",
            ));
            ui.horizontal(|ui| {
                cancel = primary(ui, tr("Cancel"), true);
                exit = command(ui, tr("Exit")).clicked();
            });
        });
        if exit {
            self.game_keys.hybrid_exit_prompt = false;
            self.game_keys.hybrid_exit_override = true;
            self.finish_exit(ctx);
        } else if cancel || modal.should_close() {
            self.game_keys.hybrid_exit_prompt = false;
            self.game_keys.hybrid_exit_override = false;
        }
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
        if !self.stop_hybrid_for_connection(pid) {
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
        !self.hardware.scan_failed()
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
        if self.hybrid_gone(unit) {
            // The original arrival disappeared; do not issue restoration
            // writes to its replacement or claim the mode was restored.
            self.game_keys.hybrid.resolve_restoration(unit);
            self.game_keys.hybrid_transition.remove(&unit);
            self.game_keys.hybrid_retry.remove(&unit);
            return true;
        }
        match result {
            Ok(()) => {
                self.game_keys
                    .hybrid_transition
                    .insert(unit, HybridTransition::settle(Instant::now(), false));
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
            if !self.hybrid_opted_in(unit.pid) {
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
        let desired = self
            .hybrid_desired()
            .filter(|_| self.game_keys.blocks.is_none());
        let Some((scope, _, _)) = desired.as_ref() else {
            self.stop_hybrid();
            return;
        };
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
                || !self.hybrid_sample(unit).is_some_and(|(_, active)| active))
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
        match self.game_keys.hybrid.reconcile(&host, desired) {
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
        native.retain(|&pid, (profile, unit, _)| {
            !self.closing
                && !self.stopped
                && self.hardware.arrival(pid) == Some(*unit)
                && self.hardware.connected.contains(&pid)
                && !self.catalog_inactive(pid, false)
                && PRODUCTS
                    .get(&pid)
                    .and_then(|p| self.library.products.get(&p.model))
                    .map_or(profile.as_str() == "Default", |set| {
                        set.selected.as_str() == profile.as_str()
                    })
        });
        self.game_keys.native_tap = native;
        if !self.game_keys.native_tap.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        self.poll_keyboard_blocks(ctx);
        self.poll_pad_test(ctx);
        self.poll_linked_keys(ctx);
        let Some(s) = self.game_keys.armed.as_ref() else {
            return;
        };
        if !self.applicable(s) {
            self.stop_local_keys();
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
                self.key_release_failed(format!("Keyboard session ended. {e:#}"));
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
        let mouse = crate::game_keys::assignments::mouse(p);
        if self.game_keys.tester.is_some()
            || !(mouse || matches!(p.family, "Keyboard" | "Keypad" | "Laptop"))
        {
            return;
        }
        let set = self.library.products.get(&p.model);
        let config = match Config::reviewed(p, set, &self.library.macros) {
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
        let content = |ui: &mut Ui| {
            heading(
                ui,
                if mouse {
                    tr("Local button playback")
                } else {
                    tr("Local key playback")
                },
            );
            if !self.game_keys.linked.is_empty() || self.game_keys.release_error.is_some() {
                self.linked_key_status(ui);
                return;
            }
            if self.game_keys.armed.is_some() {
                self.game_key_status(ui);
                return;
            }
            if !config.assigned().is_empty() {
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
                caption(
                    ui,
                    if p.pid == 0x244 {
                        tr(
                            "Testing temporarily reads keypad travel. Stop to restore the standard input mode.",
                        )
                    } else {
                        tr(
                            "Testing temporarily reads switch travel. Stop to return to onboard mode. Saved keys stay on the keyboard.",
                        )
                    },
                );
                let quiet = plan
                    .quiet_keys()
                    .map(crate::bindings::key_name)
                    .collect::<Vec<_>>();
                if !quiet.is_empty() {
                    ui.colored_label(Color32::from_rgb(243,185,76),tr("Keyboard Input Passthrough is off. This also mutes ordinary keys on other keyboards while the game has focus."));
                    ui.collapsing(trf!("Show {0} additional muted keys", quiet.len()), |ui| {
                        ui.label(quiet.join("   "));
                    });
                }
            }
            #[cfg(windows)]
            if let Some(labels) = config.blocked_labels() {
                ui.label(trf!("Disabled    {0}", labels));
            }
            caption(ui, notice(config.warning(mouse)));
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
                start = ui
                    .add_enabled(
                        selection(current).is_some() && self.game_keys.release_error.is_none(),
                        Button::new(if config.travel.is_some() {
                            tr("Test switches")
                        } else {
                            tr("Enable for this session")
                        }),
                    )
                    .clicked();
            });
            if let Some((id, _, path)) = selection(current) {
                caption(ui, path.display().to_string());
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
            self.info(format!("Controller test stopped. {e:#}"));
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
        if self.game_keys.tester.is_some() {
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
        caption(
            ui,
            tr(
                "Read key travel for 90 seconds in temporary software mode. No virtual controller is opened. Stop restores onboard mode.",
            ),
        );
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
mod hybrid_transition_tests {
    use super::*;

    #[test]
    fn failed_inventory_does_not_prove_hybrid_arrival_removed() {
        use crate::catalog::units::Unit;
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
