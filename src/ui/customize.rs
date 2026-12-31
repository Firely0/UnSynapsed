use super::*;

// The live report and the profile use the same physical ID on each layer.
// A staged replacement takes precedence even when it removes a macro.
fn mapping(profile: &Profile, snapshot: &Snapshot, key: u16) -> Option<[u8; 7]> {
    if let Some(edit) = profile.maps.get(&key) {
        return edit.encode().ok();
    }
    snapshot.bindings.get(&key).copied()
}
// Labels and keycap fills must agree, including imported profiles that
// explicitly store the default number-row shortcuts.
fn action_label(profile: &Profile, snapshot: &Snapshot, key: u16, default: &str) -> (String, bool) {
    if let Some(edit) = profile.maps.get(&key)
        && edit.kind.is_macro()
        && edit.value == 0
        && let Some(name) = profile.macro_names.get(&key)
    {
        return (name.clone(), true);
    }
    let Some(v) = mapping(profile, snapshot, key) else {
        return (notice(default), false);
    };
    let macro_name = |slot| {
        profile
            .macro_names
            .get(&key)
            .cloned()
            .unwrap_or_else(|| onboard_macro_name(snapshot, slot))
    };
    let kind = ActionKind::from_report(&v);
    if kind.is_some_and(ActionKind::is_macro) {
        // A macro may itself be named after the default key.
        return (macro_name(u16::from_be_bytes([v[2], v[3]])), true);
    }
    let value = describe(&v, macro_name);
    let id = key as u8;
    if let Some(action) = crate::product::defaults::mouse(key)
        && action
            .encode()
            .is_ok_and(|expected| expected[0] == v[0] && expected[2..] == v[2..])
    {
        if matches!(
            action.kind,
            ActionKind::Profile | ActionKind::Dpi | ActionKind::Disabled | ActionKind::TurboMouse
        ) {
            return (notice(&value), false);
        }
        return (notice(default), false);
    }
    if value.eq_ignore_ascii_case(default)
        || (matches!(id, 4 | 5) && kind == Some(ActionKind::Mouse) && v[2] == id)
        || (!profile.maps.contains_key(&key)
            && ((kind == Some(ActionKind::Mouse)
                && matches!(
                    (id, v[2]),
                    (3, 3) | (9, 9) | (10, 10) | (52, 104) | (53, 105)
                ))
                || matches!(
                    (id, kind),
                    (106, Some(ActionKind::WheelMode))
                        | (naga_v3_pro::RING_FINGER, Some(ActionKind::HyperShift))
                )))
    {
        (notice(default), false)
    } else {
        let label = if matches!(kind, Some(ActionKind::Shortcut | ActionKind::TurboKey)) {
            value
        } else {
            notice(value)
        };
        (label, kind != Some(ActionKind::Disabled))
    }
}

fn side_name(base: u8, n: u8, i: u8) -> String {
    match (n, i) {
        (12, 9) => "0".into(),
        (12, 10) => "-".into(),
        (12, 11) => "=".into(),
        _ => plates::label(base, n, base + i),
    }
}
pub(super) fn keycap_overlay(custom: bool, hot: bool) -> (Color32, Stroke) {
    let fill = if custom {
        Color32::from_rgba_unmultiplied(46, 217, 18, 91)
    } else {
        Color32::TRANSPARENT
    };
    let outline = if hot {
        Stroke::new(1., GREEN)
    } else {
        Stroke::NONE
    };
    (fill, outline)
}

pub(super) fn leader(ui: &Ui, start: Pos2, elbow_x: f32, end: Pos2, ink: Color32) {
    let elbow = pos2(elbow_x, start.y);
    line(ui, start, elbow, ink);
    line(ui, elbow, end, ink);
    for p in [start, end] {
        ui.painter().circle_filled(p, 2.5, ink);
    }
    if ink == GREEN {
        ui.painter().circle_stroke(end, 5.5, Stroke::new(1., ink));
    }
}

impl App {
    fn mouse_assignment(&self, key: u16, name: &str) -> (String, bool) {
        self.button_description(&self.p, key, name)
    }
    fn button_description(&self, profile: &Profile, key: u16, name: &str) -> (String, bool) {
        if let Some(shortcut) = mapping(profile, &self.snap, key)
            .and_then(|raw| Binding::from_report(&raw))
            .and_then(|b| self.linked_action(&b))
        {
            return (shortcut, true);
        }
        action_label(profile, &self.snap, key, name)
    }
    fn shift_button(&self, id: u8) -> bool {
        self.shift_for(&self.p, id, self.shift)
    }
    fn shift_for(&self, profile: &Profile, id: u8, shift: bool) -> bool {
        let standard = u16::from(id);
        shift
            && mapping(profile, &self.snap, standard)
                .as_ref()
                .and_then(ActionKind::from_report)
                .or_else(|| crate::product::defaults::mouse(standard).map(|b| b.kind))
                == Some(ActionKind::HyperShift)
    }
    pub(super) fn mouse_macro_key(&self, profile: &Profile, id: u8, shift: bool) -> bool {
        let key = u16::from(id) + 256 * u16::from(shift);
        (id != 1 || shift)
            && route(self.pid).model.has_key(id)
            && !self.shift_for(profile, id, shift)
            && assignment::mouse_kind(key, ActionKind::MacroRepeat)
    }
    fn mouse_list_rows(&self) -> Vec<assignment::Row> {
        let model = route(self.pid).model;
        let mut rows = Vec::new();
        let mut add = |id: u8, view: &str, input: String, default: String| {
            let key = u16::from(id) + 256 * u16::from(self.shift);
            if id == 1 && !self.shift || self.shift_button(id) {
                return;
            }
            let (output, custom) = self.mouse_assignment(key, &default);
            let category = if !custom {
                "Default"
            } else if let Some(b) = self.p.maps.get(&key) {
                b.kind.label()
            } else {
                mapping(&self.p, &self.snap, key)
                    .as_ref()
                    .and_then(ActionKind::from_report)
                    .map_or("On device", ActionKind::label)
            };
            rows.push(assignment::Row {
                key: id.into(),
                view: view.into(),
                input,
                output,
                category: category.to_string(),
                custom,
                inactive: false,
            });
        };
        for &(id, title) in model.buttons {
            let default =
                crate::product::defaults::mouse(u16::from(id) + 256 * u16::from(self.shift))
                    .and_then(|b| b.encode().ok())
                    .map(|r| describe(&r, |n| onboard_macro_name(&self.snap, n)))
                    .unwrap_or_else(|| title.into());
            add(id, tr("Top view"), tr(title).into(), default);
        }
        for &(base, n) in model.plates.iter().rev() {
            for i in 0..n {
                let id = base + i;
                let default = side_name(base, n, i);
                let input = if n == 2 {
                    notice(&default)
                } else {
                    trf!("Button {0}", i + 1)
                };
                add(id, &trf!("{0}-button plate", n), input, default);
            }
        }
        rows
    }
    fn mouse_list(&mut self, ctx: &Context) {
        if !self.desk.buttons.open(self.pid) {
            return;
        }
        let rows = self.mouse_list_rows();
        let (selected, read) = self.desk.buttons.show(
            ctx,
            self.pid,
            self.desk.assignment,
            self.desk.assignment.then_some(self.selected.into()),
            &rows,
            Some(self.ready() && !self.desk.assignment),
        );
        if read {
            self.read_assignments();
        }
        if let Some(id) = selected.map(|k| k as u8) {
            self.edit_mouse_button(id);
        }
    }
    pub(super) fn edit_mouse_button(&mut self, id: u8) {
        if self.desk.assignment && self.selected == id
            || self.defer_assignment(assignment::Leave::MouseButton(id))
        {
            return;
        }
        let model = route(self.pid).model;
        self.plate = model
            .plates
            .iter()
            .position(|&(base, count)| (base..base + count).contains(&id))
            .unwrap_or(model.plates.len());
        self.select_button(id);
        self.reopen_desktop_macro(&self.action.clone(), self.local_macro.clone().as_deref());
        self.desk.assignment = true;
    }
    pub(super) fn mouse_map(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        inset: f32,
        mut pick: Option<&mut assignment::MapPick<'_>>,
    ) -> Option<u8> {
        let model = route(self.pid).model;
        let origin = area.center_top();
        let w = area.width();
        let o = origin + vec2(inset * 0.5, 0.);
        let plate = pick.as_ref().map_or(self.plate, |p| p.view);
        let shift = pick.as_ref().map_or(self.shift, |p| p.shift);
        let mut clicked = None;
        for y in 0..16 {
            for x in -30..=30 {
                let fade =
                    (1. - ((x as f32 / 32.).powi(2) + ((y as f32 - 7.5) / 9.).powi(2))).max(0.);
                ui.painter().circle_filled(
                    origin + vec2(x as f32 * 22., 24. + y as f32 * 22.),
                    1.,
                    Color32::from_gray(34 + (50. * fade) as u8),
                );
            }
        }
        let side = model.plates.get(plate).copied();
        if pick.is_none() && !self.desk.scanned && self.ready() {
            self.auto_read_assignments();
        }
        let mut keys = vec![];
        let art_model = model.cable().map_or(self.pid, |r| r.pid);
        let panel = side.and_then(|(_, count)| {
            let id = plates::plate_id(art_model, count)?;
            let bounds = plates::DIAGRAMS.get(&id)?.bounds(o + vec2(0., 22.));
            self.sides
                .draw(ui, id, bounds)
                .then(|| (id, bounds, regions::Surface::new(ui, bounds, id)))
        });
        if let Some((base, n)) = side {
            for i in 0..n {
                let (right, y, end) = plates::position(art_model, n, i);
                let title = side_name(base, n, i);
                keys.push((base + i, title, right, y, end));
            }
        } else {
            let origin = o + vec2(0., 20.);
            plates::draw_top(
                ui,
                &self.artwork,
                &mut self.tops,
                art_model,
                origin,
                self.hardware.plates.get(&self.pid).copied(),
            );
            // Pair protocol IDs with the editor's input IDs; positions and
            // display order come from the diagram for this model.
            let top = [
                (1, "Left Click", "LeftClick"),
                (2, "Right Click", "RightClick"),
                (3, "Scroll Click", "ScrollButton"),
                (9, "Scroll Up", "ScrollUp"),
                (10, "Scroll Down", "ScrollDown"),
                (52, "Repeat Scroll Left", "RepeatScrollLeft"),
                (53, "Repeat Scroll Right", "RepeatScrollRight"),
                (naga_v3_pro::PROFILE_SWITCH, "Cycle Up Profile", "DKM_SB_01"),
                (11, "Sensitivity Stage Up", "DKM_M_01"),
                (12, "Sensitivity Stage Down", "DKM_M_02"),
                (128, "Top Button", "DKM_SB_210"),
                (
                    naga_v3_pro::RING_FINGER,
                    "Ring Finger Click",
                    "DKM_HYPERSHIFT",
                ),
                (106, "Cycle Scroll Mode", "DKM_M_106"),
            ];
            for (id, title, input) in top {
                if model.has_key(id)
                    && let Some(anchor) = plates::DIAGRAMS
                        .get(&art_model)
                        .and_then(|d| d.labels.get(input))
                {
                    keys.push((
                        id,
                        title.into(),
                        anchor.right(),
                        20. + anchor.start().y,
                        vec2(0., 20.) + anchor.end(),
                    ));
                }
            }
        }
        let numbered = side.is_some_and(|(_, n)| n != 2);
        for (i, (id, name, right, y, end)) in keys.into_iter().enumerate() {
            let sign = if right { 1. } else { -1. };
            let at = o + vec2(sign * if numbered { 135. } else { 152. }, y);
            let key = u16::from(id) + 256 * u16::from(shift);
            let selected_profile = pick.as_ref().and_then(|p| p.profile).and_then(|name| {
                self.library
                    .profiles
                    .iter()
                    .find(|p| p.target == Target::Mouse && p.name == name)
            });
            let profile = selected_profile.unwrap_or(&self.p);
            let blocked = self.shift_for(profile, id, shift);
            let (title, custom) = if blocked {
                ("Hypershift".into(), false)
            } else {
                self.button_description(profile, key, &name)
            };
            let extent = ((w - inset) * 0.5 - (at.x - o.x).abs() - 10.).clamp(72., 370.);
            let r = rect(
                at,
                if right { -17. } else { -extent },
                -19.,
                extent + 17.,
                38.,
            );
            let res = hit(ui, r, ("button", id));
            let selected = pick.as_ref().map_or_else(
                || {
                    (self.desk.assignment && self.selected == id)
                        || self.desk.buttons.highlights(self.pid, id.into())
                },
                |p| p.focus == Some(id as usize),
            );
            let mut hot = selected || res.hovered();
            let mut cap_click = false;
            let control = if side.is_none() && id == naga_v3_pro::PROFILE_SWITCH {
                tr("Profile switch (underside)").to_owned()
            } else {
                input_caption(&name)
            };
            let tooltip = if id == 1 && !shift {
                format!(
                    "{control} • {title}\n{}",
                    tr("Left click stays available even when you remove the side panel.")
                )
            } else {
                format!("{control} • {title}")
            };
            if side.is_none() && (id != 1 || shift) {
                let target = hit(
                    ui,
                    Rect::from_center_size(o + end, Vec2::splat(13.)),
                    ("top", id),
                );
                hot |= target.hovered();
                cap_click = target.on_hover_text(&tooltip).clicked();
            }
            if let Some((_, count)) = side
                && let Some((image, bounds, surface)) = &panel
                && let Some(polygon) = plates::plate_key(art_model, count, i)
                    .and_then(|key| self.sides.hotspot(*image, key, *bounds))
            {
                (hot, cap_click) =
                    surface.paint_cap(ui, polygon, !blocked, custom, hot, || title.clone());
            }
            let disabled = if pick.is_some() {
                !self.mouse_macro_key(profile, id, shift)
            } else {
                id == 1 && !shift || blocked
            };
            let color = if disabled {
                Color32::from_gray(54)
            } else if custom || (hot && side.is_none()) {
                GREEN
            } else {
                INK
            };
            let x = if numbered { 40. } else { 33. };
            let mut job =
                text::LayoutJob::simple_singleline(title.clone(), FontId::proportional(14.), color);
            job.wrap = text::TextWrapping::truncate_at_width(extent - x - 4.);
            let galley = ui.painter().layout_job(job);
            let a = at
                + vec2(
                    if right { x } else { -x - galley.size().x },
                    -galley.size().y / 2.,
                );
            if hot && !disabled {
                ui.painter().rect_filled(
                    Rect::from_min_size(a, galley.size()).expand2(vec2(9., 6.)),
                    3,
                    PANEL,
                );
            }
            ui.painter().galley(a, galley, color);
            if numbered {
                ui.painter().circle(
                    at,
                    15.5,
                    PANEL,
                    Stroke::new(1., if hot { GREEN } else { EDGE }),
                );
                text(ui, at, Align2::CENTER_CENTER, i + 1, 12., INK);
            } else {
                let ink = if disabled {
                    Color32::from_gray(47)
                } else if hot {
                    GREEN
                } else {
                    EDGE
                };
                leader(ui, at, o.x + sign * 99., o + end, ink);
            }
            if (res.on_hover_text(tooltip).clicked() || cap_click) && !disabled {
                clicked = Some(id);
            }
        }
        let len = model.plates.len();
        for i in 0..=len {
            let b = rect(o, 60. * (i as f32 - len as f32 / 2.) - 25., 360., 50., 50.);
            let response = hit(ui, b, ("plate", i));
            let idx = len - i;
            let n = model.plates.get(idx).map_or(0, |p| p.1);
            if i == 0 {
                self.artwork.draw(ui, "v3", b.shrink2(vec2(9., 3.)));
            } else if let Some(image) = plates::plate_id(art_model, n) {
                self.sides.draw(ui, image, b.shrink(3.));
            } else {
                self.artwork.draw(ui, &format!("thumb{i}"), b.shrink(2.));
            }
            plates::thumbnail_border(ui, b, idx == plate || response.hovered());
            if n != 0 && self.hardware.plates.get(&self.pid) == Some(&n) {
                plates::attached(ui, b.right_bottom() - vec2(13., 13.));
            }
            if response
                .on_hover_text(if n == 0 {
                    tr("Top view").into()
                } else {
                    trf!("{0}-button plate", n)
                })
                .clicked()
                && plate != idx
            {
                if let Some(pick) = pick.as_deref_mut() {
                    pick.view = idx;
                } else if !self.defer_assignment(assignment::Leave::MouseView(idx, shift)) {
                    self.close_binding();
                    self.plate = idx;
                }
            }
        }
        clicked
    }
    pub(super) fn buttons(&mut self, ui: &mut Ui) {
        self.mouse_list(ui.ctx());
        let drawer = self.desk.assignment || self.desk.buttons.open(self.pid);
        let w = ui.available_width();
        let height = if drawer { 1318. } else { 1150. };
        let (area, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
        let origin = area.center_top();
        let inset = self.desk.buttons.content_inset(
            self.pid,
            ui.ctx().content_rect(),
            self.desk.assignment,
        );
        let o = origin + vec2(inset * 0.5, 0.);
        if let Some(id) = self.mouse_map(ui, area, inset, None) {
            self.edit_mouse_button(id);
        }
        self.desk
            .buttons
            .control(ui, self.pid, rect(o, -125., 435., 38., 27.));
        let mut layer = usize::from(self.shift);
        segments(
            ui,
            rect(o, -77., 430., 177., 36.),
            "layer",
            &[tr("Standard"), "Hypershift"],
            &mut layer,
        );
        if self.shift != (layer == 1)
            && !self.defer_assignment(assignment::Leave::MouseView(self.plate, layer == 1))
        {
            self.close_binding();
            self.shift = layer == 1;
        }
        help(
            ui,
            o + vec2(117., 448.),
            tr(
                "Open the button list to see all or customized assignments. Select a label to edit it.",
            ),
        );
        // Leave the entire drawer column clear while scrolling the page.
        let wheel = if drawer {
            o + vec2(-300., 496.)
        } else {
            origin + vec2(-610., 496.)
        };
        self.scroll_panel(ui, wheel);
        let b = if drawer {
            rect(wheel, 0., 646., 600., 146.)
        } else {
            rect(origin, 10., 496., 600., 146.)
        };
        panel_at(
            ui,
            b,
            tr("HYPERSPEED MULTI-DEVICE PAIRING"),
            tr("Pair the mouse with a compatible receiver."),
        );
        self.artwork.symbol(ui, "pair", b.min + vec2(62., 93.), 43.);
        if link_at(ui, b.min + vec2(104., 89.), tr("Open Pairing Utility")) {
            self.pair.open_for_connected(&self.hardware, self.pid);
        }
    }
    pub(super) fn scroll_panel(&mut self, ui: &mut Ui, o: Pos2) {
        panel_at(
            ui,
            rect(o, 0., 0., 600., 626.),
            tr("SCROLL WHEEL"),
            tr(
                "Lift the mouse off its dock before changing modes. The wheel button cycles through enabled modes.",
            ),
        );
        label_at(ui, o, 40., 80., tr("SCROLLING MODE"));
        text(
            ui,
            o + vec2(40., 104.),
            Align2::LEFT_CENTER,
            tr("Choose 24 tactile steps for precision or Free-Spin for speed."),
            13.,
            INK,
        );
        let mut mode = self.p.mode as usize;
        let names = crate::catalog::scroll::MODES.map(tr);
        selectable_segments(
            ui,
            rect(o, 40., 125., 348., 36.),
            "wheel-mode",
            &names,
            &mut mode,
            |i| self.p.enabled & (1 << i) != 0,
        );
        self.p.mode = mode as u8;
        text(
            ui,
            o + vec2(40., 185.),
            Align2::LEFT_CENTER,
            tr("Disable up to 2 scrolling modes to suit your preference."),
            13.,
            SOFT,
        );
        for (i, label) in crate::catalog::scroll::DISABLE.into_iter().enumerate() {
            let mut disabled = self.p.enabled & (1 << i) == 0;
            check(
                ui,
                o + vec2(40., 203. + i as f32 * 37.),
                tr(label),
                &mut disabled,
            );
            if disabled {
                let mask = self.p.enabled & !(1 << i);
                if mask != 0 {
                    self.p.enabled = mask;
                    if i == mode {
                        self.p.mode = mask.trailing_zeros() as u8;
                    }
                }
            } else {
                self.p.enabled |= 1 << i;
            }
        }
        let free_spin = self.p.enabled & 2 != 0;
        for (y, label, switch, level) in [
            (
                335.,
                "SCROLL ACCELERATION",
                &mut self.p.accel,
                &mut self.p.speed,
            ),
            (
                443.,
                "SMART-REEL",
                &mut self.p.reel,
                &mut self.p.sensitivity,
            ),
        ] {
            let foreground = if free_spin { INK } else { EDGE };
            text(
                ui,
                o + vec2(40. + 32. + HEADER_SWITCH_GAP, y),
                Align2::LEFT_CENTER,
                tr(label),
                14.,
                foreground,
            );
            let at = o + vec2(40., y - 9.);
            if free_spin {
                toggle(ui, at, label, switch);
            } else {
                let r = Rect::from_min_size(at, vec2(32., 18.));
                ui.painter().rect_filled(r, 9, EDGE);
                ui.painter().circle_filled(at + vec2(9., 9.), 7., PANEL);
                ui.interact(r, ui.id().with(label), Sense::hover())
                    .on_hover_text(tr("Enable Free-Spin to use this setting."));
            }
            let first = y < 400.;
            let lines = if first {
                &[tr(
                    "Amplifies your scrolling speed when in Free-Spinning mode.",
                )][..]
            } else {
                &[
                    tr("Flick the wheel to switch to Free-Spin automatically."),
                    tr("When the wheel stops, it returns to Tactile mode."),
                    tr("Choose how fast to spin the wheel to trigger Smart-Reel."),
                ][..]
            };
            for (i, t) in lines.iter().enumerate() {
                text(
                    ui,
                    o + vec2(40., y + 24. + i as f32 * 18.),
                    Align2::LEFT_CENTER,
                    t,
                    13.,
                    foreground,
                );
            }
            let top = y + if first { 50. } else { 86. };
            let mut f = *level as f32 / 4.;
            if rail(
                ui,
                rect(o, 40., top - 10., 520., 20.),
                ("wheel", label),
                &mut f,
                4.,
                *switch && free_spin,
            ) {
                *level = (4. * f).round() as u8;
            }
            for (x, t) in [(54., tr("LOW")), (300., tr("MEDIUM")), (544., tr("HIGH"))] {
                text(
                    ui,
                    o + vec2(x, top + 23.),
                    Align2::CENTER_CENTER,
                    t,
                    13.,
                    if *switch && free_spin { INK } else { EDGE },
                );
            }
        }
        if !self.needs_apply(Section::Wheel) {
            return;
        }
        if self.snap.charging.active() == Some(true)
            && route(self.pid).paired().is_some()
            && self.p.mode != self.snap.profile.mode
        {
            text(
                ui,
                o + vec2(40., 590.),
                Align2::LEFT_CENTER,
                tr("Lift the mouse off the pad and move it to wake it."),
                13.,
                SOFT,
            );
        }
    }
    pub(super) fn pairing(&mut self, ui: &mut Ui) {
        self.dock_wireless_card(ui, DOCK);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn navigate(ctx: &Context, app: &mut App, click: Option<Pos2>) -> Vec<String> {
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 940.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let r = ui.max_rect();
                    app.header(&mut child(ui, r.with_max_y(126.), "header"));
                    let mut body = child(ui, r.with_min_y(126.), ("page", app.page));
                    match app.page {
                        Screen::Dashboard => app.overview(&mut body),
                        Screen::Customize => app.buttons(&mut body),
                        _ => panic!("Unexpected navigation"),
                    }
                },
            )
        };
        if let Some(pos) = click {
            frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
        frame(vec![])
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn opening_customize_between_failed_sensor_reads_waits_unless_the_user_refreshes() {
        for manual in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.page = Screen::Customize;
            app.pid = WIRED;
            app.online = true;
            app.hardware.connected.push(WIRED);
            let tick = |app: &mut App, battery| {
                script.deliver(
                    None,
                    Reply::Tick(
                        battery,
                        crate::catalog::Charge::Unavailable,
                        None,
                        String::new(),
                    ),
                );
                app.replies();
            };
            tick(&mut app, None);
            navigate(&ctx, &mut app, None);
            assert!(!app.desk.scanned && script.next_request().is_none());
            if manual {
                app.read_assignments();
            } else {
                tick(&mut app, Some(80));
                navigate(&ctx, &mut app, None);
            }
            assert!(matches!(
                script.next_request(),
                Some((_, Job::ReadKeys(WIRED, _), _))
            ));
        }
    }

    #[test]
    fn a_deferred_mouse_scan_does_not_immediately_read_assignments_on_customize() {
        for pid in [WIRED, DONGLE, DOCK] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.page = Screen::Customize;
            app.pid = pid;
            app.online = true;
            let unit = crate::catalog::units::Unit::new(pid, b"mouse", 1);
            let scan = |deferred: bool| {
                let mut scan = crate::worker::Inventory {
                    usb: vec![pid],
                    arrivals: [(pid, unit)].into(),
                    deferred_mouse: deferred.then_some(pid),
                    ..Default::default()
                };
                if pid == DOCK {
                    let mut dock =
                        unsynapsed_engine::simulation::dock([2, 1, 0, DONGLE as u8, 0, 255, 255]);
                    scan.receiver_slots
                        .insert(pid, crate::pairing::Inventory::read(&mut dock).unwrap());
                    if !deferred {
                        scan.paired_routes.insert(pid);
                    }
                }
                if !deferred {
                    scan.plates.insert(pid, 12);
                }
                scan
            };
            app.hardware.refresh(Ok(scan(false)), false);
            app.snap
                .bindings
                .insert(64, Binding::default().encode().unwrap());
            app.desk.scanned = true;
            app.remember_mouse_read();
            app.hardware.refresh(Ok(scan(true)), false);
            app.recheck_device_context();
            assert!(!app.desk.scanned && app.snap.bindings.is_empty());
            navigate(&ctx, &mut app, None);
            assert!(
                !app.desk.scanned && script.next_request().is_none(),
                "{pid:04X}"
            );

            app.hardware.refresh(Ok(scan(false)), false);
            app.recheck_device_context();
            navigate(&ctx, &mut app, None);
            assert!(matches!(script.next_request(), Some((_, Job::ReadKeys(p, _), _)) if p == pid));
            assert!(app.desk.scanned && script.next_request().is_none());
        }
    }

    #[test]
    fn dashboard_plate_and_assignments_survive_late_connection_and_button_scan() {
        let ctx = Context::default();
        let mut a = App::workspace(&ctx);
        let mut p = Profile {
            name: "Game".into(),
            ..Default::default()
        };
        p.maps.insert(
            64,
            Binding {
                value: key_id("4").unwrap().into(),
                ..Default::default()
            },
        );
        for (key, name) in [(65, "Action (1) (1)"), (321, "Other")] {
            p.maps.insert(
                key,
                Binding {
                    kind: ActionKind::MacroRepeat,
                    value: 0,
                    ..Default::default()
                },
            );
            p.macro_names.insert(key, name.into());
        }
        a.library.selected.insert(Target::Mouse, p.name.clone());
        a.library.profiles.push(p);
        let saved = a.library.clone();
        a.restore_profiles();
        a.hardware.refresh(
            Ok(crate::worker::Inventory {
                usb: vec![DOCK],
                paired_routes: [DOCK].into(),
                ..Default::default()
            }),
            true,
        );
        // The dashboard can become clickable while Open is still pending.
        navigate(&ctx, &mut a, Some(pos2(480., 255.)));
        assert_eq!(a.page, Screen::Customize);
        let labels = navigate(&ctx, &mut a, Some(pos2(730., 511.)));
        assert!(labels.iter().any(|label| label == "Action (1) (1)"));
        a.select_button(65);
        a.connect_editor(DOCK, Snapshot::default(), Ok(saved.clone()));
        assert_eq!(route(a.pid).model.plates.get(a.plate), Some(&(64, 12)));
        assert_eq!(a.local_macro.as_deref(), Some("Action (1) (1)"));
        a.desk.scanned = true; // Supply the scan below without a device.
        let labels = navigate(&ctx, &mut a, None);
        assert!(labels.iter().any(|label| label == "Action (1) (1)"));
        let check = |a: &App| {
            for (key, default, expected) in [
                (64, "1", "4"),
                (65, "2", "Action (1) (1)"),
                (321, "2", "Other"),
            ] {
                assert_eq!(
                    action_label(&a.p, &a.snap, key, default),
                    (expected.into(), true)
                );
            }
            assert_eq!(action_label(&a.p, &a.snap, 66, "3"), ("3".into(), false));
        };
        check(&a);
        let mut next = a.snap.clone();
        next.bindings.insert(
            65,
            Binding {
                value: key_id("2").unwrap().into(),
                ..Default::default()
            }
            .encode()
            .unwrap(),
        );
        a.refresh_settings(next, crate::worker::KeyRead::Scanned(Default::default()));
        check(&a);
        let labels = navigate(&ctx, &mut a, None);
        assert!(labels.iter().any(|label| label == "Action (1) (1)"));
        assert_eq!(a.local_macro.as_deref(), Some("Action (1) (1)"));
        assert!(a.library == saved);
        assert!(a.pending.is_none());
        assert!(!action_label(&a.live_profile(Target::Mouse), &a.snap, 65, "2").1);
    }

    #[test]
    fn translated_actions_keep_names_and_key_legends_intact() {
        Language::Japanese.activate();
        let mut snap = Snapshot::default();
        let id = 17;
        assert_eq!(
            onboard_macro_name(&snap, id),
            tr("Macro • name unavailable")
        );
        snap.names.insert(id, "Save".into());
        assert_eq!(onboard_macro_name(&snap, id), "Save");
        snap.names.insert(id + 1, "Save".into());
        let name = onboard_macro_name(&snap, id);
        assert_eq!(name, trf!("{0} (slot {1})", "Save", id));
        let mut held = Binding::new(ActionKind::MacroHeld);
        held.value = id;
        assert_eq!(
            action_text(&held.encode().unwrap(), |slot| onboard_macro_name(
                &snap, slot
            )),
            trf!("{0} · held", name)
        );
        let key = Binding {
            value: 76,
            ..Binding::default()
        };
        let raw = key.encode().unwrap();
        assert_eq!(action_text(&raw, |_| unreachable!()), "Delete");
        assert_ne!(tr("Delete"), "Delete");
        assert_eq!(input_caption("Delete"), "Delete");
        assert_eq!(input_caption("Scroll up"), tr("Scroll up"));
        assert_ne!(input_caption("Scroll up"), "Scroll up");
        snap.bindings.insert(65, raw);
        assert_eq!(
            action_label(&Profile::default(), &snap, 65, "2"),
            ("Delete".into(), true)
        );
        Language::English.activate();
    }

    #[test]
    fn plate_highlights_only_remapped_keys_on_the_current_layer() {
        let mut p = Profile::default();
        let mut s = Snapshot::default();
        let (base, n) = naga_v3_pro::NAGA.plates[0];
        assert_eq!(n, 12);
        for (index, mode) in [
            (1, ActionKind::MacroRepeat),
            (2, ActionKind::MacroHeld),
            (4, ActionKind::MacroToggle),
            (5, ActionKind::MacroRepeat),
        ] {
            let mut b = Binding::new(mode);
            b.value = 507;
            s.bindings
                .insert(u16::from(base) + index, b.encode().unwrap());
        }
        let defaults = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "="];
        let lit = |p: &Profile, layer: u16| {
            (0..n)
                .filter(|&i| {
                    action_label(
                        p,
                        &s,
                        u16::from(base + i) + layer * 256,
                        defaults[i as usize],
                    )
                    .1
                })
                .map(|i| i + 1)
                .collect::<Vec<_>>()
        };
        assert_eq!(lit(&p, 0), [2, 3, 5, 6]);
        assert!(lit(&p, 1).is_empty());
        let first = u16::from(base);
        let shortcut = |k: &str| Binding {
            value: key_id(k).unwrap().into(),
            ..Binding::default()
        };
        for (i, name) in defaults.iter().enumerate() {
            p.maps.insert(first + i as u16, shortcut(name));
        }
        assert!(lit(&p, 0).is_empty());
        for id in [1, 2, 4, 5] {
            p.maps.remove(&(first + id));
        }
        p.maps.insert(first, shortcut("4"));
        assert_eq!(lit(&p, 0), [1, 2, 3, 5, 6]);
        assert!(lit(&p, 1).is_empty());
        p.maps.insert(first + 1, shortcut("2"));
        p.maps
            .insert(first + 267, Binding::new(ActionKind::MacroToggle));
        assert_eq!(lit(&p, 0), [1, 3, 5, 6]);
        assert_eq!(lit(&p, 1), [12]);
        assert!(!action_label(&p, &Snapshot::default(), first + 2, "3").1);
        p.maps.insert(first, shortcut("1"));
        assert!(!action_label(&p, &s, first, "1").1);
        p.maps.get_mut(&first).unwrap().mods = 1;
        assert!(action_label(&p, &s, first, "1").1);
        p.maps.insert(first, Binding::new(ActionKind::MacroRepeat));
        p.macro_names.insert(first, "1".into());
        assert!(action_label(&p, &s, first, "1").1);
    }

    #[test]
    fn side_labels_follow_physical_switches_and_both_layers() {
        let mut p = Profile::default();
        let snapshot = Snapshot::default();
        for model in [WIRED, NAGA_V2] {
            let mut rows = [[0; 2]; 3];
            for i in 0..6 {
                let (right, y, _) = plates::position(model, 6, i);
                rows[((y - 38.) / 50.) as usize][usize::from(right)] = i + 1;
                assert_eq!(plates::label(80, 6, 80 + i), (i + 1).to_string());
            }
            assert_eq!(rows, [[6, 1], [5, 2], [4, 3]]);
            for (id, y) in [(4, 238.), (5, 188.)] {
                let (right, top, cap) = plates::position(model, 2, id - 4);
                assert!(right && top == y && cap.x > 0.);
                let label = plates::label(4, 2, id);
                assert_eq!(label, format!("Mouse Button {id}"));
                for layer in [0, 256] {
                    let key = layer + u16::from(id);
                    for (output, custom) in [(id, false), (9 - id, true)] {
                        p.maps.insert(
                            key,
                            Binding {
                                value: output.into(),
                                ..Binding::new(ActionKind::Mouse)
                            },
                        );
                        assert_eq!(action_label(&p, &snapshot, key, &label).1, custom);
                    }
                }
            }
        }
    }

    #[test]
    fn hover_changes_only_the_outline() {
        for custom in [false, true] {
            let (normal, edge) = keycap_overlay(custom, false);
            let (hovered, outline) = keycap_overlay(custom, true);
            assert_eq!(normal, hovered);
            assert_eq!(normal != Color32::TRANSPARENT, custom);
            assert_eq!(edge, Stroke::NONE);
            assert_eq!(outline.color, GREEN);
        }
    }
}
