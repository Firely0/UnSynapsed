//! The open tab and its section, kept for the next start. They live in a key
//! of their own, so older versions load the same file and write it back.
use super::super::preferences::RoomTab;
use super::*;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub(in crate::ui) const KEY: &str = "last_tab";
/// A change is saved once the user stays. A failed save waits longer.
const PAUSE: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct Place {
    /// The dashboard tab has no key of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tab: Option<String>,
    page: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    studio: Option<RoomTab>,
    /// The section, view and layer of a device page.
    #[serde(default)]
    device: [usize; 3],
}

#[derive(Clone, Default)]
pub(super) struct Last {
    place: Place,
    /// When to save the place, if it changed.
    due: Option<Instant>,
    /// Where to go after a start, and since when its device is awaited.
    reopen: Option<(Place, Option<Instant>)>,
    /// A numbered device opens in its own workspace, a frame later. This state
    /// travels there with the window.
    arriving: Option<Place>,
    /// The device did not come back. Keep its tab for the next start until the
    /// user opens something else.
    absent: bool,
}
impl Last {
    pub(super) fn stop_waiting(&mut self) {
        self.reopen = None;
        self.absent = false;
    }
    fn give_up(&mut self) {
        self.reopen = None;
        self.absent = true;
    }
}

impl App {
    pub(in crate::ui) fn restore_last_tab(&mut self, saved: Option<&serde_json::Value>) {
        if let Some(place) = saved.and_then(|v| Place::deserialize(v).ok()) {
            self.desk.tabs.last.place = place.clone();
            self.desk.tabs.last.reopen = Some((place, None));
        }
    }

    pub(super) fn note_tab(&mut self, items: &[Item]) {
        if !self.window_options().reopen_last_tab {
            self.desk.tabs.last = Last::default();
            return;
        }
        // A device page can be open without a tab, such as a preview.
        let Some(item) = items.iter().find(|item| item.selected) else {
            return;
        };
        let place = Place {
            tab: item.key.clone(),
            page: self.page as usize,
            studio: (self.page == Screen::GamerRoom).then(|| self.room_tab()),
            device: self
                .product
                .position()
                .filter(|_| self.page == Screen::Product)
                .map_or([0; 3], |p| p.place()),
        };
        let last = &mut self.desk.tabs.last;
        if last.absent && self.page == Screen::Dashboard {
            return;
        }
        last.absent = false;
        if last.reopen.is_none() && last.arriving.is_none() && last.place != place {
            last.place = place;
            last.due = Some(Instant::now() + PAUSE);
        }
    }

    /// What to save, once the user stays there or the app is closing.
    pub(in crate::ui) fn take_last_tab(&mut self, ctx: &Context, now: bool) -> Option<Place> {
        let last = &mut self.desk.tabs.last;
        let wait = last.due?.saturating_duration_since(Instant::now());
        if !now && !wait.is_zero() {
            ctx.request_repaint_after(wait);
            return None;
        }
        last.due = None;
        Some(last.place.clone())
    }
    pub(in crate::ui) fn retry_last_tab(&mut self) {
        self.desk.tabs.last.due = Some(Instant::now() + RETRY);
    }

    /// Open the last tab as soon as its device is there. This only navigates,
    /// like a click on the tab. Stop waiting once the user went anywhere.
    pub(in crate::ui) fn reopen_last_tab(&mut self) {
        if !self.window_options().reopen_last_tab {
            self.desk.tabs.last = Last::default();
            return;
        }
        if let Some(place) = self.desk.tabs.last.arriving.take() {
            if let Some((unit, _)) = self.devices.current {
                self.return_to_place(unit.pid, &place);
            }
            return;
        }
        if self.desk.tabs.last.reopen.is_none() {
            return;
        }
        if self.page != Screen::Dashboard || self.devices.current.is_some() {
            self.desk.tabs.last.stop_waiting();
            return;
        }
        if self.welcome.is_some() || self.desk.arranging {
            self.desk.tabs.last.give_up();
            return;
        }
        if self.modal_input_blocked() {
            return;
        }
        let Some((place, since)) = &mut self.desk.tabs.last.reopen else {
            return;
        };
        let waited = since.get_or_insert_with(Instant::now).elapsed();
        let place = place.clone();
        let page = Screen::from_id(place.page);
        if place.tab.is_none() {
            self.desk.tabs.last.stop_waiting();
            if let Some(page) = page.filter(|p| p.group() == Workspace::Dashboard) {
                self.go(page);
            }
            return;
        }
        let idle = self.pending.is_none();
        let found = self
            .all_window_items()
            .into_iter()
            .find(|item| item.key == place.tab)
            .map(|item| item.destination)
            .filter(|open| match open {
                // Opening it now would only explain why it can't.
                Open::Physical(_) => self.device_change_blocker().is_none(),
                // Its editor needs the settings from the mouse.
                Open::Module(Screen::Customize) => idle && self.online,
                _ => true,
            });
        let Some(open) = found else {
            if waited > Duration::from_secs(15)
                || self.scan.is_none() && idle && waited > Duration::from_secs(5)
            {
                self.desk.tabs.last.give_up();
            }
            return;
        };
        self.desk.tabs.last.stop_waiting();
        match open {
            Open::Module(first) => {
                self.go(page.filter(|p| p.group() == first.group()).unwrap_or(first));
                if self.page == Screen::GamerRoom
                    && let Some(tab) = place.studio
                {
                    // Navigate only. Ambient capture still needs an explicit start.
                    self.restore_room_tab(tab);
                }
            }
            Open::Device(pid) => {
                self.open_tab(open);
                self.return_to_place(pid, &place);
            }
            Open::Physical(_) => {
                self.open_tab(open);
                self.desk.tabs.last.arriving = Some(place);
            }
            #[cfg(target_os = "linux")]
            Open::Raptor(_) => self.open_tab(open),
        }
    }

    /// The section of the device page that just opened.
    fn return_to_place(&mut self, pid: u16, place: &Place) {
        let Some(page) = Screen::from_id(place.page).filter(|p| p.group() == self.page.group())
        else {
            return;
        };
        if page != Screen::Product {
            self.go(page);
        } else if self.product.opened(pid) {
            self.product
                .return_to(product_page::Position::remembered(pid, place.device));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(ctx: &Context, dir: &tempfile::TempDir) -> App {
        let mut app = App::workspace(ctx);
        app.test_desktop(dir);
        app
    }
    fn draw(ctx: &Context, app: &mut App) {
        crate::ui::offscreen_frame(ctx, RawInput::default(), |ui| {
            app.workspace_tabs(ui, Pos2::ZERO, 1280.);
        });
    }
    fn desktop() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let file = serde_json::json!({"schema_version": 1, "welcome_complete": true, "reopen_last_tab": true});
        std::fs::write(dir.path().join("desktop.json"), file.to_string()).unwrap();
        dir
    }
    fn save(ctx: &Context, app: &mut App) {
        draw(ctx, app);
        let place = app.take_last_tab(ctx, true).unwrap();
        assert!(app.save_last_tab(&place));
        assert!(app.take_last_tab(ctx, true).is_none());
    }

    #[test]
    fn the_last_tab_and_its_section_open_once_the_device_is_there() {
        let dir = desktop();
        let ctx = Context::default();
        let mut app = start(&ctx, &dir);
        app.hardware.discovered(Ok(vec![0xc4]));
        app.open_performance(&PRODUCTS[&0xc4]);
        let position = app.product.position();
        draw(&ctx, &mut app);
        // Nothing is written until the user stays there, or the app closes.
        assert!(app.take_last_tab(&ctx, false).is_none());
        save(&ctx, &mut app);

        let mut next = start(&ctx, &dir);
        next.reopen_last_tab();
        draw(&ctx, &mut next);
        assert_eq!(next.page, Screen::Dashboard);
        // Waiting on the dashboard does not replace the saved tab.
        assert!(next.take_last_tab(&ctx, true).is_none());
        next.hardware.discovered(Ok(vec![0xc4]));
        next.reopen_last_tab();
        assert_eq!(next.page, Screen::Product);
        assert_eq!(next.product.position(), position);
        assert!(next.pending.is_none());

        // Never take the page from a user who already went somewhere.
        let mut busy = start(&ctx, &dir);
        busy.go(Screen::Macro);
        busy.reopen_last_tab();
        busy.go(Screen::Dashboard);
        busy.hardware.discovered(Ok(vec![0xc4]));
        busy.reopen_last_tab();
        assert_eq!(busy.page, Screen::Dashboard);
    }

    #[test]
    fn an_absent_device_keeps_its_tab_for_the_next_start() {
        let dir = desktop();
        let ctx = Context::default();
        let mut app = start(&ctx, &dir);
        app.hardware.discovered(Ok(vec![0xc4]));
        app.open_product(0xc4);
        save(&ctx, &mut app);

        let mut away = start(&ctx, &dir);
        away.scan = None;
        let (_, since) = away.desk.tabs.last.reopen.as_mut().unwrap();
        *since = Instant::now().checked_sub(Duration::from_secs(20));
        assert!(since.is_some());
        away.reopen_last_tab();
        assert!(away.desk.tabs.last.reopen.is_none());
        draw(&ctx, &mut away);
        assert!(away.take_last_tab(&ctx, true).is_none());
        // It does not open later, when the user may be busy.
        away.hardware.discovered(Ok(vec![0xc4]));
        away.reopen_last_tab();
        assert_eq!(away.page, Screen::Dashboard);

        let mut next = start(&ctx, &dir);
        next.hardware.discovered(Ok(vec![0xc4]));
        next.reopen_last_tab();
        assert!(next.product.opened(0xc4));

        // Once the user opens something, that is the last tab.
        away.go(Screen::Macro);
        draw(&ctx, &mut away);
        away.go(Screen::Dashboard);
        save(&ctx, &mut away);
        let mut home = start(&ctx, &dir);
        home.hardware.discovered(Ok(vec![0xc4]));
        home.reopen_last_tab();
        assert_eq!(home.page, Screen::Dashboard);
    }

    #[test]
    fn studio_reopens_the_selected_page_without_starting_lighting_or_capture() {
        let ctx = Context::default();
        for tab in [RoomTab::Studio, RoomTab::Quick, RoomTab::Ambient] {
            let dir = desktop();
            let mut app = start(&ctx, &dir);
            app.go(Screen::GamerRoom);
            app.restore_room_tab(tab);
            save(&ctx, &mut app);
            let mut next = start(&ctx, &dir);
            next.reopen_last_tab();
            assert_eq!(next.page, Screen::GamerRoom);
            assert_eq!(next.room_tab(), tab);
            assert!(!next.studio.ambient_preview_open());
            assert!(!next.studio.test_pending() && next.pending.is_none());
        }
    }

    #[test]
    fn reopening_is_optional_and_opt_out_cancels_a_late_save() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = start(&ctx, &dir);
        app.go(Screen::Macro);
        draw(&ctx, &mut app);
        assert!(app.take_last_tab(&ctx, true).is_none());
        assert!(!app.window_options().reopen_last_tab);

        let dir = desktop();
        let mut app = start(&ctx, &dir);
        app.go(Screen::Macro);
        save(&ctx, &mut app);
        app.go(Screen::Games);
        draw(&ctx, &mut app);
        let late = app.take_last_tab(&ctx, true).unwrap();
        let mut options = app.window_options();
        options.reopen_last_tab = false;
        assert!(app.save_window_options(options));
        assert!(app.save_last_tab(&late));
        let mut next = start(&ctx, &dir);
        next.reopen_last_tab();
        assert_eq!(next.page, Screen::Dashboard);
        let file = std::fs::read(dir.path().join("desktop.json")).unwrap();
        assert!(
            serde_json::from_slice::<serde_json::Value>(&file)
                .unwrap()
                .get(KEY)
                .is_none()
        );
    }

    #[test]
    fn pages_without_a_device_open_at_once_and_an_unknown_one_is_ignored() {
        let dir = desktop();
        let ctx = Context::default();
        for page in [Screen::General, Screen::GamerRoom, Screen::Games] {
            let mut app = start(&ctx, &dir);
            app.reopen_last_tab();
            app.go(page);
            save(&ctx, &mut app);
            let mut next = start(&ctx, &dir);
            next.reopen_last_tab();
            assert_eq!(next.page, page);
        }
        let mut app = start(&ctx, &desktop());
        for saved in [
            serde_json::json!("odd"),
            serde_json::json!({"page": 9999}),
            serde_json::json!({"tab": "module-9999", "page": 9999}),
        ] {
            app.restore_last_tab(Some(&saved));
            app.reopen_last_tab();
            assert_eq!(app.page, Screen::Dashboard);
        }
    }

    #[test]
    fn every_page_keeps_its_id() {
        for id in 0..64 {
            if let Some(page) = Screen::from_id(id) {
                assert_eq!(page as usize, id);
            }
        }
        assert_eq!(Screen::from_id(18), Some(Screen::Product));
        assert_eq!(Screen::from_id(36), Some(Screen::AudioSettings));
        assert_eq!(Screen::from_id(21), None);
    }
}
