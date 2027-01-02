//! Live key sources belong to the physical workspace where the user
//! confirmed them. Never transfer a grant to another editor or a game link.
use super::*;
use crate::studio::{
    layout::Selection,
    trigger::{self, Focus, Keys, Review},
};

pub(in crate::ui) fn all_keys(model: u16, layout: u8) -> Option<Keys> {
    let cells = trigger::keyboard_keys(model, layout)?
        .into_values()
        .flatten()
        .collect();
    Some(Keys::Linked {
        model,
        selection: Selection { layout, cells },
    })
}

pub(in crate::ui) fn label(key: u8) -> String {
    match crate::bindings::key_name(key) {
        "?" => trf!("Key {0}", key),
        name => name.to_owned(),
    }
}

pub(in crate::ui) fn select_keys(ui: &mut Ui, model: u16, selection: &mut Selection) {
    let Some(keys) = trigger::keyboard_keys(model, selection.layout) else {
        return;
    };
    let selected: Vec<_> = keys
        .iter()
        .filter_map(|(&key, ids)| (!selection.cells.is_disjoint(ids)).then_some(key))
        .collect();
    let all = || keys.values().flatten().copied().collect::<BTreeSet<_>>();
    let name = match selected.as_slice() {
        [only] => label(*only),
        _ if selection.cells == all() => tr("Any key").to_owned(),
        _ => trf!("{0} keys selected", selected.len()),
    };
    ui.push_id(("linked-keys", model, selection.layout), |ui| {
        ComboBox::from_id_salt("single-key")
            .width(164.)
            .truncate()
            .selected_text(name)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selection.cells, all(), tr("Any key"));
                for (&key, ids) in &keys {
                    ui.selectable_value(&mut selection.cells, ids.clone(), label(key));
                }
            });
        ui.collapsing(tr("Selected keys"), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (&key, ids) in &keys {
                    let active = !selection.cells.is_disjoint(ids);
                    if ui.selectable_label(active, label(key)).clicked() {
                        if !active {
                            selection.cells.extend(ids);
                        } else if !selection.cells.is_subset(ids) {
                            selection.cells.retain(|cell| !ids.contains(cell));
                        }
                    }
                }
            });
        });
    });
}

pub(in crate::ui) fn select_mouse(
    ui: &mut Ui,
    model: u16,
    buttons: &mut BTreeSet<trigger::MouseButton>,
) {
    ui.label(tr("Mouse buttons"));
    ui.horizontal_wrapped(|ui| {
        for button in trigger::mouse_buttons(model) {
            let active = buttons.contains(&button);
            if ui.selectable_label(active, tr(button.label())).clicked() {
                if !active {
                    buttons.insert(button);
                } else if buttons.len() > 1 {
                    buttons.remove(&button);
                }
            }
        }
    });
}

#[derive(Default)]
pub(super) struct Buttons {
    approved: Option<Confirmation>,
    playback: Vec<Focus>,
}

struct Confirmation {
    scope: Id,
    program: Program,
    frame: u64,
}
impl Confirmation {
    fn matches(&self, scope: Id, program: &Program, frame: u64) -> bool {
        self.scope == scope && self.program == *program && frame.saturating_sub(self.frame) <= 1
    }
}

pub(in crate::ui) fn focused(ctx: &Context) -> bool {
    ctx.input(|i| {
        i.focused
            && i.viewport().minimized != Some(true)
            && i.viewport().visible() != Some(false)
            && i.viewport().focused != Some(false)
            && !i.events.contains(&Event::WindowFocused(false))
    }) && !crate::ui::keyboard::listening(ctx)
}

impl App {
    pub(in crate::ui) fn clear_button_playback(&mut self) {
        self.studio.buttons = Buttons::default();
        self.stop_game_reactive();
    }

    /// The sources of exactly this playback were confirmed under Devices.
    pub(super) fn buttons_approved(&self, ctx: &Context, scope: Id, program: &Program) -> bool {
        self.accepts_buttons(ctx)
            && self
                .studio
                .buttons
                .approved
                .as_ref()
                .is_some_and(|c| c.matches(scope, program, ctx.cumulative_frame_nr()))
    }
    fn accepts_buttons(&self, ctx: &Context) -> bool {
        focused(ctx) && self.recorder.is_none() && self.editor.game_take.is_none()
    }

    pub(in crate::ui) fn guard_scene_buttons(&mut self, ctx: &Context) {
        if self.studio.buttons.playback.is_empty() && self.studio.buttons.approved.is_none() {
            return;
        }
        if self.closing
            || self.exit_after_io
            || self.hardware.lighting_disabled
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || !focused(ctx)
        {
            self.clear_button_playback();
            return;
        }
        let buttons = &mut self.studio.buttons;
        buttons.playback.retain(|focus| focus.update(true));
        if !buttons.playback.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    pub(in crate::ui) fn scene_mice(&self) -> Vec<u16> {
        self.hardware
            .connected
            .iter()
            .copied()
            .filter_map(|pid| {
                let model = trigger::mouse_model(pid)?;
                self.button_source(model)
                    .is_some_and(|(unit, _)| {
                        unit.pid == pid && !trigger::mouse_buttons(model).is_empty()
                    })
                    .then_some(model)
            })
            .collect()
    }

    pub(in crate::ui) fn button_source(&self, model: u16) -> Option<(Unit, u8)> {
        if PRODUCTS.get(&model)?.family == "Mouse" {
            let mut devices = self
                .hardware
                .connected
                .iter()
                .copied()
                .filter(|&pid| trigger::mouse_model(pid) == Some(model));
            let pid = devices.next()?;
            let unit = self.hardware.arrival(pid)?;
            return (devices.next().is_none()
                && pid == unit.pid
                && !unit.bluetooth
                && self.hardware.allows_lighting(pid))
            .then_some((unit, 0));
        }
        let panel = self.panel(model)?;
        let (layout, true) = panel.lighting_map()? else {
            return None;
        };
        let (pid, unit) = self.scene_route(Output::Product(model))?;
        (pid == unit.pid
            && !unit.bluetooth
            && self.hardware.allows_lighting(pid)
            && PRODUCTS
                .get(&pid)
                .is_some_and(|p| matches!(p.variant, "Main" | "USB") && !p.bluetooth))
        .then_some((unit, layout))
    }
}

/// None means a required source is missing. Keep unaffected destinations
/// playable and every previous Stop control available.
#[derive(Default, Hash)]
pub(super) struct Plan(BTreeMap<Output, Option<Review>>);

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Button sources")
    }
}

impl Plan {
    pub(super) fn resolve(app: &App, program: &Program, targets: &[Output]) -> Self {
        let mut reviews = BTreeMap::new();
        if matches!(program, Program::Layers(t) if t.button_triggered()) {
            for &target in targets {
                let review =
                    Review::resolve(target, program, |model| app.button_source(model)).ok();
                if review.as_ref().is_none_or(|r| r.sources().next().is_some()) {
                    reviews.insert(target, review);
                }
            }
        }
        Self(reviews)
    }
    pub(super) fn enabled(&self, target: Output, approved: bool) -> bool {
        self.0.get(&target).is_none_or(|r| r.is_some() && approved)
    }

    pub(super) fn confirm(&self, app: &mut App, ui: &mut Ui, scope: Id, program: &Program) -> bool {
        let prior = app.studio.buttons.approved.take();
        if self.0.is_empty() {
            return false;
        }
        let mut sources = BTreeMap::<Unit, (BTreeSet<u8>, BTreeSet<Output>)>::new();
        for (&out, review) in &self.0 {
            if let Some(review) = review {
                for (source, keys) in review.sources() {
                    let (usages, targets) = sources.entry(source).or_default();
                    usages.extend(keys);
                    targets.insert(out);
                }
            } else {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    format!("{} · {}", output_name(out), tr(trigger::INPUT_REVIEW)),
                );
            }
        }
        if sources.is_empty() {
            return false;
        }
        heading(ui, tr("Source"));
        for (unit, (keys, destinations)) in sources {
            let p = &PRODUCTS[&unit.pid];
            let outputs = destinations
                .into_iter()
                .map(output_name)
                .collect::<Vec<_>>()
                .join(" + ");
            let identity = app.hardware.connection_info(p);
            let (description, names) = if p.family == "Mouse" {
                let names = trigger::MouseButton::ALL
                    .iter()
                    .filter(|&&button| keys.contains(&(button as u8)))
                    .map(|button| tr(button.label()))
                    .collect::<Vec<_>>()
                    .join(", ");
                (tr("Mouse buttons").to_owned(), names)
            } else {
                (
                    trf!("{0} keys selected", keys.len()),
                    keys.into_iter().map(label).collect::<Vec<_>>().join(", "),
                )
            };
            ui.label(format!(
                "{} · {identity} · {description} → {outputs}",
                p.name
            ));
            ui.weak(names);
        }
        caption(
            ui,
            tr(
                "Only the selected USB keys or mouse buttons can start these layers. The group stops if UnSynapsed loses focus or a linked device changes.",
            ),
        );
        let frame = ui.ctx().cumulative_frame_nr();
        let valid = ui.is_enabled() && app.accepts_buttons(ui.ctx());
        let mut checked = valid && prior.is_some_and(|c| c.matches(scope, program, frame));
        ui.push_id(scope.with("button-permission"), |ui| {
            ui.add_enabled(
                valid,
                Checkbox::new(
                    &mut checked,
                    tr("Use these controls for this playback only"),
                ),
            );
        });
        if checked {
            app.studio.buttons.approved = Some(Confirmation {
                scope,
                program: program.clone(),
                frame,
            });
        }
        ui.separator();
        checked
    }

    pub(super) fn start(
        &self,
        app: &mut App,
        ctx: &Context,
        title: &str,
        program: &Program,
        targets: Vec<Output>,
        approved: bool,
    ) {
        if !targets.iter().all(|&t| self.enabled(t, approved)) {
            return;
        }
        let mut focus = None;
        let mut playback = BTreeMap::new();
        for out in targets {
            let mut copy = program.clone();
            if let Some(Some(review)) = self.0.get(&out) {
                if focus.is_none() {
                    focus = Focus::begin(approved && focused(ctx)).ok();
                }
                if !focus.as_ref().is_some_and(|f| {
                    Review::resolve(out, program, |m| app.button_source(m))
                        .is_ok_and(|r| r == *review)
                        && review.approve(&mut copy, f).is_ok()
                }) {
                    app.info(tr(trigger::INPUT_REVIEW));
                    return;
                }
            }
            playback.insert(out, copy);
        }
        if let Some(focus) = focus {
            app.studio.buttons.approved = None;
            app.studio.buttons.playback.push(focus);
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        app.start_scene(title.into(), playback, false);
    }
}

#[cfg(test)]
mod tests;
