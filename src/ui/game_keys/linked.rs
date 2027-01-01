//! Exact-program links for local profiles. Remember only the reviewed
//! mapping digest. Rebuild the actions from the library before activation.
use super::super::games::device_name;
use super::*;
use crate::{
    game_keys::assignments,
    games::{Game, LocalKeys},
    product::Profiles,
};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeSet;
mod shortcut;
pub(super) use shortcut::Active;

#[derive(Clone, Copy)]
enum Scope {
    Linked,
    LinkedDpi,
    Shortcut,
}

fn profile_names(game: &Game) -> String {
    game.local_inputs()
        .map(|k| k.profile.as_str())
        .collect::<Vec<_>>()
        .join(" + ")
}

// A link may start on a different profile from the one open in the editor.
// Retain the numbering of its bank (at most eight maps) so Next and Hold
// have the same destinations as manual playback. The compiler follows only
// reachable switches when constructing the actions and approval.
fn playback_profiles(model: u16, profile: &str, set: &Profiles) -> Result<Profiles> {
    use crate::{bindings::ActionKind, product::keymaps};
    let layers = set
        .entries
        .get(profile)
        .context("Choose a local input profile")?;
    let mut selected = Profiles {
        selected: profile.into(),
        entries: Default::default(),
        ..Profiles::default()
    };
    let mut include = |name: &str| {
        selected
            .entries
            .insert(name.into(), set.entries[name].clone());
        if let Some(prefs) = set.preferences.get(name) {
            selected.preferences.insert(name.into(), prefs.clone());
        }
        if let Some(values) = set.settings.get(name) {
            selected.settings.insert(name.into(), values.clone());
        }
    };
    if keymaps::desktop(model)
        && layers[0]
            .values()
            .any(|a| a.binding.kind == ActionKind::LocalKeymap)
        && let Some(member) = keymaps::member(set, profile)
    {
        for name in keymaps::members(set, &member.bank)?.values() {
            include(name);
        }
    } else {
        include(profile);
    }
    Ok(selected)
}

fn plan(
    p: &Product,
    profile: &str,
    set: &Profiles,
    macros: &[crate::bindings::Sequence],
    sources: assignments::Sources<'_>,
    scope: Scope,
    dpi: Option<(u16, [u16; 2])>,
) -> Result<Config> {
    let selected = playback_profiles(p.model, profile, set)?;
    let mut c = match scope {
        Scope::Linked | Scope::LinkedDpi => Config::linked(p, &selected, macros, sources)?,
        Scope::Shortcut => Config::shortcut(p, &selected, macros, sources)?,
    };
    c.live_dpi = dpi;
    ensure!(
        c.travel.is_none(),
        "Test analogue assignments on the device page"
    );
    Ok(c)
}

pub(in crate::ui) fn follow(game: &mut Game, model: u16, old: &str, new: Option<&str>) {
    let target = crate::studio::Output::model(model);
    if game
        .profile_lighting
        .get(&target)
        .is_some_and(|name| name == old)
    {
        if let Some(new) = new {
            game.profile_lighting.insert(target, new.to_owned());
        } else {
            game.profile_lighting.remove(&target);
        }
    }
    let update = |mut link: LocalKeys| {
        if link.model == model && link.profile == old {
            link.profile = new?.into();
        }
        Some(link)
    };
    let keyboards = game
        .keyboard
        .take()
        .into_iter()
        .chain(std::mem::take(&mut game.additional_keyboards));
    game.set_keyboards(keyboards.filter_map(update));
    game.mouse = game.mouse.take().and_then(update);
    if game.mouse.is_none() {
        game.local_dpi = false;
    }
}

impl App {
    pub(in crate::ui) fn linkable_keys(&self, mouse: bool) -> Vec<LocalKeys> {
        let mut result = Vec::new();
        if mouse {
            result.extend(
                self.library
                    .profiles
                    .iter()
                    .filter(|p| p.target == Target::Mouse)
                    .map(|p| LocalKeys {
                        model: WIRED,
                        profile: p.name.clone(),
                    }),
            );
        }
        for (&model, set) in &self.library.products {
            let Some(editor) = crate::catalog::Product::catalog_editor(model) else {
                continue;
            };
            // A receiver or Bluetooth connection can have a different pair
            // backend than USB. The final plan still rejects ambiguous units.
            let p = self
                .hardware
                .connected
                .iter()
                .filter_map(|pid| PRODUCTS.get(pid))
                .find(|p| p.model == model && !p.dedicated() && p.variant != "Shared")
                .unwrap_or(editor);
            for profile in set.entries.keys() {
                if assignments::linkable_profile(p, mouse, set, profile) {
                    result.push(LocalKeys {
                        model: editor.pid,
                        profile: profile.clone(),
                    });
                }
            }
        }
        result
    }
    fn dedicated_profile(&self, key: &LocalKeys) -> Option<&Profile> {
        self.linked_profile(Target::Mouse, &key.profile)
    }
    pub(in crate::ui) fn linked_profile(&self, target: Target, name: &str) -> Option<&Profile> {
        let mut candidates = self
            .library
            .profiles
            .iter()
            .filter(|p| p.target == target && p.name == name);
        let profile = candidates.next()?;
        candidates.next().is_none().then_some(profile)
    }
    // Opening the device reads settings but defers both layers of button
    // reports. A link can be reviewed or restored before Customize ever opens.
    fn needs_linked_button_scan(&self, game: &Game) -> bool {
        game.mouse.as_ref().is_some_and(|k| k.model == WIRED)
            && self.ready()
            && !self.desk.scanned
            && self.confirmation.is_none()
            && !self.pair.busy()
            && !self.writes.in_progress()
    }
    // A background inventory can find the receiver after the initial
    // connection attempt. Reopen only for a focused, approved mouse link.
    // A sleeping receiver may stay visible, so throttle these reads.
    fn linked_mouse_to_open(&self, game: &Game) -> Option<u16> {
        let key = game.mouse.as_ref()?;
        if self.online
            || key.model != WIRED
            || game.local_approval.is_none()
            || self.pending.is_some()
            || self.confirmation.is_some()
            || self.pair.busy()
            || self.writes.in_progress()
            || self.desk.assignment
            || self.dirty()
        {
            return None;
        }
        self.dedicated_profile(key)?;
        let route = self.hardware.editor_route()?;
        if self
            .game_keys
            .last_mouse_open
            .is_some_and(|(pid, last)| pid == route.id && last.elapsed() < Duration::from_secs(5))
        {
            return None;
        }
        Some(route.id)
    }
    pub(in crate::ui) fn linked_dpi(&self, key: &LocalKeys) -> Option<(u16, [u16; 2])> {
        use crate::catalog::sensitivity::{Action, Sensor, profile_dpi};
        let (pid, pair) = if key.model == WIRED {
            let profile = self.dedicated_profile(key)?;
            (self.pid, *profile.stages.get(profile.active)?)
        } else {
            let pid = self.hardware.profile_connection(key.model)?;
            let set = self.library.products.get(&key.model)?;
            (pid, profile_dpi(set, &key.profile, pid)?)
        };
        let sensor = Sensor::new(pid)?;
        (sensor.model == key.model && sensor.accepts(Action::Clutch(pair))).then_some((pid, pair))
    }
    fn input_plan(&self, key: &LocalKeys, mouse: bool, scope: Scope) -> Result<(u16, Config)> {
        let dpi =
            if matches!(scope, Scope::LinkedDpi) {
                Some(self.linked_dpi(key).context(
                    "Save a supported DPI for this connection or disable temporary DPI.",
                )?)
            } else {
                None
            };
        let (pid, config) = if key.model == WIRED {
            ensure!(
                mouse && self.online,
                "Wake the mouse and refresh the device list."
            );
            if self.snap.bindings.is_empty() {
                ensure!(
                    self.desk.scanned && self.pending.is_none(),
                    "Reading mouse button assignments…"
                );
                anyhow::bail!(
                    "No mouse button assignments were read. Wake the mouse and refresh the device list."
                );
            }
            let set = assignments::project_mouse(
                self.dedicated_profile(key)
                    .context("Choose another mouse profile")?,
            );
            let sources = assignments::Sources {
                plate: self.hardware.plates.get(&self.pid).copied(),
                live: Some((self.pid, &self.snap.bindings)),
            };
            (
                self.pid,
                plan(
                    &PRODUCTS[&WIRED],
                    &key.profile,
                    &set,
                    &self.library.macros,
                    sources,
                    scope,
                    dpi,
                )?,
            )
        } else {
            let model = crate::catalog::Product::catalog_model(key.model)
                .context("Choose another profile")?;
            let mut ready = self
                .hardware
                .connected
                .iter()
                .filter_map(|pid| PRODUCTS.get(pid))
                .filter(|p| p.model == model && !p.dedicated() && p.variant != "Shared");
            let p = ready.next().context(if mouse {
                "Connect the mouse first"
            } else {
                "Connect the keyboard first"
            })?;
            ensure!(ready.next().is_none(), "Keep one connection to this device");
            let set = self
                .library
                .products
                .get(&model)
                .context("Choose another profile")?;
            ensure!(
                assignments::linkable_profile(p, mouse, set, &key.profile),
                "Choose a matching device profile"
            );
            let sources = assignments::Sources {
                plate: self.hardware.plates.get(&p.pid).copied(),
                live: None,
            };
            (
                p.pid,
                plan(
                    p,
                    &key.profile,
                    set,
                    &self.library.macros,
                    sources,
                    scope,
                    dpi,
                )?,
            )
        };
        ensure!(
            config.empty() || self.playback.get(&pid).is_none_or(|s| s.automatic()),
            "Stop the other input session first"
        );
        if let Some(label) = self.conflicting_shortcut(&config) {
            anyhow::bail!("Disable the global shortcut {label} first")
        }
        Ok((pid, config))
    }
    // A Windows filter checks whether the physical device can be isolated.
    // A program link can sometimes use the same profile's ordinary keys.
    // Check the real plan once on request, without opening or approving a link.
    #[cfg(windows)]
    pub(in crate::ui) fn windows_input_report(&self, pid: u16, report: String) -> String {
        if let Some(p) = PRODUCTS.get(&pid)
            && p.family == "Keypad"
            && crate::catalog::onboard::keypad::supported(pid)
            && self.linked_permitted()
            && !self.local_links_paused()
            && !self.hardware.radios.contains_key(&pid)
            && let Some(set) = self.library.products.get(&p.model)
            && let Ok((connection, config)) = self.input_plan(
                &LocalKeys {
                    model: p.model,
                    profile: set.selected.clone(),
                },
                false,
                Scope::Linked,
            )
            && connection == pid
            && !config.assigned().is_empty()
        {
            return format!(
                "{report}\n\nLinked Games → Local profiles can remap ordinary keys without a device filter. Review this profile first. These mappings affect all keyboards while the linked app has focus. Some games ignore software input."
            );
        }
        report
    }
    fn reviewed_input(&self, key: &LocalKeys, mouse: bool, scope: Scope) -> Result<(u16, Config)> {
        let (pid, mut config) = self.input_plan(key, mouse, scope)?;
        let (connection, paired) = if key.model == WIRED {
            let route = crate::routes::route(pid);
            (route.pid, route.paired())
        } else {
            (pid, None)
        };
        let receiver = self.hardware.radios.get(&connection).copied();
        let port = receiver.unwrap_or(connection);
        let changed = "The selected device changed. Refresh the device list.";
        let arrival = self
            .hardware
            .arrivals
            .get(&port)
            .copied()
            .filter(|u| u.pid == port && self.devices.current.is_none_or(|(unit, _)| unit == *u))
            .context(changed)?;
        let child = match paired.or(receiver.map(|_| connection)) {
            Some(id) => Some((
                id,
                self.hardware.receiver_slots.get(&port).context(changed)?,
            )),
            None => None,
        };
        config.bind_input(pid, arrival, child)?;
        Ok((pid, config))
    }
    pub(in crate::ui) fn linked_plan(&self, game: &Game) -> Result<(u16, Config)> {
        // A profile with no independent source (e.g. a keyboard shortcut
        // chord) must not hide a usable mouse. Still require a complete read
        // of each device and review the exact combined plan before playback.
        let mut merged: Option<(u16, Config)> = None;
        let mut models = BTreeSet::new();
        for (key, mouse) in game
            .keyboard_inputs()
            .map(|k| (k, false))
            .chain(game.mouse.iter().map(|k| (k, true)))
        {
            ensure!(
                models.insert(key.device_model()),
                "Choose one input profile per device."
            );
            let (pid, next) = self
                .reviewed_input(
                    key,
                    mouse,
                    if mouse && game.local_dpi {
                        Scope::LinkedDpi
                    } else {
                        Scope::Linked
                    },
                )
                .map_err(|e| anyhow::anyhow!("{} · {e:#}", device_name(key.model)))?;
            merged = Some(if let Some((first, current)) = merged {
                let owner = if current.empty() { pid } else { first };
                let combined = if mouse {
                    current.with_mouse(next)
                } else {
                    current.with_keyboard(next)
                };
                (
                    owner,
                    combined.map_err(|e| anyhow::anyhow!("{} · {e:#}", device_name(key.model)))?,
                )
            } else {
                (pid, next)
            });
        }
        let (pid, config) = merged.context("Choose an input profile first")?;
        if config.empty() {
            if let Some((model, message)) = config.skipped_by_device().next() {
                anyhow::bail!("{} · {message}", device_name(model));
            }
            anyhow::bail!("Save a supported button, key or gaming rule first.");
        }
        #[cfg(target_os = "linux")]
        if crate::game_input::device_scoped() {
            config.wayland_inputs()?;
        }
        Ok((pid, config))
    }
    /// Reserve the linked devices while the foreground plan is being read.
    /// Once reviewed, only the inputs it actually uses own their device.
    pub(in crate::ui) fn linked_claims(&self, key: &str, game: &Game, pid: u16) -> bool {
        if self.local_links_paused()
            || !self
                .games
                .focus
                .as_deref()
                .is_some_and(|path| game.matches_focus(key, path))
        {
            return false;
        }
        self.game_keys
            .linked
            .iter()
            .find(|s| s.game == key)
            .map_or_else(
                || {
                    // A stored approval can no longer reserve desktop
                    // mappings once the plan has failed review or startup.
                    self.game_keys.access == DesktopAccess::Selected
                        && game.local_approval.is_some()
                        && self.game_keys.failed_link.as_deref() != Some(key)
                        && self
                            .game_keys
                            .retry_link
                            .as_ref()
                            .is_none_or(|(id, _)| id != key)
                },
                |s| self.owns_link(s) && (s.pid == pid || s.config.includes(pid)),
            )
    }
    fn armed_key_link(&self, s: &Session, focused: bool) -> bool {
        let Some(g) = self.game_links().get(&s.game).filter(|g| {
            !g.removed && g.local_inputs().next().is_some() && g.program.as_ref() == Some(&s.path)
        }) else {
            return false;
        };
        // Retained access can never rely on temporary consent. Before
        // reactivating a paused filter, require the saved review as well.
        if focused
            && !s.active()
            && s.config.needs_filter()
            && matches!(self.game_keys.access, DesktopAccess::Retained(_))
            && !s
                .config
                .approval(g)
                .is_ok_and(|v| Some(v) == g.local_approval)
        {
            return false;
        }
        // Recheck the exact reviewed actions before installing a filter.
        // Inactive links need no macro compilation or OS probes.
        !focused
            || self
                .linked_plan(g)
                .is_ok_and(|(pid, c)| pid == s.pid && s.config == c)
    }
    pub(in crate::ui) fn review_changed_links(&mut self) {
        self.recheck_local_source();
        #[cfg(windows)]
        self.review_hybrid_approval();
        self.game_keys.retry_link = None;
        self.game_keys.failed_link = None;
        if self.game_keys.linked.is_empty() {
            return;
        }
        self.retain_linked_inputs(|app, s| app.armed_key_link(s, true));
    }
    fn retain_linked_inputs(&mut self, keep: impl Fn(&Self, &Session) -> bool) {
        let mut sessions = std::mem::take(&mut self.game_keys.linked);
        sessions.retain_mut(|s| {
            if keep(self, s) {
                return true;
            }
            if let Err(e) = s.stop() {
                self.key_release_failed(format!("Local key playback stopped. {e:#}"));
            }
            false
        });
        self.game_keys.linked = sessions;
    }
    pub(super) fn linked_permitted(&self) -> bool {
        self.game_keys.armed.is_none()
            && self.game_keys.tester.is_none()
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.load_error.is_none()
            && self.welcome.is_none()
            && !self.closing
            && !self.exit_after_io
            && !self.hardware.inventory_failed()
            && !self.stopped
    }
    /// End every foreground listener before the window can exit or start
    /// an installer. A second check must not turn a failed release into
    /// success merely because the owner's handle was already consumed.
    pub(in crate::ui) fn stop_foreground_inputs_for_exit(&mut self) -> bool {
        self.stop_local_keys();
        self.end_pad_test();
        self.retain_linked_inputs(|_, _| false);
        self.game_keys.release_error.is_none()
    }
    // Start on the first matching focus, including a program that was already
    // open at startup. Do not install hooks or probe background executables.
    fn restore_focused_link(&mut self) -> Option<Session> {
        let Some((id, game)) = self.games.focus.as_deref().and_then(|path| {
            self.game_links().iter().find(|(id, game)| {
                game.local_approval.is_some()
                    && game.program.is_some()
                    && game.matches_focus(id, path)
            })
        }) else {
            self.game_keys.retry_link = None;
            self.game_keys.failed_link = None;
            return None;
        };
        let path = game.program.as_ref()?;
        if self.game_keys.failed_link.as_ref() == Some(id) {
            return None;
        }
        if let Some(pid) = self.linked_mouse_to_open(game) {
            self.game_keys.last_mouse_open = Some((pid, Instant::now()));
            self.send(Job::Open(pid));
            return None;
        }
        if self.needs_linked_button_scan(game) {
            self.auto_read_assignments();
            return None;
        }
        if self
            .game_keys
            .linked
            .iter()
            .any(|s| crate::programs::same_path(path, &s.path))
            || self
                .game_keys
                .retry_link
                .as_ref()
                .is_some_and(|(key, last)| key == id && last.elapsed() < Duration::from_secs(1))
        {
            return None;
        }
        let id = id.clone();
        let Ok((pid, config)) = self.linked_plan(game) else {
            // Hardware discovery and connection changes can lag behind focus.
            self.game_keys.retry_link = Some((id, Instant::now()));
            return None;
        };
        if !self.game_keys.access.permits(&config, true)
            || !config
                .approval(game)
                .is_ok_and(|v| Some(v) == game.local_approval)
        {
            self.game_keys.retry_link = Some((id, Instant::now()));
            return None;
        }
        match Session::new(
            pid,
            profile_names(game),
            id.clone(),
            path.clone(),
            config,
            &self.worker,
        ) {
            Ok(session) => {
                self.game_keys.retry_link = None;
                Some(session)
            }
            Err(e) => {
                self.game_keys.failed_link = Some(id);
                self.info(format!("Could not restore local inputs. {e:#}"));
                None
            }
        }
    }
    pub(in crate::ui) fn disconnect_linked_inputs(&mut self, pid: u16) {
        self.shortcuts.forget_shortcut_input(pid);
        if self
            .game_keys
            .blocks
            .as_ref()
            .is_some_and(|session| session.pid == pid)
        {
            self.stop_keyboard_blocks();
        }
        // The next inventory may already contain a replacement with the same
        // PID. End the old session before checking any remembered link again.
        let belongs = |s: &Session| s.pid == pid || s.config.includes(pid);
        if self.game_keys.armed.as_ref().is_some_and(belongs) {
            self.stop_local_keys();
        }
        if self.game_keys.tester.as_ref().is_some_and(|t| t.pid == pid) {
            self.end_pad_test();
        }
        self.retain_linked_inputs(|_, s| !belongs(s));
    }
    fn release_linked_focus(&mut self) {
        if let Err(e) = Session::select_link(&mut self.game_keys.linked, None) {
            self.key_release_failed(format!("Local key playback stopped. {e:#}"));
        }
    }
    fn set_local_links_paused(&mut self, paused: bool) {
        if self.linked_inputs_paused() != paused && !self.pause_linked_inputs(paused) {
            return;
        }
        self.game_keys.failed_link = None;
        self.game_keys.release_error = None;
        self.release_linked_focus();
    }
    fn select_owned_link(&self, sessions: &mut [Session]) -> Result<Option<usize>> {
        let focus = self.games.focus.as_deref().filter(|path| {
            sessions
                .iter()
                .find(|s| crate::programs::same_path(path, &s.path))
                .is_some_and(|s| self.owns_link(s))
        });
        Session::select_link(sessions, focus)
    }
    pub(super) fn poll_linked_keys(&mut self, ctx: &Context) {
        if self.games.focus.is_none() {
            self.game_keys.retry_link = None;
        }
        if self.game_keys.failed_link.as_ref().is_some_and(|id| {
            !self.games.focus.as_deref().is_some_and(|path| {
                self.game_links()
                    .get(id)
                    .is_some_and(|g| g.matches_focus(id, path))
            })
        }) {
            self.game_keys.failed_link = None;
        }
        if self.local_links_paused() {
            self.release_linked_focus();
            return;
        }
        let enabled = self.linked_permitted();
        if self.game_keys.linked.is_empty() && (self.games.focus.is_none() || !enabled) {
            return;
        }
        let delay = Duration::from_millis(120);
        ctx.request_repaint_after(delay);
        if enabled && self.game_keys.check.is_some_and(|t| t.elapsed() < delay) {
            return;
        }
        self.game_keys.check = Some(Instant::now());
        let mut sessions = std::mem::take(&mut self.game_keys.linked);
        let selection = self.select_owned_link(&mut sessions);
        self.game_keys.linked = sessions;
        let mut active = match selection {
            Ok(active) => active,
            Err(e) => {
                self.key_release_failed(format!("Local key playback stopped. {e:#}"));
                return;
            }
        };
        // Don't open a linked mouse or prepare the next plan until all old
        // input guards have confirmed release.
        if enabled && let Some(session) = self.restore_focused_link() {
            active = Some(self.game_keys.linked.len());
            self.game_keys.linked.push(session);
        }
        let sessions = std::mem::take(&mut self.game_keys.linked);
        for (i, mut s) in sessions.into_iter().enumerate() {
            let focused = active == Some(i);
            if !enabled
                || self.game_keys.release_error.is_some()
                || !self.armed_key_link(&s, focused)
            {
                if let Err(e) = s.stop() {
                    self.key_release_failed(format!("Local key playback stopped. {e:#}"));
                }
                continue;
            }
            // Give a reviewed foreground link exclusive use of its devices.
            // Default device assignments resume once the program loses focus.
            if focused {
                let conflicts = self
                    .playback
                    .iter()
                    .filter_map(|(&pid, session)| {
                        (session.automatic() && (pid == s.pid || s.config.includes(pid)))
                            .then_some(pid)
                    })
                    .collect::<Vec<_>>();
                if !conflicts.into_iter().all(|pid| self.stop_playback(pid)) {
                    self.game_keys.failed_link = Some(s.game.clone());
                    continue;
                }
            }
            let gaming = focused && self.input_gaming_active(&s.config);
            if focused && let Err(e) = s.poll(gaming) {
                self.game_keys.failed_link = Some(s.game.clone());
                if let Err(release) = s.stop() {
                    self.key_release_failed(format!("Local key playback stopped. {release:#}"));
                }
                self.key_session_failed(e);
            } else {
                if focused
                    && let Some(request) = s.local_buttons()
                    && self.submit(Job::LiveButtons(request)).is_err()
                {
                    self.worker_stopped();
                    return;
                }
                if focused && let Some((pid, _)) = s.config.live_dpi {
                    let expected = if self.online && pid == self.pid {
                        Some(self.snap.slot)
                    } else {
                        self.active_catalog_slot(pid)
                    };
                    if let Some(mut request) = s.local_sensitivity(expected) {
                        request.expected_key = if self.online && pid == self.pid {
                            self.snap.active_key()
                        } else {
                            self.switching.identities.get(&pid).cloned()
                        };
                        if self.submit(Job::Sensitivity(request)).is_err() {
                            self.worker_stopped();
                            return;
                        }
                    }
                }
                self.game_keys.linked.push(s);
            }
        }
        if self.game_keys.release_error.is_some() {
            self.release_linked_focus();
        }
    }
    fn disable_input_link(&mut self, id: &str) {
        if self
            .game_links()
            .get(id)
            .is_some_and(|g| g.local_approval.is_some())
            && !self.save_input_approvals(&[(id.into(), None)])
        {
            return;
        }
        self.retain_linked_inputs(|_, s| s.game != id);
        self.game_keys.retry_link = None;
        self.game_keys.failed_link = None;
    }
    pub(super) fn linked_key_status(&mut self, ui: &mut Ui) {
        let mut paused = self.local_links_paused();
        if !self.profile_games_active()
            && (paused
                || !self.game_keys.linked.is_empty()
                || self
                    .game_links()
                    .values()
                    .any(|g| g.local_approval.is_some()))
            && ui
                .checkbox(&mut paused, tr("Pause local profile switching"))
                .changed()
        {
            self.set_local_links_paused(paused);
            paused = self.local_links_paused();
        }
        if let Some(message) = &self.game_keys.release_error {
            ui.colored_label(ui.visuals().warn_fg_color, notice(message));
        }
        let mut drop = None;
        for (i, s) in self.game_keys.linked.iter().enumerate() {
            let game = self.game_links().get(&s.game);
            if game.is_some_and(|g| !self.show_game_link(&s.game, g)) {
                continue;
            }
            let title = game.map_or(s.game.as_str(), |g| g.title(&s.game));
            let saved = game.is_some_and(|g| g.local_approval.is_some());
            ui.push_id(("active-keys", i), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        if paused { SOFT } else { GREEN },
                        format!(
                            "{} · {} · {} · {}",
                            title,
                            s.profile,
                            if saved {
                                tr("Automatic")
                            } else {
                                tr("This session")
                            },
                            if paused {
                                tr("Paused")
                            } else if s.active() && s.waiting_gaming() {
                                tr("Snap Tap waiting for Gaming Mode")
                            } else if s.active() {
                                tr("On")
                            } else {
                                tr("Waiting for focus")
                            }
                        ),
                    );
                    if command(ui, if saved { tr("Disable") } else { tr("Stop") }).clicked() {
                        drop = Some(s.game.clone());
                    }
                });
            });
        }
        if let Some(id) = drop {
            self.disable_input_link(&id);
        }
    }
    pub(in crate::ui) fn input_link_status(&self, id: &str, game: &Game) -> &'static str {
        if game.removed || self.local_links_paused() {
            return tr("Paused");
        }
        if !self.profile_games_current() || self.game_keys.failed_link.as_deref() == Some(id) {
            return tr("Unavailable");
        }
        if let Some(s) = self.game_keys.linked.iter().find(|s| s.game == id) {
            return if s.active() {
                tr("On")
            } else {
                tr("Waiting for focus")
            };
        }
        if let Some(prior) = game.local_approval
            && game.local_inputs().next().is_some()
            && self
                .linked_plan(game)
                .is_ok_and(|(_, plan)| plan.approval(game).ok() == Some(prior))
        {
            return tr("Automatic");
        }
        tr("Review")
    }
    pub(in crate::ui) fn linked_key_panel_at(&mut self, ui: &mut Ui, left: f32, width: f32) {
        if !self.linked_permitted() || !self.profile_games_current() {
            return;
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(left);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                self.linked_key_panel(ui);
            });
        });
    }

    fn linked_key_panel(&mut self, ui: &mut Ui) {
        if !self.linked_permitted() || !self.profile_games_current() {
            return;
        }
        self.linked_key_status(ui);
        let waiting: Vec<_> = self
            .game_links()
            .iter()
            .filter(|(id, g)| {
                !g.removed && g.local_inputs().next().is_some() && self.show_game_link(id, g)
            })
            .filter_map(|(id, g)| {
                Some((
                    id.clone(),
                    g.title(id).to_owned(),
                    g.clone(),
                    g.program.clone()?,
                ))
            })
            .filter(|(_, _, _, path)| {
                !self
                    .game_keys
                    .linked
                    .iter()
                    .any(|s| crate::programs::same_path(&s.path, path))
            })
            .collect();
        if waiting.is_empty() {
            return;
        }
        if waiting
            .iter()
            .any(|(_, _, game, _)| self.needs_linked_button_scan(game))
        {
            self.auto_read_assignments();
        }
        let mut occupied = BTreeSet::new();
        card(ui, |ui| {
            CollapsingHeader::new(trf!("Local input profiles  ·  {0}", waiting.len()))
                .id_salt("review-inputs")
                .default_open(true)
                .show(ui, |ui| {
                    crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
                    caption(
                        ui,
                        tr("Mappings follow the focused program, including while UnSynapsed runs in the tray. Changed mappings and macros need a new review."),
                    );
                    ui.checkbox(&mut self.game_keys.session_only, tr("This session only"));
                    let remember = !self.game_keys.session_only;
                    let mut ready = Vec::new();
                    let mut enable_one = None;
                    for (id, title, game, path) in waiting {
                        if !occupied.insert(path.clone()) {
                            continue;
                        }
                        ui.push_id(("linked-input", &id), |ui| {
                            ui.separator();
                            ui.label(RichText::new(title).strong());
                            caption(ui, path.display().to_string());
                            for key in game.local_inputs() {
                                ui.label(format!(
                                    "{}   ·   {}",
                                    super::super::games::device_name(key.model),
                                    key.profile
                                ));
                            }
                            let (pid, c) = match self.linked_plan(&game) {
                                Ok(v) => v,
                                Err(e) => {
                                    caption(ui, notice(e.to_string()));
                                    if game.local_approval.is_some() && small(ui, tr("Disable automatic switching")).clicked() {
                                        self.disable_input_link(&id);
                                    }
                                    return;
                                }
                            };
                            #[cfg(target_os = "linux")]
                            self.game_keys.wayland.show(ui, &path, &c);
                            if let Some(approved) = game.local_approval {
                                let current = c.approval(&game).is_ok_and(|digest| digest == approved);
                                ui.horizontal_wrapped(|ui| {
                                    if current {
                                        if self.local_links_paused() {
                                            ui.colored_label(SOFT, tr("Automatic · Paused"));
                                        } else {
                                            ui.colored_label(GREEN, tr("Automatic · Waiting for focus"));
                                        }
                                    } else {
                                        ui.label(tr("Mappings changed. Review before enabling again."));
                                    }
                                    if small(ui, tr("Disable")).clicked() {
                                        self.disable_input_link(&id);
                                    }
                                });
                                if current { return; }
                            }
                            if c.needs_filter() {
                                caption(ui, notice(c.warning(game.mouse.is_some())));
                                #[cfg(target_os = "macos")]
                                crate::ui::desktop::mac_permissions::local_input(ui);
                                if c.legacy_macros().is_some() {
                                    caption(ui, tr(LEGACY_MACRO_HINT));
                                }
                                if game.mouse.is_some() {
                                    caption(ui, tr("Use standard device outputs. A button that already runs an onboard macro may have no separate key to intercept."));
                                }
                                caption(ui, tr("Games using raw input may ignore these mappings."));
                            }
                            if let Some(buttons) = &c.live_buttons {
                                ui.label(trf!("Temporary side buttons   {0}", buttons.key_count()));
                                caption(ui, tr("These buttons change directly on the mouse while this program has focus. UnSynapsed restores them when you switch away."));
                            }
                            if let Some((_, [x,y])) = c.live_dpi {
                                ui.label(trf!("Temporary DPI   {0} × {1}", x, y));
                            }
                            for (model, desc) in c.assigned_by_device() {
                                ui.label(format!("{} · {}", device_name(model), labels::assignment(desc)));
                            }
                            for pair in &c.pairs {
                                ui.label(trf!("Snap Tap   {0} + {1}", crate::bindings::key_name(pair[0]), crate::bindings::key_name(pair[1])));
                            }
                            #[cfg(any(windows,target_os="linux"))]
                            if let Some(desc) = c.blocked_labels() {
                                ui.label(trf!("Disabled    {0}", desc));
                            }
                            for (model, skip) in c.skipped_by_device() {
                                caption(ui, trf!("Skipped    {0} · {1}", device_name(model), labels::skipped(skip)));
                            }
                            if command(ui, if remember { tr("Enable automatically") } else { tr("Enable for this session") }).clicked() {
                                enable_one = Some(ready.len());
                            }
                            ready.push((pid, profile_names(&game), id.clone(), path, c));
                        });
                    }
                    let mode = if remember { tr("automatically") } else { tr("for this session") };
                    let all = ready.len() > 1 && command(ui, trf!("Enable all {0} available links {1}", ready.len(), mode)).clicked();
                    let mut sessions = Vec::new();
                    for (i, (pid, name, id, path, c)) in ready.into_iter().enumerate() {
                        if all || enable_one == Some(i) {
                            match Session::new(pid, name, id, path, c, &self.worker) {
                                Ok(s) => sessions.push(s),
                                Err(e) => {
                                    self.info(format!("Could not enable local inputs. {e:#}"));
                                    return;
                                }
                            }
                        }
                    }
                    if !sessions.is_empty() {
                        let approvals: Result<Vec<_>> = sessions.iter().map(|s| {
                            let game = self.game_links().get(&s.game).context("Link changed")?;
                            let approval = remember.then(|| s.config.approval(game)).transpose()?;
                            Ok((s.game.clone(), approval))
                        }).collect();
                        match approvals {
                            Ok(changes) if self.save_input_approvals(&changes) => {
                                self.game_keys.linked.extend(sessions);
                                self.game_keys.failed_link = None;
                            }
                            Ok(_) => (),
                            Err(e) => self.info(format!("Could not approve local inputs. {e:#}")),
                        }
                    }
                });
        });
    }
}

#[cfg(test)]
mod workflows;

#[cfg(test)]
mod tests {
    use super::*;

    fn arrivals(app: &mut App, pids: &[u16]) {
        use crate::catalog::units::Unit;
        for &pid in pids {
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, &pid.to_le_bytes(), 1));
        }
    }

    fn receiver(app: &mut App, pid: u16) -> Result<()> {
        arrivals(app, &[pid]);
        let mut dock = unsynapsed_engine::simulation::dock([2, 1, 0, 0xe8, 0, 255, 255]);
        dock.pid = pid;
        app.hardware
            .receiver_slots
            .insert(pid, crate::pairing::Inventory::read(&mut dock)?);
        Ok(())
    }

    fn idle_keyboard_session(app: &App) -> Result<Session> {
        let pid = 0x0203;
        let mut set = Profiles::default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "KEY_A".into(),
            crate::product::Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        // Build an idle keyboard session without probing a display server or
        // installing a filter. Simulate the reviewed pair after construction.
        let config = plan(
            &PRODUCTS[&pid],
            &set.selected,
            &set,
            &[],
            Default::default(),
            Scope::Linked,
            None,
        )?;
        let mut session = Session::new(
            pid,
            set.selected,
            "player.exe".into(),
            std::env::current_exe()?,
            config,
            &app.worker,
        )?;
        session.config.pairs.push([26, 22]);
        Ok(session)
    }

    #[test]
    fn exit_closes_all_manual_and_linked_sessions_and_keeps_failed_releases_visible() -> Result<()>
    {
        for failed in [false, true] {
            let mut app = App::workspace(&Context::default());
            let session = idle_keyboard_session(&app)?;
            let pid = session.pid;
            app.game_keys.armed = Some(session);
            for _ in 0..2 {
                let session = idle_keyboard_session(&app)?;
                app.game_keys.linked.push(session);
            }
            if failed {
                app.key_release_failed("Failed release".into());
            }
            app.exit_after_io = true;
            for _ in 0..2 {
                assert_eq!(app.stop_foreground_inputs_for_exit(), !failed);
                assert!(app.game_keys.armed.is_none() && app.game_keys.linked.is_empty());
                assert!(!app.foreground_inputs(pid));
                assert!(!app.linked_permitted());
                assert_eq!(app.local_links_paused(), failed);
            }
        }
        Ok(())
    }

    #[test]
    fn failed_key_release_stays_visible_and_blocks_automatic_links_until_resume() -> Result<()> {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let session = idle_keyboard_session(&app)?;
        let pid = session.pid;
        let path = session.path.clone();
        let game = Game {
            program: Some(path.clone()),
            local_approval: Some([1; 32]),
            ..Game::new_link()
        };
        app.games.focus = Some(path.clone());
        app.game_keys.linked.push(session);
        assert!(app.foreground_inputs(pid));
        assert!(app.linked_claims("player.exe", &game, pid));
        app.key_session_failed(anyhow::anyhow!("unavailable"));
        assert!(!app.local_links_paused());
        let message = "Local key playback stopped. key-up failed";
        app.key_session_failed(
            crate::game_input::ReleaseError(anyhow::anyhow!("key-up failed")).into(),
        );
        // Losing focus and overwriting a transient notice must not unpause
        // automatic links. No saved preferences should change on failure.
        app.info("Other message");
        for focus in [Some(path.clone()), None, Some(path)] {
            app.games.focus = focus;
            app.poll_linked_keys(&ctx);
            assert!(!app.foreground_inputs(pid));
            assert!(!app.linked_claims("player.exe", &game, pid));
            assert_eq!(app.game_keys.release_error.as_deref(), Some(message));
            assert!(!app.linked_inputs_paused());
            assert!(app.local_links_paused());
            assert_eq!(app.game_keys.linked.len(), 1);
        }
        app.set_local_links_paused(false);
        assert!(!app.local_links_paused());
        assert!(app.game_keys.release_error.is_none());
        assert!(app.foreground_inputs(pid));
        assert!(app.linked_claims("player.exe", &game, pid));
        Ok(())
    }

    #[test]
    fn manual_playback_ends_only_for_the_replaced_keyboard_even_if_its_pid_stays_present()
    -> Result<()> {
        use crate::catalog::units::Unit;
        let mut app = App::workspace(&Context::default());
        let session = idle_keyboard_session(&app)?;
        let pid = session.pid;
        let peer = 0x010d;
        app.game_keys.armed = Some(session);
        app.hardware.connected = vec![pid, peer];
        app.hardware.arrivals = [
            (pid, Unit::new(pid, b"keyboard", 1)),
            (peer, Unit::new(peer, b"second", 1)),
        ]
        .into();
        let mut scan = crate::worker::Inventory {
            usb: app.hardware.connected.clone(),
            arrivals: app.hardware.arrivals.clone(),
            ..Default::default()
        };
        for (replaced, port) in [(peer, b"second".as_slice()), (pid, b"keyboard".as_slice())] {
            scan.arrivals.insert(replaced, Unit::new(replaced, port, 2));
            let lost = app.hardware.lost_connections(&scan);
            assert_eq!(lost, [replaced]);
            for old in lost {
                app.disconnect_catalog(old);
            }
            app.hardware.refresh(Ok(scan.clone()), false);
            assert!(app.hardware.connected.contains(&pid));
            assert_eq!(app.game_keys.armed.is_some(), replaced == peer);
        }
        Ok(())
    }

    #[test]
    fn game_can_review_a_pair_from_a_keyboard_without_a_keymap() -> Result<()> {
        use crate::game_keys::{self, Pairs};
        use crate::product::{Preference, preference_key};
        let mut app = App::workspace(&Context::default());
        // Several legacy keyboards, including 010D, now have a layout.
        // Exercise a route that still needs an enabled pair for discovery.
        let p = PRODUCTS
            .values()
            .find(|p| game_keys::section(p).is_some() && !assignments::linkable(p, false))
            .expect("software pair route without a programmable layout");
        app.hardware.connected = vec![p.pid];
        arrivals(&mut app, &[p.pid]);
        let name = "Player";
        let model = p.model;
        let set = app.library.products.entry(model).or_default();
        set.copy_active(name.into(), false);
        let tab = game_keys::section(p).unwrap();
        let field = preference_key(tab, game_keys::PANEL, "Enabled");
        let prefs = set.preferences.entry(name.into()).or_default();
        prefs.insert(
            game_keys::field(tab),
            Preference::KeyPairs(Pairs(vec![[26, 22]])),
        );
        assert!(app.linkable_keys(false).is_empty());
        app.library
            .products
            .get_mut(&model)
            .unwrap()
            .preferences
            .get_mut(name)
            .unwrap()
            .insert(field, Preference::Toggle(true));
        let options = app.linkable_keys(false);
        assert_eq!(options.len(), 1);
        assert_eq!(options[0].profile, name);
        assert!(app.linkable_keys(true).is_empty());
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("player.exe");
        std::fs::write(&path, [])?;
        let game = Game {
            program: Some(path),
            keyboard: options.into_iter().next(),
            ..Game::new_link()
        };
        let (pid, config) = app.linked_plan(&game)?;
        assert_eq!(pid, p.pid);
        assert_eq!(config.pairs, [[26, 22]]);
        config.approval(&game)?;
        app.hardware.connected.clear();
        assert!(app.linked_plan(&game).is_err());
        Ok(())
    }

    #[test]
    fn only_the_owner_can_restore_or_select_a_reviewed_desktop_mapping() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let path = dir.path().join("player.exe");
        std::fs::write(&path, [])?;
        let pid = 0x002a;
        app.hardware.connected = vec![pid];
        arrivals(&mut app, &[pid]);
        let set = app.library.products.entry(pid).or_default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "Button4".into(),
            crate::product::Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        let mut game = Game {
            program: Some(path.clone()),
            mouse: Some(LocalKeys {
                model: pid,
                profile: set.selected.clone(),
            }),
            ..Game::new_link()
        };
        let id = "player.exe";
        let (_, config) = app.linked_plan(&game)?;
        let approval = config.approval(&game)?;
        assert!(app.save_game_links([(id.to_string(), game.clone())].into()));
        assert!(app.save_input_approvals(&[(id.into(), Some(approval))]));
        game.local_approval = Some(approval);
        app.games.focus = Some(path);
        app.set_desktop_access(DesktopAccess::Hidden)?;
        assert!(app.restore_focused_link().is_none());
        assert!(app.game_keys.linked.is_empty());
        assert!(!app.linked_claims(id, &game, pid));
        app.set_desktop_access(DesktopAccess::Retained(Default::default()))?;
        let session = app.restore_focused_link().expect("approved desktop link");
        app.game_keys.linked.push(session);
        assert_eq!(app.game_keys.linked.len(), 1);
        assert!(app.linked_claims(id, &game, pid));
        let selected = |app: &mut App| {
            let mut sessions = std::mem::take(&mut app.game_keys.linked);
            let selection = app.select_owned_link(&mut sessions);
            app.game_keys.linked = sessions;
            selection
        };
        assert_eq!(selected(&mut app)?, Some(0));
        assert!(app.armed_key_link(&app.game_keys.linked[0], true));
        let mut outdated = approval;
        outdated[0] ^= 1;
        assert!(app.save_input_approvals(&[(id.into(), Some(outdated))]));
        assert!(!app.armed_key_link(&app.game_keys.linked[0], true));
        assert!(app.save_input_approvals(&[(id.into(), Some(approval))]));
        app.set_desktop_access(DesktopAccess::Hidden)?;
        assert_eq!(selected(&mut app)?, None);
        assert!(!app.foreground_inputs(pid));
        app.game_keys.select_workspace();
        assert_eq!(selected(&mut app)?, Some(0));
        app.set_desktop_access(DesktopAccess::Hidden)?;
        let set = app.library.products.get_mut(&pid).unwrap();
        let bank = &mut set.entries.get_mut(&set.selected).unwrap()[0];
        let assignment = bank.remove("Button4").unwrap();
        bank.insert("Button5".into(), assignment);
        app.review_changed_links();
        app.game_keys.select_workspace();
        assert!(app.restore_focused_link().is_none());
        assert!(app.game_keys.linked.is_empty());
        assert_eq!(app.game_links()[id].local_approval, Some(approval));
        Ok(())
    }
    #[test]
    fn classic_usb_profile_pair_needs_both_connections_and_review() -> Result<()> {
        use crate::{game_keys::pointer::Button, product::Assignment};
        let mut app = App::workspace(&Context::default());
        let (board, mouse, dock) = (0x021b, 0x002a, 0x0031);
        let mut link = |model, id: &str| {
            let set = app.library.products.entry(model).or_default();
            set.entries.get_mut(&set.selected).unwrap()[0].insert(
                id.into(),
                Assignment {
                    binding: Binding::new(ActionKind::Disabled),
                    name: None,
                },
            );
            LocalKeys {
                model,
                profile: set.selected.clone(),
            }
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("player.exe");
        std::fs::write(&path, [])?;
        let mut game = Game {
            program: Some(path.clone()),
            keyboard: Some(link(board, "KEY_A")),
            mouse: Some(link(mouse, "Button4")),
            ..Game::new_link()
        };
        app.hardware.connected = vec![board, dock];
        assert!(app.linked_plan(&game).is_err());
        app.hardware.connected = vec![board, mouse, mouse];
        assert!(app.linked_plan(&game).is_err());
        app.hardware.connected = vec![board, mouse];
        arrivals(&mut app, &[board, mouse]);
        assert!(
            app.input_plan(game.mouse.as_ref().unwrap(), false, Scope::Linked)
                .is_err()
        );
        let (pid, cfg) = app.linked_plan(&game)?;
        assert_eq!(pid, board);
        assert!(cfg.uses(4) && cfg.uses(Button::Back as u8));
        assert!(cfg.needs_filter() && cfg.includes(board) && cfg.includes(mouse));
        assert!(cfg.live_buttons.is_none() && cfg.live_dpi.is_none());
        assert!(game.local_approval.is_none() && !app.needs_linked_button_scan(&game));
        app.games.focus = Some(path);
        assert!(!app.linked_claims("player.exe", &game, mouse));
        game.local_approval = Some(cfg.approval(&game)?);
        assert!(app.linked_claims("player.exe", &game, mouse));
        app.games.focus = None;
        assert!(!app.linked_claims("player.exe", &game, mouse));
        game.local_dpi = true;
        assert!(app.linked_plan(&game).is_err());
        Ok(())
    }

    #[test]
    fn mixed_link_reviews_the_six_button_plate_even_when_keyboard_has_only_chords() -> Result<()> {
        use crate::product::Assignment;
        let mut app = App::workspace(&Context::default());
        let mouse = 0xa7;
        let keyboard = 0x28d;
        app.hardware.connected = vec![keyboard, mouse];
        arrivals(&mut app, &[keyboard, mouse]);
        app.hardware.plates.insert(mouse, 6);
        let key = |model| LocalKeys {
            model,
            profile: "Player".into(),
        };
        for model in [keyboard, mouse] {
            app.library
                .products
                .entry(model)
                .or_default()
                .copy_active("Player".into(), false);
        }
        let disabled = Assignment {
            binding: Binding::new(ActionKind::Disabled),
            name: None,
        };
        // Keyboard side key 1 normally sends Win+Print Screen. It is not
        // an independent key and is unrelated to either mouse switch.
        app.library
            .products
            .get_mut(&keyboard)
            .unwrap()
            .entries
            .get_mut("Player")
            .unwrap()[0]
            .insert("DKM_KB_SIDE1".into(), disabled.clone());
        let layer = &mut app
            .library
            .products
            .get_mut(&mouse)
            .unwrap()
            .entries
            .get_mut("Player")
            .unwrap()[0];
        for (id, value, mods) in [(2, 48, 0), (3, 97, 0), (4, 89, 0), (5, 47, 0), (6, 91, 4)] {
            layer.insert(
                format!("side-2-KEY_{id}"),
                Assignment {
                    binding: Binding {
                        value,
                        mods,
                        ..Binding::new(ActionKind::Shortcut)
                    },
                    name: None,
                },
            );
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("player.exe");
        std::fs::write(&path, [])?;
        let mut game = Game {
            program: Some(path.clone()),
            keyboard: Some(key(keyboard)),
            mouse: Some(key(mouse)),
            ..Game::new_link()
        };
        let (pid, c) = app.linked_plan(&game)?;
        assert_eq!(pid, mouse);
        assert!(!c.needs_filter() && c.includes(mouse) && !c.includes(keyboard));
        assert_eq!(c.live_buttons.as_ref().unwrap().key_count(), 5);
        let skipped: Vec<_> = c.skipped_by_device().collect();
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, keyboard);
        assert!(skipped[0].1.contains("Side button 1") && skipped[0].1.contains("shortcut"));
        let reviewed = c.approval(&game)?;
        game.local_approval = Some(reviewed);
        app.games.focus = Some(path.clone());
        assert!(app.linked_claims("player.exe", &game, mouse));
        app.game_keys.retry_link = Some(("player.exe".into(), Instant::now()));
        assert!(!app.linked_claims("player.exe", &game, mouse));
        app.game_keys.retry_link = None;
        app.game_keys.failed_link = Some("player.exe".into());
        assert!(!app.linked_claims("player.exe", &game, mouse));
        app.game_keys.failed_link = None;
        app.game_keys.linked.push(Session::new(
            pid,
            profile_names(&game),
            "player.exe".into(),
            path,
            c,
            &app.worker,
        )?);
        assert!(app.linked_claims("player.exe", &game, mouse));
        assert!(!app.linked_claims("player.exe", &game, keyboard));
        app.set_desktop_access(DesktopAccess::Hidden)?;
        assert!(app.foreground_inputs(mouse));
        assert!(app.linked_claims("player.exe", &game, mouse));
        app.game_keys.select_workspace();
        app.disconnect_linked_inputs(keyboard);
        assert_eq!(app.game_keys.linked.len(), 1);
        app.disconnect_linked_inputs(mouse);
        assert!(app.game_keys.linked.is_empty());
        app.games.focus = None;
        game.while_focused = false;
        assert!(!app.linked_claims("player.exe", &game, mouse));
        app.library
            .products
            .get_mut(&mouse)
            .unwrap()
            .entries
            .get_mut("Player")
            .unwrap()[0]
            .insert("side-2-KEY_1".into(), disabled.clone());
        let (_, c) = app.linked_plan(&game)?;
        assert_eq!(c.live_buttons.as_ref().unwrap().key_count(), 6);
        assert_ne!(c.approval(&game)?, reviewed);
        app.hardware.plates.insert(mouse, 12);
        assert!(app.linked_plan(&game).is_err());
        app.library
            .products
            .get_mut(&keyboard)
            .unwrap()
            .entries
            .get_mut("Player")
            .unwrap()[0]
            .insert("KEY_A".into(), disabled);
        let (pid, c) = app.linked_plan(&game)?;
        assert_eq!(pid, keyboard);
        assert!(c.uses(4) && c.includes(keyboard) && !c.includes(mouse));
        assert!(c.live_buttons.is_none());
        app.hardware.connected.retain(|&id| id != mouse);
        assert!(app.linked_plan(&game).is_err());
        Ok(())
    }
    #[test]
    fn imported_mouse_link_reads_buttons_without_opening_customize_or_saving_a_slot() -> Result<()>
    {
        let mut app = App::workspace(&Context::default());
        app.hardware.refresh(
            Ok(crate::worker::Inventory {
                usb: vec![crate::pairing::DOCK_PRO],
                radios: [(DONGLE, crate::pairing::DOCK_PRO)].into(),
                plates: [(DONGLE, 12)].into(),
                ..Default::default()
            }),
            true,
        );
        receiver(&mut app, crate::pairing::DOCK_PRO)?;
        let route = app.hardware.editor_route().unwrap();
        assert_eq!(route.id, DONGLE);
        app.connect_editor(
            route.id,
            Snapshot::default(),
            crate::synapse::profiles::fixtures::imported_mouse(),
        );
        let choices = app.linkable_keys(true);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].profile, "First");
        let mut game = Game {
            program: Some(std::env::temp_dir().join("app.exe")),
            mouse: Some(choices[0].clone()),
            ..Game::new_link()
        };
        assert!(game.valid("app.exe"));
        assert!(app.needs_linked_button_scan(&game));
        assert!(app.linked_plan(&game).is_err());
        // A missing source must not result in approval of a DPI-only subset.
        game.local_dpi = true;
        assert!(app.linked_plan(&game).is_err());
        // A one-button refresh before the initial scan is still partial.
        app.snap.bindings.insert(
            64,
            Binding {
                value: 30,
                ..Binding::new(ActionKind::Shortcut)
            }
            .encode()?,
        );
        assert!(app.needs_linked_button_scan(&game));
        app.desk.scanned = true;
        assert!(!app.needs_linked_button_scan(&game));
        assert!(app.linked_plan(&game).is_err());
        let mut scan = app.snap.clone();
        scan.bindings.insert(
            65,
            Binding {
                value: 31,
                ..Binding::new(ActionKind::Shortcut)
            }
            .encode()?,
        );
        app.refresh_settings(scan, crate::worker::KeyRead::Scanned(Default::default()));
        let (pid, config) = app.linked_plan(&game)?;
        assert_eq!(pid, DONGLE);
        assert_eq!(config.live_dpi, Some((DONGLE, [1800, 1900])));
        assert!(config.uses(31));
        assert!(config.approval(&game).is_ok());
        assert!(game.devices.is_empty());
        assert!(app.stored_choices().is_empty());
        app.disconnect_mouse();
        assert_eq!(app.linked_mouse_to_open(&game), None);
        game.local_approval = Some(config.approval(&game)?);
        assert_eq!(app.linked_mouse_to_open(&game), Some(DONGLE));
        app.game_keys.last_mouse_open = Some((DONGLE, Instant::now()));
        assert_eq!(app.linked_mouse_to_open(&game), None);
        app.game_keys.last_mouse_open = None;
        app.desk.assignment = true;
        assert_eq!(app.linked_mouse_to_open(&game), None);
        Ok(())
    }
    #[test]
    fn dedicated_mouse_can_follow_more_applications_than_slots_without_selecting_or_storing()
    -> Result<()> {
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.pid = DOCK;
        receiver(&mut app, DOCK)?;
        app.snap.slot = 1;
        app.snap.bindings.insert(
            3,
            Binding {
                value: 3,
                ..Binding::new(ActionKind::Mouse)
            }
            .encode()?,
        );
        let mut games = crate::games::Games::new();
        for i in 1..=12 {
            let name = format!("Profile {i}");
            let mut profile = Profile {
                name: name.clone(),
                stages: vec![[800 + i * 100; 2]],
                active: 0,
                ..Default::default()
            };
            profile.maps.insert(
                3,
                Binding {
                    value: 4 + i,
                    ..Binding::new(ActionKind::Shortcut)
                },
            );
            app.library.profiles.push(profile);
            let program = format!("app{i}.exe");
            games.insert(
                program.clone(),
                Game {
                    program: Some(std::env::temp_dir().join(program)),
                    mouse: Some(LocalKeys {
                        model: WIRED,
                        profile: name,
                    }),
                    local_dpi: true,
                    ..Game::new_link()
                },
            );
        }
        let before = app.library.clone();
        let all: Vec<_> = games.keys().cloned().collect();
        let mut previous = None;
        for i in [1, 12, 3, 1, 0] {
            let window = std::env::temp_dir().join(format!("app{i}.exe"));
            let active = crate::games::effective(&games, &all, Some(&window));
            if i == 0 {
                assert!(active.is_empty());
                continue;
            }
            assert_eq!(active.len(), 1);
            let g = &games[&active[0]];
            assert!(g.devices.is_empty());
            let (pid, c) = app.linked_plan(g)?;
            assert_eq!(pid, DOCK);
            assert_eq!(c.live_dpi, Some((DOCK, [800 + i * 100; 2])));
            assert!(c.uses(crate::game_keys::pointer::Button::Middle as u8));
            let mut changed = c.clone();
            changed.live_dpi = Some((DOCK, [1500, 1800]));
            assert_ne!(c.approval(g)?, changed.approval(g)?);
            assert_ne!(previous.as_ref(), Some(&c));
            previous = Some(c);
        }
        assert_eq!(before, app.library);
        assert!(app.stored_choices().is_empty());
        assert_eq!(app.snap.slot, 1);
        Ok(())
    }
    #[test]
    fn one_profile_can_be_played_without_changing_the_desktop_selection() -> Result<()> {
        let mut set = Profiles::default();
        let name = set.selected.clone();
        set.copy_active("Racing".into(), false);
        set.selected = name;
        set.entries.get_mut("Racing").unwrap()[0].insert(
            "KEY_A".into(),
            crate::product::Assignment {
                binding: Binding::new(ActionKind::Disabled),
                name: None,
            },
        );
        let p = &PRODUCTS[&0x203];
        assert!(
            plan(
                p,
                "Racing",
                &set,
                &[],
                Default::default(),
                Scope::Linked,
                None
            )?
            .uses(4)
        );
        assert!(
            plan(
                p,
                &set.selected,
                &set,
                &[],
                Default::default(),
                Scope::Linked,
                None
            )?
            .empty()
        );
        assert_ne!(set.selected, "Racing");
        Ok(())
    }
    #[test]
    fn renaming_or_deleting_one_keyboard_keeps_the_other_inputs() {
        let key = |model, name: &str| LocalKeys {
            model,
            profile: name.into(),
        };
        let mut game = Game {
            keyboard: Some(key(0x203, "Play")),
            additional_keyboards: vec![key(0x22b, "Play"), key(0x244, "Play")],
            mouse: Some(key(0x53, "Play")),
            local_dpi: true,
            ..Game::new_link()
        };
        follow(&mut game, 0x22b, "Play", Some("Pad"));
        follow(&mut game, 0x203, "Play", None);
        assert_eq!(game.keyboard, Some(key(0x22b, "Pad")));
        assert_eq!(game.additional_keyboards, [key(0x244, "Play")]);
        follow(&mut game, 0x244, "Play", None);
        assert!(game.additional_keyboards.is_empty());
        assert!(game.local_dpi);
        assert_eq!(game.mouse, Some(key(0x53, "Play")));
    }
    #[test]
    fn links_require_a_path_and_track_only_matching_renames() {
        let key = LocalKeys {
            model: 0x203,
            profile: "Racing".into(),
        };
        let mut g = Game {
            keyboard: Some(key.clone()),
            profile_lighting: [(
                crate::studio::Output::Product(key.model),
                key.profile.clone(),
            )]
            .into(),
            ..Default::default()
        };
        assert!(!g.valid("race"));
        g.program = Some(std::env::temp_dir().join("race"));
        assert!(g.valid("race"));
        assert!(g.linked());
        follow(&mut g, 0x209, "Racing", None);
        assert_eq!(g.keyboard, Some(key));
        follow(&mut g, 0x203, "Racing", Some("Driving"));
        assert_eq!(g.keyboard.as_ref().unwrap().profile, "Driving");
        assert_eq!(
            g.profile_lighting[&crate::studio::Output::Product(0x203)],
            "Driving"
        );
        follow(&mut g, 0x203, "Driving", None);
        assert!(!g.linked());
        g.profile_lighting
            .insert(crate::studio::Output::Dock, "Dock".into());
        follow(&mut g, DOCK, "Dock", None);
        assert!(!g.linked());
    }
}
