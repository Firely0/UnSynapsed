//! Native window chrome, device selection and dashboard.
use super::navigation::Workspace;
use super::*;
use crate::catalog::PRODUCTS;
use eframe::emath::GuiRounding;

mod dashboard;
mod language;
#[cfg(any(test, target_os = "macos"))]
pub(super) mod mac_permissions;
mod preferences;
pub(crate) use preferences::{DesktopStartup, ImportTarget};
pub(super) use preferences::{WorkspaceRepair, WorkspaceSave};
#[cfg(target_os = "linux")]
pub(super) use preferences::{desktop_exec, personal_entry};
mod tabs;

#[derive(Default)]
pub(super) struct Desktop {
    pub(super) tabs: tabs::Visibility,
    #[cfg(target_os = "linux")]
    pub(super) raptor_jump: Option<bool>,
    #[cfg(target_os = "linux")]
    raptor_origin: Option<Location>,
    #[cfg(target_os = "linux")]
    wayland_setup: wayland::Setup,
    back: Vec<Location>,
    forward: Vec<Location>,
    /// Going back or forward, and whether the focused field was released.
    leaving_field: Option<(bool, bool)>,
    arriving: bool,
    pub(super) positions: std::collections::BTreeMap<u16, product_page::Position>,
    arranging: bool,
    // A saved shortcut may point to a card inside a longer, scrollable page.
    reveal_card: Option<Screen>,
    pub message: Option<String>,
    // A stopped fan rule can need immediate attention even when a different
    // dialog, editor or muted notification owns the ordinary status text.
    pub(super) cooling_alerts: std::collections::VecDeque<String>,
    pub(super) guide: Option<guides::Guide>,
    pub hide_notices: bool,
    prefs: preferences::State,
    pub games_open: bool,
    pub game_filter: String,
    pub(super) game_toolbar_in_header: bool,
    pub scanned: bool,
    pub mouse_unavailable: bool,
    pub assignment: bool,
    pub buttons: assignment::List,
    pub navigator: assignment::Navigator,
    pub changes: assignment::Changes,
    pub banner_closed: bool,
    pub advanced: bool,
    pub dock: Profile,
    pub more: bool,
    pub matcher: matcher::State,
    pub last_status: String,
    pub until: f64,
}
// Preserve the order and aspect ratios of bundled dashboard pictures.
// All connections still use the inventory and catalog for their identity.
const CARD_ART: &[(u16, &str, Vec2)] = &[
    (NAGA_V2, "v2", vec2(91., 128.)),
    (DOCK, "dock", vec2(128., 138.)),
    (WIRED, "v3", vec2(91., 128.)),
];

fn device_title(name: &str) -> String {
    format!("RAZER {}", name.to_uppercase())
}

const MODULES: [&str; 5] = [
    "ADD WIFI DEVICE",
    "UnSynapsed PROFILE MIGRATION",
    "LINKED GAMES",
    "MACRO",
    "CHROMA STUDIO",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tile {
    #[cfg(target_os = "linux")]
    Raptor(usize),
    Unit(crate::catalog::units::Unit, u16),
    Product(u16, Option<usize>),
    Module(usize),
}

// Shared visual grouping only. Editors use the actual PID and arrival.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum DeviceCategory {
    Mouse,
    Keyboard,
    Dock,
    Receiver,
    Audio,
    Gamepad,
    Laptop,
    Monitor,
    Camera,
    Accessory,
    Other,
}

impl DeviceCategory {
    pub(super) fn of(pid: u16) -> Self {
        let Some(p) = PRODUCTS.get(&pid) else {
            return Self::Other;
        };
        if p.pid == DOCK || matches!(p.model, DOCK | crate::pairing::DOCK_PRO) {
            return Self::Dock;
        }
        match p.family {
            "Mouse" => Self::Mouse,
            "Keyboard" | "Keypad" => Self::Keyboard,
            "Receiver" => Self::Receiver,
            "Earbuds" | "Audio" | "Audio earphones" | "Mixer" | "Microphone" | "Speaker" => {
                Self::Audio
            }
            "Gamepad" | "Arcade controller" => Self::Gamepad,
            "Laptop" => Self::Laptop,
            "Monitor" => Self::Monitor,
            "Camera" => Self::Camera,
            "Accessory" | "Mouse mat" | "Argb controller" | "Stream controller" => Self::Accessory,
            _ => Self::Other,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Mouse => tr("Mouse"),
            Self::Keyboard => tr("Keyboard"),
            Self::Dock => tr("Dock"),
            Self::Receiver => tr("Receiver"),
            Self::Audio => tr("Audio"),
            Self::Gamepad => tr("Gamepad"),
            Self::Laptop => tr("Laptop"),
            Self::Monitor => tr("Monitor"),
            Self::Camera => tr("Camera"),
            Self::Accessory => tr("Accessory"),
            Self::Other => tr("Other"),
        }
    }
}

// A verified dock route can supply a mouse without a separate USB endpoint.
// Keep the catalog editor separate when a model also has a dedicated editor.
pub(super) fn device_pids(browser: &hardware::Browser) -> Vec<u16> {
    let mut seen = std::collections::BTreeSet::new();
    let mut ids = browser.connected_models();
    ids.retain_mut(|pid| {
        let Some(p) = PRODUCTS.get(pid).filter(|p| p.variant != "Shared") else {
            return true;
        };
        let dedicated = p.dedicated();
        if !seen.insert((p.model, dedicated)) {
            return false;
        }
        if !dedicated && let Some(preferred) = browser.profile_connection(p.model) {
            *pid = preferred;
        }
        true
    });
    ids.sort_by_key(|pid| {
        let model = PRODUCTS.get(pid).map(|p| p.model);
        CARD_ART
            .iter()
            .position(|(id, ..)| Some(*id) == model)
            .unwrap_or(usize::MAX)
    });
    ids
}

#[cfg(target_os = "linux")]
fn raptor_title(index: usize) -> String {
    format!(
        "{} ({})",
        PRODUCTS[&crate::catalog::display::FAST].name.to_uppercase(),
        index + 1
    )
}

#[cfg(target_os = "linux")]
pub(super) fn raptor_indices(
    browser: &hardware::Browser,
    pid: u16,
) -> Option<std::ops::Range<usize>> {
    (pid == crate::catalog::display::FAST && browser.separate_raptors())
        .then_some(0..browser.raptors.usb.len())
}

fn device_tiles(browser: &hardware::Browser) -> Vec<Tile> {
    let mut tiles = Vec::new();
    for pid in device_pids(browser) {
        #[cfg(target_os = "linux")]
        if let Some(indices) = raptor_indices(browser, pid) {
            tiles.extend(indices.map(Tile::Raptor));
            continue;
        }
        tiles.push(Tile::Product(pid, None));
    }
    tiles
}

#[derive(PartialEq, Eq)]
pub(super) struct Location {
    pub(super) workspace: Option<crate::catalog::units::Unit>,
    source: Option<(u16, u16, games::Source)>,
    #[cfg(target_os = "linux")]
    raptor: Option<crate::catalog::display::Target>,
    page: Screen,
    device: Option<product_page::Position>,
    macro_tab: usize,
    games: Option<games::Browse>,
}

impl Location {
    pub(super) fn available(&self, app: &App) -> bool {
        if self.workspace != app.devices.current.map(|(unit, _)| unit) {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Some(target) = &self.raptor {
            return app.hardware.raptors.usb.contains(target);
        }
        self.source.is_none_or(|(model, pid, source)| {
            app.inventory_available()
                && source.confirmed()
                && (self.page.group() != Workspace::Mouse || (app.online && app.pid == pid))
                && app
                    .hardware
                    .connected
                    .iter()
                    .filter(|&&id| id == pid)
                    .count()
                    == 1
                && source == games::Source::capture(app, model, pid)
        })
    }
}

impl Desktop {
    pub(super) fn exchange_history(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.back, &mut other.back);
        std::mem::swap(&mut self.forward, &mut other.forward);
    }
    pub(super) fn destination(&self, forward: bool) -> Option<&Location> {
        if forward {
            self.forward.last()
        } else {
            self.back.last()
        }
    }
    pub(super) fn discard_destination(&mut self, forward: bool) {
        self.history(forward).0.pop();
    }
    fn history(&mut self, forward: bool) -> (&mut Vec<Location>, &mut Vec<Location>) {
        if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        }
    }
}

impl App {
    fn location(&self) -> Location {
        let device = (self.page == Screen::Product)
            .then(|| self.product.position())
            .flatten();
        let endpoint = device
            .and_then(|d| PRODUCTS.get(&d.pid).map(|p| (p.model, d.pid)))
            .or_else(|| match self.page.group() {
                Workspace::Mouse if self.online => Some((WIRED, self.pid)),
                Workspace::Dock => Some((DOCK, DOCK)),
                _ => None,
            });
        Location {
            workspace: self.devices.current.map(|(unit, _)| unit),
            source: endpoint.and_then(|(model, pid)| {
                self.hardware.arrival(pid)?;
                let source = games::Source::capture(self, model, pid);
                Some((model, pid, source))
            }),
            page: self.page,
            games: self.game_location(),
            #[cfg(target_os = "linux")]
            raptor: device
                .filter(|p| p.pid == crate::catalog::display::FAST)
                .and_then(|_| self.hardware.raptor.clone()),
            device,
            macro_tab: if self.page == Screen::Macro {
                self.editor.view
            } else {
                0
            },
        }
    }
    pub(super) fn keep_position(&mut self) -> Location {
        let current = self.location();
        if let Some(pos) = current.device {
            self.desk.positions.insert(pos.pid, pos);
        }
        current
    }
    pub(super) fn remember_location(&mut self) {
        let current = self.keep_position();
        if !self.desk.arriving {
            self.remember(current);
        }
    }
    fn remember(&mut self, current: Location) {
        if self.desk.back.last() != Some(&current) {
            if self.desk.back.len() == 256 {
                self.desk.back.remove(0);
            }
            self.desk.back.push(current);
        }
        self.desk.forward.clear();
    }
    // The destination editor has its own last page. Opening it should add
    // only the page we just left to the shared window history.
    pub(super) fn enter_workspace(
        &mut self,
        origin: Option<Location>,
        open: impl FnOnce(&mut Self),
    ) {
        if let Some(origin) = origin {
            self.remember(origin);
            self.desk.arriving = true;
        }
        open(self);
        self.desk.arriving = false;
    }
    pub(super) fn go(&mut self, page: Screen) {
        if page == Screen::Dashboard && self.devices.current.is_some() {
            self.change_device(units::Destination::Primary(None));
            return;
        }
        let parent = match page {
            Screen::WifiLights => Screen::Devices,
            Screen::StartupLighting => Screen::LightingSettings,
            _ => page,
        };
        if self.page != parent && self.defer_assignment(assignment::Leave::Page(page)) {
            return;
        }
        self.desk.reveal_card = (parent != page).then_some(page);
        let page = parent;
        if self.page != page {
            self.remember_location();
            self.leave_profile_games();
            self.product.close_assignment();
            self.reset_assignment_link();
            self.product.stop_previews();
            self.product.oled.leave();
            self.page = page;
            self.desk.arranging = false;
            self.desk.assignment = false;
            self.desk.buttons.close();
            self.desk.more = false;
        }
    }
    pub(super) fn reveal_card(&mut self, ui: &Ui, card: Screen) {
        if self.desk.reveal_card == Some(card) {
            ui.scroll_to_cursor(Some(Align::Min));
            self.desk.reveal_card = None;
        }
    }

    // eframe's optional URL opener is disabled in this build. Use the
    // same checked OS launcher as App Shortcuts and surface any failure.
    pub(super) fn open_website(&mut self, url: String) {
        if let Err(e) = crate::launcher::Launch::Website(url).open() {
            self.info(format!("Could not open the browser. {e}"));
        }
    }

    pub(super) fn info(&mut self, s: impl Into<String>) {
        self.desk.message = Some(s.into());
    }
    pub(super) fn info_dialog(&mut self, ctx: &Context) {
        if self.report.showing() || self.audio_route.recovery_dialog(ctx) {
            return;
        }
        let alert = self.desk.cooling_alerts.front();
        let Some(message) = alert.or(self.desk.message.as_ref()).map(notice) else {
            return;
        };
        let cooling = alert.is_some();
        let bounds = ctx.content_rect();
        let mut read = false;
        let id = if cooling { "cooling-alert" } else { "info" };
        let m = Modal::new(Id::new(id)).show(ctx, |ui| {
            ui.set_width((bounds.width() - 62.).clamp(200., 420.));
            heading(ui, crate::APP_NAME);
            ScrollArea::vertical()
                .max_height((bounds.height() - 180.).max(80.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    // Some fonts draw stacked tone marks above the line box.
                    // Leave room inside the scroll clip at either end.
                    ui.add_space(5.);
                    ui.label(message);
                    ui.add_space(5.);
                });
            if cooling {
                return command(ui, tr("Close")).clicked();
            }
            let review = self.mouse_review();
            if review.is_some()
                || self.switch_report_prompt()
                || self.page == Screen::Macro && self.failed_onboard_macro_report()
                || matches!(
                    self.page.group(),
                    Workspace::Mouse | Workspace::Dock | Workspace::Product
                )
            {
                ui.horizontal_wrapped(|ui| {
                    if review.is_some() {
                        let available = self.ready()
                            && !self.edits_pending()
                            && !self.switching_busy()
                            && !self.pair.busy()
                            && !self.stopped
                            && !self.closing
                            && self.confirmation.is_none()
                            && self.recorder.is_none();
                        read = primary(ui, tr("Read controls"), available);
                    }
                    self.device_report_button(ui, None);
                });
            }
            command(ui, tr("Close")).clicked()
        });
        if cooling {
            if m.inner {
                self.desk.cooling_alerts.pop_front();
            }
            return;
        }
        if m.inner
            && let Some(message) = &self.desk.message
        {
            self.game_keys.acknowledge_release(message);
        }
        if read || m.inner || m.should_close() {
            self.desk.message = None;
        }
        if read {
            // Refresh the current snapshot in place. Reopening a session
            // could release the live profile or replay remembered settings.
            self.read_assignments();
        }
    }
    pub(super) fn jump(&mut self, forward: bool) {
        if self.desk.destination(forward).is_none()
            || self.defer_assignment(assignment::Leave::Back(forward))
        {
            return;
        }
        if self.recorder.is_some() || self.editor.game_take.is_some() {
            return;
        }
        while let Some(target) = self.desk.destination(forward) {
            if target.workspace != self.devices.current.map(|(unit, _)| unit) {
                self.change_device(units::Destination::History(target.workspace, forward));
                return;
            }
            if target.available(self) {
                self.jump_here(forward, None);
                return;
            }
            self.desk.discard_destination(forward);
        }
    }
    pub(super) fn jump_here(&mut self, forward: bool, origin: Option<Location>) {
        #[cfg(target_os = "linux")]
        if let Some(target) = self
            .desk
            .destination(forward)
            .and_then(|l| l.raptor.as_ref())
            && self.hardware.raptor.as_ref() != Some(target)
        {
            let target = target.clone();
            self.desk.raptor_origin = origin;
            self.switch_raptor(target, Some(forward));
            return;
        }
        self.finish_jump(forward, origin);
    }
    fn finish_jump(&mut self, forward: bool, origin: Option<Location>) {
        let current = origin.unwrap_or_else(|| self.keep_position());
        let (history, opposite) = self.desk.history(forward);
        if let Some(location) = history.pop() {
            opposite.push(current);
            self.product.close_assignment();
            self.reset_assignment_link();
            self.product.stop_previews();
            self.product.oled.leave();
            self.desk.reveal_card = None;
            self.desk.arranging = false;
            self.page = location.page;
            self.restore_game_location(location.games);
            if let Some(pos) = location.device {
                #[cfg(target_os = "linux")]
                if let Some(target) = location.raptor
                    && self.hardware.raptor.as_ref() != Some(&target)
                {
                    self.hardware.select_raptor(target);
                }
                self.hardware.select(pos.pid);
                self.product.return_to(pos);
                self.hardware.queue_read(pos.pid);
            }
            if self.page == Screen::Macro {
                self.editor.view = location.macro_tab;
            }
            self.desk.assignment = false;
            self.desk.buttons.close();
            self.desk.more = false;
        }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn resume_raptor_jump(&mut self, target: &crate::catalog::display::Target) -> bool {
        let Some(forward) = self.desk.raptor_jump.take() else {
            return false;
        };
        let (history, _) = self.desk.history(forward);
        if history.last().and_then(|l| l.raptor.as_ref()) != Some(target) {
            return false;
        }
        let origin = self.desk.raptor_origin.take();
        self.finish_jump(forward, origin);
        true
    }
    pub(super) fn header(&mut self, ui: &mut Ui) {
        self.desk.game_toolbar_in_header = false;
        if self.onboard.is_none() {
            self.desktop_input(ui);
        }
        let r = ui.max_rect();
        let o = r.min;
        let w = r.width();
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(r, 0, BG);
        ui.painter().rect_filled(rect(o, 0., 0., w, 40.), 0, BLACK);
        let end = if self.page.in_studio() { 82. } else { 124. };
        ui.painter().rect_filled(rect(o, 0., end, w, 2.), 0, BLACK);
        let x = self.workspace_tabs(ui, o, w);
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let drag = ui.interact(
            rect(o, x, 0., w - x - 144., 40.),
            ui.id().with("drag"),
            Sense::click_and_drag(),
        );
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        } else if primary_pointer(&drag) && drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        for i in 0..3 {
            let b = rect(o, w - 144. + 48. * i as f32, 0., 48., 39.);
            let res = self.window_button(hit(ui, b, ("window", i)), i, max);
            if res.hovered() {
                ui.painter().rect_filled(
                    b,
                    0,
                    if i == 2 {
                        Color32::from_rgb(190, 42, 40)
                    } else {
                        BG
                    },
                );
            }
            let c = b.center();
            let d = vec2(6., 6.);
            match i {
                0 => line(ui, c - vec2(6., 0.), c + vec2(6., 0.), SOFT),
                1 => {
                    if max {
                        border(
                            ui,
                            Rect::from_center_size(c + vec2(2., -2.), Vec2::splat(11.)),
                            0,
                            SOFT,
                        );
                    }
                    border(ui, Rect::from_center_size(c, Vec2::splat(12.)), 0, SOFT);
                }
                _ => {
                    line(ui, c - d, c + d, SOFT);
                    line(ui, c + vec2(-6., 6.), c + vec2(6., -6.), SOFT);
                }
            }
            if res.clicked() {
                match i {
                    0 => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                    1 => ctx.send_viewport_cmd(ViewportCommand::Maximized(!max)),
                    _ => self.close_window(&ctx),
                }
            }
        }
        for i in 0..2 {
            let c = o + vec2(18. + i as f32 * 40., 60.);
            let col = if self.desk.destination(i == 1).is_some() {
                let res = icon_button(
                    hit(
                        ui,
                        Rect::from_center_size(c, Vec2::splat(30.)),
                        ("history", i),
                    ),
                    if i == 0 {
                        tr("Navigate back")
                    } else {
                        tr("Navigate forward")
                    },
                );
                if res.clicked() {
                    self.jump(i == 1);
                }
                if res.hovered() { GREEN } else { INK }
            } else {
                EDGE
            };
            let dx = if i == 0 { 2.5 } else { -2.5 };
            for dy in [-5., 5.] {
                ui.painter()
                    .line_segment([c + vec2(dx, dy), c - vec2(dx, 0.)], Stroke::new(2., col));
            }
        }
        self.artwork.symbol(ui, "refresh", o + vec2(98., 60.), 19.);
        let refresh_key = self.refresh_key(ui);
        let refresh = hit(
            ui,
            rect(o, 83., 45., 30., 30.),
            ("refresh", self.page, self.hardware.selected),
        );
        let label = match self.page {
            Screen::Macro => tr("Refresh the macro library"),
            Screen::Games | Screen::LinkedDevices => tr("Scan for installed games"),
            _ => tr("Refresh devices and live settings. Keeps unsaved edits."),
        };
        refresh.widget_info(|| WidgetInfo::labeled(WidgetType::Button, refresh.enabled(), label));
        if refresh
            .on_hover_ui(|ui| {
                if self.refresh_shortcut_enabled() {
                    ui.label(format!("{label} · F5"));
                } else {
                    ui.label(label);
                }
                if self.page == Screen::Dashboard && self.devices.current.is_none() {
                    ui.weak(format!(
                        "{} > {}",
                        tr("Devices & Modules"),
                        tr("Scan paired Bluetooth")
                    ));
                }
            })
            .clicked()
            || refresh_key
        {
            match self.page {
                Screen::Macro => self.refresh_macros(),
                Screen::Games => self.refresh_game_discovery(ui.ctx()),
                Screen::LinkedDevices => self.scan_games(ui.ctx()),
                _ => {
                    if !self.refresh_light(ui.ctx()) {
                        self.refresh_devices()
                    }
                }
            }
        }
        // A tab click may have selected a new connection this frame.
        let active = self
            .hardware
            .selected
            .and_then(|pid| crate::catalog::PRODUCTS.get(&pid));
        let title = match self.page.group() {
            Workspace::Product => active.map_or_else(
                || tr("DEVICES & MODULES").into(),
                |p| {
                    #[cfg(target_os = "linux")]
                    if p.pid == crate::catalog::display::FAST
                        && let Some(target) = &self.hardware.raptor
                        && let Some(index) = self
                            .hardware
                            .raptors
                            .usb
                            .iter()
                            .position(|usb| usb == target)
                    {
                        return device_title(&raptor_title(index));
                    }
                    device_title(p.name)
                },
            ),
            Workspace::Dock => device_title(self.profile_device_name(Target::Dock)),
            Workspace::Mouse => device_title(self.profile_device_name(Target::Mouse)),
            Workspace::Dashboard => crate::APP_NAME.into(),
            Workspace::Studio => tr("CHROMA STUDIO").into(),
            Workspace::Macros => tr("MACRO").into(),
            Workspace::Games => tr("LINKED GAMES").into(),
            Workspace::Settings => tr("SETTINGS").into(),
        };
        let title = if let Some((unit, n)) = self.devices.current {
            if matches!(
                self.page.group(),
                Workspace::Settings | Workspace::Games | Workspace::Macros | Workspace::Studio
            ) {
                format!("{title} · {} ({n})", PRODUCTS[&unit.pid].name)
            } else {
                format!("{title} ({n})")
            }
        } else {
            title
        };
        let language = self.language_menu(ui, o + vec2(w - 145., 60.));
        let center = o + vec2(w / 2., 60.);
        let bridge = self.bridge_busy();
        let count = usize::from(self.surround.is_some())
            + usize::from(self.audio_route.active())
            + usize::from(self.meter_active())
            + usize::from(bridge)
            + usize::from(self.freyja.active())
            + usize::from(self.mixer.session.is_some())
            + usize::from(self.keyboard_block_status().is_some());
        let count = count + usize::from(!self.app_audio.is_empty());
        let width = (language.left() - center.x - 12.) * 2.;
        let width = if count > 0 {
            let reserved = o.x + 135. + SESSION_ICON_WIDTH * count as f32;
            width.min(((center.x - reserved) * 2.).max(32.))
        } else {
            width
        };
        let galley = input_line(ui, &title, 14., width, SOFT);
        let title_rect = Rect::from_center_size(center, galley.size());
        if galley.elided {
            ui.interact(title_rect, ui.id().with("full-title"), Sense::hover())
                .on_hover_text(title);
        }
        ui.painter().galley(title_rect.min, galley, SOFT);
        // Keep temporary system-wide changes visible on every page. Measure
        // against the actual title so long model names never cover Stop.
        let mut start = o + vec2(135., 60.);
        // Reserve every icon before adding translated captions. Leave four
        // points between each caption and the next icon's 14-point radius.
        let mut room = title_rect.left() - start.x - SESSION_ICON_WIDTH * count as f32;
        let mut stop = |id, label: &str, hint: &str| {
            let width = (17. + text_width(ui, label, 13.) + 4. + 14.).max(115.);
            let extra = width - SESSION_ICON_WIDTH;
            let wide = room >= extra;
            let clicked = stop_session(ui, start, id, wide, label, hint);
            start.x += SESSION_ICON_WIDTH;
            if wide {
                start.x += extra;
                room -= extra;
            }
            clicked
        };
        if bridge && stop("bridge", "Chroma Link", tr("Stop lighting bridge")) {
            self.stop_bridge();
        }
        if self.meter_active() && stop("meter", tr("Audio Meter"), tr("Stop Audio Meter")) {
            self.stop_meter();
        }
        if self.freyja.active()
            && stop(
                "haptics",
                tr("Haptics"),
                if self.freyja.game_active() {
                    tr("Stop game haptics")
                } else if self.freyja.impact_active().is_some() {
                    tr("Stop impact pulses")
                } else {
                    tr("Stop audio pulses and close the playback monitor")
                },
            )
        {
            let game = self.freyja.game_active();
            self.freyja.stop();
            self.hardware.message = if game {
                "Game haptics stopped."
            } else {
                "Audio pulses stopped."
            }
            .into();
        }
        if let Some(s) = &self.mixer.session
            && stop(
                "mixer",
                if s.started() {
                    tr("Mixer live")
                } else {
                    tr("Opening…")
                },
                tr("Stop Stream Mixer and close audio inputs"),
            )
        {
            s.stop();
        }
        if self.audio_route.active()
            && stop("route", tr("Surround"), tr("Stop audio preview or routing"))
        {
            self.audio_route.stop();
        }
        if let Some(s) = &self.surround {
            let label = if !s.opened() {
                tr("Opening…")
            } else if s.mode == crate::catalog::levels::surround::Mode::Sidetone {
                tr("Local sidetone")
            } else if s.mode == crate::catalog::levels::surround::Mode::Mic {
                tr("Mic preview")
            } else {
                tr("Surround")
            };
            if stop("surround", label, tr("Stop audio preview or routing")) {
                s.stop();
            }
        }
        if !self.app_audio.is_empty() {
            let label = if self
                .app_audio
                .contains_key(&crate::catalog::levels::Flow::Capture)
            {
                if self.app_audio.len() > 1 {
                    tr("Mic + audio")
                } else {
                    tr("App mic")
                }
            } else {
                tr("App audio")
            };
            if stop("apps", label, tr("Stop audio processing for apps")) {
                for s in self.app_audio.values() {
                    s.stop();
                }
            }
        }
        if let Some((label, hint)) = self.keyboard_block_status()
            && stop("keyboard", label, &hint)
        {
            self.user_stop_keyboard_blocks();
        }
        for (i, s) in ["grid", "gear", "home"].into_iter().enumerate() {
            let c = o + vec2(w - 108. + i as f32 * 44., 60.);
            self.artwork.symbol(ui, s, c, [26., 18., 20.][i]);
            if icon_button(
                hit(
                    ui,
                    Rect::from_center_size(c, Vec2::splat(29.)),
                    ("utility", i),
                ),
                tr(["Devices & Modules", "Settings", "Local profiles"][i]),
            )
            .clicked()
            {
                self.go([Screen::Devices, Screen::Settings, Screen::Profiles][i]);
            }
        }
        let group = self.page.group();
        let mut tabs = vec![];
        match group {
            Workspace::Product => {
                if let Some(p) = active {
                    self.product_header(ui, o, p);
                }
                return;
            }
            Workspace::Dashboard => tabs.extend([
                (Screen::Dashboard, "DASHBOARD", 90.),
                (Screen::Devices, "DEVICES & MODULES", 136.),
                (Screen::Shortcuts, "APP SHORTCUTS", 120.),
            ]),
            Workspace::Studio => return,
            Workspace::Macros => {
                self.macro_header(ui, o);
                return;
            }
            Workspace::Games => {
                tabs.extend([
                    (Screen::Games, "GAMES", 61.),
                    (Screen::LinkedDevices, "DEVICES", 74.),
                ]);
            }

            Workspace::Settings => {
                tabs.extend([
                    (Screen::Settings, "GENERAL", 75.),
                    (Screen::General, "DEVICES", 75.),
                    (Screen::LightingSettings, "LIGHTING", 75.),
                    (Screen::AudioSettings, "AUDIO", 68.),
                    (Screen::Profiles, "PROFILES", 85.),
                    (Screen::Integrations, "INTEGRATIONS", 110.),
                    (Screen::AboutSettings, "ABOUT", 75.),
                ]);
            }
            Workspace::Dock => tabs.extend([
                (Screen::Pairing, "PAIRING", 90.),
                (Screen::DockLighting, "LIGHTING", 75.),
            ]),
            Workspace::Mouse => {
                tabs.extend([
                    (Screen::Customize, "CUSTOMIZE", 85.),
                    (Screen::Performance, "PERFORMANCE", 105.),
                ]);
                if self.page == Screen::Scrolling {
                    tabs.push((Screen::Scrolling, "SCROLLING", 90.));
                }
                tabs.extend([
                    (Screen::Lighting, "LIGHTING", 75.),
                    (Screen::Power, "POWER", 61.),
                    (Screen::Calibration, "CALIBRATION", 96.),
                ]);
            }
        }
        let min_x = match group {
            Workspace::Dashboard => 24.,
            Workspace::Settings | Workspace::Games => 8.,
            _ => 357.,
        };
        if let Some(page) = page_tabs(ui, o, w, min_x, &mut tabs, self.page) {
            self.go(page);
        }
        // Keep the gallery controls on the same row as the centered tabs.
        // Narrow windows retain the wrapped toolbar in the scrollable page.
        if group == Workspace::Games && self.page == Screen::Games {
            let tab_width = tabs.iter().map(|t| t.2 + 20.).sum::<f32>() - 20.;
            let game_filter_width = self.game_gallery_filter_width(ui) + 16.;
            if (w - tab_width) / 2. >= game_filter_width.max(280.) + 16. {
                self.desk.game_toolbar_in_header = true;
                let mut actions = child(ui, rect(o, 8., 86., 280., 32.), "game-header-actions");
                actions.horizontal(|ui| self.game_gallery_actions(ui));
                let mut filters = child(
                    ui,
                    rect(o, w - game_filter_width - 8., 83., game_filter_width, 39.),
                    "game-header-filters",
                );
                filters.horizontal(|ui| self.game_gallery_filters(ui));
            }
        }
        if matches!(group, Workspace::Mouse | Workspace::Dock) {
            self.artwork.symbol(ui, "layers", o + vec2(21., 101.), 21.);
            self.selector(
                ui,
                o,
                if group == Workspace::Dock {
                    Target::Dock
                } else {
                    Target::Mouse
                },
            );
            let dock = group == Workspace::Dock;
            self.profile_menu_button(
                ui,
                o + vec2(297., 101.),
                profiles::Group::Dedicated(if dock { Target::Dock } else { Target::Mouse }),
                if dock { DOCK } else { WIRED },
            );
            if group == Workspace::Mouse && self.supports_onboard() {
                self.artwork.symbol(ui, "memory", o + vec2(333., 101.), 18.);
                if icon_button(
                    hit(ui, rect(o, 320., 87., 26., 28.), "onboard"),
                    tr("Onboard profiles"),
                )
                .clicked()
                {
                    self.open_onboard();
                }
            }
            if group == Workspace::Mouse {
                Self::draw_charge(ui, o + vec2(w - 45., 101.), self.mouse_charge());
            }
            self.artwork
                .symbol(ui, "help", o + vec2(w - 21., 101.), 20.);
            if icon_button(hit(ui, rect(o, w - 32., 90., 22., 22.), "help"), tr("Help")).clicked() {
                let help = if group == Workspace::Dock {
                    tr(
                        "Choose a dock profile to review its lighting before writing it. Change a single control to save just that setting.",
                    )
                } else if self.live_mouse() && self.mouse_preview() {
                    tr(
                        "Local buttons and DPI are active. Other edits stay on this computer to protect the current onboard slot. Use the memory icon to review a full write.",
                    )
                } else if self.mouse_preview() {
                    tr(
                        "Preview keeps changes on this computer. Choose a profile from the main list to activate it.",
                    )
                } else {
                    tr(
                        "Choose a local profile to activate its buttons and DPI or a linked profile to switch onboard slots. Choose Preview without switching to edit a local copy. Use the memory icon to review stored settings.",
                    )
                };
                self.info(
                    [help, &self.msg, &self.notice]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n\n"),
                );
            }
        }
    }
    pub(super) fn mouse_charge(&self) -> Option<crate::catalog::Battery> {
        if self.stopped {
            None
        } else if self.online {
            self.snap.battery.map(|n| (n, self.snap.charging))
        } else {
            ROUTES.iter().find_map(|r| self.hardware.route_charge(r.id))
        }
    }

    pub(super) fn card_status(&self, pid: u16) -> &str {
        // Keep saved selections visible even while previewing an unsaved edit.
        match Screen::dedicated(pid) {
            Some(Screen::Pairing) => self.selected_profile(Target::Dock).map_or_else(
                || {
                    if self.online && route(self.pid).pid == pid {
                        tr("On dock")
                    } else if pid == DOCK && self.hardware.connected.contains(&pid) {
                        tr("Connected")
                    } else {
                        tr("Offline")
                    }
                },
                |p| p.name.as_str(),
            ),
            Some(_) => self.selected_profile(Target::Mouse).map_or(
                if self.online {
                    tr("On mouse")
                } else {
                    tr("Offline")
                },
                |p| p.name.as_str(),
            ),
            None => PRODUCTS.get(&pid).map_or(tr("USB device"), |p| {
                self.library
                    .products
                    .get(&p.model)
                    .map_or(tr(p.family), |set| &set.selected)
            }),
        }
    }

    pub(super) fn draw_charge(ui: &Ui, at: Pos2, power: Option<crate::catalog::Battery>) -> Rect {
        let (level, charging) =
            power.map_or((None, false), |(n, c)| (Some(n), c.active() == Some(true)));
        let n = level.map_or_else(|| "—".to_owned(), |n| format!("{n}%"));
        let label = text(ui, at - vec2(14., 0.), Align2::RIGHT_CENTER, n, 14., INK);
        let color = if level.is_some() { GREEN } else { EDGE };
        let p = ui.painter();
        let center = at.round_to_pixels(ui.pixels_per_point());
        let tip = Rect::from_center_size(center - vec2(0., 9.), vec2(4., 4.));
        let body = Rect::from_center_size(center, vec2(10., 18.));
        p.rect_filled(tip, 0.6, color);
        p.rect_filled(body, 1.4, color);
        if level.is_some() && charging {
            // The bolt is concave. Overlap the two halves at the waist to
            // avoid a seam, and keep the tips inside the battery at any DPI.
            for direction in [-1., 1.] {
                let points = [vec2(1.65, -5.8), vec2(0.25, 0.9), vec2(-3., 0.9)];
                p.add(Shape::convex_polygon(
                    points.map(|v| center + v * direction).to_vec(),
                    BLACK,
                    Stroke::NONE,
                ));
            }
        }
        label.union(tip).union(body)
    }

    pub(super) fn overview(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let o = ui.cursor().min;
        let mut y = self.dashboard_toolbar(ui, o, w);
        let board = dashboard::Board::new(self, w, ui.ctx().zoom_factor());
        let tile = board.tile;
        let columns = board.columns;
        let mut change = None;
        for (section, label) in [tr("DEVICES"), tr("MODULES")].into_iter().enumerate() {
            let b = rect(o, 30., y, 160., 27.);
            let at = b.left_center() + vec2(5., 0.);
            let open = !self.dashboard_layout().collapsed[section];
            let d = if open { vec2(0., 3.) } else { vec2(3., 0.) };
            let e = vec2(d.y, -d.x) * 1.6;
            ui.painter().add(Shape::convex_polygon(
                vec![at - d + e, at - d - e, at + d],
                SOFT,
                Stroke::NONE,
            ));
            label_at(ui, o, 50., y + 13., label);
            let toggle = hit(ui, b, ("dashboard-section", section));
            toggle.widget_info(|| {
                WidgetInfo::selected(WidgetType::Button, toggle.enabled(), open, label)
            });
            if toggle.clicked() {
                let mut next = self.dashboard_layout().clone();
                next.collapsed[section] = open;
                self.save_dashboard_layout(next);
            }
            y += 32.;
            if !open {
                continue;
            }
            let items = &board.sections[section];
            if items.is_empty() {
                let hint = if self.scan.is_some() {
                    tr("Scanning for devices…")
                } else {
                    tr("No devices detected. Browse the catalog in Devices & Modules.")
                };
                label_at(ui, o, 50., y + 13., hint);
                y += 44.;
                continue;
            }
            for (slot, card) in items.iter().enumerate() {
                let item = card.tile;
                let r = rect(
                    o,
                    30. + (tile + 20.) * (slot % columns) as f32,
                    y + (slot / columns) as f32 * 240.,
                    tile,
                    220.,
                );
                ui.painter().rect_filled(r, 5, PANEL);
                let (response, movement) = board.response(ui, r, section, slot);
                change = change.or(movement);
                if response.hovered() {
                    border(ui, r, 5, GREEN);
                }
                let peer = match item {
                    Tile::Unit(unit, pid) => self.devices.card(unit, pid),
                    _ => None,
                };
                let item = match item {
                    Tile::Unit(_, pid) => Tile::Product(pid, None),
                    #[cfg(target_os = "linux")]
                    Tile::Raptor(_) => Tile::Product(crate::catalog::display::FAST, None),
                    other => other,
                };
                if let Tile::Product(pid, saved) = item {
                    let light = saved.map(|idx| self.wifi.lights[idx]);
                    let product = PRODUCTS.get(&pid);
                    let art = product.and_then(|p| {
                        CARD_ART.iter().find(|(model, ..)| {
                            *model == p.model && PRODUCTS[model].dedicated() == p.dedicated()
                        })
                    });
                    let charge_at = r.right_top() + vec2(-23., 24.);
                    let charge = match Screen::dedicated(pid) {
                        Some(Screen::Pairing) => None,
                        Some(_) => Some(Self::draw_charge(
                            ui,
                            charge_at,
                            peer.map_or_else(|| self.mouse_charge(), |p| p.charge),
                        )),
                        None if light.is_none() => {
                            let power = if let Some(peer) = peer {
                                peer.charge
                            } else if self.stopped {
                                None
                            } else {
                                self.hardware.catalog_charge(pid)
                            };
                            (power.is_some()
                                || product.is_some_and(|p| p.battery_control().is_some()))
                            .then(|| Self::draw_charge(ui, charge_at, power))
                        }
                        None => None,
                    };
                    let title = if let Some(name) = light.and_then(|l| self.wifi.lights.alias(l)) {
                        name.to_owned()
                    } else if let Some(&(model, ..)) = art {
                        peer.map_or_else(
                            || device_title(PRODUCTS[&model].name),
                            |c| device_title(&c.title()),
                        )
                    } else {
                        let name = product.map_or(tr("Unknown device"), |p| p.name);
                        match card.tile {
                            #[cfg(target_os = "linux")]
                            Tile::Raptor(index) => raptor_title(index),
                            _ => peer.map_or_else(|| name.to_uppercase(), |c| c.title()),
                        }
                    };
                    let status = light.map_or_else(
                        || {
                            peer.map_or_else(
                                || self.card_status(pid).to_owned(),
                                |c| c.status.clone(),
                            )
                        },
                        |l| trf!("Saved Wi-Fi light · {0}", l.suffix()),
                    );
                    response.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, response.enabled(), &title)
                    });
                    let image = card_content(
                        ui,
                        &response,
                        title,
                        &status,
                        charge,
                        art.map(|&(_, _, size)| size),
                    );
                    if let Some(&(_, key, _)) = art {
                        self.artwork.draw(ui, key, image);
                    } else if let Some(p) = product {
                        if !self.photos.draw(ui, p.model, image) {
                            self.artwork
                                .device_symbol(ui, p.family, image.center(), 64.);
                        }
                    } else {
                        let center = image.center();
                        ui.painter().circle(center, 44., BG, Stroke::new(1., EDGE));
                        text(
                            ui,
                            center,
                            Align2::CENTER_CENTER,
                            format!("{pid:04X}"),
                            20.,
                            GREEN,
                        );
                    }
                    if !board.arranging {
                        card.pairing_menu(self, &response);
                    }
                    if !board.arranging && response.clicked() {
                        match card.tile {
                            #[cfg(target_os = "linux")]
                            Tile::Raptor(index) => self.open_raptor(index),
                            Tile::Unit(unit, pid) => {
                                self.change_device(units::Destination::Device(unit, pid))
                            }
                            _ => {
                                if let Some(l) = light {
                                    self.open_light(ui.ctx(), l);
                                } else {
                                    self.open_product(pid);
                                }
                            }
                        }
                    }
                } else if let Tile::Module(i) = item {
                    let center = r.center_top() + vec2(0., 76.);
                    let (icon, page) = [
                        ("wifi", Screen::Devices),
                        ("profiles", Screen::Profiles),
                        ("games", Screen::Games),
                        ("macro", Screen::Macro),
                        ("studio", Screen::GamerRoom),
                    ][i];
                    self.artwork.symbol(ui, icon, center, 101.);
                    response.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, response.enabled(), tr(MODULES[i]))
                    });
                    let title = ui.painter().layout(
                        tr(MODULES[i]).to_string(),
                        FontId::proportional(14.),
                        INK,
                        tile - 16.,
                    );
                    ui.painter().galley(
                        center + vec2(-title.size().x / 2., 82. - title.size().y / 2.),
                        title,
                        INK,
                    );
                    if !board.arranging && response.clicked() {
                        if i == 0 {
                            self.wifi.open = true;
                        } else {
                            self.go(page);
                        }
                    }
                }
            }
            y += 240. * items.len().div_ceil(columns) as f32 - if section == 0 { 5. } else { 0. };
        }
        if let Some(change) = change {
            board.save(self, change);
            ui.ctx().request_repaint();
        }
        ui.allocate_space(vec2(w, y));
    }

    #[cfg(target_os = "linux")]
    pub(in crate::ui) fn usb_access_command(ui: &mut Ui, name: Option<String>, setup: String) {
        ui.horizontal_wrapped(|ui| {
            if let Some(name) = name {
                ui.label(name);
            }
            let copied = ui.make_persistent_id("copied");
            let now = ui.input(|i| i.time);
            if command(ui, tr("Copy setup command")).clicked() {
                ui.ctx().copy_text(setup.clone());
                ui.data_mut(|d| d.insert_temp(copied, now + 3.));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(3));
            }
            if ui
                .data(|d| d.get_temp::<f64>(copied))
                .is_some_and(|end| end > now)
            {
                ui.colored_label(GREEN, tr("Copied"));
            }
        });
        ui.collapsing(tr("Review command"), |ui| {
            ui.add(
                Label::new(RichText::new(setup).monospace())
                    .wrap()
                    .selectable(true),
            );
        });
    }

    #[cfg(target_os = "linux")]
    fn linux_permission_row(
        ui: &mut Ui,
        pid: u16,
        setup: String,
        extra: Option<crate::catalog::units::access::Permission>,
    ) {
        use crate::catalog::units::access;
        ui.push_id(pid, |ui| {
            let label = format!("{} · 1532:{pid:04X}", PRODUCTS[&pid].name);
            if let Some(access::Permission::WholeUsb(rule)) = extra {
                ui.label(label);
                caption(ui, tr("Linux provides no control interface for this keyboard. This rule gives apps in your desktop session access to the entire USB device, including key input."));
                Self::usb_access_command(ui, None, rule);
            } else {
                Self::usb_access_command(ui, Some(label), setup);
                if let Some(access::Permission::DpiButtons(rule)) = extra {
                    ui.collapsing(tr("DPI button access"), |ui| {
                        caption(ui, tr("Only needed for local playback. This also lets apps in your desktop session read keystrokes from this mouse model."));
                        ui.push_id("dpi", |ui| Self::usb_access_command(ui, None, rule));
                    });
                }
            }
            if let Some(pairing) = access::pairing_commands(pid) {
                ui.collapsing(tr("Pairing permissions"), |ui| {
                    caption(ui, tr("Only needed to pair a device. This also lets apps in your desktop session read keystrokes and mouse input from this receiver."));
                    ui.push_id("pairing", |ui| Self::usb_access_command(ui, None, pairing));
                });
            }
        });
    }

    #[cfg(target_os = "linux")]
    fn linux_permissions(&self, ui: &mut Ui) {
        use crate::catalog::units::access;
        // Receivers can also list a paired child. Only a physical USB
        // interface has a hidraw node that a udev rule can match.
        let devices = self
            .hardware
            .arrivals
            .values()
            .chain(&self.hardware.units)
            .filter(|u| !u.bluetooth && access::interface(u.pid).is_some())
            .map(|u| (u.pid, *u))
            .collect::<std::collections::BTreeMap<_, _>>();
        if devices.is_empty() {
            return;
        }
        card(ui, |ui| {
            heading(ui, tr("Linux device permissions"));
            caption(
                ui,
                tr(
                    "A listed device can still need permission. Run each affected device’s command in your desktop terminal outside any container. Unplug and reconnect the USB device, then open its page to check access.",
                ),
            );
            caption(
                ui,
                tr(
                    "This grants apps in the active desktop session access to this model’s control interface. It may also carry input events. Only use it on a trusted computer.",
                ),
            );
            for (pid, unit) in devices {
                // Cache the USB descriptor check by physical arrival. A
                // reconnect gets its own result, even at the same port.
                let mut extra = None;
                if let Some(check) = access::permission_check(unit) {
                    use std::sync::{Arc, OnceLock};
                    let key = ui.make_persistent_id(("usb-permission", unit));
                    let result = ui
                        .data(|d| d.get_temp::<Arc<OnceLock<Option<access::Permission>>>>(key))
                        .unwrap_or_else(|| {
                            let result = Arc::new(OnceLock::new());
                            let output = result.clone();
                            let ctx = ui.ctx().clone();
                            if std::thread::Builder::new()
                                .name("usb-permissions".into())
                                .spawn(move || {
                                    let _ = output.set(check());
                                    ctx.request_repaint();
                                })
                                .is_err()
                            {
                                let _ = result.set(None);
                            }
                            ui.data_mut(|d| d.insert_temp(key, result.clone()));
                            result
                        });
                    let Some(command) = result.get() else {
                        ui.label(tr("Checking USB devices…"));
                        continue;
                    };
                    extra.clone_from(command);
                }
                let Some(setup) = access::commands(pid) else {
                    continue;
                };
                Self::linux_permission_row(ui, pid, setup, extra);
            }
            if crate::foreground::LINUX_SESSION.wayland {
                self.wayland_keyboard_choice(ui);
            }
        });
    }

    fn polling_devices(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, tr("Full-screen polling"));
            ui.horizontal_wrapped(|ui| {
            let mut found = false;
            for pid in self.hardware.connected_models() {
                if let Some(p) = PRODUCTS.get(&pid).filter(|p| p.switching()) {
                    found = true;
                    let tab = p.polling_tab().unwrap_or("Performance");
                    if command(ui, format!("{} · {}", p.name, tr(tab))).clicked() {
                        self.open_performance(p);
                    }
                }
            }
            if !found {
                caption(
                    ui,
                    tr(
                        "Connect a device that supports switching polling rates for full-screen apps.",
                    ),
                );
            }
            if command(ui, tr("Devices & Modules")).clicked() {
                self.go(Screen::Devices);
            }
            });
        });
    }
    pub(super) fn settings(&mut self, ui: &mut Ui) {
        match self.page {
            Screen::LinkedDevices => {
                self.linked_devices(ui);
            }
            Screen::Shortcuts => self.shortcuts(ui),
            _ => {
                self.general_connection_settings(ui);
                self.about_settings(ui);
            }
        }
    }
    pub(super) fn linked_device_polling(&mut self, ui: &mut Ui, extent: f32) {
        ui.horizontal_top(|ui| {
                    // Align with the device cards and leave room for polling controls.
                    ui.spacing_mut().item_spacing.x = 0.;
                    ui.add_space(12.);
                    ui.allocate_ui_with_layout(
                        vec2(extent, 0.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(extent);
                            if !self.has_profile_target(Target::Mouse) {
                                self.polling_devices(ui);
                                return;
                            }
                            card(ui, |ui| {
                                heading(ui, tr("Full-screen polling"));
                                ui.checkbox(&mut self.p.smart, tr("Smart Polling Rate Switcher"));
                                caption(
                                    ui,
                                    tr(
                                        "Enter full-screen game executable names, separated by commas. Leave blank to match all full-screen apps.",
                                    ),
                                );
                                ui.add(
                                    TextEdit::singleline(&mut self.p.games)
                                        .desired_width(ui.available_width())
                                        .hint_text("game.exe, another.exe"),
                                );
                                ui.label(tr("Polling rate in game"));
                                let supported = self.mouse_rates();
                                let selected = self.p.edit_rate(self.pid, true);
                                if let Some(hz) =
                                    hardware::rate_choices(ui, supported, u16::MAX, Some(*selected))
                                {
                                    *selected = hz;
                                }
                            })
                        },
                    );
                });
    }

    fn general_connection_settings(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, tr("Connection status"));
            if self.online {
                let active = route(self.pid);
                ui.label(format!("{}   •   {}", active.model.name, tr(active.name)));
            }
            if !self.msg.is_empty() {
                ui.label(notice(&self.msg));
            }
            if !self.notice.is_empty() && self.notice != self.msg {
                caption(ui, notice(&self.notice));
            }
            if self.inventory_available() && self.hardware.inventory_current {
                let count = device_pids(&self.hardware).len()
                    + self
                        .devices
                        .cards
                        .iter()
                        .filter(|card| {
                            self.devices
                                .current
                                .is_none_or(|(unit, _)| unit != card.unit)
                        })
                        .count()
                    + self.devices.primary.len();
                ui.colored_label(GREEN, format!("{} · {count}", tr("Connected")));
            } else if self.hardware.inventory_failed() {
                caption(ui, tr("Unknown"));
            } else {
                caption(ui, tr("Waiting for device…"));
            }
            if self.online {
                ui.label(trf!(
                    "Onboard profile {0}    •    {1} × {2} DPI    •    {3}",
                    self.snap.slot,
                    self.snap.dpi[0],
                    self.snap.dpi[1],
                    self.reported_rate()
                ));
            }
            ui.add_enabled_ui(self.pending.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(Raised(
                            Button::new(tr("Auto detect"))
                                .min_size(vec2(ui.available_width(), 28.)),
                            false,
                        ))
                        .clicked()
                    {
                        self.detect_devices()
                    }
                    for r in ROUTES {
                        if !self.hardware.connected.contains(&r.pid)
                            || (r.paired().is_some()
                                && !self.hardware.paired_routes.contains(&r.id))
                        {
                            continue;
                        }
                        let label = if r.paired().is_some() {
                            tr("Paired dock")
                        } else {
                            tr(r.name)
                        };
                        if command(ui, label).clicked() {
                            self.send(Job::Open(r.id));
                        }
                    }
                });
            });
            if let Some(e) = &self.load_error {
                ui.colored_label(GREEN, notice(e));
            }
            self.device_report_button(ui, None);
        });
        #[cfg(target_os = "linux")]
        {
            self.linux_permissions(ui);
            if crate::foreground::LINUX_SESSION.wayland {
                expandable_card(ui, "Wayland", "wayland-setup", |ui| {
                    let mut choices = self.usb_inputs(false);
                    for item in self.usb_inputs(true) {
                        if !choices.iter().any(|(u, _)| *u == item.0) {
                            choices.push(item);
                        }
                    }
                    self.desk.wayland_setup.show(ui, &choices);
                });
            }
        }
        #[cfg(target_os = "macos")]
        mac_permissions::show(ui);
    }

    fn about_settings(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(6.);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(70.), Sense::hover());
                self.artwork.draw(ui, "home", rect);
                ui.label(
                    RichText::new(format!("UnSynapsed {}", crate::update::CURRENT))
                        .size(22.)
                        .strong(),
                );
                ui.add_space(8.);
            });
            ui.label(tr(
                "UnSynapsed is an open-source control panel for Razer devices.",
            ));
            caption(
                ui,
                tr(
                    "Profiles and macros stay on this computer. UnSynapsed runs without a cloud login, automatic update checks or telemetry.",
                ),
            );
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("♡").color(GREEN).strong());
                ui.label(
                    RichText::new(tr("Thanks to our contributors"))
                        .color(GREEN)
                        .strong(),
                );
            });
            ui.horizontal_wrapped(|ui| {
                for name in [
                    "remesis",
                    "MChirodea",
                    "dudedagger42",
                    "Firely0",
                    "MDecru",
                    "AnuragSakharkar",
                    "ipsi",
                    "OOOytun",
                    "theantihero",
                ] {
                    let url = format!("https://github.com/{name}");
                    if ui
                        .link(RichText::new(format!("@{name}")).color(GREEN))
                        .on_hover_text(&url)
                        .clicked()
                    {
                        self.open_website(url);
                    }
                }
            });
            ui.separator();
            ui.collapsing("MIT", |ui| {
                ui.label(include_str!("../../LICENSE"));
            });
            ui.collapsing("Corsair HS80 MAX", |ui| {
                ui.label(include_str!("../../docs/hs80-protocol-notice.txt"));
            });
            ui.collapsing(tr("Headphone audio measurements"), |ui| {
                ui.label("Bill Gardner and Keith Martin, HRTF Measurements of a KEMAR Dummy-Head Microphone. Copyright 1994 MIT Media Laboratory.");
            });
            ui.collapsing(tr("Unicode character data"), |ui| {
                ui.label(include_str!("../../assets/unicode-license.txt"));
            });
            ui.collapsing(tr("Fonts and flags"), |ui| {
                ui.label(include_str!("../../assets/languages/fonts/OFL.txt"));
                ui.separator();
                ui.label(include_str!("../../assets/languages/flags/LICENSE.md"));
            });
        });
    }
}
pub(super) fn icon_button(response: Response, label: &str) -> Response {
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    response.on_hover_text(label)
}

const SESSION_ICON_WIDTH: f32 = 36.;
fn stop_session(
    ui: &mut Ui,
    center: Pos2,
    id: &'static str,
    wide: bool,
    label: &str,
    hint: &str,
) -> bool {
    let mut area = Rect::from_center_size(center, Vec2::splat(28.));
    if wide {
        let label = text(
            ui,
            center + vec2(17., 0.),
            Align2::LEFT_CENTER,
            label,
            13.,
            GREEN,
        );
        area = area.union(label);
    }
    let button = icon_button(hit(ui, area, ("session-stop", id)), hint);
    let color = if button.hovered() {
        Color32::WHITE
    } else {
        GREEN
    };
    ui.painter()
        .circle_stroke(center, 10., Stroke::new(1.5, color));
    ui.painter()
        .rect_filled(Rect::from_center_size(center, Vec2::splat(8.)), 1, color);
    button.clicked()
}
/// Lay out the caption first so a wrapped name leaves room for the profile.
/// Return the remaining space for the device picture.
fn card_content(
    ui: &Ui,
    response: &Response,
    title: String,
    status: &str,
    charge: Option<Rect>,
    artwork: Option<Vec2>,
) -> Rect {
    let r = response.rect;
    let width = (r.width() - 24.).max(1.);
    let mut job = text::LayoutJob::simple(title, FontId::proportional(14.), INK, width);
    job.halign = Align::Center;
    job.wrap.max_rows = 2;
    let name = ui.painter().layout_job(job);
    let size = if artwork.is_some() { 12. } else { 13. };
    let row = input_line(ui, status, size, width, GREEN);
    if name.elided {
        response
            .clone()
            .on_hover_text(format!("{}\n{status}", name.text()));
    } else if row.elided {
        response.clone().on_hover_text(status);
    }
    let profile = r.center_bottom() - vec2(0., 27.) - row.size() * 0.5;
    let at = pos2(r.center().x, profile.y - 5. - name.size().y);
    ui.painter().galley(at, name, INK);
    ui.painter().galley(profile, row, GREEN);

    // Narrow mouse artwork can sit beside the battery. Wide photos need
    // the full width below both the percentage and the icon.
    let margin = artwork.map_or(24., |s| ((r.width() - s.x) * 0.5).max(24.));
    let mut area = r.shrink2(vec2(margin, 14.)).with_max_y(at.y - 10.);
    if let Some(badge) = charge
        && area.intersects(badge.expand(9.))
    {
        area.min.y = badge.bottom() + 9.;
    }
    if let Some(native) = artwork {
        photos::fit(area, native)
    } else {
        Rect::from_center_size(area.center(), vec2(area.width(), area.height().min(108.)))
    }
}

pub(super) fn tab(ui: &mut Ui, b: Rect, id: impl AsIdSalt, t: &str, current: bool) -> bool {
    // Several destinations share a caption, even within one language.
    let resp = hit(ui, b, ("section", id));
    resp.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, resp.enabled(), current, t)
    });
    if current {
        ui.painter().rect_filled(b, 16, GREEN);
    }
    text(
        ui,
        b.center(),
        Align2::CENTER_CENTER,
        t,
        12.,
        if current {
            BLACK
        } else if resp.hovered() {
            INK
        } else {
            SOFT
        },
    );
    resp.clicked()
}

fn page_tabs(
    ui: &mut Ui,
    o: Pos2,
    w: f32,
    min_x: f32,
    tabs: &mut [(Screen, &str, f32)],
    current: Screen,
) -> Option<Screen> {
    for (_, title, width) in tabs.iter_mut() {
        *title = tr(title);
        let text = ui
            .painter()
            .layout_no_wrap((*title).into(), FontId::proportional(12.), INK);
        *width = f32::max(*width, text.size().x.ceil() + 20.);
    }
    let total = tabs.iter().map(|t| t.2 + 20.).sum::<f32>() - 20.;
    let start = ((w - total) / 2.).max(min_x);
    let right = (w - 16.).max(start);
    // Each tab below includes its trailing gap. Only spend that gap
    // when the overflow menu is actually needed.
    let room = if start + total <= right {
        right - start + 20.
    } else {
        (right - start - 46.).max(0.)
    };
    let mut left = room
        - tabs
            .iter()
            .filter(|t| t.0 == current)
            .map(|t| t.2 + 20.)
            .sum::<f32>();
    let mut visible = Vec::new();
    let mut hidden = Vec::new();
    for &(page, title, width) in tabs.iter() {
        let needed = width + 20.;
        if page == current || needed <= left {
            if page != current {
                left -= needed;
            }
            visible.push((page, title, width));
        } else {
            hidden.push((page, title));
        }
    }
    let mut action = None;
    let mut x = start;
    for (page, title, width) in visible {
        if tab(
            ui,
            rect(o, x, 87., width, 28.),
            page,
            title,
            current == page,
        ) {
            action = Some(page);
        }
        x += width + 20.;
    }
    if !hidden.is_empty() {
        let mut menu = child(ui, rect(o, x, 87., 42., 28.), "more-pages");
        menu.menu_button(RichText::new("•••").size(14.), |ui| {
            ui.set_max_width(240.);
            for (page, title) in hidden {
                if ui
                    .push_id(page, |ui| ui.selectable_label(current == page, title))
                    .inner
                    .clicked()
                {
                    action = Some(page);
                    ui.close();
                }
            }
        });
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::Inventory;

    fn header_frame(ctx: &Context, app: &mut App, events: Vec<Event>) -> FullOutput {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 940.)),
                events,
                ..Default::default()
            },
            |ui| app.header(ui),
        )
    }

    fn click(pos: Pos2, pressed: bool) -> Event {
        crate::ui::test_input::button(pos, PointerButton::Primary, pressed)
    }

    #[test]
    fn switching_pages_between_press_and_release_does_not_activate_a_different_devices_tab() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.go(Screen::Games);
        let out = header_frame(&ctx, &mut app, vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == tr("DEVICES") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap();
        header_frame(&ctx, &mut app, vec![Event::PointerMoved(pos)]);
        header_frame(&ctx, &mut app, vec![click(pos, true)]);
        app.go(Screen::Settings);
        header_frame(&ctx, &mut app, vec![click(pos, false)]);
        assert_eq!(app.page, Screen::Settings);
    }

    #[test]
    fn title_drag_requires_an_uninterrupted_primary_press() {
        use crate::ui::test_input::button;
        for mixed in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let start = pos2(1080., 19.);
            header_frame(&ctx, &mut app, vec![Event::PointerMoved(start)]);
            if mixed {
                header_frame(
                    &ctx,
                    &mut app,
                    vec![button(start, PointerButton::Secondary, true)],
                );
            }
            header_frame(&ctx, &mut app, vec![click(start, true)]);
            let out = header_frame(
                &ctx,
                &mut app,
                vec![Event::PointerMoved(start + vec2(40., 0.))],
            );
            assert_eq!(
                out.viewport_output[&ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::StartDrag),
                !mixed
            );
        }
    }

    #[test]
    fn translated_session_captions_fit_before_the_next_stop_button() {
        use crate::catalog::levels::{
            Flow::Capture,
            surround::{Mode, Session},
        };
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut monitor = Session::simulated_monitor(0x560, Default::default());
        monitor.mode = Mode::Sidetone;
        app.surround = Some(monitor);
        app.app_audio
            .insert(Capture, Session::simulated_app_mic(0x555).into());
        for language in Language::ALL {
            language.labels(|| {
                configure_fonts(&ctx);
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 600.)),
                        ..Default::default()
                    },
                    |ui| {
                        app.header(ui);
                        let area = |id: &str| {
                            ctx.read_response(ui.id().with(("session-stop", id)))
                                .unwrap()
                                .rect
                        };
                        let first = area("surround");
                        let next = area("apps");
                        assert!(
                            first.width() > 28. && first.right() < next.left(),
                            "{language:?} {first:?} {next:?}"
                        );
                    },
                );
            });
        }
    }

    #[test]
    fn releasing_stop_does_not_close_another_session_that_moved_into_its_place() {
        use crate::catalog::levels::{Flow::Capture, surround::Session};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.surround = Some(Session::simulated_monitor(0x560, Default::default()));
        app.app_audio
            .insert(Capture, Session::simulated_app_mic(0x555).into());
        let pos = pos2(135., 60.);
        header_frame(&ctx, &mut app, vec![Event::PointerMoved(pos)]);
        header_frame(&ctx, &mut app, vec![click(pos, true)]);
        app.surround = None;
        header_frame(&ctx, &mut app, vec![click(pos, false)]);
        assert!(app.app_audio[&Capture].opened());
        header_frame(&ctx, &mut app, vec![click(pos, true)]);
        let out = header_frame(&ctx, &mut app, vec![click(pos, false)]);
        assert!(!app.app_audio[&Capture].opened());
        assert!(out.platform_output.events.iter().any(|e| {
            let info = e.widget_info();
            info.typ == WidgetType::Button
                && info.label.as_deref() == Some(tr("Stop audio processing for apps"))
        }));
    }

    fn labels(ctx: &Context, app: &mut App) -> Vec<String> {
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 940.)),
                ..Default::default()
            },
            |ui| {
                let r = ui.max_rect();
                app.header(&mut child(ui, r.with_max_y(r.top() + 126.), "header"));
                if app.page == Screen::Dashboard {
                    app.overview(&mut child(ui, r.with_min_y(r.top() + 126.), "body"));
                }
            },
        )
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
    }

    #[test]
    fn settings_v2_tabs_fit_all_languages() {
        let ctx = Context::default();
        style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        app.page = Screen::Integrations;
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for width in [920., 1280.] {
                let frame = offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 630.)),
                        ..Default::default()
                    },
                    |ui| app.header(ui),
                );
                for label in [
                    "GENERAL",
                    "DEVICES",
                    "LIGHTING",
                    "PROFILES",
                    "INTEGRATIONS",
                    "ABOUT",
                ] {
                    assert!(
                        frame.shapes.iter().any(|shape| matches!(&shape.shape,
                            Shape::Text(t) if t.galley.text() == tr(label)
                                && shape.clip_rect.expand(0.5).contains_rect(t.visual_bounding_rect()))),
                        "{} {label} at {width}",
                        language.code()
                    );
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dpi_access_is_opt_in_and_copying_it_never_copies_the_control_rule() {
        use crate::catalog::units::access::Permission;
        let ctx = Context::default();
        ctx.global_style_mut(|s| s.animation_time = 0.);
        let frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 540., 610.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    App::linux_permission_row(
                        ui,
                        0x005c,
                        "controls".into(),
                        Some(Permission::DpiButtons("buttons".into())),
                    )
                },
            )
        };
        let positions = |label: &str| {
            frame(vec![])
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let click = |pos| {
            frame(vec![Event::PointerMoved(pos)]);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            };
            frame(vec![button(true)]);
            frame(vec![button(false)]).platform_output.commands
        };
        assert_eq!(positions("Copy setup command").len(), 1);
        assert!(click(positions("DPI button access")[0]).is_empty());
        assert_eq!(positions("Only needed for local playback. This also lets apps in your desktop session read keystrokes from this mouse model.").len(), 1);
        let copies = positions("Copy setup command");
        assert_eq!(copies.len(), 2);
        assert!(
            matches!(click(copies[1]).as_slice(), [OutputCommand::CopyText(s)] if s == "buttons")
        );
        assert!(
            matches!(click(copies[0]).as_slice(), [OutputCommand::CopyText(s)] if s == "controls")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn permissions_offers_each_physical_control_once_and_only_copies_the_selected_rule() {
        use crate::catalog::units::{Unit, access};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mouse = Unit::new(0x00ef, b"mouse", 1);
        app.hardware.arrivals.insert(mouse.pid, mouse);
        app.hardware.units = vec![
            mouse,
            Unit::new(0x0568, b"audio", 1),
            Unit::paired(0x0567, b"bt"),
            Unit::new(0x00f1, b"dock", 1),
        ];
        let frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1000., 810.)),
                    events,
                    ..Default::default()
                },
                |ui| app.linux_permissions(ui),
            )
        };
        let out = frame(vec![]);
        let buttons: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "Copy setup command" => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .collect();
        assert_eq!(buttons.len(), 3);
        assert_eq!(
            out.shapes
                .iter()
                .filter(
                    |s| matches!(&s.shape, Shape::Text(t) if t.galley.text()=="Pairing permissions")
                )
                .count(),
            1
        );
        assert!(out.platform_output.commands.is_empty());
        let pos = buttons[2];
        frame(vec![Event::PointerMoved(pos)]);
        let click = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        frame(vec![click(true)]);
        let out = frame(vec![click(false)]);
        assert!(
            matches!(out.platform_output.commands.as_slice(), [OutputCommand::CopyText(s)] if Some(s) == access::commands(0x0568).as_ref())
        );
    }

    #[test]
    fn wide_macro_workspace_centers_controls_and_click_targets_together() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.page = Screen::Macro;
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 2560., 1440.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let r = ui.max_rect();
                    app.header(&mut child(ui, r.with_max_y(126.), "header"));
                    app.macros(&mut child(ui, r.with_min_y(126.), "body"));
                },
            )
        };
        let output = frame(vec![]);
        let label = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == name => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap()
        };
        assert!((label("MY MACROS").x + label("KEY BINDS").x - 2560.).abs() < 2.);
        let pos = label("DELAY");
        assert!((728.0..978.0).contains(&pos.x));
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        assert!(matches!(app.seq.steps.as_slice(), [Step::Delay(_)]));
    }

    fn paired_app(ctx: &Context, profiles: &[(Target, &str)]) -> App {
        let mut app = App::workspace(ctx);
        app.pid = DOCK;
        app.online = true;
        app.hardware.refresh(
            Ok(Inventory {
                usb: vec![DOCK],
                paired_routes: [DOCK].into(),
                ..Default::default()
            }),
            true,
        );
        for &(target, name) in profiles {
            app.library.profiles.push(Profile {
                target,
                name: name.into(),
                ..Default::default()
            });
            app.library.selected.insert(target, name.into());
        }
        app
    }

    #[test]
    fn dock_card_distinguishes_receiver_connection_from_dedicated_session() {
        let ctx = Context::default();
        let mut app = paired_app(&ctx, &[]);
        assert_eq!(app.card_status(DOCK), tr("On dock"));
        app.pid = crate::model::DONGLE;
        assert_eq!(app.card_status(DOCK), tr("Connected"));
        assert_eq!(app.card_status(app.pid), tr("On mouse"));
        app.pid = DOCK;
        app.online = false;
        assert_eq!(app.card_status(DOCK), tr("Connected"));
        app.hardware.connected.clear();
        assert_eq!(app.card_status(DOCK), tr("Offline"));
        let mut saved = paired_app(&ctx, &[(Target::Dock, "Desk")]);
        saved.online = false;
        assert_eq!(saved.card_status(DOCK), "Desk");
    }

    #[test]
    fn dashboard_localizes_sections_and_tiles_but_preserves_devices_and_profile_names() {
        let ctx = Context::default();
        let mut app = paired_app(&ctx, &[(Target::Mouse, "Save"), (Target::Dock, "Settings")]);
        app.show_device_settings();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let visible = labels(&ctx, &mut app);
            for source in ["DEVICES", "MODULES"].into_iter().chain(MODULES) {
                let label = tr(source);
                assert!(visible.iter().any(|s| s == label), "{language:?}: {source}");
                // The product name stays the same in every language.
                if language == Language::Japanese && source != "CHROMA STUDIO" {
                    assert_ne!(label, source);
                }
            }
            for original in [
                "RAZER MOUSE DOCK V2 PRO",
                "RAZER NAGA V3 PRO",
                "Save",
                "Settings",
            ] {
                assert!(
                    visible.iter().any(|s| s == original),
                    "{language:?}: {original}"
                );
            }
            for (draw, source) in [
                (App::gamer_room as fn(&mut App, &mut Ui), "EFFECT LAYERS"),
                (App::wifi_lights, "Wi-Fi lights"),
                (App::lighting_scenes, "Lighting scenes"),
                (App::startup_lighting_page, "Startup lighting"),
            ] {
                let out = offscreen_frame(&ctx, RawInput::default(), |ui| draw(&mut app, ui));
                let visible: Vec<_> = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect();
                let label = crate::i18n::uppercase(tr(source));
                assert!(
                    visible.iter().any(|s| s == &label),
                    "{language:?}: {source}"
                );
                if language == Language::Japanese {
                    assert_ne!(tr(source), source, "{source}");
                }
            }
            if language == Language::Japanese {
                for source in [
                    "Add Group",
                    "Higher values smooth color changes over a longer time.",
                    "Ambient Awareness",
                    "Blend",
                    "Edit region",
                    "Fit all",
                    "More effects",
                    "PLAYBACK",
                    "Presets",
                    "Properties",
                    "Region",
                    "Trash",
                    "WI-FI LIGHTS",
                    "LIGHTING SCENES",
                    "SYNC LIGHTING",
                    "STARTUP LIGHTING",
                    "Startup lighting",
                ] {
                    assert_ne!(tr(source), source, "Japanese: {source}");
                }
            }
        }
        Language::English.activate();
    }

    #[test]
    fn cards_follow_saved_selections_across_reconnect_and_ignore_unsaved_names() {
        let ctx = Context::default();
        let mut app = paired_app(
            &ctx,
            &[
                (Target::Mouse, "First Game"),
                (Target::Mouse, "Other Game"),
                (Target::Dock, "DeSk"),
            ],
        );
        app.show_device_settings();
        let names = labels(&ctx, &mut app);
        assert!(names.iter().any(|n| n == "Other Game"));
        assert!(names.iter().any(|n| n == "DeSk"));
        assert!(names.iter().all(|n| n != "On mouse" && n != "On dock"));
        app.p.name = "Unsaved".into();
        app.library
            .selected
            .insert(Target::Mouse, "First Game".into());
        let names = labels(&ctx, &mut app);
        assert!(names.iter().any(|n| n == "First Game"));
        assert!(names.iter().all(|n| n != "Unsaved" && n != "Other Game"));
        // A removed selection must never match a different device's profile.
        app.library
            .selected
            .insert(Target::Dock, "First Game".into());
        app.library.selected.remove(&Target::Mouse);
        let names = labels(&ctx, &mut app);
        assert!(names.iter().any(|n| n == "On dock"));
        assert!(names.iter().any(|n| n == "On mouse"));
    }

    #[test]
    fn device_headers_follow_the_cards_after_a_live_read() {
        let ctx = Context::default();
        let mut app = paired_app(
            &ctx,
            &[(Target::Mouse, "mIxEd Case"), (Target::Dock, "Desk")],
        );
        let library = app.library.clone();
        app.show_device_settings();
        let mut next = app.snap.clone();
        next.profile.sleep = 600;
        app.refresh_settings(next, crate::worker::KeyRead::Unchanged);
        let draft = app.p.clone();
        let dock = app.desk.dock.clone();
        for page in [
            Screen::Pairing,
            Screen::DockLighting,
            Screen::Customize,
            Screen::Performance,
            Screen::Lighting,
            Screen::Power,
            Screen::Calibration,
        ] {
            app.page = page;
            let (expected, other) = if matches!(page, Screen::Pairing | Screen::DockLighting) {
                ("Desk", "mIxEd Case")
            } else {
                ("mIxEd Case", "Desk")
            };
            // Render only the header so a dashboard label can't mask a broken selector.
            let names = labels(&ctx, &mut app);
            assert!(names.iter().any(|n| n == expected), "{page:?}: {names:?}");
            assert!(
                names
                    .iter()
                    .all(|n| n != other && n != "On mouse" && n != "On dock")
            );
        }
        assert_eq!(app.p.sleep, 600);
        assert_eq!(app.p, draft);
        assert_eq!(app.desk.dock, dock);
        assert!(app.library == library);
        assert!(!app.needs_apply(Section::All));
    }

    #[test]
    fn dashboard_and_tabs_follow_inventory_even_with_a_saved_v2_profile() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.library.products.entry(0xa7).or_default();
        let mut scan = Inventory {
            usb: vec![DOCK],
            paired_routes: [DOCK].into(),
            ..Default::default()
        };
        app.hardware.refresh(Ok(scan.clone()), true);
        let start = labels(&ctx, &mut app);
        assert!(start.iter().all(|name| !name.contains("NAGA V2 PRO")));
        scan.usb.push(0xa7);
        app.hardware.refresh(Ok(scan.clone()), false);
        app.hardware.select(0xa7);
        let attached = labels(&ctx, &mut app);
        for name in ["NAGA V2 PRO", "RAZER NAGA V2 PRO"] {
            assert!(attached.iter().any(|s| s == name));
        }
        scan.usb.pop();
        app.hardware.refresh(Ok(scan), false);
        let detached = labels(&ctx, &mut app);
        assert!(detached.iter().all(|name| !name.contains("NAGA V2 PRO")));
        for name in [
            "MOUSE DOCK V2 PRO",
            "NAGA V3 PRO",
            "RAZER MOUSE DOCK V2 PRO",
            "RAZER NAGA V3 PRO",
        ] {
            assert!(detached.iter().any(|s| s == name), "{name}");
        }
        assert_eq!(app.hardware.selected, Some(0xa7));
        assert!(app.library.products.contains_key(&0xa7));
    }

    #[test]
    fn dashboard_pictures_clear_the_battery_name_and_profile_at_display_scales() {
        let ctx = Context::default();
        style::configure(&ctx);
        let mut app = App::workspace(&ctx);
        let dir = tempfile::tempdir().unwrap();
        app.test_desktop(&dir);
        let mut layout = app.dashboard_layout().clone();
        layout.collapsed[1] = true;
        assert!(app.save_dashboard_layout(layout));
        let profile = "A long selected profile that cannot fit on a single dashboard card";
        // Exercise every catalog picture plus the BlackWidow V3 Mini and
        // BlackShark V3 X receiver routes, which use their wired models' art.
        for product in PRODUCTS
            .values()
            .filter(|p| p.variant == "Main" || matches!(p.pid, 0x271 | 0x57d))
        {
            let pid = product.pid;
            app.library
                .products
                .entry(product.model)
                .or_default()
                .selected = profile.into();
            for (width, scale, power) in [
                (
                    920.,
                    0.71875,
                    Some((100, crate::catalog::Charge::Known(true))),
                ),
                (1280., 1., Some((100, crate::catalog::Charge::Known(false)))),
                (1280., 1.25, None),
                (1280., 1.5, Some((0, crate::catalog::Charge::Known(true)))),
                (1280., 2., Some((100, crate::catalog::Charge::Known(true)))),
            ] {
                let meter = product.battery_control().is_some() || pid == WIRED;
                app.online = true;
                app.snap.battery = power.map(|(level, _)| level);
                app.snap.charging = power.map(|(_, c)| c).unwrap_or_default();
                app.hardware.refresh(
                    Ok(Inventory {
                        usb: vec![pid],
                        battery: power
                            .filter(|_| meter)
                            .map(|p| (pid, p))
                            .into_iter()
                            .collect(),
                        ..Default::default()
                    }),
                    true,
                );
                let mut input = RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., width, 630.)),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let frame = offscreen_frame(&ctx, input, |ui| app.overview(ui));
                let card = frame
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Rect(r) if r.fill == PANEL && r.rect.height() == 220. => {
                            Some(r.rect)
                        }
                        _ => None,
                    })
                    .unwrap();
                let mut image = Rect::NOTHING;
                let mut charge = Rect::NOTHING;
                let mut labels = vec![];
                for s in &frame.shapes {
                    let bounds = s.shape.visual_bounding_rect();
                    if !card.contains(bounds.center()) {
                        continue;
                    }
                    match &s.shape {
                        Shape::Mesh(_) => image = image.union(bounds),
                        Shape::Text(t) if matches!(t.galley.text(), "100%" | "0%" | "—") => {
                            charge = charge.union(bounds)
                        }
                        Shape::Rect(r) if matches!(r.fill, GREEN | EDGE) => {
                            charge = charge.union(bounds)
                        }
                        Shape::Text(t) => labels.push(t.galley.rect.translate(t.pos.to_vec2())),
                        _ => {}
                    }
                }
                assert_eq!(charge.is_positive(), meter, "{pid:04X} at {scale}");
                assert!(
                    image.is_positive() && card.contains_rect(image),
                    "{pid:04X} at {scale}"
                );
                assert!(!image.expand(6.).intersects(charge), "{pid:04X} at {scale}");
                assert_eq!(labels.len(), 2, "{pid:04X} at {scale}");
                assert!(labels.iter().all(|label| card.contains_rect(*label)));
                assert!(image.bottom() + 6. <= labels[0].top());
                assert!(labels[0].bottom() + 3. <= labels[1].top());
            }
        }
    }

    #[test]
    fn charging_bolt_follows_the_flag_even_at_one_hundred_percent() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let bolts = |app: &App| {
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                App::draw_charge(ui, pos2(100., 32.), app.mouse_charge());
            });
            frame.shapes.iter().filter(|s| {
                matches!(&s.shape, Shape::Path(p) if p.fill == BLACK && p.points.len() == 3)
            }).count()
        };
        app.hardware.refresh(
            Ok(Inventory {
                usb: vec![DOCK],
                paired_routes: [DOCK].into(),
                battery: [(DOCK, (100, crate::catalog::Charge::Known(true)))].into(),
                ..Default::default()
            }),
            false,
        );
        assert_eq!(bolts(&app), 2);
        app.online = true;
        app.snap.battery = Some(100);
        for active in [false, true, false] {
            app.snap.charging = crate::catalog::Charge::Known(active);
            assert_eq!(bolts(&app), if active { 2 } else { 0 });
        }
        app.snap.battery = None;
        assert_eq!(bolts(&app), 0);
    }

    #[test]
    fn a_bare_dock_never_invents_a_mouse_and_multiple_transports_share_one_tile() {
        let mut browser = hardware::Browser::default();
        assert!(device_pids(&browser).is_empty());
        browser.discovered(Ok(vec![DOCK]));
        assert_eq!(device_pids(&browser), [DOCK]);
        browser.discovered(Ok(vec![0x46, DOCK, WIRED, DONGLE, 0xa8, NAGA_V2]));
        assert_eq!(device_pids(&browser), [NAGA_V2, DOCK, WIRED, 0x46]);
        browser.select(0xa8);
        assert_eq!(device_pids(&browser), [0xa8, DOCK, WIRED, 0x46]);
        browser.discovered(Ok(vec![0xe9, DONGLE]));
        assert_eq!(device_pids(&browser).len(), 2);
        assert_eq!(Screen::dedicated(0xe9), None);
        assert_eq!(Screen::dedicated(DONGLE), Some(Screen::Customize));
    }

    #[test]
    fn chroma_studio_has_its_own_tab_and_the_dashboard_keeps_its_pages() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let frame = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 600.)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let r = ui.max_rect();
                    app.header(&mut child(ui, r.with_max_y(r.top() + 126.), "header"));
                },
            )
        };
        let home = frame(&mut app, vec![]);
        ctx.global_style_mut(|s| s.interaction.tooltip_delay = 0.);
        let hover = vec![Event::PointerMoved(pos2(98., 60.))];
        frame(&mut app, hover.clone());
        frame(&mut app, hover.clone());
        let tip = frame(&mut app, hover);
        assert!(tip.shapes.iter().any(|s| matches!(
            &s.shape,
            Shape::Text(t) if t.galley.text() == "Devices & Modules > Scan paired Bluetooth"
        )));
        assert!(app.pending.is_none());
        frame(&mut app, vec![Event::PointerGone]);
        for label in [
            "GAMER ROOM",
            "CHROMA STUDIO",
            "WI-FI LIGHTS",
            "LIGHTING SCENES",
            "SYNC LIGHTING",
            "STARTUP LIGHTING",
        ] {
            assert!(
                !home.shapes.iter().any(|s| matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == label)),
                "unexpected tab {label}"
            );
        }
        for (label, page) in [
            ("DEVICES & MODULES", Screen::Devices),
            ("APP SHORTCUTS", Screen::Shortcuts),
            ("DASHBOARD", Screen::Dashboard),
            ("STUDIO", Screen::GamerRoom),
        ] {
            let pos = frame(&mut app, vec![])
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing tab {label}"));
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(&mut app, vec![Event::PointerMoved(pos), button(true)]);
            frame(&mut app, vec![button(false)]);
            assert_eq!(app.page, page, "{label}");
        }
        // Its scene editors belong to the same tab and have no sub-tabs.
        for page in [
            Screen::GamerRoom,
            Screen::LightingScenes,
            Screen::SyncLighting,
        ] {
            app.go(page);
            let studio = frame(&mut app, vec![]);
            let shown = |label: &str| {
                studio.shapes.iter().any(|s| {
                    matches!(&s.shape,
                    Shape::Text(t) if t.galley.text() == label)
                })
            };
            assert!(shown("STUDIO") && shown("CHROMA STUDIO"), "{page:?}");
            assert!(!shown("DASHBOARD"), "{page:?}");
        }
    }
}
