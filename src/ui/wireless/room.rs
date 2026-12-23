//! Device pages for explicitly saved Wi-Fi lights. A PID identifies a
//! layout, never a physical lamp. Route every edit by its saved identity.
use super::*;
use crate::wifi::{
    room::{Action, Control, Event, Options},
    strip,
};
use std::collections::BTreeMap;
mod panel;

#[derive(Default)]
pub(super) struct Room {
    last_error: Option<String>,
    controllers: BTreeMap<String, Control>,
    advanced: bool,
    rules_preview: Option<Options>,
}
impl Room {
    pub(super) fn active(&self, light: Light) -> bool {
        self.controllers.contains_key(&light.key())
    }
    pub(super) fn busy(&self) -> bool {
        self.controllers.values().any(|c| c.waiting || c.stopping())
    }
    pub(super) fn stop_light(&mut self, l: Light) {
        if let Some(c) = self.controllers.get_mut(&l.key()) {
            c.stop();
        }
    }
    fn reset_view(&mut self) {
        self.rules_preview = None;
        self.advanced = false;
    }
}

impl WifiDialog {
    pub(in crate::ui) fn light_error(&mut self) -> Option<String> {
        self.room.last_error.take()
    }
    pub(in crate::ui) fn controlling_room(&self) -> bool {
        !self.room.controllers.is_empty()
    }
    pub(in crate::ui) fn stop_room(&mut self) -> bool {
        for s in self.room.controllers.values_mut() {
            s.stop()
        }
        self.controlling_room()
    }
    pub(super) fn poll_room(&mut self, ctx: &Context) {
        let mut alert = None;
        self.room.controllers.retain(|_, ctrl| {
            let l = ctrl.light;
            while let Some(event) = ctrl.poll() {
                match event {
                    Event::Ready(state, playing, message) => {
                        ctrl.playing = playing;
                        ctrl.waiting = false;
                        ctrl.controls = Some(state);
                        if self.selected == Some(l) {
                            self.message = message.into();
                            self.preview = None;
                        }
                    }
                    Event::End(result) => {
                        if let Err(e) = result {
                            let reason = format!("{} · {}. {e:#}", l.name(), l.suffix());
                            self.message = reason.clone();
                            alert = Some(reason);
                        } else if self.selected == Some(l) {
                            self.message =
                                "Normal mode restored. Read settings to check the light.".into();
                        }
                        if self.selected == Some(l) {
                            self.controls = None;
                            self.preview = None;
                        }
                        return false;
                    }
                }
            }
            true
        });
        if let Some(reason) = alert {
            self.room.last_error = Some(reason);
        }
        if self.room.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    fn show_unit(&mut self, ctx: &Context, l: Light) {
        if self.pending.is_some() {
            return;
        }
        self.setup = false;
        self.clear_setup();
        self.selected = Some(l);
        self.controls = None;
        self.room.reset_view();
        self.message.clear();
        if let Some(c) = self.room.controllers.get(&l.key()) {
            self.room.advanced = c.playing.is_some();
        } else {
            self.start(ctx, Request::Read(l));
        }
    }
    fn route_light(&mut self, ctx: &Context, l: Light, job: Action) {
        if self.selected != Some(l) || self.pending.is_some() {
            return;
        }
        if let Some(c) = self.room.controllers.get_mut(&l.key()) {
            let msg = match &job {
                Action::Flash { .. } => "Identifying this section…",
                Action::Set(_) => "Applying and reading back…",
                _ => "Waiting for the light…",
            };
            if c.send(job) {
                self.message = msg.into();
            }
        } else {
            let req = match job {
                Action::Set(s) => Request::Apply(l, s),
                Action::Identify => Request::Identify(l),
                Action::Refresh => Request::Read(l),
                _ => return,
            };
            self.start(ctx, req);
        }
    }
}

impl App {
    pub(in crate::ui) fn open_light(&mut self, ctx: &Context, l: Light) {
        self.open_product(l.pid);
        if self.page == Screen::Product
            && self.hardware.selected == Some(l.pid)
            && self.wifi.lights.contains(&l)
        {
            self.wifi.show_unit(ctx, l);
        }
    }
    pub(in crate::ui) fn refresh_light(&mut self, ctx: &Context) -> bool {
        if self.page == Screen::Product
            && let Some(pid) = self.hardware.selected
            && crate::catalog::room_lights::supported(pid)
        {
            if let Some(l) = self.wifi.selected.filter(|l| l.pid == pid) {
                self.wifi.route_light(ctx, l, Action::Refresh);
            }
            return true;
        }
        false
    }
    pub(in crate::ui) fn light_header(&mut self, ui: &mut Ui, o: Pos2, pid: u16) {
        let mut select = child(ui, rect(o, 16., 86., 273., 33.), "select-light");
        if pid == 0x301 {
            if command(&mut select, "Gamer Room").clicked() {
                self.go(Screen::GamerRoom)
            }
            return;
        }
        let current = self
            .wifi
            .selected
            .filter(|l| l.pid == pid && self.wifi.lights.contains(l));
        let mut pick = None;
        ComboBox::from_id_salt(("room", pid))
            .width(262.)
            .truncate()
            .selected_text(current.map_or_else(
                || "Select light".to_string(),
                |l| format!("{} · {}", l.name(), l.suffix()),
            ))
            .show_ui(&mut select, |ui| {
                for l in self.wifi.lights.iter().filter(|l| l.pid == pid) {
                    if ui
                        .selectable_label(Some(*l) == current, format!("{} · {}", l.suffix(), l.ip))
                        .clicked()
                    {
                        pick = Some(*l);
                    }
                }
                ui.separator();
                if command(ui, "Add WiFi Device").clicked() {
                    self.wifi.open = true;
                    ui.close();
                }
                if command(ui, "Gamer Room").clicked() {
                    self.go(Screen::GamerRoom);
                    ui.close();
                }
            });
        if let Some(l) = pick {
            self.wifi.show_unit(ui.ctx(), l);
        }
    }
    pub(in crate::ui) fn wifi_support(&mut self, ui: &mut Ui, pid: u16) {
        card(ui, |ui| {
            heading(ui, "Gamer Room");
            caption(
                ui,
                "Choose a saved light to read its settings, or add one on your local network.",
            );
            for i in 0..self.wifi.lights.len() {
                let l = self.wifi.lights[i];
                if l.pid == pid
                    && command(ui, format!("{} · {}   {}", l.name(), l.suffix(), l.ip)).clicked()
                {
                    self.wifi.show_unit(ui.ctx(), l);
                    self.open_section(0);
                }
            }
            if primary(ui, "Add WiFi Device", true) {
                self.wifi.open = true;
            }
        });
    }
    pub(in crate::ui) fn wifi_page(&mut self, ui: &mut Ui, pid: u16, layout: bool) {
        let Some(l) = self
            .wifi
            .selected
            .filter(|l| l.pid == pid && self.wifi.lights.contains(l))
        else {
            self.wifi_support(ui, pid);
            return;
        };
        let key = l.key();
        let active = self.wifi.room.controllers.get(&key);
        let owns = active.is_some();
        let stopping = active.is_some_and(Control::stopping);
        let waiting = self.wifi.pending.is_some() || active.is_some_and(|a| a.waiting) || stopping;
        let controls = if let Some(c) = active {
            c.controls.clone()
        } else {
            self.wifi.controls.clone()
        };
        let mut opts = self.room_options(l);
        let mut job = None;
        let mut control = owns;
        let mut lighting_tab = false;
        ui.push_id(&key, |ui| {
            if pid != 0x30c {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(
                            !stopping && self.wifi.pending.is_none() && (owns || controls.as_ref().is_some_and(|s| s.power.is_some())),
                            |ui| {
                                field_switch(ui, &mut control, "UnSynapsed OVERRIDE");
                            },
                        );
                        if stopping {
                            ui.spinner();
                            ui.label("Restoring normal mode…");
                        }
                    });
                    caption(
                        ui,
                        if owns {
                            "UnSynapsed controls this light until you turn off override or exit the app."
                        } else {
                            "Enable override to use Studio effects or identify sections. Direct changes to the lamp’s own settings stay on the lamp."
                        },
                    );
                });
            }
            ui.add_enabled_ui(!waiting && control == owns, |ui| {
                let Some(c) = controls.as_ref() else { return };
                if layout {
                    let mut edit = self.wifi.room.rules_preview.unwrap_or(opts);
                    panel::bends(ui, c, &mut edit, owns, &mut job, &mut lighting_tab);
                    if edit != opts && ui.input(|i| i.focused) {
                        self.wifi.room.rules_preview = Some(edit);
                    }
                    if !ui.input(|i| i.focused) {
                        self.wifi.room.rules_preview = None;
                    }
                    if lighting::ready(ui)
                        && let Some(value) = self.wifi.room.rules_preview.take()
                    {
                        opts = value;
                    }
                } else {
                    let mut panel = panel::Editor {
                        controls: c,
                        light: l,
                        preview: &mut self.wifi.preview,
                        room: &mut self.wifi.room,
                        advanced: owns,
                        options: &mut opts,
                        job: &mut job,
                    };
                    panel.draw(ui, self.desk.room_timelines());
                }
            });
            ui.horizontal_wrapped(|ui| {
                if waiting {
                    ui.spinner();
                }
                if !self.wifi.message.is_empty() {
                    caption(ui, self.wifi.message.clone());
                }
                if command(ui, "Read settings").clicked() && !waiting {
                    job = Some(Action::Refresh);
                }
                if command(ui, "Identify").clicked() && !waiting {
                    job = Some(Action::Identify);
                }
                if command(ui, "Manage lights").clicked() {
                    self.wifi.open = true;
                }
            });
        });
        if lighting_tab
            && let Some(i) = crate::catalog::PRODUCTS[&pid]
                .tabs()
                .iter()
                .position(|&s| s == "Lighting")
        {
            self.open_section(i);
        }
        if owns != control {
            if !control {
                self.wifi.room.stop_light(l);
            } else {
                let ctx = ui.ctx().clone();
                match Control::begin(l, opts, move || ctx.request_repaint()) {
                    Ok(c) => {
                        self.wifi.room.controllers.insert(key, c);
                        self.wifi.controls = None;
                        self.wifi.preview = None;
                        self.wifi.message = "Checking ownership…".into();
                    }
                    Err(e) => self.info(format!("{e:#}")),
                }
            }
        } else if opts != self.room_options(l) && self.save_room_options(l, opts) && owns {
            self.wifi.route_light(ui.ctx(), l, Action::Design(opts));
        } else if let Some(a) = job {
            self.wifi.route_light(ui.ctx(), l, a);
        }
    }
}

impl App {
    pub(in crate::ui) fn dock_pairing_page(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        self.dock_wireless_card(ui, p.pid, Some(p));
    }

    pub(in crate::ui) fn dock_wireless_card(
        &mut self,
        ui: &mut Ui,
        receiver: u16,
        _product: Option<&crate::catalog::Product>,
    ) {
        let width = ui.available_width();
        let (photo, _) = ui.allocate_exact_size(vec2(width, 275.), Sense::hover());
        let center = photo.center();
        for y in 1..12 {
            for x in 1..(width / 22.) as usize {
                let dot = photo.min + vec2(x as f32 * 22., y as f32 * 22.);
                let opacity = (1. - ((dot.x - center.x) / (width / 2.).max(1.)).powi(2)).max(0.);
                ui.painter().circle_filled(
                    dot,
                    0.95,
                    Color32::from_gray(37 + (opacity * 24.) as u8),
                );
            }
        }
        let bounds = Rect::from_center_size(center, vec2(190., 220.));
        if !self.photos.draw(ui, crate::pairing::DOCK_PRO, bounds) {
            self.artwork.draw(ui, "dock", bounds);
        }
        // Dedicated routes are intentionally excluded from the generic radio map.
        let dedicated = crate::model::ROUTES.iter().find(|r| {
            r.pid == receiver && r.paired().is_some() && self.hardware.paired_routes.contains(&r.id)
        });
        let mut mice: Vec<u16> = self
            .hardware
            .radios
            .iter()
            .filter_map(|(&pid, &rx)| {
                (rx == receiver && MICE.iter().any(|m| m.0 == pid)).then_some(pid)
            })
            .collect();
        if let Some(pid) = dedicated.and_then(|r| r.paired()) {
            if !mice.contains(&pid) {
                mice.push(pid);
            }
        }
        let connected = self.hardware.connected.contains(&receiver);
        let enabled = self.pending.is_none() && !self.pair.busy();
        let card_width = width.min(600.);
        let mut inspect = false;
        let mut utility = false;
        let mut settings = false;
        let mut performance = false;
        let mut open_mouse = None;
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(vec2(card_width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(card_width);
                card(ui, |ui| {
                    let at = ui.max_rect().right_top() + vec2(-2., 0.);
                    help(ui, at, "Manage the receiver connection. Polling rate is configured on the mouse's Performance page.");
                    heading(ui, "HyperPolling Wireless");
                    let paired = !mice.is_empty() && (connected || dedicated.is_some());
                    let v2 = receiver == DOCK;
                    let actions = |ui: &mut Ui, inspect: &mut bool, utility: &mut bool, check: &mut bool| {
                        if paired {
                            *inspect |= ui.add_enabled_ui(enabled, |ui| command(ui, "UNPAIR").clicked()).inner;
                            ui.add_space(4.);
                        }
                        *check |= ui.add_enabled_ui(enabled, |ui| ui.add(Label::new(RichText::new("Check connection").underline()).sense(Sense::click())).clicked()).inner;
                        *utility |= ui.add_enabled_ui(enabled, |ui| ui.add(Label::new(RichText::new("Open Pairing Utility").underline()).sense(Sense::click())).clicked()).inner;
                    };
                    let mut check = false;
                    let mut details = |ui: &mut Ui| {
                        if paired {
                            for &pid in &mice {
                                let name = format!("Razer {}", radio_name(pid));
                                if crate::catalog::PRODUCTS.get(&pid).is_some_and(|p| p.variant != "Shared") {
                                    if ui.add(Label::new(RichText::new(name).underline()).sense(Sense::click()))
                                        .on_hover_text("Open device settings").clicked()
                                    {
                                        open_mouse = Some(pid);
                                    }
                                } else {
                                    ui.label(name);
                                }
                            }
                            caption(ui, "Configure Polling Rate on the Performance settings of this device.");
                            if v2 && self.online && self.pid == receiver {
                                performance |= ui.add(Label::new(RichText::new("Configure Polling Rate").underline()).sense(Sense::click())).clicked();
                            }
                        } else {
                            ui.label(if v2 || connected { "No paired mouse detected." } else { "Receiver offline" });
                        }
                        if v2 {
                            settings |= ui.add(Label::new(RichText::new("Connection settings").underline()).sense(Sense::click())).clicked();
                        }
                    };
                    ui.horizontal_top(|ui| {
                        let (icon, _) = ui.allocate_exact_size(Vec2::splat(42.), Sense::hover());
                        self.artwork.symbol(ui, "pair", icon.center(), 40.);
                        let available = ui.available_width();
                        if available >= 390. {
                            let right = 160.;
                            ui.allocate_ui_with_layout(vec2((available - right - 12.).max(0.), 0.), Layout::top_down(Align::Min), |ui| {
                                ui.set_width((available - right - 12.).max(0.));
                                details(ui);
                            });
                            ui.vertical(|ui| {
                                actions(ui, &mut inspect, &mut utility, &mut check);
                            });
                        } else {
                            ui.vertical(|ui| {
                                details(ui);
                                actions(ui, &mut inspect, &mut utility, &mut check);
                            });
                        }
                    });
                    if check {
                        if v2 {
                            self.discover();
                            if !self.online || self.pid != DOCK || !self.hardware.paired_routes.contains(&self.pid) {
                                self.send(Job::Open(DOCK));
                            }
                        } else {
                            self.discover();
                        }
                    }
                });
            });
        });
        if inspect || utility {
            self.pair.receiver_for(receiver);
            if inspect && connected {
                self.pair.checking = true;
                self.send(Job::InspectDock(receiver));
                if self.pending.is_none() {
                    self.pair.checking = false;
                    self.pair.message = self.msg.clone();
                }
            } else if inspect {
                self.discover();
            }
        } else if settings {
            self.go(Screen::General);
        } else if performance {
            self.go(Screen::Performance);
        } else if let Some(pid) = open_mouse {
            self.open_product(pid);
        }
    }
}
