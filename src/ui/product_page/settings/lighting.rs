//! Quick effects use discovered zones. Single-backlight keyboards can
//! expose their own profile brightness independently of the live effect.
use super::*;
use crate::catalog::{
    Control, Value, presets,
    quick_lighting::{Plan, StaticColor, Zone, matrix},
    scenes::dock,
    system::static_frame,
};
use crate::studio::Output;
use crate::ui::preset::Editor;
mod controller_led;

mod fire;
pub(in crate::ui) use fire::fire_confirmation;
mod still;
pub(in crate::ui) use still::draw_still;

/// Adapt the existing dedicated Light to the shared catalog Brightness body.
/// Keep the remembered percentage even while disabled.
pub(in crate::ui) fn profile_brightness(ui: &mut Ui, light: &mut Light, zero_default: Option<i32>) {
    let mut on = !light.disabled;
    if zero_default.is_some() {
        on = light.brightness() != 0;
    }
    let mut level = i32::from(light.level);
    let (toggled, changed) = brightness_fields(ui, &mut on, &mut level, zero_default);
    if toggled {
        light.disabled = !on;
    }
    if toggled || changed {
        light.level = level as u8;
    }
}

fn battery_effect(pid: u16, choice: Option<&Preference>) -> bool {
    dock::supported(pid)
        && matches!(choice, Some(Preference::Choice(name)) if name == "Battery Level")
}
fn brightness(label: &str) -> String {
    key("Lighting", "Brightness", label)
}
fn effects(label: &str) -> String {
    key("Lighting", "Effects", label)
}

/// Only the exact local two-field schema is adapted here. Multi-source or
/// extra-field panels retain their existing editors and preference keys.
pub(super) fn local_brightness(g: &Group) -> bool {
    g.name == "Brightness"
        && g.hardware.is_none()
        && g.fields.len() == 2
        && g.fields
            .iter()
            .any(|f| f.label == "Enabled" && f.kind == "toggle")
        && g.fields.iter().any(|f| {
            f.label == "Brightness"
                && f.kind == "range"
                && f.min == 0
                && f.max == 100
                && f.step == 1
                && f.input_step.is_none_or(|step| step == 1)
                && f.unit == "%"
        })
}

/// The legacy preference-only editor must not acquire a live write path,
/// initialize missing settings, or substitute the modern default on draw.
pub(super) fn local_brightness_fields(ui: &mut Ui, form: &mut Form) {
    let enabled_key = brightness("Enabled");
    let level_key = brightness("Brightness");
    let mut enabled = matches!(form.get(&enabled_key), Some(Preference::Toggle(true)));
    let mut level = match form.get(&level_key) {
        Some(Preference::Number(n @ 0..=100)) => *n,
        _ => 0,
    };
    let (toggled, changed) = brightness_fields(ui, &mut enabled, &mut level, None);
    if toggled {
        form.set(enabled_key, Preference::Toggle(enabled));
    }
    if changed {
        form.set(level_key, Preference::Number(level));
    }
}

/// The shared effect editor offers Advanced only on a route that actually
/// supports it. Quick-only controls retain their existing preset adapter.
pub(super) fn effect_view(ui: &mut Ui, advanced: bool) -> bool {
    if !advanced {
        overline(ui, tr("Quick Effects"));
        return false;
    }
    let id = ui.id().with("lighting-effect-view");
    let mut mode = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
    if let Some(next) = lighting_effect_mode(ui, mode) {
        mode = next;
        ui.data_mut(|d| d.insert_temp(id, mode));
    }
    mode == 1
}

fn wired_tkl_hint() -> String {
    trf!(
        "Close other RGB apps. On USB, press Fn + Ctrl + 2 for {0}, then choose {1}. Fn + F12 raises brightness.",
        tr("Static"),
        tr("Read controls")
    )
}

pub(super) fn combined(pid: u16, g: &Group, has_zones: bool) -> bool {
    match g.name {
        "Effects" => has_zones || g.fields.iter().any(|f| f.label == "Quick Effect"),
        "Brightness" if !crate::catalog::scenes::frame_effects_only(pid) => {
            has_zones
                || g.fields
                    .iter()
                    .any(|f| matches!(f.label.as_str(), "Brightness" | "Global Brightness"))
        }
        _ => false,
    }
}

pub(super) fn setup(ui: &mut Ui, pid: u16) {
    if pid == 0x1013 {
        caption(
            ui,
            trf!(
                "Studio needs PC mode, a lit strip and the built-in {0} effect. Stop playback to return to that effect.",
                tr("Spectrum Cycling")
            ),
        );
    } else if crate::catalog::scenes::frame_effects_only(pid) {
        caption(
            ui,
            trf!(
                "For Studio, connect by USB, turn on lighting and select the built-in {0} effect. Stop playback to restore that effect.",
                tr("Spectrum Cycling")
            ),
        );
    }
}

impl SavedLighting {
    pub(super) fn include(&mut self, values: &Preferences) {
        self.brightness |= values.contains_key(&brightness("Brightness"))
            || values.contains_key(&brightness("Enabled"));
        self.effects |= values.contains_key(&effects("Quick Effect"));
    }
    fn any(self) -> bool {
        self.brightness || self.effects
    }
}
fn requested_level<'a>(get: impl Fn(&str) -> Option<&'a Preference>) -> Option<u8> {
    if get(&brightness("Enabled")) == Some(&Preference::Toggle(false)) {
        return Some(0);
    }
    match get(&brightness("Brightness")) {
        Some(Preference::Number(n @ 0..=100)) => Some(((*n * 255 + 50) / 100) as u8),
        _ => None,
    }
}
fn percent(raw: u8) -> u8 {
    ((u16::from(raw) * 100 + 127) / 255) as u8
}

struct Live {
    keyboard_level: bool,
    directions: &'static [u8],
    levels: Vec<(&'static str, u8)>,
    effect: Option<Value>,
    common_mask: Option<u16>,
}
impl Live {
    fn read(pid: u16, rows: &[(Control, Value)]) -> Option<Self> {
        let zones = Zone::read(pid, rows).ok()?;
        // A missing keyboard level blocks just brightness, not effects.
        let levels = Zone::levels(pid, rows, &zones).unwrap_or_default();
        let keyboard_level = matches!(levels.as_slice(), [(Control::Brightness { .. }, _)]);
        let levels = levels
            .into_iter()
            .map(|(control, level)| {
                let label = control
                    .label()
                    .trim_start_matches("Live ")
                    .trim_end_matches(" brightness");
                (label, level)
            })
            .collect();
        let effect = zones.first()?.effect.map(|(_, v)| v).filter(|v| {
            !matches!(v, Value::Effect(8, _))
                && zones
                    .iter()
                    .all(|z| z.effect.is_some_and(|(_, other)| *v == other))
        });
        let common_mask = zones.iter().try_fold(u16::MAX, |flags, z| match z.effect {
            Some((Control::Effect { mask, .. }, _)) => Some(mask & flags),
            _ => None,
        });
        Some(Self {
            directions: presets::quick_field(pid).map_or(&[], |f| f.directions.as_slice()),
            levels,
            keyboard_level,
            effect,
            common_mask,
        })
    }
    fn changed_level(&self, requested: Option<u8>) -> Option<u8> {
        requested.filter(|&v| {
            self.levels
                .iter()
                .any(|&(_, raw)| percent(raw) != percent(v))
        })
    }
}
// Per-zone edits override a unified value until the next deliberate edit to
// that property on this connection. Keep other profiles and transports intact.
pub(super) fn merge_edits(
    p: &Product,
    profiles: &mut crate::product::Profiles,
    edits: &Preferences,
) {
    let prefs = profiles
        .preferences
        .entry(profiles.selected.clone())
        .or_default();
    prefs.extend(edits.clone());
    if !crate::catalog::scenes::candidate(p.pid) {
        return;
    }
    let Some(saved) = profiles
        .settings
        .get_mut(&profiles.selected)
        .and_then(|s| s.get_mut(&p.pid))
    else {
        return;
    };
    let linked = |level| presets::together(p.model, level, |k| prefs.get(k));
    let level = linked(true)
        && (edits.contains_key(&brightness("Brightness"))
            || edits.contains_key(&brightness("Enabled")));
    let effect = linked(false)
        && presets::FIELDS
            .iter()
            .any(|k| edits.contains_key(&effects(k)))
        && (battery_effect(p.pid, prefs.get(&effects("Quick Effect")))
            || presets::from_preferences(|k| prefs.get(&effects(k))).is_ok_and(|e| e.is_some()));
    if !level && !effect {
        return;
    }
    saved.retain(|k, _| {
        !(level && zone_override(p, k, true) || effect && zone_override(p, k, false))
    });
}

fn zone_override(p: &Product, key: &str, level: bool) -> bool {
    key.strip_prefix(if level { "zone-" } else { "effect-" })
        .is_some_and(|zone| zone.parse::<u8>().is_ok())
        || level
            && p.controls.iter().any(|c| {
                matches!(c, Control::Brightness { extended: true, .. }) && c.label() == key
            })
}

impl Form {
    fn has_effect_draft(&self) -> bool {
        self.draft
            .keys()
            .any(|k| k.starts_with("Lighting\u{1f}Effects\u{1f}"))
    }

    fn linked(&self, model: u16, level: bool) -> bool {
        presets::together(model, level, |k| self.get(k))
    }
    // A hardware read changes this frame's view only.
    fn show_device(&mut self, live: &Live, mut keep: SavedLighting) {
        keep.include(&self.draft);
        self.mixed_levels.clear();
        if !keep.brightness && !live.levels.is_empty() {
            let first = percent(live.levels[0].1);
            if live.levels.iter().all(|&(_, v)| percent(v) == first) {
                self.saved
                    .insert(brightness("Enabled"), Preference::Toggle(first > 0));
                // Preserve the last enabled percentage while the device is off.
                if first != 0
                    || !matches!(
                        self.get(&brightness("Brightness")),
                        Some(Preference::Number(1..=100))
                    )
                {
                    self.saved
                        .insert(brightness("Brightness"), Preference::Number(first.into()));
                }
            } else {
                self.saved.remove(&brightness("Brightness"));
                self.saved.remove(&brightness("Enabled"));
                self.mixed_levels = live.levels.iter().map(|&(k, v)| (k, percent(v))).collect();
            }
        }
        if !keep.effects {
            for name in presets::FIELDS {
                self.saved.remove(&effects(name));
            }
            if let Some(value) = live.effect {
                presets::show_effect(value, live.directions, |name, pref| {
                    self.saved.insert(effects(name), pref);
                });
            }
        }
    }
    fn live_level(&self) -> Option<u8> {
        requested_level(|key| self.get(key))
    }
    fn preset(&self) -> anyhow::Result<Option<Value>> {
        presets::from_preferences(|name| self.get(&effects(name)))
    }
    pub(super) fn level_fields(&mut self, ui: &mut Ui) {
        let mixed =
            !self.mixed_levels.is_empty() && !self.draft.contains_key(&brightness("Brightness"));
        let mut enabled = if mixed {
            self.mixed_levels.iter().any(|&(_, n)| n != 0)
        } else {
            self.get(&brightness("Enabled")) != Some(&Preference::Toggle(false))
        };
        let stored = match self.get(&brightness("Brightness")) {
            Some(Preference::Number(n @ 0..=100)) => Some(*n),
            _ => None,
        };
        let mut value = if mixed {
            let count = self.mixed_levels.len() as i32;
            (self
                .mixed_levels
                .iter()
                .map(|&(_, n)| i32::from(n))
                .sum::<i32>()
                + count / 2)
                / count
        } else {
            stored.unwrap_or(33)
        };
        let (toggled, changed) = brightness_fields(ui, &mut enabled, &mut value, Some(33));
        if changed
            || toggled
            || (!mixed
                && stored.is_none()
                && enabled
                && command(ui, tr("Use 33% default")).clicked())
        {
            self.draft
                .insert(brightness("Brightness"), Preference::Number(value));
            self.draft
                .insert(brightness("Enabled"), Preference::Toggle(enabled));
            self.mixed_levels.clear();
        }
        if mixed {
            caption(
                ui,
                tr(
                    "Brightness differs by zone. Choose a level for all zones or edit them individually.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                for &(label, value) in &self.mixed_levels {
                    if command(ui, trf!("Use {0} · {1}%", tr(label), value)).clicked() {
                        self.draft
                            .insert(brightness("Brightness"), Preference::Number(value.into()));
                        self.draft
                            .insert(brightness("Enabled"), Preference::Toggle(value != 0));
                    }
                }
            });
        } else if stored.is_none() && enabled {
            caption(
                ui,
                tr("Brightness stays unchanged until you choose a level."),
            );
        }
    }
    pub(super) fn effect_fields(
        &mut self,
        ui: &mut Ui,
        section: &str,
        g: &Group,
        mask: Option<u16>,
    ) {
        let field = g.fields.iter().copied().find(|f| f.label == "Quick Effect");
        let get_key = |label: &str| key(section, g.name, label);
        let mut editor = Editor::read(|name| self.get(&get_key(name)));
        if editor.show(ui, field, mask, false) {
            for (k, v) in editor.0 {
                self.draft.insert(get_key(k), v);
            }
        }
    }
}
impl App {
    // A gesture writes preferences, a separate Preview button may submit
    // a draft. Use the persisted profile, respecting explicit zone overrides.
    fn saved_lighting(&self, pid: u16, level: bool) -> Option<Value> {
        let product = PRODUCTS.get(&pid)?;
        let set = self.library.products.get(&product.model)?;
        let prefs = set.preferences.get(&set.selected)?;
        if !presets::together(product.model, level, |k| prefs.get(k))
            || set
                .settings
                .get(&set.selected)
                .and_then(|m| m.get(&pid))
                .is_some_and(|values| values.keys().any(|k| zone_override(product, k, level)))
        {
            return None;
        }
        if level {
            requested_level(|k| prefs.get(k)).map(Value::Brightness)
        } else {
            presets::from_preferences(|k| prefs.get(&effects(k)))
                .ok()
                .flatten()
        }
    }
    pub(in crate::ui) fn saved_quick_lighting(&self, plan: &Plan) -> bool {
        if plan.fixed_brightness_only() {
            return PRODUCTS
                .get(&plan.pid)
                .and_then(|p| self.library.products.get(&p.model))
                .and_then(|set| set.settings.get(&set.selected))
                .and_then(|values| values.get(&plan.pid))
                .is_some_and(|values| {
                    plan.live_edits().iter().all(|edit| {
                        values.get(&crate::catalog::saved::setting_key(edit.control))
                            == Some(&edit.next)
                    })
                });
        }
        let level = match self.saved_lighting(plan.pid, true) {
            Some(Value::Brightness(raw)) => Some(raw),
            _ => None,
        };
        plan.matches_preferences(level, self.saved_lighting(plan.pid, false))
    }
    fn saved_static(&self, pid: u16) -> Option<[u8; 3]> {
        match self.saved_lighting(pid, false) {
            Some(Value::Effect(1, color)) => Some(color),
            _ => None,
        }
    }
    pub(in crate::ui) fn static_color_request(&self, pid: u16) -> Option<StaticColor> {
        if self.hardware.lighting_paused(pid)
            || !self.product.opened(pid)
            || self.catalog_preview(pid)
        {
            return None;
        }
        let color = self.saved_static(pid)?;
        let live = Live::read(pid, &self.live_rows(pid))?;
        if !StaticColor::accepts_live(color, live.effect?)
            || live.common_mask.is_none_or(|m| m & 2 == 0)
        {
            return None;
        }
        let slot = if StaticColor::capacity(pid)? == 1 {
            crate::model::Slot::named(1, "Default")
        } else {
            let current = self.active_catalog_slot(pid)?;
            self.switching
                .identities
                .get(&pid)
                .filter(|key| key.id == current)?
                .clone()
        };
        let profile = self
            .library
            .products
            .get(&PRODUCTS[&pid].model)?
            .selected
            .clone();
        Some(StaticColor {
            pid,
            slot,
            profile,
            color,
        })
    }
    pub(in crate::ui) fn review_keyboard_color(&mut self, change: crate::catalog::Change) {
        let actual = self.live_rows(change.pid);
        match Plan::keyboard_color(change, &actual) {
            Ok(plan) => self.confirmation = Some(Job::QuickLighting(plan)),
            Err(e) => self.hardware.message = e.to_string(),
        }
    }

    fn live_rows(&self, pid: u16) -> Vec<(Control, Value)> {
        if self.hardware.selected != Some(pid)
            || !self.hardware.allows_lighting(pid)
            || self.hardware.pending_read(pid)
        {
            return Vec::new();
        }
        let incomplete =
            self.hardware.display_rows().iter().any(|(c, v, _)| {
                matches!(c, Control::Zone { .. } | Control::Chroma(_)) && v.is_err()
            });
        let standalone = static_frame::supported(pid)
            || (matrix::supported(pid)
                && !self
                    .hardware
                    .display_rows()
                    .iter()
                    .any(|(c, _, _)| matches!(c, Control::Effect { mask, .. } if *mask != 0)));
        self.hardware
            .display_rows()
            .iter()
            // A partial discovery must never enable a subset of a linked
            // zone edit. The separate matrix endpoint needs no Chroma data.
            .filter(|(c, _, _)| !incomplete || (standalone && *c == Control::BladeBrightness))
            .filter_map(|(c, v, _)| v.as_ref().ok().map(|v| (*c, *v)))
            .collect()
    }
    /// One authoritative list for the master, its preview buffers and
    /// Individual zone controls. Native single-backlight adapters are
    /// resolved by the same engine helper used to construct the write plan.
    pub(super) fn live_brightness_controls(&self, pid: u16) -> Option<Vec<Control>> {
        if self.catalog_preview(pid) {
            return None;
        }
        let actual = self.live_rows(pid);
        if crate::catalog::strips::spec(pid).is_some()
            && !hardware::complete_argb_live_brightness(pid, self.hardware.display_rows())
        {
            return None;
        }
        let zones = Zone::read(pid, &actual).ok()?;
        let levels = Zone::levels(pid, &actual, &zones).ok()?;
        (!levels.is_empty()).then(|| levels.into_iter().map(|(c, _)| c).collect())
    }

    /// Allow local editing only on a connection with a supported shared
    /// lighting path. An active device also needs verified live levels.
    pub(super) fn shared_brightness_available(&self, pid: u16) -> bool {
        crate::catalog::scenes::candidate(pid)
            && (self.catalog_preview(pid)
                || !self.hardware.connected.contains(&pid)
                || self.live_brightness_controls(pid).is_some())
    }

    fn effect_read_problem(&self, ui: &mut Ui, p: &Product, partial: bool, software: bool) {
        if !software {
            caption(
                ui,
                if partial {
                    tr(
                        "Some effects could not be read. Shared colors stay local. Use Individual zone controls for the available zones.",
                    )
                } else {
                    tr("Color changes stay in this profile until the device confirms its effects.")
                },
            );
        }
        // Show the failed phase in Quick Effects, even if a different
        // unavailable control owns this page's Read controls action.
        let Some((control, Err(reason), _)) = self
            .hardware
            .display_rows()
            .iter()
            .find(|(c, r, _)| matches!(c, Control::Effect { .. }) && r.is_err())
        else {
            return;
        };
        let label = p
            .diagnostic_label(*control)
            .unwrap_or_else(|| control.label());
        caption(ui, format!("{} · {}", tr(label), notice(reason)));
        // Both USB TKL manuals document the built-in Static shortcut.
        // This does not authorize a write, infer an effect list, or use
        // cable settings for the receiver or Bluetooth variants.
        if matches!(p.pid, 0x02d7 | 0x02d4)
            && matches!(
                control,
                Control::Effect {
                    tx: 0x1f,
                    zone: 5,
                    ..
                }
            )
            && !software
            && !partial
        {
            caption(ui, wired_tkl_hint());
        }
    }
    pub(super) fn edit_fixed_leds(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        let key = effects("Quick Effect");
        let local = self.catalog_preview(p.pid) || !self.hardware.connected.contains(&p.pid);
        let actual = self.live_rows(p.pid);
        let mut selected = None;
        let mut available = local;
        let ready = self.pending.is_none() && self.confirmation.is_none();
        ui.horizontal_wrapped(|ui| {
            for name in ["Static", "Breathing"] {
                let plan = Plan::fixed(p.pid, &actual, name).ok();
                available |= plan.is_some();
                let active = if local {
                    matches!(form.get(&key), Some(Preference::Choice(saved)) if saved == name)
                } else {
                    plan.as_ref()
                        .is_some_and(|plan| plan.live_edits().iter().all(|c| c.previous == c.next))
                };
                ui.add_enabled_ui(ready && (local || plan.is_some()), |ui| {
                    if ui.selectable_label(active, tr(name)).clicked() {
                        selected = Some((name, plan.filter(|_| !local && !active)));
                    }
                });
            }
        });
        if !available {
            let problem = self
                .hardware
                .display_rows()
                .iter()
                .find_map(|row| match row {
                    (Control::Effect { .. }, Err(error), _) => Some(error.as_str()),
                    _ => None,
                });
            caption(ui, notice(problem.unwrap_or("Read controls first")));
        }
        if let Some((name, plan)) = selected {
            form.set(key.clone(), Preference::Choice(name.into()));
            if self.save_completed_preferences(p, form, &[key])
                && let Some(plan) = plan
            {
                self.send(Job::QuickLighting(plan));
            }
        }
    }

    fn linked_frame_panel(&self, p: &Product) -> Option<crate::catalog::scenes::Panel> {
        self.prepared_panel(p.model).filter(|panel| {
            panel.pid == p.pid
                && panel.frame_check().is_ok()
                && !crate::studio::quick::handles(p.pid)
                && !self.catalog_preview(p.pid)
        })
    }

    pub(super) fn linked_frame_program(
        &self,
        p: &Product,
        form: &Form,
    ) -> Option<crate::studio::Program> {
        if form.keyboard_effect.is_some() || !form.linked(p.model, false) {
            return None;
        }
        let actual = self.live_rows(p.pid);
        let live = Live::read(p.pid, &actual);
        let mask =
            matrix::mask(p.pid, &actual).or_else(|| live.as_ref().and_then(|l| l.common_mask));
        if form.preset().ok().flatten().is_some_and(|v| {
            (matches!(v, Value::Effect(1, _)) && static_frame::available(p.pid, &actual))
                || mask.is_some_and(|m| {
                    presets::supported_on(p.pid, m, v, live.as_ref().and_then(|l| l.effect))
                })
                || (presets::supported(1 << 4, v)
                    && crate::catalog::quick_lighting::global_wave_available(
                        p.pid,
                        self.hardware.radios.get(&p.pid).copied(),
                        &actual,
                    ))
        }) {
            return None;
        }
        self.linked_frame_panel(p)?
            .quick_frame(|k| form.get(&effects(k)))
    }

    fn frame_quick_controls(&mut self, ui: &mut Ui, p: &Product, form: &Form, restart: bool) {
        let target = Output::Product(p.model);
        let started = self.quick_port_playing(target, p.pid);
        let program = self.linked_frame_program(p, form);
        if program.is_none() && !started {
            return;
        }
        let ready = self.scene_ready()
            && self.can_play_target(target)
            && !self.catalog_preview(p.pid)
            && !form.has_effect_draft();

        if started {
            self.studio.live_regions(ui, target);
            self.frame_rate_label(ui, p.pid, false);
        }
        let mut stop = false;
        let mut play = false;
        ui.push_id(
            (
                "frame-quick",
                p.pid,
                self.scene_scope(target),
                self.studio.playback_scope(),
            ),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    if started {
                        stop = primary(ui, tr("Stop live effect"), self.scene_ready());
                    }
                    if program.is_some() {
                        play = if started {
                            ui.add_enabled(ready, Button::new(tr("Restart effect")))
                                .clicked()
                        } else {
                            primary(ui, tr("Play effect"), ready && !self.playing_on(target))
                        };
                    }
                });
            },
        );
        if stop {
            self.forget_frame_quick_startup(target);
            self.stop_playing_on(target);
        } else if let Some(program) = program {
            if play && started {
                self.restart_quick_lighting(target, p.pid, program);
            } else if play || (restart && ready && (started || !self.playing_on(target))) {
                self.run_port_lighting(target, program);
            }
        }
    }

    pub(super) fn edit_port_brightness_link(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        g: &Group,
        form: &mut Form,
    ) {
        // Only the link preference belongs here. The old model-level
        // Port Brightness value has no native port target; keep it in saved
        // profiles for compatibility, but use the verified zone editors.
        let Some(field) = g
            .fields
            .iter()
            .copied()
            .find(|f| f.label == "Adjust All Ports")
        else {
            return;
        };
        self.local_gesture(ui, p, form, |ui, form| {
            let k = key("Lighting", g.name, &field.label);
            ui.push_id(&k, |ui| {
                if let Some(value) = edit(ui, field, form.get(&k), false) {
                    form.set(k.clone(), value);
                }
            });
        });
    }

    pub(super) fn edit_quick_lighting(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        g: &Group,
        form: &mut Form,
    ) {
        let level = g.name == "Brightness";
        if level
            && self.hardware.connected.contains(&p.pid)
            && !self.catalog_preview(p.pid)
            && p.controls
                .iter()
                .any(|c| matches!(c, Control::Zone { .. } | Control::Chroma(_)))
            && !self.brightness_zones_ready(p.pid)
        {
            ui.add_enabled_ui(false, |ui| form.level_fields(ui));
            return;
        }
        let actual = self.live_rows(p.pid);
        let live = Live::read(p.pid, &actual);
        let preview = self.catalog_preview(p.pid);
        if !level && !preview && p.pid == dock::CHROMA {
            self.chroma_mouse_level(ui);
        }
        let frame = !level && static_frame::available(p.pid, &actual);
        let standard = if level {
            None
        } else {
            matrix::mask(p.pid, &actual)
        };
        if level && !preview && live.as_ref().is_some_and(|state| state.levels.is_empty()) {
            ui.add_enabled_ui(false, |ui| form.level_fields(ui));
            caption(ui, tr("Read the live brightness levels first"));
            return;
        }
        let can_write = (live.is_some() || frame || standard.is_some()) && !preview;
        let extras = g
            .fields
            .iter()
            .copied()
            .filter(|f| {
                if level {
                    !(matches!(
                        f.label.as_str(),
                        "Enabled" | "Brightness" | "Global Brightness"
                    ) || p.controls.contains(&Control::Ports)
                        && matches!(f.label.as_str(), "Adjust All Ports" | "Port Brightness"))
                } else {
                    f.label != "Quick Effect"
                }
            })
            .collect::<Vec<_>>();
        if !extras.is_empty() {
            // The local master below must see the final pointer position
            // before its release can be consumed by a sibling field.
            ui.push_id("lighting-extras", |ui| {
                self.local_gesture(ui, p, form, |ui, form| {
                    for f in &extras {
                        let k = key("Lighting", g.name, &f.label);
                        ui.push_id(&k, |ui| {
                            if let Some(v) = edit(ui, f, form.get(&k), false) {
                                form.set(k.clone(), v);
                            }
                        });
                    }
                });
            });
        }
        if frame
            && can_write
            && static_frame::edition_candidate(p.pid)
            && let Some(unit) = self.hardware.arrival(p.pid)
        {
            self.studio.wanted = Some((p.pid, unit));
            if let Some(panel) = self.prepared_panel(p.model)
                && let Some(plan) = Plan::edition_orange(p.pid, &actual, &panel)
            {
                let ready = self.pending.is_none() && self.confirmation.is_none();
                if ui
                    .add_enabled(
                        ready,
                        Button::new(tr("Lamborghini Edition · Orange keyboard…")),
                    )
                    .clicked()
                {
                    self.confirmation = Some(Job::QuickLighting(plan));
                }
                caption(
                    ui,
                    tr("Approximate static color for the keyboard only. The lid stays unchanged."),
                );
            }
        }
        let together = form.linked(p.model, level);
        if !together && can_write {
            if level {
                ui.add_enabled_ui(false, |ui| form.level_fields(ui));
            }
            caption(
                ui,
                tr(
                    "Use the individual controls below, or link them to make one change across all zones.",
                ),
            );
            return;
        }
        let mut mask = standard.or_else(|| live.as_ref().and_then(|state| state.common_mask));
        let receiver = self.hardware.radios.get(&p.pid).copied();
        let global_wave = !level
            && crate::catalog::quick_lighting::global_wave_available(p.pid, receiver, &actual);
        if global_wave {
            mask = mask.map(|m| m | (1 << 4));
        }
        let panel = (!level && together)
            .then(|| self.linked_frame_panel(p))
            .flatten();
        let software_frame = panel.is_some();
        if !level
            && together
            && !preview
            && !software_frame
            && (can_write || crate::catalog::scenes::frame_effects_only(p.pid))
            && let Some(unit) = self.hardware.arrival(p.pid)
            && crate::catalog::scenes::candidate(p.pid)
            && crate::studio::layout::variants(p.model).any(|(_, layout)| layout.frames)
        {
            self.studio.wanted = Some((p.pid, unit));
            if !self.hardware.pending_read(p.pid)
                && !form.preset().ok().flatten().is_some_and(|v| {
                    mask.is_some_and(|m| {
                        presets::supported_on(p.pid, m, v, live.as_ref().and_then(|l| l.effect))
                    })
                })
                && form.get(&effects("Quick Effect")).is_some()
            {
                self.show_panel_error(ui, p.pid);
            }
        }
        if frame && can_write {
            mask = Some(mask.unwrap_or_default() | 2);
            caption(
                ui,
                tr(
                    "Static sets the entire keyboard until sleep or reconnect. The keyboard cannot report this color back.",
                ),
            );
        }
        if !level && can_write {
            if mask.is_none() {
                let any = actual
                    .iter()
                    .any(|(c, _)| matches!(c, Control::Effect { .. }));
                self.effect_read_problem(ui, p, any, software_frame);
            } else if mask.is_some_and(|m| m & 2 == 0) {
                caption(
                    ui,
                    tr(
                        "Static color is unavailable on at least one zone. Check Individual zone controls.",
                    ),
                );
            }
            if live
                .as_ref()
                .is_some_and(|state| state.levels.iter().any(|(_, v)| *v == 0))
            {
                caption(
                    ui,
                    tr("A zone has zero brightness. Changing its color will leave it off."),
                );
            }
        }
        let show = |ui: &mut Ui, form: &mut Form| {
            if level {
                form.level_fields(ui);
                // Keep the slider in place while a pending read hides live details.
                if !preview && live.as_ref().is_some_and(|state| state.keyboard_level) {
                    caption(
                        ui,
                        tr("Brightness changes apply to the keyboard’s active profile."),
                    );
                }
            } else {
                let was_wave =
                    form.get(&effects("Quick Effect")) == Some(&Preference::Choice("Wave".into()));
                if software_frame {
                    let field = g.fields.iter().copied().find(|f| f.label == "Quick Effect");
                    let mut ed = Editor::read(|k| form.get(&effects(k)));
                    for k in crate::studio::quick::FRAME_FIELDS {
                        if let Some(v) = form.get(&effects(k)) {
                            ed.0.insert(k, v.clone());
                        }
                    }
                    let prior = ed.clone();
                    ed.show_frame(ui, field, mask, p.pid, live.as_ref().and_then(|l| l.effect));
                    if ed != prior {
                        for (k, v) in ed.0 {
                            form.set(effects(k), v);
                        }
                    }
                } else {
                    form.effect_fields(ui, "Lighting", g, mask);
                }
                if global_wave
                    && !was_wave
                    && form.get(&effects("Quick Effect"))
                        == Some(&Preference::Choice("Wave".into()))
                    && matches!(
                        form.get(&effects("Wave Rate")),
                        None | Some(Preference::Number(33))
                    )
                {
                    // Use the captured/native driver's default speed for a
                    // newly selected global Wave; later explicit edits stay.
                    form.set(effects("Wave Rate"), Preference::Number(40));
                }
                if battery_effect(p.pid, form.get(&effects("Quick Effect"))) {
                    crate::ui::style::FeatureDisclosure::software_with_origin(true, false).show(ui);
                    return;
                }
                if panel
                    .as_ref()
                    .is_some_and(|panel| panel.quick_frame(|k| form.get(&effects(k))).is_some())
                {
                    return;
                }
                match form.preset() {
                    Ok(Some(v))
                        if can_write
                            && !mask.is_some_and(|m| {
                                presets::supported_on(
                                    p.pid,
                                    m,
                                    v,
                                    live.as_ref().and_then(|l| l.effect),
                                )
                            }) =>
                    {
                        caption(
                            ui,
                            tr(
                                "Saved locally. This effect is unavailable on one or more live zones.",
                            ),
                        )
                    }
                    Err(e) => caption(ui, notice(e.to_string())),
                    _ => {}
                }
            }
        };
        if !can_write || !together || (!level && mask.is_none()) {
            self.local_gesture(ui, p, form, show);
            if !level && together {
                self.frame_quick_controls(ui, p, form, false);
            }
            return;
        }
        let ready = self.pending.is_none() && self.confirmation.is_none();
        let profile = self.library.products.get(&p.model).map(|set| &set.selected);
        let id = ui.id().with(("zones", p.pid, profile, level));
        // Two zones can have the same label. Keep each selector and raw
        // value even when the display combines them into a single summary.
        let source: Vec<_> = actual
            .iter()
            .copied()
            .filter(|(c, _)| c.device_lighting())
            .collect();
        let completed = ui
            .push_id((p.pid, profile), |ui| {
                ui.add_enabled_ui(ready, |ui| form.draft_gesture(ui, id, source, show))
                    .inner
            })
            .inner;
        if completed.is_none() {
            if !level {
                self.frame_quick_controls(ui, p, form, false);
            }
            return;
        }
        let keys = if level {
            vec![brightness("Enabled"), brightness("Brightness")]
        } else {
            presets::FIELDS
                .into_iter()
                .chain(crate::studio::quick::FRAME_FIELDS)
                .map(effects)
                .collect()
        };
        let changed = form.completed(&keys);
        if changed.is_empty() || !self.save_completed_preferences(p, form, &keys) {
            if !level {
                self.frame_quick_controls(ui, p, form, false);
            }
            return;
        }
        // Never leak a drag into independent controls. Synchronize only
        // once the linked gesture is complete and its settings are saved.
        if level
            && let Some(raw) = form.live_level()
            && let Some(controls) = self.live_brightness_controls(p.pid)
        {
            for control in controls {
                if let Some((_, Ok(_), edit)) = self
                    .hardware
                    .readings
                    .iter_mut()
                    .find(|(c, _, _)| *c == control)
                {
                    *edit = Some(Value::Brightness(raw));
                }
            }
        }
        self.product.saved_lighting.include(&changed);
        if !level
            && self.linked_frame_program(p, form).is_some()
            && !form.preset().ok().flatten().is_some_and(|v| {
                mask.is_some_and(|m| {
                    presets::supported_on(p.pid, m, v, live.as_ref().and_then(|l| l.effect))
                })
            })
        {
            self.frame_quick_controls(ui, p, form, true);
            return;
        }
        if battery_effect(p.pid, form.get(&effects("Quick Effect")))
            && (!level || self.playing_dock_battery(p.pid))
        {
            self.dock_effect(
                ui,
                p.pid,
                if level { form.live_level() } else { None },
                true,
            );
            return;
        }
        if !level
            && !form.preset().ok().flatten().is_some_and(|v| {
                (frame && matches!(v, Value::Effect(1, _)))
                    || mask.is_some_and(|m| {
                        presets::supported_on(p.pid, m, v, live.as_ref().and_then(|l| l.effect))
                    })
            })
        {
            self.frame_quick_controls(ui, p, form, false);
            return;
        }
        if !level {
            self.forget_frame_quick_startup(Output::Product(p.model));
        }
        let (raw, effect) = if level {
            (
                live.as_ref()
                    .and_then(|v| v.changed_level(form.live_level())),
                None,
            )
        } else {
            (
                None,
                form.preset().ok().flatten().filter(|v| {
                    (frame && matches!(v, Value::Effect(1, _)))
                        || Some(*v) != live.as_ref().and_then(|l| l.effect)
                }),
            )
        };
        if raw.is_none() && effect.is_none() {
            if !level
                && (self.playing_dock_battery(p.pid)
                    || self.quick_port_playing(Output::Product(p.model), p.pid))
                && form.preset().is_ok_and(|v| v.is_some())
            {
                self.stop_playing_on(Output::Product(p.model));
            }
            return;
        }
        match Plan::build_with_receiver(p.pid, receiver, &actual, raw, effect) {
            Ok(plan) if plan.external() => self.confirmation = Some(Job::QuickLighting(plan)),
            Ok(plan) => self.send(Job::QuickLighting(plan)),
            Err(e) => self.hardware.message = e.to_string(),
        }
    }
    fn chroma_mouse_level(&self, ui: &mut Ui) {
        let pid = match dock::chroma_source(&self.hardware.arrivals, &self.hardware.units) {
            dock::ChromaSource::Mouse(pid, _) => pid,
            dock::ChromaSource::Ambiguous => {
                caption(
                    ui,
                    tr("Multiple compatible mice detected. Battery source unknown."),
                );
                return;
            }
            dock::ChromaSource::None => return,
        };
        let name = PRODUCTS[&pid].name;
        let Some(((level, charge), age)) = self
            .hardware
            .catalog_charge(pid)
            .zip(self.hardware.battery_age(pid))
        else {
            caption(
                ui,
                format!("{name} · {}", tr("Battery temporarily unavailable")),
            );
            return;
        };
        let value = match charge {
            crate::catalog::Charge::Known(false) => format!("{level}% • {}", tr("Not charging")),
            _ => crate::ui::hardware::control_value(Value::Battery(level, charge)),
        };
        let last = if age.as_secs() < 60 {
            trf!("Last read · {0} s ago", age.as_secs())
        } else {
            trf!("Last read · {0} min ago", age.as_secs() / 60)
        };
        caption(ui, format!("{name} · {value} · {last}"));
    }
    fn dock_effect(&mut self, ui: &mut Ui, pid: u16, level: Option<u8>, auto: bool) {
        if self.hardware.lighting_paused(pid) || self.catalog_preview(pid) {
            return;
        }
        let target = Output::Product(pid);
        let ready = self.scene_ready();
        if !auto && self.playing_dock_battery(pid) {
            if primary(ui, tr("Stop live effect"), ready) {
                self.stop_playing_on(target);
            }
            return;
        }
        let Some(program) = self.dock_battery_program(pid, level) else {
            if !auto {
                caption(
                    ui,
                    tr("Connect the device and refresh its lighting controls to start playback."),
                );
            }
            return;
        };
        if !self.hardware.dock_battery_available(pid) {
            if !auto {
                caption(
                    ui,
                    tr("Connect one compatible mouse with a battery reading."),
                );
            }
            return;
        }
        let start = if auto {
            ready
        } else {
            primary(ui, tr("Play effect"), ready)
        };
        if start {
            self.start_dock_battery(pid, program);
        }
    }
    // Hydrate the main cards before drawing them, even though the profile
    // actions now live below the main card grid.
    pub(super) fn prepare_quick_lighting(
        &mut self,
        pid: u16,
        form: &mut Form,
    ) -> Option<SavedLighting> {
        form.keyboard_effect = None;
        let actual = self.live_rows(pid);
        let live = Live::read(pid, &actual)?;
        let product = PRODUCTS.get(&pid)?;
        if self.catalog_preview(pid) {
            return None;
        }
        // Use the existing single-zone editor and its effect-5 receipt.
        // A linked preference or pending draft must never turn into a
        // partial write or clear the saved lid override.
        if !self.hardware.radios.contains_key(&pid)
            && self
                .hardware
                .arrival(pid)
                .is_some_and(|u| u.pid == pid && !u.bluetooth)
            && !form.has_effect_draft()
            && let Some(keyboard) = Zone::separate_keyboard_effect(pid, &actual)
        {
            form.keyboard_effect = Some(keyboard);
            return None;
        }
        let levels = form.linked(product.model, true);
        let effects = !crate::studio::quick::handles(pid) && form.linked(product.model, false);
        let mut available = SavedLighting::default();
        available.include(&form.saved);
        available.brightness &= levels;
        available.effects &= effects;
        let mut edited = SavedLighting::default();
        edited.include(&form.draft);
        let battery_running = self.playing_dock_battery(pid)
            && battery_effect(pid, form.saved.get(&self::effects("Quick Effect")));
        let frame_running = self.quick_port_playing(Output::Product(product.model), pid);
        let individual = self
            .library
            .products
            .get(&product.model)
            .and_then(|set| set.settings.get(&set.selected))
            .and_then(|values| values.get(&pid))
            .is_some_and(|values| values.keys().any(|k| zone_override(product, k, true)));
        let source = &mut self.product.saved_lighting;
        source.brightness &= available.brightness && !individual;
        source.effects = available.effects && (source.effects || battery_running || frame_running);
        form.show_device(
            &live,
            SavedLighting {
                brightness: source.brightness || !levels,
                effects: source.effects || !effects,
            },
        );
        (available.any() && !edited.any()).then_some(available)
    }

    pub(super) fn quick_lighting_controls_visible(
        &self,
        pid: u16,
        form: &Form,
        available: Option<SavedLighting>,
    ) -> bool {
        let actual = self.live_rows(pid);
        let live = Live::read(pid, &actual);
        if live.is_none() {
            return true;
        }
        if self.catalog_preview(pid) {
            return false;
        }
        if self.static_color_request(pid).is_some() {
            return true;
        }
        if available.is_some()
            || actual
                .iter()
                .any(|(c, _)| matches!(c, Control::Zone { .. } | Control::Effect { .. }))
        {
            return true;
        }
        let Some(product) = PRODUCTS.get(&pid) else {
            return false;
        };
        let level = live
            .as_ref()
            .filter(|_| {
                form.linked(product.model, true) && self.live_brightness_controls(pid).is_some()
            })
            .and_then(|v| v.changed_level(form.live_level()));
        let effect = if !crate::studio::quick::handles(pid) && form.linked(product.model, false) {
            form.preset()
        } else {
            Ok(None)
        };
        let frame = matches!(effect, Ok(Some(Value::Effect(1, _))))
            && static_frame::available(pid, &actual);
        let effect =
            effect.map(|e| e.filter(|&v| frame || live.as_ref().and_then(|l| l.effect) != Some(v)));
        self.pending.is_none()
            && self.confirmation.is_none()
            && (level.is_some() || !matches!(effect, Ok(None)))
    }

    pub(super) fn quick_lighting_apply(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        form: &mut Form,
        available: Option<SavedLighting>,
    ) {
        let actual = self.live_rows(pid);
        let live = Live::read(pid, &actual);
        let Some(product) = PRODUCTS.get(&pid) else {
            return;
        };
        let levels = form.keyboard_effect.is_none() && form.linked(product.model, true);
        let linked_effects = form.keyboard_effect.is_none()
            && !crate::studio::quick::handles(pid)
            && form.linked(product.model, false);
        if live.is_some() && self.catalog_preview(pid) {
            return;
        }
        if let Some(available) = available {
            let source = &mut self.product.saved_lighting;
            let label = if source.any() {
                "Use device lighting"
            } else {
                "Load saved lighting"
            };
            let mut clicked = false;
            ui.menu_button(tr("Lighting profile"), |ui| {
                clicked = command(ui, tr(label)).clicked();
            });
            if clicked {
                *source = if source.any() {
                    SavedLighting::default()
                } else {
                    available
                };
                ui.ctx().request_repaint();
            }
        }
        let level = live
            .as_ref()
            .filter(|_| levels && self.live_brightness_controls(pid).is_some())
            .and_then(|v| v.changed_level(form.live_level()));
        let battery = linked_effects && battery_effect(pid, form.get(&effects("Quick Effect")));
        if battery {
            self.dock_effect(ui, pid, None, false);
        }
        let software = self.linked_frame_program(product, form).is_some()
            || self.quick_port_playing(Output::Product(product.model), pid);
        let effect = if linked_effects && !battery && !software {
            form.preset()
        } else {
            Ok(None)
        };
        let standard = matches!(effect, Ok(Some(_))) && matrix::mask(pid, &actual).is_some();
        let frame = standard
            || (matches!(effect, Ok(Some(Value::Effect(1, _))))
                && static_frame::available(pid, &actual));
        let mut effect =
            effect.map(|e| e.filter(|&v| frame || live.as_ref().and_then(|l| l.effect) != Some(v)));
        let ready =
            !self.catalog_preview(pid) && self.pending.is_none() && self.confirmation.is_none();
        if linked_effects
            && !self.hardware.lighting_paused(pid)
            && !self.catalog_preview(pid)
            && !presets::FIELDS
                .iter()
                .any(|name| form.draft.contains_key(&effects(name)))
            && let Some(color @ [r, g, b]) = self.saved_static(pid)
            && let Some(active) = live.as_ref().and_then(|l| l.effect)
        {
            if matches!(
                active,
                Value::Effect(3, _) | Value::Preset(presets::Preset::Spectrum(_))
            ) {
                caption(
                    ui,
                    trf!(
                        "On device · Spectrum Cycling. Saved in this profile · Static #{0}",
                        format_args!("{r:02X}{g:02X}{b:02X}")
                    ),
                );
                // A read, wake, or profile selection never overwrites another
                // controller's effect. Restore just the color on explicit click.
                let saved = Value::Effect(1, color);
                if let Ok(plan) = Plan::build(pid, &actual, None, Some(saved))
                    && !plan.external()
                {
                    // Keep a brightness preview separate from this action.
                    effect = effect.map(|value| value.filter(|v| *v != saved));
                    if primary(ui, tr("Restore saved static color"), ready) {
                        self.send(Job::QuickLighting(plan));
                        return;
                    }
                }
            }
            if let Some(request) = self.static_color_request(pid)
                && ui
                    .add_enabled(
                        ready,
                        Button::new(trf!(
                            "Review static color for onboard slot {0}…",
                            request.slot.id
                        )),
                    )
                    .clicked()
            {
                self.send(Job::ReviewStaticColor(request));
                return;
            }
        }
        let edit_effect = !matches!(effect, Ok(None));
        if ready
            && (live.is_some() || frame)
            && (level.is_some() || edit_effect)
            && ui.ctx().dragged_id().is_none()
        {
            let plan = effect.and_then(|value| {
                Plan::build_with_receiver(
                    pid,
                    self.hardware.radios.get(&pid).copied(),
                    &actual,
                    level.filter(|_| !frame),
                    value,
                )
            });
            ui.horizontal_wrapped(|ui| {
                match plan {
                    Ok(plan) => {
                        let label = if frame && !standard {
                            "Send keyboard color…"
                        } else {
                            "Write lighting preview"
                        };
                        if primary(ui, tr(label), ready) {
                            self.confirmation = Some(Job::QuickLighting(plan));
                        }
                    }
                    Err(e) => caption(ui, notice(e.to_string())),
                }
                if level.is_some()
                    && edit_effect
                    && let Ok(plan) = Plan::build(pid, &actual, level, None)
                    && ui
                        .add_enabled(ready, Button::new(tr("Brightness only")))
                        .clicked()
                {
                    self.confirmation = Some(Job::QuickLighting(plan));
                }
            });
        }
        let status = actual
            .iter()
            .filter_map(|(c, v)| match c {
                Control::Zone { .. } | Control::Effect { .. } => Some(format!(
                    "{} · {}",
                    tr(c.label()),
                    hardware::control_value(*v)
                )),
                _ => None,
            })
            .collect::<Vec<_>>();
        if live.is_none() {
            caption(
                ui,
                tr("Read lighting controls to check which zones can follow this profile."),
            );
        } else if !status.is_empty() {
            ui.menu_button(tr("Live lighting details"), |ui| {
                for line in &status {
                    caption(ui, line.clone());
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod workflows;

    #[test]
    fn shared_profile_brightness_keeps_stored_level_on_draw() {
        let ctx = Context::default();
        for zero_default in [None, Some(100)] {
            for disabled in [false, true] {
                for level in [0, 47, 100] {
                    let mut light = Light {
                        disabled,
                        level,
                        ..Light::default()
                    };
                    let before = light;
                    crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                        ui.set_width(520.);
                        shared_catalog_card(ui, None, "", |ui| {
                            profile_brightness(ui, &mut light, zero_default);
                        });
                    });
                    assert_eq!(light, before);
                }
            }
        }
    }

    #[test]
    fn legacy_local_brightness_draw_does_not_insert_or_replace_preferences() {
        let ctx = Context::default();
        let panel = panels::for_tab(0x0221, "Lighting")
            .iter()
            .find(|g| g.title == "Brightness")
            .unwrap();
        let group = Group {
            name: "Brightness",
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        };
        assert!(local_brightness(&group));
        let mut form = Form::default();
        for existing in [false, true] {
            if existing {
                form.saved
                    .insert(brightness("Enabled"), Preference::Toggle(false));
                form.saved
                    .insert(brightness("Brightness"), Preference::Number(47));
            }
            let before = form.saved.clone();
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                local_brightness_fields(ui, &mut form);
            });
            assert!(form.draft.is_empty());
            assert_eq!(form.saved, before);
        }
    }

    #[test]
    fn legacy_quick_only_effect_view_does_not_offer_unsupported_advanced_mode() {
        let ctx = Context::default();
        for advanced in [false, true] {
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                assert!(!effect_view(ui, advanced));
            });
            let shown = frame.shapes.iter().any(|s| {
                matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == tr("Advanced Effects"))
            });
            assert_eq!(shown, advanced);
        }
    }

    #[test]
    fn frame_setup_preserves_the_brightness_card_and_localizes_the_effect() {
        use crate::i18n::Language;
        for pid in [0x1013, 0x059f, 0x05ad, 0x05b6, 0x05b9] {
            for card in crate::panels::for_tab(pid, "Lighting") {
                let g = Group {
                    name: &card.title,
                    hardware: None,
                    fields: card.fields.iter().collect(),
                    model_fields: vec![],
                };
                assert_eq!(combined(pid, &g, false), g.name == "Effects");
            }
            let ctx = Context::default();
            ctx.set_pixels_per_point(1.5);
            let before = Language::current();
            for &language in Language::ALL {
                language.activate();
                crate::ui::configure_fonts(&ctx);
                let out = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(265., 272.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(240.);
                        setup(ui, pid);
                    },
                );
                let name = tr("Spectrum Cycling");
                let text = out
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text().contains(name) => Some(t),
                        _ => None,
                    })
                    .unwrap();
                assert!(
                    text.galley.size().x <= 241.,
                    "{language:?} {:?}",
                    text.galley.size()
                );
                if language == Language::Japanese {
                    assert!(text.galley.text().contains("内蔵エフェクト"));
                }
            }
            before.activate();
        }
    }

    fn zones(levels: [u8; 2]) -> Vec<(Control, Value)> {
        [4, 5]
            .into_iter()
            .zip(levels)
            .flat_map(|(zone, raw)| {
                [
                    (Control::Zone { tx: 0x1f, zone }, Value::Brightness(raw)),
                    (
                        Control::Effect {
                            tx: 0x1f,
                            zone,
                            mask: 0x10f,
                        },
                        Value::Effect(1, [12, 34, 56]),
                    ),
                ]
            })
            .collect()
    }

    #[test]
    fn lancehead_shared_brightness_requires_a_supported_transport_and_live_levels() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let receiver = 0x006f;
        let usb = 0x0070;
        assert!(!app.shared_brightness_available(receiver));
        assert!(app.shared_brightness_available(usb));

        // USB may discover live regions. Stored LED readings alone do not
        // establish a linked live write path.
        for pid in [receiver, usb] {
            app.hardware.selected = Some(pid);
            app.hardware.connected = vec![pid];
            app.hardware.readings = vec![(
                Control::Brightness {
                    tx: 0x3f,
                    extended: true,
                    zone: 4,
                },
                Ok(Value::Brightness(128)),
                Some(Value::Brightness(128)),
            )];
            assert!(!app.shared_brightness_available(pid));
        }

        let live = Control::Zone { tx: 0x1f, zone: 4 };
        app.hardware.readings.push((
            live,
            Ok(Value::Brightness(128)),
            Some(Value::Brightness(128)),
        ));
        assert!(app.shared_brightness_available(usb));

        app.hardware.readings.push((
            Control::Zone { tx: 0x1f, zone: 1 },
            Err("Incomplete read".into()),
            None,
        ));
        assert!(!app.shared_brightness_available(usb));
    }

    #[test]
    fn offline_and_inactive_profiles_can_edit_brightness_without_a_live_job() {
        let p = &PRODUCTS[&0xa7];
        assert!(
            p.controls
                .iter()
                .any(|c| matches!(c, Control::Chroma(_) | Control::Zone { .. }))
        );
        for preview in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.open_product(p.pid);
            app.load_error = Some("No library I/O in an offscreen test".into());
            if preview {
                app.hardware.connected.push(p.pid);
                app.hardware.selected = Some(p.pid);
                app.hardware.received(
                    p.pid,
                    Ok(zones([128, 128])
                        .into_iter()
                        .map(|(c, v)| (c, Ok(v)))
                        .collect()),
                );
                app.product.preview = true;
                app.product.edit_locally = true;
                assert!(app.catalog_preview(p.pid));
            }
            // Preload the expected values. Completing the gesture needs no disk write.
            let values = Preferences::from([
                (brightness("Brightness"), Preference::Number(33)),
                (brightness("Enabled"), Preference::Toggle(true)),
            ]);
            merge_edits(p, app.library.products.entry(p.model).or_default(), &values);
            let group = groups(&app, p, "Lighting")
                .into_iter()
                .find(|g| g.name == "Brightness")
                .unwrap();
            let mut form = Form::default();
            let mut render = |events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(390.);
                        app.render_group(ui, p, "Lighting", &group, &mut form, true);
                    },
                )
            };
            let pos = render(vec![])
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr("Use 33% default") => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            for pressed in [true, false] {
                render(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::default(),
                    },
                ]);
            }
            assert_eq!(form.saved, values);
            assert!(app.pending.is_none() && app.confirmation.is_none());
        }
    }

    #[test]
    fn blade_keyboard_color_reviews_only_the_selected_keyboard_and_can_retry_the_same_color() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x029f;
        let color = Value::Effect(1, [5, 91, 213]);
        let keyboard = Control::Effect {
            tx: 31,
            zone: 5,
            mask: 0x10f,
        };
        let lid = Control::Effect {
            tx: 31,
            zone: 4,
            mask: 0x10f,
        };
        let edit = crate::catalog::Change {
            pid,
            control: keyboard,
            previous: color,
            next: color,
        };
        app.open_product(pid);
        app.hardware.connected.push(pid);
        app.hardware.selected = Some(pid);
        app.hardware.received(
            pid,
            Ok(vec![
                (
                    Control::Zone { tx: 31, zone: 5 },
                    Ok(Value::Brightness(120)),
                ),
                (keyboard, Ok(color)),
                (
                    Control::Zone { tx: 31, zone: 4 },
                    Ok(Value::Brightness(120)),
                ),
                (lid, Ok(Value::Effect(1, [0, 255, 0]))),
            ]),
        );
        assert!(static_frame::keyboard_static(pid, keyboard, color));
        assert!(!static_frame::keyboard_static(pid, lid, color));
        assert!(!static_frame::keyboard_static(
            pid,
            keyboard,
            Value::Effect(3, [0; 3])
        ));
        assert!(!static_frame::keyboard_static(0x029e, keyboard, color));
        app.review_keyboard_color(edit);
        let Some(Job::QuickLighting(plan)) = app.confirmation.take() else {
            panic!("expected keyboard color review")
        };
        assert!(plan.confirmation().contains("#055BD5"));
        assert!(!plan.confirmation().contains(lid.label()));
        assert!(plan.live_edits().is_empty() && app.pending.is_none());

        app.hardware.connected.clear();
        app.review_keyboard_color(edit);
        assert!(app.confirmation.is_none() && app.pending.is_none());
    }

    #[test]
    fn elite_slider_toggle_and_preview_share_one_backlight_reading() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0x0228];
        let fixed = Control::Brightness {
            tx: 0x1f,
            extended: true,
            zone: 5,
        };
        let zone = Control::Zone { tx: 0x1f, zone: 5 };
        app.open_product(p.pid);
        app.hardware.connected.push(p.pid);
        app.hardware.selected = Some(p.pid);
        app.hardware.received(
            p.pid,
            Ok(vec![
                (fixed, Ok(Value::Brightness(56))),
                (zone, Ok(Value::Brightness(255))),
            ]),
        );
        let mut form = Form::default();
        app.prepare_quick_lighting(p.pid, &mut form);
        assert_eq!(
            form.get(&brightness("Brightness")),
            Some(&Preference::Number(22))
        );
        let rows = app.live_rows(p.pid);
        let live = Live::read(p.pid, &rows).unwrap();
        assert!(live.keyboard_level);
        assert_eq!(live.changed_level(form.live_level()), None);
        form.set(brightness("Enabled"), Preference::Toggle(false));
        let off = live.changed_level(form.live_level());
        assert_eq!(off, Some(0));
        let plan = Plan::build(p.pid, &rows, off, None).unwrap();
        assert_eq!(plan.live_edits()[0].control, fixed);
        assert_eq!(plan.live_edits()[0].previous, Value::Brightness(56));
        form.set(brightness("Enabled"), Preference::Toggle(true));
        assert_eq!(form.live_level(), Some(56));
        let mut position = None;
        for pending in [false, true, false] {
            app.hardware.reading = pending.then_some(p.pid);
            let group = groups(&app, p, "Lighting")
                .into_iter()
                .find(|g| g.name == "Brightness")
                .unwrap();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(390.);
                app.render_group(ui, p, "Lighting", &group, &mut form, true);
            });
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(labels.contains(&"BRIGHTNESS"), "{labels:?}");
            assert!(!labels.contains(&"Live backlight brightness"));
            let heading = frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == "BRIGHTNESS" => Some(t.pos),
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                *position.get_or_insert(heading),
                heading,
                "pending={pending}"
            );
        }
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn a_stale_or_incomplete_read_cannot_drive_linked_zone_edits() {
        let mut app = App::workspace(&Context::default());
        let pid = 0xa7;
        app.hardware.connected.push(pid);
        app.hardware.selected = Some(pid);
        app.hardware.received(
            pid,
            Ok(zones([128, 128])
                .into_iter()
                .map(|(c, v)| (c, Ok(v)))
                .collect()),
        );
        assert!(Live::read(pid, &app.live_rows(pid)).is_some());
        app.hardware.reading = Some(pid);
        assert!(app.live_rows(pid).is_empty());
        app.hardware.reading = None;
        app.hardware.readings[2].1 = Err("unavailable".into());
        assert!(app.live_rows(pid).is_empty());
        assert!(app.pending.is_none() && app.confirmation.is_none());
    }

    #[test]
    fn standard_matrices_offer_one_reviewed_preset_without_changing_anything_on_open() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        for p in crate::catalog::PRODUCTS
            .values()
            .filter(|p| matrix::supported(p.pid))
        {
            let pid = p.pid;
            app.hardware.connected = vec![];
            app.open_product(pid);
            app.hardware.connected = vec![pid];
            let readings = p
                .controls
                .iter()
                .copied()
                .filter(|c| {
                    matches!(
                        c,
                        Control::Brightness {
                            extended: false,
                            ..
                        } | Control::BladeBrightness
                    )
                })
                .map(|c| (c, Ok(Value::Brightness(90))))
                .collect();
            app.hardware.received(pid, Ok(readings));
            let cards = groups(&app, p, "Lighting");
            let mut matches = cards.iter().filter(|g| g.name == "Effects");
            let group = matches.next().unwrap();
            assert!(matches.next().is_none());
            let before = app.library.clone();
            let mut form = Form {
                saved: Preferences::from([
                    (effects("Quick Effect"), Preference::Choice("Static".into())),
                    (effects("Color"), Preference::Color([10, 20, 30])),
                ]),
                ..Default::default()
            };
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(390.);
                let available = app.prepare_quick_lighting(pid, &mut form);
                app.render_group(ui, p, "Lighting", group, &mut form, true);
                assert!(app.quick_lighting_controls_visible(pid, &form, available));
                app.quick_lighting_apply(ui, pid, &mut form, available);
            });
            assert!(output.shapes.iter().any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==tr("Write lighting preview"))), "{pid:04X}");
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert!(form.draft.is_empty());
            assert_eq!(before, app.library);
        }
    }
    #[test]
    fn deathadder_elite_shows_only_live_effects_after_detection_and_saves_nothing_on_open() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x005c;
        let p = &crate::catalog::PRODUCTS[&pid];
        app.open_product(pid);
        let cards = groups(&app, p, "Lighting");
        let local = cards.iter().find(|g| g.name == "Effects").unwrap();
        assert!(local.hardware.is_none());
        assert!(local.fields.iter().any(|f| f.label == "Quick Effect"));
        app.hardware.connected = vec![pid];
        let rows = [1, 4]
            .into_iter()
            .map(|zone| {
                (
                    Control::Effect {
                        tx: 0x3f,
                        zone,
                        mask: 0x2e,
                    },
                    Ok(Value::Effect(1, [4, 12, 25])),
                )
            })
            .collect();
        app.hardware.received(pid, Ok(rows));
        let cards = groups(&app, p, "Lighting");
        let mut fx = cards.iter().filter(|g| g.name == "Effects");
        let card = fx.next().unwrap();
        assert!(fx.next().is_none());
        assert_eq!(card.hardware, Some("Effects"));
        assert!(card.fields.is_empty());
        let before = app.library.clone();
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(390.);
            app.render_group(ui, p, "Lighting", card, &mut Form::default(), true);
        });
        for name in ["Wheel effect", "Logo effect"] {
            assert!(frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().eq_ignore_ascii_case(name))), "{name}");
        }
        assert!(app.pending.is_none() && app.confirmation.is_none());
        assert_eq!(before, app.library);
    }

    #[test]
    fn fixed_leds_share_one_card_and_never_start_a_write_on_open() {
        let ctx = Context::default();
        for pid in [0x6e, 0x71, 0x98] {
            let mut app = App::workspace(&ctx);
            app.open_product(pid);
            app.hardware.connected = vec![pid];
            let p = &crate::catalog::PRODUCTS[&pid];
            let zones = if pid == 0x98 { vec![4] } else { vec![4, 1] };
            let rows = zones
                .into_iter()
                .map(|zone| {
                    (
                        Control::Effect {
                            tx: 0x3f,
                            zone,
                            mask: 6,
                        },
                        Ok(Value::Effect(1, [255; 3])),
                    )
                })
                .collect();
            app.hardware.received(pid, Ok(rows));
            let cards = groups(&app, p, "Lighting");
            let mut effects = cards.iter().filter(|card| card.name == "Effects");
            let card = effects.next().unwrap();
            assert!(effects.next().is_none());
            let before = app.library.clone();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.render_group(ui, p, "Lighting", card, &mut Form::default(), true);
            });
            for name in ["Breathing", "Static"] {
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text()==name))
                );
            }
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert_eq!(before, app.library);
        }
    }

    #[test]
    fn a_lighting_preview_does_not_claim_a_local_save_for_the_wrong_field_or_a_zone_override() {
        let mut app = App::workspace(&Context::default());
        let pid = 0xaa;
        let rows = zones([127, 127]);
        let color = [12, 34, 56];
        let level = Plan::build(pid, &rows, Some(56), None).unwrap();
        let effect = Value::Effect(1, color);
        let both = Plan::build(pid, &rows, Some(56), Some(effect)).unwrap();
        let set = app.library.products.entry(pid).or_default();
        set.preferences.insert(
            set.selected.clone(),
            Preferences::from([
                (brightness("Brightness"), Preference::Number(22)),
                (effects("Quick Effect"), Preference::Choice("Static".into())),
                (effects("Color"), Preference::Color(color)),
            ]),
        );
        assert!(app.saved_quick_lighting(&level));
        assert!(app.saved_quick_lighting(&both));
        let preview = Plan::build(pid, &rows, Some(200), Some(effect)).unwrap();
        assert!(!app.saved_quick_lighting(&preview));
        let set = app.library.products.get_mut(&pid).unwrap();
        set.settings
            .entry(set.selected.clone())
            .or_default()
            .entry(pid)
            .or_default()
            .insert("effect-4".into(), Value::Effect(3, [0; 3]));
        assert!(!app.saved_quick_lighting(&both));
        assert!(app.saved_quick_lighting(&level));
        let set = app.library.products.get_mut(&pid).unwrap();
        set.preferences
            .get_mut(&set.selected)
            .unwrap()
            .insert(brightness("Enabled"), Preference::Toggle(false));
        assert!(!app.saved_quick_lighting(&level));
        assert!(app.saved_quick_lighting(&Plan::build(pid, &rows, Some(0), None).unwrap()));
    }

    #[test]
    fn returning_to_spectrum_shows_the_saved_static_color_without_applying_it() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xaa;
        app.open_product(pid);
        app.hardware.connected = vec![pid];
        app.switching.observed.insert(pid, 1);
        app.switching
            .identities
            .insert(pid, crate::model::Slot::named(1, "Default"));
        let profiles = app.library.products.entry(pid).or_default();
        let color = [12, 34, 56];
        let saved = Preferences::from([
            (effects("Quick Effect"), Preference::Choice("Static".into())),
            (effects("Color"), Preference::Color(color)),
        ]);
        profiles
            .preferences
            .insert(profiles.selected.clone(), saved.clone());
        let before = app.library.clone();
        for (effect, loaded, review, restore) in [
            (Value::Effect(3, [0; 3]), false, true, true),
            (Value::Effect(3, [0; 3]), true, true, true),
            (Value::Effect(1, color), false, true, false),
            (Value::Effect(1, [0, 0, 0]), false, false, false),
            (Value::Effect(8, [0; 3]), false, false, false),
        ] {
            app.product.saved_lighting.effects = loaded;
            let rows = zones([26, 26])
                .into_iter()
                .map(|(c, v)| {
                    (
                        c,
                        Ok(if matches!(c, Control::Effect { .. }) {
                            effect
                        } else {
                            v
                        }),
                    )
                })
                .collect();
            app.hardware.received(pid, Ok(rows));
            let mut form = Form {
                saved: saved.clone(),
                ..Default::default()
            };
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                let available = app.prepare_quick_lighting(pid, &mut form);
                app.quick_lighting_apply(ui, pid, &mut form, available);
            });
            let has = |text: &str| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(text)))
            };
            assert_eq!(has("Saved in this profile · Static #0C2238"), restore);
            assert_eq!(has("Restore saved static color"), restore);
            assert!(!has("Write lighting preview"));
            assert_eq!(has("Review static color for onboard slot 1"), review);
            assert_eq!(app.static_color_request(pid).is_some(), review);
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert_eq!(app.library, before);
        }
        app.hardware.lighting_disabled = true;
        assert!(app.static_color_request(pid).is_none());
    }

    #[test]
    fn one_completed_lighting_gesture_leaves_other_drafts_alone() {
        let mut form = Form::default();
        form.set(brightness("Brightness"), Preference::Number(10));
        form.set(brightness("Enabled"), Preference::Toggle(true));
        form.set(effects("Color"), Preference::Color([0, 255, 0]));
        let selected = [brightness("Brightness"), brightness("Enabled")];
        let completed = form.completed(&selected);
        assert_eq!(completed.len(), 2);
        assert_eq!(completed[&selected[0]], Preference::Number(10));
        assert!(!completed.contains_key(&effects("Color")));
        assert_eq!(form.draft.len(), 3);
        assert!(form.saved.is_empty());
    }
    #[test]
    fn read_shows_both_live_zones_instead_of_the_stale_profile() {
        let rows = zones([25, 26]);
        let live = Live::read(0xa7, &rows).unwrap();
        let profile = Preferences::from([
            (brightness("Brightness"), Preference::Number(1)),
            (brightness("Enabled"), Preference::Toggle(false)),
            (
                effects("Quick Effect"),
                Preference::Choice("Breathing".into()),
            ),
            (effects("Color"), Preference::Color([1, 2, 3])),
        ]);
        let mut f = Form {
            saved: profile.clone(),
            ..Default::default()
        };
        f.show_device(&live, SavedLighting::default());
        assert_eq!(
            f.get(&brightness("Brightness")),
            Some(&Preference::Number(10))
        );
        assert_eq!(
            f.get(&brightness("Enabled")),
            Some(&Preference::Toggle(true))
        );
        assert!(f.draft.is_empty() && f.mixed_levels.is_empty());
        assert_eq!(live.changed_level(f.live_level()), None);
        assert_eq!(f.preset().unwrap(), Some(Value::Effect(1, [12, 34, 56])));
        assert!(
            Plan::build(
                0xa7,
                &rows,
                live.changed_level(f.live_level()),
                f.preset().unwrap()
            )
            .is_err()
        );
        assert_eq!(profile[&brightness("Brightness")], Preference::Number(1));
        f.saved = profile.clone();
        let mut keep = SavedLighting::default();
        keep.include(&Preferences::from([(
            brightness("Brightness"),
            Preference::Number(1),
        )]));
        f.show_device(&live, keep);
        assert_eq!(f.live_level(), Some(0));
        assert_eq!(f.preset().unwrap(), live.effect);
        f.saved = profile;
        f.draft
            .insert(brightness("Brightness"), Preference::Number(20));
        f.draft
            .insert(brightness("Enabled"), Preference::Toggle(true));
        f.show_device(&live, SavedLighting::default());
        assert_eq!(live.changed_level(f.live_level()), Some(51));
    }

    #[test]
    fn mixed_brightness_master_is_visible_without_an_edit() {
        let ctx = Context::default();
        let mut form = Form::default();
        form.show_device(
            &Live::read(0xa7, &zones([26, 51])).unwrap(),
            SavedLighting::default(),
        );
        let frame =
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| form.level_fields(ui));
        for &(zone, level) in &form.mixed_levels {
            let expected = trf!("Use {0} · {1}%", tr(zone), level);
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == expected))
            );
        }
        assert!(form.draft.is_empty());
        assert_eq!(form.live_level(), None);
        assert_eq!(form.mixed_levels.len(), 2);
    }

    #[test]
    fn mixed_or_partial_reads_cannot_stage_a_guess() {
        let mut rows = zones([26, 51]);
        rows[3].1 = Value::Effect(8, [0; 3]);
        let mut f = Form {
            saved: Preferences::from([
                (brightness("Brightness"), Preference::Number(1)),
                (
                    effects("Quick Effect"),
                    Preference::Choice("Spectrum Cycling".into()),
                ),
            ]),
            ..Default::default()
        };
        f.show_device(&Live::read(0xa7, &rows).unwrap(), SavedLighting::default());
        assert_eq!(f.mixed_levels, [("logo", 10), ("backlight", 20)]);
        assert_eq!(f.live_level(), None);
        assert_eq!(f.preset().unwrap(), None);
        rows[0].0 = Control::Brightness {
            zone: 4,
            tx: 0x1f,
            extended: true,
        };
        assert!(Live::read(0xa7, &rows).is_none());
    }

    #[test]
    fn v2_imported_brightness_and_color_are_not_replaced_with_defaults() {
        let mut f = Form {
            saved: Preferences::from([
                (brightness("Enabled"), Preference::Toggle(true)),
                (brightness("Brightness"), Preference::Number(1)),
                (effects("Quick Effect"), Preference::Choice("Static".into())),
                (effects("Color"), Preference::Color([11, 66, 44])),
            ]),
            ..Default::default()
        };
        assert_eq!(f.live_level(), Some(3));
        assert_eq!(f.preset().unwrap(), Some(Value::Effect(1, [11, 66, 44])));
        f.set(brightness("Enabled"), Preference::Toggle(false));
        assert_eq!(f.live_level(), Some(0));
        f.set(brightness("Enabled"), Preference::Toggle(true));
        assert_eq!(f.live_level(), Some(3));
        f.set(
            effects("Quick Effect"),
            Preference::Choice("Breathing".into()),
        );
        f.set(effects("Second Color"), Preference::Color([5; 3]));
        assert_eq!(
            f.preset().unwrap(),
            Some(Value::Preset(presets::Preset::Breathing(
                presets::Palette::Pair([11, 66, 44], [5; 3])
            )))
        );
        f.set(effects("Quick Effect"), Preference::Choice("Tidal".into()));
        assert!(f.preset().is_err());
    }
    #[test]
    fn linking_ports_preserves_unrelated_properties_profiles_and_transports() {
        let p = &PRODUCTS[&0xf2c];
        let mut set = crate::product::Profiles::default();
        let name = set.selected.clone();
        let values = std::collections::BTreeMap::from([
            ("effect-26".into(), Value::Effect(1, [1, 2, 3])),
            ("zone-26".into(), Value::Brightness(45)),
            ("effect-27".into(), Value::Effect(1, [2, 3, 4])),
        ]);
        let table =
            std::collections::BTreeMap::from([(p.pid, values.clone()), (0xf2d, values.clone())]);
        set.settings.insert(name.clone(), table.clone());
        set.settings.insert("Separate".into(), table.clone());
        let level = Preferences::from([(brightness("Brightness"), Preference::Number(20))]);
        let color = Preferences::from([
            (effects("Quick Effect"), Preference::Choice("Static".into())),
            (effects("Color"), Preference::Color([1; 3])),
        ]);
        for e in [&level, &color] {
            merge_edits(p, &mut set, e);
        }
        assert_eq!(set.settings[&name], table);
        let mut form = Form::default();
        assert!(!form.linked(p.model, true));
        form.set(brightness("Adjust All Ports"), Preference::Toggle(true));
        assert!(form.linked(p.model, true));
        assert!(!form.linked(p.model, false));
        merge_edits(p, &mut set, &form.draft);
        assert_eq!(set.settings[&name], table);
        merge_edits(p, &mut set, &level);
        merge_edits(p, &mut set, &color);
        assert_eq!(set.settings[&name][&p.pid].len(), 2);
        assert!(!set.settings[&name][&p.pid].contains_key("zone-26"));
        form.set(
            effects("Apply a Single Effect on All Ports"),
            Preference::Toggle(true),
        );
        merge_edits(p, &mut set, &form.draft);
        merge_edits(p, &mut set, &color);
        assert!(set.settings[&name][&p.pid].is_empty());
        assert_eq!(set.settings[&name][&0xf2d], values);
        assert_eq!(set.settings["Separate"], table);
    }

    #[test]
    fn quick_effect_id_does_not_prove_variable_speed_support() {
        let fast = Value::Preset(presets::Preset::Spectrum(1));
        let slow = Value::Preset(presets::Preset::Spectrum(3));
        assert!(presets::supported_on(0xf2c, 8, fast, None));
        assert!(!presets::supported_on(0xa7, 8, fast, None));
        assert!(presets::supported_on(0xa7, 8, fast, Some(slow)));
        assert!(!presets::supported_on(0xa7, 4, fast, Some(slow)));
    }

    #[test]
    fn ports_follow_live_masks_and_keep_mixed_effects_separate() {
        let mut rows = vec![];
        for zone in [26, 27, 28] {
            rows.extend([
                (Control::Zone { tx: 0x1f, zone }, Value::Brightness(50)),
                (
                    Control::Effect {
                        tx: 0x1f,
                        zone,
                        mask: if zone == 28 { 3 } else { 7 },
                    },
                    Value::Effect(1, [1, 2, 3]),
                ),
            ]);
            let live = Live::read(0xf2c, &rows).unwrap();
            assert_eq!(live.levels.len(), usize::from(zone - 25));
            assert_eq!(live.common_mask, Some(if zone == 28 { 3 } else { 7 }));
            assert_eq!(live.effect, Some(Value::Effect(1, [1, 2, 3])));
        }
        rows[3].1 = Value::Effect(1, [1, 4, 7]);
        assert!(Live::read(0xf2c, &rows).unwrap().effect.is_none());
        rows[0].0 = Control::Zone { tx: 0xff, zone: 26 };
        assert!(Live::read(0xf2c, &rows).is_none());
    }
}
