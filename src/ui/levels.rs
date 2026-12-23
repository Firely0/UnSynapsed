//! The OS may expose separate Game and Chat endpoints for one physical
//! product. The user chooses between them. Never pick the default device.
use super::*;
pub(super) mod defaults;
use crate::catalog::levels::{Binding, Change, Channels, Edit, Flow, Request};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct State(BTreeMap<(u16, Flow), Panel>);

#[derive(Default)]
struct Panel {
    frame: u64,
    result: Option<Channels>,
    selected: Option<String>,
    percent: Option<u8>,
}

#[derive(Default)]
pub(super) struct Shown {
    pub request: Option<Request>,
    pub level: bool,
    pub enabled: bool,
}
impl State {
    #[cfg(target_os = "linux")]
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
                if pid == crate::catalog::kraken::INLINE && flow == Flow::Playback {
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
        automatic: bool,
    ) -> Shown {
        let mut shown = Shown::default();
        let Some((active, percent, request)) =
            self.choose(ui, pid, b.flow, b.enable_key.is_some(), ready, &mut shown)
        else {
            return shown;
        };
        let mut change = None;
        ui.add_enabled_ui(ready && shown.request.is_none(), |ui| {
            if b.enable_key.is_some()
                && let Some(muted) = active.muted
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
                if ui.checkbox(&mut on, label).changed() {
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
    pub(super) fn speaker_microphone(&mut self, ui: &mut Ui, pid: u16) {
        let connected = self.hardware.connected.contains(&pid);
        if let Some(request) =
            self.hardware
                .mic_source
                .show(ui, pid, connected, self.pending.is_none())
        {
            self.send(Job::MicSource(request));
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
    fn tournament_controller_never_chooses_between_game_and_chat() {
        let ctx = Context::default();
        let b = binding(&PRODUCTS[&INLINE], Flow::Playback).unwrap();
        let pair = (INLINE, Flow::Playback);
        let mut state = State::default();
        let draw = |state: &mut State, width| {
            let mut shown = Shown::default();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                shown = state.show(ui, INLINE, b, true, (None, None), false);
                assert!(ui.min_rect().width() <= width + 1.);
            });
            shown
        };
        let query = draw(&mut state, 300.).request.unwrap();
        assert_eq!((query.pid, query.flow), pair);
        assert!(query.edit.is_none());
        let channels = ["Game", "Chat"].map(|name| Channel {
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
