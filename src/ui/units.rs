//! One window and tray. Each duplicate USB device gets its own editor,
//! worker queue, readback cache and local playback state. There is no mutable
//! process-wide "currently selected" hardware target.
use super::game_keys::DesktopAccess;
use super::*;
use crate::catalog::{
    PRODUCTS,
    units::{Scope, Unit},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

type InventoryEntry = (u16, usize, Option<Unit>, Option<(u8, bool)>);

const API_RETRY_DELAY: Duration = Duration::from_secs(5);

fn api_retry_wait(retry_at: Option<Instant>, now: Instant) -> Duration {
    retry_at.map_or(Duration::ZERO, |deadline| {
        deadline.saturating_duration_since(now)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Destination {
    Primary(Option<u16>),
    Device(Unit, u16),
}

#[derive(Clone)]
pub(super) struct Card {
    pub unit: Unit,
    pub pid: u16,
    pub(super) number: usize,
    pub status: String,
    pub charge: Option<(u8, bool)>,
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

#[derive(Default)]
pub(super) struct Navigation {
    pub current: Option<(Unit, usize)>,
    pub(super) desktop_unavailable: bool,
    pub primary: Vec<u16>,
    #[cfg(target_os = "macos")]
    pub menu_temperatures: bool,
    #[cfg(target_os = "macos")]
    pub menu_temperatures_request: Option<bool>,
    pub cards: Vec<Card>,
    pub lighting_request: Option<(LightingPreference, bool)>,
    pub lighting_retry: Option<LightingPreference>,
    pub language_request: Option<Language>,
    pub game_lighting: bool,
    pub api_status: &'static str,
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
    pub(super) fn set_lighting_management(&mut self, enabled: bool) {
        let disabled = !enabled;
        if self.hardware.lighting_disabled == disabled {
            return;
        }
        self.hardware.lighting_disabled = disabled;
        self.worker.manage_lighting(enabled);
        if !enabled {
            self.writes.cancel_lighting();
            self.studio = Default::default();
            self.emote_running = false;
            self.snap.rules.clear();
            self.hardware.lighting_rules.clear();
            self.hardware.power_rules.clear();
        }
    }
    pub(super) fn change_device(&mut self, dest: Destination) {
        if self.defer_assignment(assignment::Leave::Physical(dest)) {
            return;
        }
        if self.game_keys.blocks.is_some()
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || self.routing_audio()
            || self.freyja.active()
            || self.mixer.session.is_some()
        {
            self.info("Stop the active input or audio session before switching devices.");
            return;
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
            self.info("Finish the current operation before switching devices.");
            return;
        }
        if self.dirty() || self.studio_dirty() {
            self.info("Save or discard your changes before switching devices.");
            return;
        }
        if !self.save_profile_edits() {
            return;
        }
        self.product.stop_previews();
        self.devices.next = Some(dest);
    }

    pub(super) fn run_devices(&mut self, ctx: &Context) {
        self.poll_games(ctx);
        self.poll_game_keys(ctx);
        self.sync_turns();
        self.poll_resume(ctx);
        self.poll_switches(ctx);
        self.poll_mouse_settings(ctx);
        self.poll_restores(ctx);
        self.flush_polling_edits(ctx);
        self.poll_controls(ctx);
        self.poll_panels(ctx);
        self.poll_startup_lighting(ctx);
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
    fn background(&mut self, ctx: &Context) {
        self.replies();
        self.run_devices(ctx);
    }
    fn swap_window(&mut self, other: &mut App) {
        std::mem::swap(&mut self.tray, &mut other.tray);
        std::mem::swap(&mut self.startup, &mut other.startup);
        std::mem::swap(&mut self.temperatures, &mut other.temperatures);
        std::mem::swap(&mut self.updates, &mut other.updates);
        std::mem::swap(&mut self.desk.tabs, &mut other.desk.tabs);
    }
}

pub(crate) struct Window {
    api: Option<crate::local_api::Server>,
    api_applied: Option<crate::local_api::Config>,
    api_retry_at: Option<Instant>,
    api_next_publish: Option<Instant>,
    chroma: crate::chroma::Host,
    primary: Scope,
    main: Box<App>,
    peers: BTreeMap<Unit, Box<App>>,
    numbers: BTreeMap<Unit, usize>,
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
            api: None,
            api_applied: None,
            api_retry_at: None,
            api_next_publish: None,
            chroma,
            primary,
            allow_startup_lighting: !main.hardware.lighting_disabled,
            main,
            peers: Default::default(),
            numbers: Default::default(),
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
    fn synchronize(&mut self, ctx: &Context) {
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
        if !cfg!(test) {
            self.chroma.set(game_lighting);
        }
        let units = &self.main.hardware.units;
        let active = self.active;
        self.peers.retain(|unit, app| {
            let keep = Some(*unit) == active || units.contains(unit);
            #[cfg(windows)]
            if !keep {
                // The main inventory no longer contains this exact split
                // arrival. Retire its quarantine before dropping the editor.
                Scope::Device(*unit).run(|| app.retire_hybrid_arrival(*unit));
            }
            #[cfg(not(windows))]
            let _ = app;
            keep
        });
        if units.is_empty() && self.peers.is_empty() {
            self.main.devices.cards.clear();
            return;
        }
        let mut cards = Vec::new();
        for &unit in units {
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
            app.devices.game_lighting = game_lighting;
            app.devices.lighting_retry = self.main.devices.lighting_retry;
            if Some(unit) != active {
                Scope::Device(unit).run(|| app.background(ctx));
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
                    charge: Self::cached_charge(app, pid),
                });
            }
        }
        let primary = desktop::device_pids(&self.main.hardware);
        if let Some(unit) = active {
            let app = self.peers.get_mut(&unit).unwrap();
            app.devices.primary = primary;
            app.devices.cards.clone_from(&cards);
        }
        self.main.devices.cards = cards;
    }
    fn navigate(&mut self, dest: Destination) {
        let (next, pid) = match dest {
            Destination::Device(unit, pid) => {
                if self.main.devices.card(unit, pid).is_none() {
                    return;
                }
                (Some(unit), Some(pid))
            }
            Destination::Primary(pid) => (None, pid),
        };
        if !self.focus_workspace(next) {
            return;
        }
        self.foreground(|app| {
            if let Some(pid) = pid {
                app.open_product(pid)
            } else {
                app.go(Screen::Dashboard)
            }
        });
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
                    app.hardware.connected.contains(&u.pid)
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
            self.main
                .shortcuts
                .playback_failed(format!("Local key playback stopped. {e:#}"));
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
            let result = app.set_desktop_access(DesktopAccess::Hidden);
            app.shortcuts.suspend();
            let failed = app.halt_on_failure();
            if let Err(e) = result {
                app.info(format!("Local key playback stopped. {e:#}"));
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
    fn tray_choice(&mut self, item: crate::tray::Item) {
        if item.unit.is_some_and(|unit| {
            !self.main.hardware.units.contains(&unit) || !self.peers.contains_key(&unit)
        }) {
            self.foreground(|a| a.info("This device disconnected. Reopen the tray menu."));
            return;
        }
        if item.unit != self.active {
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
            if !self.focus_workspace(item.unit) {
                return;
            }
        }
        self.foreground(|app| app.choose_tray_item(item));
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
    fn cached_charge(app: &App, pid: u16) -> Option<(u8, bool)> {
        if app.stopped || app.hardware.scan_failed() {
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

    // Cached readings only. Never open a device for the API.
    fn cached_inventory(&self) -> Vec<InventoryEntry> {
        let mut rows = Vec::new();
        for pid in desktop::device_pids(&self.main.hardware) {
            let charge = Self::cached_charge(&self.main, pid);
            rows.push((pid, 0, None, charge));
        }
        for card in &self.main.devices.cards {
            rows.push((card.pid, card.number, Some(card.unit), card.charge));
        }
        rows
    }

    fn cached_performance(&self, pid: u16, unit: Option<Unit>) -> (Option<u16>, Option<[u16; 2]>) {
        use crate::catalog::Value;
        let app = match unit {
            Some(unit) => match self.peers.get(&unit) {
                Some(app) => app,
                None => return (None, None),
            },
            None => &self.main,
        };
        if app.stopped || app.hardware.scan_failed() {
            return (None, None);
        }
        if matches!(Screen::dedicated(pid), Some(screen) if screen != Screen::Pairing) {
            return if app.online && app.pid == Self::mouse_route(app, pid) {
                (
                    app.snap.hz.or(app.snap.shared_hz),
                    (app.snap.complete(Section::Sensor) && !app.snap.dpi.contains(&0))
                        .then_some(app.snap.dpi),
                )
            } else {
                (None, None)
            };
        }
        let selected = app.hardware.selected == Some(pid);
        let rate = if let Some(rows) = app.hardware.polling.get(&pid) {
            let slot = app.active_catalog_slot(pid);
            rows.iter()
                .find(|s| s.slot == 0 || Some(s.slot) == slot)
                .and_then(|s| s.rate)
        } else if selected {
            app.hardware
                .readings
                .iter()
                .find_map(|(c, value, _)| match value {
                    Ok(Value::Polling(hz)) if c.polling_control() => Some(*hz),
                    _ => None,
                })
        } else {
            None
        };
        let dpi = if selected && PRODUCTS.get(&pid).is_some_and(|p| p.family == "Mouse") {
            app.hardware
                .readings
                .iter()
                .find_map(|(_, value, _)| match value {
                    Ok(Value::Dpi(x, y)) => Some([*x, *y]),
                    _ => None,
                })
        } else {
            None
        };
        (rate, dpi)
    }

    fn synchronize_api(&mut self, ctx: &Context) {
        if cfg!(test) {
            return;
        }
        let config = self.main.api_config();
        if self.api_applied.as_ref() != Some(config) {
            self.api.take();
            self.api_retry_at = None;
            self.api_applied = Some(config.clone());
        }
        if !config.enabled {
            self.main.devices.api_status = "Disabled";
            return;
        }
        if !config.valid_token() || config.port == 0 {
            self.main.devices.api_status = "API unavailable; check port or token";
            return;
        }
        if self.api.as_ref().is_some_and(|server| !server.running()) {
            self.api.take();
            self.api_retry_at = Some(Instant::now() + API_RETRY_DELAY);
            self.main.devices.api_status = "API unavailable; check port or token";
            ctx.request_repaint_after(API_RETRY_DELAY);
            return;
        }
        if self.api.is_some() {
            return;
        }
        let wait = api_retry_wait(self.api_retry_at, Instant::now());
        if !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return;
        }
        match crate::local_api::Server::start(config) {
            Ok(server) => {
                self.api = Some(server);
                self.api_next_publish = None;
                self.api_retry_at = None;
                self.main.devices.api_status = "Running";
            }
            Err(e) => {
                eprintln!("Local API unavailable: {e}");
                self.main.devices.api_status = "API unavailable; check port or token";
                self.api_retry_at = Some(Instant::now() + API_RETRY_DELAY);
                ctx.request_repaint_after(API_RETRY_DELAY);
            }
        }
    }

    fn publish_api(&mut self, ctx: &Context) {
        let Some(api) = &self.api else {
            return;
        };
        let now = Instant::now();
        if let Some(next) = self.api_next_publish
            && next > now
        {
            ctx.request_repaint_after(next - now);
            return;
        }
        self.api_next_publish = Some(now + Duration::from_millis(200));
        let rows: Vec<_> = self
            .cached_inventory()
            .into_iter()
            .filter_map(|(pid, number, unit, charge)| {
                let p = PRODUCTS.get(&pid)?;
                let (rate, dpi) = self.cached_performance(pid, unit);
                Some(serde_json::json!({
                    "pid": format!("{pid:04X}"), "instance": number,
                    "name": p.name, "family": p.family, "variant": p.variant,
                    "battery_percent": charge.map(|(level, _)| level),
                    "charging": charge.map(|(_, charging)| charging),
                    "polling_hz": rate, "dpi": dpi,
                }))
            })
            .collect();
        api.publish(serde_json::Value::Array(rows));
    }

    // The Wayland tray can own this session without a native window or GL frame.
    pub(crate) fn tick(&mut self, ctx: &Context) -> bool {
        // Revoke a retained mapping before recording or dispatching any
        // newly enabled shortcuts. Recheck after inventory before peers run.
        if !self.sync_desktop_access() {
            ctx.request_repaint();
            return self.main.closing;
        }
        let (closing, waiting) = self.foreground(|a| {
            a.tick(ctx);
            (a.closing, a.exit_after_io)
        });
        if !closing && !waiting {
            if self.active.is_some() {
                self.primary.run(|| self.main.background(ctx));
            }
            if !self.sync_desktop_access() {
                ctx.request_repaint();
                return closing;
            }
            self.synchronize(ctx);
            self.synchronize_api(ctx);
            self.publish_api(ctx);
            self.tray_choices();
        }
        if closing || waiting {
            self.api.take();
        }
        closing
    }
}
impl eframe::App for Window {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }
    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        #[cfg(windows)]
        let preferred = self.main.desktop_composition();
        let (next, lighting, tabs, language) = self.foreground(|a| {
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
            )
        });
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
        if let Some((preference, enabled)) = lighting {
            self.change_lighting(preference, enabled);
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
        if let Some(dest) = next {
            self.navigate(dest);
            root.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod desktop_inputs;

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
            window.peers.insert(unit, peer);
            window.main.hardware.units.push(unit);
            window.active = Some(unit);
            window.change_lighting(Games, true);
            window.synchronize(&ctx);
            assert!(window.peers[&unit].devices.game_lighting);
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
                    assert_eq!(app.devices.lighting_retry, Some(preference));
                }
                assert!(!window.main.game_lighting_enabled());
                window.synchronize(&ctx);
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
            window.synchronize(&ctx);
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
    fn api_keeps_mouse_readings_on_the_current_connection_and_unit() {
        let ctx = Context::default();
        let mut window = Window::create(|| App::workspace(&ctx));
        let pid = WIRED;
        let app = &mut window.main;
        app.pid = DOCK;
        app.online = true;
        app.hardware.connected = vec![DOCK];
        app.hardware.paired_routes.insert(DOCK);
        app.snap.hz = Some(8000);
        app.snap.dpi = [3200, 3200];
        app.snap.battery = Some(78);
        app.snap.charging = true;
        assert_eq!(Window::cached_charge(app, DOCK), None);
        assert_eq!(Window::cached_charge(app, pid), Some((78, true)));
        assert_eq!(
            window.cached_performance(pid, None),
            (Some(8000), Some([3200; 2]))
        );
        assert_eq!(
            window.cached_performance(pid, Some(Unit::new(DOCK, b"other", 1))),
            (None, None)
        );
        window.main.hardware.paired_routes.clear();
        window.main.hardware.connected.push(pid);
        assert_eq!(Window::cached_charge(&window.main, pid), None);
        assert_eq!(window.cached_performance(pid, None), (None, None));
        window.main.pid = pid;
        window.main.snap.dpi = [0, 0];
        assert_eq!(window.cached_performance(pid, None), (Some(8000), None));
        window.main.stopped = true;
        assert_eq!(Window::cached_charge(&window.main, pid), None);
        assert_eq!(window.cached_performance(pid, None), (None, None));
        window.main.stopped = false;
        window
            .main
            .hardware
            .refresh(Err("Scan failed".into()), false);
        assert_eq!(Window::cached_charge(&window.main, pid), None);
        assert_eq!(window.cached_performance(pid, None), (None, None));
    }

    #[test]
    fn api_retry_wait_is_bounded_and_expires() {
        let now = Instant::now();
        let deadline = now + API_RETRY_DELAY;
        assert_eq!(api_retry_wait(None, now), Duration::ZERO);
        assert_eq!(api_retry_wait(Some(deadline), now), API_RETRY_DELAY);
        assert_eq!(
            api_retry_wait(Some(deadline), now + Duration::from_secs(2)),
            Duration::from_secs(3)
        );
        assert_eq!(api_retry_wait(Some(deadline), deadline), Duration::ZERO);
        assert_eq!(
            api_retry_wait(Some(deadline), deadline + Duration::from_secs(1)),
            Duration::ZERO
        );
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
                .find(|i| matches!(i.action, Action::Local(_)))
                .unwrap()
        };
        let (a, b) = (choice(first), choice(second));
        assert!(!a.same_device(&b));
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
        window.synchronize(&ctx);
        assert!(window.peers.values().all(|a| a.hardware.lighting_disabled));
        window.main.set_lighting_management(true);
        window.synchronize(&ctx);
        assert!(window.peers.values().all(|a| !a.hardware.lighting_disabled));
        assert_eq!(window.main.devices.cards.len(), 2);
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
        window.synchronize(&ctx);
        window.navigate(Destination::Device(second, pid));
        assert_eq!(window.active, Some(first));
        window.navigate(Destination::Primary(None));
        assert_eq!(window.active, None);
        assert!(window.main.library.products.is_empty());
    }
}
