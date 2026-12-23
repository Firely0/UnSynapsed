//! Device pages share the speaker selector's endpoint checks. Looking at
//! the panel is read-only. Profile recall never changes the OS default.
use super::*;
use crate::catalog::Product;
use crate::catalog::levels::outputs::{
    List,
    pages::{Request as Choice, prompt},
};
use std::{sync::Arc, time::Instant};

#[derive(Default)]
pub(in crate::ui) struct Defaults {
    device: Option<(u16, Flow)>,
    last_frame: u64,
    selected: Option<Endpoint>,
    state: Option<(Instant, Result<Arc<List>, String>)>,
}
impl Defaults {
    fn picker(&mut self, ui: &mut Ui, pid: u16, flow: Flow, ready: bool) -> Option<Choice> {
        let frame = ui.ctx().cumulative_frame_nr();
        if self.device != Some((pid, flow)) || frame > self.last_frame + 1 {
            *self = Self {
                device: Some((pid, flow)),
                ..Default::default()
            };
        }
        self.last_frame = frame;
        let read = Choice {
            pid,
            flow,
            select: None,
        };
        let Some((seen, result)) = &self.state else {
            return ready.then_some(read);
        };
        let interval = Duration::from_secs(10);
        ui.ctx().request_repaint_after(
            interval
                .saturating_sub(seen.elapsed())
                .max(Duration::from_millis(500)),
        );
        let refresh =
            ready && seen.elapsed() >= interval && !ui.ctx().input(|i| i.pointer.any_down());
        let list = match result {
            Ok(v) => v,
            Err(e) => {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, notice(e));
                });
                return (refresh || small(ui, tr("Refresh audio devices")).clicked() && ready)
                    .then_some(read);
            }
        };
        let mut endpoints = list
            .available
            .iter()
            .filter(|e| e.pid == Some(pid))
            .peekable();
        let Some(first) = endpoints.next() else {
            // Do not offer an unrelated endpoint when the USB sound driver
            // exposes no product ID. System settings remain available.
            return refresh.then_some(read);
        };
        let unique = endpoints.peek().is_none();
        let at_default = list.active == first.key || endpoints.any(|e| e.key == list.active);
        if unique {
            self.selected = Some(first.key);
            if at_default {
                return refresh.then_some(read);
            }
        } else if !list
            .available
            .iter()
            .any(|e| e.pid == Some(pid) && Some(e.key) == self.selected)
        {
            self.selected = at_default.then_some(list.active);
        }
        let mut send = false;
        Frame::new()
            .fill(PANEL)
            .corner_radius(5)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    overline(
                        ui,
                        match flow {
                            Flow::Playback => tr("DEFAULT OUTPUT DEVICE"),
                            Flow::Capture => tr("DEFAULT INPUT DEVICE"),
                        },
                    );
                    if unique {
                        ui.label(&first.label);
                    } else {
                        ComboBox::from_id_salt(("audio-default", pid, flow))
                            .selected_text(self.selected.map_or(tr("Choose device"), |k| {
                                list.label_or(k, tr("Unavailable"))
                            }))
                            .width(238.)
                            .show_ui(ui, |ui| {
                                for e in list.available.iter().filter(|e| e.pid == Some(pid)) {
                                    ui.selectable_value(&mut self.selected, Some(e.key), &e.label);
                                }
                            });
                    }
                    if self.selected == Some(list.active) {
                        caption(ui, tr("System default"));
                    } else {
                        send = primary(ui, tr("SET AS DEFAULT"), ready && self.selected.is_some());
                    }
                    if !unique && !at_default {
                        caption(
                            ui,
                            trf!(
                                "Current device · {0}",
                                list.label_or(list.active, tr("Unavailable"))
                            ),
                        );
                    }
                });
            });
        ui.add_space(12.);
        if send && let Some(key) = self.selected {
            return Some(Choice {
                select: Some((list.active, key)),
                ..read
            });
        }
        refresh.then_some(read)
    }
}
impl App {
    pub(in crate::ui) fn audio_default(&mut self, ui: &mut Ui, p: &Product, tab: &str) {
        if !p.bluetooth
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid)
            && let Some(flow) = prompt(p.model, tab)
            && let Some(action) =
                self.hardware
                    .defaults
                    .picker(ui, p.pid, flow, self.pending.is_none())
        {
            self.send(Job::DefaultAudio(action));
        }
    }
    pub(in crate::ui) fn default_received(&mut self, r: Choice, result: Result<List, String>) {
        let state = result.map(Arc::new);
        if self.hardware.message == "Waiting for the device…" {
            self.hardware.message.clear();
        }
        if r.select.is_some() {
            match &state {
                Ok(list) => {
                    let device = list.label_or(list.active, tr("Unavailable"));
                    self.hardware.message = match r.flow {
                        Flow::Playback => trf!("Default playback · {0}", device),
                        Flow::Capture => trf!("Default microphone · {0}", device),
                    }
                }
                Err(error) => self.info(error.clone()),
            }
        }
        if self.hardware.defaults.device == Some((r.pid, r.flow)) {
            self.hardware.defaults.state = Some((Instant::now(), state.clone()));
        }
        if r.flow == Flow::Playback {
            self.shortcuts.speakers = Some(state);
        }
    }
}
