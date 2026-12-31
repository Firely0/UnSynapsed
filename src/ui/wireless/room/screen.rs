//! Screen sharing is bound to the reviewed generations, never to the saved
//! light list. No shortcut, loaded layout or Studio program starts this form.
use super::*;
use crate::{
    ui::studio::{RoomDisplay, region_summary},
    wifi::room::screen::{self, MAX_LIGHTS, Request, Status},
};
#[cfg(test)]
mod tests;

const ELIGIBLE: &str = "Turn on override and color lighting, raise brightness above zero and turn off Chroma Link for each light.";
const PRIVACY: &str = "Colors from this region go to the selected lights over the local network. Stopping Ambient ends override for the whole group.";

#[derive(Default)]
pub(super) struct Editor {
    source: RoomDisplay,
    selected: BTreeMap<String, u64>,
}

struct Choice {
    key: String,
    label: String,
    ticket: Option<u64>,
}

impl Editor {
    pub(super) fn clear(&mut self) {
        self.selected.clear();
    }

    fn draw(&mut self, ui: &mut Ui, choices: &[Choice]) -> Option<Request> {
        heading(ui, tr("Ambient"));
        caption(ui, tr(ELIGIBLE));
        self.selected.retain(|key, ticket| {
            choices
                .iter()
                .any(|c| &c.key == key && c.ticket == Some(*ticket))
        });
        for Choice { key, label, ticket } in choices {
            let mut selected = self.selected.contains_key(key);
            let enabled = ticket.is_some() && (selected || self.selected.len() < MAX_LIGHTS);
            ui.push_id((key, ticket), |ui| {
                if ui
                    .add_enabled(enabled, Checkbox::new(&mut selected, label.as_str()))
                    .changed()
                {
                    if let Some(ticket) = ticket.filter(|_| selected) {
                        self.selected.insert(key.clone(), ticket);
                    } else {
                        self.selected.remove(key);
                    }
                }
            });
        }
        if !choices.iter().any(|c| c.ticket.is_some()) {
            return None;
        }
        caption(ui, trf!("{0} selected", self.selected.len()));
        ui.separator();
        let request = self.source.draw(ui)?;
        caption(ui, tr(PRIVACY));
        caption(ui, region_summary(request));
        ui.push_id(("start-ambient", request, &self.selected), |ui| {
            primary(
                ui,
                tr("Start Ambient"),
                !self.selected.is_empty() && request.tuning.brightness > 0,
            )
            .then_some(request)
        })
        .inner
    }
}

fn status(ui: &mut Ui, s: Status, lights: impl Iterator<Item = String>) -> bool {
    let title = if s.stopping {
        tr("Restoring normal mode…")
    } else if s.streaming {
        tr("Streaming")
    } else {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
        tr("Waiting for the light…")
    };
    ui.horizontal_wrapped(|ui| {
        heading(ui, &format!("{} · {}", tr("Ambient"), tr("Wi-Fi lights")));
        ui.label(title);
    });
    caption(ui, tr("Screen regions at start"));
    caption(ui, region_summary(s.request));
    for label in lights {
        ui.label(label);
    }
    caption(ui, tr(PRIVACY));
    command(ui, tr("Stop Ambient")).clicked()
}

impl WifiDialog {
    pub(super) fn screen_editor(&mut self, ui: &mut Ui) {
        let choices = self
            .room
            .controllers
            .iter()
            .map(|(key, c)| Choice {
                key: key.clone(),
                label: format!(
                    "{} · {} · {}",
                    self.lights.label(c.light),
                    c.light.suffix(),
                    c.light.ip
                ),
                ticket: c.stream_ticket().filter(|_| self.lights.contains(&c.light)),
            })
            .collect::<Vec<_>>();
        let mut start = None;
        card(ui, |ui| start = self.room.screen.draw(ui, &choices));
        let Some(request) = start else { return };
        let selected = std::mem::take(&mut self.room.screen.selected);
        let targets = self
            .room
            .controllers
            .iter_mut()
            .filter_map(|(key, c)| Some((c, *selected.get(key)?)))
            .collect::<Vec<_>>();
        self.preview = None;
        if targets.len() != selected.len() {
            self.message = "The lighting target changed.".into();
        } else {
            self.message = match screen::start(request, targets) {
                Ok(()) => "Waiting for the light…".into(),
                Err(e) => format!("{e:#}"),
            };
        }
    }

    pub(in crate::ui) fn room_screen_status(&mut self, ui: &mut Ui) -> bool {
        let Some(state) = self.room.controllers.values().find_map(Control::screen) else {
            return false;
        };
        let lights = self
            .room
            .controllers
            .values()
            .filter(|c| c.screen().is_some())
            .map(|c| {
                format!(
                    "{} · {} · {}",
                    self.lights.label(c.light),
                    c.light.suffix(),
                    c.light.ip
                )
            });
        let mut stop = false;
        compact_card(ui, |ui| stop = status(ui, state, lights));
        if stop {
            for c in self
                .room
                .controllers
                .values_mut()
                .filter(|c| c.screen().is_some())
            {
                c.stop();
            }
        }
        true
    }
}
