//! Endpoint edits use the pre-edit pairing, including across intervening
//! delays, other held inputs and nested loops.
use super::*;
use Step::*;
use events::{Pairs, mouse_delta};

const BUTTON_NAMES: [&str; 5] = [
    "Left Click",
    "Right Click",
    "Scroll Click",
    "Mouse Button 4",
    "Mouse Button 5",
];
pub(super) fn button_name(bit: u8) -> &'static str {
    BUTTON_NAMES
        .get(bit.trailing_zeros() as usize)
        .copied()
        .unwrap_or("Other button")
}
fn mouse_options() -> impl Iterator<Item = (&'static str, Step)> {
    BUTTON_NAMES
        .into_iter()
        .enumerate()
        .map(|(n, name)| (name, Buttons(1 << n)))
        .chain([
            ("Double Click", DoubleClick(true)),
            ("Scroll Left", HorizontalWheel(false)),
            ("Scroll Right", HorizontalWheel(true)),
            ("Scroll Up", Wheel(true)),
            ("Scroll Down", Wheel(false)),
        ])
}
fn mouse_at(steps: &[Step], at: usize) -> u8 {
    steps[..at]
        .iter()
        .rev()
        .find_map(|s| if let Buttons(b) = s { Some(*b) } else { None })
        .unwrap_or(0)
}
fn replace_mouse(steps: &mut Vec<Step>, i: usize, step: Step, pairs: &Pairs) -> Result<usize> {
    let (start, end, old) = match steps[i] {
        Wheel(_) | HorizontalWheel(_) | MouseEdge(..) => (i, i, 0),
        UnassignedMouse(_) | DoubleClick(_) if pairs.other[i].is_none() => (i, i, 0),
        _ => {
            let pair = pairs
                .block(i)
                .context("Choose a complete mouse press and release pair.")?;
            let bit = mouse_delta(steps, i).map_or(0, |d| d.0);
            (pair.start, pair.end - 1, bit)
        }
    };
    let new = if let Buttons(bit) = step { bit } else { 0 };
    let single = matches!(step, Wheel(_) | HorizontalWheel(_));
    let held = mouse_at(steps, start);
    ensure!(
        start != end || single || steps.len() < 100_000,
        "The timeline is full."
    );
    ensure!(
        new == old
            || held & new == 0
                && !steps[start..end]
                    .iter()
                    .any(|s| matches!(*s,Buttons(m) if m&new!=0)),
        "That button is already held during this action."
    );
    let released = match steps[end] {
        Buttons(b) => b,
        _ => mouse_at(steps, end),
    };
    if start < end {
        for s in &mut steps[start + 1..end] {
            if let Buttons(m) = s {
                *m = (*m & !old) | new;
            }
        }
    }
    if single {
        steps[start] = step;
        if end != start {
            steps.remove(end);
        }
    } else {
        let (down, up) = if new != 0 {
            (Buttons(held | new), Buttons(released))
        } else {
            (DoubleClick(true), DoubleClick(false))
        };
        steps[start] = down;
        if end == start {
            steps.insert(start + 1, up)
        } else {
            steps[end] = up;
        }
    }
    Ok(start)
}

// A shortcut must remain a sequence of ordinary, paired HID rows so it
// works with the onboard encoder as well as the local player.
fn chord(steps: &mut Vec<Step>, i: usize, key: u8, held: &[u8]) -> Result<usize> {
    let pairs = Pairs::new(steps);
    let j = pairs.other[i].context("Pair this key with its release first.")?;
    let (start, end) = (i.min(j), i.max(j));
    ensure!(
        matches!(steps[start], Down(_))
            && matches!(steps[end], Up(_))
            && pairs.depth[start] == pairs.depth[end]
            && !steps[start..end].iter().any(|s| matches!(s, Part(_))),
        "Choose a key pair in the same loop and phase."
    );
    ensure!(key != 0 && key_name(key) != "?", "Choose a key first.");
    let mut outer = Vec::new();
    for &k in held.iter().chain([&key]) {
        let already_down = steps[..start]
            .iter()
            .rev()
            .find_map(|s| match s {
                Down(v) if *v == k => Some(true),
                Up(v) if *v == k => Some(false),
                _ => None,
            })
            .unwrap_or(false);
        ensure!(
            !steps[start + 1..end]
                .iter()
                .any(|s| matches!(s, Down(v) | Up(v) if *v == k))
                && (!already_down || k != key),
            "That key is already in use here."
        );
        if !already_down && k != key && !outer.contains(&k) {
            outer.push(k);
        }
    }
    ensure!(
        steps.len() + 2 * outer.len() <= 8192,
        "This combination would exceed 8192 rows."
    );
    steps[start] = Down(key);
    steps[end] = Up(key);
    steps.splice(end + 1..end + 1, outer.iter().rev().copied().map(Up));
    steps.splice(start..start, outer.iter().copied().map(Down));
    Ok(i + outer.len())
}

fn media_choice(ui: &mut Ui, selected: &Step) -> Option<Step> {
    let mut result = None;
    for &(v, name) in MEDIA {
        if ui
            .selectable_label(*selected == Media(v), tr(name))
            .clicked()
        {
            result = Some(Media(v));
        }
    }
    ui.separator();
    overline(ui, tr("UNSYNAPSED PLAYBACK"));
    for a in crate::catalog::levels::MicAction::ALL {
        if ui
            .selectable_label(*selected == Audio(a), tr(a.name()))
            .clicked()
        {
            result = Some(Audio(a));
        }
    }
    result
}
impl App {
    pub(super) fn key_combo(&mut self, i: usize, key: u8, held: &[u8]) {
        match chord(&mut self.seq.steps, i, key, held) {
            Ok(at) => self.editor.focus_event(at),
            Err(error) => self.msg = error.to_string(),
        }
    }
    pub(super) fn replace_event(&mut self, i: usize, step: Step) {
        if i >= self.seq.steps.len() {
            return;
        }
        let pairs = Pairs::new(&self.seq.steps);
        let j = pairs.other[i];
        let steps = &mut self.seq.steps;
        match step {
            Down(k) | Up(k) => {
                let down = matches!(steps[i], Down(_));
                let old = steps[i].clone();
                steps[i] = if down { Down(k) } else { Up(k) };
                if let Some(j) = j {
                    let old_other = steps[j].clone();
                    steps[j] = if down { Up(k) } else { Down(k) };
                    if Pairs::new(steps).other[i] != Some(j) {
                        steps[i] = old;
                        steps[j] = old_other;
                        self.msg = "That key is already in use here.".into();
                    }
                }
            }
            Buttons(_) | DoubleClick(_) | Wheel(_) | HorizontalWheel(_) => {
                match replace_mouse(steps, i, step, &pairs) {
                    Ok(at) => self.editor.focus_event(at),
                    Err(error) => self.msg = error.to_string(),
                }
            }
            LoopStart(n) => {
                let at = j.map_or(i, |j| j.min(i));
                if self.editor.inline.is_some_and(|k| k == i || Some(k) == j) {
                    self.editor.input = n.to_string();
                }
                if matches!(steps[at], LoopStart(_)) {
                    steps[at] = LoopStart(n.clamp(1, Sequence::MAX_REPEATS));
                }
            }
            Audio(action) => {
                let at = j.map_or(i, |j| j.min(i));
                if let Some(end) = j.filter(|_| matches!(steps[i], Media(_))) {
                    steps.remove(end.max(i));
                }
                steps[at] = Audio(action);
                self.editor.focus_event(at);
            }
            Media(value) if matches!(steps[i], Audio(_)) => {
                steps.splice(i..=i, [Media(value), Media(0)]);
                self.editor.focus_event(i);
            }
            Media(value) => {
                let at = j.map_or(i, |j| j.min(i));
                steps[at] = Media(value);
            }
            _ => steps[i] = step,
        }
    }
    pub(super) fn insert_macro_copy(&mut self, i: usize, name: &str) {
        let steps = &mut self.seq.steps;
        if let Some(source) = self.library.macros.iter().find(|m| {
            m.name == name && m.name != self.seq.name && Some(&m.name) != self.editor.saved.as_ref()
        }) {
            let rows = match parts::call_body(steps, i, &source.steps) {
                Ok(rows) => rows.into_owned(),
                Err(e) => {
                    self.msg = e.to_string();
                    return;
                }
            };
            let count = rows.len();
            let original = steps.remove(i);
            if self.editor.insert_at_gap(&mut self.seq, i, rows) {
                self.editor.set_range(i..i + count);
            } else {
                self.seq.steps.insert(i, original);
                self.msg =
                    "Cannot insert this macro here. Check held buttons and timeline length.".into();
            }
        }
    }
    pub(super) fn begin_edit(&mut self, i: usize) {
        self.editor.focus_event(i);
        if matches!(self.seq.steps[i], Path(_)) {
            self.editor.inline = None;
            self.editor.show_properties = true;
            return;
        }
        self.editor.inline = Some(i);
        self.editor.focus_input = true;
        self.editor.capture_key = matches!(self.seq.steps[i], Down(_) | Up(_));
        self.editor.input = match &self.seq.steps[i] {
            Delay(ms) => (*ms as f64 / 1000.).to_string(),
            LoopStart(n) => n.to_string(),
            LoopEnd => Pairs::new(&self.seq.steps).other[i]
                .and_then(|j| match self.seq.steps[j] {
                    LoopStart(n) => Some(n.to_string()),
                    _ => None,
                })
                .unwrap_or_default(),
            Text(t) | RunCommand(t) => t.clone(),
            Launch { target, website } => {
                self.editor.launch_web = *website;
                target.clone()
            }
            _ => String::new(),
        };
    }
    // Block the edited macro and every saved macro that refers back to it.
    // Imported references can span multiple files or already contain a cycle.
    pub(super) fn blocked_sources(&self) -> BTreeSet<&str> {
        let mut reverse = std::collections::BTreeMap::<&str, Vec<&str>>::new();
        for m in &self.library.macros {
            for step in &m.steps {
                if let Macro(name) = step {
                    reverse.entry(name).or_default().push(&m.name);
                }
            }
        }
        let mut blocked = BTreeSet::new();
        let mut todo = vec![self.seq.name.as_str()];
        todo.extend(self.editor.saved.as_deref());
        while let Some(name) = todo.pop() {
            if blocked.insert(name)
                && let Some(parents) = reverse.get(name)
            {
                todo.extend(parents);
            }
        }
        blocked
    }
    pub(super) fn link_restriction(
        layout: Option<MacroLayout>,
        candidate: &Sequence,
        blocked: &BTreeSet<&str>,
    ) -> Option<&'static str> {
        if blocked.contains(candidate.name.as_str()) {
            return Some("This would create a circular macro reference.");
        }
        if !candidate.steps.iter().any(|s| !matches!(s, Part(_))) {
            return Some("This macro has no actions.");
        }
        if layout.is_none()
            || layout == Some(MacroLayout::Phased)
            || parts::layout(&candidate.steps).ok() != layout
        {
            return Some("Choose a macro with the same playback type.");
        }
        None
    }
    fn choose_macro(&self, ui: &mut Ui) -> Option<Step> {
        let layout = parts::layout(&self.seq.steps).ok();
        let blocked = self.blocked_sources();
        let linkable = crate::model::reuse::linkable(&self.library.macros);
        let mut picked = None;
        if self.library.macros.is_empty() {
            caption(ui, tr("Save a macro to insert its events here."));
        }
        ScrollArea::vertical().max_height(320.).show(ui, |ui| {
            let mut names = self.library.macros.iter().collect::<Vec<_>>();
            names.sort_by_key(|m| m.name.to_lowercase());
            for m in names {
                let reason = Self::link_restriction(layout, m, &blocked).or_else(|| {
                    (!linkable.contains(m.name.as_str())).then_some(
                        "Choose a unique macro with no missing, circular or unconfirmed calls.",
                    )
                });
                let response = ui.add_enabled(
                    reason.is_none(),
                    Button::selectable(false, &m.name).min_size(vec2(210., 26.)),
                );
                if let Some(reason) = reason {
                    response.on_disabled_hover_text(tr(reason));
                } else if response.clicked() {
                    picked = Some(Macro(m.name.clone()));
                }
            }
        });
        picked
    }
    pub(super) fn inline_value(
        &mut self,
        ui: &mut Ui,
        i: usize,
        at: Pos2,
        pairs: &Pairs,
    ) -> Option<(Step, u8)> {
        let original = &self.seq.steps[i].clone();
        let width = match original {
            Delay(_) | LoopStart(_) | LoopEnd => 88.,
            Up(_) | Down(_) => 160.,
            RunCommand(_) => 200.,
            _ => 210.,
        };
        let offset = match original {
            LoopStart(_) | LoopEnd => 77.,
            RunCommand(_) => 105.,
            _ => 0.,
        };
        let field = rect(at, offset, -13.5, width, 27.);
        let mut out = None;
        let mut held = 0;
        let mut open = true;
        if matches!(
            original,
            Text(_)
                | Launch { .. }
                | Macro(_)
                | LegacyMacro(_)
                | Buttons(_)
                | DoubleClick(_)
                | UnassignedMouse(_)
                | MouseEdge(..)
                | Wheel(_)
                | HorizontalWheel(_)
                | Media(_)
                | Switch(_)
                | Audio(_)
        ) {
            Popup::new(
                ui.id().with(("choose", i)),
                ui.ctx().clone(),
                field,
                ui.layer_id(),
            )
            .align(RectAlign::BOTTOM_START)
            .open_bool(&mut open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1., EDGE))
                    .inner_margin(9),
            )
            .show(|ui| {
                ui.set_width(245.);
                match original {
                    Text(_) | Launch { .. } => {
                        let launch = matches!(original, Launch { .. });
                        if launch {
                            ui.horizontal(|ui| {
                                ui.selectable_value(
                                    &mut self.editor.launch_web,
                                    false,
                                    tr("Program"),
                                );
                                ui.selectable_value(
                                    &mut self.editor.launch_web,
                                    true,
                                    tr("Website"),
                                );
                            });
                            ui.add(
                                TextEdit::singleline(&mut self.editor.input)
                                    .hint_text(tr("Program or Website"))
                                    .desired_width(240.),
                            );
                            caption(
                                ui,
                                tr("Saved as data. Macro playback won’t open this target."),
                            );
                        } else {
                            characters::field(
                                ui,
                                &mut self.editor.input,
                                characters::Limit::Macro,
                                240.,
                            );
                        }
                        ui.horizontal(|ui| {
                            if command(ui, tr("Cancel")).clicked() {
                                ui.close();
                            }
                            let v = &self.editor.input;
                            let valid = if launch {
                                v.len() <= Sequence::MAX_TEXT_BYTES
                            } else {
                                v.encode_utf16().count() <= 250
                            };
                            if primary(ui, tr("Save"), valid && !v.contains('\0')) {
                                out = Some(if launch {
                                    Launch {
                                        website: self.editor.launch_web,
                                        target: v.clone(),
                                    }
                                } else {
                                    Text(v.clone())
                                });
                            }
                        });
                    }
                    Macro(_) | LegacyMacro(_) => out = self.choose_macro(ui),
                    Switch(action) => {
                        out = ScrollArea::vertical()
                            .max_height(365.)
                            .show(ui, |ui| self.macro_target(ui, action))
                            .inner;
                    }
                    Media(_) | Audio(_) => {
                        let active = pairs.other[i].map_or(i, |j| j.min(i));
                        out = ScrollArea::vertical()
                            .max_height(360.)
                            .show(ui, |ui| media_choice(ui, &self.seq.steps[active]))
                            .inner;
                    }
                    _ => {
                        for (name, value) in mouse_options() {
                            if ui
                                .add(Button::selectable(false, name).min_size(vec2(240., 26.)))
                                .clicked()
                            {
                                out = Some(value);
                            }
                        }
                    }
                }
            });
            if out.is_some() {
                open = false;
            }
        } else {
            let mut sub = child(ui, field, ("inline", i));
            sub.painter().rect_filled(field, 0, PANEL);
            let outside = ui.input(|s| {
                s.pointer.any_pressed()
                    && s.pointer.interact_pos().is_none_or(|p| !field.contains(p))
            });
            let enter = ui.input(|s| s.key_pressed(Key::Enter) || s.key_pressed(Key::Escape));
            open = !outside && !enter;
            match *original {
                Delay(_) | LoopStart(_) | LoopEnd | RunCommand(_) => {
                    let numeric = !matches!(*original, RunCommand(_));
                    let delay = matches!(*original, Delay(_));
                    let input = &mut self.editor.input;
                    let edit = field.with_max_x(field.right() - if numeric { 19. } else { 0. });
                    let response = sub.put(
                        edit,
                        TextEdit::singleline(input)
                            .desired_width(edit.width())
                            .id(sub.id().with("entry")),
                    );
                    if std::mem::take(&mut self.editor.focus_input) {
                        response.request_focus();
                        let mut state =
                            TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
                        state.cursor.set_char_range(Some(text::CCursorRange::two(
                            text::CCursor::default(),
                            text::CCursor::new(input.chars().count()),
                        )));
                        state.store(ui.ctx(), response.id);
                    }
                    if numeric {
                        let mut delta = 0.;
                        for d in [-1i32, 1] {
                            let c = field.right_center() - vec2(9., 6. * d as f32);
                            let r = hit(
                                &mut sub,
                                Rect::from_center_size(c, vec2(17., 12.)),
                                ("step", i, d),
                            );
                            if r.clicked() {
                                delta = d as f64;
                                response.request_focus();
                            }
                            let sign = d as f32;
                            sub.painter().add(Shape::convex_polygon(
                                vec![
                                    c + vec2(-4., sign * 2.),
                                    c + vec2(4., sign * 2.),
                                    c - vec2(0., sign * 2.),
                                ],
                                if r.hovered() { GREEN } else { INK },
                                Stroke::NONE,
                            ));
                        }
                        if (!open || delta != 0.)
                            && let Ok(n) = input.trim().parse::<f64>()
                            && n.is_finite()
                        {
                            let value = if delay {
                                Delay(((n + delta * 0.1).clamp(0.0, 99999.999) * 1000.).round()
                                    as u32)
                            } else {
                                LoopStart(
                                    (n + delta).round().clamp(1., Sequence::MAX_REPEATS as f64)
                                        as u32,
                                )
                            };
                            if delta != 0. {
                                *input = match value {
                                    Delay(ms) => (ms as f64 / 1000.).to_string(),
                                    LoopStart(n) => n.to_string(),
                                    _ => unreachable!(),
                                };
                            }
                            out = Some(value);
                        }
                    } else if !open
                        && input.len() <= Sequence::MAX_TEXT_BYTES
                        && !input.contains('\0')
                    {
                        out = Some(RunCommand(input.clone()));
                    }
                }
                RandomDelay(mut lo, mut hi) => {
                    sub.horizontal(|ui| {
                        let mut changed = false;
                        for v in [&mut lo, &mut hi] {
                            let mut s = *v as f64 / 1000.;
                            if ui
                                .add_sized(
                                    [72., 27.],
                                    DragValue::new(&mut s)
                                        .range(0.0..=5.0)
                                        .speed(0.01)
                                        .max_decimals(2)
                                        .suffix("s"),
                                )
                                .changed()
                            {
                                *v = (s * 1000.).round() as u32;
                                changed = true;
                            }
                        }
                        if changed {
                            out = Some(RandomDelay(lo.min(hi), hi.max(lo)));
                        }
                    });
                }
                Up(_) | Down(_) => {
                    text(
                        &sub,
                        field.left_center() + vec2(6., 0.),
                        Align2::LEFT_CENTER,
                        tr("Press a shortcut"),
                        14.,
                        INK,
                    );
                    let source = ui.make_persistent_id(("inline-key", i));
                    if outside || !keyboard::can_capture(ui, field) {
                        open = false;
                    } else if let Some((k, mods)) = keyboard::captured(ui, source) {
                        out = Some(Down(k));
                        held = mods;
                        open = false;
                    }
                    #[cfg(windows)]
                    if open {
                        crate::recorder::windows::listen(ui.ctx(), source);
                    }
                }
                _ => {
                    self.editor.inline = None;
                    return None;
                }
            }
            border(ui, field, 0, GREEN);
        }
        if !open {
            self.editor.inline = None;
            self.editor.capture_key = false;
        }
        out.map(|step| (step, held))
    }

    pub(super) fn properties(&mut self, ui: &mut Ui) {
        let count = self.seq.steps.len();
        let single = self
            .editor
            .selection(count)
            .filter(|r| r.len() == 1)
            .map(|r| r.start);
        let is_loop = single.is_some_and(|i| matches!(self.seq.steps[i], LoopStart(_) | LoopEnd));
        ui.horizontal(|ui| {
            overline(
                ui,
                if is_loop {
                    tr("LOOP SETTINGS")
                } else if single.is_some() {
                    tr("PROPERTIES")
                } else {
                    tr("SELECTION")
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if small(ui, tr("Close")).clicked() {
                    self.editor.clear_selection();
                }
            });
        });
        if !self.editor.show_properties {
            return;
        }
        ui.add_space(10.);
        if let Some(i) = single {
            let pairs = Pairs::new(&self.seq.steps);
            let step = self.seq.steps[i].clone();
            let mut edit = None;
            match step {
                LoopStart(_) | LoopEnd => {
                    if let Some(r) = pairs.block(i)
                        && let LoopStart(mut n) = self.seq.steps[r.start]
                    {
                        ui.label(tr("Repeat count"));
                        let old = n;
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(n > 1, Button::new("−").min_size(vec2(30., 28.)))
                                .clicked()
                            {
                                n -= 1;
                            }
                            ui.add_sized(
                                [96., 28.],
                                DragValue::new(&mut n).range(1..=Sequence::MAX_REPEATS),
                            );
                            if ui
                                .add_enabled(
                                    n < Sequence::MAX_REPEATS,
                                    Button::new("+").min_size(vec2(30., 28.)),
                                )
                                .clicked()
                            {
                                n += 1;
                            }
                        });
                        if n != old {
                            edit = Some(LoopStart(n));
                        }
                        caption(
                            ui,
                            trf!("{0} enclosed rows · {1} total passes", r.len() - 2, n),
                        );
                        if r.len() == 2 {
                            caption(
                                ui,
                                tr(
                                    "Click Start Loop, then add an event, or drag one between the markers.",
                                ),
                            );
                        }
                        if command(ui, tr("Remove loop")).clicked() {
                            self.editor
                                .row_action(&mut self.seq.steps, RowAction::Delete);
                            return;
                        }
                    }
                }
                Up(k) | Down(k) => {
                    ui.label(tr("Keyboard Function"));
                    let mut key = k as u16;
                    key_menu(ui, &mut key);
                    if key != k as u16 {
                        edit = Some(Down(key as u8));
                    }
                    if command(ui, tr("Capture key")).clicked() {
                        self.begin_edit(i);
                    }
                    if pairs.other[i].is_some() {
                        caption(ui, tr("Changes both the press and the release."));
                        if k != 0 {
                            let mut extra = None;
                            ui.menu_button(tr("Hold with…"), |ui| {
                                ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                                    for code in (224..=231)
                                        .chain(4..=115)
                                        .filter(|&n| n != k && key_name(n) != "?")
                                    {
                                        if ui.button(key_name(code)).clicked() {
                                            extra = Some(code);
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            if let Some(code) = extra {
                                self.key_combo(i, k, &[code]);
                                return;
                            }
                        }
                    }
                }
                Buttons(_) | DoubleClick(_) | UnassignedMouse(_) | MouseEdge(..) | Wheel(_)
                | HorizontalWheel(_) => {
                    ui.label(tr("Mouse Function"));
                    if let MouseEdge(bit, pressed) = step {
                        caption(
                            ui,
                            if pressed {
                                tr("Missing release. Restore the pair or delete this row.")
                            } else {
                                tr("Missing press. Restore the pair or delete this row.")
                            },
                        );
                        if command(ui, tr("Restore pair")).clicked() {
                            edit = Some(Buttons(bit));
                        }
                    }
                    if let Buttons(mask) = step
                        && pairs.other[i].is_none()
                    {
                        let mut m = mask;
                        for (n, label) in BUTTON_NAMES.into_iter().enumerate() {
                            let mut selected = m & (1 << n) != 0;
                            if ui.checkbox(&mut selected, tr(label)).changed() {
                                m ^= 1 << n;
                            }
                        }
                        if mask != m {
                            self.seq.steps[i] = Buttons(m);
                        }
                        caption(ui, tr("This row stores the full set of held buttons."));
                    } else {
                        let name = match step {
                            Buttons(_) | MouseEdge(..) => mouse_delta(&self.seq.steps, i)
                                .map_or("Mouse button", |d| button_name(d.0)),
                            DoubleClick(_) => "Double Click",
                            Wheel(true) => "Scroll Up",
                            Wheel(false) => "Scroll Down",
                            HorizontalWheel(true) => "Scroll Right",
                            HorizontalWheel(false) => "Scroll Left",
                            _ => "Select an action",
                        };
                        ComboBox::from_id_salt("mouse-action")
                            .selected_text(tr(name))
                            .width(218.)
                            .show_ui(ui, |ui| {
                                for (label, value) in mouse_options() {
                                    if ui.selectable_label(name == label, tr(label)).clicked() {
                                        edit = Some(value);
                                    }
                                }
                            });
                    }
                }
                Delay(n) => {
                    let mut v = n as f64 / 1000.;
                    ui.label(tr("Delay"));
                    if ui
                        .add(
                            DragValue::new(&mut v)
                                .max_decimals(3)
                                .range(0.0..=99999.999)
                                .speed(0.001)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        edit = Some(Delay((v * 1000.).round() as u32));
                    }
                    if small(ui, tr("Randomized delay")).clicked() {
                        edit = Some(RandomDelay(n.min(5000), n.min(5000)));
                    }
                }
                RandomDelay(mut lo, mut hi) => {
                    ui.label(tr("Randomized delay"));
                    ui.horizontal(|ui| {
                        let mut changed = false;
                        for value in [&mut lo, &mut hi] {
                            changed |= ui
                                .add(DragValue::new(value).range(0..=5000).suffix(" ms"))
                                .changed();
                        }
                        if changed {
                            edit = Some(RandomDelay(lo.min(hi), hi.max(lo)));
                        }
                    });
                    if command(ui, tr("Use fixed midpoint")).clicked() {
                        edit = Some(Delay(lo.midpoint(hi)));
                    }
                }
                Part(ref phase) => {
                    ui.label(notice(step.label()));
                    caption(
                        ui,
                        if *phase == MacroPart::Sequence {
                            tr("One command per press. Each step ends at the next marker.")
                        } else {
                            tr(
                                "Press runs once. Hold repeats while pressed. Release runs when the button is released.",
                            )
                        },
                    );
                }
                Path(path) => {
                    edit = motion::properties(ui, &path);
                    if !matches!(parts::layout(&self.seq.steps), Ok(MacroLayout::Sequence))
                        && small(ui, tr("Edit individual positions")).clicked()
                    {
                        let n = path.events().count();
                        if self.seq.steps.len() - 1 + n <= 100_000 {
                            self.seq.steps.splice(i..=i, path.events());
                            self.editor.focus_event(i);
                            return;
                        }
                        self.msg = "Splitting this path would exceed 100,000 rows.".into();
                    }
                }
                MouseDelta(mut x, mut y) => {
                    ui.label(tr("Mouse delta"));
                    ui.horizontal_wrapped(|ui| {
                        let a = ui.add(DragValue::new(&mut x).prefix("X ")).changed();
                        let b = ui.add(DragValue::new(&mut y).prefix("Y ")).changed();
                        if a || b {
                            edit = Some(MouseDelta(x, y));
                        }
                    });
                    caption(
                        ui,
                        tr(
                            "Relative movement in device counts. Onboard mouse playback only. The distance depends on the game’s sensitivity.",
                        ),
                    );
                    if command(ui, tr("Use absolute position")).clicked() {
                        edit = Some(Cursor(0, 0));
                    }
                }
                Offset(mut x, mut y) => {
                    ui.label(tr("Start point (mouse cursor)"));
                    ui.horizontal_wrapped(|ui| {
                        let a = ui.add(DragValue::new(&mut x).prefix("X ")).changed();
                        let b = ui.add(DragValue::new(&mut y).prefix("Y ")).changed();
                        if a || b {
                            edit = Some(Offset(x, y));
                        }
                    });
                    caption(
                        ui,
                        tr("Offset from the starting cursor in pixels. Requires local playback."),
                    );
                    if command(ui, tr("Use absolute position")).clicked() {
                        edit = Some(Cursor(0, 0));
                    }
                }
                Cursor(mut x, mut y) | Foreground(mut x, mut y) => {
                    let relative = matches!(step, Foreground(..));
                    ui.label(if relative {
                        tr("Foreground position")
                    } else {
                        tr("Cursor position")
                    });
                    ui.horizontal(|ui| {
                        let a = ui.add(DragValue::new(&mut x).prefix("X ")).changed();
                        let b = ui.add(DragValue::new(&mut y).prefix("Y ")).changed();
                        if a || b {
                            edit = Some(if relative {
                                Foreground(x, y)
                            } else {
                                Cursor(x, y)
                            });
                        }
                    });
                    caption(
                        ui,
                        if relative {
                            tr(
                                "Position within the active window from 0 to 65,535. Requires local playback.",
                            )
                        } else {
                            tr("Absolute coordinates from 0 to 65,535. Requires local playback.")
                        },
                    );
                    if command(
                        ui,
                        if relative {
                            tr("Use absolute position")
                        } else {
                            tr("Use foreground position")
                        },
                    )
                    .clicked()
                    {
                        edit = Some(if relative {
                            Cursor(x, y)
                        } else {
                            Foreground(x, y)
                        });
                    }
                    if command(ui, tr("Use mouse delta")).clicked() {
                        edit = Some(MouseDelta(0, 0));
                    }
                    if command(ui, tr("Use start point")).clicked() {
                        edit = Some(Offset(0, 0));
                    }
                }
                Switch(action) => {
                    let title = if action.lighting() {
                        tr("SWITCH LIGHTING")
                    } else {
                        tr("SWITCH DEVICE PROFILE")
                    };
                    ui.horizontal_wrapped(|ui| {
                        overline(ui, title);
                        crate::ui::style::FeatureDisclosure::software_with_origin(true, false)
                            .show(ui);
                    });
                    caption(ui, tr("Runs locally while UnSynapsed is open."));
                    edit = self.macro_target(ui, &action);
                }
                Media(_) | Audio(_) => {
                    let selected = &self.seq.steps[pairs.other[i].map_or(i, |j| j.min(i))];
                    let text = notice(selected.label());
                    ComboBox::from_id_salt("media")
                        .width(ui.available_width().min(242.))
                        .truncate()
                        .selected_text(&text)
                        .show_ui(ui, |ui| {
                            edit = media_choice(ui, selected);
                        })
                        .response
                        .on_hover_text(text);
                    if matches!(selected, Audio(_)) {
                        caption(
                            ui,
                            tr(
                                "Changes system sound during local playback. Toggle mute can unmute your microphone.",
                            ),
                        );
                    }
                }
                Text(_) | Launch { .. } | RunCommand(_) | Macro(_) | LegacyMacro(_) => {
                    let name = match step {
                        Text(_) => tr("Edit text"),
                        Macro(_) | LegacyMacro(_) => tr("Select a Macro"),
                        RunCommand(_) => tr("Edit command"),
                        _ => tr("Program or Website"),
                    };
                    if command(ui, name).clicked() {
                        self.begin_edit(i);
                    }
                    match step {
                        Launch { .. } | RunCommand(_) => caption(
                            ui,
                            tr(
                                "Local draft only. This action cannot run or be written to the mouse.",
                            ),
                        ),
                        LegacyMacro(_) => caption(
                            ui,
                            tr(
                                "This old reference is inactive. Select a saved macro to confirm its target.",
                            ),
                        ),
                        Macro(ref name) => {
                            caption(
                                ui,
                                tr(
                                    "Linked macros follow the saved actions. An inserted copy can be edited separately.",
                                ),
                            );
                            if !name.is_empty() && command(ui, tr("Insert copy instead")).clicked()
                            {
                                self.insert_macro_copy(i, name);
                                return;
                            }
                        }
                        _ => caption(
                            ui,
                            tr(
                                "Onboard text uses a US keyboard layout. For Unicode, choose Play in UnSynapsed.",
                            ),
                        ),
                    }
                }
            }
            if let Some(step) = edit {
                self.replace_event(i, step);
            }
            ui.add_space(10.);
            ui.separator();
        }
        // The enclosing properties panel records one undo item for the
        // entire edit, including insertion of the phase boundaries.
        if self.hold_action(ui).is_some() {
            return;
        }
        if !is_loop
            && self.editor.selection(count).is_some()
            && command(ui, tr("Wrap in loop")).clicked()
        {
            self.wrap_selection();
            return;
        }
        self.row_actions(ui);
        self.delay_tools(ui);
    }
}
