//! Naga V2 Pro haptic wheel editor. Reading the device never overwrites a
//! profile or its pending edits. Applying a draft requires a fresh baseline.
use super::*;
use crate::product::{Preference, Preferences, preference_key};
use crate::wheel::{CUSTOM, Change, Curve, NAMES, PRESETS, Point, Snapshot, Wheel, key, option};
use std::collections::BTreeMap;
const ACCEL: &str = "Scroll Acceleration";
const BROWSER: &str = "Browser Detection";

#[derive(Default)]
pub(super) struct Editor {
    drafts: BTreeMap<String, Draft>,
    live: Option<Box<Snapshot>>,
    pub(super) prefer_saved: bool,
    direction: usize,
    app_name: String,
}
impl Editor {
    pub(super) fn forget_profile(&mut self, name: &str) {
        self.drafts.remove(name);
    }
    fn baseline(&self, profile: &Draft) -> Draft {
        let mut initial = profile.clone();
        if !self.prefer_saved
            && let Some(s) = &self.live
        {
            initial.use_device(s);
        }
        initial
    }

    pub(super) fn rename(&mut self, from: &str, to: &str) {
        if let Some(draft) = self.drafts.remove(from) {
            self.drafts.insert(to.to_owned(), draft);
        }
    }
}
#[derive(Default, Clone, PartialEq, Eq)]
struct Draft {
    wheel: Wheel,
    accel: bool,
    browser: bool,
}
impl Draft {
    fn differs_from(&self, s: &Snapshot) -> bool {
        // Only the enabled stages have an order on the wheel. Custom points
        // are encoded at integer-percent precision by the hardware layer.
        let enabled = |w: &Wheel| {
            let mask = w.enabled;
            w.order.into_iter().filter(move |&i| mask[i as usize])
        };
        self.wheel.active != s.wheel.active
            || enabled(&self.wheel).ne(enabled(&s.wheel))
            || self.change(s).replaces_custom()
            || s.accel.is_some_and(|a| a != self.accel)
            || self.browser != s.browser
            || (self.browser && self.wheel.apps != s.wheel.apps)
    }

    fn change(&self, before: &Snapshot) -> Change {
        Change {
            before: before.clone(),
            wanted: self.wheel.clone(),
            accel: self.accel,
            browser: self.browser,
            // Only the confirmation modal may enable the global override.
            high_resolution: false,
        }
    }
    fn from_profile(preferences: &Preferences) -> Self {
        let mut wheel = Wheel::default();
        if let Some(Preference::Wheel(w)) = preferences
            .get(&key())
            .filter(|p| matches!(p,Preference::Wheel(w) if w.valid()))
        {
            wheel = (**w).clone();
        } else {
            // Restore legacy drafts saved before individual stages existed.
            let number = |field: &str| match preferences.get(&preference_key(
                "Scrolling",
                "Active Scroll Wheel Haptics",
                field,
            )) {
                Some(Preference::Number(n)) => Some(*n),
                _ => None,
            };
            let tension = number("Scroll Tension");
            let steps = number("Scroll Steps");
            if tension.is_some() || steps.is_some() {
                wheel.enabled[5] = true;
                wheel.active = CUSTOM;
                for curve in &mut wheel.curves {
                    if let Some(t @ 0..=100) = tension {
                        curve.tension = t as u8;
                    }
                    if let Some(n @ 8..=96) = steps {
                        curve.steps = n as u8;
                    }
                }
            }
        }
        let on = |label| preferences.get(&option(label)) == Some(&Preference::Toggle(true));
        Self {
            wheel,
            accel: on(ACCEL),
            browser: on(BROWSER),
        }
    }
    fn save(&self, prefs: &mut Preferences) {
        prefs.insert(key(), Preference::Wheel(Box::new(self.wheel.clone())));
        prefs.insert(option(ACCEL), Preference::Toggle(self.accel));
        prefs.insert(option(BROWSER), Preference::Toggle(self.browser));
    }
    fn use_device(&mut self, s: &Snapshot) {
        let w = &mut self.wheel;
        w.enabled = s.wheel.enabled;
        w.order = s.wheel.order;
        w.active = s.wheel.active;
        if s.custom {
            w.linked = s.wheel.linked;
            w.curves = s.wheel.curves;
        }
        if let Some(a) = s.accel {
            self.accel = a;
        }
        self.browser = s.browser;
        if self.browser {
            w.apps.clone_from(&s.wheel.apps);
        }
    }
}
impl Page {
    pub(in crate::ui) fn wheel_received(
        &mut self,
        result: Result<Box<Snapshot>, String>,
        write: bool,
    ) -> String {
        match result {
            Err(e) => {
                self.wheels.live = None;
                e
            }
            Ok(s) => {
                let status = if write {
                    tr("Applied and verified")
                } else {
                    tr("Wheel read")
                };
                let active = trf!("· {0} is active on device.", tr(s.wheel.name()));
                let mut parts = vec![status, &active];
                if !s.custom {
                    parts.push(tr(
                        "Custom curve unavailable. Disable Custom to apply presets.",
                    ));
                }
                if s.browser {
                    parts.push(tr("Browser detection is running."));
                }
                let msg = parts.join(" ");
                self.wheels.live = Some(s);
                msg
            }
        }
    }
    pub(in crate::ui) fn wheel_stopped(&mut self) {
        self.wheels.live = None;
    }
}

impl App {
    pub(super) fn haptic_wheel(&mut self, ui: &mut Ui, p: &Product) {
        let profiles = self.library.products.get(&p.model);
        let name = profiles
            .map_or("Default", |ps| ps.selected.as_str())
            .to_owned();
        let prefs = profiles.and_then(|ps| ps.preferences.get(&name));
        let has_wheel = prefs.is_some_and(|p| p.contains_key(&key()));
        let original = prefs.map(Draft::from_profile).unwrap_or_default();
        let online =
            crate::wheel::supports_haptics(p.pid) && self.hardware.connected.contains(&p.pid);
        if !online {
            self.product.wheels.live = None;
        }
        let mut baseline = self.product.wheels.baseline(&original);
        let mut draft = self
            .product
            .wheels
            .drafts
            .remove(&name)
            .unwrap_or_else(|| baseline.clone());
        let width = ui.available_width();
        let left = ((width - 1220.) / 2.).max(16.);
        let full = width - 2. * left;
        ui.add_space(16.);
        ui.horizontal(|ui| {
            ui.add_space(left);
            ui.vertical(|ui| {
                ui.set_width(full);
                ui.horizontal_wrapped(|ui| {
                    if self.wheel_monitor.is_some()
                        && command(ui, tr("Stop browser detection")).clicked()
                        && self.worker.submit(Job::StopBrowser).is_err()
                    {
                        self.hardware.message = "Device worker stopped.".into();
                    }
                    if primary(ui, tr("Read wheel"), online && self.pending.is_none()) {
                        self.product.wheels.live = None;
                        self.product.wheels.prefer_saved = false;
                        self.send(Job::Wheel(p.pid, None));
                    }
                    if let Some(s) = &self.product.wheels.live {
                        if command(ui, tr("Use device values")).clicked() {
                            self.product.wheels.prefer_saved = false;
                            draft = original.clone();
                            draft.use_device(s);
                            baseline = draft.clone();
                        }
                        if has_wheel && command(ui, tr("Load saved wheel")).clicked() {
                            self.product.wheels.prefer_saved = true;
                            draft = original.clone();
                            baseline = original.clone();
                        }
                        let valid = draft.wheel.valid()
                            && (s.custom || !draft.wheel.enabled[CUSTOM as usize])
                            && (!draft.browser || !draft.wheel.apps.is_empty())
                            && (s.accel.is_some() || !draft.accel);
                        if valid
                            && draft.differs_from(s)
                            && primary(ui, tr("Apply to mouse"), self.pending.is_none())
                        {
                            self.confirmation =
                                Some(Job::Wheel(p.pid, Some(Box::new(draft.change(s)))));
                        }
                    } else {
                        caption(
                            ui,
                            if online {
                                tr("Read the wheel before applying this profile.")
                            } else {
                                tr("Use USB or the receiver to apply.")
                            },
                        );
                    }
                    if primary(ui, tr("Save to profile"), draft != original || !has_wheel) {
                        let mut next = self.library.clone();
                        draft.save(
                            next.products
                                .entry(p.model)
                                .or_default()
                                .preferences
                                .entry(name.clone())
                                .or_default(),
                        );
                        if self.update_library(next) {
                            self.product.wheels.prefer_saved = true;
                            baseline = draft.clone();
                            self.hardware.message =
                                "Wheel saved to this profile. Device unchanged.".into();
                        }
                    }
                    if draft != baseline && command(ui, tr("Discard edits")).clicked() {
                        draft = baseline.clone();
                    }
                });
                if !self.hardware.message.is_empty() {
                    ui.label(notice(&self.hardware.message));
                }
                ui.add_space(10.);
                let editor = &mut self.product.wheels;
                if full >= 860. {
                    ui.columns(2, |cols| {
                        stages(&mut cols[0], &mut draft.wheel);
                        options(&mut cols[0], &mut draft, editor);
                        haptics(&mut cols[1], &mut draft.wheel, &mut editor.direction);
                    });
                } else {
                    stages(ui, &mut draft.wheel);
                    haptics(ui, &mut draft.wheel, &mut editor.direction);
                    options(ui, &mut draft, editor);
                }
            });
        });
        if draft != baseline {
            self.product.wheels.drafts.insert(name, draft);
        }
    }
}
fn stages(ui: &mut Ui, w: &mut Wheel) {
    card(ui, |ui| {
        heading(ui, tr("Scroll Wheel Stages"));
        caption(
            ui,
            tr("Check stages to include them in the wheel cycle. Select a name to make it active."),
        );
        ui.add_space(8.);
        for (row, id) in w.order.into_iter().enumerate() {
            let i = id as usize;
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    let mut on = w.enabled[i];
                    let only = on && w.enabled.iter().filter(|&&v| v).count() == 1;
                    if ui
                        .add_enabled(!only, Checkbox::without_text(&mut on))
                        .on_hover_text(tr("Include in cycle"))
                        .changed()
                    {
                        w.set_enabled(id, on);
                    }
                    let selected = w.active == id;
                    let label =
                        RichText::new(tr(NAMES[i])).color(if selected { GREEN } else { INK });
                    if ui
                        .add_enabled(
                            w.enabled[i],
                            Button::selectable(selected, label).min_size(vec2(130., 30.)),
                        )
                        .clicked()
                    {
                        w.active = id;
                    }
                    if let Some(&(t, s)) = PRESETS.get(i) {
                        caption(ui, format!("{t} / {s}"));
                    } else {
                        caption(ui, if w.linked { tr("Linked") } else { tr("Split") });
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(row < 5, Button::new("↓"))
                            .on_hover_text(tr("Move down"))
                            .clicked()
                        {
                            w.order.swap(row, row + 1);
                        }
                        if ui
                            .add_enabled(row > 0, Button::new("↑"))
                            .on_hover_text(tr("Move up"))
                            .clicked()
                        {
                            w.order.swap(row, row - 1);
                        }
                    });
                });
            });
        }
        ui.add_space(6.);
        caption(ui, tr("Preset values show tension / steps per revolution."));
    });
}
fn options(ui: &mut Ui, draft: &mut Draft, editor: &mut Editor) {
    card(ui, |ui| {
        heading(ui, tr("Scroll Options"));
        ui.add_enabled_ui(draft.wheel.active == 4, |ui| {
            field_switch(ui, &mut draft.accel, tr(ACCEL));
        });
        caption(ui, tr("Select Smooth Scroll to adjust acceleration."));
        if editor.live.as_ref().is_some_and(|s| s.accel.is_none()) {
            caption(
                ui,
                tr(
                    "This mouse did not return acceleration. Disable it in the draft to leave the device value unchanged.",
                ),
            );
        }
        field_switch(ui, &mut draft.browser, tr(BROWSER));
        if draft.browser {
            if draft.wheel.high_resolution_preference {
                caption(
                    ui,
                    tr(
                        "This profile requested high-resolution scrolling. The Windows override requires separate confirmation each time.",
                    ),
                );
            }
            caption(
                ui,
                tr(
                    "Enable smooth scrolling while a listed application is in the foreground. Apply to start detection for this session.",
                ),
            );
            let names = &mut draft.wheel.apps;
            let mut remove = None;
            for (i, name) in names.iter().enumerate() {
                ui.horizontal(|ui| {
                    if small(ui, "×")
                        .on_hover_text(tr("Remove application"))
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    ui.label(name);
                });
            }
            if let Some(i) = remove {
                names.remove(i);
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    TextEdit::singleline(&mut editor.app_name)
                        .char_limit(100)
                        .hint_text(tr("Application filename"))
                        .desired_width(190.),
                );
                let name = editor.app_name.trim();
                if ui
                    .add_enabled(
                        !name.is_empty()
                            && names.len() < 256
                            && !name.contains(['\\', '/'])
                            && !names.iter().any(|s| s.eq_ignore_ascii_case(name)),
                        Button::new(tr("Add application")),
                    )
                    .clicked()
                {
                    names.push(name.into());
                    editor.app_name.clear();
                }
            });
            if names.is_empty() {
                caption(ui, tr("Add an application before applying."));
            }
        }
    });
}
fn haptics(ui: &mut Ui, w: &mut Wheel, dir: &mut usize) {
    card(ui, |ui| {
        heading(ui, tr("Active Scroll Wheel Haptics"));
        let custom = w.active == CUSTOM;
        if custom {
            if check_option(ui, &mut w.linked, tr("Link curves")).changed() && w.linked {
                w.curves[1 - *dir] = w.curves[*dir].reflected();
            }
            preset_choices(ui, dir, &[0, 1], |i| {
                tr(if i == 0 { "Scroll up" } else { "Scroll down" }).into()
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(w.name()));
                if command(ui, tr("Edit Custom")).clicked() {
                    w.active = CUSTOM;
                    w.enabled[CUSTOM as usize] = true;
                }
            });
        }
        let custom = w.active == CUSTOM;
        let mut c = w.curves[*dir];
        if let Some(&(t, s)) = PRESETS.get(w.active as usize) {
            c.tension = t;
            c.steps = s;
        }
        ui.add_space(9.);
        if !custom {
            preset(ui, w.active, c);
            return;
        }
        ui.vertical(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 70.).max(100.);
            ui.label(tr("Scroll Tension"));
            amount(ui, "tension", &mut c.tension, 0..=100, 1, "", true);
            ui.label(tr("Scroll Steps"));
            amount(ui, "steps", &mut c.steps, 8..=96, 1, "", true);
        });
        ui.add_space(12.);
        graph(ui, &mut c);
        ui.horizontal_wrapped(|ui| {
            if command(ui, tr("Reset curve")).clicked() {
                c = Curve::default();
            }
            caption(ui, tr("Drag the three green control points."));
        });
        if w.linked && w.curves[*dir] != c {
            w.curves[1 - *dir] = c.reflected();
        }
        w.curves[*dir] = c;
    });
}
fn grid(ui: &mut Ui) -> Rect {
    let width = ui.available_width();
    let (area, _) =
        ui.allocate_exact_size(vec2(width, (width * 330. / 520.).min(330.)), Sense::hover());
    let b = area.shrink(10.);
    let paint = ui.painter();
    paint.rect_filled(b, 2, BLACK);
    for i in 0..=4 {
        let f = i as f32 / 4.;
        line(
            ui,
            b.left_top() + vec2(b.width() * f, 0.),
            b.left_bottom() + vec2(b.width() * f, 0.),
            EDGE,
        );
        line(
            ui,
            b.left_top() + vec2(0., b.height() * f),
            b.right_top() + vec2(0., b.height() * f),
            EDGE,
        );
    }
    b
}
fn preset(ui: &mut Ui, id: u8, c: Curve) {
    // Model-specific response diagrams in a 520 x 330 plotting area,
    // with a seven-point inset in the captured preset coordinates.
    let standard = [
        (7., 311.425),
        (46.312, 299.875),
        (86.404, 248.725),
        (122.232, 203.35),
        (146.828, 157.15),
        (161.544, 115.9),
        (215., 115.9),
        (251.504, 122.5),
        (333.04, 185.2),
        (418.06, 250.375),
        (527., if id == 3 { 313.075 } else { 313.108 }),
    ];
    let points: &[(f32, f32)] = match id {
        1 => &[
            (7., 311.425),
            (68.88, 315.022),
            (102.524, 279.811),
            (144.696, 244.6),
            (164.404, 190.711),
            (193.42, 129.1),
            (205.64, 7.),
            (247.76, 176.422),
            (307.716, 213.25),
            (392.06, 275.95),
            (527., 313.075),
        ],
        2 => &[
            (7., 337.),
            (174.7, 89.5),
            (267., 89.5),
            (348.12, 89.5),
            (527., 337.),
        ],
        4 => &[(7., 337.), (267., 337.), (527., 337.)],
        _ => &standard,
    };
    let b = grid(ui);
    let pt = |(x, y): (f32, f32)| b.min + b.size() * vec2((x - 7.) / 520., (y - 7.) / 330.);
    for arc in points.windows(3).step_by(2) {
        ui.painter().add(
            eframe::egui::epaint::QuadraticBezierShape::from_points_stroke(
                [pt(arc[0]), pt(arc[1]), pt(arc[2])],
                false,
                Color32::TRANSPARENT,
                Stroke::new(2., GREEN),
            ),
        );
    }
    ui.vertical_centered(|ui| {
        caption(ui, tr("Degree of rotation"));
    });
    ui.add_space(10.);
    ui.columns(2, |cols| {
        for (ui, (v, label)) in cols
            .iter_mut()
            .zip([(c.tension, "Scroll Tension"), (c.steps, "Scroll Steps")])
        {
            Frame::new()
                .corner_radius(3)
                .fill(BG)
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(v.to_string()).size(25.).color(INK));
                        ui.label(tr(label));
                    });
                });
        }
    });
}
fn graph(ui: &mut Ui, c: &mut Curve) {
    let b = grid(ui);
    let paint = ui.painter();
    let screen = |p: Point| {
        let (x, y) = p.xy();
        b.min + b.size() * vec2(x as f32 / 520., y as f32 / 330.)
    };
    for i in 1..4 {
        let r = Rect::from_center_size(screen(c.points[i]), Vec2::splat(18.));
        let response = ui
            .interact(r, ui.id().with(("curve", i)), Sense::drag())
            .on_hover_cursor(CursorIcon::Grab);
        if let Some(p) = primary_drag_position(&response) {
            let xy = (b.clamp(p) - b.min) / b.size();
            c.drag(i, f64::from(xy.x) * 520., f64::from(xy.y) * 330.);
        }
    }
    let p = c.points.map(screen);
    for span in p.windows(2) {
        line(ui, span[0], span[1], EDGE);
    }
    for i in [0, 2] {
        paint.add(
            eframe::egui::epaint::QuadraticBezierShape::from_points_stroke(
                [p[i], p[i + 1], p[i + 2]],
                false,
                Color32::TRANSPARENT,
                Stroke::new(2., GREEN),
            ),
        );
    }
    for (i, point) in p.iter().enumerate() {
        paint.circle_filled(*point, 5., if i == 0 || i == 4 { SOFT } else { GREEN });
        paint.circle_stroke(*point, 5., Stroke::new(1., BLACK));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_primary_drag_moves_a_haptic_curve_point() {
        crate::ui::test_input::assert_primary_drag(Curve::default(), 5., vec2(25., 20.), graph);
    }

    #[test]
    fn a_wheel_read_uses_live_values_without_replacing_drafts_or_the_profile() {
        let mut editor = Editor::default();
        let profile = Draft::default();
        let mut snapshot = Snapshot {
            slot: crate::model::Slot::named(1, "Default"),
            wheel: Wheel::default(),
            accel: Some(true),
            custom: true,
            browser: false,
        };
        snapshot.wheel.active = 3;
        snapshot.wheel.enabled[1] = false;
        editor.live = Some(Box::new(snapshot.clone()));
        let mut shown = editor.baseline(&profile);
        assert_eq!(shown.wheel.active, 3);
        assert!(shown.accel && !shown.differs_from(&snapshot));
        assert_eq!(profile.wheel.active, 0);
        // Disabled positions, dormant curves and inactive browser rules are local only.
        shown.wheel.order.swap(1, 5);
        shown.wheel.apps.push("browser.exe".into());
        shown.wheel.curves[0].tension = 12;
        assert!(!shown.differs_from(&snapshot));
        shown.wheel.active = 4;
        assert!(shown.differs_from(&snapshot));
        editor.drafts.insert("Test".into(), shown);
        editor.prefer_saved = true;
        assert!(editor.baseline(&profile) == profile);
        assert_eq!(editor.drafts["Test"].wheel.active, 4);
    }
    #[test]
    fn all_haptic_views_render_without_adjusting_the_profile() {
        let ctx = Context::default();
        let mut editor = Editor::default();
        let mut draft = Draft::default();
        draft.wheel.enabled.fill(true);
        draft.browser = true;
        draft.wheel.apps.push("Browser.exe".into());
        for (id, dir) in [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (5, 1)] {
            draft.wheel.active = id;
            editor.direction = dir;
            let original = draft.clone();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1230., 920.)),
                    ..Default::default()
                },
                |ui| {
                    ui.columns(2, |cols| {
                        stages(&mut cols[0], &mut draft.wheel);
                        options(&mut cols[0], &mut draft, &mut editor);
                        haptics(&mut cols[1], &mut draft.wheel, &mut editor.direction);
                    });
                },
            );
            assert!(frame.shapes.len() > 20);
            assert!(draft == original);
        }
    }
    #[test]
    fn importing_browser_preferences_never_authorizes_a_windows_override() {
        let scroll = json!({
            "activeStage":"SW_STANDARD","isHighResolutionScrolling":true,
            "browsingModeApplicationList":[{"path":"Browser.exe"}],
            "scrollWheelStages":[
                {"id":"SW_STANDARD","isActive":true},{"id":"SW_DISTINCT","isActive":true},
                {"id":"SW_ULTRA_FINE","isActive":true},{"id":"SW_ADAPTIVE","isActive":true},
                {"id":"SW_SMOOTH_SCROLL","isActive":true},{"id":"SW_CUSTOM","isActive":false}
            ]
        });
        let prefs = Preferences::from([
            (key(), crate::wheel::import(&scroll).unwrap()),
            (option(BROWSER), Preference::Toggle(true)),
        ]);
        let draft = Draft::from_profile(&prefs);
        assert!(draft.wheel.high_resolution_preference);
        let snapshot = Snapshot {
            slot: crate::model::Slot::named(1, "Default"),
            wheel: Wheel::default(),
            accel: Some(false),
            browser: false,
            custom: true,
        };
        let mut previous = draft.change(&snapshot);
        assert!(previous.browser && !previous.high_resolution);
        previous.high_resolution = true;
        assert!(!draft.change(&previous.before).high_resolution);
    }
}
