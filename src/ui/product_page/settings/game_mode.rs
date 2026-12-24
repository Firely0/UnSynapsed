//! One selector per product. The device's indication is independent of
//! in-memory permission to suppress keys on the shared desktop.
use super::*;
pub(super) use crate::catalog::gaming::TITLE;
use crate::catalog::{
    Value,
    gaming::{self, CHOICES, ONLY},
};
use crate::game_input::blocking::{Keys, Session};

// Keep the switch column identical for activation and shortcut rows.
const ROW_FILL: Color32 = Color32::from_gray(41);
const ROW_INSET: f32 = 10.;

fn switch_row(ui: &mut Ui, title: &str, on: &mut bool, filled: bool) -> bool {
    let width = ui.available_width();
    let label = ui.painter().layout(
        title.to_owned(),
        FontId::proportional(14.),
        INK,
        (width - 2. * ROW_INSET - 44.).max(1.),
    );
    let height = (label.size().y + 16.).max(40.);
    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if filled {
        ui.painter().rect_filled(r, 4, ROW_FILL);
    }
    ui.painter().galley(
        pos2(r.left() + ROW_INSET, r.center().y - label.size().y / 2.),
        label,
        INK,
    );
    let area = Rect::from_min_size(
        pos2(r.right() - ROW_INSET - 32., r.center().y - 13.),
        vec2(32., 26.),
    );
    field_switch(&mut child(ui, area, ("gaming-switch", title)), on, "")
        .on_hover_text(title)
        .changed()
}

// Shortcut rows share the same layout; the mandatory key is painted as a
// checked, non-interactive checkbox using the shared checkbox geometry.
fn shortcut_row(ui: &mut Ui, title: &str, on: &mut bool, mandatory: bool) -> bool {
    let width = ui.available_width();
    let label = ui.painter().layout(
        title.to_owned(),
        FontId::proportional(14.),
        INK,
        (width - 2. * ROW_INSET - 44.).max(1.),
    );
    let height = (label.size().y + 16.).max(40.);
    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect_filled(r, 4, ROW_FILL);
    ui.painter().galley(
        pos2(r.left() + ROW_INSET, r.center().y - label.size().y / 2.),
        label,
        INK,
    );
    let center = pos2(r.right() - ROW_INSET - 16., r.center().y);
    let area = Rect::from_center_size(center, vec2(20., 26.));
    if mandatory {
        let bounds = Rect::from_center_size(center, vec2(20., 20.));
        ui.painter().rect_stroke(
            bounds,
            2,
            Stroke::new(1., GREEN),
            eframe::egui::StrokeKind::Inside,
        );
        ui.painter().add(eframe::egui::Shape::line(
            vec![
                center + vec2(-6., -1.),
                center + vec2(-2., 4.),
                center + vec2(6., -5.),
            ],
            Stroke::new(2., GREEN),
        ));
        return false;
    }
    crate::ui::style::check_option(&mut child(ui, area, ("gaming-check", title)), on, "")
        .on_hover_text(title)
        .changed()
}

fn activation_cards(ui: &mut Ui, fullscreen: &mut bool) {
    let width = ui.available_width();
    let gap = 8.;
    let stacked = width < 320.;
    let w = if stacked { width } else { (width - gap) / 2. };
    let choices = [
        ("Linked Games", "Selected games only"),
        ("Fullscreen", "All fullscreen applications"),
    ];
    let details = choices.map(|(_, detail)| {
        ui.painter().layout(
            tr(detail).to_owned(),
            FontId::proportional(12.),
            SOFT,
            (w - 24.).max(1.),
        )
    });
    let h = (66. + details.iter().map(|g| g.size().y).fold(0_f32, f32::max)).max(90.);
    let (area, _) = ui.allocate_exact_size(
        vec2(width, if stacked { 2. * h + gap } else { h }),
        Sense::hover(),
    );
    let cards = [0, 1].map(|i| {
        rect(
            area.min,
            if stacked { 0. } else { i as f32 * (w + gap) },
            if stacked { i as f32 * (h + gap) } else { 0. },
            w,
            h,
        )
    });
    // Resolve both hit targets before painting, so selection updates together.
    let responses = [0, 1].map(|i| hit(ui, cards[i], ("gaming-activation", i)));
    for (i, response) in responses.iter().enumerate() {
        if response.clicked() {
            *fullscreen = i == 1;
        }
    }
    for (i, (title, _)) in choices.into_iter().enumerate() {
        let r = cards[i];
        let selected = *fullscreen == (i == 1);
        let color = if selected { GREEN } else { SOFT };
        ui.painter().rect_filled(r, 5, ROW_FILL);
        border(
            ui,
            r,
            5,
            if selected {
                GREEN
            } else if responses[i].hovered() {
                SOFT
            } else {
                EDGE
            },
        );
        let c = r.min + vec2(23., 20.);
        if i == 0 {
            border(ui, Rect::from_center_size(c, vec2(22., 14.)), 5, color);
            line(ui, c + vec2(-7., 0.), c + vec2(-1., 0.), color);
            line(ui, c + vec2(-4., -3.), c + vec2(-4., 3.), color);
            ui.painter().circle_filled(c + vec2(4., -2.), 1.4, color);
            ui.painter().circle_filled(c + vec2(7., 2.), 1.4, color);
        } else {
            for (x, y) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
                let corner = c + vec2(x * 8., y * 8.);
                line(ui, corner, corner - vec2(x * 5., 0.), color);
                line(ui, corner, corner - vec2(0., y * 5.), color);
            }
        }
        if selected {
            let c = r.right_top() + vec2(-20., 20.);
            ui.painter().circle_stroke(c, 8., Stroke::new(1., GREEN));
            line(ui, c + vec2(-4., 0.), c + vec2(-1., 3.), GREEN);
            line(ui, c + vec2(-1., 3.), c + vec2(4., -3.), GREEN);
        }
        text(
            ui,
            r.min + vec2(12., 45.),
            Align2::LEFT_CENTER,
            tr(title),
            14.,
            if selected { GREEN } else { INK },
        );
        ui.painter()
            .galley(r.min + vec2(12., 59.), details[i].clone(), SOFT);
    }
}

pub(in crate::ui) fn picker(ui: &mut Ui, value: &mut Value) {
    picker_with_default(ui, value, None, false, true);
}

fn picker_with_default(
    ui: &mut Ui,
    value: &mut Value,
    saved_fullscreen: Option<bool>,
    software: bool,
    official: bool,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 10.;
        let mut on = *value != CHOICES[0];
        let mut game = gaming::automatic(*value);
        let id = ui.id().with("gaming-last-activation");
        let mut fullscreen = if game {
            *value == Value::FullscreenOnly
        } else {
            saved_fullscreen.unwrap_or_else(|| ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false)))
        };
        let changed = super::super::actuation::pairs::card_header_disclosed(
            ui,
            TITLE,
            &mut on,
            true,
            if software {
                crate::ui::style::FeatureDisclosure::software_with_origin(official, true)
            } else {
                crate::ui::style::FeatureDisclosure::NATIVE
            },
        )
        .changed();
        caption(ui, tr("Prevent accidental shortcuts while gaming."));
        let before = fullscreen;
        let mut toggled = false;
        ui.add_enabled_ui(on, |ui| {
            toggled = switch_row(ui, tr("Automatic activation"), &mut game, false);
            if game && on {
                activation_cards(ui, &mut fullscreen);
            }
        });
        ui.data_mut(|d| d.insert_temp(id, fullscreen));
        if changed || toggled || before != fullscreen {
            *value = if on && game {
                if fullscreen {
                    Value::FullscreenOnly
                } else {
                    Value::GameOnly
                }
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
fn local_picker(ui: &mut Ui, form: &mut Form, software: bool, official: bool) {
    let initial = match (cached(form, "Enabled"), cached(form, ONLY)) {
        (Some(true), Some(true)) if cached(form, gaming::FULLSCREEN) == Some(true) => {
            Value::FullscreenOnly
        }
        (Some(true), Some(true)) => Value::GameOnly,
        (Some(true), _) => Value::Toggle(true),
        _ => Value::Toggle(false),
    };
    let mut value = initial;
    picker_with_default(
        ui,
        &mut value,
        cached(form, gaming::FULLSCREEN),
        software,
        official,
    );
    if initial != value {
        form.set(
            key("Customize", TITLE, "Enabled"),
            Preference::Toggle(value != CHOICES[0]),
        );
        form.set(
            key("Customize", TITLE, ONLY),
            Preference::Toggle(gaming::automatic(value)),
        );
        if gaming::automatic(value) {
            form.set(
                key("Customize", TITLE, gaming::FULLSCREEN),
                Preference::Toggle(value == Value::FullscreenOnly),
            );
        }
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
pub(super) fn software_fields() -> &'static [Field] {
    static FIELDS: std::sync::LazyLock<Vec<Field>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(
            r#"[
            {"kind":"toggle","label":"Disable Windows Key"},
            {"kind":"toggle","label":"Disable Alt + Tab"},
            {"kind":"toggle","label":"Disable Alt + F4"}
        ]"#,
        )
        .expect("shared software Gaming Mode fields")
    });
    &FIELDS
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
    if (gaming::software(p) && mode != Some(running_mode(running)))
        || mode.is_some_and(|m| m != running_mode(running))
    {
        return false;
    }
    let mut keys = Keys::default();
    let fields: Vec<&Field> = if gaming::software(p) {
        software_fields().iter().collect()
    } else {
        panels::for_tab(p.model, "Customize")
            .iter()
            .filter(|g| g.title.eq_ignore_ascii_case(TITLE))
            .flat_map(|g| &g.fields)
            .collect()
    };
    for field in fields {
        let label = field.label.as_str();
        if field.kind != "toggle" || on_board(p.pid, label) {
            continue;
        }
        let on = label == "Disable Windows Key"
            || [TITLE, "Gaming mode"]
                .into_iter()
                .find_map(|name| match pref?.get(&key("Customize", name, label)) {
                    Some(Preference::Toggle(on)) => Some(*on),
                    _ => None,
                })
                .unwrap_or(false);
        keys.set(label, on);
    }
    keys == running.keys
}
fn running_mode(session: &Session) -> Value {
    if session.fullscreen {
        Value::FullscreenOnly
    } else if session.in_game {
        Value::GameOnly
    } else {
        Value::Toggle(true)
    }
}
fn options(ui: &mut Ui, form: &mut Form, g: &Group, mode: Value, model: u16, pid: u16) -> Keys {
    let mut keys = Keys::default();
    let mut group = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 8.;
        ui.spacing_mut().interact_size.y = 22.;
        let mut heading_shown = false;
        for field in &g.fields {
            let label = field.label.as_str();
            if label == "Enabled" || label == ONLY {
                continue;
            }
            if field.kind != "toggle" {
                continue;
            }
            let mandatory = label == "Disable Windows Key";
            let mut on = mandatory || cached(form, label).unwrap_or(false);
            if on_board(pid, label) && !mandatory {
                continue;
            }
            if !mandatory && !keys.set(label, on) {
                continue;
            }
            if !heading_shown {
                ui.separator();
                caption(ui, tr("Disable shortcuts"));
                heading_shown = true;
            }
            let title = match label {
                "Disable Windows Key" if cfg!(target_os = "macos") => "Command Key",
                "Disable FN + Z" => "Fn + Z (Sleep)",
                "Disable FN + U" => "Fn + U (Sleep)",
                _ => label.strip_prefix("Disable ").unwrap_or(label),
            };
            if mandatory {
                ui.push_id((model, label), |ui| {
                    shortcut_row(ui, tr(title), &mut on, true)
                });
                if !on_board(pid, label) {
                    keys.set(label, true);
                }
                continue;
            }
            if ui
                .push_id((model, label), |ui| {
                    shortcut_row(ui, tr(title), &mut on, false)
                })
                .inner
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
        let game = if active.fullscreen {
            crate::foreground::polling_active().is_some_and(|(full, _)| full)
        } else {
            self.games.game_open()
        };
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
            .or_else(|| {
                control
                    .is_none()
                    .then(|| gaming::local(&form.saved))
                    .flatten()
            })
            .unwrap_or(CHOICES[0]);
        let mut keys = Keys::default();
        self.local_gesture(ui, p, form, |ui, f| {
            if g.hardware.is_none() && control.is_none() {
                local_picker(
                    ui,
                    f,
                    gaming::software(p),
                    crate::panels::for_tab(p.model, "Customize")
                        .iter()
                        .any(|panel| panel.title == TITLE),
                );
                mode = if cached(f, "Enabled") == Some(true) {
                    if cached(f, ONLY) == Some(true) {
                        if cached(f, gaming::FULLSCREEN) == Some(true) {
                            Value::FullscreenOnly
                        } else {
                            Value::GameOnly
                        }
                    } else {
                        CHOICES[1]
                    }
                } else {
                    CHOICES[0]
                };
            }
            keys = options(ui, f, g, mode, p.model, pid);
        });
        if crate::catalog::onboard::actuation::gaming::available(pid) {
            self.native_gaming_shortcuts(ui, p);
        }
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid)
            && (s.keys != keys
                || mode == CHOICES[0]
                || running_mode(s) != mode
                || s.profile != profile)
        {
            self.game_keys.blocks = None;
        }
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid) {
            let state = if s.active() {
                tr("Blocking")
            } else if s.fullscreen {
                tr("Waiting for a fullscreen application")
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
                    match Session::arm(pid, profile, keys, gaming::automatic(mode)) {
                        Ok(mut s) => {
                            s.fullscreen = mode == Value::FullscreenOnly;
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
