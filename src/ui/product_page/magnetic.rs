//! Device calibration is separate from profile settings. No switch starts
//! measuring when a tab opens, a profile changes or a saved file is imported.
use super::*;
use crate::catalog::onboard::actuation::magnetic::{
    self as sensor, Guide, Kind, Mark, Outcome, Reply, Request, Step, Switch, Table, Update,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

#[derive(Default, Clone, Copy, PartialEq)]
enum Dialog {
    #[default]
    Closed,
    Select,
    Start,
    Generic,
    SwitchReset,
    Reset,
    Finished,
}
#[derive(Default)]
pub(super) struct Editor {
    table: Option<Table>,
    selected: BTreeSet<u8>,
    drag: Option<(Pos2, BTreeSet<u8>)>,
    pending: bool,
    guide: Option<Guide>,
    heartbeat: Option<Instant>,
    phase: Option<Update>,
    marks: BTreeMap<u8, Mark>,
    prompt: Dialog,
    time: u8,
    message: String,
    types: usize,
    travel: u8,
    stopping: bool,
    changing_switch: bool,
    failed: bool,
}
impl Editor {
    pub(super) fn calibrating(&self) -> bool {
        self.guide.is_some() || self.prompt == Dialog::Select
    }
    fn poll(&mut self, ctx: &Context) {
        let Some(ch) = &self.guide else {
            return;
        };
        if self
            .heartbeat
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(350))
        {
            ch.send(Step::Alive);
            self.heartbeat = Some(Instant::now());
        }
        for update in ch.drain() {
            match update {
                Update::Time(n) => self.time = n,
                Update::Key(id, m) => {
                    self.marks.insert(id, m);
                }
                other => self.phase = Some(other),
            }
        }
        ctx.request_repaint_after(Duration::from_millis(34));
    }
    fn command(&mut self, step: Step) {
        if let Some(ch) = &self.guide {
            ch.send(step);
            self.phase = None;
            self.stopping = matches!(step, Step::Cancel | Step::Save);
        }
    }
    fn running(&self) -> bool {
        self.guide.is_some()
    }
    fn good(&self) -> usize {
        self.marks.values().filter(|&&m| m == Mark::Good).count()
    }
    fn selected_label(&self, p: &Product) -> String {
        p.layout()
            .buttons
            .iter()
            .find(|b| sensor::address(p, b).is_some_and(|v| self.selected.contains(&v)))
            .map(|v| input_caption(&v.label))
            .unwrap_or_default()
    }
    fn read_selected(&mut self, ctx: &Context, p: &Product) {
        let key = ctx.input(|input| {
            input.events.iter().find_map(|v| match v {
                Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat: false,
                    ..
                } => crate::recorder::usage(physical_key.unwrap_or(*key)),
                _ => None,
            })
        });
        if let Some(usage) = key
            && let Some(id) = p.layout().buttons.iter().find_map(|b| {
                let binding = defaults::binding(p.model, &b.id, false)?;
                (binding.kind == crate::bindings::ActionKind::Shortcut
                    && binding.mods == 0
                    && binding.value == u16::from(usage))
                .then(|| sensor::address(p, b))
                .flatten()
            })
        {
            self.selected = BTreeSet::from([id]);
        }
    }
    fn monitor(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        images: &mut photos::Photos,
        single: bool,
        allowed: bool,
    ) {
        let eligible = p
            .layout()
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| sensor::address(p, b).is_some())
            .collect::<Vec<_>>();
        let keys = || {
            eligible
                .iter()
                .map(|(i, b)| (*i, sensor::address(p, b).unwrap()))
        };
        if !single {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(allowed, Button::new(tr("Select All Keys")))
                    .clicked()
                {
                    self.selected = keys().map(|(_, id)| id).collect();
                }
                if ui
                    .add_enabled(allowed, Button::new(tr("Deselect All Keys")))
                    .clicked()
                {
                    self.selected.clear();
                }
                caption(
                    ui,
                    trf!("{0} of {1} selected", self.selected.len(), eligible.len()),
                );
            });
        }
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, (w * 0.335).clamp(155., 305.)), Sense::hover());
        let mut board = boards::Board::illustrated(ui, p.model, r, &eligible, images);
        let (drag, add) = if allowed && !single {
            board.drag_selection(ui, r, keys(), &mut self.selected, &mut self.drag)
        } else {
            self.drag = None;
            (false, false)
        };
        let mut pick = None;
        for (index, b) in eligible {
            let id = sensor::address(p, b).unwrap();
            let checked = self.selected.contains(&id);
            let done = self
                .table
                .as_ref()
                .is_some_and(|t| t.calibrated.contains(&id));
            let color = match self.marks.get(&id) {
                Some(Mark::Down) => Color32::YELLOW,
                Some(Mark::Good) => GREEN,
                Some(Mark::Failed) => Color32::LIGHT_RED,
                None if done => GREEN,
                None => SOFT,
            };
            let tip = format!(
                "{} · {}",
                input_caption(&b.label),
                match self.marks.get(&id) {
                    Some(Mark::Good) => tr("Measured"),
                    Some(Mark::Down) => tr("Measuring"),
                    Some(Mark::Failed) => tr("Try again"),
                    None if done => tr("Calibrated"),
                    _ => tr("Factory"),
                }
            );
            let stype = self.table.as_ref().and_then(|t| t.types.get(&id));
            let tip = match stype {
                Some(Switch::Razer) => trf!("{0} · Razer · 4.0 mm", tip),
                Some(Switch::Generic(v)) => {
                    trf!(
                        "{0} · Generic · {1} mm",
                        tip,
                        format_args!("{:.1}", f32::from(*v) / 10.)
                    )
                }
                None => tip,
            };
            if !board.contains(index) {
                if ui
                    .add_enabled(
                        allowed,
                        Button::selectable(checked, input_caption(&b.label)),
                    )
                    .on_hover_text(tip)
                    .clicked()
                {
                    pick = Some(id);
                }
                continue;
            }
            let shape = board.bounds(index);
            let (hover, clicked) = board.draw_key(
                ui,
                index,
                true,
                checked,
                tip,
                matches!(self.marks.get(&id), Some(Mark::Down)),
            );
            if allowed && clicked && !drag {
                pick = Some(id);
            }
            if board.labels() {
                let label = keycap_line(
                    ui,
                    &input_caption(&b.label),
                    shape.width(),
                    Some(&b.label),
                    if hover || checked { GREEN } else { INK },
                );
                ui.painter()
                    .with_clip_rect(ui.clip_rect().intersect(shape))
                    .galley(shape.center() - label.size() * 0.5, label, INK);
            }
            if (done || self.marks.contains_key(&id))
                && let Some(m) = board.marker(index)
            {
                ui.painter().circle_filled(m, 3., color);
            }
        }
        if let Some(id) = pick {
            if single || !add {
                self.selected.clear();
            }
            if !self.selected.insert(id) {
                self.selected.remove(&id);
            }
        }
    }
    fn session(&mut self, pid: u16, switch: Option<Switch>) -> Option<Request> {
        let (request, channel) =
            Request::start(pid, self.table.clone()?, self.selected.clone(), switch);
        self.guide = Some(channel);
        self.changing_switch = switch.is_some();
        self.time = 0;
        self.phase = None;
        self.heartbeat = None;
        self.marks.clear();
        self.stopping = false;
        self.types = 0;
        self.prompt = Dialog::Closed;
        Some(request)
    }
    fn single(
        &mut self,
        ctx: &Context,
        p: &Product,
        images: &mut photos::Photos,
    ) -> Option<Request> {
        let selecting = self.prompt == Dialog::Select;
        let completed = self.prompt == Dialog::Finished;
        if !self.running() && !selecting && !completed {
            return None;
        }
        if selecting {
            self.read_selected(ctx, p);
        }
        let mut request = None;
        let mut close = false;
        let modal = Modal::new(Id::new("single-switch")).show(ctx, |ui| {
            ui.set_width(770.);
            ui.vertical_centered(|ui| {
                heading(ui, tr("Keyboard Switch Calibration"));
                ui.separator();
                let step = if selecting {
                    1
                } else if self.phase == Some(Update::Top) || completed {
                    3
                } else {
                    2
                };
                let (r, _) = ui.allocate_exact_size(vec2(280., 44.), Sense::hover());
                let c = r.center();
                ui.painter().line_segment([c - vec2(104., 0.), c + vec2(104., 0.)], Stroke::new(2., EDGE));
                for n in 1..=3 {
                    let pt = c + vec2((n as f32 - 2.) * 104., 0.);
                    ui.painter().circle_filled(pt, 13., if step >= n { GREEN } else { SOFT });
                    text(ui, pt, Align2::CENTER_CENTER, n, 14., BG);
                }
                if completed {
                    ui.heading(tr("Calibration successful"));
                    ui.label(trf!("{0} is calibrated.", self.selected_label(p)));
                    close = primary(ui, tr("DONE"), true);
                    return;
                }
                heading(ui, tr("Switch Calibration Mode"));
                if selecting {
                    self.monitor(ui, p, images, true, true);
                }
                let name = self.selected_label(p);
                ui.label(RichText::new(if name.is_empty() { "—" } else { &name }).color(GREEN).size(28.));
                ui.label(if selecting {
                    tr("Press the key you want to calibrate or click it on the keyboard. Then select Next.")
                } else if self.stopping {
                    tr("Restoring keyboard operation…")
                } else {
                    match self.phase {
                        Some(Update::Bottom) => tr("Hold the selected key all the way down and click Next. Keep holding it until asked to release."),
                        Some(Update::Top) => tr("Fully release the selected key, then click Next. Leave the key untouched."),
                        _ => tr("Calibrating…"),
                    }
                });
                if self.running() && self.time > 0 {
                    caption(ui, trf!("Calibration cancels after {0} s of inactivity.", self.time));
                }
                ui.add_space(12.);
                ui.horizontal(|ui| {
                    if command(ui, tr("CANCEL")).clicked() {
                        close = true;
                    }
                    let can_next = if selecting { self.selected.len() == 1 } else { self.phase.is_some() };
                    if primary(ui, tr("NEXT"), can_next && !self.stopping) {
                        if selecting {
                            request = self.session(p.pid, None)
                        } else if self.phase == Some(Update::Bottom) {
                            self.command(Step::Next)
                        } else if self.phase == Some(Update::Top) {
                            self.command(Step::Save)
                        }
                    }
                });
            });
        });
        if (close || modal.should_close()) && !self.stopping {
            self.command(Step::Cancel);
            self.prompt = Dialog::Closed;
        }
        request
    }
}
impl Editor {
    fn group(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        images: &mut photos::Photos,
        live: bool,
    ) -> Option<Request> {
        let mut request = None;
        let unlocked = live && !self.pending && self.table.is_some();
        let total = p
            .layout()
            .buttons
            .iter()
            .filter(|b| sensor::address(p, b).is_some())
            .count();
        let count = self.table.as_ref().map_or(0, |t| t.calibrated.len());
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                heading(ui, tr("Calibration Status"));
                if self.running() {
                    ui.label(trf!(
                        "{0} of {1} measured",
                        self.good(),
                        self.selected.len()
                    ));
                } else if self.table.is_some() {
                    ui.label(if count == 0 {
                        tr("Factory Calibrated").into()
                    } else {
                        trf!("{0} of {1} calibrated", count, total)
                    });
                }
                if self.pending && !self.stopping && self.time > 0 {
                    let left = self.time;
                    ui.colored_label(
                        if left <= 15 { Color32::YELLOW } else { SOFT },
                        trf!("Session cancels after {0} s of inactivity", left),
                    );
                }
            });
            self.monitor(ui, p, images, false, !self.pending);
        });
        card(ui, |ui| {
            heading(ui, tr("Keyboard Switch"));
            if !self.pending
                && let Some(tab) =
                    option_strip(ui, &[tr("Calibrate Keys"), tr("Switch Type")], self.types)
            {
                self.types = tab;
            }
            if self.running() {
                if self.stopping || self.phase.is_none() {
                    ui.spinner();
                    ui.label(if self.stopping {
                        tr("Checking the keyboard…")
                    } else {
                        tr("Starting calibration…")
                    });
                } else {
                    ui.label(tr("Hold each selected key down for half a second, then let go. Stop to save your measurements."));
                    let down = self.marks.values().any(|m| *m == Mark::Down);
                    if let Some((id, _)) = self.marks.iter().find(|(_, v)| **v == Mark::Failed) {
                        let name = p
                            .layout()
                            .buttons
                            .iter()
                            .find(|b| sensor::address(p, b) == Some(*id))
                            .map_or_else(
                                || tr("the highlighted key").to_owned(),
                                |b| input_caption(&b.label),
                            );
                        ui.colored_label(
                            Color32::LIGHT_RED,
                            trf!("Try {0} again. Press fully before releasing.", name),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        if command(ui, tr("CANCEL")).clicked() {
                            self.command(Step::Cancel);
                        }
                        if primary(
                            ui,
                            tr("STOP CALIBRATION"),
                            !down
                                && self.good() > 0
                                && (!self.changing_switch || self.good() == self.selected.len()),
                        ) {
                            self.command(Step::Save);
                        }
                    });
                }
                return;
            }
            let selected = !self.selected.is_empty() && unlocked;
            if self.types == 0 {
                ui.label(tr("Select the keys you want to calibrate."));
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, tr("START CALIBRATION"), unlocked) {
                        if self.selected.is_empty() {
                            self.selected = p
                                .layout()
                                .buttons
                                .iter()
                                .filter_map(|b| sensor::address(p, b))
                                .collect();
                        }
                        self.prompt = Dialog::Start;
                    }
                    if ui
                        .add_enabled(unlocked && count > 0, Button::new(tr("RESET ALL")))
                        .clicked()
                    {
                        self.prompt = Dialog::Reset;
                    }
                });
                caption(
                    ui,
                    tr(
                        "Hold each selected key for half a second and release it. Changes are saved when you stop.",
                    ),
                );
            } else {
                ui.label(tr(
                    "Select the switches you replaced, then choose the type.",
                ));
                let current = self.table.as_ref().and_then(|t| {
                    let first = *t.types.get(self.selected.first()?)?;
                    self.selected
                        .iter()
                        .all(|id| t.types.get(id) == Some(&first))
                        .then_some(first)
                });
                ui.add_enabled_ui(selected, |ui| {
                    if ui
                        .radio(current == Some(Switch::Razer), "Razer   ·   4.0 mm")
                        .clicked()
                        && current != Some(Switch::Razer)
                    {
                        request = Some(Request::switches(
                            p.pid,
                            self.table.clone().unwrap(),
                            self.selected.clone(),
                            Switch::Razer,
                        ));
                    }
                    let mm = if let Some(Switch::Generic(n)) = current {
                        Some(n)
                    } else {
                        None
                    };
                    if ui
                        .radio(
                            mm.is_some(),
                            mm.map_or_else(
                                || tr("Generic").to_string(),
                                |n| {
                                    trf!(
                                        "Generic   ·   {0} mm",
                                        format_args!("{:.1}", f32::from(n) / 10.)
                                    )
                                },
                            ),
                        )
                        .clicked()
                    {
                        self.travel = mm.unwrap_or(40);
                        self.prompt = Dialog::Generic;
                    }
                });
                let any = self
                    .table
                    .as_ref()
                    .is_some_and(|t| t.types.values().any(|&v| v != Switch::Razer));
                if ui
                    .add_enabled(any && unlocked, Button::new(tr("RESET ALL SWITCH TYPES")))
                    .clicked()
                {
                    self.prompt = Dialog::SwitchReset;
                }
            }
        });
        let Some(table) = self.table.clone() else {
            return request;
        };
        let prompt = self.prompt;
        if prompt == Dialog::Closed || self.pending {
            return request;
        }
        let mut close = false;
        let modal = Modal::new(Id::new("magnetic-review")).show(ui.ctx(), |ui| {
            ui.set_width(464.);
            let n = self.selected.len();
            let confirm = match prompt {
                Dialog::Generic => {
                    heading(ui, tr("Generic Switch"));
                    ui.label(tr("Set the full travel for the replacement switches."));
                    let mut mm = f32::from(self.travel) / 10.;
                    ui.add(Slider::new(&mut mm, 2.0..=4.0).step_by(0.1).suffix(" mm"));
                    self.travel = (mm * 10.).round() as u8;
                    ui.label(trf!("Calibrate all {0} selected switches. Cancel restores the previous switch types.", n));
                    tr("CALIBRATE")
                }
                Dialog::Start => {
                    heading(ui, tr("Keyboard Switch Calibration"));
                    ui.label(trf!("Measure {0} switches. Normal typing pauses during calibration. Use the mouse to stop and save, or cancel to discard.", n));
                    tr("START")
                }
                Dialog::Reset => {
                    heading(ui, tr("Reset All"));
                    ui.label(tr("Remove all saved calibration measurements on this keyboard? This restores factory calibration."));
                    tr("RESET ALL")
                }
                Dialog::SwitchReset => {
                    heading(ui, tr("Reset All Switch Types"));
                    ui.label(tr("Set all switches back to Razer with 4.0 mm of travel?"));
                    tr("RESET")
                }
                _ => return,
            };
            ui.add_space(12.);
            ui.horizontal(|ui| {
                if command(ui, tr("CANCEL")).clicked() {
                    close = true;
                }
                if primary(ui, confirm, unlocked) {
                    close = true;
                    request = match prompt {
                        Dialog::Start => self.session(p.pid, None),
                        Dialog::Generic => self.session(p.pid, Some(Switch::Generic(self.travel))),
                        Dialog::Reset => Some(Request::reset(p.pid, table)),
                        Dialog::SwitchReset => Some(Request::switches(p.pid, table.clone(), table.types.keys().copied().collect(), Switch::Razer)),
                        _ => None,
                    };
                }
            });
        });
        if close || modal.should_close() {
            self.prompt = Dialog::Closed;
        }
        request
    }
}
impl App {
    pub(in crate::ui) fn switch_calibration_reply(
        &mut self,
        pid: u16,
        reply: Result<Reply, String>,
    ) {
        if self.hardware.selected == Some(pid) {
            self.hardware.message = reply.as_ref().map_or_else(
                |e| e.clone(),
                |r| match r.outcome {
                    Outcome::Read => String::new(),
                    Outcome::Stopped => "Calibration canceled.".into(),
                    Outcome::Saved => "Calibration saved and verified.".into(),
                    Outcome::Reset => "Factory calibration restored.".into(),
                    Outcome::Changed => "Switch type verified.".into(),
                    Outcome::TimedOut => "Calibration timed out. Start again when ready.".into(),
                },
            );
        }
        if self.product.pid != Some(pid) || !self.product.magnetic.pending {
            return;
        }
        let mut state = std::mem::take(&mut self.product.magnetic);
        state.pending = false;
        state.guide = None;
        state.phase = None;
        state.marks.clear();
        state.stopping = false;
        match reply {
            Ok(mut reply) => {
                if sensor::kind(pid) == Some(Kind::Single) {
                    self.tested_switches(pid, &mut reply.table);
                    if reply.outcome == Outcome::Saved {
                        state.prompt = Dialog::Finished;
                    }
                }
                state.table = Some(reply.table);
                state.failed = false;
                state.message.clear();
            }
            Err(e) => {
                state.table = None;
                state.failed = true;
                state.message = e;
            }
        }
        self.product.magnetic = state;
    }
    fn keyboard_is_live(&self, ctx: &Context, pid: u16) -> bool {
        !self.stopped
            && !self.closing
            && !self.product.preview
            && !self.catalog_preview(pid)
            && self.hardware.connected.contains(&pid)
            && self.hardware.selected == Some(pid)
            && self.page == Screen::Product
            && PRODUCTS[&pid].tabs().get(self.product.section) == Some(&"Calibration")
            && ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
    }
    pub(in crate::ui) fn guard_switch_calibration(&mut self, ctx: &Context) {
        if self.product.calibrating_switch()
            && self
                .product
                .pid
                .is_none_or(|pid| !self.keyboard_is_live(ctx, pid))
        {
            self.product.magnetic = Editor::default();
        }
    }
    pub(super) fn magnetic_calibration(&mut self, ui: &mut Ui, p: &Product, kind: Kind) {
        let live = self.keyboard_is_live(ui.ctx(), p.pid);
        let state = &mut self.product.magnetic;
        state.poll(ui.ctx());
        let free = live && self.pending.is_none() && !self.hardware.pending_read(p.pid);
        let mut action = None;
        scroll_page(ui, ("magnetic", p.pid), |ui| {
            ui.add_space(18.);
            ui.vertical_centered(|ui| {
                ui.set_max_width(1050.);
                if kind == Kind::Single {
                    card(ui, |ui| {
                        heading(ui, tr("Keyboard Switch Calibration"));
                        ui.label(tr("Select an individual analog key and measure its full travel."));
                        state.monitor(ui, p, &mut self.boards, true, free && state.prompt == Dialog::Closed);
                        ui.horizontal_wrapped(|ui| {
                            if primary(ui, tr("CALIBRATE"), free && state.table.is_some()) {
                                state.prompt = Dialog::Select;
                            }
                            if let Some(t) = &state.table {
                                caption(ui, trf!("{0} calibrated on this keyboard in UnSynapsed", t.calibrated.len()));
                            }
                        });
                        caption(ui, tr("Normal typing pauses while the switch is measured. Use the mouse to continue or cancel."));
                    });
                    action = state.single(ui.ctx(), p, &mut self.boards);
                } else {
                    action = state.group(ui, p, &mut self.boards, free);
                }
                if !live {
                    caption(ui, tr("Connect the keyboard and open its live settings to calibrate."));
                }
                if state.failed {
                    ui.label(notice(&state.message));
                    if primary(ui, tr("READ AGAIN"), free) {
                        state.failed = false;
                        self.hardware.queue_read(p.pid);
                    }
                }
            });
        });
        if free
            && state.table.is_none()
            && !state.failed
            && !state.pending
            && !self.hardware.pending_read(p.pid)
        {
            action = Some(Request::inspect(p.pid));
        }
        if free && let Some(request) = action {
            self.send(Job::CalibrateKeys(Box::new(request)));
            self.product.magnetic.pending = self.pending.is_some();
            if !self.product.magnetic.pending {
                self.product.magnetic.guide = None;
            }
        }
    }
}
