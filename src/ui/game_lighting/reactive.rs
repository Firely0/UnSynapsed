//! This approval belongs to one visible page and one registration. No
//! saved title preference can supply a device, key or playback grant.
use super::*;
use crate::{
    catalog::PRODUCTS,
    chroma::reactive::{Control, Route, destination},
    studio::{
        layout::Selection,
        trigger::{self, Keys},
    },
    ui::studio::buttons,
};

#[cfg(test)]
mod tests;

const BEGIN: &str = "Allow Reactive for this run";
const ENDED: &str = "Reactive lighting ended. Check window focus, the app and both devices.";

pub(in crate::ui) struct Candidate {
    id: u64,
    name: String,
    allowed: u8,
}
impl From<&chroma::AppInfo> for Candidate {
    fn from(app: &chroma::AppInfo) -> Self {
        Self {
            id: app.session,
            name: format!("{} · {}", trf!("Session {0}", app.session), app.title),
            allowed: app.allowed & app.available,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Input {
    unit: Unit,
    model: u16,
    layout: u8,
}
#[derive(Hash)]
struct Approval(u64, Input, Unit, Vec<u8>);
impl std::fmt::Debug for Approval {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Game lighting approval")
    }
}

impl Input {
    fn clear(self) -> Keys {
        let model = self.model;
        if trigger::mouse_model(self.unit.pid).is_some() {
            Keys::Mouse {
                model,
                buttons: BTreeSet::new(),
            }
        } else {
            Keys::Linked {
                model,
                selection: Selection {
                    layout: self.layout,
                    cells: BTreeSet::new(),
                },
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Choice {
    client: Option<u64>,
    input: Option<Input>,
    keys: Option<Keys>,
    output: Option<Unit>,
    running: Option<(Route, Control)>,
    ended: bool,
}

fn selected(keys: &Keys) -> Option<Vec<u8>> {
    match keys {
        Keys::Linked { model, selection } => {
            let usages = trigger::keyboard_keys(*model, selection.layout)?;
            Some(
                usages
                    .into_iter()
                    .filter_map(|(k, cells)| (!selection.cells.is_disjoint(&cells)).then_some(k))
                    .collect(),
            )
        }
        Keys::Mouse { buttons, .. } => Some(buttons.iter().map(|&b| b as u8).collect()),
        _ => None,
    }
    .filter(|keys: &Vec<_>| !keys.is_empty())
}

fn names(keys: &Keys) -> String {
    match keys {
        Keys::Mouse { buttons, .. } => buttons
            .iter()
            .map(|button| tr(button.label()))
            .collect::<Vec<_>>()
            .join(", "),
        _ => selected(keys)
            .unwrap_or_default()
            .into_iter()
            .map(buttons::label)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    value: &mut Option<T>,
    candidates: &[(T, String)],
) {
    let current = candidates.iter().find(|(key, _)| *value == Some(*key));
    if current.is_none() {
        *value = None;
    }
    let label = current.map_or_else(
        || {
            if candidates.is_empty() {
                tr("Unavailable")
            } else {
                tr("Select…")
            }
        },
        |(_, s)| s,
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(title);
        ui.add_enabled_ui(!candidates.is_empty(), |ui| {
            ComboBox::from_id_salt(id)
                .selected_text(label)
                .width(162.)
                .truncate()
                .show_ui(ui, |ui| {
                    for (k, text) in candidates {
                        ui.selectable_value(value, Some(*k), text);
                    }
                });
        });
    });
}

impl App {
    pub(in crate::ui) fn stop_game_reactive(&mut self) {
        self.game_lights.reactive.running = None;
    }
    fn accepts_reactive(&self, ctx: &Context) -> bool {
        self.page == Screen::LightingSettings
            && buttons::focused(ctx)
            && !self.closing
            && !self.exit_after_io
            && self.recorder.is_none()
            && self.editor.game_take.is_none()
            && self.inventory_available()
            && self.hardware.inventory_current
            && !self.hardware.lighting_disabled
            && self.devices.game_lighting
            && self.devices.lighting_retry.is_none()
            && self.game_lights.request.is_none()
    }

    fn reactive_outputs(&self, mask: u8) -> Vec<(Unit, String)> {
        let mut seen = BTreeSet::new();
        self.sdk_devices(&mut chroma::Inventory::default(), &mut seen);
        seen.into_iter()
            .filter(|(unit, pid)| {
                unit.pid == *pid
                    && !unit.bluetooth
                    && destination(*pid).is_some_and(|kind| kind.bit() & mask != 0)
            })
            .map(|(unit, _)| (unit, self.reactive_name(unit)))
            .collect()
    }

    fn reactive_inputs(&self) -> Vec<(Input, String)> {
        self.hardware
            .connected
            .iter()
            .filter_map(|&pid| {
                let p = PRODUCTS.get(&pid)?;
                if !matches!(p.variant, "Main" | "USB")
                    || p.bluetooth
                    || !matches!(p.family, "Keyboard" | "Keypad" | "Mouse")
                {
                    return None;
                }
                let (unit, layout) = self.button_source(p.model)?;
                if unit.pid != pid || unit.bluetooth {
                    return None;
                }
                if p.family == "Mouse" {
                    if trigger::mouse_model(pid) != Some(p.model)
                        || trigger::mouse_buttons(p.model).is_empty()
                    {
                        return None;
                    }
                } else {
                    trigger::keyboard_keys(p.model, layout)?;
                }
                Some((
                    Input {
                        unit,
                        layout,
                        model: p.model,
                    },
                    self.reactive_name(unit),
                ))
            })
            .collect()
    }

    fn reactive_name(&self, unit: Unit) -> String {
        let p = &PRODUCTS[&unit.pid];
        format!("{} · {}", p.name, self.hardware.connection_info(p))
    }

    pub(super) fn poll_game_reactive(&mut self, ctx: &Context, enabled: bool) {
        let Some((route, control)) = &self.game_lights.reactive.running else {
            return;
        };
        let current = enabled
            && self.accepts_reactive(ctx)
            && self.button_source(PRODUCTS[&route.source.pid].model)
                == Some((route.source, route.layout))
            && self
                .reactive_outputs(u8::MAX)
                .iter()
                .any(|(u, _)| *u == route.output);
        if !control.update(current) {
            self.stop_game_reactive();
            self.game_lights.reactive.ended = true;
        } else {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn reactive_review(&self, ui: &mut Ui, route: &Route, clients: &[Candidate]) {
        if let Some(client) = clients.iter().find(|c| c.id == route.session) {
            ui.label(&client.name);
        }
        ui.label(format!(
            "{} → {}",
            self.reactive_name(route.source),
            self.reactive_name(route.output)
        ));
        ui.weak(names(&route.keys));
    }

    pub(in crate::ui) fn game_reactive(&mut self, ui: &mut Ui, feed: &Feed, clients: &[Candidate]) {
        if clients.is_empty() {
            self.game_lights.reactive = Choice::default();
            return;
        }
        ui.push_id("game-response", |ui| self.reactive_panel(ui, feed, clients));
    }

    fn reactive_panel(&mut self, ui: &mut Ui, feed: &Feed, clients: &[Candidate]) {
        ui.separator();
        heading(ui, tr("Reactive game lighting"));
        caption(
            ui,
            tr(
                "Choose an app, a USB input and a lighting device. The app supplies the color and fade time. UnSynapsed sends it no key or mouse data.",
            ),
        );
        caption(
            ui,
            tr(
                "Keep this page open and UnSynapsed in focus. Only the selected controls trigger the effect. Switching windows or losing a device ends access.",
            ),
        );
        if let Some((route, _)) = &self.game_lights.reactive.running {
            ui.colored_label(GREEN, tr("Running"));
            self.reactive_review(ui, route, clients);
            if command(ui, tr("Stop")).clicked() {
                self.stop_game_reactive();
            }
            return;
        }
        if self.game_lights.reactive.ended {
            ui.weak(tr(ENDED));
        }
        let apps = clients
            .iter()
            .map(|c| (c.id, c.name.clone()))
            .collect::<Vec<_>>();
        let inputs = self.reactive_inputs();
        let draft = &mut self.game_lights.reactive;
        let before = draft.client;
        pick(ui, "client", tr("App"), &mut draft.client, &apps);
        if before != draft.client {
            draft.input = None;
            draft.keys = None;
            draft.output = None;
            draft.ended = false;
        }
        let Some(client) = clients.iter().find(|c| Some(c.id) == draft.client) else {
            return;
        };
        let before = draft.input;
        pick(ui, "source", tr("Source"), &mut draft.input, &inputs);
        if before != draft.input {
            draft.keys = draft.input.map(Input::clear);
        }
        match draft.keys.as_mut() {
            Some(Keys::Linked { model, selection }) => buttons::select_keys(ui, *model, selection),
            Some(Keys::Mouse { model, buttons }) => buttons::select_mouse(ui, *model, buttons),
            _ => {}
        }
        let outputs = self.reactive_outputs(client.allowed);
        let draft = &mut self.game_lights.reactive;
        pick(ui, "destination", tr("Output"), &mut draft.output, &outputs);
        if inputs.is_empty() || outputs.is_empty() {
            ui.weak(tr("Connect a USB input and an allowed USB lighting device. Check the keyboard layout in Studio."));
        }
        let (Some(input), Some(keys), Some(output)) = (draft.input, &draft.keys, draft.output)
        else {
            return;
        };
        let Some(usages) = selected(keys) else { return };
        let route = Route {
            session: client.id,
            source: input.unit,
            layout: input.layout,
            keys: keys.clone(),
            output,
        };
        self.reactive_review(ui, &route, clients);
        let ready = self.accepts_reactive(ui.ctx());
        let pressed = ui
            .push_id(Approval(client.id, input, output, usages), |ui| {
                ui.add_enabled(ready, Button::new(tr(BEGIN)).wrap())
                    .clicked()
            })
            .inner;
        if pressed && ready {
            self.clear_button_playback();
            if let Ok((control, ticket)) = feed.allow_reactive(&route, buttons::focused(ui.ctx()))
                && self.worker.allow_reactive(ticket)
            {
                self.game_lights.reactive.running = Some((route, control));
                self.game_lights.reactive.ended = false;
                ui.ctx().request_repaint();
            } else {
                self.game_lights.reactive.ended = true;
            }
        }
    }
}
