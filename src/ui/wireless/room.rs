//! Device pages for explicitly saved Wi-Fi lights. A PID identifies a
//! layout, never a physical lamp. Route every edit by its saved identity.
use super::*;
use crate::wifi::{
    room::{Action, Control, Event, Options},
    strip,
};
use std::collections::BTreeMap;
mod live;
mod panel;
mod screen;
use live::RoomTab;
pub(super) use live::wave_hint;

#[derive(Default)]
pub(super) struct Room {
    pub(super) scenes: wifi::scenes::Scenes,
    review: Option<String>,
    last_error: Option<String>,
    controllers: BTreeMap<String, Control>,
    tab: RoomTab,
    live: Option<live::Draft>,
    screen: screen::Editor,
    rules_preview: Option<Options>,
}
impl Room {
    pub(super) fn streaming_link(&self) -> bool {
        self.controllers
            .values()
            .filter_map(Control::game_link)
            .any(wifi::GameLink::enabled)
    }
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
    pub(super) fn reset_view(&mut self) {
        self.rules_preview = None;
        self.tab = RoomTab::Quick;
        self.screen.clear();
        self.live = None;
        self.review = None;
    }
}

impl WifiDialog {
    pub(in crate::ui) fn controlled_lights(&self) -> impl Iterator<Item = &Control> {
        self.room
            .controllers
            .values()
            .filter(|c| self.lights.contains(&c.light))
    }
    pub(in crate::ui) fn controlled_light(
        &mut self,
        id: wifi::room::Instance,
    ) -> Option<&mut Control> {
        self.room
            .controllers
            .values_mut()
            .find(|c| c.instance() == id && self.lights.contains(&c.light))
    }
    pub(in crate::ui) fn shortcut_show(
        &mut self,
        name: &str,
        timeline: &crate::studio::Timeline,
    ) -> Option<wifi::scenes::Show> {
        self.room.scenes.play(name, timeline).ok()
    }
    #[cfg(test)]
    pub(in crate::ui) fn attach_light(&mut self, control: Control) {
        self.lights.remember(control.light);
        self.room.controllers.insert(control.light.key(), control);
    }
    pub(in crate::ui) fn timelines_changed(
        &mut self,
        saved: &BTreeMap<String, crate::studio::Timeline>,
    ) {
        self.room.scenes.changed(saved);
        self.room.review = None;
    }
    pub(super) fn open_live(&mut self, light: Light) {
        if self.selected == Some(light) && crate::catalog::room_lights::supports_stream(light.pid) {
            self.room.tab = RoomTab::Live;
        }
    }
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
            if let Some(track) = c.playing.as_ref() {
                self.room.tab = if track.effect().is_some() {
                    RoomTab::Live
                } else {
                    RoomTab::Studio
                };
            }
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
            if command(&mut select, tr("Wi-Fi lights")).clicked() {
                self.open_wifi_tab()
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
                || tr("Select light").to_string(),
                |l| self.wifi.lights.title(l),
            ))
            .show_ui(&mut select, |ui| {
                for l in self.wifi.lights.iter().filter(|l| l.pid == pid) {
                    if ui
                        .selectable_label(
                            Some(*l) == current,
                            format!("{} · {} · {}", self.wifi.lights.label(*l), l.suffix(), l.ip),
                        )
                        .clicked()
                    {
                        pick = Some(*l);
                    }
                }
                ui.separator();
                if command(ui, tr("Add WiFi Device")).clicked() {
                    self.wifi.open = true;
                    ui.close();
                }
                if command(ui, tr("Wi-Fi lights")).clicked() {
                    self.open_wifi_tab();
                    ui.close();
                }
            });
        if let Some(l) = pick {
            self.wifi.show_unit(ui.ctx(), l);
        }
    }
    pub(in crate::ui) fn wifi_support(&mut self, ui: &mut Ui, pid: u16) {
        card(ui, |ui| {
            heading(ui, tr("Wi-Fi lights"));
            caption(
                ui,
                tr("Choose a saved light to read its settings, or add one on your local network."),
            );
            for i in 0..self.wifi.lights.len() {
                let l = self.wifi.lights[i];
                if l.pid == pid
                    && command(
                        ui,
                        format!("{} · {}   {}", self.wifi.lights.label(l), l.suffix(), l.ip),
                    )
                    .clicked()
                {
                    self.wifi.show_unit(ui.ctx(), l);
                    self.open_section(0);
                }
            }
            if primary(ui, tr("Add WiFi Device"), true) {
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
        let sharing = self.wifi.room_screen_status(ui);
        if self
            .wifi
            .room
            .controllers
            .get(&key)
            .and_then(Control::screen)
            .is_some()
        {
            // The Stop control above stays available during setup or teardown.
            self.wifi.preview = None;
            return;
        }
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
        let mut linked = None;
        let mut ready = true;
        if self.wifi.has_links(l) {
            card(ui, |ui| {
                ui.add_enabled_ui(!waiting, |ui| {
                    ready = self.wifi.linked_keys(ui, l, &mut linked);
                });
            });
        }
        let mut control = owns;
        let mut lighting_tab = false;
        ui.push_id(&key, |ui| {
            if pid != 0x30c {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(
                            !stopping && self.wifi.pending.is_none() && (owns || controls.as_ref().is_some_and(|s| s.power.is_some() && s.mode_warning(pid).is_none())),
                            |ui| {
                                field_switch(ui, &mut control, tr("UnSynapsed OVERRIDE"));
                            },
                        );
                        if stopping {
                            ui.spinner();
                            ui.label(tr("Restoring normal mode…"));
                        }
                    });
                    caption(
                        ui,
                        if owns {
                            tr("Override ends when you stop it, exit the app, lock the desktop or put the computer to sleep.")
                        } else {
                            tr("Enable override to use Studio effects or identify sections. Direct changes to the lamp’s own settings stay on the lamp.")
                        },
                    );
                    if control && !waiting
                        && let Some(link) = self.wifi.room.controllers.get(&key).and_then(Control::game_link)
                    {
                        link_switch(ui, link, self.room_feed());
                    }
                });
            }
            let locked = controls.as_ref().is_some_and(|c| lighting::locked(ui, pid, c));
            if locked {
                self.wifi.preview = None;
            }
            ui.add_enabled_ui(!waiting && ready && !locked && control == owns, |ui| {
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
                    if pid != wifi::KEY_LIGHT && self.wifi.room.tab == RoomTab::Ambient && !sharing
                        && job.is_none() && opts==self.room_options(l) {
                        self.wifi.screen_editor(ui);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                if waiting {
                    ui.spinner();
                }
                if !self.wifi.message.is_empty() {
                    caption(ui, notice(&self.wifi.message));
                }
                if command(ui, tr("Read settings")).clicked() && !waiting {
                    job = Some(Action::Refresh);
                }
                let available = !waiting && !locked && (pid != wifi::KEY_LIGHT || controls.is_some());
                if ui.add_enabled_ui(available, |ui| command(ui, tr("Identify"))).inner.clicked() {
                    job = Some(Action::Identify);
                }
                if command(ui, tr("Manage lights")).clicked() {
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
        if let Some(request) = linked {
            self.wifi.start(ui.ctx(), request);
        } else if owns != control {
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
