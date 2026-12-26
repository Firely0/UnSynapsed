//! Named profile-aware DPI calibration and two-mouse comparison.
use super::*;
use crate::matching::Capture;
use std::collections::BTreeMap;

pub(super) fn prompts() -> [&'static str; 2] {
    [
        tr("Create a new sensitivity matcher calibration from a different mouse."),
        tr("Match the sensitivity of your mouse to a previously calibrated mouse."),
    ]
}

// Reserve space for the compact row and any connection/profile notice.
pub(super) fn controls_height(_ui: &Ui, _width: f32) -> f32 {
    72.
}

/// The calibration bank is shared. The selected name belongs to one mouse,
/// profile and stage, so equal DPI values don't imply the same calibration.
#[derive(Clone, Default, serde::Deserialize, serde::Serialize, PartialEq, Eq, Debug)]
#[serde(default)]
pub(in crate::ui) struct Book {
    rows: BTreeMap<String, u16>,
    picked: BTreeMap<String, String>,
}
impl Book {
    pub(in crate::ui) fn empty(&self) -> bool {
        self.rows.is_empty() && self.picked.is_empty()
    }
    fn available(&self, name: &str, old: Option<&str>) -> bool {
        let name = name.trim();
        !name.is_empty()
            && name.chars().count() <= 64
            && !name.chars().any(char::is_control)
            && !name.eq_ignore_ascii_case("None")
            && !self
                .rows
                .keys()
                .any(|s| Some(s.as_str()) != old && s.to_lowercase() == name.to_lowercase())
    }
    fn rename(&mut self, from: &str, to: &str) -> bool {
        let to = to.trim();
        if !self.available(to, Some(from)) {
            return false;
        }
        let Some(dpi) = self.rows.remove(from) else {
            return false;
        };
        self.rows.insert(to.to_owned(), dpi);
        for n in self.picked.values_mut().filter(|v| v.as_str() == from) {
            *n = to.into();
        }
        true
    }
    fn remove(&mut self, name: &str) {
        self.rows.remove(name);
        self.picked.retain(|_, n| n != name);
    }
    fn current(&self, d: &Destination) -> Option<&str> {
        self.picked
            .get(&d.key())
            .filter(|s| self.rows.get(*s) == Some(&d.axis[0]))
            .map(String::as_str)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(in crate::ui) struct Destination {
    pub catalog: Option<u16>,
    pub model: u16,
    pub ruler_id: u16,
    pub physical: u16,
    pub name: &'static str,
    pub profile: String,
    pub slot: Option<u8>,
    pub stage: usize,
    pub axis: [u16; 2],
    pub split: bool,
    pub max: u16,
    pub base: Option<u16>,
    pub table: bool,
    pub preview: bool,
}
impl Destination {
    fn key(&self) -> String {
        format!("{}/{}/{}", self.model, self.stage, self.profile)
    }
    fn ruler(&self) -> sensitivity::Ruler {
        sensitivity::Ruler::new(self.ruler_id, self.max)
    }
    fn pair(&self, x: u16) -> [u16; 2] {
        [x, if self.split { self.axis[1] } else { x }]
    }
    fn hint(&self) -> String {
        trf!(
            "{0}   ·   {1}   ·   Stage {2}   ·   {3}",
            self.name,
            self.profile,
            self.stage + 1,
            if self.split {
                tr("X only")
            } else {
                tr("X and Y")
            }
        )
    }
}

#[derive(Default)]
pub(super) struct State(Option<Box<Dialog>>);
struct Dialog {
    dest: Destination,
    name: String,
    action: Action,
    issue: String,
}
enum Action {
    Calibrate(Comparison),
    Rename(String),
    Delete(Option<String>),
}
struct Comparison {
    method: Method,
    survey: Survey,
    known: u16,
    result: Option<u16>,
    capture: Option<Capture>,
}
#[derive(Clone, Copy, PartialEq)]
enum Method {
    Both,
    Known,
    Manual,
}

impl Comparison {
    fn show(&mut self, ui: &mut Ui, d: &Destination, issue: &mut String) -> Option<u16> {
        let ruler = d.ruler();
        let base = d.base.filter(|v| (MIN_DPI..=ruler.max).contains(v));
        let old = self.method;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.method, Method::Both, tr("Side by side"));
            ui.selectable_value(&mut self.method, Method::Known, tr("Known DPI"));
            ui.selectable_value(&mut self.method, Method::Manual, tr("Compare movement"));
        });
        if old != self.method {
            self.capture = None;
            self.result = None;
            self.survey.clear();
            issue.clear();
        }
        ui.add_space(8.);
        if self.method == Method::Known {
            ui.horizontal(|ui| {
                ui.label(tr("Reference mouse"));
                ui.add(
                    DragValue::new(&mut self.known)
                        .range(MIN_DPI..=d.max)
                        .suffix(" DPI"),
                );
            });
            return Some(ruler.snap(self.known.into()));
        }
        let Some(base) = base else {
            self.survey.clear();
            self.capture = None;
            caption(
                ui,
                tr(
                    "Connect and read this mouse to compare movement. Known DPI also works offline.",
                ),
            );
            return None;
        };
        if self.method == Method::Manual {
            return self
                .survey
                .measure(ui, base, d.max, d.name)
                .map(|value| ruler.snap(value.into()));
        }
        if self.capture.is_some() && !ui.input(|i| i.focused) {
            self.capture = None;
            *issue = "The window lost focus. Start again.".into();
        }
        let progress = if let Some(active) = &self.capture {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(32));
            match active.progress() {
                Ok(p) => {
                    if let Some(x) = p.dpi {
                        self.result = Some(x);
                        self.capture = None;
                    }
                    p
                }
                Err(error) => {
                    self.capture = None;
                    *issue = error;
                    Default::default()
                }
            }
        } else {
            Default::default()
        };
        let index = if self.result.is_some() {
            2
        } else if self.capture.is_some() {
            1
        } else {
            0
        };
        ui.horizontal(|ui| {
            for (i, s) in [tr("Position"), tr("Calibrate"), tr("Complete")]
                .into_iter()
                .enumerate()
            {
                if i > 0 {
                    ui.label("··················");
                }
                ui.label(
                    RichText::new(format!("{}  {s}", i + 1)).color(if index >= i {
                        GREEN
                    } else {
                        SOFT
                    }),
                );
            }
        });
        ui.add_space(10.);
        if let Some(x) = self.result {
            let snap = ruler.snap(x.into());
            heading(ui, &format!("{snap} DPI"));
            if snap != x {
                caption(
                    ui,
                    trf!(
                        "Measured {0} DPI. This is the nearest supported stage value.",
                        x
                    ),
                );
            }
            if command(ui, tr("Try again")).clicked() {
                self.result = None;
                return None;
            }
            return Some(snap);
        }
        if self.capture.is_some() {
            ui.label(if progress.percent == 100 {
                tr("Stop both mice together to finish.")
            } else {
                tr("Move both mice slowly in the same horizontal direction for at least 13 mm, then stop.")
            });
            ui.add(
                ProgressBar::new(f32::from(progress.percent) / 100.)
                    .show_percentage()
                    .fill(GREEN),
            );
            ui.horizontal_wrapped(|ui| {
                for (s, moved) in [
                    (d.name, progress.target),
                    (tr("Reference mouse"), progress.reference),
                ] {
                    let status = if moved { tr("Moving") } else { tr("Waiting") };
                    ui.colored_label(
                        if moved { GREEN } else { SOFT },
                        format!("{s}   ·   {status}"),
                    );
                }
            });
            if command(ui, tr("Stop calibration")).clicked() {
                self.capture = None;
            }
        } else {
            ui.label(tr("Place both mice side by side. Start calibration, then slide them horizontally together."));
            caption(
                ui,
                tr(
                    "Only relative movement counts are compared. Stops after 20 seconds or if this window loses focus.",
                ),
            );
            if primary(ui, tr("Start calibration"), true) {
                issue.clear();
                match Capture::start(d.physical, base) {
                    Ok(session) => self.capture = Some(session),
                    Err(e) => *issue = e.to_string(),
                }
                ui.ctx().request_repaint();
            }
        }
        None
    }
}

const MIN_DPI: u16 = 100;
const MIN_TRAVEL: f32 = 32.;

fn estimate(base: u16, reference: f32, mouse: f32, max: u16) -> Option<(u16, bool)> {
    if !(MIN_DPI..=max).contains(&base)
        || ![reference, mouse]
            .iter()
            .all(|x| x.is_finite() && *x >= MIN_TRAVEL)
    {
        return None;
    }
    // Both mice travel the same physical distance. Its units, display scale
    // and any common linear OS gain cancel in this ratio.
    let value = (f64::from(base) * f64::from(reference) / f64::from(mouse)).round();
    let bounded = value.clamp(f64::from(MIN_DPI), f64::from(max));
    Some((bounded as u16, bounded != value))
}

#[derive(Clone)]
struct Survey {
    distance_mm: u8,
    baseline: Option<(u16, f32)>,
    origin: Option<Pos2>,
    reference: Option<f32>,
    mouse: Option<f32>,
    error: &'static str,
}

impl Default for Survey {
    fn default() -> Self {
        Self {
            distance_mm: 5,
            baseline: None,
            origin: None,
            reference: None,
            mouse: None,
            error: "",
        }
    }
}

impl Survey {
    fn clear(&mut self) {
        *self = Self {
            distance_mm: self.distance_mm,
            ..Default::default()
        };
    }
    fn record(&mut self, track: Rect, events: &[Event], focused: bool) {
        if self.mouse.is_some() {
            return;
        }
        if !focused {
            if self.origin.take().is_some() {
                self.error = tr("Window lost focus. Repeat this pass.");
            }
            return;
        }
        for e in events {
            match *e {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } if track.contains(pos) => {
                    self.origin = Some(pos);
                    self.error = "";
                }
                Event::PointerMoved(pos) if self.origin.is_some() && !track.contains(pos) => {
                    self.origin = None;
                    self.error = tr(
                        "Pointer left the track. Start farther left or use a shorter distance for both mice.",
                    );
                }
                Event::PointerGone if self.origin.take().is_some() => {
                    self.error = tr("Pointer left the window. Repeat this pass.");
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    let Some(start) = self.origin.take() else {
                        continue;
                    };
                    let delta = pos - start;
                    if !track.contains(pos) || !delta.is_finite() || delta.x < MIN_TRAVEL {
                        self.error =
                            tr("Drag right at least 32 points and release inside the track.");
                    } else if delta.y.abs() > delta.x * 0.15 {
                        self.error =
                            tr("Too much vertical movement. Repeat this pass in a straight line.");
                    } else if self.reference.is_none() {
                        self.reference = Some(delta.x);
                    } else {
                        self.mouse = Some(delta.x);
                        break;
                    }
                }
                _ => (),
            }
        }
    }

    fn measure(&mut self, ui: &mut Ui, base: u16, max: u16, name: &str) -> Option<u16> {
        let current = (base, ui.ctx().pixels_per_point());
        if self.baseline.is_some_and(|v| v != current) {
            self.clear();
            self.error = tr("DPI or display scale changed. Repeat both passes.");
        }
        self.baseline = Some(current);
        ui.horizontal(|ui| {
            ui.label(tr("Distance marked on your desk"));
            if ui
                .add(
                    DragValue::new(&mut self.distance_mm)
                        .range(1..=100)
                        .suffix(" mm"),
                )
                .changed()
            {
                self.clear();
            }
            if command(ui, tr("Start over")).clicked() {
                self.clear();
            }
        });
        ui.label(tr("On the same monitor, drag from the left of the track to the right. Move each mouse the marked distance at the same speed. Release inside the track. Use a shorter distance if you hit the edge."));
        caption(
            ui,
            tr(
                "Use one mouse per pass. Pointer acceleration can affect this estimate. Disable it for best results.",
            ),
        );
        if self.reference.is_none() {
            overline(ui, tr("1  •  Reference mouse"));
        } else if self.mouse.is_none() {
            overline(ui, &format!("2  •  {name}"));
        } else {
            overline(ui, tr("Match complete"));
        }
        let (track, _) = ui.allocate_exact_size(vec2(ui.available_width(), 94.), Sense::drag());
        ui.input(|i| self.record(track.shrink(3.), &i.events, i.focused));
        ui.painter().rect_filled(track, 4, BG);
        border(
            ui,
            track,
            4,
            if self.origin.is_some() { GREEN } else { EDGE },
        );
        let left = track.left_center() + vec2(20., 0.);
        let right = track.right_center() - vec2(20., 0.);
        line(ui, left, right, EDGE);
        for n in 0..=20 {
            let p = left.lerp(right, n as f32 / 20.);
            let tick = vec2(0., if n % 5 == 0 { 10. } else { 5. });
            line(ui, p - tick, p + tick, EDGE);
        }
        if let Some(start) = self.origin
            && let Some(end) = ui.input(|i| i.pointer.interact_pos())
        {
            ui.painter()
                .line_segment([start, end], Stroke::new(3., GREEN));
            ui.painter().circle_filled(start, 5., GREEN);
            ui.painter().circle_filled(end, 5., GREEN);
        } else if self.mouse.is_none() {
            text(
                ui,
                left - vec2(0., 25.),
                Align2::LEFT_CENTER,
                trf!("Drag {0} mm  →", self.distance_mm),
                14.,
                GREEN,
            );
        }
        let travel =
            |points: Option<f32>| points.map_or_else(|| "—".to_owned(), |v| format!("{v:.1} pt"));
        ui.label(trf!(
            "Reference   {0}          {1}   {2}          Last device read   {3} DPI (X)",
            travel(self.reference),
            name,
            travel(self.mouse),
            base
        ));
        if !self.error.is_empty() {
            ui.label(notice(self.error));
        }
        let (dpi, limited) = estimate(base, self.reference?, self.mouse?, max)?;
        let result = if limited {
            trf!(
                "Estimated match   {0} DPI · limited to the sensor range",
                dpi
            )
        } else {
            trf!("Estimated match   {0} DPI", dpi)
        };
        overline(ui, &result);
        Some(dpi)
    }
}

impl App {
    fn dedicated_destination(&self) -> Option<Destination> {
        if self.page != Screen::Performance {
            return None;
        }
        let route = route(self.pid);
        Some(Destination {
            catalog: None,
            model: route.model.cable().unwrap_or(route).pid,
            ruler_id: route.id,
            physical: route.pid,
            name: route.model.name,
            profile: self.profile_label(Target::Mouse).into(),
            slot: self.online.then_some(self.snap.slot),
            stage: self.p.active,
            axis: *self.p.stages.get(self.p.active)?,
            split: sensitivity::split(&self.p, self.p.active),
            max: route.model.max_dpi,
            base: self.online.then_some(self.snap.dpi[0]),
            preview: self.mouse_preview(),
            table: true,
        })
    }

    fn destination(&self, catalog: Option<u16>) -> Option<Destination> {
        match catalog {
            Some(pid) => self.catalog_destination(pid),
            None => self.dedicated_destination(),
        }
    }

    fn new_match(&mut self, dest: Destination) {
        let name = (1..)
            .map(|i| trf!("Mouse {0}", i))
            .find(|s| self.calibrations().available(s, None))
            .unwrap();
        let action = Action::Calibrate(Comparison {
            method: if dest.base.is_some() {
                Method::Both
            } else {
                Method::Known
            },
            known: dest.axis[0],
            survey: Default::default(),
            capture: None,
            result: None,
        });
        self.desk.matcher.0 = Some(Box::new(Dialog {
            dest,
            name,
            action,
            issue: String::new(),
        }));
    }

    fn select_match(&mut self, d: &Destination, mut book: Book, name: &str) {
        let Some(&dpi) = book.rows.get(name) else {
            return;
        };
        if self.destination(d.catalog).as_ref() != Some(d)
            || self.pending.is_some()
            || self.confirmation.is_some()
            || d.ruler().snap(dpi.into()) != dpi
        {
            self.info("The active mouse or stage changed. Select the calibration again.");
            return;
        }
        book.picked.insert(d.key(), name.into());
        if !self.save_calibrations(book) {
            return;
        }
        if d.axis == d.pair(dpi) {
            return;
        }
        if d.catalog.is_some() {
            if !self.use_catalog_match(d, dpi) {
                self.info("Saved the calibration. Could not update the selected DPI stage. Check the active profile and try again.");
            }
        } else {
            self.p.stages[self.p.active] = d.pair(dpi);
        }
    }

    /// Both native pages use the same bank, picker, modal and commit rules.
    pub(super) fn matcher_controls(&mut self, ui: &mut Ui, pid: Option<u16>) {
        let Some(dest) = self.destination(pid) else {
            caption(
                ui,
                tr("Read this mouse or select a saved DPI stage to calibrate sensitivity."),
            );
            return;
        };
        if pid.is_some() && dest.preview && dest.base.is_none() {
            caption(
                ui,
                tr(
                    "Local profile only. Use a supported USB or wireless receiver connection to set device DPI.",
                ),
            );
        }
        let idle = self.pending.is_none() && self.confirmation.is_none();
        let book = self.calibrations();
        let current = book.current(&dest);
        let mut apply = None;
        let mut action = None;
        let mut calibrate = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            let label = RichText::new(tr("CALIBRATE")).size(12.).color(BLACK);
            let button_width = ui
                .painter()
                .layout_no_wrap(tr("CALIBRATE").to_owned(), FontId::proportional(12.), BLACK)
                .size()
                .x
                + 24.;
            let button_width = button_width.max(104.);
            let picker_width = (ui.available_width() - button_width - 66.).max(90.);
            ui.add_enabled_ui(idle && !book.rows.is_empty(), |ui| {
                ui.horizontal(|ui| {
                    let picker = ComboBox::from_id_salt("matcher-list")
                        .width(picker_width)
                        .truncate()
                        .selected_text(current.unwrap_or(tr("None")))
                        .show_ui(ui, |ui| {
                            for (n, &x) in &book.rows {
                                let valid = dest.ruler().snap(x.into()) == x;
                                let r = ui
                                    .add_enabled(valid, Button::selectable(current == Some(n), n));
                                if r.clicked() {
                                    apply = Some(n.clone());
                                    ui.close();
                                }
                                r.on_hover_text(if valid {
                                    format!("{n}  ·  {x} DPI")
                                } else {
                                    trf!("{0} DPI is unavailable for this sensor.", x)
                                });
                            }
                        });
                    if let Some(n) = current {
                        picker.response.on_hover_text(n);
                    }
                    ui.menu_button("•••", |ui| {
                        let mut item = |ui: &mut Ui, n: &str| {
                            if ui.button(tr("Rename")).clicked() {
                                action = Some((n.into(), Action::Rename(n.into())));
                                ui.close();
                            }
                            if ui.button(tr("Delete")).clicked() {
                                action = Some((n.into(), Action::Delete(Some(n.into()))));
                                ui.close();
                            }
                        };
                        if let Some(n) = current {
                            item(ui, n);
                            ui.separator();
                        }
                        ui.menu_button(tr("Manage calibrations"), |ui| {
                            ScrollArea::vertical().max_height(320.).show(ui, |ui| {
                                for (n, &dpi) in &book.rows {
                                    ui.menu_button(format!("{n}   ·   {dpi} DPI"), |ui| {
                                        item(ui, n)
                                    });
                                }
                            });
                        });
                        if ui.button(tr("Delete all")).clicked() {
                            action = Some((String::new(), Action::Delete(None)));
                            ui.close();
                        }
                    });
                });
            });
            calibrate = ui
                .add_enabled(
                    idle,
                    Button::new(label)
                        .fill(GREEN)
                        .min_size(vec2(button_width, 28.)),
                )
                .clicked();
        });
        if let Some(name) = apply {
            self.select_match(&dest, book.clone(), &name);
        }
        if calibrate {
            self.new_match(dest.clone());
        }
        if let Some((name, action)) = action {
            self.desk.matcher.0 = Some(Box::new(Dialog {
                dest,
                name,
                action,
                issue: String::new(),
            }));
        }
    }

    pub(super) fn match_dpi(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.desk.matcher.0.take() else {
            return;
        };
        let d = &dialog.dest;
        if self.destination(d.catalog).as_ref() != Some(d) {
            self.msg =
                "Calibration closed because the active mouse, stage or profile changed.".into();
            return;
        }
        let mut close = false;
        let modal = Modal::new(Id::new("matcher")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.).clamp(280., 690.));
            heading(ui, tr("Sensitivity matcher"));
            caption(ui, d.hint());
            ui.separator();
            let mut book = self.calibrations().clone();
            let ready = self.pending.is_none() && self.confirmation.is_none();
            let name = &mut dialog.name;
            let mut edit = |ui: &mut Ui, old: Option<&str>| {
                ui.horizontal(|ui| {
                    ui.label(tr("Calibration name"));
                    ui.add(
                        TextEdit::singleline(name)
                            .char_limit(64)
                            .desired_width(310.),
                    );
                });
                let valid = book.available(name, old);
                if !valid {
                    caption(ui, tr("Enter a unique name. “None” is reserved."));
                }
                valid
            };
            match &mut dialog.action {
                Action::Calibrate(settings) => {
                    let choice = settings.show(ui, d, &mut dialog.issue);
                    if !dialog.issue.is_empty() {
                        ui.label(notice(&dialog.issue));
                    }
                    let valid = if let Some(x) = choice {
                        ui.add_space(10.);
                        let [x, y] = d.pair(x);
                        caption(
                            ui,
                            if d.split {
                                trf!(
                                    "Stage {0}   ·   X {1} DPI   ·   Y {2} DPI unchanged",
                                    d.stage + 1,
                                    x,
                                    y
                                )
                            } else {
                                trf!("Stage {0}   ·   {1} DPI", d.stage + 1, x)
                            },
                        );
                        edit(ui, None)
                    } else {
                        false
                    };
                    ui.separator();
                    if d.preview || d.base.is_none() {
                        caption(ui, tr("This changes the local preview only."));
                    }
                    ui.horizontal(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            close = true;
                        }
                        if primary(ui, tr("APPLY"), ready && valid)
                            && let Some(x) = choice
                        {
                            let key = dialog.name.trim();
                            book.rows.insert(key.into(), x);
                            self.select_match(d, book, key);
                            close = true;
                        }
                    });
                }
                Action::Rename(old) => {
                    let valid = edit(ui, Some(old));
                    ui.horizontal(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            close = true;
                        }
                        if primary(ui, tr("Rename"), valid) && book.rename(old, dialog.name.trim())
                        {
                            self.save_calibrations(book);
                            close = true;
                        }
                    });
                }
                Action::Delete(key) => {
                    ui.label(key.as_ref().map_or_else(
                        || trf!("Delete all {0} sensitivity calibrations?", book.rows.len()),
                        |n| trf!("Delete “{0}”?", n),
                    ));
                    caption(ui, tr("DPI stages keep their current values."));
                    ui.horizontal(|ui| {
                        if command(ui, tr("Cancel")).clicked() {
                            close = true;
                        }
                        if primary(ui, tr("Delete"), true) {
                            if let Some(n) = key {
                                book.remove(n);
                            } else {
                                book = Book::default();
                            }
                            self.save_calibrations(book);
                            close = true;
                        }
                    });
                }
            }
        });
        if !close && !modal.should_close() {
            self.desk.matcher.0 = Some(dialog);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_choices_survive_restart_and_follow_the_profile_stage_and_x() {
        let mut d = Destination {
            catalog: Some(190),
            model: 190,
            ruler_id: 190,
            physical: 190,
            name: "Sensor",
            profile: "Design".into(),
            stage: 1,
            axis: [2200, 1800],
            split: true,
            max: 45000,
            base: Some(1800),
            slot: Some(1),
            table: true,
            preview: false,
        };
        let mut book = Book::default();
        book.rows.insert("Camera".into(), 2200);
        book.rows.insert("Desk".into(), 2200);
        book.picked.insert(d.key(), "Desk".into());
        assert!(!book.rename("Desk", "  cAMERA "));
        assert!(!book.rename("Desk", "None"));
        assert!(!book.rename("Desk", "a\nb"));
        assert!(book.rename("Desk", " Office "));
        let mut restored: Book =
            serde_json::from_slice(&serde_json::to_vec(&book).unwrap()).unwrap();
        assert_eq!(restored.current(&d), Some("Office"));
        assert_eq!(d.pair(1600), [1600, 1800]);
        d.profile = "Photo".into();
        assert_eq!(restored.current(&d), None);
        d.profile = "Design".into();
        d.stage = 0;
        assert_eq!(restored.current(&d), None);
        d.stage = 1;
        d.axis[0] = 800;
        assert_eq!(restored.current(&d), None);
        d.axis[0] = 2200;
        restored.remove("Office");
        assert!(restored.picked.is_empty() && restored.rows.contains_key("Camera"));
        assert_eq!(restored.current(&d), None);
    }
    #[test]
    fn corrects_in_the_direction_of_reference_and_bounds_to_the_sensor() {
        assert_eq!(estimate(2600, 400., 520., 50000), Some((2000, false)));
        assert_eq!(estimate(2600, 520., 400., 50000), Some((3380, false)));
        assert_eq!(estimate(2400, 33., 800., 50000), Some((100, true)));
        assert_eq!(estimate(2600, 800., 32., 50000), Some((50000, true)));
        assert!(estimate(0, 200., 400., 50000).is_none());
        for v in [0., -10., f32::NAN, f32::INFINITY, 30.] {
            assert!(estimate(2600, 100., v, 50000).is_none());
            assert!(estimate(2600, v, 100., 50000).is_none());
        }
    }
    #[test]
    fn two_distinct_horizontal_drags_exclude_focus_loss_and_clipping() {
        let mut survey = Survey::default();
        let track = Rect::from_min_size(Pos2::ZERO, vec2(720., 80.));
        let click = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let down = click(pos2(30., 40.), true);
        let up = click(pos2(350., 40.), false);
        survey.record(track, std::slice::from_ref(&down), true);
        survey.record(track, &[], false);
        survey.record(track, std::slice::from_ref(&up), true);
        assert!(survey.reference.is_none());
        survey.record(
            track,
            &[
                down.clone(),
                Event::PointerMoved(pos2(900., 40.)),
                up.clone(),
            ],
            true,
        );
        assert!(survey.reference.is_none());
        survey.record(track, &[down.clone(), click(pos2(100., 70.), false)], true);
        assert!(survey.reference.is_none());
        survey.record(track, &[down.clone(), up], true);
        assert_eq!(survey.reference, Some(320.));
        survey.record(track, &[down, click(pos2(440., 40.), false)], true);
        assert_eq!(survey.mouse, Some(410.));
        survey.clear();
        assert!(survey.reference.is_none() && survey.mouse.is_none());
    }
}
