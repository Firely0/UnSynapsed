//! One selector per product. The device's indication is independent of
//! in-memory permission to suppress keys on the shared desktop.
use super::*;
pub(super) use crate::catalog::gaming::TITLE;
use crate::catalog::{
    Value,
    gaming::{self, CHOICES, ONLY},
};
use crate::game_input::blocking::{Keys, Origin, Session};

// Keep the switch column identical for activation and shortcut rows.
const ROW_FILL: Color32 = Color32::from_gray(41);
const ROW_INSET: f32 = 10.;

fn switch_row(ui: &mut Ui, title: &str, on: &mut bool, filled: bool) -> bool {
    switch_row_disclosed(ui, title, on, filled, None, false)
}

fn switch_row_disclosed(
    ui: &mut Ui,
    title: &str,
    on: &mut bool,
    filled: bool,
    disclosure: Option<crate::ui::style::FeatureDisclosure>,
    loading: bool,
) -> bool {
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
    let label_end = r.left() + ROW_INSET + 44. + label.size().x;
    ui.painter().galley(
        pos2(
            r.left() + ROW_INSET + 44.,
            r.center().y - label.size().y / 2.,
        ),
        label,
        INK,
    );
    if let Some(disclosure) = disclosure {
        // Optical alignment with the larger feature title (11 pt disclosure).
        let at = pos2(label_end + 7., r.center().y + 1.5);
        let room = (r.right() - ROW_INSET - at.x).max(0.);
        if !disclosure.try_inline(ui, at, room, "gaming-hybrid-disclosure") {
            ui.horizontal(|ui| {
                ui.add_space(ROW_INSET);
                disclosure.show(ui);
            });
        }
    }
    let area = Rect::from_min_size(
        pos2(r.left() + ROW_INSET, r.center().y - 13.),
        vec2(32., 26.),
    );
    if loading {
        let mut loading_ui = child(ui, area, ("gaming-switch", title));
        loading_ui
            .add(eframe::egui::Spinner::new().size(20.))
            .on_hover_text(tr("Loading…"));
        return false;
    }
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
        pos2(
            r.left() + ROW_INSET + 44.,
            r.center().y - label.size().y / 2.,
        ),
        label,
        INK,
    );
    let center = pos2(r.left() + ROW_INSET + 16., r.center().y);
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
    // Both cards reserve enough room for the longer translated title.
    let labels = choices.map(|(title, detail)| {
        let wrap = |label: &str, size, color| {
            ui.painter().layout(
                tr(label).to_owned(),
                FontId::proportional(size),
                color,
                (w - 24.).max(1.),
            )
        };
        (
            wrap(title, 14., Color32::PLACEHOLDER),
            wrap(detail, 12., SOFT),
        )
    });
    let detail_y = 41. + labels.iter().map(|(g, _)| g.size().y).fold(0_f32, f32::max);
    let h =
        (detail_y + 10. + labels.iter().map(|(_, g)| g.size().y).fold(0_f32, f32::max)).max(90.);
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
    for (i, (title, detail)) in labels.into_iter().enumerate() {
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
        ui.painter().galley(
            r.min + vec2(12., 37.),
            title,
            if selected { GREEN } else { INK },
        );
        ui.painter()
            .galley(r.min + vec2(12., detail_y), detail, SOFT);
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
// The opt-in is a profile choice, not a second Gaming Mode card.
fn hybrid_toggle(ui: &mut Ui, form: &mut Form, pid: u16, loading: bool) -> bool {
    let Some(pref) = gaming::hybrid::opt_in_key(pid) else {
        return false;
    };
    let id = key("Customize", TITLE, pref);
    let mut enabled = matches!(form.get(&id), Some(Preference::Toggle(true)));
    if switch_row_disclosed(
        ui,
        tr("Advanced Shortcut Control"),
        &mut enabled,
        false,
        Some(crate::ui::style::FeatureDisclosure::hybrid_gaming()),
        loading,
    ) {
        form.set(id, Preference::Toggle(enabled));
    }
    enabled
}
#[cfg(windows)]
fn hybrid_choices(form: &Form, pid: u16) -> (bool, [bool; 2]) {
    let enabled = |label: &str| {
        matches!(
            form.get(&key("Customize", TITLE, label)),
            Some(Preference::Toggle(true))
        )
    };
    (
        gaming::hybrid::opt_in_key(pid).is_some_and(enabled),
        [gaming::hybrid::ALT_TAB, gaming::hybrid::ALT_F4].map(enabled),
    )
}

#[cfg(windows)]
fn hybrid_saved(form: &Form, pid: u16) -> bool {
    gaming::hybrid::enabled_for(pid, &form.saved)
        && ![
            gaming::hybrid::opt_in_key(pid),
            Some(gaming::hybrid::ALT_TAB),
            Some(gaming::hybrid::ALT_F4),
        ]
        .into_iter()
        .flatten()
        .any(|label| form.draft.contains_key(&key("Customize", TITLE, label)))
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
    (label.starts_with("Disable Combination ") && gaming::custom(pid))
        || gaming::available(pid)
            && (matches!(
                label,
                "Disable Windows Key"
                    | "Disable Menu Key"
                    | "Disable Alt + Tab"
                    | "Disable Alt + F4"
            ) || (label == "Disable Alt + Space" && gaming::space(pid)))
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
/// Preserve the model's own software shortcuts (including Menu and Sleep).
/// Fill gaps only for models with no native Gaming Mode support.
fn shortcut_labels(p: &Product) -> Vec<&'static str> {
    let mut labels = Vec::new();
    let mut add = |label: &'static str| {
        if !on_board(p.pid, label) && Keys::default().set(label, false) && !labels.contains(&label)
        {
            labels.push(label);
        }
    };
    for panel in panels::for_tab(p.model, "Customize") {
        if panel.title.eq_ignore_ascii_case(TITLE) {
            for field in &panel.fields {
                if field.kind == "toggle" {
                    add(&field.label);
                }
            }
        }
    }
    if gaming::software(p) {
        for label in [
            "Disable Windows Key",
            "Disable Alt + Tab",
            "Disable Alt + F4",
        ] {
            add(label);
        }
    }
    labels
}

fn current(p: &Product, profiles: Option<&crate::product::Profiles>, running: &Session) -> bool {
    let profile = profiles.map_or("Default", |s| s.selected.as_str());
    if p.pid != running.pid
        || profile != running.profile
        || profiles.is_some_and(|s| !s.entries.contains_key(profile))
    {
        return false;
    }
    let pref = profiles.and_then(|s| s.preferences.get(profile));
    if cfg!(windows) && pref.is_some_and(|settings| gaming::hybrid::enabled_for(p.pid, settings)) {
        return false;
    }
    let saved = |label| {
        [TITLE, "Gaming mode"].into_iter().find_map(|name| {
            match pref?.get(&key("Customize", name, label)) {
                Some(Preference::Toggle(on)) => Some(*on),
                _ => None,
            }
        })
    };
    let mode = profiles
        .and_then(|s| s.settings.get(profile))
        .and_then(|v| v.get(&p.pid))
        .and_then(|c| c.get(&crate::catalog::saved::setting_key(gaming::control(p)?)))
        .copied()
        .or_else(|| pref.and_then(gaming::local));
    if (gaming::software(p) && mode.is_none()) || mode.is_some_and(|m| m != running_mode(running)) {
        return false;
    }
    let mut keys = Keys::default();
    for label in shortcut_labels(p) {
        let on = saved(label).unwrap_or(label == "Disable Windows Key");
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
fn hybrid_shortcut_preference(label: &str) -> Option<&'static str> {
    match label {
        "Disable Alt + Tab" => Some(gaming::hybrid::ALT_TAB),
        "Disable Alt + F4" => Some(gaming::hybrid::ALT_F4),
        _ => None,
    }
}
fn host_title(label: &str) -> String {
    match label {
        "Disable Windows Key" if cfg!(target_os = "macos") => tr("Command Key").into(),
        "Disable Copilot Key" => format!("{} · Win + Shift + F23", tr("Copilot")),
        "Disable FN + Z" | "Disable FN + U" => {
            let letter = if label == "Disable FN + Z" { "Z" } else { "U" };
            format!(
                "Fn + {letter} · {}",
                tr("Sleep (including dedicated Sleep keys)")
            )
        }
        _ => tr(label.strip_prefix("Disable ").unwrap_or(label)).into(),
    }
}

fn options(ui: &mut Ui, form: &mut Form, p: &Product, mode: Value, hybrid: bool) -> Keys {
    let mut keys = Keys::default();
    let mut group = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 8.;
        ui.spacing_mut().interact_size.y = 22.;
        let mut heading_shown = false;
        // Only Hybrid leaves the Windows key entirely to the keyboard.
        // An ordinary host session respects a saved opt-out for that key.
        let labels = if hybrid {
            software_fields().iter().map(|f| f.label.as_str()).collect()
        } else {
            shortcut_labels(p)
        };
        let model = p.model;
        for label in labels {
            let mandatory = hybrid && label == "Disable Windows Key";
            let hybrid_label = if hybrid {
                hybrid_shortcut_preference(label)
            } else {
                None
            };
            let mut on = mandatory
                || if let Some(pref) = hybrid_label {
                    matches!(
                        form.get(&key("Customize", TITLE, pref)),
                        Some(Preference::Toggle(true))
                    )
                } else {
                    cached(form, label).unwrap_or(label == "Disable Windows Key")
                };
            if !hybrid {
                keys.set(label, on);
            }
            if !heading_shown {
                ui.separator();
                caption(ui, format!("{} · {}", tr("Local"), tr("Disable shortcuts")));
                heading_shown = true;
            }
            let title = host_title(label);
            if mandatory {
                ui.push_id((model, label), |ui| shortcut_row(ui, &title, &mut on, true));
                continue;
            }
            if ui
                .push_id((model, label), |ui| {
                    shortcut_row(ui, &title, &mut on, false)
                })
                .inner
            {
                if let Some(pref) = hybrid_label {
                    // Keep Hybrid choices separate from the native filter
                    // and from the general all-keyboard blocking session.
                    form.set(key("Customize", TITLE, pref), Preference::Toggle(on));
                } else if !hybrid {
                    keys.set(label, on);
                    form.set(key("Customize", TITLE, label), Preference::Toggle(on));
                    let old = key("Customize", "Gaming mode", label);
                    if form.saved.contains_key(&old) {
                        form.set(old, Preference::Toggle(on));
                    }
                }
            }
        }
    };
    ui.add_enabled_ui(hybrid || mode != CHOICES[0], &mut group);
    keys
}
impl App {
    fn shortcut_start_button(&self, ui: &mut Ui, p: &Product, keys: Keys, mode: Value) -> bool {
        let start = (
            "block-shortcuts",
            self.input_generation(),
            self.card_scope(p),
            keys,
            gaming::automatic(mode),
            mode == Value::FullscreenOnly,
        );
        let label = if crate::game_input::device_scoped() {
            tr("Start on this keyboard")
        } else {
            tr("Start on all keyboards")
        };
        ui.push_id(start, |ui| command(ui, label)).inner.clicked()
    }

    fn shortcut_origin(&self, pid: u16) -> Option<Origin> {
        if self.hardware.inventory_failed()
            || self
                .hardware
                .connected
                .iter()
                .filter(|&&id| id == pid)
                .count()
                != 1
            || self.catalog_inactive(pid, false)
            || self.switching_busy()
        {
            return None;
        }
        let unit = self.hardware.arrival(pid)?;
        if unit.pid != self.hardware.radios.get(&pid).copied().unwrap_or(pid) {
            return None;
        }
        let slot = if crate::catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1) {
            let observed = self.active_catalog_slot(pid)?;
            let identity = self.switching.identities.get(&pid)?;
            if identity.id != observed || !identity.identifies_bank() {
                return None;
            }
            Some(identity.clone())
        } else {
            None
        };
        Some(Origin { unit, slot })
    }

    #[cfg(windows)]
    fn hybrid_session_card(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        profile: &str,
        form: &Form,
        ready: bool,
    ) {
        // Leave room for overhanging glyphs and accents on narrow cards.
        Frame::new().inner_margin(4).show(ui, |ui| {
            self.hybrid_session_controls(ui, pid, profile, form, ready);
        });
    }
    #[cfg(windows)]
    fn hybrid_session_controls(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        profile: &str,
        form: &Form,
        ready: bool,
    ) {
        let (tab, close) = gaming::hybrid::shortcuts(&form.saved);
        let keys = crate::game_input::blocking::hybrid::keys(tab, close);
        let blocking = keys != Keys::default();
        if self.hybrid_opted_in(pid) {
            let running = self.game_keys.hybrid.running()
                && self
                    .game_keys
                    .hybrid
                    .active_unit()
                    .is_some_and(|unit| unit.pid == pid);
            caption(
                ui,
                tr(if !running {
                    "Waiting for Gaming Mode"
                } else if blocking {
                    "Blocking"
                } else {
                    "On"
                }),
            );
            if command(ui, tr("Stop Advanced Shortcut Control")).clicked() {
                self.user_stop_keyboard_blocks();
            }
            return;
        }
        if self.hybrid_startup_remembered(pid, profile)
            && command(ui, tr("Stop Advanced Shortcut Control")).clicked()
        {
            self.revoke_hybrid_startup(pid, profile);
        }
        if !ready
            || !self.shortcut_session_allowed()
            || self.hardware.selected != Some(pid)
            || self.pending.is_some()
            || !self.switching.identities.contains_key(&pid)
        {
            caption(
                ui,
                tr("Connect the device and read the active profile to start shortcut blocking."),
            );
            return;
        }
        if self.keyboard_block_status().is_some() || !self.game_keys.hybrid.available() {
            caption(
                ui,
                tr("Stop shortcut blocking in the title bar before starting it here."),
            );
            return;
        }
        if !hybrid_saved(form, pid) {
            caption(
                ui,
                tr("Read or save the current Gaming Mode choices first."),
            );
            return;
        }
        caption(
            ui,
            tr(
                "Starting changes the keyboard’s device mode while Gaming Mode is on. Reconnect the keyboard if the app stops unexpectedly.",
            ),
        );
        if blocking {
            caption(
                ui,
                trf!(
                    "Optional shortcut blocking affects all keyboards until you stop it, change profiles or exit. Selected shortcuts include {0}.",
                    crate::ui::game_keys::labels::blocked(keys)
                ),
            );
        }
        let action = if blocking {
            "Start on all keyboards"
        } else {
            "Start"
        };
        let id = self.hybrid_start_id(pid, profile, keys);
        let start = ui.push_id(id, |ui| command(ui, tr(action))).inner.clicked();
        let remember = ui
            .push_id((id, "remember"), |ui| {
                ui.add(
                    Button::new(tr(if blocking {
                        "Start automatically on all keyboards for this profile"
                    } else {
                        "Start automatically for this profile"
                    }))
                    .wrap()
                    .corner_radius(4),
                )
            })
            .inner
            .clicked();
        let result = if start {
            self.arm_hybrid(pid, profile, keys)
        } else if remember {
            self.arm_hybrid_choice(pid, profile, keys, true)
        } else {
            return;
        };
        if let Err(e) = result {
            self.info(format!("{e:#}"));
        }
        ui.ctx().request_repaint();
    }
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
            self.stop_keyboard_blocks();
        }
    }
    pub(in crate::ui) fn poll_keyboard_blocks(&mut self, ctx: &eframe::egui::Context) {
        let Some(active) = self.game_keys.blocks.as_ref() else {
            return;
        };
        let pid = active.pid;
        if !local_keyboard_session()
            || !self.shortcut_session_allowed()
            || !active.matches_origin(self.shortcut_origin(pid).as_ref())
            || self
                .shortcut_using(|u| active.keys.sources().any(|key| key == u))
                .is_some()
            || crate::catalog::PRODUCTS
                .get(&pid)
                .is_none_or(|p| !current(p, self.library.products.get(&p.model), active))
        {
            self.stop_keyboard_blocks();
            return;
        }
        let game = if active.fullscreen {
            crate::foreground::gaming::automatic_active() == Some(true)
        } else {
            self.games.keyboard_game_open()
        };
        if let Some(s) = self.game_keys.blocks.as_mut()
            && let Err(e) = s.poll(game)
        {
            self.stop_keyboard_blocks();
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
        let hybrid_loading = self.hybrid_ui_loading(pid);
        let hybrid_busy = self.hybrid_transition_busy(pid) || hybrid_loading;
        if let Some(group) = g.hardware {
            let available = if self.hardware.display_rows().is_empty() {
                self.hardware.reading != Some(pid)
            } else {
                self.hardware
                    .display_rows()
                    .iter()
                    .any(|(c, r, edit)| Some(*c) == control && r.is_ok() && edit.is_some())
            };
            if !available {
                heading(ui, tr(TITLE));
            }
            ui.add_enabled_ui(!hybrid_busy, |ui| {
                self.product_controls(ui, pid, Some(("Customize", group)));
            });
        }
        // An old mode must not stop or start local shortcut blocking.
        let observed = control
            .filter(|_| !self.hardware.recalled())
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
        // No receiver opt-in is inherited from the verified wired route.
        let hybrid_supported = cfg!(windows) && gaming::hybrid::test_connection(pid);
        let hybrid_available = hybrid_supported
            && connected
            && !self.catalog_preview(pid)
            && self
                .hardware
                .arrival(pid)
                .is_some_and(|unit| unit.pid == pid && !unit.bluetooth);
        let mut hybrid = false;
        #[cfg(windows)]
        let before = hybrid_supported.then(|| hybrid_choices(form, pid));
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
            if hybrid_supported {
                // Editing this preference never starts a session.
                hybrid = ui
                    .add_enabled_ui(
                        hybrid_available
                            && !hybrid_busy
                            && (mode != CHOICES[0]
                                || gaming::hybrid::opt_in_key(pid).is_some_and(|pref| {
                                    matches!(
                                        f.get(&key("Customize", TITLE, pref)),
                                        Some(Preference::Toggle(true))
                                    )
                                })),
                        |ui| hybrid_toggle(ui, f, pid, hybrid_loading),
                    )
                    .inner;
            }
            keys = ui
                .add_enabled_ui(!hybrid_busy && (!hybrid || hybrid_available), |ui| {
                    options(ui, f, p, mode, hybrid)
                })
                .inner;
        });
        #[cfg(windows)]
        if let Some(previous) = before {
            // Compare the gesture itself. An immediate save can have cleared
            // the draft, and an unsuccessful save must not retry every frame.
            let current = hybrid_choices(form, pid);
            if previous != current {
                self.hybrid_choices_changed(pid, &profile, previous.1 != current.1);
            }
            if self.hybrid_opted_in(pid) && (!hybrid || !hybrid_saved(form, pid)) {
                self.stop_keyboard_blocks();
            }
            if !hybrid && gaming::hybrid::enabled_for(pid, &form.saved) {
                caption(
                    ui,
                    tr("Read or save the current Gaming Mode choices first."),
                );
                return;
            }
        }
        if hybrid_loading {
            caption(ui, tr("Loading…"));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(125));
        }
        #[cfg(all(windows, debug_assertions))]
        if hybrid && !hybrid_loading {
            let sample = self
                .hardware
                .arrival(pid)
                .and_then(|unit| self.game_keys.hybrid.debug_shortcut(unit, &profile));
            let detail = match sample {
                None => tr("Software shortcut blocking inactive").to_owned(),
                Some(None) => tr("No input").to_owned(),
                Some(Some((shortcut, blocked))) => format!(
                    "{shortcut} · {}",
                    tr(if blocked { "Blocked" } else { "Passed through" }),
                ),
            };
            caption(ui, format!("{} · {detail}", tr("Last tracked shortcut")));
        }
        #[cfg(windows)]
        if let Some(status) = self.hybrid_status(pid) {
            caption(ui, tr(status));
            if self.hybrid_can_retry(pid) && command(ui, tr("Retry")).clicked() {
                self.retry_hybrid(pid);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(125));
            }
        }
        #[cfg(windows)]
        if hybrid {
            if self.game_keys.blocks.as_ref().is_some_and(|s| s.pid == pid) {
                self.stop_keyboard_blocks();
            }
            self.hybrid_session_card(
                ui,
                pid,
                &profile,
                form,
                hybrid_available && !hybrid_busy && observed.is_some(),
            );
            return;
        }
        // The opt-out gesture can have just started its own transition.
        if hybrid_loading || self.hybrid_transition_busy(pid) {
            return;
        }
        if !hybrid && crate::catalog::onboard::actuation::gaming::available(pid) {
            self.native_gaming_shortcuts(ui, p);
        }
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid)
            && (s.keys != keys
                || mode == CHOICES[0]
                || running_mode(s) != mode
                || s.profile != profile)
        {
            self.stop_keyboard_blocks();
        }
        // A saved opt-in reserves this backend even while its physical
        // arrival or profile is temporarily unavailable. Do not expose a
        // competing all-keyboard session during recovery or a pending save.
        let hybrid_reserved =
            hybrid || (hybrid_supported && gaming::hybrid::enabled_for(pid, &form.saved));
        if hybrid_reserved {
            if self.game_keys.blocks.as_ref().is_some_and(|s| s.pid == pid) {
                self.stop_keyboard_blocks();
            }
            if !hybrid_available {
                caption(ui, tr("Waiting for device…"));
            }
            return;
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
                self.stop_keyboard_blocks();
            }
        } else if keys != Keys::default() && mode != CHOICES[0] {
            if !local_keyboard_session() {
                caption(ui, tr("Local shortcut blocking requires an X11 session."));
                return;
            }
            if self.keyboard_block_status().is_some() {
                caption(
                    ui,
                    tr("Stop shortcut blocking in the title bar before starting it here."),
                );
                return;
            }
            let blocked = crate::ui::game_keys::labels::blocked(keys);
            if crate::game_input::device_scoped() {
                caption(
                    ui,
                    trf!(
                        "On Wayland, this keyboard uses evdev and /dev/uinput until you stop, change profiles or exit. Blocked shortcuts include {0}.",
                        blocked
                    ),
                );
            } else {
                caption(
                    ui,
                    trf!(
                        "Optional shortcut blocking affects all keyboards until you stop it, change profiles or exit. Selected shortcuts include {0}.",
                        blocked
                    ),
                );
            }
            if connected
                && self.shortcut_session_allowed()
                && self.hardware.selected == Some(pid)
                && (control.is_none() || observed.is_some())
                && let Some(origin) = self.shortcut_origin(pid)
            {
                if self.shortcut_start_button(ui, p, keys, mode) {
                    if let Some(label) = self.shortcut_using(|u| keys.sources().any(|key| key == u))
                    {
                        self.info(format!("Disable the global shortcut {label} first"));
                        return;
                    }
                    match Session::arm_on(pid, profile, keys, gaming::automatic(mode), origin) {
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

#[cfg(test)]
mod hybrid_ui_tests {
    use super::*;
    #[test]
    fn host_shortcuts_follow_each_boards_fields_without_reusing_firmware_controls() {
        let mut sleep_models = std::collections::BTreeSet::new();
        for p in crate::catalog::PRODUCTS.values() {
            let labels = shortcut_labels(p);
            for label in &labels {
                assert!(!on_board(p.pid, label));
                assert_ne!(*label, "Disable Xbox Key");
                let mut keys = Keys::default();
                assert!(keys.set(label, true));
                #[cfg(not(windows))]
                assert!(!keys.copilot);
                #[cfg(windows)]
                if keys.copilot {
                    assert!(host_title(label).contains("Win + Shift + F23"));
                }
                if keys.sleep {
                    sleep_models.insert(p.model);
                    assert_eq!(
                        *label,
                        if p.model == 0x257 {
                            "Disable FN + Z"
                        } else {
                            "Disable FN + U"
                        }
                    );
                    assert!(
                        host_title(label).contains(tr("Sleep (including dedicated Sleep keys)"))
                    );
                    assert!(!keys.tab && !keys.close && !keys.space);
                }
            }
        }
        if cfg!(target_os = "macos") {
            assert!(sleep_models.is_empty());
        } else {
            assert_eq!(
                sleep_models,
                [0x257, 0x2d1, 0x2e3, 0x2e4, 0x2f4].into_iter().collect()
            );
        }
    }

    #[cfg(windows)]
    fn shortcut_card(
        ctx: &Context,
        app: &mut App,
        pid: u16,
        form: &Form,
        width: f32,
        events: Vec<Event>,
    ) -> FullOutput {
        let input = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))),
            ..Default::default()
        };
        crate::ui::offscreen_frame(ctx, input, |ui| {
            app.hybrid_session_card(ui, pid, "Default", form, true);
        })
    }

    #[cfg(windows)]
    #[test]
    fn translated_shortcut_warning_names_only_the_selected_chords() -> anyhow::Result<()> {
        use crate::ui::game_keys::hybrid_transition_tests::keyboard;
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        let width = 272.;
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for (pid, tab, close) in [
                (0x02b3, false, false),
                (0x02b3, true, false),
                (0x02b4, false, true),
                (0x02b4, true, true),
            ] {
                let blocking = tab || close;
                let mut app = keyboard(pid);
                let model = PRODUCTS[&pid].model;
                let set = app.library.products.get_mut(&model).unwrap();
                let saved = set.preferences.get_mut("Default").unwrap();
                for (name, selected) in [
                    (gaming::hybrid::ALT_TAB, tab),
                    (gaming::hybrid::ALT_F4, close),
                ] {
                    saved.insert(key("Customize", TITLE, name), Preference::Toggle(selected));
                }
                let form = Form {
                    saved: saved.clone(),
                    ..Default::default()
                };
                let keys = crate::game_input::blocking::hybrid::keys(tab, close);
                let visible = |app: &mut App| {
                    let frame = shortcut_card(&ctx, app, pid, &form, width, vec![]);
                    frame
                        .shapes
                        .into_iter()
                        .filter_map(|item| match item.shape {
                            Shape::Text(t) if !t.galley.text().is_empty() => {
                                let area = t.visual_bounding_rect();
                                assert!(
                                    area.left() >= 0. && area.top() >= 0. && area.right() <= width,
                                    "{language:?} {area:?} {:?}",
                                    t.galley.text()
                                );
                                Some(t.galley.text().to_owned())
                            }
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                };
                let before = visible(&mut app);
                assert!(app.hybrid_desired().is_none());
                assert_eq!(
                    before.iter().any(|s| s == tr("Start on all keyboards")),
                    blocking
                );
                assert_eq!(before.iter().any(|s| s == tr("Start")), !blocking);
                assert_eq!(
                    before
                        .iter()
                        .any(|s| s == tr("Start automatically on all keyboards for this profile")),
                    blocking
                );
                assert_eq!(
                    before
                        .iter()
                        .any(|s| s == tr("Start automatically for this profile")),
                    !blocking
                );
                let warning = trf!(
                    "Optional shortcut blocking affects all keyboards until you stop it, change profiles or exit. Selected shortcuts include {0}.",
                    crate::ui::game_keys::labels::blocked(keys)
                );
                assert_eq!(before.contains(&warning), blocking);
                app.arm_hybrid(pid, "Default", keys)?;
                assert_eq!(app.hybrid_desired().unwrap().keys(), keys);
                assert!(
                    visible(&mut app)
                        .iter()
                        .any(|s| s == tr("Stop Advanced Shortcut Control"))
                );
                app.stop_keyboard_blocks();
            }
        }
        original.activate();
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn start_and_stop_require_a_click_on_the_current_warning() {
        use crate::catalog::units::Unit;
        use crate::ui::game_keys::hybrid_transition_tests::keyboard;
        let ctx = Context::default();
        configure(&ctx);
        for pid in [0x02b3, 0x02b4] {
            for change in ["mask", "identity", "arrival", "resume"] {
                let mut app = keyboard(pid);
                let model = PRODUCTS[&pid].model;
                let mut form = Form {
                    saved: app.library.products[&model].preferences["Default"].clone(),
                    ..Default::default()
                };
                let draw = |app: &mut App, form: &Form, events| {
                    shortcut_card(&ctx, app, pid, form, 640., events)
                };
                let center = |frame: FullOutput, label: &str| {
                    frame
                        .shapes
                        .into_iter()
                        .find_map(|s| match s.shape {
                            Shape::Text(t) if t.galley.text() == tr(label) => {
                                Some(t.pos + t.galley.size() * 0.5)
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("Missing {label}"))
                };
                let click = |pos, pressed| {
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ]
                };
                let start = "Start on all keyboards";
                let pos = center(draw(&mut app, &form, vec![]), start);
                draw(&mut app, &form, click(pos, true));
                assert!(app.hybrid_desired().is_none());
                match change {
                    "mask" => {
                        for (name, on) in [
                            (gaming::hybrid::ALT_TAB, false),
                            (gaming::hybrid::ALT_F4, true),
                        ] {
                            form.saved
                                .insert(key("Customize", TITLE, name), Preference::Toggle(on));
                        }
                        app.library
                            .products
                            .get_mut(&model)
                            .unwrap()
                            .preferences
                            .insert("Default".into(), form.saved.clone());
                    }
                    "identity" => {
                        app.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16])
                    }
                    "arrival" => {
                        app.hardware
                            .arrivals
                            .insert(pid, Unit::new(pid, b"keyboard", 2));
                    }
                    "resume" => app.hybrid_power_changed(false, 2),
                    _ => unreachable!(),
                }
                draw(&mut app, &form, click(pos, false));
                assert!(app.hybrid_desired().is_none(), "{change}");
                for action in [start, "Stop Advanced Shortcut Control"] {
                    let pos = center(draw(&mut app, &form, vec![]), action);
                    draw(&mut app, &form, click(pos, true));
                    draw(&mut app, &form, click(pos, false));
                    assert_eq!(app.hybrid_desired().is_some(), action == start);
                    assert!(app.game_keys.hybrid.active_unit().is_none());
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn unsaved_changes_to_either_shortcut_or_this_connection_revoke_approval() {
        for pid in [0x02b3, 0x02b4] {
            let mut form = Form::default();
            let enabled = gaming::hybrid::opt_in_key(pid).unwrap();
            let label = |name| key("Customize", TITLE, name);
            form.saved.insert(label(enabled), Preference::Toggle(true));
            form.set(label("Disable Windows Key"), Preference::Toggle(true));
            assert!(hybrid_saved(&form, pid));
            for name in [enabled, gaming::hybrid::ALT_TAB, gaming::hybrid::ALT_F4] {
                form.set(label(name), Preference::Toggle(name != enabled));
                assert!(!hybrid_saved(&form, pid));
                form.draft.remove(&label(name));
                assert!(hybrid_saved(&form, pid));
            }
        }
    }

    #[test]
    fn hybrid_shortcuts_use_only_their_saved_profile_keys() {
        assert_eq!(
            hybrid_shortcut_preference("Disable Alt + Tab"),
            Some(gaming::hybrid::ALT_TAB)
        );
        assert_eq!(
            hybrid_shortcut_preference("Disable Alt + F4"),
            Some(gaming::hybrid::ALT_F4)
        );
        assert_eq!(hybrid_shortcut_preference("Disable Windows Key"), None);
        assert_eq!(hybrid_shortcut_preference("Disable Menu Key"), None);
        assert_eq!(hybrid_shortcut_preference("Disable Alt + Space"), None);
    }

    #[test]
    fn shortcut_disclosures_stay_visible_in_every_language() {
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for width in [232., 360., 520., 810.] {
                let mut on = false;
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    switch_row_disclosed(
                        ui,
                        tr("Advanced Shortcut Control"),
                        &mut on,
                        false,
                        Some(crate::ui::style::FeatureDisclosure::hybrid_gaming()),
                        false,
                    );
                });
                for key in [
                    "Advanced Shortcut Control",
                    "Unofficial",
                    "Software-based (Windows)",
                    "BETA",
                ] {
                    assert!(frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
                        if t.galley.text() == tr(key) && t.visual_bounding_rect().right() <= width + 1.)),
                        "{language:?} · {width} · {key}");
                }
                assert!(!on);
            }
        }
        original.activate();
    }

    #[test]
    fn translated_activation_cards_fit_at_the_stacking_threshold() {
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for width in [280., 320., 432.] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 900.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(1.25);
                let mut fullscreen = false;
                let out = crate::ui::offscreen_frame(&ctx, input, |ui| {
                    activation_cards(ui, &mut fullscreen);
                });
                assert!(!fullscreen);
                let mut count = 0;
                for shape in out.shapes {
                    if let Shape::Text(t) = shape.shape {
                        let area = t.visual_bounding_rect();
                        assert!(
                            area.left() >= 0. && area.right() <= width,
                            "{language:?} {width} {area:?}"
                        );
                        if width >= 320. {
                            assert!(
                                area.right() < width / 2. || area.left() > width / 2.,
                                "{language:?} {width} {area:?}"
                            );
                        }
                        count += 1;
                    }
                }
                assert_eq!(count, 4);
            }
        }
        original.activate();
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn ordinary_shortcut_consent_does_not_cross_sleep_or_resume() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0x02b3];
        let keys = Keys {
            tab: true,
            ..Default::default()
        };
        let draw = |app: &App, events| {
            let mut clicked = false;
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    if app.shortcut_session_allowed() {
                        clicked |= app.shortcut_start_button(ui, p, keys, Value::FullscreenOnly);
                    }
                },
            );
            let pos = frame.shapes.into_iter().find_map(|item| match item.shape {
                Shape::Text(t) if t.galley.text() == tr("Start on all keyboards") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            });
            (clicked, pos)
        };
        let pos = draw(&app, vec![]).1.expect("Start");
        let click = |pressed| {
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        // Some platforms send only a wake event and never render a blocked frame.
        assert!(!draw(&app, click(true)).0);
        app.hybrid_power_changed(false, 1);
        assert!(!draw(&app, click(false)).0);
        app.hybrid_power_changed(true, 2);
        assert_eq!(draw(&app, vec![]), (false, None));
        app.hybrid_power_changed(false, 3);
        assert!(draw(&app, vec![]).1.is_some());
        assert!(!draw(&app, click(true)).0);
        assert!(draw(&app, click(false)).0);
    }

    #[test]
    fn a_named_keyboard_profile_cannot_reuse_a_blank_identity() {
        use crate::{catalog::units::Unit, model::Slot};
        let ctx = Context::default();
        for pid in [0x02b3, 0x02b4] {
            let mut app = App::workspace(&ctx);
            app.hardware.connected = vec![pid];
            app.hardware.selected = Some(pid);
            let unit = Unit::new(pid, b"keyboard", 1);
            app.hardware.arrivals.insert(pid, unit);
            for (id, identity, valid) in [
                (1, None, true),
                (2, None, false),
                (2, Some([0; 16]), false),
                (2, Some([255; 16]), false),
                (2, Some([7; 16]), true),
            ] {
                let slot = Slot {
                    id,
                    identity,
                    label: "Player".into(),
                };
                app.switching.observe(pid, id, Some(slot.clone()));
                assert_eq!(app.shortcut_origin(pid).is_some(), valid);
                let keys = Keys {
                    tab: true,
                    ..Default::default()
                };
                assert_eq!(
                    Session::arm_on(
                        pid,
                        "Default".into(),
                        keys,
                        true,
                        Origin {
                            unit,
                            slot: Some(slot)
                        }
                    )
                    .is_ok(),
                    valid
                );
            }
        }
    }

    #[test]
    fn ordinary_sessions_end_on_replacement_profile_or_inventory_changes() -> anyhow::Result<()> {
        use crate::catalog::units::Unit;
        use crate::model::Slot;
        let pid = 0x02b3;
        for change in [
            "identity",
            "slot",
            "arrival",
            "duplicate",
            "inventory",
            "disconnect",
        ] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.hardware.connected = vec![pid];
            app.hardware.selected = Some(pid);
            let unit = Unit::new(pid, b"keyboard", 1);
            app.hardware.arrivals.insert(pid, unit);
            assert!(app.shortcut_origin(pid).is_none());
            let profile = Slot {
                id: 1,
                label: "Default".into(),
                identity: Some([1; 16]),
            };
            app.switching.observe(pid, 1, Some(profile.clone()));
            let origin = app.shortcut_origin(pid).expect("current keyboard");
            assert_eq!(origin.unit, unit);
            assert_eq!(origin.slot, Some(profile.clone()));
            let keys = Keys {
                tab: true,
                ..Keys::default()
            };
            let session = Session::arm_on(pid, "Default".into(), keys, true, origin)?;
            assert!(session.matches_origin(app.shortcut_origin(pid).as_ref()));
            match change {
                "identity" => {
                    app.switching.observe(
                        pid,
                        1,
                        Some(Slot {
                            identity: Some([2; 16]),
                            ..profile
                        }),
                    );
                }
                "slot" => {
                    app.switching
                        .observe(pid, 2, Some(Slot::named(2, "Second")));
                }
                "arrival" => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"keyboard", 2));
                }
                "duplicate" => app.hardware.connected.push(pid),
                "inventory" => app
                    .hardware
                    .discovered(Err("Temporary inventory failure".into())),
                "disconnect" => app.hardware.connected.clear(),
                _ => unreachable!(),
            }
            assert!(
                !session.matches_origin(app.shortcut_origin(pid).as_ref()),
                "{change}"
            );
            app.game_keys.blocks = Some(session);
            app.poll_keyboard_blocks(&ctx);
            assert!(app.game_keys.blocks.is_none());
        }
        Ok(())
    }

    #[test]
    fn host_options_preserve_model_keys_and_respect_an_explicit_opt_out() {
        let mut checked = 0;
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| gaming::software(p))
        {
            let labels = shortcut_labels(p);
            assert!(labels.contains(&"Disable Windows Key"));
            for panel in panels::for_tab(p.model, "Customize")
                .iter()
                .filter(|p| p.title.eq_ignore_ascii_case(TITLE))
            {
                for field in &panel.fields {
                    if field.kind == "toggle" && Keys::default().set(&field.label, true) {
                        assert!(labels.contains(&field.label.as_str()), "{:04X}", p.pid);
                    }
                }
            }
            let mut set = crate::product::Profiles::default();
            let name = set.selected.clone();
            let prefs = set.preferences.entry(name.clone()).or_default();
            for (label, on) in [
                ("Enabled", true),
                ("Disable Windows Key", false),
                ("Disable Alt + Tab", true),
            ] {
                prefs.insert(key("Customize", TITLE, label), Preference::Toggle(on));
            }
            let keys = Keys {
                tab: true,
                ..Keys::default()
            };
            let origin = Origin {
                unit: crate::catalog::units::Unit::new(p.pid, b"keyboard", 1),
                slot: None,
            };
            let session = Session::arm_on(p.pid, name, keys, false, origin).unwrap();
            assert!(current(p, Some(&set), &session));
            checked += 1;
        }
        assert!(checked > 0);
    }
}
