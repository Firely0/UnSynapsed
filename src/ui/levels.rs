//! The OS may expose separate Game and Chat endpoints for one physical
//! product. The user chooses between them. Never pick the default device.
use super::*;
pub(super) mod defaults;
mod emote;
use crate::catalog::levels::{Binding, Change, Channels, Edit, Flow, Request};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// One metadata request at a time. No stream or saved setting here.
#[derive(Default)]
pub(super) struct Scan<T> {
    pending: Option<std::thread::JoinHandle<anyhow::Result<T>>>,
    pub result: Option<Result<T, String>>,
}

impl<T: Send + 'static> Scan<T> {
    pub fn start(&mut self, read: impl FnOnce() -> anyhow::Result<T> + Send + 'static) {
        if self.pending.is_some() {
            return;
        }
        self.result = None;
        match std::thread::Builder::new()
            .name("app-audio-scan".into())
            .spawn(crate::catalog::units::scoped(read))
        {
            Ok(handle) => self.pending = Some(handle),
            Err(e) => self.result = Some(Err(e.to_string())),
        }
    }
    pub fn poll(&mut self, ui: &mut Ui) -> bool {
        if self.pending.as_ref().is_some_and(|h| !h.is_finished()) {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return true;
        }
        if let Some(handle) = self.pending.take() {
            self.result = Some(match handle.join() {
                Ok(r) => r.map_err(|e| format!("{e:#}")),
                Err(_) => {
                    Err("Audio devices changed. Refresh and choose the endpoint again.".into())
                }
            });
        }
        false
    }
}

/// One requested metadata snapshot. Drop results and outstanding requests
/// when the route stops or the page is hidden long enough to go stale.
#[derive(Default)]
pub(super) struct RouteCheck {
    pub scan: Scan<Vec<String>>,
    pub checked: Option<Instant>,
}
impl RouteCheck {
    pub fn expire(&mut self) {
        if self
            .checked
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(8))
        {
            *self = Self::default();
        }
    }
    pub fn start(&mut self, read: impl FnOnce() -> anyhow::Result<Vec<String>> + Send + 'static) {
        self.checked = Some(Instant::now());
        self.scan.start(read);
    }
    pub fn requested(&mut self, ui: &mut Ui) -> bool {
        self.expire();
        if self.scan.poll(ui) {
            return false;
        }
        if command(ui, tr("Check app routing")).clicked() {
            ui.ctx().request_repaint();
            return true;
        }
        match &self.scan.result {
            Some(Ok(names)) if !names.is_empty() => {
                caption(ui, trf!("Apps seen on this route · {0}", names.join(", ")));
            }
            Some(Ok(_)) => caption(
                ui,
                tr("No active app confirmed. Check the device in your app."),
            ),
            Some(Err(_)) => caption(ui, tr("Could not check app routing on this system.")),
            None => {}
        }
        false
    }
}

// Consent is scoped to one live session. It can never be restored,
// shared with a preview or inherited after reconnecting.
pub(super) struct AppSession {
    inner: crate::catalog::levels::surround::Session,
    pub keep_mic: bool,
    pub device: String,
    pub clients: RouteCheck,
    #[cfg(any(windows, target_os = "macos"))]
    pub cable: Option<crate::catalog::levels::surround::cable::Cable>,
}
impl From<crate::catalog::levels::surround::Session> for AppSession {
    fn from(inner: crate::catalog::levels::surround::Session) -> Self {
        Self {
            inner,
            keep_mic: false,
            device: String::new(),
            clients: Default::default(),
            #[cfg(any(windows, target_os = "macos"))]
            cable: None,
        }
    }
}
impl std::ops::Deref for AppSession {
    type Target = crate::catalog::levels::surround::Session;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
impl std::ops::DerefMut for AppSession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

#[derive(Default)]
pub(super) struct State(BTreeMap<(u16, Flow), Panel>);

#[derive(Default)]
struct Panel {
    frame: u64,
    result: Option<Channels>,
    selected: Option<String>,
    percent: Option<u8>,
    updated: Option<Instant>,
}

impl Panel {
    // Poll only while the page is visible. Do not replace a slider or
    // number draft during a drag, a keyboard edit, or an open picker.
    fn refresh(&self, ui: &Ui, ready: bool) -> bool {
        let Some(updated) = self.updated else {
            return false;
        };
        if !ready || !ui.input(|i| i.focused) {
            return false;
        }
        let wait = Duration::from_secs(1).saturating_sub(updated.elapsed());
        if !wait.is_zero() {
            ui.ctx().request_repaint_after(wait);
            return false;
        }
        !Popup::is_any_open(ui.ctx())
            && !ui.ctx().egui_wants_keyboard_input()
            && !ui.input(|i| {
                i.pointer.any_down()
                    || i.pointer.any_released()
                    || i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Key { .. } | Event::Text(_) | Event::Paste(_) | Event::Cut
                        )
                    })
            })
    }
}

#[derive(Default)]
pub(super) struct Shown {
    pub request: Option<Request>,
    pub level: bool,
    pub enabled: bool,
}
impl State {
    pub fn disconnected(&mut self, pid: u16) {
        self.0.retain(|&(id, _), _| id != pid);
    }
    pub fn mic_still_selected(&self, route: crate::catalog::levels::surround::Route) -> bool {
        let Some(panel) = self.0.get(&(route.pid, Flow::Capture)) else {
            return false;
        };
        // A page change briefly clears the list while the same selection
        // is refreshed. Never follow the picker over to another microphone.
        if panel.result.is_none() {
            return panel.selected.is_some();
        }
        self.preview_channel(route.pid).is_some_and(|mic| {
            crate::catalog::levels::surround::voice::input_route(route.pid, mic) == route
        })
    }

    pub fn preview_channel(&self, pid: u16) -> Option<&crate::catalog::levels::Channel> {
        let panel = self.0.get(&(pid, Flow::Capture))?;
        panel
            .result
            .as_ref()?
            .as_ref()
            .ok()?
            .iter()
            .find(|c| Some(&c.id) == panel.selected.as_ref())
    }
    pub fn received(&mut self, pid: u16, flow: Flow, result: Channels) {
        if let Some(panel) = self.0.get_mut(&(pid, flow)) {
            panel.percent = None;
            panel.updated = result.is_ok().then(Instant::now);
            panel.result = Some(result);
        }
    }
    pub fn preview_input(&mut self, ui: &mut Ui, pid: u16, ready: bool) -> Option<Request> {
        let mut shown = Shown::default();
        self.choose(ui, pid, Flow::Capture, false, ready, &mut shown);
        shown.request
    }
    fn choose(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        flow: Flow,
        switch: bool,
        ready: bool,
        shown: &mut Shown,
    ) -> Option<(&crate::catalog::levels::Channel, &mut Option<u8>, Request)> {
        let frame = ui.ctx().cumulative_frame_nr();
        let panel = self.0.entry((pid, flow)).or_default();
        if frame > panel.frame + 1 {
            panel.result = None;
            panel.percent = None;
        }
        panel.frame = frame;
        let request = Request {
            pid,
            flow,
            edit: None,
        };
        let Some(result) = panel.result.as_ref() else {
            if ready {
                shown.request = Some(request);
            }
            ui.horizontal(|ui| {
                ui.spinner();
                caption(ui, tr("Checking system audio…"));
            });
            shown.level = true;
            shown.enabled = switch;
            return None;
        };
        let channels = match result {
            Ok(rows) => rows,
            Err(message) => {
                if crate::catalog::levels::standalone(pid)
                    || (pid == crate::catalog::kraken::INLINE && flow == Flow::Playback)
                {
                    caption(ui, notice(message));
                } else {
                    caption(
                        ui,
                        trf!("{0} Edits stay in the local profile.", notice(message)),
                    );
                }
                if primary(ui, tr("Refresh channels"), ready) {
                    shown.request = Some(request);
                }
                return None;
            }
        };
        if panel.refresh(ui, ready) {
            shown.request = Some(request.clone());
        }
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("System audio"));
            if small(ui, tr("Refresh levels")).clicked() && ready {
                shown.request = Some(request.clone());
            }
        });
        if channels.len() == 1 {
            panel.selected = Some(channels[0].id.clone());
        }
        if channels.len() > 1 {
            let label = channels
                .iter()
                .find(|c| Some(&c.id) == panel.selected.as_ref())
                .map_or(tr("Select a channel"), |c| c.label.as_str());
            ComboBox::from_id_salt(("audio-channel", pid, flow))
                .selected_text(label)
                .width(ui.available_width().min(320.))
                .truncate()
                .show_ui(ui, |ui| {
                    for (i, row) in channels.iter().enumerate() {
                        let l = format!("{} · {}", i + 1, row.label);
                        if ui
                            .selectable_label(Some(&row.id) == panel.selected.as_ref(), l)
                            .clicked()
                        {
                            panel.selected = Some(row.id.clone());
                            panel.percent = None;
                        }
                    }
                })
                .response
                .on_hover_text(label);
        }
        let Some(active) = channels
            .iter()
            .find(|c| Some(&c.id) == panel.selected.as_ref())
        else {
            caption(ui, tr("Choose which channel to change."));
            shown.level = true;
            shown.enabled = switch;
            return None;
        };
        if channels.len() == 1 {
            caption(ui, &active.label);
        }

        Some((active, &mut panel.percent, request))
    }
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        b: Binding,
        ready: bool,
        saved: (Option<u8>, Option<bool>),
        presentation: (bool, Option<CardHeaderSwitch>),
    ) -> Shown {
        let (automatic, volume_header) = presentation;
        let mut shown = Shown::default();
        let Some((active, percent, request)) =
            self.choose(ui, pid, b.flow, b.enable_key.is_some(), ready, &mut shown)
        else {
            return shown;
        };
        if b.flow == Flow::Capture && crate::catalog::levels::separate_mic(pid) {
            caption(
                ui,
                tr(
                    "USB microphone adjusts device gain and mute. Your system mixer may link these controls.",
                ),
            );
            // A hardware-backed Windows fader may be the only one. Keep
            // the system preference portable without offering a duplicate
            // slider, switch or restore button.
            let missing = |ui: &mut Ui, label: &str, value: Option<String>| {
                caption(ui, format!("{} · {}", tr(label), tr("Unavailable")));
                if let Some(value) = value {
                    caption(ui, format!("{} · {value}", tr("Saved model preferences")));
                }
            };
            if active.percent().is_none() {
                shown.level = true;
                missing(ui, b.level, saved.0.map(|v| format!("{v}%")));
            }
            if b.enable_key.is_some() && active.system_mute().is_none() {
                shown.enabled = true;
                missing(
                    ui,
                    "Microphone on",
                    saved.1.map(|v| tr(if v { "On" } else { "Off" }).to_owned()),
                );
            }
        }
        let mut change = None;
        ui.add_enabled_ui(ready && shown.request.is_none(), |ui| {
            if b.enable_key.is_some()
                && let Some(muted) = active.system_mute()
            {
                shown.enabled = true;
                let mut on = !muted;
                let label = if b.level == "Headphone Volume" {
                    tr("Headphones on")
                } else if b.flow == Flow::Playback {
                    tr("Sound on")
                } else {
                    tr("Microphone on")
                };
                let changed = if let Some(slot) = volume_header {
                    slot.show(ui, &mut on, label).changed()
                } else {
                    field_switch(ui, &mut on, label).changed()
                };
                if changed {
                    change = Some(Change::Mute(!on));
                }
                if let Some(want) = saved.1
                    && want == muted
                    && small(
                        ui,
                        if want {
                            tr("Restore saved On")
                        } else {
                            tr("Restore saved Off")
                        },
                    )
                    .clicked()
                {
                    change = Some(Change::Mute(!want));
                }
            }
            if let Some(current) = active.percent() {
                shown.level = true;
                ui.add_enabled_ui(
                    !(b.gain() && (automatic || active.muted == Some(true))),
                    |ui| {
                        let level = percent.get_or_insert(current);
                        let before = *level;
                        ui.label(tr(b.level));
                        let id = ui.id().with(("host-volume", pid, b.flow, &active.id));
                        if b.gain() {
                            use crate::catalog::levels::{gain_db, gain_percent};
                            ui.horizontal_wrapped(|ui| {
                                ui.add(Slider::new(level, 0..=100).integer().show_value(false));
                                let mut db = gain_db(*level);
                                if ui.small_button("−").clicked() {
                                    db = db.saturating_sub(4).max(4);
                                    *level = gain_percent(db);
                                }
                                if ui
                                    .add(
                                        eframe::egui::DragValue::new(&mut db)
                                            .range(4..=40)
                                            .speed(1.)
                                            .suffix(" dB"),
                                    )
                                    .changed()
                                {
                                    *level = gain_percent(db);
                                }
                                if ui.small_button("+").clicked() {
                                    *level = gain_percent((db + 4).min(40));
                                }
                            });
                        } else {
                            ui.add(Slider::new(level, 0..=100).integer().suffix("%"));
                        }
                        if hardware::completed_edit(ui, id, before, *level).is_some()
                            && current != *level
                        {
                            change = Some(Change::Volume(*level));
                        }
                        if let Some(stored) = saved.0
                            && stored != current
                            && small(
                                ui,
                                if b.gain() {
                                    trf!(
                                        "Use saved {0} dB ({1}%)",
                                        crate::catalog::levels::gain_db(stored),
                                        stored
                                    )
                                } else {
                                    trf!("Use saved {0}%", stored)
                                },
                            )
                            .clicked()
                        {
                            change = Some(Change::Volume(stored));
                        }
                    },
                );
                if b.gain() && automatic {
                    caption(
                        ui,
                        tr("Turn off Automatic Gain Control to set gain manually."),
                    );
                }
            }
        });
        if let Some(change) = change {
            shown.request = Some(Request {
                edit: Some(Edit {
                    before: active.clone(),
                    change,
                }),
                ..request
            });
        }
        shown
    }
}

use crate::catalog::levels::outputs::{
    Key as Endpoint,
    routing::{MicRequest, MicResult},
};

#[derive(Default)]
pub(super) struct MicSource {
    pid: u16,
    frame: u64,
    selected: Option<Endpoint>,
    state: Option<MicResult>,
    read_at: Option<std::time::Instant>,
}
impl MicSource {
    pub fn receive(&mut self, pid: u16, result: MicResult) {
        if self.pid == pid {
            self.state = Some(result);
            self.read_at = Some(std::time::Instant::now());
        }
    }
    fn show(&mut self, ui: &mut Ui, pid: u16, connected: bool, ready: bool) -> Option<MicRequest> {
        let frame = ui.ctx().cumulative_frame_nr();
        if pid != self.pid || frame > self.frame + 1 || !connected {
            *self = Self {
                pid,
                ..Self::default()
            };
        }
        self.frame = frame;
        ui.label(tr(
            "Use the microphone connected to this speaker as the system input.",
        ));
        ui.add_space(6.);
        if !connected {
            caption(ui, tr("Connect the speaker by USB to choose this input."));
            return None;
        }
        let read = MicRequest { pid, select: None };
        let Some(result) = &self.state else {
            caption(ui, tr("Checking the current input…"));
            return ready.then_some(read);
        };
        let microphone = match result {
            Ok(m) => m,
            Err(e) => {
                caption(ui, notice(e));
                return (small(ui, tr("Refresh input")).clicked() && ready).then_some(read);
            }
        };
        let list = &microphone.list;
        let matches: Vec<_> = list
            .available
            .iter()
            .filter(|a| a.pid == Some(pid))
            .collect();
        if !matches.iter().any(|a| Some(a.key) == self.selected) {
            self.selected = match matches.as_slice() {
                [single] => Some(single.key),
                _ => None,
            };
        }
        if matches.len() > 1 {
            ComboBox::from_id_salt(("default-mic", pid))
                .width(ui.available_width().min(320.))
                .selected_text(self.selected.map_or(tr("Choose microphone"), |key| {
                    list.label_or(key, tr("Unavailable"))
                }))
                .show_ui(ui, |ui| {
                    for endpoint in &matches {
                        ui.selectable_value(
                            &mut self.selected,
                            Some(endpoint.key),
                            &endpoint.label,
                        );
                    }
                });
        }
        let plugged = microphone.cable != Some(false);
        let target = self.selected.filter(|k| *k != list.active && plugged);
        if primary(
            ui,
            tr("SET AS DEFAULT INPUT SOURCE"),
            ready && target.is_some(),
        ) {
            return target.map(|key| MicRequest {
                pid,
                select: Some((list.active, key)),
            });
        }
        if !plugged {
            caption(ui, tr("No microphone detected. Plug one into the speaker."));
        } else if matches.is_empty() {
            caption(
                ui,
                tr("No USB microphone input is available for this speaker."),
            );
        } else {
            caption(
                ui,
                trf!(
                    "Default input · {0}",
                    list.label_or(list.active, tr("Unavailable"))
                ),
            );
        }
        let interval = std::time::Duration::from_secs(5);
        ui.ctx().request_repaint_after(interval);
        (ready && self.read_at.is_some_and(|at| at.elapsed() >= interval)).then_some(read)
    }
}
impl App {
    pub(super) fn channel_report_button(&mut self, ui: &mut Ui, pid: u16, flow: Flow) {
        if self
            .hardware
            .mixer
            .0
            .get(&(pid, flow))
            .is_some_and(|p| matches!(p.result, Some(Err(_))))
        {
            self.audio_report_button(ui, pid, report::Audio::Channels(flow));
        }
    }

    // These adapters have no model settings to save. Keep both faders on
    // the chosen physical endpoint, never on the system default or a profile.
    pub(super) fn system_audio_panel(&mut self, ui: &mut Ui, p: &crate::catalog::Product) {
        use crate::catalog::levels::{SYSTEM_AUDIO, binding};
        let live = self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid);
        if !live {
            self.hardware.mixer.disconnected(p.pid);
        }
        scroll_page(ui, ("system-audio", p.pid), |ui| {
            ui.add_space(20.);
            ui.vertical_centered(|ui| {
                ui.set_max_width(ui.available_width().min(560.));
                self.emote_audio_references(ui, p.pid, false);
                for flow in [Flow::Playback, Flow::Capture] {
                    let Some(b) = binding(p, flow).filter(|b| b.tab == SYSTEM_AUDIO) else {
                        continue;
                    };
                    ui.push_id(flow, |ui| {
                        card(ui, |ui| {
                            heading(ui, tr(flow.label()));
                            if !live {
                                caption(ui, tr("Connect the device to start mixing."));
                                return;
                            }
                            let ready = self.confirmation.is_none()
                                && self.pending.is_none()
                                && ui.is_enabled();
                            let shown = self.hardware.mixer.show(
                                ui,
                                p.pid,
                                b,
                                ready,
                                (None, None),
                                (false, None),
                            );
                            self.channel_report_button(ui, p.pid, flow);
                            if ready && let Some(request) = shown.request {
                                self.send(Job::SystemAudio(request));
                            }
                        });
                    });
                    ui.add_space(14.);
                }
            });
        });
    }

    pub(super) fn speaker_microphone(&mut self, ui: &mut Ui, pid: u16) {
        let connected = self.hardware.connected.contains(&pid);
        let ready = self.pending.is_none() && self.confirmation.is_none() && ui.is_enabled();
        if let Some(request) = self.hardware.mic_source.show(ui, pid, connected, ready) {
            self.send(Job::MicSource(request));
        } else if connected && matches!(self.hardware.mic_source.state, Some(Err(_))) {
            self.audio_report_button(ui, pid, report::Audio::Source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{
        PRODUCTS,
        kraken::INLINE,
        levels::{Channel, binding},
    };

    #[cfg(target_os = "linux")]
    #[test]
    fn mic_route_survives_panel_refresh_but_never_follows_a_new_input() {
        let mut state = State::default();
        let channel = |id: &str| Channel {
            usb: Default::default(),
            id: id.into(),
            label: "Headset".into(),
            levels: vec![0.2],
            muted: Some(false),
        };
        let pid = 0x0555;
        let route = crate::catalog::levels::surround::voice::input_route(pid, &channel("usb-1"));
        let key = (pid, Flow::Capture);
        assert!(!state.mic_still_selected(route));
        state.0.entry(key).or_default().selected = Some("usb-1".into());
        assert!(state.mic_still_selected(route));
        let list = vec![channel("usb-1"), channel("usb-2")];
        state.received(pid, Flow::Capture, Ok(list));
        assert!(state.mic_still_selected(route));
        state.0.get_mut(&key).unwrap().selected = Some("usb-2".into());
        assert!(!state.mic_still_selected(route));
        state.0.get_mut(&key).unwrap().selected = Some("usb-1".into());
        state.received(pid, Flow::Capture, Ok(vec![channel("usb-2")]));
        assert!(!state.mic_still_selected(route));
        state.received(pid, Flow::Capture, Err("disconnected".into()));
        assert!(!state.mic_still_selected(route));
    }

    #[test]
    fn unplugging_a_mixer_drops_both_channel_selections_and_ignores_late_reads() {
        let mut state = State::default();
        for pid in [0x0e, 0x524] {
            for flow in [Flow::Playback, Flow::Capture] {
                state.0.entry((pid, flow)).or_default().selected = Some("same port".into());
            }
        }
        state.disconnected(0x524);
        for flow in [Flow::Playback, Flow::Capture] {
            state.received(0x524, flow, Err("late".into()));
            assert!(!state.0.contains_key(&(0x524, flow)));
            assert_eq!(
                state.0[&(0x0e, flow)].selected.as_deref(),
                Some("same port")
            );
        }
    }

    #[test]
    fn legacy_audio_preview_never_requests_levels_or_creates_a_profile() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let before = app.library.clone();
        for pid in [0x0e, 0x524, 0x544, 0xa02] {
            let p = &PRODUCTS[&pid];
            app.hardware.selected = Some(pid);
            for width in [340., 660.] {
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    app.system_audio_panel(ui, p);
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{pid:04X} {:?} in {width}",
                        ui.min_rect()
                    );
                });
                assert!(app.pending.is_none() && app.hardware.mixer.0.is_empty());
            }
        }
        assert!(app.library == before);
    }

    #[test]
    fn hardware_capture_fields_keep_unavailable_saved_system_levels_inert() {
        for pid in [0x529, 0x52d, 0x58c] {
            let ctx = Context::default();
            let mut state = State::default();
            let b = binding(&PRODUCTS[&pid], Flow::Capture).unwrap();
            let pair = (pid, b.flow);
            state.0.entry(pair).or_default();
            state.received(
                pid,
                b.flow,
                Ok(vec![Channel {
                    usb: crate::catalog::levels::UsbControls {
                        volume: true,
                        mute: true,
                        #[cfg(windows)]
                        sidetone: None,
                    },
                    id: "usb".into(),
                    label: "Microphone".into(),
                    levels: vec![0.45],
                    muted: Some(true),
                }]),
            );
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                let shown = state.show(ui, pid, b, true, (Some(23), Some(false)), (false, None));
                assert!(shown.request.is_none());
                assert!(shown.level);
                assert_eq!(shown.enabled, pid != 0x529);
            });
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains("23%")))
            );
            assert_eq!(state.0[&pair].percent, None);
        }
    }

    #[test]
    fn visible_levels_follow_system_changes_without_writes_or_interrupted_gestures() {
        let ctx = Context::default();
        let pid = 0xf20;
        let b = binding(&PRODUCTS[&pid], Flow::Playback).unwrap();
        let pair = (pid, b.flow);
        let mut state = State::default();
        let draw = |state: &mut State, ready, events| {
            let mut shown = Shown::default();
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    shown = state.show(ui, pid, b, ready, (Some(10), Some(false)), (false, None));
                },
            );
            shown.request
        };
        let read = |percent: u8, muted| {
            Ok(vec![Channel {
                usb: Default::default(),
                id: "adapter".into(),
                label: "Base Station".into(),
                levels: vec![f32::from(percent) / 100.],
                muted: Some(muted),
            }])
        };
        assert!(draw(&mut state, true, vec![]).unwrap().edit.is_none());
        state.received(pid, b.flow, read(51, false));
        assert!(draw(&mut state, true, vec![]).is_none());
        let panel = state.0.get_mut(&pair).unwrap();
        assert_eq!(panel.percent, Some(51));
        panel.updated = Instant::now().checked_sub(Duration::from_secs(2));
        let button = |pressed| Event::PointerButton {
            pos: pos2(500., 500.),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        for pressed in [true, false] {
            assert!(draw(&mut state, true, vec![button(pressed)]).is_none());
        }
        assert!(draw(&mut state, false, vec![]).is_none());
        let poll = draw(&mut state, true, vec![]).unwrap();
        assert_eq!((poll.pid, poll.flow), pair);
        assert!(poll.edit.is_none());
        state.received(pid, b.flow, read(25, true));
        assert!(draw(&mut state, true, vec![]).is_none());
        let panel = &state.0[&pair];
        assert_eq!(panel.percent, Some(25));
        assert_eq!(
            panel.result.as_ref().unwrap().as_ref().unwrap()[0].muted,
            Some(true)
        );
    }

    #[test]
    fn tournament_controller_never_chooses_between_game_and_chat() {
        let ctx = Context::default();
        let b = binding(&PRODUCTS[&INLINE], Flow::Playback).unwrap();
        let pair = (INLINE, Flow::Playback);
        let mut state = State::default();
        let draw = |state: &mut State, width| {
            let mut shown = Shown::default();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                shown = state.show(ui, INLINE, b, true, (None, None), (false, None));
                assert!(ui.min_rect().width() <= width + 1.);
            });
            shown
        };
        let query = draw(&mut state, 300.).request.unwrap();
        assert_eq!((query.pid, query.flow), pair);
        assert!(query.edit.is_none());
        let channels = ["Game", "Chat"].map(|name| Channel {
            usb: Default::default(),
            id: name.to_owned(),
            label: format!("Razer USB Audio Controller - {name} (Kraken Tournament Edition)"),
            levels: vec![0.5],
            muted: Some(false),
        });
        state.received(INLINE, b.flow, Ok(channels.to_vec()));
        assert!(draw(&mut state, 300.).request.is_none());
        assert!(state.0[&pair].selected.is_none());
        state.0.get_mut(&pair).unwrap().selected = Some("Chat".into());
        for width in [300., 405., 550.] {
            let shown = draw(&mut state, width);
            assert!(shown.level && shown.enabled);
            assert!(shown.request.is_none());
            assert_eq!(state.0[&pair].selected.as_deref(), Some("Chat"));
        }
    }
}
