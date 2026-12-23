//! One selector per product. The device's indication is independent of
//! in-memory permission to suppress keys on the shared desktop.
use super::*;
pub(super) use crate::catalog::gaming::TITLE;
use crate::catalog::{
    Value,
    gaming::{self, CHOICES, ONLY},
};
use crate::game_input::blocking::{Keys, Session};

pub(in crate::ui) fn picker(ui: &mut Ui, value: &mut Value) {
    let mut on = *value != CHOICES[0];
    let mut game = *value == Value::GameOnly;
    let changed = layout::switch_title(ui, TITLE, &mut on).changed();
    ui.add_enabled_ui(on, |ui| {
        let toggled = check_option(ui, &mut game, tr("Apply in-game only"))
            .on_hover_text(tr(
                "Enable Gaming Mode when a title in Linked Games is running.",
            ))
            .changed();
        if changed || toggled {
            *value = if on && game {
                Value::GameOnly
            } else {
                Value::Toggle(on)
            };
        }
    });
}

fn cached(form: &Form, label: &str) -> Option<bool> {
    [TITLE, "Gaming mode"].into_iter().find_map(|name| {
        match form.get(&key("Customize", name, label)) {
            Some(Preference::Toggle(on)) => Some(*on),
            _ => None,
        }
    })
}
fn local_picker(ui: &mut Ui, form: &mut Form) {
    let initial = match (cached(form, "Enabled"), cached(form, ONLY)) {
        (Some(true), Some(true)) => Value::GameOnly,
        (Some(true), _) => Value::Toggle(true),
        _ => Value::Toggle(false),
    };
    let mut value = initial;
    picker(ui, &mut value);
    if initial != value {
        form.set(
            key("Customize", TITLE, "Enabled"),
            Preference::Toggle(value != CHOICES[0]),
        );
        form.set(
            key("Customize", TITLE, ONLY),
            Preference::Toggle(value == Value::GameOnly),
        );
    }
}
pub(super) fn on_board(pid: u16, label: &str) -> bool {
    use crate::catalog::onboard::actuation::gaming;
    gaming::available(pid)
        && (matches!(
            label,
            "Disable Windows Key" | "Disable Menu Key" | "Disable Alt + Tab" | "Disable Alt + F4"
        ) || label.starts_with("Disable Combination ")
            || (label == "Disable Alt + Space" && gaming::space(pid)))
}
fn current(p: &Product, profiles: Option<&crate::product::Profiles>, running: &Session) -> bool {
    let profile = profiles.map_or("Default", |s| s.selected.as_str());
    if profile != running.profile {
        return false;
    }
    let pref = profiles.and_then(|s| s.preferences.get(profile));
    let mode = profiles
        .and_then(|s| s.settings.get(profile))
        .and_then(|v| v.get(&p.pid))
        .and_then(|c| c.get(&crate::catalog::saved::setting_key(gaming::control(p)?)))
        .copied()
        .or_else(|| pref.and_then(gaming::local));
    if mode.is_some_and(|m| m != running_mode(running)) {
        return false;
    }
    let mut keys = Keys::default();
    for group in panels::for_tab(p.model, "Customize")
        .iter()
        .filter(|g| g.title == TITLE)
    {
        for field in &group.fields {
            let label = field.label.as_str();
            if field.kind != "toggle" || on_board(p.pid, label) {
                continue;
            }
            let on = [TITLE, "Gaming mode"]
                .into_iter()
                .find_map(|name| match pref?.get(&key("Customize", name, label)) {
                    Some(Preference::Toggle(on)) => Some(*on),
                    _ => None,
                })
                .unwrap_or(label == "Disable Windows Key");
            keys.set(label, on);
        }
    }
    keys == running.keys
}
fn running_mode(session: &Session) -> Value {
    if session.in_game {
        Value::GameOnly
    } else {
        Value::Toggle(true)
    }
}
fn options(ui: &mut Ui, form: &mut Form, g: &Group, mode: Value, model: u16) -> Keys {
    let mut keys = Keys::default();
    let mut group = |ui: &mut Ui| {
        for field in &g.fields {
            let label = field.label.as_str();
            if label == "Enabled" || label == ONLY {
                continue;
            }
            if field.kind != "toggle" {
                continue;
            }
            let mut on = cached(form, label).unwrap_or(label == "Disable Windows Key");
            if !keys.set(label, on) {
                continue;
            }
            let title = match label {
                "Disable Windows Key" if cfg!(target_os = "macos") => "Disable Command Key",
                "Disable FN + Z" => "Disable Fn + Z (Sleep)",
                "Disable FN + U" => "Disable Fn + U (Sleep)",
                _ => label,
            };
            if ui
                .push_id((model, label), |ui| check_option(ui, &mut on, tr(title)))
                .inner
                .changed()
            {
                keys.set(label, on);
                form.set(key("Customize", TITLE, label), Preference::Toggle(on));
                let old = key("Customize", "Gaming mode", label);
                if form.saved.contains_key(&old) {
                    form.set(old, Preference::Toggle(on));
                }
            }
        }
    };
    ui.add_enabled_ui(mode != CHOICES[0], &mut group);
    keys
}
impl App {
    pub(in crate::ui) fn verify_keyboard_blocks(
        &mut self,
        pid: u16,
        rows: Option<&crate::catalog::Readings>,
    ) {
        let Some(active) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid) else {
            return;
        };
        let control = crate::catalog::PRODUCTS.get(&pid).and_then(gaming::control);
        if rows.is_none_or(|rows| {
            control.is_some_and(|c| {
                !rows.iter().any(|(found, value)| {
                    *found == c && value.as_ref().ok() == Some(&running_mode(active))
                })
            })
        }) {
            self.game_keys.blocks = None;
        }
    }
    pub(in crate::ui) fn poll_keyboard_blocks(&mut self, ctx: &eframe::egui::Context) {
        let Some(active) = self.game_keys.blocks.as_ref() else {
            return;
        };
        let pid = active.pid;
        if self.closing
            || self.stopped
            || self.recorder.is_some()
            || self.editor.game_take.is_some()
            || crate::catalog::PRODUCTS
                .get(&pid)
                .is_none_or(|p| !current(p, self.library.products.get(&p.model), active))
            || !self.hardware.connected.contains(&pid)
            || self.catalog_inactive(pid, false)
        {
            self.game_keys.blocks = None;
            return;
        }
        let game = self.games.game_open();
        if let Some(s) = self.game_keys.blocks.as_mut()
            && let Err(e) = s.poll(game)
        {
            self.game_keys.blocks = None;
            self.info(format!("Shortcut blocking stopped. {e:#}"));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    pub(super) fn gaming_card(&mut self, ui: &mut Ui, p: &Product, g: &Group, form: &mut Form) {
        let pid = p.pid;
        let control = gaming::control(p);
        let connected = self.hardware.connected.contains(&pid) && !self.catalog_preview(pid);
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |s| s.selected.as_str())
            .to_owned();
        if let Some(group) = g.hardware {
            let available = if self.hardware.readings.is_empty() {
                self.hardware.reading != Some(pid)
            } else {
                self.hardware
                    .readings
                    .iter()
                    .any(|(c, r, edit)| Some(*c) == control && r.is_ok() && edit.is_some())
            };
            if !available {
                heading(ui, tr(TITLE));
            }
            self.product_controls(ui, pid, Some(("Customize", group)));
        }
        let observed = control
            .and_then(|c| self.hardware.readings.iter().find(|r| r.0 == c))
            .and_then(|r| r.1.as_ref().ok().copied());
        let saved = self
            .library
            .products
            .get(&p.model)
            .and_then(|s| s.settings.get(&profile))
            .and_then(|v| v.get(&pid))
            .and_then(|m| m.get(&crate::catalog::saved::setting_key(control?)))
            .copied();
        let mut mode = observed
            .or(saved)
            .or_else(|| gaming::local(&form.saved))
            .unwrap_or(CHOICES[0]);
        let mut keys = Keys::default();
        self.local_gesture(ui, p, form, |ui, f| {
            if g.hardware.is_none() {
                local_picker(ui, f);
                mode = if cached(f, "Enabled") == Some(true) {
                    if cached(f, ONLY) == Some(true) {
                        Value::GameOnly
                    } else {
                        CHOICES[1]
                    }
                } else {
                    CHOICES[0]
                };
            }
            if !g.fields.is_empty() {
                ui.add_space(10.);
                caption(ui, tr("When Gaming Mode is on"));
            }
            keys = options(ui, f, g, mode, p.model);
        });
        if crate::catalog::onboard::actuation::gaming::available(pid) {
            caption(
                ui,
                tr("Use Gaming Mode Shortcuts for the combinations stored on this keyboard."),
            );
        }
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid)
            && (s.keys != keys
                || mode == CHOICES[0]
                || s.in_game != (mode == Value::GameOnly)
                || s.profile != profile)
        {
            self.game_keys.blocks = None;
        }
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid) {
            let state = if s.active() {
                tr("Blocking")
            } else {
                tr("Waiting for a linked game")
            };
            caption(
                ui,
                format!(
                    "{state} · {}",
                    crate::ui::game_keys::labels::blocked(s.keys)
                ),
            );
            if command(ui, tr("Stop shortcut blocking")).clicked() {
                self.game_keys.blocks = None;
            }
        } else if keys != Keys::default() && mode != CHOICES[0] {
            if self.game_keys.blocks.is_some() {
                caption(
                    ui,
                    tr("Stop shortcut blocking in the title bar before starting it here."),
                );
                return;
            }
            caption(
                ui,
                trf!(
                    "Optional shortcut blocking affects all keyboards until you stop it, change profiles or exit. Selected shortcuts include {0}.",
                    crate::ui::game_keys::labels::blocked(keys)
                ),
            );
            if connected
                && !self.catalog_inactive(pid, false)
                && (control.is_none() || observed.is_some())
            {
                if command(ui, tr("Start on all keyboards")).clicked() {
                    match Session::arm(pid, profile, keys, mode == Value::GameOnly) {
                        Ok(s) => {
                            if !current(p, self.library.products.get(&p.model), &s) {
                                self.info("Read or save the current Gaming Mode choices first.");
                                return;
                            }
                            self.game_keys.blocks = Some(s);
                            self.poll_keyboard_blocks(ui.ctx());
                        }
                        Err(e) => self.info(e.to_string()),
                    }
                }
            } else {
                caption(
                    ui,
                    tr(
                        "Connect the device and read the active profile to start shortcut blocking.",
                    ),
                );
            }
        }
    }
}
