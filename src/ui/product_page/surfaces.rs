use super::{App, Job, PRODUCTS, Product, Screen, hardware, photos};
use crate::catalog::calibration::surfaces::{self, Bank, Mat, Spec};
use crate::i18n::{tr, trf};
use crate::ui::style::*;
use eframe::egui::*;
use std::time::Duration;

const INITIAL_LEVEL: u8 = 3;

#[derive(Default)]
pub(super) struct Editor {
    photos: Option<photos::Photos>,
    picker: Option<Picker>,
    drag: Option<(u64, Option<usize>, u8)>,
    remove: Option<usize>,
    closed: bool,
    calibrating: Option<Calibration>,
}
struct Picker {
    selected: Option<usize>,
    custom: String,
    level: u8,
}
enum Decision {
    Select(Option<usize>),
    Remove(usize),
    Add(String, u8),
    Lift(u8),
}

enum Tile<'a> {
    Add,
    Default,
    Mat(&'a str),
}
fn tile(
    ui: &mut Ui,
    photos: &mut photos::Photos,
    r: Rect,
    tile: Tile<'_>,
    active: bool,
    compact: bool,
) -> Response {
    let (name, art) = match tile {
        Tile::Add => ("ADD A SURFACE".to_string(), None),
        Tile::Default => ("DEFAULT".to_string(), None),
        Tile::Mat(s) => (
            if surfaces::art(s).is_some() {
                format!("RAZER {}", surfaces::name(s).to_uppercase())
            } else {
                s.to_owned()
            },
            surfaces::art(s),
        ),
    };
    let response = hit(ui, r, &name);
    let name = match tile {
        Tile::Add => tr("ADD A SURFACE").to_owned(),
        Tile::Default => tr("DEFAULT").to_owned(),
        Tile::Mat(_) => name,
    };
    if ui.is_rect_visible(r) {
        let paint = ui.painter();
        let c = if response.hovered() || response.has_focus() {
            GREEN
        } else {
            INK
        };
        let pic = Rect::from_min_max(r.min + vec2(15., 8.), r.max - vec2(15., 52.));
        if matches!(tile, Tile::Add) {
            let a = r.shrink(1.);
            paint.extend(Shape::dashed_line(
                &[
                    a.left_top(),
                    a.right_top(),
                    a.right_bottom(),
                    a.left_bottom(),
                    a.left_top(),
                ],
                Stroke::new(1.5, if c == GREEN { GREEN } else { EDGE }),
                6.,
                4.,
            ));
            text(
                ui,
                pic.center(),
                Align2::CENTER_CENTER,
                "+",
                47.,
                if c == GREEN { GREEN } else { EDGE },
            );
        } else {
            paint.rect_filled(r, 5., PANEL);
            if let Some(id) = art {
                photos.draw(ui, id, pic);
            } else {
                let a = pic.shrink2(vec2(18., 24.));
                let left = a.left_top() + vec2(26., 0.);
                paint.add(Shape::line(
                    vec![
                        left,
                        a.right_top() - vec2(26., 0.),
                        a.right_bottom(),
                        a.left_bottom(),
                        left,
                    ],
                    Stroke::new(1.7, SOFT),
                ));
            }
            if active {
                let pos = r.min + vec2(20., 20.);
                paint.circle_filled(pos, 10., GREEN);
                paint.add(Shape::line(
                    vec![
                        pos + vec2(-6., 0.),
                        pos + vec2(-2., 4.),
                        pos + vec2(5., -5.),
                    ],
                    Stroke::new(2.5, PANEL),
                ));
            }
            if c == GREEN || active && compact {
                border(ui, r, 5, GREEN)
            }
        }
        let mut job = eframe::egui::text::LayoutJob::simple(
            name.clone(),
            FontId::proportional(14.),
            c,
            r.width() - 20.,
        );
        job.halign = Align::Center;
        job.wrap.max_rows = 2;
        let label = paint.layout_job(job);
        paint.galley(pos2(r.center().x, r.bottom() - 52.), label, c);
        if matches!(tile, Tile::Default) {
            text(
                ui,
                r.center_bottom() - vec2(0., 28.),
                Align2::CENTER_CENTER,
                tr("No Calibration"),
                12.,
                SOFT,
            );
        }
    }
    response.on_hover_text(name)
}
fn banner(ui: &mut Ui, direct: bool) -> bool {
    let w = ui.available_width().min(754.);
    let x = (ui.available_width() - w) * 0.5;
    let (area, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), if w < 685. { 145. } else { 114. }),
        Sense::hover(),
    );
    let r = area.shrink2(vec2(x, 0.));
    ui.painter().rect_filled(r, 5., Color32::from_gray(44));
    text(
        ui,
        r.center_top() + vec2(0., 35.),
        Align2::CENTER_CENTER,
        tr("MOUSE MAT SURFACE CALIBRATION"),
        if w < 495. { 16. } else { 23. },
        GREEN,
    );
    let mut hint = child(
        ui,
        r.shrink2(vec2(20., 0.)).with_min_y(r.top() + 57.),
        "surface-intro",
    );
    hint.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        ui.label(if direct {
            tr("Adjust lift-off range (LOD) directly or save a level for each mat.")
        } else {
            tr("Choose Add a Surface or select a saved mat to adjust lift-off range (LOD).")
        });
        ui.label(tr(
            "Levels 1–10 are relative. The actual distance depends on your surface.",
        ));
    });
    let close = hit(
        ui,
        Rect::from_center_size(r.right_top() + vec2(-16., 16.), Vec2::splat(26.)),
        "hide-intro",
    );
    text(
        ui,
        close.rect.center(),
        Align2::CENTER_CENTER,
        "×",
        18.,
        if close.hovered() { GREEN } else { SOFT },
    );
    close.clicked()
}
fn lift(ui: &mut Ui, r: Rect, level: &mut u8, direct: bool) -> bool {
    let mut details = child(ui, r.shrink(20.), "surface-lift");
    overline(&mut details, tr("LIFT-OFF RANGE (LOD)"));
    details.add_space(10.);
    details.label(tr(
        "Lower the level to stop tracking sooner as you lift the mouse.",
    ));
    details.add_space(7.);
    amount(&mut details, "mat-level", level, 1..=10, 1, "", true);
    details.add_space(6.);
    let apply = direct && command(&mut details, tr("Use this level")).clicked();
    details.label(tr(
        "Choose Default to turn off calibration and keep your saved mats.",
    ));
    apply
}
fn bounds(ui: &Ui) -> usize {
    (((ui.available_width() + 20.) / 310.).floor() as usize).clamp(1, 4)
}
impl Editor {
    fn page(
        &mut self,
        ui: &mut Ui,
        bank: &Bank,
        detected: bool,
        direct_level: Option<u8>,
    ) -> Option<Decision> {
        let photos = self.photos.get_or_insert_with(photos::Photos::surfaces);
        let mut action = None;
        ui.add_space(10.);
        if !self.closed {
            self.closed = banner(ui, direct_level.is_some());
            ui.add_space(14.);
        }
        if detected && direct_level.is_none() {
            caption(
                ui,
                tr(
                    "An existing calibration is active on this mouse. Choose a surface to replace it.",
                ),
            )
        }
        let cols = bounds(ui);
        let saved_level = bank.current().map(|m| m.level).or(bank.manual);
        let level = saved_level.or(direct_level);
        let show_lift = level.is_some();
        let side = show_lift && cols >= 2;
        let grid = cols - usize::from(side);
        let w = ((ui.available_width() - 20. * (cols as f32 - 1.)) / cols as f32).min(306.);
        let rows = (bank.mats.len() + 2).div_ceil(grid);
        let h = rows as f32 * 220. - 20.;
        let size = vec2(
            ui.available_width(),
            if side {
                h.max(332.)
            } else if show_lift {
                h + 352.
            } else {
                h
            },
        );
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let start = area.min + vec2((size.x - cols as f32 * (w + 20.) + 20.) * 0.5, 0.);
        let card = |i: usize| {
            rect(
                start,
                (i % grid) as f32 * (w + 20.),
                (i / grid) as f32 * 220.,
                w,
                200.,
            )
        };
        if tile(
            ui,
            photos,
            card(0),
            Tile::Default,
            !detected && saved_level.is_none(),
            false,
        )
        .clicked()
        {
            action = Some(Decision::Select(None));
        }
        for (i, mat) in bank.mats.iter().enumerate() {
            let r = card(i + 1);
            ui.push_id(i, |ui| {
                let res = tile(
                    ui,
                    photos,
                    r,
                    Tile::Mat(&mat.key),
                    bank.selected == Some(i),
                    false,
                );
                if res.clicked() {
                    action = Some(Decision::Select(Some(i)))
                }
                if r.contains(ui.input(|s| s.pointer.hover_pos().unwrap_or(Pos2::ZERO)))
                    || res.has_focus()
                {
                    let remove = hit(
                        ui,
                        Rect::from_center_size(r.right_top() + vec2(-18., 17.), Vec2::splat(29.)),
                        "remove-mat",
                    )
                    .on_hover_text(tr("Remove surface"));
                    text(
                        ui,
                        remove.rect.center(),
                        Align2::CENTER_CENTER,
                        "×",
                        21.,
                        if remove.hovered() { GREEN } else { INK },
                    );
                    if remove.clicked() {
                        self.remove = Some(i)
                    }
                }
                res.context_menu(|ui| {
                    if ui.button(tr("Remove surface")).clicked() {
                        self.remove = Some(i);
                        ui.close()
                    }
                });
            });
        }
        if tile(
            ui,
            photos,
            card(bank.mats.len() + 1),
            Tile::Add,
            false,
            false,
        )
        .clicked()
        {
            self.picker = Some(Picker {
                selected: None,
                custom: String::new(),
                level: bank.manual.or(direct_level).unwrap_or(INITIAL_LEVEL),
            })
        }
        if let Some(level) = level {
            let i = bank.selected;
            let frame = ui.ctx().cumulative_frame_nr();
            let r = if side {
                rect(start, grid as f32 * (w + 20.), 0., w, 332.)
            } else {
                rect(start, 0., h + 20., w, 332.)
            };
            ui.painter().rect_filled(r, 5., PANEL);
            let mut v = self
                .drag
                .take()
                .filter(|&(n, j, _)| n + 1 >= frame && i == j)
                .map_or(level, |d| d.2);
            let before = v;
            let apply = lift(ui, r, &mut v, i.is_none());
            if hardware::completed_edit(ui, ui.id().with(("mat-lift", i)), before, v).is_some()
                || apply
            {
                action = Some(Decision::Lift(v));
            } else if ui.input(|s| s.pointer.primary_down() && s.focused) && v != level {
                self.drag = Some((frame, i, v));
            }
        }
        if let Some(i) = self.remove
            && let Some(mat) = bank.mats.get(i)
        {
            let modal = Modal::new("remove-surface".into()).show(ui.ctx(), |ui| {
                ui.set_width(385.);
                heading(ui, tr("REMOVE SURFACE"));
                ui.label(trf!(
                    "Remove {0} from this profile?",
                    surfaces::name(&mat.key)
                ));
                if bank.selected == Some(i) {
                    ui.label(tr("Tracking will return to Default."));
                }
                ui.horizontal(|ui| {
                    if primary(ui, tr("REMOVE"), true) {
                        action = Some(Decision::Remove(i));
                        ui.close()
                    }
                    if command(ui, tr("CANCEL")).clicked() {
                        ui.close()
                    }
                });
            });
            if modal.should_close() {
                self.remove = None;
            }
        }
        action
    }
}
impl Editor {
    fn pick(&mut self, ctx: &Context, spec: &Spec, bank: &Bank) -> Option<Decision> {
        let opts = self.picker.as_mut()?;
        let mut pick = None;
        let photos = self.photos.get_or_insert_with(photos::Photos::surfaces);
        let width = (ctx.content_rect().width() - 84.).clamp(280., 740.);
        let modal = Modal::new("surface-choice".into())
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(30, 12))
                    .corner_radius(5.),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(tr("ADD A SURFACE")).size(15.).color(SOFT));
                });
                ui.separator();
                ui.add_space(5.);
                ui.vertical_centered(|ui| {
                    ui.label(if spec.custom {
                        tr("Choose a Razer mouse mat or calibrate your own surface.")
                    } else {
                        tr("Choose a surface profile for your mouse sensor.")
                    });
                });
                ui.add_space(7.);
                ScrollArea::vertical()
                    .id_salt("mat-list")
                    .max_height((ctx.content_rect().height() - 326.).max(114.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let cols =
                            (((ui.available_width() + 10.) / 225.).floor() as usize).clamp(1, 3);
                        let w = (ui.available_width() + 10.) / cols as f32 - 10.;
                        let n = spec.mats.len() + usize::from(spec.custom);
                        let (r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), n.div_ceil(cols) as f32 * 182. - 10.),
                            Sense::hover(),
                        );
                        for i in 0..n {
                            let name = spec.mats.get(i).map_or(tr("CUSTOM"), String::as_str);
                            let r = rect(
                                r.min,
                                (i % cols) as f32 * (w + 10.),
                                (i / cols) as f32 * 182.,
                                w,
                                172.,
                            );
                            if tile(
                                ui,
                                photos,
                                r,
                                Tile::Mat(name),
                                Some(i) == opts.selected,
                                true,
                            )
                            .clicked()
                            {
                                opts.selected = Some(i);
                            }
                        }
                    });
                ui.add_space(7.);
                let mut next = opts.selected.and_then(|i| spec.mats.get(i)).cloned();
                if opts.selected == Some(spec.mats.len()) && spec.custom {
                    ui.add(
                        TextEdit::singleline(&mut opts.custom)
                            .hint_text(tr("Surface name"))
                            .char_limit(48)
                            .desired_width(360.),
                    );
                    let key = opts.custom.trim();
                    if !key.is_empty() && surfaces::art(key).is_none() {
                        next = Some(key.to_owned())
                    }
                }
                let used = next
                    .as_ref()
                    .is_some_and(|key| bank.mats.iter().any(|m| m.key.eq_ignore_ascii_case(key)));
                if used {
                    caption(ui, tr("This surface is already in your profile."))
                }
                overline(ui, tr("LIFT-OFF RANGE (LOD)"));
                amount(ui, "new-mat-level", &mut opts.level, 1..=10, 1, "", true);
                ui.horizontal(|ui| {
                    if primary(
                        ui,
                        tr("ADD"),
                        next.is_some() && !used && bank.mats.len() < 64,
                    ) {
                        pick = next.map(|key| Decision::Add(key, opts.level));
                        ui.close()
                    }
                    if command(ui, tr("CANCEL")).clicked() {
                        ui.close()
                    }
                });
            });
        if modal.should_close() {
            self.picker = None
        }
        pick
    }
}
use crate::{
    catalog::{Change, Control, Value, calibration::surfaces::Setting},
    product::Preference,
};

impl App {
    pub(super) fn surface_page(&mut self, ui: &mut Ui, p: &Product, spec: &Spec) {
        let pid = p.pid;
        let offline = self.product.preview
            || self.catalog_preview(pid)
            || self.hardware.selected != Some(pid)
            || !p.controls.contains(&Control::Surface)
            || !self.hardware.connected.contains(&pid);
        let live = (!offline)
            .then(|| {
                self.hardware
                    .readings
                    .iter()
                    .find(|(c, ..)| *c == Control::Surface)
            })
            .flatten()
            .map(|(_, r, _)| r.clone());
        let previous = match &live {
            Some(Ok(Value::Mat(v))) => Some(*v),
            _ => None,
        };
        let (mut bank, stored) = self
            .library
            .products
            .get(&p.model)
            .and_then(|ps| ps.preferences.get(&ps.selected))
            .and_then(|s| s.get(surfaces::KEY))
            .and_then(|v| match v {
                Preference::Surfaces(b) => Some(((**b).clone(), b.validate(p.model).ok()?)),
                _ => None,
            })
            .unwrap_or_else(|| (Bank::default(), Setting::Automatic));
        let live_level = previous.and_then(|value| spec.lift_level(value));
        let direct_level = spec
            .direct_lift()
            .then_some(live_level.unwrap_or(INITIAL_LEVEL));
        let detected = previous.is_some_and(|v| {
            v != Setting::Automatic
                && stored == Setting::Automatic
                && (bank.mats.is_empty() || spec.direct_lift())
        });
        match self.product.surfaces.dialog(
            ui.ctx(),
            self.pending.is_some(),
            previous == Some(Setting::Automatic),
        ) {
            Some(Step::Start(mat)) => {
                let timed = surfaces::art(&mat.key).is_some();
                let (handle, request) = Request::new(pid, mat);
                self.send(Job::SampleSurface(request));
                if self.pending.is_some() {
                    self.product.surfaces.calibrating = Some(Calibration::Moving(handle, timed));
                }
                return;
            }
            Some(Step::Accept(mat)) => {
                bank.select(Some(bank.mats.len()));
                bank.mats.push(mat);
                self.save_surface(p, bank, true, previous);
                return;
            }
            None => {}
        }
        let mut action = None;
        let reading = self.hardware.reading == Some(pid);
        let busy = reading
            || self.product.surfaces.calibrating.is_some()
            || self.pending.is_some()
            || self.confirmation.is_some();
        scroll_page(ui, (pid, "mat-calibration"), |ui| {
            Frame::new()
                .inner_margin(Margin::symmetric(20, 0))
                .show(ui, |ui| {
                    // This dedicated panel bypasses the generic settings footer,
                    // including its read and retry controls.
                    if !offline && !reading {
                        ui.horizontal_wrapped(|ui| {
                            if primary(ui, tr("Read controls"), !busy) {
                                self.send(Job::Inspect(pid));
                            }
                            if previous.is_none() {
                                self.device_report_button(ui, Some(pid));
                            }
                        });
                    }
                    if offline {
                        caption(ui, tr("Editing this profile locally."))
                    } else if reading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            caption(ui, tr("Reading device settings…"));
                        });
                    } else if let Some(Err(error)) = live {
                        caption(
                            ui,
                            trf!("Sensor unavailable. Changes stay in the local profile. {0}", crate::i18n::notice(error)),
                        )
                    } else if previous.is_none() {
                        if !self.hardware.message.is_empty() {
                            caption(ui, crate::i18n::notice(&self.hardware.message));
                        }
                        caption(
                            ui,
                            tr("Changes stay in this profile until you read the mouse controls."),
                        )
                    } else if spec.direct_lift()
                        || (previous == Some(Setting::Automatic) && stored == Setting::Automatic)
                    {
                        caption(
                            ui,
                            live_level.map_or_else(
                                || tr("The mouse is using automatic tracking.").to_owned(),
                                |n| trf!("The mouse is using lift-off level {0}/10.", n),
                            ),
                        )
                    } else if previous.is_some_and(|v| v != stored) && !detected {
                        caption(
                            ui,
                            tr("The saved surface differs from the mouse. Select a card to apply it."),
                        );
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        action = self.product.surfaces.page(ui, &bank, detected, direct_level)
                    });
                });
        });
        if let Some(a) = self.product.surfaces.pick(ui.ctx(), spec, &bank) {
            action = Some(a)
        }
        let Some(action) = action.filter(|_| !busy) else {
            return;
        };
        let mut apply = true;
        match action {
            Decision::Select(i) => bank.select(i),
            Decision::Remove(i) => {
                apply = bank.selected == Some(i);
                bank.remove(i)
            }
            Decision::Lift(level) => {
                if let Some(i) = bank.selected {
                    bank.mats[i].level = level
                } else if spec.direct_lift() {
                    bank.manual = Some(level);
                }
            }
            Decision::Add(key, level) => {
                let sample = if spec.laser() {
                    bank.mats
                        .iter()
                        .find(|m| surfaces::art(&m.key).is_some())
                        .and_then(|m| m.sample)
                } else {
                    None
                };
                let mat = Mat { key, level, sample };
                if surfaces::art(&mat.key).is_none() || spec.laser() && mat.sample.is_none() {
                    if offline || previous.is_none() {
                        self.info(
                            "Connect the mouse and read its sensor to calibrate this surface.",
                        );
                        return;
                    }
                    self.request_sample(mat, previous.unwrap());
                    return;
                }
                bank.select(Some(bank.mats.len()));
                bank.mats.push(mat);
            }
        }
        self.save_surface(p, bank, apply, previous);
    }
    fn save_surface(&mut self, p: &Product, bank: Bank, apply: bool, previous: Option<Setting>) {
        let next = match bank.validate(p.model) {
            Ok(setting) => setting,
            Err(e) => {
                self.msg = e.to_string();
                return;
            }
        };
        let mut lib = self.library.clone();
        let ps = lib.products.entry(p.model).or_default();
        ps.preferences
            .entry(ps.selected.clone())
            .or_default()
            .insert(surfaces::KEY.into(), Preference::Surfaces(Box::new(bank)));
        let value = Value::Mat(next);
        let key = crate::catalog::saved::setting_key(Control::Surface);
        if apply {
            let entries = ps.settings.entry(ps.selected.clone()).or_default();
            for route in PRODUCTS
                .values()
                .filter(|v| v.model == p.model && v.controls.contains(&Control::Surface))
            {
                entries
                    .entry(route.pid)
                    .or_default()
                    .insert(key.clone(), value);
            }
        }
        if lib != self.library && !self.update_library(lib) {
            return;
        }
        if !apply {
            return;
        }
        if let Some((_, _, draft)) = self
            .hardware
            .readings
            .iter_mut()
            .find(|(c, ..)| *c == Control::Surface)
        {
            *draft = Some(value)
        }
        if let Some(was) = previous
            && was != next
        {
            self.send(Job::Change(Change {
                pid: p.pid,
                control: Control::Surface,
                previous: Value::Mat(was),
                next: value,
            }));
        }
    }
}
use surfaces::{Handle, Request};
enum Calibration {
    Prepare(Mat),
    Moving(Handle, bool),
    Result(Mat),
}
enum Step {
    Start(Mat),
    Accept(Mat),
}
impl Editor {
    fn dialog(&mut self, ctx: &Context, busy: bool, ready: bool) -> Option<Step> {
        let stage = self.calibrating.as_mut()?;
        let mut command_step = None;
        let panel = Modal::new(Id::new("calibrate-mouse-mat")).show(ctx, |ui| {
            ui.set_width(420.);
            heading(ui, tr("CALIBRATE SURFACE"));
            match stage {
                Calibration::Prepare(mat) => {
                    ui.label(trf!("Place the mouse on {0}. Click Start and move the mouse in a zigzag across the surface without lifting it.", surfaces::name(&mat.key)));
                    if surfaces::art(&mat.key).is_some() {
                        ui.label(tr("The sample takes five seconds."));
                    } else {
                        ui.label(tr("Click Finish when you have covered the surface."));
                    }
                    caption(
                        ui,
                        tr("This temporarily enables calibration. Default tracking returns when the measurement ends. Choose Save to use your result."),
                    );
                    if primary(ui, tr("START"), ready && !busy) {
                        command_step = Some(Step::Start(mat.clone()))
                    }
                }
                Calibration::Moving(handle, timed) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(75));
                    let phase = handle.phase();
                    ui.label(match phase {
                        0 => tr("Waiting for the sensor…"),
                        1 => tr("Keep moving the mouse across the surface."),
                        2 => tr("Move the mouse more slowly."),
                        _ => tr("Checking the sample…"),
                    });
                    if !*timed && primary(ui, tr("FINISH"), matches!(phase, 1 | 2)) {
                        handle.finish()
                    }
                }
                Calibration::Result(mat) => {
                    ui.label(trf!("Calibration complete for {0}.", surfaces::name(&mat.key)));
                    if busy {
                        ui.label(tr("Checking the mouse…"));
                    }
                    if primary(ui, tr("SAVE"), ready && !busy) {
                        command_step = Some(Step::Accept(mat.clone()));
                        ui.close()
                    }
                }
            }
            if command(ui, tr("CANCEL")).clicked() {
                ui.close()
            }
        });
        if panel.should_close() {
            self.calibrating = None;
            if !matches!(command_step, Some(Step::Accept(_))) {
                return None;
            }
        }
        command_step
    }
}
impl App {
    fn request_sample(&mut self, mat: Mat, previous: Setting) {
        if previous != Setting::Automatic {
            self.info("Select Default first. Your current surface will stay in the profile.");
            return;
        }
        self.product.surfaces.calibrating = Some(Calibration::Prepare(mat));
    }
    pub(in crate::ui) fn guard_mat(&mut self, ctx: &Context) {
        if self.product.surfaces.calibrating.is_some()
            && (self.page != Screen::Product
                || !ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
                || self.product.pid != self.hardware.selected
                || self.product.pid.is_none_or(|id| {
                    !self.hardware.connected.contains(&id)
                        || self.catalog_preview(id)
                        || PRODUCTS[&id].tabs().get(self.product.section) != Some(&"Calibration")
                }))
        {
            self.product.surfaces.calibrating = None;
        }
    }
    pub(in crate::ui) fn mat_result(&mut self, pid: u16, result: Result<Mat, String>) {
        if self.hardware.selected == Some(pid) {
            self.hardware.queue_read(pid);
        }
        if self.product.pid != Some(pid)
            || !matches!(
                self.product.surfaces.calibrating,
                Some(Calibration::Moving(..))
            )
        {
            return;
        }
        self.product.surfaces.calibrating = None;
        match result {
            Ok(mat) => self.product.surfaces.calibrating = Some(Calibration::Result(mat)),
            Err(error) => self.info(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(frame: &FullOutput, text: &str) -> Option<Pos2> {
        frame.shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
    }

    #[test]
    fn surface_cards_can_retry_one_read_without_starting_calibration() {
        use crate::catalog::units::Unit;
        use crate::ui::reconnect::workflows::editor;
        use crate::worker::Reply;

        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let draw = |app: &mut App, p: &Product, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 700.))),
                    ..Default::default()
                },
                |ui| app.surface_page(ui, p, surfaces::spec(p.model).unwrap()),
            )
        };
        for p in PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&Control::Surface))
        {
            let pid = p.pid;
            let unit = Unit::new(pid, b"mat test", 1);
            let (mut app, script) = editor(&ctx, &dir, unit);
            app.open_product(pid);
            app.poll_controls(&ctx);
            let Some((id, Job::Inspect(first), Some(arrival))) = script.next_request() else {
                panic!("No initial sensor read for {pid:04X}")
            };
            assert_eq!((first, arrival), (pid, unit));
            script.deliver(
                Some(id),
                Reply::Controls(pid, Ok(vec![(Control::Surface, Err("timeout".into()))])),
            );
            app.replies();
            let frame = draw(&mut app, p, vec![]);
            let pos = label(&frame, "Read controls")
                .unwrap_or_else(|| panic!("Missing retry for {pid:04X}"));
            let click = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            draw(&mut app, p, vec![Event::PointerMoved(pos), click(true)]);
            assert!(script.next_request().is_none());
            draw(&mut app, p, vec![click(false)]);
            let Some((id, Job::Inspect(retry), Some(arrival))) = script.next_request() else {
                panic!("No retry for {pid:04X}")
            };
            assert_eq!((retry, arrival), (pid, unit));
            script.deliver(
                Some(id),
                Reply::Controls(
                    pid,
                    Ok(vec![(Control::Surface, Ok(Value::Mat(Setting::Automatic)))]),
                ),
            );
            app.replies();
            let ready = draw(&mut app, p, vec![]);
            assert!(label(&ready, "The mouse is using automatic tracking.").is_some());
            app.product.preview = true;
            assert!(label(&draw(&mut app, p, vec![]), "Read controls").is_none());
            assert!(script.next_request().is_none());
        }
    }

    #[test]
    fn lift_off_is_direct_on_cobra_and_staged_in_the_viper_mini_picker() {
        for model in [0xa3, 0x8a] {
            let ctx = Context::default();
            let spec = surfaces::spec(model).unwrap();
            let bank = Bank::default();
            let mut editor = Editor::default();
            let mut draw = |events| {
                let mut action = None;
                let output = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        events,
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1030., 700.))),
                        ..Default::default()
                    },
                    |ui| {
                        let level = spec.direct_lift().then_some(INITIAL_LEVEL);
                        action = editor.page(ui, &bank, false, level);
                        if let Some(a) = editor.pick(ui.ctx(), spec, &bank) {
                            action = Some(a);
                        }
                    },
                );
                (output, action)
            };
            let (initial, opening) = draw(vec![]);
            assert!(opening.is_none());
            assert_eq!(label(&initial, "Use this level").is_some(), model == 0xa3);
            let mut click = |pos| {
                let button = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                assert!(
                    draw(vec![Event::PointerMoved(pos), button(true)])
                        .1
                        .is_none()
                );
                let (_, decision) = draw(vec![button(false)]);
                (draw(vec![]).0, decision)
            };
            let frame = if model == 0x8a {
                let (picker, added) = click(label(&initial, "ADD A SURFACE").unwrap());
                assert!(added.is_none());
                let (selected, chosen) = click(label(&picker, "RAZER ACARI").unwrap());
                assert!(chosen.is_none());
                selected
            } else {
                initial
            };
            // Compact numeric fields place endpoint labels above the rail.
            let (edited, change) = click(label(&frame, "10").unwrap() + vec2(0., 25.));
            if model == 0xa3 {
                assert!(matches!(change, Some(Decision::Lift(10))));
            } else {
                assert!(change.is_none());
                let (_, added) = click(label(&edited, "ADD").unwrap());
                assert!(matches!(added, Some(Decision::Add(key, 10)) if key == "acari"));
            }
        }
    }
}
