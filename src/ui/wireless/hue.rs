//! Manually initiated Hue sessions. Rendering or reopening the dialog never scans the LAN.
use super::*;
mod areas;
use crate::{
    product::{Profiles, hue as imported},
    studio::Timeline,
    wifi::hue::{Area, Bridge, Light, Session, discover},
};
pub(in crate::ui) use areas::HueSettings;
use std::collections::BTreeMap;
use std::{net::Ipv4Addr, sync::mpsc::TryRecvError, time::Instant};

// Background reads never hold the UI busy. A manual request drops this
// receiver so an older snapshot cannot overwrite a confirmed edit.
#[derive(Default)]
struct LightRefresh {
    due: Option<Instant>,
    pending: Option<Receiver<anyhow::Result<Vec<Light>>>>,
    problem: Option<String>,
}

impl LightRefresh {
    fn poll(&mut self, ctx: &Context, bridge: &Bridge, lights: &mut Vec<Light>) {
        const INTERVAL: Duration = Duration::from_secs(5);
        let now = Instant::now();
        if let Some(rx) = &self.pending {
            self.problem = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Some("Hue refresh stopped.".into()),
                Ok(Err(error)) => Some(format!("Showing the last known light settings. {error}")),
                Ok(Ok(current)) => {
                    *lights = current;
                    None
                }
            };
            self.pending = None;
            self.due = None;
        }
        let due = *self.due.get_or_insert(now + INTERVAL);
        if now < due {
            ctx.request_repaint_after(due - now);
            return;
        }
        let (send, rx) = std::sync::mpsc::channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        let bridge = bridge.clone();
        std::thread::spawn(move || {
            let _ = send.send(bridge.lights());
            ctx.request_repaint();
        });
    }
}

enum Reply {
    Found(Vec<Ipv4Addr>),
    Areas(Vec<Area>),
    Connected(Bridge),
    Lights(Vec<Light>),
    Changed(Box<Light>),
    #[cfg(windows)]
    Message(&'static str),
}

#[derive(Default)]
pub(in crate::ui) struct HueDialog {
    pub open: bool,
    address: String,
    found: Vec<Ipv4Addr>,
    entertainment: areas::Entertainment,
    pub(in crate::ui) presets: HueSettings,
    pub(super) presets_dirty: bool,
    pub(super) save_failed: bool,
    streaming_tab: bool,
    bridge: Option<Bridge>,
    lights: Vec<Light>,
    refresh: LightRefresh,
    preview: Option<(String, Change)>,
    message: String,
    pending: Option<Receiver<Result<Reply, String>>>,
}

impl HueDialog {
    pub(in crate::ui) fn launcher(&mut self, ui: &mut Ui) {
        if let Some(s) = &self.entertainment.session {
            ui.label(if s.stopping() {
                tr("Stopping Hue…")
            } else if s.active() {
                tr("Hue Entertainment is running.")
            } else {
                tr("Connecting to Hue Entertainment…")
            });
            if !s.stopping() && command(ui, tr("Stop streaming")).clicked() {
                s.stop();
            }
        } else {
            caption(
                ui,
                tr("Control individual lights or stream an effect to a local Entertainment area."),
            );
        }
        if primary(ui, tr("Open Philips Hue"), true) {
            self.open = true;
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
            || self
                .entertainment
                .session
                .as_ref()
                .is_some_and(Session::stopping)
    }
    pub(in crate::ui) fn streaming(&self) -> bool {
        self.entertainment.session.is_some()
    }
    pub(super) fn game_link(&self) -> Option<&wifi::GameLink> {
        self.entertainment.session.as_ref()?.game_link()
    }
    pub(in crate::ui) fn stop(&self) -> bool {
        if let Some(s) = &self.entertainment.session {
            s.stop();
            true
        } else {
            false
        }
    }

    fn start(
        &mut self,
        ctx: &Context,
        task: impl FnOnce() -> anyhow::Result<Reply> + Send + 'static,
    ) {
        if self.busy() || self.streaming() {
            return;
        }
        let (send, rx) = std::sync::mpsc::channel();
        self.refresh = LightRefresh::default();
        self.pending = Some(rx);
        self.message.clear();
        self.preview = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(task().map_err(|e| format!("{e:#}")));
            ctx.request_repaint();
        });
    }
    pub(in crate::ui) fn receive(&mut self, ctx: &Context) {
        if let Some(done) = Session::take_finished(&mut self.entertainment.session) {
            self.message = match done {
                Ok(()) => "The Entertainment stream stopped.".into(),
                Err(e) => format!("{e:#}"),
            };
        }
        if self.streaming() {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        let Some(rx) = &self.pending else { return };
        let reply = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("Hue worker stopped. Refresh the lights.".into())
            }
            Ok(r) => r,
        };
        self.pending = None;
        match reply {
            Ok(Reply::Found(list)) => {
                self.found = list;
                if self.found.is_empty() {
                    self.message =
                        "No Hue Bridge found. Check the local network or enter an address.".into();
                }
                if self.found.len() == 1 && self.address.trim().is_empty() {
                    self.address = self.found[0].to_string();
                }
            }
            Ok(Reply::Areas(list)) => {
                if let Some(b) = &self.bridge {
                    self.entertainment.update(list, b.id(), &self.presets);
                }
            }
            Ok(Reply::Connected(b)) => {
                self.entertainment = areas::Entertainment::default();
                self.streaming_tab = false;
                self.lights.clear();
                self.preview = None;
                self.bridge = Some(b.clone());
                self.start(ctx, move || Ok(Reply::Lights(b.lights()?)));
            }
            Ok(Reply::Lights(list)) => {
                self.preview = None;
                self.lights = list;
            }
            Ok(Reply::Changed(light)) => {
                self.preview = None;
                if let Some(old) = self.lights.iter_mut().find(|l| l.id == light.id) {
                    *old = *light;
                }
                self.message = "Change confirmed by the bridge.".into();
            }
            #[cfg(windows)]
            Ok(Reply::Message(m)) => self.message = m.into(),
            Err(e) => self.message = e,
        }
    }

    fn setup(&mut self, ui: &mut Ui) {
        ui.label(tr("Search this network or enter the bridge’s local IPv4 address. Press the link button on the bridge, then choose Pair within 30 seconds."));
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Search")).clicked() {
                self.start(ui.ctx(), || Ok(Reply::Found(discover()?)));
            }
            for ip in &self.found {
                ui.selectable_value(&mut self.address, ip.to_string(), ip.to_string());
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("Bridge address"));
            ui.text_edit_singleline(&mut self.address);
        });
        let ip = self
            .address
            .trim()
            .parse::<Ipv4Addr>()
            .ok()
            .filter(Ipv4Addr::is_private);
        let Some(ip) = ip else {
            caption(ui, tr("Use a private address such as 192.168.1.10."));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if primary(ui, tr("Pair"), true) {
                self.start(ui.ctx(), move || Ok(Reply::Connected(Bridge::pair(ip)?)));
            }
            #[cfg(windows)]
            if command(ui, tr("Use saved key")).clicked() {
                self.start(ui.ctx(), move || Ok(Reply::Connected(Bridge::recall(ip)?)));
            }
            #[cfg(windows)]
            if command(ui, tr("Forget saved key"))
                .on_hover_text(tr("Remove this address from Windows Credential Manager. The bridge keeps its authorization."))
                .clicked()
            {
                self.start(ui.ctx(), move || {
                    Bridge::forget(ip)?;
                    Ok(Reply::Message("Saved key removed from this PC."))
                });
            }
        });
    }

    fn controls(
        &mut self,
        ui: &mut Ui,
        b: Bridge,
        saved: &BTreeMap<String, Timeline>,
        feed: Option<&Feed>,
        scenes: &mut wifi::scenes::Scenes,
        profiles: Option<&Profiles>,
    ) {
        ui.label(trf!("Bridge {0}  ·  {1}", b.id(), b.ip()));
        if self.save_failed {
            ui.horizontal_wrapped(|ui| {
                caption(ui, tr("Hue settings are only in memory."));
                if command(ui, tr("Retry save")).clicked() {
                    self.presets_dirty = true;
                }
            });
        }
        ui.add_enabled_ui(!self.streaming(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_value(&mut self.streaming_tab, false, tr("Lights"))
                    .changed()
                {
                    let bridge = b.clone();
                    self.start(ui.ctx(), move || Ok(Reply::Lights(bridge.lights()?)));
                }
                let load = ui
                    .selectable_value(&mut self.streaming_tab, true, tr("Entertainment areas"))
                    .changed();
                if command(ui, tr("Refresh"))
                    .on_hover_text(tr("Reload the selected tab from this bridge"))
                    .clicked()
                    || load
                {
                    let bridge = b.clone();
                    if self.streaming_tab {
                        if b.can_stream() {
                            self.start(ui.ctx(), move || Ok(Reply::Areas(bridge.areas()?)));
                        }
                    } else {
                        self.start(ui.ctx(), move || Ok(Reply::Lights(bridge.lights()?)));
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                #[cfg(windows)]
                if command(ui, tr("Remember bridge")).clicked() {
                    let bridge = b.clone();
                    self.start(ui.ctx(), move || {
                    bridge.remember()?;
                    Ok(Reply::Message(
                        "Key saved in Windows Credential Manager. Use this address to reconnect.",
                    ))
                });
                }
                if command(ui, tr("Disconnect")).clicked() {
                    self.refresh = LightRefresh::default();
                    self.bridge = None;
                    self.lights.clear();
                    self.preview = None;
                    self.message.clear();
                }
            });
        });
        if self.bridge.is_none() || self.pending.is_some() {
            return;
        }
        if self.streaming_tab {
            ui.separator();
            if let Err(e) = self.entertainment.show(
                ui,
                &b,
                saved,
                (&mut self.presets, &mut self.presets_dirty),
                scenes,
                profiles,
            ) {
                self.message = e.to_string();
            } else if self.streaming() {
                self.message.clear();
            }
            if let Some(link) = self.game_link() {
                link_switch(ui, link, feed);
            }
            return;
        }
        if !super::lighting::begin_edit(ui, ("hue", b.id())) {
            self.preview = None;
        }
        if self.preview.is_none()
            && ui.input(|i| i.focused && !i.pointer.any_released())
            && super::lighting::ready(ui)
        {
            self.refresh.poll(ui.ctx(), &b, &mut self.lights);
        }
        if let Some(problem) = &self.refresh.problem {
            caption(ui, notice(problem));
        } else if self.lights.is_empty() && self.message.is_empty() {
            caption(ui, tr("This bridge has no lights."));
        }
        for i in 0..self.lights.len() {
            let l = &self.lights[i];
            let result = ui.push_id(&l.id, |ui| lamp(ui, l, &mut self.preview));
            if let Some(change) = result.inner {
                let l = l.clone();
                self.start(ui.ctx(), move || change.send(&b, &l));
                break;
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        saved: &BTreeMap<String, Timeline>,
        feed: Option<&Feed>,
        scenes: &mut wifi::scenes::Scenes,
        profiles: Option<&Profiles>,
    ) {
        if !self.open {
            return;
        }
        let modal = dialog("philips-hue").show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 82.).clamp(285., 535.));
            heading(ui, "Philips Hue");
            ScrollArea::vertical()
                .id_salt("hue-body")
                .max_height((ctx.content_rect().height() - 190.).max(140.))
                .show(ui, |ui| {
                    ui.add_enabled_ui(!self.busy(), |ui| {
                        if let Some(b) = self.bridge.clone() {
                            self.controls(ui, b, saved, feed, scenes, profiles)
                        } else {
                            self.setup(ui)
                        }
                    });
                    if self.busy() {
                        ui.spinner();
                    }
                    if !self.message.is_empty() {
                        ui.label(notice(&self.message));
                    }
                });
            ui.add_space(8.);
            command(ui, tr("Close")).clicked()
        });
        if modal.should_close() || modal.inner {
            self.open = false;
            self.refresh = LightRefresh::default();
            self.preview = None;
        }
    }
}

#[derive(Clone, Copy)]
enum Change {
    Power(bool),
    Brightness(u8),
    Temperature(u16),
    Color([u8; 3]),
}
impl Change {
    fn send(self, b: &Bridge, l: &Light) -> anyhow::Result<Reply> {
        Ok(Reply::Changed(Box::new(match self {
            Self::Power(on) => b.set_power(l, on),
            Self::Brightness(n) => b.set_brightness(l, n),
            Self::Temperature(k) => b.set_kelvin(l, k),
            Self::Color(rgb) => b.set_color(l, rgb),
        }?)))
    }
}

fn finish_lamp_edit(
    ui: &Ui,
    id: &str,
    preview: &mut Option<(String, Change)>,
    next: Change,
) -> Option<Change> {
    if super::lighting::ready(ui) {
        *preview = None;
        return Some(next);
    }
    *preview = super::lighting::interactive(ui).then(|| (id.to_owned(), next));
    None
}

#[test]
fn hue_ignores_a_power_edit_from_an_inactive_panel() {
    for (focused, enabled) in [(true, true), (false, true), (true, false)] {
        let ctx = Context::default();
        let mut preview = None;
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                focused,
                ..Default::default()
            },
            |ui| {
                if !enabled {
                    ui.disable();
                }
                let proposed = finish_lamp_edit(ui, "lamp", &mut preview, Change::Power(false));
                assert_eq!(proposed.is_some(), focused && enabled);
            },
        );
        assert!(preview.is_none(), "focused={focused}, enabled={enabled}");
    }
}

fn lamp(ui: &mut Ui, l: &Light, preview: &mut Option<(String, Change)>) -> Option<Change> {
    ui.separator();
    let draft = preview
        .as_ref()
        .filter(|(id, _)| *id == l.id)
        .map(|(_, c)| *c);
    let mut next = draft;
    ui.horizontal_wrapped(|ui| {
        ui.label(&l.name);
        if command(ui, if l.on { tr("Turn off") } else { tr("Turn on") }).clicked() {
            next = Some(Change::Power(!l.on));
        }
    });
    if l.on {
        if let Some(current) = l.brightness {
            let mut level = if let Some(Change::Brightness(v)) = draft {
                v
            } else {
                current
            };
            ui.label(tr("Brightness"));
            if amount(ui, "brightness", &mut level, l.minimum..=100, 1, "%", true) {
                next = Some(Change::Brightness(level));
            }
        }
        if let Some((current, range)) = l.temperature() {
            let mut k = if let Some(Change::Temperature(v)) = draft {
                v
            } else {
                current.unwrap_or(3000).clamp(*range.start(), *range.end())
            };
            ui.label(tr("White"));
            if amount(ui, "temperature", &mut k, range, 1, " K", true)
                || current.is_none() && command(ui, tr("Use white")).clicked()
            {
                next = Some(Change::Temperature(k));
            }
        }
        if let Some(current) = l.rgb() {
            let mut rgb = if let Some(Change::Color(v)) = draft {
                v
            } else {
                current
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Color"));
                if ui.color_edit_button_srgb(&mut rgb).changed()
                    || l.temperature().is_some_and(|(k, _)| k.is_some())
                        && command(ui, tr("Use color")).clicked()
                {
                    next = Some(Change::Color(rgb));
                }
                caption(ui, tr("Set brightness separately."));
            });
        }
    }
    let next = finish_lamp_edit(ui, &l.id, preview, next?)?;
    match next {
        Change::Brightness(n) if Some(n) == l.brightness => None,
        Change::Temperature(k) if !l.temperature_changed(k) => None,
        Change::Color(rgb) if rgb != [0; 3] && !l.color_changed(rgb) => None,
        _ => Some(next),
    }
}

impl App {
    fn hue_profile_import(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, tr("Local profiles"));
            let profiles = self.library.products.get(&imported::MODEL);
            if imported::levels(profiles).next().is_some() {
                ui.label(tr("Global brightness"));
                ScrollArea::vertical()
                    .id_salt("hue_levels")
                    .max_height(110.)
                    .show(ui, |ui| {
                        for (name, level) in imported::levels(profiles) {
                            ui.label(level_label(name, level));
                        }
                    });
                caption(
                    ui,
                    tr(
                        "To copy a level, stop streaming and choose a profile in Entertainment areas.",
                    ),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Import Razer profiles")).clicked() {
                    self.import_source(crate::ui::imports::Source::Product(imported::MODEL));
                }
                self.profile_file_buttons(ui, Some(imported::MODEL));
            });
        });
    }

    pub(in crate::ui) fn hue_page(&mut self, ui: &mut Ui) {
        self.hue_profile_import(ui);
        let mut hue = std::mem::take(&mut self.wifi.hue);
        card(ui, |ui| {
            heading(ui, tr("Hue Chroma Integration"));
            ui.add_enabled_ui(!hue.open && !hue.busy(), |ui| {
                if let Some(b) = hue.bridge.clone() {
                    let mut scenes = std::mem::take(&mut self.wifi.room.scenes);
                    hue.controls(
                        ui,
                        b,
                        self.timelines(),
                        self.room_feed(),
                        &mut scenes,
                        self.library.products.get(&imported::MODEL),
                    );
                    self.wifi.room.scenes = scenes;
                } else {
                    ui.label(tr("Scan for a Hue Bridge to begin."));
                    hue.setup(ui);
                }
            });
            if hue.busy() {
                ui.spinner();
            }
            if !hue.message.is_empty() {
                ui.label(notice(&hue.message));
            }
        });
        self.wifi.hue = hue;
    }
}

fn level_label(name: &str, level: imported::Brightness) -> String {
    if level.enabled {
        format!("{name} · {}%", level.value)
    } else {
        trf!("{0} · Off · 0% ({1}% saved)", name, level.value)
    }
}
