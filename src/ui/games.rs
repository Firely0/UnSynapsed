use super::file_browser::{Browser, Kind};
use super::*;
mod audio;
mod availability;
mod covers;
mod devices;
mod discovery;
pub(super) use devices::{Browse, Source, profile_linked};
mod gallery;
mod imported;
pub(super) use imported::ImportedLink;
mod inputs;
mod lighting;
mod scan;
mod slots;
use crate::{
    catalog::PRODUCTS,
    games::{Category, Game, Monitor},
    worker::profiles::{Overlay, Switched},
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
use switching::{Origin, Selection};

#[cfg(any(test, target_os = "linux"))]
fn wayland_hint(ui: &mut Ui) {
    caption(
        ui,
        tr(
            "On Wayland, choose While focused for Sway, Hyprland or niri. If the program can’t be identified, choose While running. GNOME and KDE need the optional UnSynapsed Focus helper for focus detection.",
        ),
    );
    caption(
        ui,
        tr("Get the focus helper in Settings > Devices > Wayland."),
    );
}

#[derive(Default)]
struct Draft {
    name: String,
    original: Option<String>,
    imported: Option<ImportedLink>,
    rule: Game,
    error: String,
    files: Browser,
    cover: covers::Draft,
    forget: bool,
    search: scan::Search,
    add_picker: bool,
    discovery_pick: Option<String>,
    package_pick: Option<(std::path::PathBuf, crate::games::installed::PackageApp)>,
    slots: slots::Directory,
    // A device-card unlink is a draft edit, reversible until Save.
    unlinked_devices: BTreeMap<u16, Game>,
}
fn output_model(target: crate::studio::Output) -> u16 {
    match target {
        crate::studio::Output::Mouse => WIRED,
        crate::studio::Output::Dock => DOCK,
        crate::studio::Output::Product(model) => model,
    }
}

/// Do not move a device to the lighting-only group just because its current
/// profile was removed from the unsaved draft.
fn non_lighting_link(rule: &Game, model: u16) -> bool {
    rule.uses_local_device(model)
        || rule.devices.contains_key(&model)
        || rule.audio.contains_key(&model)
}

fn lighting_link(rule: &Game, model: u16) -> bool {
    rule.profile_lighting
        .keys()
        .chain(rule.scenes.keys())
        .any(|&out| output_model(out) == model)
}

fn lighting_only(has_lighting: bool, has_other_controls: bool) -> bool {
    has_lighting && !has_other_controls
}

fn unlink_device_draft(rule: &mut Game, model: u16) {
    let keys = rule
        .keyboard_inputs()
        .filter(|k| k.device_model() != model)
        .cloned()
        .collect::<Vec<_>>();
    rule.set_keyboards(keys);
    if rule
        .mouse
        .as_ref()
        .is_some_and(|k| k.device_model() == model)
    {
        rule.mouse = None;
        rule.local_dpi = false;
    }
    rule.devices.remove(&model);
    rule.direct_slots.remove(&model);
    rule.scenes.retain(|&out, _| output_model(out) != model);
    rule.profile_lighting
        .retain(|&out, _| output_model(out) != model);
    rule.audio.remove(&model);
}

fn can_restore_device_draft(rule: &Game, previous: &Game, model: u16) -> bool {
    !gallery::linked_models(rule).contains(&model)
        && (previous
            .mouse
            .as_ref()
            .is_none_or(|k| k.device_model() != model)
            || rule.mouse.is_none())
}

fn restore_device_draft(rule: &mut Game, previous: &Game, model: u16) -> bool {
    if !can_restore_device_draft(rule, previous, model) {
        return false;
    }
    let mut keys = rule.keyboard_inputs().cloned().collect::<Vec<_>>();
    for (index, key) in previous.keyboard_inputs().enumerate() {
        if key.device_model() == model {
            keys.insert(index.min(keys.len()), key.clone());
        }
    }
    rule.set_keyboards(keys);
    if let Some(key) = previous
        .mouse
        .as_ref()
        .filter(|k| k.device_model() == model)
    {
        rule.mouse = Some(key.clone());
        rule.local_dpi = previous.local_dpi;
    }
    if let Some(slot) = previous.devices.get(&model) {
        rule.devices.insert(model, slot.clone());
        if previous.direct_slots.contains(&model) {
            rule.direct_slots.insert(model);
        }
    }
    for (&out, name) in &previous.scenes {
        if output_model(out) == model {
            rule.scenes.insert(out, name.clone());
        }
    }
    for (&out, name) in &previous.profile_lighting {
        if output_model(out) == model {
            rule.profile_lighting.insert(out, name.clone());
        }
    }
    if let Some(audio) = previous.audio.get(&model) {
        rule.audio.insert(model, audio.clone());
    }
    true
}

struct Held {
    pid: u16,
    original: Slot,
    selected: Slot,
    overlay: Option<Box<Overlay>>,
}
/// Keyboard Gaming Mode may hold a previously active Linked Games rule
/// without holding its profile, input, lighting or audio associations.
#[derive(Default)]
struct LinkedGaming {
    held: BTreeMap<String, LinkedGamingOwner>,
}

struct LinkedGamingOwner {
    program: Option<std::path::PathBuf>,
    pending: Option<Instant>,
}

impl LinkedGaming {
    fn update(
        &mut self,
        games: &crate::games::Games,
        active: &[String],
        running: &[String],
        return_on_focus_loss: bool,
        now: Instant,
    ) -> bool {
        if return_on_focus_loss {
            self.held.clear();
            return !active.is_empty();
        }
        self.held.retain(|key, owner| {
            if !games
                .get(key)
                .is_some_and(|game| !game.removed && game.program == owner.program)
            {
                return false;
            }
            if running.contains(key) {
                owner.pending = None;
                return true;
            }
            active.contains(key) || owner.pending.is_some_and(|deadline| now < deadline)
        });
        for key in active {
            if let Some(game) = games.get(key).filter(|game| !game.removed) {
                // Focus may be observed just before the asynchronous process
                // monitor sees the launch. Allow it to finish the first scan.
                self.held
                    .entry(key.clone())
                    .or_insert_with(|| LinkedGamingOwner {
                        program: game.program.clone(),
                        pending: (!running.contains(key)).then(|| now + Duration::from_secs(2)),
                    });
            }
        }
        !self.held.is_empty()
    }
}

#[derive(Default)]
pub(super) struct State {
    draft: Draft,
    monitor: Monitor,
    active: Vec<String>,
    focus_poll: Option<Instant>,
    #[cfg(target_os = "linux")]
    restore_after: Option<Instant>,
    pub(super) focus: Option<std::path::PathBuf>,
    audio_game: bool,
    gaming_game: bool,
    keyboard_active: bool,
    keyboard_links: LinkedGaming,
    #[cfg(windows)]
    keyboard_policy_revision: u64,
    presets: crate::catalog::game_audio::Request,
    mixes: crate::catalog::game_audio::Rules,
    covers: covers::Cache,
    discovery: discovery::State,
    availability: availability::State,
    view: gallery::View,
    gallery_loaded: bool,
    order: gallery::Order,
    profile: Option<devices::Filter>,
    device_browser: Option<devices::BrowserState>,
    // Exactly one opportunity per activation, even if a user subsequently changes
    // profile. A failed switch is never retried in a background loop.
    requested: BTreeMap<u16, (String, u16, Slot)>,
    held: BTreeMap<u16, Held>,
    // The return still needs its approval checks while the switch queue
    // drains. A later manual choice or disconnect revokes it.
    returning: BTreeMap<u16, Box<Overlay>>,
    overridden: BTreeMap<u16, BTreeSet<String>>,
}
impl State {
    #[cfg(target_os = "linux")]
    fn wayland_focus(
        &mut self,
        now: Instant,
        games: &crate::games::Games,
        sample: crate::games::wayland::LinkSample,
    ) -> Option<Duration> {
        // GNOME can report no window between two Wine applications, even
        // while both remain open. Do not switch through the desktop slot
        // or restart its lighting for that brief gap. A real next window
        // wins immediately. Neither input nor the focus badge is held.
        if sample.has_program || self.restore_after.is_some_and(|at| now >= at) {
            self.restore_after = None;
        } else if self.active.iter().any(|key| {
            games
                .get(key)
                .is_some_and(|g| g.while_focused && !g.removed)
        }) {
            self.restore_after
                .get_or_insert(now + Duration::from_millis(50));
        }
        self.focus = sample.input;
        self.active = sample.active;
        self.restore_after
            .map(|at| at.saturating_duration_since(now))
    }
    fn sample_focus(
        &mut self,
        ctx: &Context,
        games: &crate::games::Games,
        _wake: &crate::wake::Wake,
    ) -> Option<Duration> {
        let needed = games
            .values()
            .any(|g| !g.removed && (g.while_focused || g.local_inputs().next().is_some()));
        #[cfg(target_os = "linux")]
        if crate::foreground::LINUX_SESSION.wayland {
            self.focus_poll = needed.then(Instant::now);
            if needed {
                ctx.request_repaint_after(Duration::from_secs(1));
                let sample = crate::games::wayland::links(_wake, games, &self.monitor.running);
                return self.wayland_focus(Instant::now(), games, sample);
            }
            self.restore_after = None;
            self.focus = None;
            self.active = crate::games::effective(games, &self.monitor.running, None);
            return None;
        }
        if needed {
            let interval = Duration::from_millis(120);
            ctx.request_repaint_after(interval);
            if self.focus_poll.is_none_or(|t| t.elapsed() >= interval) {
                self.focus_poll = Some(Instant::now());
                self.focus = crate::foreground::target()
                    .and_then(|target| target.executable())
                    .filter(|path| {
                        games
                            .iter()
                            .any(|(key, game)| game.matches_focus(key, path))
                    });
            }
        } else {
            self.focus_poll = None;
            self.focus = None;
        }
        self.active = crate::games::effective(games, &self.monitor.running, self.focus.as_deref());
        None
    }
    // An output-only focus link can be active on Wayland without a
    // foreground input lease. Never use a display badge to authorize input.
    fn in_focus(&self, name: &str, game: &Game) -> bool {
        (game.while_focused && !game.removed && self.active.iter().any(|g| g == name))
            || self
                .focus
                .as_deref()
                .is_some_and(|path| game.matches_focus(name, path))
    }
    pub(super) fn still_requested(&mut self, selection: &Selection) -> bool {
        if let Origin::Game(game) = &selection.origin
            && !self.active.contains(game)
        {
            // Re-evaluate the model, including any held slot, after the queue drains.
            self.requested.remove(&selection.model);
            return false;
        }
        true
    }
    pub(super) fn game_open(&self) -> bool {
        !self.monitor.failed && !self.active.is_empty()
    }
    pub(super) fn keyboard_game_open(&self) -> bool {
        !self.monitor.failed && self.keyboard_active
    }
    pub(super) fn disconnected(&mut self, pid: u16) {
        // A replacement on the same route might reuse every slot number.
        self.held.retain(|_, h| h.pid != pid);
        self.returning.retain(|_, overlay| {
            if overlay.plan().pid == pid {
                overlay.revoke();
                return false;
            }
            true
        });
        self.draft.slots.disconnected(pid);
    }
    pub(super) fn pending_overlay(&self, model: u16) -> Option<&Overlay> {
        self.returning.get(&model).map(Box::as_ref)
    }
    pub(super) fn pending_overlays(&self) -> impl Iterator<Item = &Overlay> {
        self.returning.values().map(Box::as_ref)
    }
    pub(super) fn end_return(&mut self, model: u16) {
        if let Some(overlay) = self.returning.remove(&model) {
            overlay.revoke();
        }
    }
    pub(super) fn manual(&mut self, model: u16) {
        self.held.remove(&model);
        self.end_return(model);
        if !self.active.is_empty() {
            self.overridden
                .insert(model, self.active.iter().cloned().collect());
        }
    }
    pub(super) fn confirmed(&mut self, s: &Selection, r: &Switched) {
        if matches!(s.origin, Origin::Game(_)) {
            self.end_return(s.model);
            let earlier = self
                .held
                .remove(&s.model)
                .filter(|h| h.pid == s.pid && h.selected == r.previous);
            let (initial, overlay) = match earlier {
                Some(held) => (held.original, held.overlay),
                None => (r.previous.clone(), r.overlay.clone()),
            };
            // An unlinked original can return without a local name. Never
            // retain such a return, including its overlay, on a blank key.
            if !crate::catalog::onboard::can_reselect(s.pid, &initial) {
                if let Some(held) = overlay {
                    held.revoke();
                }
                return;
            }
            if initial != r.selected || overlay.is_some() {
                self.held.insert(
                    s.model,
                    Held {
                        pid: s.pid,
                        original: initial,
                        selected: r.selected.clone(),
                        overlay,
                    },
                );
            }
        }
    }
    fn overridden_slot(&self, model: u16, game: &str) -> bool {
        self.overridden
            .get(&model)
            .is_some_and(|v| v.contains(game))
    }
    fn transitions(
        &mut self,
        wanted: BTreeMap<u16, (String, Selection)>,
        choices: &[Selection],
    ) -> Vec<Selection> {
        let mut actions = Vec::new();
        self.overridden.retain(|_, games| {
            games.retain(|g| self.active.contains(g));
            !games.is_empty()
        });
        for model in self
            .requested
            .keys()
            .copied()
            .chain(self.held.keys().copied())
            .chain(wanted.keys().copied())
            .collect::<BTreeSet<_>>()
        {
            if let Some((game, target)) = wanted.get(&model) {
                if self.overridden_slot(model, game) {
                    // Older games may still be running behind a newer one.
                    // Do not let them undo a physical or manual switch.
                    if let Some(h) = self.held.remove(&model)
                        && let Some(previous) = choices.iter().find(|s| {
                            s.model == model
                                && s.pid == h.pid
                                && s.device_slot().matches(&h.original)
                        })
                    {
                        if let Some(overlay) = h.overlay {
                            self.returning.insert(model, overlay);
                        }
                        actions.push(Selection {
                            origin: Origin::Restore,
                            from: Some(h.selected),
                            slot: h.original,
                            ..previous.clone()
                        });
                    }
                    self.requested.remove(&model);
                    continue;
                }
                let wanted = (game.clone(), target.pid, target.slot.clone());
                if self.requested.get(&model) == Some(&wanted) {
                    continue;
                }
                self.requested.insert(model, wanted);
                let mut selection = target.clone();
                selection.origin = Origin::Game(game.clone());
                if let Some(held) = self.held.get(&model).filter(|h| h.pid == target.pid) {
                    selection.from = Some(held.selected.clone());
                }
                actions.push(selection);
            } else {
                self.requested.remove(&model);
                if let Some(h) = self.held.remove(&model) {
                    let Some(p) = choices.iter().find(|s| s.model == model && s.pid == h.pid)
                    else {
                        continue;
                    };
                    let name = choices
                        .iter()
                        .find(|s| {
                            s.model == model
                                && s.pid == h.pid
                                && s.device_slot().matches(&h.original)
                        })
                        .map(|s| s.name.clone())
                        .unwrap_or_default();
                    if let Some(overlay) = h.overlay {
                        self.returning.insert(model, overlay);
                    }
                    actions.push(Selection {
                        model,
                        pid: p.pid,
                        name,
                        slot: h.original,
                        from: Some(h.selected),
                        origin: Origin::Restore,
                    });
                }
            }
        }
        actions
    }
}
pub(super) fn device_name(model: u16) -> String {
    PRODUCTS.get(&model).map_or_else(
        || trf!("Device {0}", format_args!("{model:04X}")),
        |p| {
            if p.variant == "BLE" {
                format!("{} · {}", p.name, tr("Bluetooth Low Energy"))
            } else {
                p.name.to_string()
            }
        },
    )
}
impl App {
    /// A game using a headset, lighting scene or a different input device
    /// must not stop an unrelated mouse or keyboard resuming its profile.
    pub(super) fn game_owns_profile(&self, pid: u16) -> bool {
        #[cfg(target_os = "linux")]
        if self.games.restore_after.is_some()
            && self.games.held.values().any(|held| held.pid == pid)
        {
            return true;
        }
        if !self.games.game_open() {
            return false;
        }
        let model = if self.online && self.pid == pid {
            WIRED
        } else if let Some(p) = PRODUCTS.get(&pid) {
            p.model
        } else {
            return false;
        };
        let slots = std::cell::OnceCell::new();
        for key in &self.games.active {
            let Some(game) = self.game_links().get(key).filter(|g| !g.removed) else {
                continue;
            };
            if game.uses_local_device(model) && self.linked_claims(key, game, pid) {
                return true;
            }
            if game.devices.contains_key(&model) && !self.games.overridden_slot(model, key) {
                let (choices, readers) =
                    slots.get_or_init(|| (self.game_choices(), self.slot_readers()));
                if self
                    .game_slot(game, model, choices, readers)
                    .or_else(|| self.held_game_slot(key, game, model))
                    .is_some_and(|s| s.pid == pid)
                {
                    return true;
                }
            }
        }
        false
    }
    pub(super) fn stored_choices(&self) -> Vec<Selection> {
        // Commands bind to an explicit slot. The profile editor instead
        // follows a name, preferring its active copy when one is available.
        let mut v: Vec<_> = self
            .library
            .onboard
            .keys()
            .filter_map(|&id| self.mouse_slot_selection(id))
            .collect();
        for pid in self.hardware.connected_models() {
            let Some(p) = PRODUCTS.get(&pid).filter(|p| !p.dedicated()) else {
                continue;
            };
            if let Some(profiles) = self.library.products.get(&p.model) {
                for (&id, name) in &profiles.onboard {
                    if profiles.entries.contains_key(name)
                        && let Some(choice) = self.catalog_slot_selection(p, id)
                    {
                        v.push(choice);
                    }
                }
            }
        }
        v.sort_by_key(|s| (s.model, s.slot.id));
        v
    }
    pub(super) fn poll_games(&mut self, ctx: &Context) {
        if self.closing || self.stopped {
            return;
        }
        let gallery = matches!(self.page, Screen::Games | Screen::LinkedDevices);
        if (self.devices.current.is_none() || gallery || self.desk.games_open)
            && !unsynapsed_engine::TEST_SUPPORT
        {
            self.games
                .discovery
                .poll(ctx, gallery || self.desk.games_open);
            self.games.availability.poll(
                ctx,
                self.desk.game_links(),
                gallery || self.desk.games_open,
            );
        }
        if self.game_links().is_empty()
            && self.games.active.is_empty()
            && self.games.requested.is_empty()
            && self.games.held.is_empty()
            && self.games.focus_poll.is_none()
            && self.games.monitor.running.is_empty()
            && !self.games.audio_game
            && !self.games.gaming_game
            && !self.games.keyboard_active
            && self.games.presets.is_empty()
            && self.games.mixes.is_empty()
            && !self.studio.has_game_links()
        {
            return;
        }
        let return_on_focus_loss = self.gaming_return_on_focus_loss();
        #[cfg(windows)]
        {
            let (_, revision) = crate::foreground::gaming::focus_policy();
            if self.games.keyboard_policy_revision != revision {
                self.games.keyboard_policy_revision = revision;
                self.games.keyboard_links = LinkedGaming::default();
            }
        }
        let games = self.desk.game_links();
        self.games.monitor.poll(&self.wake, games);
        if let Some(delay) = self.games.monitor.interval() {
            ctx.request_repaint_after(delay);
        }
        if let Some(delay) = self.games.sample_focus(ctx, games, &self.wake) {
            ctx.request_repaint_after(delay);
            return;
        }
        if !self.games.monitor.failed {
            self.games.keyboard_active = self.games.keyboard_links.update(
                games,
                &self.games.active,
                &self.games.monitor.running,
                return_on_focus_loss,
                Instant::now(),
            );
        }
        if self.assignment_pending()
            || self.games.monitor.failed
            || self.macro_update_open()
            || self.switching_busy()
            || self.welcome.is_some()
            || self.recorder.is_some()
            || self.pending.is_some()
            || self.confirmation.is_some()
            || self.pair.busy()
            || self.desk.games_open
        {
            return;
        }
        self.update_game_audio();
        let playing = !self.games.active.is_empty();
        if self.games.audio_game != playing {
            if self.worker.submit(Job::AudioGames(playing)).is_err() {
                self.worker_stopped();
                return;
            }
            self.games.audio_game = playing;
        }
        if self.games.gaming_game != self.games.keyboard_active {
            if self
                .worker
                .submit(Job::GamingGames(self.games.keyboard_active))
                .is_err()
            {
                self.worker_stopped();
                return;
            }
            self.games.gaming_game = self.games.keyboard_active;
        }
        for s in self.next_game_slots() {
            self.request_switch(s);
        }
        self.linked_lighting(&self.games.active.clone());
    }

    pub(super) fn edit_game(&mut self, name: Option<String>) {
        let discovery_pick = name.as_ref().and_then(|key| {
            let rule = self.game_links().get(key)?;
            if rule.discovery_id.is_some() {
                return None;
            }
            self.games
                .discovery
                .matching_discovery(key, rule)
                .filter(|id| {
                    !self
                        .game_links()
                        .values()
                        .any(|other| other.discovery_id.as_ref() == Some(id))
                })
        });
        let mut rule = name
            .as_ref()
            .and_then(|n| self.game_links().get(n))
            .cloned()
            .unwrap_or_else(Game::new_link);
        if name.is_none() {
            rule.category = match self.games.view {
                gallery::View::Games => Some(Category::Game),
                gallery::View::Programs => Some(Category::Program),
                _ => None,
            };
        }
        self.games.draft = Draft {
            discovery_pick,
            rule,
            name: name
                .as_ref()
                .map(|n| {
                    self.game_links()
                        .get(n)
                        .map_or_else(|| n.clone(), |game| game.executable(n))
                })
                .unwrap_or_default(),
            original: name.filter(|n| self.game_links().contains_key(n)),
            ..Default::default()
        };
        self.desk.games_open = true;
    }
    pub(super) fn drop_games(&mut self, ctx: &Context, paths: Vec<std::path::PathBuf>) {
        if self.desk.games_open && self.games.draft.add_picker {
            if let [path] = paths.as_slice() {
                self.choose_picker_path(path.clone());
            } else {
                self.games.draft.error = "Choose an application".into();
            }
            return;
        }
        if self.desk.games_open {
            let d = &mut self.games.draft;
            if let Some(p) = paths.first() {
                d.files.close();
                d.search = Default::default();
                if Kind::Cover.accepts(p) {
                    d.cover.choose(ctx, p.clone());
                } else {
                    d.name = p.display().to_string();
                }
            }
            return;
        }
        if let [p] = paths.as_slice() {
            if Kind::Cover.accepts(p) {
                self.info("Choose a game, then drop its cover on the editor.");
                return;
            }
            let mut test = Game::default();
            let Ok(name) = test.target(&p.display().to_string()) else {
                self.info("Drop an application or use Add game to select a running program.");
                return;
            };
            let existing = self
                .game_links()
                .iter()
                .find(|(key, g)| {
                    g.filename(key).eq_ignore_ascii_case(&name)
                        && g.program.as_ref().is_none_or(|v| {
                            test.program
                                .as_ref()
                                .is_some_and(|p| crate::programs::same_path(p, v))
                        })
                })
                .map(|(key, _)| key.clone());
            self.edit_game(existing);
            self.games.draft.name = p.display().to_string();
            return;
        }
        let mut games = self.game_links().clone();
        let mut first = None;
        let mut skipped = 0;
        for p in paths {
            let mut rule = Game::new_link();
            let Ok(name) = rule.target(&p.display().to_string()) else {
                skipped += 1;
                continue;
            };
            let Ok(name) = rule.unique_key(&name, &games) else {
                skipped += 1;
                continue;
            };
            if games.len() >= 512 {
                skipped += 1;
                continue;
            }
            games.insert(name.clone(), rule);
            first.get_or_insert(name);
        }
        if first.is_some() && self.save_game_links(games) {
            self.edit_game(first);
        }
        if skipped != 0 {
            let message =
                format!("Skipped {skipped} files. Check for duplicates or invalid applications.");
            if self.desk.games_open {
                self.games.draft.error = message;
            } else {
                self.info(message);
            }
        }
    }
    pub(super) fn game_dialog(&mut self, ctx: &Context) {
        if self.games.draft.add_picker {
            self.add_game_dialog(ctx);
            return;
        }
        let choices = self.game_choices();
        let readers = self.slot_readers();
        let busy = self.pending.is_some()
            || self.stopped
            || self.closing
            || self.switching_busy()
            || self.pair.busy();
        let mut read_slots = None;
        let keyboard_profiles = self.linkable_keys(false);
        let mouse_profiles = self.linkable_keys(true);
        let sensitivities: Vec<_> = mouse_profiles
            .iter()
            .filter_map(|key| self.linked_dpi(key).map(|(_, pair)| (key, pair)))
            .collect();
        let lighting = lighting::choices(self, &self.games.draft.rule);
        let rule = &self.games.draft.rule;
        let input_error = if rule.local_inputs().nth(1).is_some() {
            self.linked_plan(rule).err()
        } else {
            None
        };
        let mut save = false;
        let mut remove = false;
        let mut forget = false;
        let mut close = false;
        let availability = self.games.availability.status(&self.games.draft.rule);
        let draft = &self.games.draft;
        let mut source_rule = draft.rule.clone();
        if let Some(id) = &draft.discovery_pick {
            source_rule.discovery_id = Some(id.clone());
        }
        let source = self
            .games
            .discovery
            .source_for(
                draft.original.as_deref().unwrap_or(&draft.name),
                &source_rule,
            )
            .cloned();
        let store = source.as_ref().map(|source| source.store);
        let connected: BTreeSet<_> = self
            .hardware
            .connected_models()
            .into_iter()
            .filter(|&pid| {
                !self.hardware.inventory_failed()
                    && PRODUCTS.get(&pid).is_some_and(|p| {
                        let model = if p.dedicated() && p.pid != DOCK {
                            WIRED
                        } else {
                            p.model
                        };
                        Source::capture(self, model, pid).confirmed()
                    })
            })
            .filter_map(|pid| PRODUCTS.get(&pid))
            .map(|p| {
                if p.dedicated() && p.pid != DOCK {
                    WIRED
                } else {
                    p.model
                }
            })
            .collect();
        let models: BTreeSet<_> = gallery::linked_models(rule)
            .into_iter()
            .chain(self.games.draft.unlinked_devices.keys().copied())
            .chain(
                keyboard_profiles
                    .iter()
                    .chain(&mouse_profiles)
                    .map(|k| k.device_model()),
            )
            .chain(choices.iter().map(|s| s.model))
            .chain(readers.keys().copied())
            .chain(lighting.iter().map(|c| output_model(c.target)))
            .chain(connected.iter().copied().filter(|&model| {
                crate::catalog::game_audio::Field::ALL
                    .into_iter()
                    .any(|f| f.available(model))
            }))
            .collect();
        let (lighting_models, profile_models): (Vec<_>, Vec<_>) =
            models.iter().copied().partition(|&model| {
                let undo = draft.unlinked_devices.get(&model);
                let has_other_controls = keyboard_profiles
                    .iter()
                    .chain(&mouse_profiles)
                    .any(|key| key.device_model() == model)
                    || readers.contains_key(&model)
                    || choices.iter().any(|choice| choice.model == model)
                    || crate::catalog::game_audio::Field::ALL
                        .into_iter()
                        .any(|field| field.available(model))
                    || non_lighting_link(rule, model)
                    || undo.is_some_and(|old| non_lighting_link(old, model));
                let has_lighting = lighting
                    .iter()
                    .any(|choice| output_model(choice.target) == model)
                    || lighting_link(rule, model)
                    || undo.is_some_and(|old| lighting_link(old, model));
                lighting_only(has_lighting, has_other_controls)
            });
        let previous_lighting_open = self.game_lighting_section_open();
        let mut lighting_open = previous_lighting_open;
        let artwork = &self.artwork;
        let library = &self.library;
        let photos = &mut self.photos;
        let cache = &mut self.games.covers;
        let discovery_art = &mut self.games.discovery.art;
        let d = &mut self.games.draft;
        if let Err(e) = d.cover.poll(ctx) {
            d.error = format!("Could not load cover. {e:#}");
        }
        let modal = Modal::new(Id::new("game-options")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.).clamp(280., 1040.));
            heading(ui, tr("Linked Games"));
            ScrollArea::vertical()
                .id_salt("linked-games-edit")
                .max_height((ctx.content_rect().height() - 238.).max(130.))
                .show(ui, |ui| {
                    compact_card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let size = vec2(192_f32.min(ui.available_width()), 108.);
                            if let Some(id) = d.cover.preview().or_else(|| {
                                d.rule.cover.and_then(|id| cache.get(ctx, id))
                            }) {
                                ui.image((id, size));
                            } else {
                                let (bounds, _) = ui.allocate_exact_size(size, Sense::hover());
                                ui.painter().rect_filled(bounds, 4, PANEL);
                                if !gallery::discovery_art(ui, bounds, discovery_art, source.as_ref(), d.rule.program.as_deref()) {
                                    artwork.symbol(ui, "games", bounds.center(), 40.);
                                }
                            }
                            ui.vertical(|ui| {
                                ui.add(Label::new(RichText::new(d.rule.title(&d.name)).strong().size(16.)).wrap());
                                let status = if d.rule.removed {
                                    Some("Removed")
                                } else if d.original.as_ref().is_some_and(|key| d.name == d.rule.executable(key)) {
                                    (availability != availability::Availability::Unknown).then(|| availability.label())
                                } else {
                                    source.as_ref().and_then(|install| install.executable.as_ref())
                                        .filter(|file| d.name == file.display().to_string()).map(|_| "Installed")
                                };
                                match (store, status) {
                                    (Some(store), Some(status)) => caption(ui, format!("{store} · {}", tr(status))),
                                    (Some(store), None) => caption(ui, store),
                                    (None, status) => caption(ui, tr(status.unwrap_or("Unknown"))),
                                };
                                gallery::linked_icons(ui, artwork, &d.rule, library);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(tr("Category"));
                                    ui.selectable_value(&mut d.rule.category, None, tr("Automatic"));
                                    ui.selectable_value(&mut d.rule.category, Some(Category::Game), tr("Game"));
                                    ui.selectable_value(&mut d.rule.category, Some(Category::Program), tr("Program"));
                                });
                            });
                        });
                    });
                    let display_name = |ui: &mut Ui, name: &mut String| {
                        ui.label(tr("Display name"));
                        ui.add(
                            TextEdit::singleline(name)
                                .hint_text(tr("Use program name"))
                                .desired_width(f32::INFINITY)
                                .char_limit(64),
                        );
                    };
                    let program = |ui: &mut Ui, name: &mut String| {
                        ui.label(tr("Game or program"));
                        file_browser::path_field(
                            ui,
                            name,
                            tr("Drop an application or enter its file name"),
                            ui.available_width(),
                        );
                    };
                    if ui.available_width() >= 720. {
                        ui.columns(2, |cols| {
                            display_name(&mut cols[0], &mut d.rule.title);
                            program(&mut cols[1], &mut d.name);
                        });
                    } else {
                        display_name(ui, &mut d.rule.title);
                        program(ui, &mut d.name);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if small(ui, if d.search.open() { tr("Hide games") } else { tr("Scan for games") })
                            .on_hover_text(if cfg!(target_os = "linux") {
                                tr("Read local Steam, Lutris and Faugus Launcher installations")
                            } else if cfg!(windows) {
                                tr("Read local Steam, Epic Games, GOG, Riot Games and Windows app installations")
                            } else {
                                tr("Read local Steam and Epic Games installations")
                            })
                            .clicked()
                        {
                            if d.search.open() {
                                d.search = Default::default();
                            } else {
                                d.scan(ctx);
                            }
                        }
                        for (label, kind) in [
                            (if d.original.is_some() { tr("Relocate…") } else { tr("Browse…") }, Kind::Program),
                            (tr("Running programs"), Kind::Running),
                            (tr("Choose cover…"), Kind::Cover),
                        ] {
                            let label = if d.files.kind() != Some(kind) { label }
                            else if kind == Kind::Running { tr("Hide list") } else { tr("Cancel") };
                            if small(ui, label).clicked() {
                                d.search = Default::default();
                                let origin = (kind == Kind::Program).then(|| file_browser::input_path(&d.name));
                                d.files.toggle(kind, origin);
                            }
                        }
                        if (d.cover.preview().is_some() || d.rule.cover.is_some()) && small(ui, tr("Reset cover")).clicked() {
                            d.cover = Default::default();
                            d.rule.cover = None;
                        }
                    });
                    d.installed(ui);
                    if d.files.kind() == Some(Kind::Program) {
                        caption(ui, tr("Choose the application that stays open while you play."));
                    }
                    if let Some(kind) = d.files.kind()
                        && let Some(path) = d.files.show(ui)
                    {
                        d.error.clear();
                        if kind == Kind::Cover {
                            d.cover.choose(ctx, path);
                        } else {
                            d.name = path.display().to_string();
                        }
                    }
                    if d.cover.pending() {
                        ui.spinner();
                    }
                    caption(ui, tr("A full path matches one installation. A file name matches any program with that name."));
                    if d.rule.removed {
                        caption(ui, tr("Removed games keep their links paused until you restore them."));
                    }
                    ui.separator();
                    if let Some(suggestion)=&d.imported {
                        suggestion.options(ui,&mut d.rule,&keyboard_profiles,&mouse_profiles,&lighting);
                        ui.separator();
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut d.rule.while_focused, true, tr("While focused"));
                        ui.selectable_value(&mut d.rule.while_focused, false, tr("While running"));
                    });
                    #[cfg(target_os = "linux")]
                    if crate::foreground::LINUX_SESSION.wayland {
                        wayland_hint(ui);
                    }
                    if profile_models.is_empty() && lighting_models.is_empty() {
                        overline(ui, tr("Linked profiles"));
                        caption(ui, tr("Connect a supported device with multiple onboard profiles to see its slots."));
                    }
                    let mut changed = false;
                    let was_dpi = d.rule.local_dpi;
                    let linked_models = gallery::linked_models(&d.rule);
                    let lighting_linked = lighting_models.iter()
                        .filter(|&&model| linked_models.contains(&model))
                        .count();
                    let mut draw_cards = |ui: &mut Ui, models: &[u16], compact: bool| {
                        let columns = ((ui.available_width() / 295.).floor() as usize)
                            .clamp(1, 3)
                            .min(models.len().max(1));
                        for row in models.chunks(columns) {
                            let mut cards = Vec::with_capacity(row.len());
                            ui.columns(columns, |cols| {
                                for (ui, &model) in cols.iter_mut().zip(row) {
                                    ui.push_id(("game-device-card", model), |ui| {
                                        // Reserve the background before drawing controls. Once
                                        // the row is measured, extend the shorter cards to match.
                                        let painter = ui.painter().clone();
                                        let background = painter.add(Shape::Noop);
                                        let frame = Frame::new()
                                            .stroke(Stroke::new(1., Color32::TRANSPARENT))
                                            .corner_radius(6)
                                            .inner_margin(10)
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.spacing_mut().item_spacing = vec2(8., 5.);
                                                let title = lighting.iter().find(|c| output_model(c.target) == model)
                                                    .map_or_else(|| device_name(model), |c| c.label.to_owned());
                                                let (picture, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.), if compact { 72. } else { 96. }), Sense::hover());
                                                let product = PRODUCTS.get(&model);
                                                if !photos.draw(ui, product.map_or(model, |p| p.model), picture.shrink(3.)) {
                                                    if let Some(p) = product {
                                                        artwork.device_symbol(ui, p.family, picture.center(), 55.);
                                                    } else {
                                                        artwork.symbol(ui, "usb", picture.center(), 40.);
                                                    }
                                                }
                                                let linked = gallery::linked_models(&d.rule).contains(&model);
                                                let can_restore = d.unlinked_devices.get(&model)
                                                    .is_some_and(|old| can_restore_device_draft(&d.rule, old, model));
                                                let mark = if linked { gallery::LinkMark::Checked } else { gallery::LinkMark::Empty };
                                                if gallery::link_mark(
                                                    ui,
                                                    Rect::from_min_size(picture.min, vec2(27., 27.)),
                                                    ("game-card-link", model),
                                                    mark,
                                                    !d.rule.removed && (linked || can_restore),
                                                    tr(if linked { "Remove link" } else if can_restore { "Restore" } else { "Linked profiles" }),
                                                ) {
                                                    if linked {
                                                        d.unlinked_devices.insert(model, d.rule.clone());
                                                        unlink_device_draft(&mut d.rule, model);
                                                        changed = true;
                                                    } else if let Some(old) = d.unlinked_devices.get(&model) {
                                                        changed |= restore_device_draft(&mut d.rule, old, model);
                                                    }
                                                }
                                                ui.vertical_centered(|ui| {
                                                    ui.add(Label::new(RichText::new(title).strong()).wrap())
                                                        .on_hover_text(device_name(model));
                                                    let status = if connected.contains(&model) { tr("Connected") } else { tr("Unavailable") };
                                                    caption(ui, status);
                                                });
                                                let has_local = keyboard_profiles.iter().chain(&mouse_profiles).any(|k| k.device_model() == model)
                                                    || d.rule.uses_local_device(model);
                                                if has_local {
                                                    ui.separator();
                                                    overline(ui, tr("LOCAL PROFILES"));
                                                    changed |= inputs::show_model(ui, model, &mut d.rule, &keyboard_profiles, &mouse_profiles, &lighting);
                                                    if let Some(mouse) = d.rule.mouse.as_ref().filter(|k| k.device_model() == model) {
                                                        if let Some((_, [x,y])) = sensitivities.iter().find(|(k,_)| *k == mouse) {
                                                            let value = if x == y { x.to_string() } else { format!("{x} × {y}") };
                                                            ui.checkbox(&mut d.rule.local_dpi, trf!("Use {0} DPI while focused", value));
                                                        } else if d.rule.local_dpi {
                                                            ui.checkbox(&mut d.rule.local_dpi, tr("Use profile DPI while focused (unavailable)"));
                                                        }
                                                    }
                                                }
                                                if readers.contains_key(&model) || choices.iter().any(|s| s.model == model) || d.rule.devices.contains_key(&model) {
                                                    ui.separator();
                                                    if let Some(reader) = d.slots.show_model(ui, &mut d.rule, &choices, &readers, busy || read_slots.is_some(), model) {
                                                        read_slots = Some(reader);
                                                    }
                                                    if d.rule.uses_local_device(model) {
                                                        caption(ui, trf!("Choose either a local profile or an onboard slot for {0}.", device_name(model)));
                                                    }
                                                }
                                                for choice in lighting.iter().filter(|c| output_model(c.target) == model) {
                                                    ui.separator();
                                                    lighting::show_model(ui, choice, &mut d.rule);
                                                }
                                                if d.rule.audio.contains_key(&model) || crate::catalog::game_audio::Field::ALL.into_iter().any(|f| f.available(model)) {
                                                    ui.separator();
                                                    audio::linked(ui, &mut d.rule, model);
                                                }
                                            });
                                        let linked = gallery::linked_models(&d.rule).contains(&model);
                                        if linked {
                                            d.unlinked_devices.remove(&model);
                                        }
                                        let selected = linked && !d.rule.removed && connected.contains(&model);
                                        cards.push((painter, background, frame.response.rect, selected));
                                    });
                                }
                            });
                            let bottom = cards
                                .iter()
                                .map(|(_, _, rect, _)| rect.bottom())
                                .fold(f32::NEG_INFINITY, f32::max);
                            for (painter, background, mut rect, selected) in cards {
                                rect.max.y = bottom;
                                painter.set(
                                    background,
                                    Shape::rect_filled(rect, 6, Color32::from_gray(25)),
                                );
                                painter.rect_stroke(
                                    rect,
                                    6,
                                    Stroke::new(
                                        1.,
                                        if selected { GREEN } else { Color32::from_gray(49) },
                                    ),
                                    StrokeKind::Inside,
                                );
                            }
                            ui.add_space(8.);
                        }
                    };
                    if !profile_models.is_empty() {
                        overline(ui, tr("Linked profiles"));
                        draw_cards(ui, &profile_models, false);
                    }
                    if !lighting_models.is_empty() {
                        let label = format!(
                            "{} · {} {}/{}",
                            tr("Lighting"),
                            tr("Linked"),
                            lighting_linked,
                            lighting_models.len(),
                        );
                        let (rect, response) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 30.),
                            Sense::click(),
                        );
                        if response.clicked() {
                            lighting_open = !lighting_open;
                        }
                        response.widget_info(|| {
                            WidgetInfo::selected(
                                WidgetType::Button,
                                ui.is_enabled(),
                                lighting_open,
                                tr("Lighting"),
                            )
                        });
                        let visuals = ui.style().interact(&response);
                        ui.painter().rect_filled(rect, 4, visuals.bg_fill);
                        border(ui, rect, 4, visuals.bg_stroke.color);
                        let galley = input_line(ui, &label, 14., rect.width() - 42., GREEN);
                        ui.painter().galley(
                            pos2(rect.left() + 10., rect.center().y - galley.size().y * 0.5),
                            galley,
                            GREEN,
                        );
                        let center = pos2(rect.right() - 14., rect.center().y);
                        let dy = if lighting_open { -3. } else { 3. };
                        ui.painter().line(
                            vec![
                                center + vec2(-4., -dy),
                                center + vec2(0., dy),
                                center + vec2(4., -dy),
                            ],
                            Stroke::new(1.5, visuals.fg_stroke.color),
                        );
                        response.on_hover_cursor(CursorIcon::PointingHand);
                        if lighting_open {
                            ui.add_space(6.);
                            draw_cards(ui, &lighting_models, true);
                        }
                    }
                    if !changed && was_dpi == d.rule.local_dpi && let Some(error) = &input_error {
                        ui.colored_label(Color32::LIGHT_RED, notice(error.to_string()));
                    }
                    if d.rule.local_inputs().next().is_some() {
                        caption(ui, tr("Choose the full program path. After saving, review and enable the mappings in Linked Games. You can remember them between restarts."));
                    }
                    caption(ui, tr("Optional. Select an existing slot and restore the previous one afterward unless you switch manually."));
                    caption(ui, tr("Choose device profile lighting or a Studio scene. None leaves that device alone. Previous lighting returns when the link ends."));
                    self.studio.panel_status(ui);
                });
            if !d.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, notice(&d.error));
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if d.original.is_some() {
                    if d.rule.removed {
                        if d.forget {
                            forget = command(ui, tr("Confirm permanent removal")).clicked();
                        } else {
                            d.forget = command(ui, tr("Delete permanently…")).clicked();
                        }
                    } else {
                        remove = command(ui, tr(if d.rule.linked() { "Remove link" } else { "Remove" })).clicked();
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true), |ui| {
                    save = ui
                        .add_enabled(
                            !d.cover.pending() && !d.name.trim().is_empty(),
                            Button::new(if d.rule.removed { tr("Restore") } else { tr("Save") }),
                        )
                        .clicked();
                    close = command(ui, tr("Cancel")).clicked();
                });
            });
        });
        if save || remove || forget {
            let mut games = self.desk.game_links().clone();
            let mut hidden = self.desk.hidden_discoveries().clone();
            if let Some(old) = &d.original {
                if remove {
                    if let Some(item) = games.get_mut(old) {
                        self.games.discovery.mark_removed(old, item);
                    }
                } else {
                    if forget && let Some(item) = games.get(old) {
                        self.games
                            .discovery
                            .remember_removed(&mut hidden, old, item);
                    }
                    games.remove(old);
                }
            }
            if save {
                let mut item = d.rule.clone();
                if let Some(id) = &d.discovery_pick {
                    item.discovery_id = Some(id.clone());
                }
                item.title = item.title.trim().to_owned();
                item.removed = false;
                let same = d.original.as_ref().filter(|original| {
                    d.name == item.executable(original) && d.picked_package().is_none()
                });
                let name = if let Some(name) = same {
                    name.clone()
                } else {
                    match item
                        .target(&d.name)
                        .and_then(|n| item.unique_key(&n, &games))
                    {
                        Ok(n) => n,
                        Err(e) => {
                            d.error = format!("{e:#}");
                            return;
                        }
                    }
                };
                if !d.bind_package(&mut item) {
                    d.error =
                        "This installation changed. Scan again or choose a program file.".into();
                    return;
                }
                if let Some(pending) = &d.imported
                    && let Err(e) = pending.reviewed(&item)
                {
                    d.error = e.to_string();
                    return;
                }
                if item.local_inputs().next().is_some() && item.program.is_none() {
                    d.error =
                        "Choose the program file before linking a local input profile.".into();
                    return;
                }
                if let Some(key) = item
                    .local_inputs()
                    .find(|key| item.devices.contains_key(&key.device_model()))
                {
                    d.error = format!(
                        "Choose either a local profile or an onboard slot for {}.",
                        device_name(key.model)
                    );
                    return;
                }
                if games.keys().any(|n| n.eq_ignore_ascii_case(&name))
                    || item.discovery_id.as_ref().is_some_and(|id| {
                        games.values().any(|g| g.discovery_id.as_ref() == Some(id))
                    })
                    || games.len() >= 512
                    || !item.valid(&name)
                {
                    d.error = "Choose a unique program name, including removed games. The library holds 512 programs.".into();
                    return;
                }
                if let Err(e) = d.cover.save(&mut item) {
                    d.error = format!("Could not save cover. {e:#}");
                    return;
                }
                if item.discovery_id.is_none() {
                    item.discovery_id = self
                        .games
                        .discovery
                        .matching_discovery(&name, &item)
                        .filter(|id| {
                            !games
                                .values()
                                .any(|other| other.discovery_id.as_ref() == Some(id))
                        });
                }
                if let Some(id) = &item.discovery_id {
                    hidden.remove(id);
                }
                games.insert(name, item);
            }
            let consumed = d.imported.as_ref().filter(|_| save).cloned();
            if self.commit_game_links_with_hidden(games, consumed.as_ref(), hidden) {
                self.desk.games_open = false;
                self.games.draft = Draft::default();
            }
        } else if close || modal.should_close() {
            self.desk.games_open = false;
            self.games.draft = Draft::default();
        } else if let Some(reader) = read_slots {
            self.request_slots(reader);
        }
        if lighting_open != previous_lighting_open {
            self.save_game_lighting_section_open(lighting_open);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lighting_only_group_excludes_devices_with_other_profile_controls() {
        use crate::studio::Output;

        let mut rule = Game::new_link();
        rule.profile_lighting
            .insert(Output::Product(0x1234), "Work".into());
        assert!(lighting_only(
            lighting_link(&rule, 0x1234),
            non_lighting_link(&rule, 0x1234)
        ));
        assert!(!lighting_only(true, true));
        assert!(!lighting_only(false, false));

        rule.devices.insert(0x1234, Slot::named(1, "Custom"));
        let before = rule.clone();
        assert!(!lighting_only(
            lighting_link(&rule, 0x1234),
            non_lighting_link(&rule, 0x1234)
        ));
        unlink_device_draft(&mut rule, 0x1234);
        assert!(!lighting_only(
            lighting_link(&rule, 0x1234) || lighting_link(&before, 0x1234),
            non_lighting_link(&rule, 0x1234) || non_lighting_link(&before, 0x1234),
        ));
    }

    #[test]
    fn wayland_hint_wraps_with_the_actual_timing_labels_in_every_language() {
        for &language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            configure(&ctx);
            for scale in [1., 1.5] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(280., 300.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let frame = crate::ui::offscreen_frame(&ctx, input, wayland_hint);
                let label = frame
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        Shape::Text(t) if t.galley.text().contains("Hyprland") => Some(t),
                        _ => None,
                    })
                    .unwrap();
                for name in [
                    tr("While focused"),
                    tr("While running"),
                    "UnSynapsed Focus",
                    "Sway",
                    "niri",
                ] {
                    assert!(label.galley.text().contains(name), "{language:?} {name}");
                }
                assert!(!label.galley.elided);
                assert!(label.visual_bounding_rect().right() <= 282., "{language:?}");
            }
        }
    }
    fn pick(id: u8) -> Selection {
        Selection {
            model: WIRED,
            pid: DOCK,
            slot: Slot::named(id, &format!("Slot {id}")),
            name: format!("Work {id}"),
            from: None,
            origin: Origin::Manual,
        }
    }
    fn launch(state: &mut State, game: &str, id: u8, choices: &[Selection]) -> Vec<Selection> {
        state.transitions(BTreeMap::from([(WIRED, (game.into(), pick(id)))]), choices)
    }
    fn switched(state: &mut State, action: &Selection, from: u8) {
        state.confirmed(
            action,
            &Switched {
                overlay: None,
                previous: pick(from).slot,
                selected: action.slot.clone(),
                active: crate::worker::profiles::Active::Mouse(Box::default()),
                warning: None,
            },
        );
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn a_gap_between_wayland_windows_drops_input_without_selecting_the_desktop_slot() {
        use crate::games::wayland::LinkSample;
        let games = crate::games::Games::from([
            ("a".into(), Game::new_link()),
            ("b".into(), Game::new_link()),
        ]);
        let sample = |key: Option<&str>| LinkSample {
            active: key.into_iter().map(String::from).collect(),
            input: key.map(Into::into),
            has_program: key.is_some(),
        };
        let t = Instant::now();
        let choices = [pick(1), pick(2), pick(3)];
        let mut state = State::default();
        assert_eq!(state.wayland_focus(t, &games, sample(Some("a"))), None);
        let first = launch(&mut state, "a", 2, &choices);
        switched(&mut state, &first[0], 1);
        assert!(state.focus.is_some());
        let delay = state.wayland_focus(t, &games, sample(None)).unwrap();
        assert!(state.focus.is_none() && !state.game_open());
        assert!(!state.in_focus("a", &games["a"]));
        assert_eq!(
            state.wayland_focus(t + delay / 2, &games, sample(None)),
            Some(delay / 2)
        );
        assert_eq!(
            state.wayland_focus(t + delay / 2, &games, sample(Some("b"))),
            None
        );
        let next = launch(&mut state, "b", 3, &choices);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].from.as_ref(), Some(&pick(2).slot));
        switched(&mut state, &next[0], 2);
        // A known unrelated app restores immediately. A lasting absence
        // of focus also restores once. Repeated empty reports cannot defer it.
        let at = t + delay;
        assert_eq!(state.wayland_focus(at, &games, sample(None)), Some(delay));
        let other = LinkSample {
            has_program: true,
            ..sample(None)
        };
        assert_eq!(state.wayland_focus(at, &games, other), None);
        let restore = state.transitions(BTreeMap::new(), &choices);
        assert_eq!(restore.len(), 1);
        assert_eq!(restore[0].from.as_ref(), Some(&pick(3).slot));
        assert_eq!(restore[0].slot, pick(1).slot);

        assert_eq!(state.wayland_focus(at, &games, sample(Some("a"))), None);
        let first = launch(&mut state, "a", 2, &choices);
        switched(&mut state, &first[0], 1);
        assert_eq!(state.wayland_focus(at, &games, sample(None)), Some(delay));
        assert_eq!(state.wayland_focus(at + delay, &games, sample(None)), None);
        assert_eq!(
            state.transitions(BTreeMap::new(), &choices)[0].slot,
            pick(1).slot
        );
        assert_eq!(state.wayland_focus(at + delay, &games, sample(None)), None);
        assert!(state.transitions(BTreeMap::new(), &choices).is_empty());
    }
    #[test]
    fn tabbing_away_discards_a_queued_switch_and_restores_only_the_confirmed_slot() {
        let choices = [pick(1), pick(2), pick(3)];
        let mut state = State {
            active: vec!["a".into()],
            ..Default::default()
        };
        let first = launch(&mut state, "a", 2, &choices).remove(0);
        assert!(state.still_requested(&first));
        switched(&mut state, &first, 1);
        state.active = vec!["b".into()];
        let queued = launch(&mut state, "b", 3, &choices).remove(0);
        state.active.clear();
        assert!(!state.still_requested(&queued));
        let restore = state.transitions(BTreeMap::new(), &choices).remove(0);
        assert!(state.still_requested(&restore));
        assert_eq!(restore.from, Some(pick(2).slot));
        assert_eq!(restore.slot, pick(1).slot);
        assert!(state.transitions(BTreeMap::new(), &choices).is_empty());
        assert!(state.still_requested(&pick(3)));
    }
    #[test]
    fn nested_games_restore_in_order_and_never_retry_a_manual_override() {
        let choices = [pick(1), pick(2), pick(3)];
        let mut state = State::default();
        let first = launch(&mut state, "one", 2, &choices);
        switched(&mut state, &first[0], 1);
        assert!(launch(&mut state, "one", 2, &choices).is_empty());
        let next = launch(&mut state, "two", 3, &choices);
        assert_eq!(next[0].from.as_ref().unwrap().id, 2);
        switched(&mut state, &next[0], 2);
        let back = launch(&mut state, "one", 2, &choices);
        switched(&mut state, &back[0], 3);
        let exit = state.transitions(BTreeMap::new(), &choices);
        assert_eq!(exit[0].origin, Origin::Restore);
        assert_eq!(exit[0].slot.id, 1);
        assert_eq!(exit[0].from.as_ref().unwrap().id, 2);
        let first = launch(&mut state, "one", 2, &choices);
        switched(&mut state, &first[0], 1);
        state.manual(WIRED);
        assert!(launch(&mut state, "one", 2, &choices).is_empty());
        assert!(state.transitions(BTreeMap::new(), &choices).is_empty());
    }
    #[test]
    fn manual_choice_takes_priority_over_every_game_already_open() {
        let mut state = State::default();
        let choices = [pick(1), pick(2), pick(3)];
        state.active = vec!["one".into(), "two".into()];
        let action = launch(&mut state, "two", 3, &choices);
        switched(&mut state, &action[0], 1);
        state.manual(WIRED);
        state.active.pop();
        assert!(launch(&mut state, "one", 2, &choices).is_empty());
        state.active.clear();
        assert!(state.transitions(BTreeMap::new(), &choices).is_empty());
        assert_eq!(launch(&mut state, "one", 2, &choices).len(), 1);
    }
    #[test]
    fn bluetooth_game_links_keep_usb_keys_and_restore_by_verified_slot_on_one_arrival() {
        let mut app = App::workspace(&Context::default());
        app.online = false;
        let pid = switching::NAGA_BLE;
        app.hardware.connected.push(pid);
        for (id, name) in [(2, "Desk"), (3, "Game"), (4, "Second")] {
            app.library.onboard.insert(id, name.into());
            app.library.stored_slots.insert(
                id,
                Slot {
                    id,
                    label: format!("Stored {id}"),
                    identity: Some([id; 16]),
                },
            );
        }
        let choices = app.game_choices();
        let pick_ble = |id| {
            choices
                .iter()
                .find(|s| s.pid == pid && s.slot.id == id)
                .unwrap()
        };
        let play = |state: &mut State, id| {
            state.transitions(
                BTreeMap::from([(WIRED, (format!("game{id}"), pick_ble(id).clone()))]),
                &choices,
            )
        };
        for replaced in [false, true] {
            let mut state = State::default();
            for (from, to) in [(2, 3), (3, 4)] {
                let actions = play(&mut state, to);
                let action = &actions[0];
                assert_eq!(action.slot.identity, Some([to; 16]));
                assert!(play(&mut state, to).is_empty());
                let previous = pick_ble(from).device_slot();
                if from == 3 {
                    assert_eq!(action.from.as_ref(), Some(&previous));
                }
                state.confirmed(
                    action,
                    &Switched {
                        overlay: None,
                        previous,
                        selected: action.device_slot(),
                        active: crate::worker::profiles::Active::Mouse(Box::default()),
                        warning: None,
                    },
                );
            }
            if replaced {
                state.disconnected(pid);
            }
            let actions = state.transitions(BTreeMap::new(), &choices);
            if replaced {
                assert!(actions.is_empty());
            } else {
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].slot, pick_ble(2).device_slot());
                assert_eq!(actions[0].name, "Desk");
                assert_eq!(actions[0].from, Some(pick_ble(4).device_slot()));
            }
        }
    }
    #[test]
    fn failed_link_and_disconnect_dont_create_a_blind_restore() {
        let mut state = State::default();
        let choices = [pick(1), pick(2)];
        let _ = launch(&mut state, "test", 2, &choices);
        assert!(state.transitions(BTreeMap::new(), &choices).is_empty());
        let a = launch(&mut state, "test", 2, &choices);
        switched(&mut state, &a[0], 1);
        assert!(state.transitions(BTreeMap::new(), &[]).is_empty());
    }
}

#[cfg(test)]
mod draft_device_tests {
    use super::*;
    use crate::studio::Output;

    #[test]
    fn draft_restore_never_replaces_another_mouse_or_copies_approval() {
        use crate::games::LocalKeys;

        let mut game = Game::new_link();
        game.mouse = Some(LocalKeys {
            model: 0x1234,
            profile: "Old mouse".into(),
        });
        game.local_dpi = true;
        game.local_approval = Some([2; 32]);
        let before = game.clone();
        unlink_device_draft(&mut game, 0x1234);
        assert!(game.mouse.is_none());
        assert!(!game.local_dpi);

        game.mouse = Some(LocalKeys {
            model: 0x1235,
            profile: "Other mouse".into(),
        });
        game.local_approval = None;
        assert!(!restore_device_draft(&mut game, &before, 0x1234));
        assert_eq!(game.mouse.as_ref().unwrap().model, 0x1235);
        assert!(!game.local_dpi);
        game.mouse = None;
        assert!(restore_device_draft(&mut game, &before, 0x1234));
        assert_eq!(game.mouse, before.mouse);
        assert!(game.local_dpi);
        assert_eq!(game.local_approval, None);
    }

    #[test]
    fn unlink_and_restore_one_device_preserves_sibling_edits() {
        let mut game = Game::new_link();
        let a = Output::Product(0x1234);
        let b = Output::Product(0x1235);
        game.profile_lighting.insert(a, "A".into());
        game.scenes.insert(b, "B".into());
        game.local_approval = Some([1; 32]);
        let previous = game.clone();
        unlink_device_draft(&mut game, 0x1234);
        assert!(!gallery::linked_models(&game).contains(&0x1234));
        assert_eq!(game.scenes[&b], "B");
        game.scenes.insert(b, "Changed".into());
        game.local_approval = None;
        assert!(restore_device_draft(&mut game, &previous, 0x1234));
        assert_eq!(game.profile_lighting[&a], "A");
        assert_eq!(game.scenes[&b], "Changed");
        assert_eq!(game.local_approval, None);
        assert!(!restore_device_draft(&mut game, &previous, 0x1234));
    }
}

#[cfg(test)]
mod linked_gaming_policy_tests {
    use super::*;

    #[test]
    fn focus_loss_policy_only_holds_previously_active_links() {
        let mut games = crate::games::Games::from([
            ("game.exe".into(), Game::new_link()),
            ("other.exe".into(), Game::new_link()),
        ]);
        let mut mode = LinkedGaming::default();
        let now = Instant::now();
        let running = ["game.exe".into(), "other.exe".into()];
        let active = ["game.exe".into()];
        assert!(!mode.update(&games, &[], &running, false, now));
        assert!(mode.update(&games, &active, &running, false, now));
        assert!(mode.update(&games, &[], &running, false, now));
        assert!(!mode.update(&games, &[], &running[1..], false, now));
        assert!(mode.update(&games, &active, &running, false, now));
        assert!(!mode.update(&games, &[], &running, true, now));
        assert!(!mode.update(&games, &[], &running, false, now));
        assert!(mode.update(&games, &active, &running, false, now));
        games.get_mut("game.exe").unwrap().removed = true;
        assert!(!mode.update(&games, &[], &running, false, now));
    }

    #[test]
    fn focus_can_arrive_before_the_process_monitor() {
        let games = crate::games::Games::from([("game.exe".into(), Game::new_link())]);
        let mut mode = LinkedGaming::default();
        let now = Instant::now();
        let active = ["game.exe".into()];
        assert!(mode.update(&games, &active, &[], false, now));
        assert!(mode.update(&games, &[], &[], false, now + Duration::from_secs(1)));
        assert!(!mode.update(&games, &[], &[], false, now + Duration::from_secs(3)));
    }
}
