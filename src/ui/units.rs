//! One window and tray. Each duplicate USB device gets its own editor,
//! worker queue, readback cache and local playback state. There is no mutable
//! process-wide "currently selected" hardware target.
use super::*;
use crate::catalog::{
    PRODUCTS,
    units::{Scope, Unit},
};
use std::collections::BTreeMap;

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
    pub cards: Vec<Card>,
    pub lighting_request: Option<bool>,
    pub language_request: Option<Language>,
    pub game_lighting: bool,
    pub game_request: Option<bool>,
    next: Option<Destination>,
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
        std::mem::swap(&mut self.updates, &mut other.updates);
        std::mem::swap(&mut self.desk.tabs, &mut other.desk.tabs);
    }
}

pub(crate) struct Window {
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
        let game_lighting = self.main.game_lighting_enabled();
        self.main.devices.game_lighting = game_lighting;
        if !cfg!(test) {
            self.chroma.set(game_lighting);
        }
        let units = &self.main.hardware.units;
        let active = self.active;
        self.peers
            .retain(|unit, _| Some(*unit) == active || units.contains(unit));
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
                    charge: if Screen::dedicated(pid).is_some() {
                        app.mouse_charge()
                    } else {
                        app.hardware.catalog_charge(pid)
                    },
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
            self.tray_choices();
        }
        closing
    }
}
impl eframe::App for Window {
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }
    fn ui(&mut self, root: &mut Ui, frame: &mut eframe::Frame) {
        let (next, lighting, games, tabs, language) = self.foreground(|a| {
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
        if let Some(dest) = next {
            self.navigate(dest);
            root.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
