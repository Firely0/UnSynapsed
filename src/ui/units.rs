//! One window and tray. Each duplicate USB device gets its own editor,
//! worker queue, readback cache and local playback state. There is no mutable
//! process-wide "currently selected" hardware target.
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

#[derive(Default)]
pub(super) struct Navigation {
    pub current: Option<(Unit, usize)>,
    pub primary: Vec<u16>,
    #[cfg(target_os = "macos")]
    pub menu_temperatures: bool,
    #[cfg(target_os = "macos")]
    pub menu_temperatures_request: Option<bool>,
    pub cards: Vec<Card>,
    // Real endpoints owned by other workspaces, before display aliases.
    endpoints: Vec<u16>,
    pub lighting_request: Option<bool>,
    pub language_request: Option<Language>,
    pub game_lighting: bool,
    pub game_request: Option<bool>,
    pub show_changelog_after_updates: bool,
    pub changelog_request: Option<bool>,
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
        self.product.stop_video();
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
        self.poll_playback(ctx);
    }

    fn secondary(ctx: &Context, artwork: art::Artwork, unit: Unit, number: usize) -> Box<Self> {
        let mut a = Box::new(Self::with_art(ctx, artwork));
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

impl App {
    // A paired receiver can synthesize a cable card for display. Match
    // release notes and feature badges to the real connection instead.
    fn local_endpoints(&self) -> impl Iterator<Item = u16> + '_ {
        self.hardware.connected.iter().copied().chain(
            self.hardware.paired_routes.iter().filter_map(|&id| {
                let route = crate::model::route(id);
                self.hardware
                    .connected
                    .contains(&route.pid)
                    .then(|| route.paired())
                    .flatten()
            }),
        )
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
            main,
            peers: Default::default(),
            numbers: Default::default(),
            active: None,
        }
    }
    fn foreground<T>(&mut self, f: impl FnOnce(&mut App) -> T) -> T {
        if let Some(u) = self.active {
            Scope::Device(u).run(|| f(self.peers.get_mut(&u).unwrap()))
        } else {
            self.primary.run(|| f(&mut self.main))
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
        self.peers
            .retain(|unit, _| Some(*unit) == active || units.contains(unit));
        self.main.devices.endpoints.clear();
        if units.is_empty() && self.peers.is_empty() {
            self.main.devices.cards.clear();
            return;
        }
        let mut cards = Vec::new();
        for &unit in units {
            let next = 1 + self.numbers.keys().filter(|k| k.pid == unit.pid).count();
            let number = *self.numbers.entry(unit.persistent()).or_insert(next);
            let app = self.peers.entry(unit).or_insert_with(|| {
                let app = Scope::Device(unit)
                    .run(|| App::secondary(ctx, self.main.artwork.clone(), unit, number));
                let _ = app.worker.chroma.set(self.chroma.feed());
                app
            });
            app.set_lighting_management(!self.main.hardware.lighting_disabled);
            app.devices.game_lighting = game_lighting;
            if Some(unit) != active {
                Scope::Device(unit).run(|| app.background(ctx));
            }
            if app.hardware.connected.is_empty() {
                self.main.devices.endpoints.push(unit.pid);
            } else {
                self.main.devices.endpoints.extend(app.local_endpoints());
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
            app.devices
                .endpoints
                .clone_from(&self.main.devices.endpoints);
            app.devices.endpoints.extend(self.main.local_endpoints());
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
        self.focus_workspace(next);
        self.foreground(|app| {
            if let Some(pid) = pid {
                app.open_product(pid)
            } else {
                app.go(Screen::Dashboard)
            }
        });
    }
    fn focus_workspace(&mut self, next: Option<Unit>) {
        if next != self.active {
            self.foreground(|app| app.shortcuts.suspend());
            if let Some(old) = self.active {
                self.main.swap_window(self.peers.get_mut(&old).unwrap());
            }
            if let Some(unit) = next {
                self.main.swap_window(self.peers.get_mut(&unit).unwrap());
            }
            self.active = next;
        }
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
            self.focus_workspace(item.unit);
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
        let (closing, waiting) = self.foreground(|a| {
            a.tick(ctx);
            (a.closing, a.exit_after_io)
        });
        if !closing && !waiting {
            if self.active.is_some() {
                self.primary.run(|| self.main.background(ctx));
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
        let show_notes = self.main.show_changelog_after_updates();
        let (next, lighting, games, tabs, language, changelog) = self.foreground(|a| {
            a.devices.show_changelog_after_updates = show_notes;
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
                a.devices.game_request.take(),
                a.desk.tabs.take_changes(),
                a.devices.language_request.take(),
                a.devices.changelog_request.take(),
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
        if let Some(enabled) = lighting {
            if self
                .primary
                .run(|| self.main.save_lighting_management(enabled))
            {
                self.main.set_lighting_management(enabled);
                for app in self.peers.values_mut() {
                    app.set_lighting_management(enabled);
                }
            } else if self.active.is_some() {
                self.foreground(|app| app.info("Could not save the device lighting preference."));
            }
            root.ctx().request_repaint();
        }
        if let Some(enabled) = games {
            if !self.primary.run(|| self.main.save_game_lighting(enabled)) && self.active.is_some()
            {
                self.foreground(|app| app.info("Could not save the game lighting preference."));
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
        if let Some(show) = changelog {
            if !self
                .primary
                .run(|| self.main.save_changelog_after_updates(show))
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
        assert_eq!(
            app.connected_products()
                .iter()
                .map(|p| p.pid)
                .collect::<Vec<_>>(),
            [DOCK, crate::model::DONGLE]
        );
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
    fn changelog_startup_preference_from_a_second_editor_is_saved_on_the_primary() {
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
            window.foreground(|app| app.devices.changelog_request = Some(show));
            offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
            assert!(!other.path().join("desktop.json").exists());
            window.main.test_desktop(&main);
            assert_eq!(window.main.show_changelog_after_updates(), show);
            offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
            window.foreground(|app| {
                assert_eq!(app.show_changelog_after_updates(), show);
                assert!(app.devices.changelog_request.is_none());
            });
        }
        let path = main.path().join("desktop.json");
        let concurrent = br#"{"hide_notices":true}"#;
        std::fs::write(&path, concurrent).unwrap();
        window.foreground(|app| {
            app.desk.message = None;
            app.devices.changelog_request = Some(false);
        });
        offscreen_frame(&ctx, RawInput::default(), |ui| window.ui(ui, &mut frame));
        assert!(window.peers[&unit].desk.message.is_some());
        assert!(window.main.show_changelog_after_updates());
        assert!(!other.path().join("desktop.json").exists());
        assert_eq!(std::fs::read(path).unwrap(), concurrent);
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
        window.synchronize(&ctx);
        window.navigate(Destination::Device(second, pid));
        assert_eq!(window.active, Some(first));
        window.navigate(Destination::Primary(None));
        assert_eq!(window.active, None);
        assert!(window.main.library.products.is_empty());
    }
}
