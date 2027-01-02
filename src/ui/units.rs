//! One window and tray. Each duplicate USB device gets its own editor,
//! worker queue, readback cache and local playback state. There is no mutable
//! process-wide "currently selected" hardware target.
mod api;
mod exit;
mod lighting;
use super::game_keys::DesktopAccess;
use super::*;
use crate::catalog::{
    PRODUCTS,
    units::{Scope, Unit},
};
use exit::Exit;
use std::{collections::BTreeMap, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Destination {
    Primary(Option<u16>),
    #[cfg(any(windows, target_os = "linux"))]
    Camera(Unit),
    Device(Unit, u16),
    Setting(Unit, u16, product_page::settings::Hit),
    History(Option<Unit>, bool),
}

#[derive(Clone)]
pub(super) struct Card {
    pub unit: Unit,
    pub pid: u16,
    pub(super) number: usize,
    pub status: String,
    pub connection: String,
    pub charge: Option<crate::catalog::Battery>,
}
impl Card {
    pub fn title(&self) -> String {
        format!(
            "{} ({})",
            PRODUCTS[&self.pid].name.to_uppercase(),
            self.number
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LightingPreference {
    Management,
    Games,
}
impl LightingPreference {
    pub fn failure(self) -> &'static str {
        match self {
            Self::Management => "Could not save the device lighting preference.",
            Self::Games => "Could not save the game lighting preference.",
        }
    }
}

// The tray and updater move with the visible editor. Their settings only
// belong to the primary desktop file, even when a numbered device is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct WindowOptions {
    pub start_in_tray: bool,
    pub reopen_last_tab: bool,
    pub show_changelog_after_updates: bool,
    pub changelog_devices_expanded: bool,
}

pub(super) enum DeviceLightingRequest {
    Change(Unit, bool),
    Reset(u16, Unit),
    Retry,
}

#[derive(Default)]
pub(super) struct Navigation {
    pub current: Option<(Unit, usize)>,
    // A successful explicit scan can refresh an existing offline editor
    // once. Ordinary inventories carry no permission to scan Bluetooth.
    pub(super) paired_scan: Option<RequestId>,
    pub(super) paired_checks: Vec<Unit>,
    pub(super) bluetooth_unavailable: bool,
    // USB and background inventories can update the general device message.
    pub(super) paired_error: Option<String>,
    pub(super) desktop_unavailable: bool,
    pub primary: Vec<u16>,
    pub primary_lighting: BTreeMap<u16, Unit>,
    #[cfg(target_os = "macos")]
    pub menu_temperatures: bool,
    #[cfg(target_os = "macos")]
    pub menu_temperatures_request: Option<bool>,
    pub cards: Vec<Card>,
    // Actual endpoints, before dashboard display aliases.
    endpoints: Vec<u16>,
    // An editor can outlive its USB arrival while a draft is still open.
    detached: bool,
    pub lighting_request: Option<(LightingPreference, bool)>,
    pub device_lighting_request: Option<DeviceLightingRequest>,
    pub device_lighting_unsaved: bool,
    pub reset_lighting: std::collections::BTreeSet<(u16, Unit)>,
    pub lighting_retry: Option<LightingPreference>,
    pub language_request: Option<Language>,
    pub game_lighting: bool,
    pub window: WindowOptions,
    pub window_request: Option<WindowOptions>,
    pub api: api::Host,
    #[cfg(windows)]
    pub presentation: Presentation,
    next: Option<Destination>,
}

#[cfg(windows)]
#[derive(Default)]
pub(super) struct Presentation {
    pub preferred: bool,
    pub active: bool,
    pub request: Option<bool>,
}

impl Navigation {
    pub(super) fn returning_home(&self) -> bool {
        self.next == Some(Destination::Primary(None))
    }

    pub fn card(&self, unit: Unit, pid: u16) -> Option<&Card> {
        self.cards.iter().find(|c| c.unit == unit && c.pid == pid)
    }
}

impl App {
    pub(super) fn set_device_lighting(&mut self, disabled: &std::collections::BTreeSet<String>) {
        if &self.hardware.lighting_excluded != disabled {
            let paused_quick = self.paused_quick_outputs();
            self.worker.manage_device_lighting(disabled);
            let previous = &self.hardware.lighting_excluded;
            self.devices.reset_lighting.retain(|&(_, unit)| {
                !previous.contains(&unit.folder()) || disabled.contains(&unit.folder())
            });
            self.hardware.lighting_excluded.clone_from(disabled);
            if !disabled.is_empty() {
                self.studio.relinquish(disabled);
            }
            if self.hardware.lighting_opted_out(route(self.pid).pid) {
                self.writes.cancel_lighting();
                self.snap.rules.clear();
            }
            if self.hardware.lighting_opted_out(crate::catalog::emote::PID) {
                self.emote_stream = Default::default();
            }
            let paused: Vec<_> = self
                .hardware
                .connected
                .iter()
                .copied()
                .filter(|&pid| self.hardware.lighting_opted_out(pid))
                .collect();
            for pid in paused {
                self.hardware.lighting_rules.remove(&pid);
                self.hardware.power_rules.remove(&pid);
            }
            let hardware = &self.hardware;
            let dedicated = route(self.pid).pid;
            self.studio.startup.retain(|target, _| {
                let pid = match *target {
                    crate::studio::Output::Product(model) => hardware.profile_connection(model),
                    _ => Some(dedicated),
                };
                pid.is_none_or(|pid| !hardware.lighting_opted_out(pid))
            });
            self.rearm_quick_outputs(paused_quick);
        }
    }

    pub(super) fn set_lighting_management(&mut self, enabled: bool) {
        let disabled = !enabled;
        if self.hardware.lighting_disabled == disabled {
            return;
        }
        let paused_quick = self.paused_quick_outputs();
        self.hardware.lighting_disabled = disabled;
        self.worker.manage_lighting(enabled);
        if !enabled {
            self.stop_bridge();
            self.stop_meter();
            self.writes.cancel_lighting();
            self.shortcuts.clear_room_shortcuts();
            self.studio = Default::default();
            self.emote_stream = Default::default();
            self.snap.rules.clear();
            self.hardware.lighting_rules.clear();
            self.hardware.power_rules.clear();
        } else {
            self.devices.reset_lighting.clear();
            self.rearm_quick_outputs(paused_quick);
        }
    }
    pub(super) fn navigation_blocked(&self) -> bool {
        self.welcome.is_some()
            || self.updates.modal()
            || self.import_modal()
            || self.report.showing()
            || self.backup_writing()
            || self.onboard.is_some()
    }

    /// Keyboard and tray commands can arrive outside the current dialog.
    /// Keep its editor in place until the user answers or recording ends.
    pub(super) fn modal_input_blocked(&self) -> bool {
        self.navigation_blocked()
            || self.confirmation.is_some()
            || self.desk.message.is_some()
            || !self.desk.cooling_alerts.is_empty()
            || self.confirming_exit()
            || self.closing
            || self.exit_after_io
            || self.close_after_edits
            || self.macro_update_open()
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.profile_removal.is_some()
            || self.profile_name.is_some()
    }

    /// Why another device's workspace can't open now.
    pub(super) fn device_change_blocker(&self) -> Option<&'static str> {
        if self.game_keys.blocks.is_some()
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.surround.is_some()
            || self.processing_apps()
            || self.freyja.active()
            || self.mixer.session.is_some()
        {
            return Some("Stop the active input or audio session before switching devices.");
        }
        if self.pending.is_some()
            || self.confirmation.is_some()
            || self.edits_pending()
            || self.pair.busy()
            || self.writing_import()
            || self.studio_writing()
            || self.exit_after_io
            || self.close_after_edits
            || self.wifi.busy()
            || self.wifi.controlling_room()
            || self.wifi.hue.streaming()
        {
            return Some("Finish the current operation before switching devices.");
        }
        (self.dirty() || self.studio_dirty())
            .then_some("Save or discard your changes before switching devices.")
    }

    pub(super) fn change_device(&mut self, dest: Destination) {
        if self.navigation_blocked() || self.defer_assignment(assignment::Leave::Physical(dest)) {
            return;
        }
        if let Some(reason) = self.device_change_blocker() {
            self.info(reason);
            return;
        }
        if !self.save_profile_edits() {
            return;
        }
        self.product.stop_previews();
        self.devices.next = Some(dest);
    }

    pub(super) fn run_devices(&mut self, ctx: &Context, allow_startup: bool) {
        self.poll_games(ctx);
        self.poll_game_keys(ctx);
        self.sync_turns();
        self.poll_resume(ctx);
        self.poll_switches(ctx);
        self.poll_mouse_settings(ctx);
        self.poll_restores(ctx);
        self.flush_polling_edits(ctx);
        self.poll_controls(ctx);
        if allow_startup {
            self.poll_studio_lighting(ctx, self.holding_wheel());
        }
        self.poll_playback(ctx);
    }

    fn secondary(ctx: &Context, artwork: art::Artwork, unit: Unit, number: usize) -> Box<Self> {
        let mut a = Box::new(Self::with_art(ctx, artwork));
        a.game_keys = game_keys::State::hidden();
        a.devices.current = Some((unit, number));
        a.set_library(Library::load(route(a.pid).model));
        a.desk.dock = a.live_profile(Target::Dock);
        a.restore_profiles();
        a.first_macro();
        a.start_desktop();
        a.welcome = None;
        a.detect_devices();
        a
    }
    fn background(&mut self, ctx: &Context, allow_startup: bool) {
        self.replies();
        self.run_devices(ctx, allow_startup);
    }

    fn recheck_paired(&mut self, unit: Unit) {
        if self.devices.current.map(|(u, _)| u) != Some(unit)
            || !unit.bluetooth
            || self.hardware.connected.contains(&unit.pid)
            || self.scan.is_some()
            || self.stopped
            || self.closing
        {
            return;
        }
        match self.worker.submit(Job::RecheckBluetooth(unit)) {
            Ok(id) => self.scan = Some(id),
            Err(_) => self.worker_stopped(),
        }
    }

    fn swap_window(&mut self, other: &mut App) {
        std::mem::swap(&mut self.audio_route, &mut other.audio_route);
        std::mem::swap(&mut self.game_lights, &mut other.game_lights);
        std::mem::swap(&mut self.tray, &mut other.tray);
        std::mem::swap(&mut self.startup, &mut other.startup);
        std::mem::swap(&mut self.temperatures, &mut other.temperatures);
        std::mem::swap(&mut self.updates, &mut other.updates);
        std::mem::swap(&mut self.desk.tabs, &mut other.desk.tabs);
        std::mem::swap(
            &mut self.desk.cooling_alerts,
            &mut other.desk.cooling_alerts,
        );
        self.desk.exchange_history(&mut other.desk);
    }
}

impl App {
    // A paired receiver can synthesize a cable card for display. Match
    // release notes and feature badges to the real connection instead.
    pub(super) fn inventory_available(&self) -> bool {
        !self.stopped && !self.hardware.inventory_failed() && !self.devices.detached
    }

    pub(super) fn local_endpoints(&self) -> impl Iterator<Item = u16> + '_ {
        let available = self.inventory_available();
        self.hardware
            .connected
            .iter()
            .copied()
            .chain(self.hardware.paired_routes.iter().filter_map(|&id| {
                let route = crate::model::route(id);
                self.hardware
                    .connected
                    .contains(&route.pid)
                    .then(|| route.paired())
                    .flatten()
            }))
            .filter(move |_| available)
    }

    pub(super) fn connected_products(&self) -> Vec<&'static crate::catalog::Product> {
        let mut seen = std::collections::BTreeSet::new();
        self.local_endpoints()
            .chain(self.devices.endpoints.iter().copied())
            .filter(|&pid| seen.insert(pid))
            .filter_map(|pid| PRODUCTS.get(&pid))
            .collect()
    }
}

pub(crate) struct Window {
    exit: Exit,
    notices: notifications::Queue,
    lighting_transition: Option<lighting::LightingTransition>,
    lighting_confirmation: Option<(u16, Unit, super::control_target::Target)>,
    lighting_exit: Option<lighting::LightingTransition>,
    chroma: crate::chroma::Host,
    primary: Scope,
    main: Box<App>,
    peers: BTreeMap<Unit, Box<App>>,
    numbers: BTreeMap<Unit, usize>,
    // A detached secondary editor cannot keep a recovery notice on screen.
    // Hold only product + display number, never a hardware identifier.
    check_taps: std::collections::BTreeSet<(u16, usize)>,
    // A dropped worker or editor cannot subsequently verify a failed
    // release. A new connection carries no evidence about the old one.
    release_failed: bool,
    active: Option<Unit>,
    // A global opt-out also disarms numbered devices first seen later.
    allow_startup_lighting: bool,
    // A numbered library may be the only input device at startup. Never
    // pick a winner among twins or override an explicit workspace choice.
    allow_retained: bool,
}

impl Window {
    pub(crate) fn create(make: impl FnOnce() -> App) -> Self {
        let primary = Scope::primary();
        let main = primary.run(|| Box::new(make()));
        let chroma = crate::chroma::Host::default();
        let _ = main.worker.chroma.set(chroma.feed());
        Self {
            exit: Exit::Open,
            notices: Default::default(),
            lighting_transition: None,
            lighting_confirmation: None,
            lighting_exit: None,
            chroma,
            primary,
            allow_startup_lighting: !main.hardware.lighting_disabled,
            main,
            peers: Default::default(),
            numbers: Default::default(),
            check_taps: Default::default(),
            release_failed: false,
            active: None,
            allow_retained: true,
        }
    }
    fn foreground<T>(&mut self, f: impl FnOnce(&mut App) -> T) -> T {
        if let Some(u) = self.active {
            Scope::Device(u).run(|| f(self.peers.get_mut(&u).unwrap()))
        } else {
            self.primary.run(|| f(&mut self.main))
        }
    }
    fn change_device_lighting(&mut self, unit: Unit, enabled: bool) {
        // Never accept a cached model or a previous arrival as permission.
        if unit.bluetooth
            || !self.main.inventory_available()
            || !self.main.hardware.units.contains(&unit)
                && !self.main.hardware.arrivals.values().any(|&u| u == unit)
        {
            self.foreground(|app| app.info("The device reconnected. Read the settings again."));
            return;
        }
        let mut disabled = self.main.hardware.lighting_excluded.clone();
        if enabled {
            disabled.remove(&unit.folder());
        } else {
            disabled.insert(unit.folder());
        }
        self.persist_device_lighting(disabled, enabled);
    }

    fn persist_device_lighting(
        &mut self,
        disabled: std::collections::BTreeSet<String>,
        enabling: bool,
    ) {
        // A failed save may never grant access. Honor a revocation at
        // once and keep the retry available even after unplugging.
        if !enabling {
            for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
                app.set_device_lighting(&disabled);
            }
        }
        let saved = self
            .primary
            .run(|| self.main.save_device_lighting(disabled.clone()));
        for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
            if saved {
                app.devices.device_lighting_unsaved = false;
                if enabling {
                    app.set_device_lighting(&disabled);
                }
            } else if !enabling {
                app.devices.device_lighting_unsaved = true;
            }
        }
        if !saved {
            self.foreground(|app| app.info(LightingPreference::Management.failure()));
        }
    }

    fn change_lighting(&mut self, preference: LightingPreference, enabled: bool) {
        use LightingPreference::{Games, Management};
        if preference == Games && self.main.hardware.lighting_disabled {
            return;
        }
        // Revoke capture and game access before any disk I/O. A locked or
        // stale desktop file must not keep a live session running.
        if !enabled {
            if preference == Management {
                self.allow_startup_lighting = false;
            }
            for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
                if preference == Management {
                    app.set_lighting_management(false);
                } else {
                    app.stop_bridge();
                }
                app.devices.game_lighting = false;
            }
            self.chroma.set(false);
        }
        let saved = self.primary.run(|| match preference {
            Management => self.main.save_lighting_management(enabled),
            Games => self.main.save_game_lighting(enabled),
        });
        for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
            if saved {
                app.devices.lighting_retry = None;
                if preference == Management && enabled {
                    app.set_lighting_management(true);
                }
            } else if !enabled {
                app.devices.lighting_retry = Some(preference);
            }
        }
        if !saved && self.active.is_some() {
            self.foreground(|app| app.info(preference.failure()));
        }
    }
    fn show_detached_taps(&mut self) {
        if self.check_taps.is_empty() || self.foreground(|app| app.desk.message.is_some()) {
            return;
        }
        let devices = std::mem::take(&mut self.check_taps)
            .into_iter()
            .map(|(pid, number)| {
                let name = PRODUCTS
                    .get(&pid)
                    .map_or_else(|| format!("{pid:04X}"), |p| p.name.to_owned());
                format!("{name} ({number})")
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.foreground(|app| app.info(format!("{} · {devices}\n\n{}",
            tr("Check Snap Tap"), tr("The original connection or profile is no longer selected. Check the table manually."))));
    }

    fn synchronize(&mut self, ctx: &Context, allow_startup: bool) {
        #[cfg(target_os = "macos")]
        {
            let enabled = self.main.menu_temperatures();
            self.foreground(|app| {
                app.devices.menu_temperatures = enabled;
                let readings = if enabled && app.tray.is_some() && !app.stopped {
                    app.poll_temperatures(ctx);
                    app.temperatures.latest()
                } else {
                    Default::default()
                };
                if let Some(tray) = &app.tray {
                    tray.set_temperatures(readings);
                }
            });
        }
        let game_lighting = self.main.game_lighting_enabled();
        self.main.devices.game_lighting = game_lighting;
        if game_lighting {
            self.main.devices.api.reserve_chroma_port();
        } else {
            self.chroma.set(false);
        }
        // Collect badges only while setup is open. Each editor knows its own
        // physical route, selected profile and available desktop features.
        let setup = self.foreground(|app| app.welcome.is_some());
        let mut other_features = Vec::new();
        let root_available = self.main.inventory_available();
        let bluetooth_unavailable = self.main.devices.bluetooth_unavailable;
        let paired_checks = std::mem::take(&mut self.main.devices.paired_checks);
        let units = &self.main.hardware.units;
        let active = self.active;
        let mut retired_taps = Vec::new();
        self.peers.retain(|unit, app| {
            // Keep the original worker, but publish no cards or editable
            // profile rows from a previous Bluetooth observation.
            if unit.bluetooth && bluetooth_unavailable {
                app.devices.detached = true;
                if Some(*unit) != active {
                    Scope::Device(*unit).run(|| app.replies());
                }
                if app.hardware.connected.contains(&unit.pid) {
                    app.hardware
                        .refresh(Err("Bluetooth service unavailable".into()), false);
                    app.recheck_catalog_inventory();
                }
                return true;
            }
            let keep = Some(*unit) == active || units.contains(unit);
            if !keep {
                Scope::Device(*unit).run(|| {
                    #[cfg(windows)]
                    app.retire_hybrid_arrival(*unit);
                    app.stop_keyboard_blocks();
                    self.release_failed |= !app.stop_foreground_inputs_for_exit();
                    self.release_failed |= !app.stop_playback_for_exit();
                    // Revoke now, then inspect the result after Worker::drop
                    // has joined the original worker. Never use a replacement.
                    app.stop_native_taps();
                    let number = app.devices.current.map(|(_, n)| n);
                    for (_, lease) in std::mem::take(&mut app.game_keys.native_tap).into_values() {
                        retired_taps.push((number, lease));
                    }
                });
            }
            keep
        });
        for (number, lease) in retired_taps {
            if lease.status() != crate::catalog::onboard::actuation::priority::GateStatus::Done {
                self.release_failed = true;
                if let Some(number) = number {
                    self.check_taps.insert((lease.unit().pid, number));
                }
            }
        }
        self.main.devices.endpoints.clear();
        if units.is_empty() && self.peers.is_empty() {
            self.main.devices.cards.clear();
            if let Some(welcome) = &mut self.main.welcome {
                welcome.other_features.clear();
            }
            return;
        }
        let mut cards = Vec::new();
        for &unit in units {
            let recheck = root_available
                && self.main.hardware.inventory_current
                && paired_checks.contains(&unit)
                && self.peers.contains_key(&unit);
            let next = 1 + self.numbers.keys().filter(|k| k.pid == unit.pid).count();
            let launch =
                self.allow_startup_lighting && !self.numbers.contains_key(&unit.persistent());
            let number = *self.numbers.entry(unit.persistent()).or_insert(next);
            let app = self.peers.entry(unit).or_insert_with(|| {
                let mut app = Scope::Device(unit)
                    .run(|| App::secondary(ctx, self.main.artwork.clone(), unit, number));
                // Recreating a numbered editor on replug is not an app launch.
                if !launch {
                    app.studio.startup.clear();
                }
                let _ = app.worker.chroma.set(self.chroma.feed());
                app
            });
            app.set_lighting_management(!self.main.hardware.lighting_disabled);
            app.set_device_lighting(&self.main.hardware.lighting_excluded);
            app.devices.game_lighting = game_lighting;
            app.devices.lighting_retry = self.main.devices.lighting_retry;
            app.devices.device_lighting_unsaved = self.main.devices.device_lighting_unsaved;
            if Some(unit) != active {
                Scope::Device(unit).run(|| app.background(ctx, allow_startup));
                self.main
                    .desk
                    .cooling_alerts
                    .append(&mut app.desk.cooling_alerts);
            }
            if recheck {
                Scope::Device(unit).run(|| app.recheck_paired(unit));
            } else if unit.bluetooth
                && root_available
                && app.devices.detached
                && app.hardware.inventory_failed()
                && app.hardware.arrival(unit.pid) == Some(unit)
                && !app.stopped
                && !app.closing
            {
                // The dashboard recovered. Check this worker's existing
                // subscription without granting another paired scan.
                Scope::Device(unit).run(|| app.discover());
            }
            app.devices.detached = !root_available;
            if app.inventory_available() {
                if app.hardware.connected.is_empty() && !app.hardware.inventory_current {
                    // The primary saw this arrival before its first editor scan.
                    self.main.devices.endpoints.push(unit.pid);
                } else {
                    self.main.devices.endpoints.extend(app.local_endpoints());
                }
                if setup && Some(unit) != active {
                    Scope::Device(unit).run(|| app.collect_setup_features(&mut other_features));
                }
            }
            let mut pids = desktop::device_pids(&app.hardware);
            if pids.is_empty() && PRODUCTS[&unit.pid].variant != "Shared" {
                pids.push(unit.pid);
            }
            for pid in pids {
                if !PRODUCTS.contains_key(&pid) {
                    continue;
                }
                cards.push(Card {
                    unit,
                    pid,
                    number,
                    status: app.card_status(pid).to_owned(),
                    connection: app.hardware.inventory_connection(pid),
                    charge: Self::cached_charge(app, pid),
                });
            }
        }
        let primary = desktop::device_pids(&self.main.hardware);
        let primary_lighting = primary
            .iter()
            .filter_map(|&pid| {
                let actual = self
                    .main
                    .hardware
                    .dock_route(pid)
                    .map_or(pid, |route| route.pid);
                self.main.hardware.arrival(actual).map(|unit| (pid, unit))
            })
            .collect();

        if let Some(unit) = active {
            let app = self.peers.get_mut(&unit).unwrap();
            // A Blade may still be driving the fans in a background editor.
            app.desk
                .cooling_alerts
                .append(&mut self.main.desk.cooling_alerts);
            app.devices.detached = !root_available || !units.contains(&unit);
            app.devices
                .endpoints
                .clone_from(&self.main.devices.endpoints);
            app.devices.endpoints.extend(self.main.local_endpoints());
            if let Some(welcome) = &mut app.welcome {
                self.primary
                    .run(|| self.main.collect_setup_features(&mut other_features));
                welcome.other_features = other_features;
            }
            app.devices.primary = primary;
            app.devices.primary_lighting = primary_lighting;
            app.devices.cards.clone_from(&cards);
        } else if let Some(welcome) = &mut self.main.welcome {
            welcome.other_features = other_features;
        }
        self.main.devices.cards = cards;
    }
    fn navigate(&mut self, dest: Destination) {
        // An update prompt can open after a tab click in the same frame.
        if self.foreground(|a| a.navigation_blocked()) {
            return;
        }
        let (next, pid) = match dest {
            // A camera picker names a physical source even when it is
            // the only camera of this model. Never substitute by PID.
            #[cfg(any(windows, target_os = "linux"))]
            Destination::Camera(unit) => {
                let pid = unit.pid;
                let current = |app: &App| {
                    app.inventory_available()
                        && app.hardware.connected.contains(&pid)
                        && !app.hardware.radios.contains_key(&pid)
                        && app.hardware.arrival(pid) == Some(unit)
                };
                if unit.bluetooth
                    || unit == unit.persistent()
                    || !crate::catalog::camera::known(pid)
                    || !self.main.inventory_available()
                {
                    return;
                }
                if self.main.devices.card(unit, pid).is_some()
                    && self.main.hardware.units.contains(&unit)
                    && self.peers.get(&unit).is_some_and(|a| current(a))
                {
                    (Some(unit), Some(pid))
                } else if current(&self.main)
                    && !self.main.hardware.units.iter().any(|u| u.pid == pid)
                {
                    (None, Some(pid))
                } else {
                    return;
                }
            }
            Destination::History(next, forward) => {
                self.navigate_history(next, forward);
                return;
            }
            Destination::Device(unit, pid) | Destination::Setting(unit, pid, _) => {
                // Arrival can change between painting the card and processing
                // its click. Never redirect into a replacement or stale editor.
                if self.main.devices.card(unit, pid).is_none()
                    || !self.main.hardware.units.contains(&unit)
                    || !self.peers.contains_key(&unit)
                {
                    return;
                }
                (Some(unit), Some(pid))
            }
            Destination::Primary(pid) => (None, pid),
        };
        let origin = (next != self.active).then(|| self.foreground(App::keep_position));
        if !self.focus_workspace(next) {
            return;
        }
        self.foreground(|app| {
            app.enter_workspace(origin, |app| {
                if let Destination::Setting(_, pid, hit) = dest {
                    app.open_catalog_target(pid, Some(hit))
                } else if let Some(pid) = pid {
                    app.open_product(pid)
                } else {
                    app.go(Screen::Dashboard)
                }
            })
        });
    }
    fn navigate_history(&mut self, next: Option<Unit>, forward: bool) {
        let current = self
            .active
            .and_then(|unit| self.peers.get(&unit))
            .unwrap_or(&self.main);
        let Some(target) = current
            .desk
            .destination(forward)
            .filter(|l| l.workspace == next)
        else {
            return;
        };
        let editor = match next {
            None => Some(&self.main),
            Some(unit) => self
                .peers
                .get(&unit)
                .filter(|_| self.main.hardware.units.contains(&unit)),
        };
        if !editor.is_some_and(|app| target.available(app)) {
            self.foreground(|app| {
                app.desk.discard_destination(forward);
                app.info("Device changed");
            });
            return;
        }
        let origin = self.foreground(App::keep_position);
        if self.focus_workspace(next) {
            self.foreground(|app| app.jump_here(forward, Some(origin)));
        }
    }
    fn sync_desktop_access(&mut self) -> bool {
        self.sync_desktop_access_with(App::set_desktop_access)
    }
    fn sync_desktop_access_with(
        &mut self,
        set: impl Fn(&mut App, DesktopAccess) -> anyhow::Result<()>,
    ) -> bool {
        if self.active.is_some() {
            return true;
        }
        let retained = match self.main.hardware.units.as_slice() {
            [u] if self.allow_retained
                && !self.main.devices.desktop_unavailable
                && !self.main.hardware.inventory_failed()
                && !u.bluetooth
                && self.peers.get(u).is_some_and(|app| {
                    app.game_keys.can_retain_desktop()
                        && app.hardware.connected.contains(&u.pid)
                        && app.hardware.arrivals.get(&u.pid) == Some(u)
                })
                && self.main.can_delegate_keys() =>
            {
                Some(*u)
            }
            _ => None,
        };
        let mut error = None;
        // Release the old owner before authorizing any other workspace,
        // including when a replacement USB arrival uses the same port.
        for (&unit, app) in &mut self.peers {
            if Some(unit) != retained
                && !app.game_keys.desktop_hidden()
                && let Err(e) = Scope::Device(unit).run(|| set(app, DesktopAccess::Hidden))
            {
                error.get_or_insert(e);
            }
        }
        if let Some(unit) = retained.filter(|_| error.is_none()) {
            let reserved = self.main.enabled_shortcut_keys();
            let result = self
                .primary
                .run(|| set(&mut self.main, DesktopAccess::Hidden))
                .and_then(|()| {
                    Scope::Device(unit).run(|| {
                        set(
                            self.peers.get_mut(&unit).unwrap(),
                            DesktopAccess::Retained(reserved),
                        )
                    })
                });
            error = result.err();
        }
        if let Some(e) = error {
            self.allow_retained = false;
            // Drop queued actions from before the failed release. Do not
            // select another owner or let the tray start work this tick.
            self.main.shortcuts.suspend();
            self.main.shortcuts.playback_failed(format!("{e:#}"));
            self.main.halt_on_failure();
            return false;
        }
        if retained.is_none() {
            self.main.game_keys.select_workspace();
        }
        true
    }
    fn focus_workspace(&mut self, next: Option<Unit>) -> bool {
        if next == self.active {
            return true;
        }
        self.allow_retained = false;
        if !self.sync_desktop_access() {
            return false;
        }
        let released = self.foreground(|app| {
            app.clear_button_playback();
            app.stop_meter();
            let result = app.set_desktop_access(DesktopAccess::Hidden);
            app.shortcuts.suspend();
            let failed = app.halt_on_failure();
            if let Err(e) = result {
                app.info(format!("{e:#}"));
            } else if !failed {
                return true;
            }
            app.game_keys.select_workspace();
            false
        });
        if !released {
            return false;
        }
        if let Some(old) = self.active {
            self.main.swap_window(self.peers.get_mut(&old).unwrap());
        }
        if let Some(unit) = next {
            self.main.swap_window(self.peers.get_mut(&unit).unwrap());
        }
        self.active = next;
        self.foreground(|app| app.game_keys.select_workspace());
        true
    }
    fn poll_mic_stop(&mut self, ctx: &Context) {
        use crate::tray::{CaptureRequest, Tray};
        let close = ctx.input(|i| i.viewport().close_requested());
        let (request, to_tray) = self.foreground(|app| {
            let tray = app.tray.as_ref();
            let request = tray.and_then(Tray::capture_request);
            let to_tray = close && request.is_none() && tray.is_some_and(Tray::can_hide);
            (request, to_tray)
        });
        if close || request.is_some() {
            for app in std::iter::once(&mut self.main).chain(self.peers.values_mut()) {
                if !close && request == Some(CaptureRequest::StopAppMic) {
                    app.close_app_mic(false);
                } else {
                    app.close_live_inputs(to_tray);
                }
            }
        }
    }
    fn tray_choice(&mut self, item: crate::tray::Item) {
        // Open bypasses the profile switch checks, so guard even when the
        // menu points at the current editor. Show the existing dialog.
        if self.foreground(|a| a.modal_input_blocked()) {
            return;
        }
        if item.unit.is_some_and(|unit| {
            !self.main.hardware.units.contains(&unit) || !self.peers.contains_key(&unit)
        }) {
            self.foreground(|a| a.info("This device disconnected. Reopen the tray menu."));
            return;
        }
        let mut origin = None;
        if item.unit != self.active {
            // Reject a stale menu before abandoning any draft, changing
            // desktop input ownership or selecting a different editor.
            let current = if let Some(unit) = item.unit {
                Scope::Device(unit).run(|| self.peers[&unit].current_tray_item(&item))
            } else {
                self.primary.run(|| self.main.current_tray_item(&item))
            };
            if !current {
                self.foreground(|a| a.info("The device or profile changed. Reopen the tray menu."));
                return;
            }
            let dest = if let Some(unit) = item.unit {
                Destination::Device(unit, item.pid)
            } else {
                Destination::Primary(Some(item.pid))
            };
            if !self.foreground(|app| {
                app.change_device(dest);
                app.devices.next.take() == Some(dest)
            }) {
                return;
            }
            origin = Some(self.foreground(App::keep_position));
            if !self.focus_workspace(item.unit) {
                return;
            }
        }
        self.foreground(|app| app.enter_workspace(origin, |app| app.choose_tray_item(item)));
    }
    fn tray_choices(&mut self) {
        if let Some(item) =
            self.foreground(|a| a.tray.as_ref().and_then(crate::tray::Tray::take_item))
        {
            self.tray_choice(item);
            self.foreground(|a| a.show_tray_prompt());
        }
        if self.foreground(|a| {
            a.tray.is_none()
                || a.switching
                    .last_menu
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        }) {
            return;
        }
        let mut items = self.primary.run(|| self.main.tray_items());
        for (&unit, app) in &self.peers {
            if self.main.hardware.units.contains(&unit) {
                items.extend(Scope::Device(unit).run(|| app.tray_items()));
            }
        }
        self.foreground(|a| {
            a.switching.last_menu = Some(std::time::Instant::now());
            if let Some(tray) = &a.tray {
                tray.set_items(items);
            }
        });
    }
    // A docked mouse is listed under its cable product, but its cached values
    // belong to the paired route. Never associate those values with the dock.
    fn mouse_route(app: &App, pid: u16) -> u16 {
        app.hardware.dock_route(pid).map_or(pid, |r| r.id)
    }
    fn cached_charge(app: &App, pid: u16) -> Option<crate::catalog::Battery> {
        if app.stopped || app.hardware.inventory_failed() {
            return None;
        }
        match Screen::dedicated(pid) {
            Some(Screen::Pairing) => None,
            Some(_) => {
                let id = Self::mouse_route(app, pid);
                if app.online && app.pid == id {
                    app.snap.battery.map(|n| (n, app.snap.charging))
                } else {
                    app.hardware.route_charge(id)
                }
            }
            None => app.hardware.catalog_charge(pid),
        }
    }

    fn configure_chroma(&self) {
        if self.main.game_lighting_enabled() {
            let mut inventory = crate::chroma::Inventory::default();
            let mut seen = std::collections::BTreeSet::new();
            for app in
                std::iter::once(self.main.as_ref()).chain(self.peers.values().map(Box::as_ref))
            {
                app.sdk_devices(&mut inventory, &mut seen);
            }
            self.chroma
                .feed()
                .configure(inventory, self.main.game_rules());
        }
    }
    fn save_audio_changes(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.pointer.any_down())
            && let Some(sound) = self.foreground(|app| app.audio_route.take_changes())
        {
            let saved = self.primary.run(|| self.main.save_sound_settings(sound));
            self.foreground(|app| app.audio_route.saved(saved));
        }
    }
    /// The main library keeps the open tab of whichever device is in front.
    fn save_last_tab(&mut self, ctx: &Context, leaving: bool) {
        if let Some(place) = self.foreground(|app| app.take_last_tab(ctx, leaving))
            && !self.primary.run(|| self.main.save_last_tab(&place))
            && !leaving
        {
            self.foreground(App::retry_last_tab);
        }
    }
    fn poll_notices(&mut self, ctx: &Context) {
        let tray = self.foreground(|app| app.tray.is_some());
        let editors =
            std::iter::once(self.main.as_mut()).chain(self.peers.values_mut().map(Box::as_mut));
        if let Some(delivery) = self
            .notices
            .poll(ctx, tray, editors, std::time::Instant::now())
        {
            self.foreground(|app| {
                if let Some(tray) = &app.tray {
                    delivery.send(tray);
                }
            });
        }
    }
    pub(crate) fn tick(&mut self, ctx: &Context) -> bool {
        // Explicit Stop and Quit must work even if workspace actions are
        // blocked by a modal, pending writes, or a stalled device handoff.
        self.poll_mic_stop(ctx);
        if self.poll_lighting_transition(ctx) {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            return false;
        }
        if self.foreground(|app| app.closing) {
            self.save_last_tab(ctx, true);
            return self.finish_exit(ctx);
        }
        // Revoke a retained mapping before recording or dispatching any
        // newly enabled shortcuts. Recheck after inventory before peers run.
        if !self.sync_desktop_access() {
            // A stalled keyboard handoff must not leave a revoked API
            // token active even for one frame.
            self.main.devices.api.revoke();
            ctx.request_repaint();
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            return false;
        }
        let (closing, waiting, allow_startup) = self.foreground(|a| {
            a.tick(ctx);
            (a.closing, a.exit_after_io, !a.confirming_exit())
        });
        // Playback can finish opening in the tray. A hidden window gets
        // logic ticks but may never draw another frame before Exit.
        self.save_audio_changes(ctx);
        self.primary.run(|| self.main.save_draft(ctx));
        if closing || waiting || !allow_startup {
            self.main.automatic_audio.cancel();
            self.lighting_confirmation = None;
        }
        self.save_last_tab(ctx, closing);
        if closing {
            return self.finish_exit(ctx);
        }
        if !waiting {
            if self.active.is_some() {
                self.primary
                    .run(|| self.main.background(ctx, allow_startup));
            }
            if !self.sync_desktop_access() {
                self.main.devices.api.revoke();
                ctx.request_repaint();
                return false;
            }
            self.synchronize(ctx, allow_startup);
            // Even when a numbered editor owns the foreground, there is only
            // one OS default per direction and one worker checking priorities.
            let audio_ready =
                allow_startup && !self.peers.values().any(|app| app.blocks_automatic_audio());
            self.primary.run(|| {
                self.main
                    .poll_automatic_audio(ctx, audio_ready, &self.peers)
            });
            self.poll_notices(ctx);
            self.configure_chroma();
            let enabled = self.main.game_lighting_enabled();
            // Publish saved permissions and custom event names before the
            // first client can connect. Saving a clip never stops a session.
            let pending = self.foreground(|a| {
                a.poll_game_library(ctx, enabled);
                a.game_library_pending()
            });
            if enabled && !pending && !cfg!(test) {
                self.chroma.set(true);
            }
            self.synchronize_api(ctx);
            self.publish_api(ctx);
            self.tray_choices();
        } else {
            self.main.devices.api.revoke();
        }
        false
    }
}
impl eframe::App for Window {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }
    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        if self.exit_dialog(root.ctx()) || self.lighting_dialog(root.ctx()) {
            return;
        }
        self.show_detached_taps();
        #[cfg(windows)]
        let preferred = self.main.desktop_composition();
        let options = self.main.window_options();
        let sound = self.main.sound_settings();
        let rules = if self.foreground(|a| a.page == Screen::LightingSettings) {
            Some(self.main.game_rules().clone())
        } else {
            None
        };
        let audio_editor = self.active.filter(|unit| {
            self.peers
                .get(unit)
                .is_some_and(|a| a.page == Screen::AudioSettings)
        });
        if let Some(peer) = audio_editor.and_then(|unit| self.peers.get_mut(&unit)) {
            self.main.lend_audio_editor(peer);
        }
        let (next, lighting, tabs, language, request) = self.foreground(|a| {
            if let Some(rules) = rules {
                a.game_lights.rules = rules;
            }
            a.audio_route.sync(sound);
            a.devices.window = options;
            #[cfg(windows)]
            {
                a.devices.presentation.preferred = preferred;
                a.devices.presentation.active = frame.wgpu_render_state().is_some();
            }
            if let Some((unit, _)) = a.devices.current {
                root.push_id(unit, |ui| a.ui(ui, frame));
            } else {
                a.ui(root, frame);
            }
            (
                a.devices.next.take(),
                a.devices.lighting_request.take(),
                a.desk.tabs.take_changes(),
                a.devices.language_request.take(),
                a.devices.window_request.take(),
            )
        });
        if let Some(peer) = audio_editor.and_then(|unit| self.peers.get_mut(&unit)) {
            self.primary.run(|| self.main.reclaim_audio_editor(peer));
        }
        if self.foreground(|app| app.closing) {
            root.ctx().request_repaint();
            return;
        }
        self.save_audio_changes(root.ctx());
        if let Some(rules) = self.foreground(|app| app.game_lights.request.take()) {
            if self.primary.run(|| self.main.save_game_rules(rules)) {
                self.configure_chroma();
            } else if self.active.is_some() {
                self.foreground(|a| a.info("Could not save the game lighting preference."));
            }
            root.ctx().request_repaint();
        }
        if let Some(language) = language {
            if self.primary.run(|| self.main.save_language(language)) {
                self.main.translate_empty_macro(language);
                for window in self.peers.values_mut() {
                    window.translate_empty_macro(language);
                }
                language.activate();
                configure_fonts(root.ctx());
            } else if self.active.is_some() {
                self.foreground(|app| app.info("Could not save your language preference."));
            }
            root.ctx().request_repaint();
        }
        if let Some(closed) = tabs {
            if !self.primary.run(|| self.main.save_tab_visibility(closed)) && self.active.is_some()
            {
                self.foreground(|app| {
                    app.info("Could not save tab visibility for the next launch.")
                });
            }
            root.ctx().request_repaint();
        }
        // All independent device windows share the primary preference. Never
        // write it to a secondary device's isolated desktop settings file.
        #[cfg(windows)]
        if let Some(enabled) = self.foreground(|a| a.devices.presentation.request.take()) {
            if !self
                .primary
                .run(|| self.main.save_desktop_composition(enabled))
                && self.active.is_some()
            {
                self.foreground(|app| app.info("Could not save the display preference."));
            }
            root.ctx().request_repaint();
        }
        if let Some(request) = self.foreground(|a| a.devices.device_lighting_request.take()) {
            match request {
                DeviceLightingRequest::Change(unit, true) => {
                    self.change_device_lighting(unit, true)
                }
                DeviceLightingRequest::Change(unit, false) => self.begin_device_release(unit),
                DeviceLightingRequest::Reset(pid, unit) => self.confirm_reset(pid, unit),
                DeviceLightingRequest::Retry if self.main.devices.device_lighting_unsaved => {
                    self.persist_device_lighting(
                        self.main.hardware.lighting_excluded.clone(),
                        false,
                    );
                }
                DeviceLightingRequest::Retry => {}
            }
            root.ctx().request_repaint();
        }
        if let Some((preference, enabled)) = lighting {
            if preference == LightingPreference::Management && !enabled {
                self.begin_global_release();
            } else {
                self.change_lighting(preference, enabled);
            }
            root.ctx().request_repaint();
        }
        #[cfg(target_os = "macos")]
        if let Some(enabled) = self.foreground(|app| app.devices.menu_temperatures_request.take()) {
            if !self
                .primary
                .run(|| self.main.save_menu_temperatures(enabled))
                && self.active.is_some()
                && let Some(error) = self.main.desk.message.take()
            {
                self.foreground(|app| app.info(error));
            }
            root.ctx().request_repaint();
        }
        if let Some(options) = request {
            if !self.primary.run(|| self.main.save_window_options(options))
                && self.active.is_some()
                && let Some(error) = self.main.desk.message.take()
            {
                self.foreground(|app| app.info(error));
            }
            root.ctx().request_repaint();
        }
        if let Some(dest) = next {
            self.navigate(dest);
            root.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod cooling;
    mod desktop_inputs;

    fn offline_editor(
        window: &mut Window,
        ctx: &Context,
        unit: Unit,
    ) -> crate::worker::script::Script {
        let mut app = Box::new(App::with_art(ctx, window.main.artwork.clone()));
        let (worker, peer) = Worker::scripted();
        app.worker = worker;
        app.devices.current = Some((unit, window.peers.len() + 1));
        app.hardware.inventory_current = true;
        window.peers.insert(unit, app);
        peer
    }

    #[test]
    fn bluetooth_outage_keeps_editors_but_only_publishes_verified_connections() {
        use crate::worker::Inventory;
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let (worker, primary) = Worker::scripted();
        window.main.worker = worker;
        let first = Unit::paired(0x025b, b"first");
        let second = Unit::paired(first.pid, b"second");
        let receiver = Unit::new(DONGLE, b"receiver", 1);
        let peer = offline_editor(&mut window, &ctx, first);
        let twin = offline_editor(&mut window, &ctx, second);
        let _other = offline_editor(&mut window, &ctx, receiver);
        let cable = |arrival| Unit::new(0x025a, b"cable", arrival);
        let connected = Inventory {
            usb: vec![first.pid],
            arrivals: [(first.pid, first)].into(),
            ..Default::default()
        };
        peer.deliver(None, Reply::Products(Ok(connected.clone()), false));
        let observe = |window: &mut Window, units, bluetooth_unavailable, arrival| {
            let usb = cable(arrival);
            let scan = Inventory {
                bluetooth_unavailable,
                usb: vec![usb.pid],
                arrivals: [(usb.pid, usb)].into(),
                units,
                ..Default::default()
            };
            primary.deliver(None, Reply::Products(Ok(scan), false));
            window.main.replies();
            window.synchronize(&ctx, false);
        };
        observe(&mut window, vec![first, second, receiver], false, 1);
        assert_eq!(
            window.peers[&first].hardware.profile_connection(0x025a),
            Some(first.pid)
        );
        for arrival in [2, 3] {
            observe(&mut window, vec![], true, arrival);
            assert!(window.main.inventory_available());
            assert_eq!(window.main.hardware.arrival(0x025a), Some(cable(arrival)));
            assert!(!window.peers.contains_key(&receiver));
            assert!(window.peers.contains_key(&second));
            assert!(window.main.devices.cards.is_empty());
            let held = &window.peers[&first];
            assert!(!held.inventory_available());
            assert!(held.hardware.connected.is_empty());
            assert!(held.local_endpoints().next().is_none());
            assert!(peer.next_request().is_none());
        }
        observe(&mut window, vec![first, second], false, 3);
        assert!(
            twin.next_request().is_none(),
            "No new scan for an offline worker"
        );
        let Some((id, Job::Discover, _)) = peer.next_request() else {
            panic!("Expected a check on the original worker");
        };
        assert!(!window.peers[&first].inventory_available());
        peer.deliver(Some(id), Reply::Products(Ok(connected), true));
        window.synchronize(&ctx, false);
        assert!(window.peers[&first].inventory_available());
        assert_eq!(
            window.peers[&first].hardware.profile_connection(0x025a),
            Some(first.pid)
        );
        assert!(peer.next_request().is_none());
        observe(&mut window, vec![first], false, 3);
        assert!(!window.peers.contains_key(&second));
    }

    #[test]
    fn explicit_paired_scan_rechecks_an_existing_offline_editor() {
        use crate::worker::Inventory;
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let (worker, primary) = Worker::scripted();
        window.main.worker = worker;
        let unit = Unit::paired(0x00e9, b"first");
        let peer = offline_editor(&mut window, &ctx, unit);
        let scan = Inventory {
            units: vec![unit],
            ..Default::default()
        };
        let rescan = |window: &mut Window| {
            window.main.send(Job::ScanBluetooth);
            let Some((id, Job::ScanBluetooth, _)) = primary.next_request() else {
                panic!("Expected a paired scan");
            };
            primary.deliver(Some(id), Reply::Products(Ok(scan.clone()), true));
            window.main.replies();
            window.synchronize(&ctx, false);
        };
        rescan(&mut window);
        let Some((id, Job::RecheckBluetooth(target), None)) = peer.next_request() else {
            panic!("Expected a recheck on the offline editor's worker");
        };
        assert_eq!(target, unit);
        rescan(&mut window);
        assert!(peer.next_request().is_none(), "Already checking");
        peer.deliver(Some(id), Reply::Error("offline".into()));
        window.synchronize(&ctx, false);
        assert!(window.peers[&unit].scan.is_none());
        assert_ne!(
            window.peers[&unit].hardware.message,
            "Checking paired Bluetooth devices…"
        );
        assert!(peer.next_request().is_none(), "No automatic retry");
        rescan(&mut window);
        let Some((id, Job::RecheckBluetooth(_), _)) = peer.next_request() else {
            panic!("Expected an explicit retry");
        };
        let connected = Inventory {
            usb: vec![unit.pid],
            arrivals: [(unit.pid, unit)].into(),
            ..Default::default()
        };
        peer.deliver(Some(id), Reply::Products(Ok(connected), true));
        window.synchronize(&ctx, false);
        assert!(window.peers[&unit].hardware.connected.contains(&unit.pid));
        rescan(&mut window);
        assert!(peer.next_request().is_none(), "Keep the live subscription");
    }

    #[test]
    fn paired_retry_needs_its_own_success_and_exact_offline_unit() {
        use crate::worker::Inventory;
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let (worker, primary) = Worker::scripted();
        window.main.worker = worker;
        let unit = Unit::paired(0x00e9, b"first");
        let other = Unit::paired(unit.pid, b"second");
        let usb = Unit::new(DONGLE, b"usb", 1);
        let peer = offline_editor(&mut window, &ctx, unit);
        let twin = offline_editor(&mut window, &ctx, other);
        let receiver = offline_editor(&mut window, &ctx, usb);
        let scan = Inventory {
            units: vec![unit, other, usb],
            ..Default::default()
        };
        window.main.discover();
        let Some((id, Job::Discover, _)) = primary.next_request() else {
            panic!("Expected a USB refresh");
        };
        primary.deliver(Some(id), Reply::Products(Ok(scan.clone()), true));
        window.main.replies();
        window.synchronize(&ctx, false);
        assert!(peer.next_request().is_none());
        window.main.send(Job::ScanBluetooth);
        let (failed, _, _) = primary.next_request().unwrap();
        primary.deliver(None, Reply::Products(Ok(scan.clone()), false));
        primary.deliver(
            Some(failed),
            Reply::Products(Err("unavailable".into()), true),
        );
        window.main.replies();
        window.synchronize(&ctx, false);
        assert!(peer.next_request().is_none());
        window.main.send(Job::ScanBluetooth);
        let Some((id, Job::ScanBluetooth, _)) = primary.next_request() else {
            panic!("Expected a paired scan");
        };
        let verified = Inventory {
            units: vec![unit, usb],
            ..Default::default()
        };
        primary.deliver(Some(id), Reply::Products(Ok(verified), true));
        // A later inventory cannot expand the completed scan's scope.
        primary.deliver(None, Reply::Products(Ok(scan), false));
        window.main.replies();
        window.synchronize(&ctx, false);
        assert!(matches!(
            peer.next_request(),
            Some((_, Job::RecheckBluetooth(target), None)) if target == unit
        ));
        assert!(twin.next_request().is_none());
        assert!(receiver.next_request().is_none());
    }

    #[test]
    fn detached_keyboard_warning_survives_an_existing_dialog_and_is_delivered_once() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        window.main.info("previous");
        window.check_taps.insert((0x02A6, 2));
        window.show_detached_taps();
        assert_eq!(window.main.desk.message.take().as_deref(), Some("previous"));
        window.show_detached_taps();
        let message = window.main.desk.message.take().unwrap();
        assert!(message.contains(PRODUCTS[&0x02A6].name));
        assert!(message.contains("(2)"));
        assert!(message.contains(tr("Check Snap Tap")));
        window.show_detached_taps();
        assert!(window.main.desk.message.is_none());
    }

    #[test]
    fn a_route_opened_in_the_tray_is_saved_without_another_painted_frame() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let (worker, _script) = crate::worker::Worker::scripted();
        window.main.worker = worker;
        window.main.test_desktop(&dir);
        window.main.tray = Some(crate::tray::Tray::mock(&ctx, true, false));
        let opened = window
            .main
            .audio_route
            .simulate_opened_route([2; 32], [1; 32]);
        assert_ne!(window.main.sound_settings(), opened);
        let input = RawInput {
            focused: false,
            ..Default::default()
        };
        let _ = ctx.run_logic(&input, |ctx| assert!(!window.tick(ctx)));
        assert!(window.main.audio_route.take_changes().is_none());
        window.main.test_desktop(&dir);
        assert_eq!(window.main.sound_settings(), opened);
    }

    #[test]
    fn window_preferences_from_a_second_editor_are_saved_on_the_primary() {
        use eframe::App as _;

        let ctx = Context::default();
        configure(&ctx);
        let main = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let unit = Unit::new(0xc4, b"second", 1);
        let mut window = Window::create(|| App::workspace(&ctx));
        window.main.test_desktop(&main);
        let mut secondary = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
        secondary.devices.current = Some((unit, 2));
        secondary.test_desktop(&other);
        window.peers.insert(unit, secondary);
        window.focus_workspace(Some(unit));
        let mut frame = eframe::Frame::_new_kittest();
        for show in [false, true] {
            let options = WindowOptions {
                start_in_tray: !show,
                reopen_last_tab: show,
                show_changelog_after_updates: show,
                changelog_devices_expanded: show,
            };
            window.foreground(|app| app.devices.window_request = Some(options));
            offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
            assert!(!other.path().join("desktop.json").exists());
            window.main.test_desktop(&main);
            assert_eq!(window.main.window_options(), options);
            offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
            window.foreground(|app| {
                assert_eq!(app.window_options(), options);
                assert!(app.devices.window_request.is_none());
            });
        }
        let path = main.path().join("desktop.json");
        let concurrent = br#"{"hide_notices":true}"#;
        std::fs::write(&path, concurrent).unwrap();
        window.foreground(|app| {
            app.desk.message = None;
            app.devices.window_request = Some(WindowOptions::default());
        });
        offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
        assert!(window.peers[&unit].desk.message.is_some());
        assert!(window.main.window_options().show_changelog_after_updates);
        assert!(!other.path().join("desktop.json").exists());
        assert_eq!(std::fs::read(path).unwrap(), concurrent);
    }

    #[test]
    fn a_device_opt_out_survives_a_failed_save_and_can_be_retried_unplugged() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("desktop.json");
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        window.main.test_desktop(&dir);
        let pid = 0xc4;
        let unit = Unit::new(pid, b"primary", 1);
        let peer = Unit::new(pid, b"second", 1);
        window.main.hardware.arrivals.insert(pid, unit);
        window.main.hardware.units.push(peer);
        let mut editor = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
        editor.devices.current = Some((peer, 1));
        window.peers.insert(peer, editor);
        window.active = Some(peer);

        let lock = crate::storage::lock(&file).unwrap();
        window.change_device_lighting(unit, false);
        window.change_device_lighting(unit, true);
        for app in [&window.main, &window.peers[&peer]] {
            assert!(app.devices.device_lighting_unsaved);
            assert_eq!(app.hardware.lighting_excluded, [unit.folder()].into());
        }
        drop(lock);
        window.main.hardware.arrivals.clear();
        window.persist_device_lighting(window.main.hardware.lighting_excluded.clone(), false);
        for app in [&window.main, &window.peers[&peer]] {
            assert!(!app.devices.device_lighting_unsaved);
        }
        let mut restarted = App::workspace(&ctx);
        restarted.test_desktop(&dir);
        assert_eq!(restarted.hardware.lighting_excluded, [unit.folder()].into());
        let replacement = Unit::new(pid, b"primary", 2);
        window.main.hardware.arrivals.insert(pid, replacement);
        window.change_device_lighting(unit, true);
        assert!(window.main.hardware.lighting_opted_out(pid));
        window.change_device_lighting(replacement, true);
        assert!(!window.main.hardware.lighting_opted_out(pid));
    }

    #[test]
    fn a_locked_desktop_cannot_keep_lighting_running_and_save_can_be_retried() {
        use LightingPreference::{Games, Management};
        for preference in [Management, Games] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("desktop.json");
            let ctx = Context::default();
            let mut window = Window::create(|| App::workspace(&ctx));
            window.main.test_desktop(&dir);
            let unit = Unit::new(0xc4, b"peer", 1);
            let mut peer = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            peer.devices.current = Some((unit, 1));
            let _ = peer.worker.chroma.set(window.chroma.feed());
            assert!(peer.room_feed().is_none());
            window.peers.insert(unit, peer);
            window.main.hardware.units.push(unit);
            window.active = Some(unit);
            window.change_lighting(Games, true);
            window.synchronize(&ctx, true);
            assert!(window.peers[&unit].devices.game_lighting);
            assert!(window.peers[&unit].room_feed().is_some());
            assert!(window.main.room_feed().is_some());
            let previous = std::fs::read(&file).unwrap();
            let lock = crate::storage::lock(&file).unwrap();
            window.change_lighting(preference, false);
            assert_eq!(window.allow_startup_lighting, preference != Management);
            assert_eq!(
                window.peers[&unit].desk.message.as_deref(),
                Some(preference.failure())
            );
            for _ in 0..2 {
                for app in [&window.main, &window.peers[&unit]] {
                    assert_eq!(app.hardware.lighting_disabled, preference == Management);
                    assert!(!app.devices.game_lighting);
                    assert!(app.room_feed().is_none());
                    assert_eq!(app.devices.lighting_retry, Some(preference));
                }
                assert!(!window.main.game_lighting_enabled());
                window.synchronize(&ctx, true);
            }
            // Even when the cache still says "on", a failed save cannot
            // authorize another listener or undo the runtime opt-out.
            window.change_lighting(preference, true);
            assert!(!window.main.game_lighting_enabled());
            assert_eq!(window.main.devices.lighting_retry, Some(preference));
            assert_eq!(std::fs::read(&file).unwrap(), previous);
            drop(lock);
            // The retry repeats the opt-out. No permission is re-enabled.
            let retry = window.peers[&unit].devices.lighting_retry.unwrap();
            window.change_lighting(retry, false);
            window.synchronize(&ctx, true);
            for app in [&window.main, &window.peers[&unit]] {
                assert_eq!(app.hardware.lighting_disabled, preference == Management);
                assert!(!app.devices.game_lighting && app.devices.lighting_retry.is_none());
            }
            let data: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            assert_eq!(data["manage_lighting"], preference != Management);
            assert_eq!(data["game_lighting"], false);
            // Enabling, unlike disabling, needs a successful save first.
            let lock = crate::storage::lock(&file).unwrap();
            window.change_lighting(preference, true);
            assert_eq!(
                window.main.hardware.lighting_disabled,
                preference == Management
            );
            assert!(!window.main.game_lighting_enabled());
            drop(lock);
            window.change_lighting(preference, true);
            assert!(!window.main.hardware.lighting_disabled);
            assert_eq!(window.allow_startup_lighting, preference != Management);
            assert_eq!(window.main.game_lighting_enabled(), preference == Games);
        }
    }

    #[test]
    fn re_enabling_device_lighting_does_not_restore_a_failed_game_opt_out() {
        use LightingPreference::{Games, Management};
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        window.main.test_desktop(&dir);
        window.change_lighting(Games, true);
        assert!(window.main.game_lighting_enabled());
        let lock = crate::storage::lock(&dir.path().join("desktop.json")).unwrap();
        window.change_lighting(Management, false);
        window.change_lighting(Games, true);
        assert!(!window.main.game_lighting_enabled());
        drop(lock);
        window.change_lighting(Management, true);
        assert!(!window.main.hardware.lighting_disabled);
        assert!(window.main.devices.lighting_retry.is_none());
        assert!(!window.main.game_lighting_enabled());
    }

    #[cfg(windows)]
    #[test]
    fn desktop_composition_changes_from_another_editor_stay_window_wide() {
        use eframe::App as _;

        let ctx = Context::default();
        configure(&ctx);
        let main = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let unit = Unit::new(0xc4, b"second", 1);
        let mut window = Window::create(|| App::workspace(&ctx));
        window.main.test_desktop(&main);
        let mut secondary = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
        secondary.devices.current = Some((unit, 2));
        secondary.test_desktop(&other);
        window.peers.insert(unit, secondary);
        window.focus_workspace(Some(unit));
        let mut frame = eframe::Frame::_new_kittest();
        for enabled in [true, false] {
            window.foreground(|a| a.devices.presentation.request = Some(enabled));
            offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
            assert!(!other.path().join("desktop.json").exists());
            window.main.test_desktop(&main);
            assert_eq!(window.main.desktop_composition(), enabled);
            offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
            window.foreground(|a| {
                assert_eq!(a.devices.presentation.preferred, enabled);
                assert!(!a.devices.presentation.active);
            });
        }
    }

    #[test]
    fn changing_language_from_a_second_device_only_updates_the_main_preferences() {
        use eframe::App as _;

        let ctx = Context::default();
        configure(&ctx);
        let main = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let unit = Unit::new(0xc4, b"second", 1);
        let mut window = Window::create(|| App::workspace(&ctx));
        window.main.test_desktop(&main);
        let mut secondary = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
        secondary.devices.current = Some((unit, 2));
        secondary.test_desktop(&other);
        secondary.devices.language_request = Some(Language::Japanese);
        window.peers.insert(unit, secondary);
        window.focus_workspace(Some(unit));
        let mut frame = eframe::Frame::_new_kittest();
        offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
        assert_eq!(Language::current(), Language::Japanese);
        assert!(!other.path().join("desktop.json").exists());
        window.focus_workspace(None);
        window.main.test_desktop(&main);
        assert_eq!(
            window.main.initial_language(|| unreachable!()),
            Language::Japanese
        );
        Language::English.activate();
    }

    #[test]
    fn physical_switch_waits_for_an_unsaved_assignment() {
        let mut app = App::workspace(&Context::default());
        app.page = Screen::Customize;
        app.desk.assignment = true;
        app.desk.changes.note(&app.action, None, true, true);
        let unit = Unit::new(0xc4, b"right", 1);
        app.change_device(Destination::Device(unit, unit.pid));
        assert!(app.assignment_pending() && app.desk.changes.asking());
        assert!(app.devices.next.is_none());
    }
    #[test]
    fn only_switching_workspaces_releases_the_previous_hotkeys() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let unit = Unit::new(0xc4, b"right", 1);
        window.peers.insert(
            unit,
            Box::new(App::with_art(&ctx, window.main.artwork.clone())),
        );
        // Marker for the current registry, without reserving any real keys.
        let key = crate::hotkeys::Chord {
            usage: 104,
            mods: 0,
        };
        window
            .main
            .shortcuts
            .registry
            .errors
            .insert(key, "primary".into());
        window.focus_workspace(None);
        assert!(window.main.shortcuts.registry.errors.contains_key(&key));
        window.focus_workspace(Some(unit));
        assert!(window.main.shortcuts.registry.errors.is_empty());
        window.foreground(|app| {
            app.shortcuts
                .registry
                .errors
                .insert(key, "secondary".into());
        });
        window.focus_workspace(Some(unit));
        assert!(
            window.peers[&unit]
                .shortcuts
                .registry
                .errors
                .contains_key(&key)
        );
        window.focus_workspace(None);
        assert!(window.peers[&unit].shortcuts.registry.errors.is_empty());
    }

    #[test]
    fn tray_open_cannot_navigate_behind_a_confirmation_in_the_current_workspace() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0xc4;
        window.main.hardware.discovered(Ok(vec![pid]));
        window
            .main
            .hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 1));
        let open = window
            .main
            .tray_items()
            .into_iter()
            .find(|row| row.action == crate::tray::Action::Open)
            .unwrap();
        window.main.confirmation = Some(Job::StopPairing);
        window.tray_choice(open.clone());
        assert!(window.main.page == Screen::Dashboard);
        assert!(window.main.confirmation.take().is_some());
        window.tray_choice(open);
        assert!(window.main.page == Screen::Product);
    }

    #[test]
    fn primary_tray_rows_expire_before_switching_workspaces_or_opening_an_editor() {
        use crate::tray::Action;
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let (worker, script) = Worker::scripted();
        window.main.worker = worker;
        let pid = 0xc4;
        let first = Unit::new(pid, b"left", 1);
        let peer = Unit::new(0xe8, b"other", 1);
        let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
        app.devices.current = Some((peer, 1));
        window.peers.insert(peer, app);
        window.main.hardware.units = vec![peer];
        window.main.hardware.discovered(Ok(vec![pid]));
        window.main.hardware.arrivals.insert(pid, first);
        window
            .main
            .library
            .products
            .entry(PRODUCTS[&pid].model)
            .or_default();
        let rows = window.main.tray_items();
        assert!(
            rows.iter()
                .any(|row| matches!(row.action, Action::Local { .. }))
        );
        assert!(rows.iter().any(|row| row.action == Action::Open));
        for language in Language::ALL {
            language.activate();
            assert!(rows.iter().all(|row| window.main.current_tray_item(row)));
        }
        Language::English.activate();
        window.focus_workspace(Some(peer));
        for next in [Unit::new(pid, b"left", 2), Unit::new(pid, b"right", 3)] {
            window.main.hardware.arrivals.insert(pid, next);
            for row in &rows {
                assert!(row.unit.is_none() && row.arrival == Some(first));
                window.tray_choice(row.clone());
                assert_eq!(window.active, Some(peer));
                assert_eq!(
                    window
                        .peers
                        .get_mut(&peer)
                        .unwrap()
                        .desk
                        .message
                        .take()
                        .as_deref(),
                    Some("The device or profile changed. Reopen the tray menu.")
                );
                assert!(script.next_request().is_none());
            }
        }
        window.main.hardware.arrivals.clear();
        assert!(window.main.tray_items().is_empty());
    }

    #[test]
    fn tray_selection_is_scoped_to_the_exact_unit_and_arrival() {
        use crate::tray::Action;
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0xc4;
        let first = Unit::new(pid, b"left", 1);
        let second = Unit::new(pid, b"right", 2);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, i + 1));
            app.hardware.discovered(Ok(vec![pid]));
            app.hardware.arrivals.insert(pid, unit);
            app.library
                .products
                .entry(PRODUCTS[&pid].model)
                .or_default();
            window.peers.insert(unit, app);
        }
        window.main.hardware.units = vec![first, second];
        let choice = |unit| {
            window.peers[&unit]
                .tray_items()
                .into_iter()
                .find(|i| matches!(i.action, Action::Local { .. }))
                .unwrap()
        };
        let (a, b) = (choice(first), choice(second));
        assert!(!a.same_device(&b));
        window.main.welcome = Some(crate::ui::welcome::Welcome::new());
        window.tray_choice(b.clone());
        assert_eq!(window.active, None);
        assert!(window.main.welcome.take().is_some());
        window.tray_choice(b);
        assert_eq!(window.active, Some(second));
        assert!(window.peers[&second].live_catalog_profile(pid));
        assert!(!window.peers[&first].live_catalog_profile(pid));
        window.main.hardware.units[0] = Unit::new(pid, b"left", 3);
        window.tray_choice(a);
        assert_eq!(window.active, Some(second));
        assert!(window.peers[&second].desk.message.is_some());
    }

    #[test]
    fn setup_uses_each_editors_route_and_forgets_failed_or_detached_arrivals() {
        use crate::ui::style::FeatureDisclosure as Badge;
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let cable = Unit::new(0xaa, b"cable", 1);
        let dock = Unit::new(0xa4, b"dock", 2);
        let direct = Unit::new(0xab, b"radio", 3);
        let twin = Unit::new(0xab, b"twin", 4);
        for (unit, number) in [(cable, 1), (dock, 1), (direct, 2), (twin, 3)] {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, number));
            app.hardware.discovered(Ok(if unit == dock {
                vec![dock.pid, direct.pid]
            } else {
                vec![unit.pid]
            }));
            app.hardware.inventory_current = true;
            if unit == dock {
                app.hardware.radios.insert(direct.pid, dock.pid);
            }
            window.peers.insert(unit, app);
        }
        window.main.hardware.units = vec![cable, dock, direct, twin];
        window.main.welcome = Some(welcome::Welcome::new());
        window.synchronize(&ctx, true);
        let features = &window.main.welcome.as_ref().unwrap().other_features;
        let dimming = |pid, receiver, badge| {
            features
                .iter()
                .find(|entry| {
                    entry.pid == pid
                        && entry.receiver == receiver
                        && entry.rows.contains(&("Smart Dimming", badge))
                })
                .unwrap()
                .number
        };
        assert_eq!(
            dimming(cable.pid, None, Badge::UNOFFICIAL_NATIVE_BETA),
            Some(1)
        );
        assert_eq!(
            dimming(direct.pid, Some(dock.pid), Badge::UNOFFICIAL_NATIVE_BETA),
            Some(1)
        );
        // Both USB dongles expose the same software fallback.
        assert_eq!(
            dimming(direct.pid, None, Badge::software_dimming(0xaa)),
            None
        );
        assert_eq!(features.iter().filter(|e| e.pid == direct.pid).count(), 2);
        assert_eq!(
            window
                .main
                .connected_products()
                .iter()
                .filter(|p| p.pid == direct.pid)
                .count(),
            1
        );
        assert!(window.peers.values().all(|app| app.pending.is_none()));

        // A failed peer scan must not be mistaken for a pending first scan.
        window
            .peers
            .get_mut(&cable)
            .unwrap()
            .hardware
            .refresh(Err("offline".into()), false);
        window.synchronize(&ctx, true);
        assert!(
            !window
                .main
                .connected_products()
                .iter()
                .any(|p| p.pid == cable.pid)
        );
        assert!(
            !window
                .main
                .welcome
                .as_ref()
                .unwrap()
                .other_features
                .iter()
                .any(|e| e.pid == cable.pid)
        );
        // Retain editors on a root scan error without claiming their endpoints.
        window.main.hardware.refresh(Err("offline".into()), false);
        window.synchronize(&ctx, true);
        assert!(window.main.connected_products().is_empty());
        assert!(
            window
                .main
                .welcome
                .as_ref()
                .unwrap()
                .other_features
                .is_empty()
        );
        assert_eq!(window.peers.len(), 4);
    }

    #[test]
    fn setup_in_a_retained_editor_uses_the_primary_route_after_unplug() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let unit = Unit::new(0xab, b"detached", 1);
        let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
        app.devices.current = Some((unit, 1));
        app.hardware.discovered(Ok(vec![unit.pid]));
        app.welcome = Some(welcome::Welcome::new());
        window.peers.insert(unit, app);
        window.active = Some(unit);
        window.main.hardware.discovered(Ok(vec![0xaa]));
        window.synchronize(&ctx, true);
        let app = &window.peers[&unit];
        assert!(app.local_endpoints().next().is_none());
        assert_eq!(
            app.connected_products()
                .iter()
                .map(|p| p.pid)
                .collect::<Vec<_>>(),
            [0xaa]
        );
        let features = &app.welcome.as_ref().unwrap().other_features;
        assert_eq!(features.len(), 1);
        assert_eq!(features[0].pid, 0xaa);
        assert_eq!(features[0].number, None);
        assert!(app.pending.is_none() && window.main.pending.is_none());
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn camera_picker_follows_numbered_cards_but_rejects_stale_or_replaced_arrivals() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let first = Unit::new(0xe0b, b"left", 1);
        let second = Unit::new(0xe0b, b"right", 2);
        let solo = Unit::new(0xe05, b"solo", 3);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, i + 1));
            app.hardware.discovered(Ok(vec![unit.pid]));
            app.hardware.arrivals.insert(unit.pid, unit);
            window.peers.insert(unit, app);
        }
        window.main.hardware.discovered(Ok(vec![solo.pid]));
        window.main.hardware.arrivals.insert(solo.pid, solo);
        window.main.hardware.units = vec![first, second];
        window.synchronize(&ctx, true);
        for unit in [first, second] {
            window.navigate(Destination::Camera(unit));
            assert_eq!(window.active, Some(unit));
            window.foreground(|app| {
                assert!(app.product.opened(unit.pid));
                assert_eq!(app.hardware.arrival(unit.pid), Some(unit));
                assert!(app.pending.is_none());
            });
        }
        window.main.hardware.units.retain(|u| *u != first);
        window.navigate(Destination::Camera(first));
        assert_eq!(window.active, Some(second));
        let replacement = Unit::new(solo.pid, b"solo", 8);
        window.main.hardware.arrivals.insert(solo.pid, replacement);
        window.navigate(Destination::Camera(solo));
        assert_eq!(window.active, Some(second));
        window.navigate(Destination::Camera(replacement));
        assert_eq!(window.active, None);
        assert!(window.main.product.opened(solo.pid));
    }

    #[test]
    fn window_history_returns_to_the_same_workspace_and_never_redirects_a_replug() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0x00c4;
        let first = Unit::new(pid, b"left", 1);
        let second = Unit::new(pid, b"right", 1);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, i + 1));
            app.hardware.discovered(Ok(vec![pid]));
            app.hardware.arrivals.insert(pid, unit);
            window.peers.insert(unit, app);
        }
        window.main.hardware.units = vec![first, second];
        window.synchronize(&ctx, true);
        window.main.go(Screen::Macro);
        window.main.editor.view = 1;
        window.navigate(Destination::Device(first, pid));
        let position = window.foreground(|app| {
            app.open_performance(&PRODUCTS[&pid]);
            app.product.position().unwrap()
        });
        window.navigate(Destination::Device(second, pid));
        let jump = |w: &mut Window, forward| {
            let target = w.foreground(|app| {
                app.jump(forward);
                app.devices.next.take()
            });
            if let Some(target) = target {
                w.navigate(target);
            }
        };
        window.foreground(|a| a.seq.steps.push(Step::Delay(7)));
        jump(&mut window, false);
        assert_eq!(window.active, Some(second));
        window.foreground(|a| {
            assert!(a.desk.message.take().unwrap().contains("Save or discard"));
            a.seq.steps.clear();
        });
        jump(&mut window, false);
        assert_eq!(window.active, Some(first));
        assert_eq!(window.foreground(|a| a.product.position()), Some(position));
        jump(&mut window, false);
        assert_eq!(window.active, None);
        assert_eq!(window.main.page, Screen::Macro);
        assert_eq!(window.main.editor.view, 1);
        jump(&mut window, true);
        assert_eq!(window.active, Some(first));
        assert_eq!(window.foreground(|a| a.product.position()), Some(position));
        jump(&mut window, true);
        assert_eq!(window.active, Some(second));
        let target = window.foreground(|a| {
            a.jump(false);
            a.devices.next.take().unwrap()
        });
        window.main.hardware.units[0] = Unit::new(pid, b"left", 2);
        window.navigate(target);
        assert_eq!(window.active, Some(second));
        assert_eq!(
            window.foreground(|a| a.desk.message.take()).as_deref(),
            Some("Device changed")
        );
        jump(&mut window, false);
        assert_eq!(window.active, None);
        assert_eq!(window.main.page, Screen::Macro);
    }

    #[test]
    fn the_last_tab_of_a_numbered_device_opens_its_section_without_a_dialog() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0x00c4;
        let first = Unit::new(pid, b"left", 1);
        let second = Unit::new(pid, b"right", 1);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, i + 1));
            app.hardware.discovered(Ok(vec![pid]));
            app.hardware.arrivals.insert(pid, unit);
            window.peers.insert(unit, app);
        }
        window.main.hardware.units = vec![first, second];
        window.synchronize(&ctx, true);
        let place = serde_json::json!({
            "tab": format!("unit-{}-{:04x}", second.folder(), PRODUCTS[&pid].model),
            "page": Screen::Product as usize, "device": [1, 0, 0]
        });
        let mut options = window.main.window_options();
        options.reopen_last_tab = true;
        let dir = tempfile::tempdir().unwrap();
        window.main.test_desktop(&dir);
        assert!(window.main.save_window_options(options));
        window.main.restore_last_tab(Some(&place));
        // Unsaved work keeps this workspace open, without a question.
        window.main.seq.steps.push(Step::Delay(7));
        window.main.reopen_last_tab();
        assert!(window.main.devices.next.is_none() && window.main.desk.message.is_none());
        window.main.seq.steps.clear();
        window.main.reopen_last_tab();
        let target = window.main.devices.next.take().unwrap();
        window.navigate(target);
        assert_eq!(window.active, Some(second));
        window.foreground(|app| {
            app.devices.window = options;
            app.reopen_last_tab();
            assert_eq!(app.product.position().unwrap().place(), [1, 0, 0]);
            assert!(app.desk.message.is_none());
        });
    }

    #[test]
    fn a_catalog_setting_opens_only_on_the_chosen_numbered_device_and_arrival() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0x0046;
        let first = Unit::new(pid, b"left", 1);
        let second = Unit::new(pid, b"right", 1);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, i + 1));
            app.hardware.discovered(Ok(vec![pid]));
            app.hardware.arrivals.insert(pid, unit);
            window.peers.insert(unit, app);
        }
        window.main.hardware.units = vec![first, second];
        window.synchronize(&ctx, true);
        let hit =
            product_page::settings::Hit::find(&PRODUCTS[&pid], "Sensitivity Matcher").unwrap();
        window.navigate(Destination::Setting(second, pid, hit));
        assert_eq!(window.active, Some(second));
        window.foreground(|app| {
            let expected = app.product.position().unwrap();
            app.open_performance(&PRODUCTS[&pid]);
            assert_eq!(app.product.position(), Some(expected));
        });
        window.main.hardware.units[0] = Unit::new(pid, b"left", 2);
        window.navigate(Destination::Setting(first, pid, hit));
        assert_eq!(window.active, Some(second));
        assert!(!window.peers[&first].product.opened(pid));
    }

    #[test]
    fn switching_cards_keeps_two_editors_and_ignores_a_removed_destination() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = 0xc4;
        let first = Unit::new(pid, b"left", 1);
        let second = Unit::new(pid, b"right", 2);
        for (i, unit) in [first, second].into_iter().enumerate() {
            let mut app = Box::new(App::with_art(&ctx, window.main.artwork.clone()));
            app.devices.current = Some((unit, i + 1));
            app.hardware.discovered(Ok(vec![pid]));
            app.library
                .products
                .entry(PRODUCTS[&pid].model)
                .or_default()
                .selected = format!("profile {i}");
            window.peers.insert(unit, app);
        }
        window.main.hardware.units = vec![first, second];
        window.main.set_lighting_management(false);
        window.synchronize(&ctx, true);
        assert!(window.peers.values().all(|a| a.hardware.lighting_disabled));
        window.main.set_lighting_management(true);
        window.synchronize(&ctx, true);
        assert!(window.peers.values().all(|a| !a.hardware.lighting_disabled));
        assert_eq!(window.main.devices.cards.len(), 2);
        // Each unit has a card, but shared setup and release notes list
        // this product once, even when no primary device owns its PID.
        let products = window.main.connected_products();
        assert_eq!(products.iter().map(|p| p.pid).collect::<Vec<_>>(), [pid]);
        for (unit, profile) in [
            (first, "profile 0"),
            (second, "profile 1"),
            (first, "profile 0"),
        ] {
            window.navigate(Destination::Device(unit, pid));
            window.foreground(|app| {
                assert_eq!(app.card_status(pid), profile);
                assert_eq!(crate::catalog::units::selected(), Some(unit));
                assert!(app.product.opened(pid));
            });
        }
        window.main.hardware.units.pop();
        window.synchronize(&ctx, true);
        window.navigate(Destination::Device(second, pid));
        assert_eq!(window.active, Some(first));
        window.navigate(Destination::Primary(None));
        assert_eq!(window.active, None);
        assert!(window.main.library.products.is_empty());
    }
}
