//! One selector per product. The device's indication is independent of
//! in-memory permission to suppress keys on the shared desktop.
use super::*;
pub(super) use crate::catalog::gaming::TITLE;
use crate::catalog::{
    Value,
    gaming::{self, ONLY},
};
use crate::game_input::blocking::{Keys, Session, Trigger, hybrid_preference};

// Keep the switch column identical for activation and shortcut rows.
const ROW_FILL: Color32 = Color32::from_gray(41);
const ROW_INSET: f32 = 10.;

fn option_row(ui: &mut Ui, title: &str, filled: bool) -> (Rect, f32) {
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
    let label_end = r.left() + ROW_INSET + label.size().x;
    ui.painter().galley(
        pos2(r.left() + ROW_INSET, r.center().y - label.size().y / 2.),
        label,
        INK,
    );
    (r, label_end)
}

fn switch_row(
    ui: &mut Ui,
    title: &str,
    on: &mut bool,
    disclosure: Option<crate::ui::style::FeatureDisclosure>,
) -> bool {
    let (r, label_end) = option_row(ui, title, false);
    if let Some(note) = disclosure {
        let at = pos2(label_end + 7., r.center().y);
        let room = (r.right() - ROW_INSET - 44. - at.x).max(0.);
        note.show_compact(ui, at, room, "gaming-hybrid-disclosure");
    }
    let center = pos2(r.right() - ROW_INSET - 16., r.center().y);
    let area = Rect::from_center_size(center, vec2(32., 26.));
    field_switch(&mut child(ui, area, ("gaming-switch", title)), on, "")
        .on_hover_text(title)
        .changed()
}

fn shortcut_row(ui: &mut Ui, title: &str, on: &mut bool) -> bool {
    let (r, _) = option_row(ui, title, true);
    let center = pos2(r.right() - ROW_INSET - 16., r.center().y);
    let area = Rect::from_center_size(center, vec2(20., 26.));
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
        let mut on = *value != Value::Toggle(false);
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
            toggled = switch_row(ui, tr("Automatic activation"), &mut game, None);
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
            Preference::Toggle(value != Value::Toggle(false)),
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

// Hybrid has separate saved choices from the regular shortcut blocker
// and from the profiles used for reviewed foreground playback.
const HYBRID_TAB: &str = "Hybrid Disable Alt + Tab";
const HYBRID_F4: &str = "Hybrid Disable Alt + F4";

fn hybrid_options(ui: &mut Ui, form: &mut Form, pid: u16) -> Option<Keys> {
    let preference = hybrid_preference(pid)?;
    let mut enabled = cached(form, preference).unwrap_or(false);
    ui.separator();
    if switch_row(
        ui,
        tr("Hybrid"),
        &mut enabled,
        Some(crate::ui::style::FeatureDisclosure::UNOFFICIAL_WINDOWS_SOFTWARE_BETA),
    ) {
        form.set(
            key("Customize", TITLE, preference),
            Preference::Toggle(enabled),
        );
    }
    if !enabled {
        return None;
    }
    caption(
        ui,
        tr(
            "After you start, the selected shortcuts are blocked on all keyboards only while this keyboard’s Gaming Mode light is on. The keyboard controls the Windows key.",
        ),
    );
    let mut choice = |field, label| {
        let mut on = cached(form, field).unwrap_or(false);
        if shortcut_row(ui, tr(label), &mut on) {
            form.set(key("Customize", TITLE, field), Preference::Toggle(on));
        }
        on
    };
    Some(Keys::hybrid(
        choice(HYBRID_TAB, "Alt + Tab"),
        choice(HYBRID_F4, "Alt + F4"),
    ))
}

fn mode_trigger(mode: Value) -> Option<Trigger> {
    match mode {
        Value::Toggle(true) => Some(Trigger::Always),
        Value::GameOnly => Some(Trigger::Linked),
        Value::FullscreenOnly => Some(Trigger::Fullscreen),
        _ => None,
    }
}

fn current(p: &Product, profiles: Option<&crate::product::Profiles>, running: &Session) -> bool {
    let profile = profiles.map_or("Default", |s| s.selected.as_str());
    if p.pid != running.pid || profile != running.profile {
        return false;
    }
    let pref = profiles.and_then(|s| s.preferences.get(profile));
    let saved = |label| {
        [TITLE, "Gaming mode"].into_iter().find_map(|name| {
            match pref?.get(&key("Customize", name, label)) {
                Some(Preference::Toggle(on)) => Some(*on),
                _ => None,
            }
        })
    };
    let hybrid = hybrid_preference(p.pid).and_then(saved) == Some(true);
    if hybrid || running.hybrid() {
        return hybrid
            && running.hybrid()
            && profiles.is_some_and(|set| set.entries.contains_key(profile))
            && running.keys
                == Keys::hybrid(
                    saved(HYBRID_TAB) == Some(true),
                    saved(HYBRID_F4) == Some(true),
                );
    }
    let mode = profiles
        .and_then(|s| s.settings.get(profile))
        .and_then(|v| v.get(&p.pid))
        .and_then(|c| c.get(&crate::catalog::saved::setting_key(gaming::control(p)?)))
        .copied()
        .or_else(|| pref.and_then(gaming::local));
    if (gaming::software(p) && mode.is_none())
        || mode.is_some_and(|m| mode_trigger(m) != Some(running.trigger()))
    {
        return false;
    }
    let mut keys = Keys::default();
    for label in shortcut_labels(p) {
        let on = saved(label).unwrap_or(label == "Disable Windows Key");
        keys.set(label, on);
    }
    keys == running.keys
}
fn options(ui: &mut Ui, form: &mut Form, p: &Product, mode: Value) -> Keys {
    let mut keys = Keys::default();
    let mut group = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 8.;
        ui.spacing_mut().interact_size.y = 22.;
        let labels = shortcut_labels(p);
        if !labels.is_empty() {
            ui.separator();
            caption(ui, tr("Disable shortcuts"));
        }
        for label in labels {
            let mut on = cached(form, label).unwrap_or(label == "Disable Windows Key");
            keys.set(label, on);
            let title = match label {
                "Disable Windows Key" if cfg!(target_os = "macos") => tr("Command Key"),
                "Disable FN + Z" => &format!("Fn + Z ({})", tr("Sleep")),
                "Disable FN + U" => &format!("Fn + U ({})", tr("Sleep")),
                _ => tr(label.strip_prefix("Disable ").unwrap_or(label)),
            };
            if ui
                .push_id((p.model, label), |ui| shortcut_row(ui, title, &mut on))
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
    ui.add_enabled_ui(mode != Value::Toggle(false), &mut group);
    keys
}
impl App {
    fn hybrid_trigger(&self, pid: u16) -> Option<Trigger> {
        if self.switching_busy()
            || self.playback.contains_key(&pid)
            || (self.product.opened(pid) && self.product.preview)
        {
            return None;
        }
        Trigger::hybrid(
            pid,
            self.hardware.arrival(pid)?,
            self.active_catalog_slot(pid)?,
        )
    }
    pub(in crate::ui) fn stop_keyboard_blocks(&mut self) {
        if let Some(mut session) = self.game_keys.blocks.take()
            && let Err(error) = session.stop()
        {
            self.info(trf!(
                "Shortcut blocking stopped. {0}",
                notice(format!("{error:#}"))
            ));
        }
    }
    pub(in crate::ui) fn verify_keyboard_blocks(
        &mut self,
        pid: u16,
        rows: Option<&crate::catalog::Readings>,
    ) {
        let Some(active) = self.game_keys.blocks.as_mut().filter(|s| s.pid == pid) else {
            return;
        };
        let control = crate::catalog::PRODUCTS.get(&pid).and_then(gaming::control);
        let observed = rows.and_then(|rows| {
            rows.iter()
                .find(|(c, _)| Some(*c) == control)
                .and_then(|(_, value)| value.as_ref().ok().copied())
        });
        if active.hybrid() && observed == Some(Value::Toggle(false)) {
            // Stay armed through OFF, but invalidate any recent ON from
            // another watcher before accepting a new worker observation.
            if let Err(e) = active.stop() {
                self.game_keys.blocks = None;
                self.info(trf!(
                    "Shortcut blocking stopped. {0}",
                    notice(format!("{e:#}"))
                ));
            }
        } else if rows.is_none()
            || (control.is_some()
                && observed
                    .and_then(mode_trigger)
                    .is_none_or(|mode| !active.hybrid() && mode != active.trigger()))
        {
            self.stop_keyboard_blocks();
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
            self.stop_keyboard_blocks();
            return;
        }
        let enabled = match active.trigger() {
            Trigger::Always => true,
            Trigger::Linked => self.games.game_open(),
            Trigger::Fullscreen => {
                crate::foreground::polling_active().is_some_and(|(full, _)| full)
            }
            Trigger::Hybrid { .. } => {
                if self.hybrid_trigger(pid) != Some(active.trigger()) {
                    self.stop_keyboard_blocks();
                    return;
                }
                true
            }
        };
        if let Some(s) = self.game_keys.blocks.as_mut()
            && let Err(e) = s.poll(enabled, &self.worker)
        {
            self.game_keys.blocks = None;
            self.info(trf!(
                "Shortcut blocking stopped. {0}",
                notice(format!("{e:#}"))
            ));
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
            .unwrap_or(Value::Toggle(false));
        let mut keys = Keys::default();
        let mut hybrid = false;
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
                        Value::Toggle(true)
                    }
                } else {
                    Value::Toggle(false)
                };
            }
            if let Some(selected) = hybrid_options(ui, f, pid) {
                hybrid = true;
                keys = selected;
            } else {
                keys = options(ui, f, p, mode);
            }
        });
        if crate::catalog::onboard::actuation::gaming::available(pid) {
            self.native_gaming_shortcuts(ui, p);
        }
        let trigger = if hybrid {
            self.hybrid_trigger(pid)
        } else {
            mode_trigger(mode)
        };
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid)
            && (s.keys != keys || Some(s.trigger()) != trigger || s.profile != profile)
        {
            self.stop_keyboard_blocks();
        }
        if let Some(s) = self.game_keys.blocks.as_ref().filter(|s| s.pid == pid) {
            let state = if s.active() {
                tr("Blocking")
            } else if s.hybrid() {
                tr("Waiting for Gaming Mode")
            } else if s.trigger() == Trigger::Fullscreen {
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
        } else if hybrid && keys == Keys::default() {
            caption(ui, tr("Select shortcuts to disable."));
        } else if keys != Keys::default() && (hybrid || mode != Value::Toggle(false)) {
            if self.game_keys.blocks.is_some() {
                caption(
                    ui,
                    tr("Stop shortcut blocking in the title bar before starting it here."),
                );
                return;
            }
            if !hybrid {
                caption(
                    ui,
                    trf!(
                        "Optional shortcut blocking affects all keyboards until you stop it, change profiles or exit. Selected shortcuts include {0}.",
                        crate::ui::game_keys::labels::blocked(keys)
                    ),
                );
            }
            if let Some(trigger) = trigger
                && connected
                && !self.catalog_inactive(pid, false)
                && (control.is_none() || observed.is_some())
                && (!hybrid || self.hardware.selected == Some(pid))
            {
                if command(ui, tr("Start on all keyboards")).clicked() {
                    match Session::arm(pid, profile, keys, trigger) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn hybrid_preferences_are_separate_per_connection_and_do_not_grant_linked_shortcuts() {
        use crate::catalog::{PRODUCTS, units::Unit};
        let mut set = crate::product::Profiles::default();
        let name = set.selected.clone();
        for (wired, wireless) in [(true, false), (false, true), (false, false)] {
            let prefs = set.preferences.entry(name.clone()).or_default();
            for (label, on) in [
                ("Hybrid Enabled", wired),
                ("Hybrid Wireless Enabled", wireless),
                ("Hybrid Disable Alt + F4", true),
            ] {
                prefs.insert(key("Customize", TITLE, label), Preference::Toggle(on));
            }
            for (pid, expected) in [(0x02b3, wired), (0x02b4, wireless)] {
                let p = &PRODUCTS[&pid];
                let unit = Unit::new(pid, b"keyboard", 1);
                let trigger = Trigger::hybrid(pid, unit, 1).unwrap();
                let session =
                    Session::arm(pid, name.clone(), Keys::hybrid(false, true), trigger).unwrap();
                assert_eq!(current(p, Some(&set), &session), expected);
                assert!(!current(p, None, &session));
                let linked = crate::game_input::Config::saved(p, Some(&set)).unwrap();
                assert_eq!(linked.blocked_labels(), None);
                assert!(!linked.needs_filter());
            }
        }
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
            let session = Session::arm(p.pid, name, keys, Trigger::Always).unwrap();
            assert!(current(p, Some(&set), &session));
            checked += 1;
        }
        assert!(checked > 0);
    }
}
