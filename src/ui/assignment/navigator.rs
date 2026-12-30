//! The same menu drives the collapsed rail, its expanded labels, and the
//! searchable command list. A result only initializes an assignment draft.
use super::*;
use crate::{
    catalog::{
        PRODUCTS, backlight,
        onboard::{MODELS, local},
    },
    product::defaults,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::ui) enum Extra {
    Windows,
    App,
    Text,
    Launch,
    Brightness,
    GlobalBrightness,
    Audio,
    Sensitivity,
    Devices,
    Lighting,
    Keymap,
    Profiles,
    DesktopMacro,
}
impl Extra {
    pub(in crate::ui) fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows Shortcuts",
            Self::App => "App-Specific",
            Self::Text => "Text Function",
            Self::Launch => "Launch Program",
            Self::Brightness => "Device Brightness",
            Self::GlobalBrightness => "Global Brightness",
            Self::Audio => "Audio Function",
            Self::Sensitivity => "Sensitivity",
            Self::Devices => "Inter-Device",
            Self::Lighting => "Switch Lighting",
            Self::Keymap => "Switch Keymap",
            Self::Profiles => "Specific Profile",
            Self::DesktopMacro => "Play in UnSynapsed",
        }
    }
    fn category(self) -> &'static str {
        match self {
            Self::Windows => "WINDOWS_SHORTCUT",
            Self::App => "APP_SPECIFIC",
            Self::Text => "TEXT_FUNCTION",
            Self::Launch => "LAUNCH_PROGRAM",
            Self::Brightness => "DEVICE_BRIGHTNESS",
            Self::GlobalBrightness => "GLOBAL_BRIGHTNESS",
            Self::Audio => "AUDIO_FUNCTION",
            Self::Sensitivity => "SENSITIVITY",
            Self::Devices => "INTERDEVICE",
            Self::Lighting => "SWITCH_LIGHTING",
            Self::Keymap => "SWITCH_KEYMAP",
            Self::Profiles => "SWITCH_PROFILE",
            Self::DesktopMacro => "MACRO",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Tab {
    Original,
    Output(ActionKind),
    More(Extra),
    Depth,
    Pad(crate::game_keys::pad::Port),
    Wheel(bool),
}
impl Tab {
    fn label(self, model: u16) -> &'static str {
        use ActionKind::*;
        match self {
            Self::Output(k) => match k {
                Shortcut => "Keyboard Function",
                Mouse => "Mouse Function",
                Dpi => "Sensitivity",
                Profile => "Switch Profile",
                ProfileSlot => "Switch to Slot",
                Media => "Multimedia",
                MacroRepeat => "Macro",
                Controller if model == crate::catalog::onboard::joystick::PID => {
                    "Onboard controller"
                }
                Disabled => "Disable",
                _ => k.label(),
            },
            Self::Original => "Default",
            Self::Depth => "Dynamic Keystroke",
            Self::Pad(port) => port.title(),
            Self::Wheel(true) => "Roller Function",
            Self::Wheel(false) => "Multi-function Dial",
            Self::More(extra) => extra.label(),
        }
    }
    fn category(self) -> &'static str {
        use ActionKind::*;
        match self {
            Self::Output(k) => match k {
                Shortcut | TurboKey => "KEYBOARD_FUNCTION",
                Mouse | TurboMouse | WheelMode | DoubleClick => "MOUSE_FUNCTION",
                Dpi | DpiStage | DpiClutch => "SENSITIVITY",
                Profile | ProfileSlot => "SWITCH_PROFILE",
                Media => "MULTIMEDIA",
                HyperShift => "RAZER_HYPERSHIFT",
                MacroRepeat | MacroHeld | MacroToggle | MacroQueue => "MACRO",
                Disabled => "DISABLE",
                Controller => "CONTROLLER",
                ScrollStage => "SCROLLING",
                Perfect180 => "PERFECT_180",
                LocalKeymap => "SWITCH_KEYMAP",
                SavedSetting | NativeDefault => "DEFAULT",
            },
            Self::Original => "DEFAULT",
            Self::Depth => "DYNAMIC_KEY_STROKE",
            Self::Pad(port) => port.group(),
            Self::Wheel(true) => "ROLLER_FUNCTION",
            Self::Wheel(false) => "DIAL_MULTI_FUNCTION",
            Self::More(extra) => extra.category(),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Original | Self::Wheel(_) => "refresh",
            Self::Depth => "keys",
            Self::Pad(_) => "games",
            Self::Output(k) => icon(k),
            Self::More(x) => match x {
                Extra::Windows => "grid",
                Extra::App => "book",
                Extra::Audio => "media",
                Extra::Sensitivity => icon(ActionKind::Dpi),
                Extra::Text => "text",
                Extra::Launch => "cursor",
                Extra::Brightness | Extra::GlobalBrightness => "☼",
                Extra::Devices => "pair",
                Extra::Lighting => "◐",
                Extra::Keymap => "memory",
                Extra::Profiles => "layers",
                Extra::DesktopMacro => "macro",
            },
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::ui) enum Pick {
    Tab(Tab),
    Set(Binding, Option<String>),
}
#[derive(Default)]
pub(in crate::ui) struct Navigator {
    pub(super) expanded: bool,
    hold_closed: bool,
    pub(super) searching: bool,
    focus: bool,
    query: String,
    selected: usize,
    last_pos: Option<Pos2>,
}
struct ResultRow {
    group: Tab,
    label: String,
    choice: Pick,
}

impl Drawer<'_> {
    fn group(&self, kind: ActionKind) -> ActionKind {
        use ActionKind::*;
        let group = match kind {
            TurboKey => Shortcut,
            MacroHeld | MacroToggle | MacroQueue => MacroRepeat,
            TurboMouse | WheelMode | DoubleClick => Mouse,
            DpiStage | DpiClutch => Dpi,
            ProfileSlot => Profile,
            _ => kind,
        };
        if self.types.contains(&group) {
            group
        } else {
            kind
        }
    }
    fn tabs(&self) -> Vec<Tab> {
        let mut tabs = Vec::new();
        if self.restore {
            tabs.push(Tab::Original);
        }
        if self.dynamic {
            tabs.push(Tab::Depth);
        }
        tabs.extend(self.ports.into_iter().flatten().map(Tab::Pad));
        if let Some(roller) = self.wheel {
            tabs.push(Tab::Wheel(roller));
        }
        for &kind in self.types {
            if kind != ActionKind::SavedSetting && self.group(kind) == kind {
                tabs.push(Tab::Output(kind));
            }
        }
        // A desktop-only mouse input can trigger the same app shortcut as
        // Inter-Device. Keep this separate from the native DPI actions.
        if self.local
            && self.menu.is_some_and(|m| m.has("SENSITIVITY"))
            && self.types.contains(&ActionKind::Shortcut)
            && !self.types.contains(&ActionKind::Dpi)
            && crate::catalog::sensitivity::Sensor::new(self.pid).is_some_and(|s| {
                s.model == self.model
                    && (s.stages || s.accepts(crate::catalog::sensitivity::Action::Increase))
            })
        {
            tabs.push(Tab::More(Extra::Sensitivity));
        }
        for extra in [
            Extra::App,
            Extra::Devices,
            Extra::Profiles,
            Extra::Lighting,
            Extra::Keymap,
            Extra::Brightness,
            Extra::GlobalBrightness,
            Extra::Audio,
            Extra::Launch,
            Extra::Windows,
            Extra::Text,
        ] {
            if !(self.menu.is_some_and(|m| m.has(extra.category()))
                || self.local
                    && !matches!(
                        extra,
                        Extra::App | Extra::Brightness | Extra::GlobalBrightness | Extra::Audio
                    ))
            {
                continue;
            }
            if extra == Extra::Audio && self.model != crate::catalog::onboard::pod::PID {
                continue;
            }
            if extra == Extra::Keymap && self.pid != crate::catalog::onboard::joystick::PID {
                continue;
            }
            if extra == Extra::Profiles && self.types.contains(&ActionKind::Profile) {
                continue;
            }
            if extra == Extra::Brightness && !backlight::models().contains(&self.model) {
                continue;
            }
            tabs.push(Tab::More(extra));
        }
        if let Some(options) = self.menu {
            tabs.sort_by_key(|tab| options.position(tab.category()));
        }
        tabs
    }

    fn results(&self, query: &str, macros: &[Sequence]) -> Vec<ResultRow> {
        use ActionKind::*;
        let q = query.trim().to_lowercase();
        let mut results = vec![];
        for group in self.tabs() {
            let label = group.label(self.model);
            let group_match = tr(label).to_lowercase().contains(&q)
                || label.to_lowercase().contains(&q)
                || group
                    .category()
                    .to_lowercase()
                    .replace('_', " ")
                    .contains(&q);
            let mut add = |label: String, choice: Pick| {
                let translated = match &choice {
                    Pick::Set(_, Some(_)) => label.as_str(),
                    _ => tr(&label),
                };
                if group_match
                    || label.to_lowercase().contains(&q)
                    || translated.to_lowercase().contains(&q)
                {
                    results.push(ResultRow {
                        group,
                        label: translated.to_owned(),
                        choice,
                    });
                }
            };
            add(label.to_owned(), Pick::Tab(group));
            if group == Tab::Output(MacroRepeat) && self.types.contains(&Shortcut) {
                let option = Extra::DesktopMacro;
                add(option.label().to_owned(), Pick::Tab(Tab::More(option)));
            }
            if group == Tab::Output(Profile) {
                add(
                    "Specific profile".into(),
                    Pick::Tab(Tab::More(Extra::Profiles)),
                );
            }
            if let Tab::Output(root) = group {
                for &kind in self.types {
                    if kind != root && self.group(kind) == root {
                        add(kind.label().into(), Pick::Tab(Tab::Output(kind)));
                    }
                }
            }
            let p = PRODUCTS.get(&self.model);
            let mut preset = |kind: ActionKind, id: u16, title: &str| {
                let mut b = Binding::new(kind);
                b.value = id;
                add(title.into(), Pick::Set(b, None));
            };
            match group {
                Tab::Output(kind @ (Mouse | Media | Dpi | Profile | ScrollStage | Controller)) => {
                    let spec = MODELS.get(&self.model);
                    let choices = match kind {
                        Mouse => MICE,
                        Media => MEDIA,
                        Dpi => DPI,
                        Profile => SLOTS,
                        Controller => input::CONTROLLER,
                        ScrollStage => input::SCROLL,
                        _ => unreachable!(),
                    };
                    for &(value, mut name) in choices {
                        match kind {
                            Profile if spec.is_some_and(|s| !s.permits(value)) => continue,
                            ScrollStage
                                if !p.is_some_and(|p| {
                                    defaults::stage_options(p)
                                        .iter()
                                        .any(|&(id, _)| id == value)
                                }) =>
                            {
                                continue;
                            }
                            Controller => {
                                if let Some(label) =
                                    p.and_then(|p| defaults::controller_name(p, value))
                                {
                                    name = label;
                                } else {
                                    continue;
                                }
                            }
                            Media if self.local && !local::supports_media(value) => continue,
                            _ => {}
                        }
                        preset(kind, value, name);
                    }
                    if kind == Mouse && self.types.contains(&TurboMouse) {
                        for &(value, title) in REPEAT_SCROLL {
                            preset(TurboMouse, value, title);
                        }
                    }
                }
                Tab::Output(Shortcut) => {
                    for (i, &key) in KEYS.iter().enumerate() {
                        let usage = i as u8 + 4;
                        if !self.local || local::supports_key(usage) {
                            preset(Shortcut, usage.into(), key);
                        }
                    }
                }
                Tab::Output(MacroRepeat) => {
                    for seq in macros {
                        let mut b = Binding::new(MacroRepeat);
                        b.value = 0;
                        add(seq.name.clone(), Pick::Set(b, Some(seq.name.clone())));
                    }
                }
                Tab::More(Extra::Windows) => {
                    for row in shortcuts::windows_choices(self.local) {
                        add(row.label, Pick::Set(row.binding, None));
                    }
                }
                Tab::More(Extra::App) => {
                    for row in shortcuts::program_choices(self.model) {
                        add(row.label, Pick::Set(row.binding, None));
                    }
                }
                _ => {}
            }
        }
        results
    }

    pub(super) fn controls(&self, ui: &mut Ui, b: Rect, app: &mut App) -> Option<Pick> {
        let nav = &mut app.desk.navigator;
        let o = b.min;
        let pointer = ui.ctx().pointer_hover_pos();
        let entry = rect(o, 1., 36., 39., b.height() - 37.);
        let rail = rect(o, 1., 36., 290., b.height() - 37.);
        let over = |zone: Rect| {
            pointer.is_some_and(|p| zone.contains(p)) && ui.rect_contains_pointer(zone)
        };
        if !nav.searching {
            if !over(entry) {
                nav.hold_closed = false;
            }
            if !over(rail) || ui.ctx().is_being_dragged(self.id) || Popup::is_any_open(ui.ctx()) {
                nav.expanded = false;
            } else if !nav.hold_closed && over(entry) && !ui.ctx().input(|i| i.pointer.any_down()) {
                nav.expanded = true;
            }
            let lens = rect(o, 1., 1., 36., 34.);
            let find = hit(ui, lens, "find").on_hover_text(tr("Search functions and commands"));
            let c = lens.center() - vec2(2., 2.);
            let stroke = Stroke::new(1.6, if find.hovered() { GREEN } else { INK });
            ui.painter().circle_stroke(c, 5.2, stroke);
            ui.painter()
                .line_segment([c + vec2(4., 4.), c + vec2(9., 9.)], stroke);
            if find.clicked()
                || (!keyboard::listening(ui.ctx())
                    && !ui.ctx().egui_wants_keyboard_input()
                    && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)))
            {
                *nav = Navigator {
                    searching: true,
                    focus: true,
                    ..Default::default()
                };
            }
        }
        if nav.searching {
            ui.painter().rect_filled(rect(o, 1., 1., 290., 35.), 3, BG);
            return nav.search(self, ui, b, &app.library.macros);
        }
        let bounds = if nav.expanded { rail } else { entry };
        ui.painter().rect_filled(bounds, 0, BG);
        let mut icons = child(ui, bounds, "actions");
        icons.spacing_mut().item_spacing.y = 0.;
        icons.spacing_mut().scroll.bar_width = 5.;
        let tabs = self.tabs();
        let active = app
            .shortcuts
            .panel()
            .map(|x| {
                if x == Extra::DesktopMacro {
                    Tab::Output(ActionKind::MacroRepeat)
                } else {
                    Tab::More(x)
                }
            })
            .unwrap_or_else(|| {
                if let Some(ed) = app.product.pad.as_ref() {
                    Tab::Pad(ed.port)
                } else if let Some(roller) = self.wheel
                    && app.product.grouped.is_some()
                {
                    Tab::Wheel(roller)
                } else if self.current.kind.is_macro() {
                    Tab::Output(ActionKind::MacroRepeat)
                } else if self.restore
                    && matches!(
                        self.current.kind,
                        ActionKind::NativeDefault | ActionKind::SavedSetting
                    )
                {
                    Tab::Original
                } else {
                    Tab::Output(self.group(self.current.kind))
                }
            });
        let next = ScrollArea::vertical()
            .id_salt("types")
            .auto_shrink([false, false])
            .show(&mut icons, |ui| {
                let mut next = None;
                for tab in tabs {
                    let (r, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::click());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let selected = tab == active;
                    if selected || response.hovered() {
                        ui.painter().rect_filled(
                            r,
                            0,
                            if response.hovered() {
                                Color32::from_gray(57)
                            } else {
                                PANEL
                            },
                        );
                    }
                    if selected {
                        ui.painter().rect_filled(
                            Rect::from_min_size(r.min, vec2(2., r.height())),
                            0,
                            GREEN,
                        );
                    }
                    let color = if selected { GREEN } else { INK };
                    let s = tab.icon();
                    let center = r.left_center() + vec2(19., 0.);
                    if matches!(
                        tab,
                        Tab::Pad(crate::game_keys::pad::Port::Joystick)
                            | Tab::More(
                                Extra::Lighting | Extra::Brightness | Extra::GlobalBrightness
                            )
                            | Tab::Output(
                                ActionKind::Dpi | ActionKind::HyperShift | ActionKind::Disabled
                            )
                    ) {
                        paint_mark(ui.painter(), tab, center, color);
                    } else if app.artwork.has(s) {
                        app.artwork.symbol(ui, s, center, 19.);
                    } else {
                        text(ui, center, Align2::CENTER_CENTER, s, 16., color);
                    }
                    if nav.expanded {
                        let name = input_line(
                            ui,
                            &crate::i18n::uppercase(tr(tab.label(self.model))),
                            12.,
                            r.width() - 51.,
                            color,
                        );
                        ui.painter().galley(
                            r.left_center() + vec2(44., -name.size().y * 0.5),
                            name,
                            color,
                        );
                    }
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        next = Some(Pick::Tab(tab));
                    }
                }
                next
            })
            .inner;
        if next.is_some() {
            nav.expanded = false;
            nav.hold_closed = true;
        }
        next
    }
}

impl Navigator {
    pub(super) fn escape(&mut self) -> bool {
        if self.searching || self.expanded {
            *self = Self {
                hold_closed: true,
                ..Default::default()
            };
            return true;
        }
        false
    }
    fn search(
        &mut self,
        drawer: &Drawer<'_>,
        ui: &mut Ui,
        b: Rect,
        macros: &[Sequence],
    ) -> Option<Pick> {
        let o = b.min;
        let back = rect(o, 2., 2., 32., 32.);
        let clear = rect(o, 256., 2., 32., 32.);
        text(ui, back.center(), Align2::CENTER_CENTER, "←", 19., INK);
        if hit(ui, back, "back")
            .on_hover_text(tr("Back to assignment"))
            .clicked()
        {
            self.escape();
            return None;
        }
        let prev = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
        let next = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
        let commit = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let field = ui.put(
            rect(o, 37., 4., 216., 27.),
            TextEdit::singleline(&mut self.query)
                .hint_text(tr("Search functions"))
                .char_limit(150)
                .id_salt("find-function")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus) {
            field.request_focus();
        }
        if field.changed() {
            self.selected = 0;
        }
        if !self.query.is_empty() {
            text(ui, clear.center(), Align2::CENTER_CENTER, "×", 22., INK);
            if hit(ui, clear, "clear")
                .on_hover_text(tr("Clear search"))
                .clicked()
            {
                self.query.clear();
                self.selected = 0;
                field.request_focus();
            }
        }
        let rows = drawer.results(&self.query, macros);
        if rows.is_empty() {
            text(
                ui,
                o + vec2(146., 64.),
                Align2::CENTER_CENTER,
                tr("No matching commands"),
                13.,
                SOFT,
            );
            return None;
        }
        if prev {
            self.selected = (self.selected + rows.len() - 1) % rows.len();
        }
        if next {
            self.selected = (self.selected + 1) % rows.len();
        }
        self.selected = self.selected.min(rows.len() - 1);
        let mut picked = commit.then_some(self.selected);
        let mut body = child(ui, rect(o, 1., 37., 290., b.height() - 39.), "functions");
        body.spacing_mut().item_spacing.y = 0.;
        let pointer = ui.ctx().pointer_hover_pos();
        let moved = pointer != self.last_pos;
        self.last_pos = pointer;
        ScrollArea::vertical()
            .id_salt(("search", &self.query))
            .auto_shrink([false, false])
            .show(&mut body, |ui| {
                let mut last = None;
                for (index, row) in rows.iter().enumerate() {
                    let header = matches!(row.choice, Pick::Tab(_));
                    if last != Some(row.group) && !header {
                        let (r, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
                        ui.painter().rect_filled(r, 0, BG);
                        text(
                            ui,
                            r.left_center() + vec2(12., 0.),
                            Align2::LEFT_CENTER,
                            crate::i18n::uppercase(tr(row.group.label(drawer.model))),
                            11.,
                            SOFT,
                        );
                    }
                    last = Some(row.group);
                    let (r, response) = ui.allocate_exact_size(
                        vec2(ui.available_width(), if header { 34. } else { 29. }),
                        Sense::click(),
                    );
                    if self.selected == index && (prev || next) {
                        response.scroll_to_me(None);
                    }
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    if moved && response.hovered() && !prev && !next {
                        self.selected = index;
                    }
                    let selected = self.selected == index;
                    if selected || header {
                        ui.painter()
                            .rect_filled(r, 0, if selected { SELECTED } else { BG });
                    }
                    let color = if selected { GREEN } else { INK };
                    let offset = if header { 12. } else { 24. };
                    let title = if header {
                        crate::i18n::uppercase(tr(row.group.label(drawer.model)))
                    } else {
                        row.label.clone()
                    };
                    let label = input_line(
                        ui,
                        &title,
                        if header { 11. } else { 13. },
                        r.width() - offset - 7.,
                        color,
                    );
                    let response = if label.elided {
                        response.on_hover_text(&title)
                    } else {
                        response
                    };
                    ui.painter().galley(
                        r.left_center() + vec2(offset, -label.size().y * 0.5),
                        label,
                        color,
                    );
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        picked = Some(index);
                    }
                }
            });
        let i = picked?;
        field.surrender_focus();
        self.escape();
        Some(rows[i].choice.clone())
    }
}

// Draw small line icons at the current scale. No dependence on optional
// symbol fonts, which vary across desktop environments.
fn paint_mark(p: &Painter, tab: Tab, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.55, color);
    let seg = |a: Vec2, b: Vec2| {
        p.line_segment([c + a, c + b], stroke);
    };
    match tab {
        Tab::Pad(crate::game_keys::pad::Port::Joystick) => {
            p.circle_stroke(c + vec2(2., -5.), 3., stroke);
            seg(vec2(1.3, -2.), vec2(-1., 4.));
            seg(vec2(-7., 4.), vec2(7., 4.));
            for x in [-1., 1.] {
                seg(vec2(7. * x, 4.), vec2(8. * x, 8.));
            }
            seg(vec2(-8., 8.), vec2(8., 8.));
            seg(vec2(-6., 1.), vec2(-4., 1.));
        }
        Tab::More(Extra::Lighting) => {
            for i in 0..6 {
                let v = Vec2::angled(i as f32 * std::f32::consts::TAU / 6.);
                p.circle_stroke(c + v * 5.5, 3.1, stroke);
            }
        }
        Tab::More(Extra::Brightness | Extra::GlobalBrightness) => {
            p.circle_stroke(c, 4.2, stroke);
            for i in 0..8 {
                let v = Vec2::angled(i as f32 * std::f32::consts::TAU / 8.);
                seg(v * 6., v * 9.);
            }
        }
        Tab::Output(ActionKind::Dpi) | Tab::More(Extra::Sensitivity) => {
            p.circle_stroke(c, 6.1, stroke);
            for i in 0..4 {
                let v = Vec2::angled(i as f32 * std::f32::consts::FRAC_PI_2);
                seg(v * 3.8, v * 9.);
            }
            p.circle_filled(c, 1.4, color);
        }
        Tab::Output(ActionKind::Disabled) => {
            p.circle_stroke(c, 7.7, stroke);
            seg(Vec2::splat(-5.3), Vec2::splat(5.3));
        }
        _ => {
            for y in [-6., 0.] {
                seg(vec2(-7., y + 5.), vec2(0., y));
                seg(vec2(0., y), vec2(7., y + 5.));
            }
        }
    }
}

#[test]
fn keypad_keeps_local_controller_curves_separate_from_single_onboard_actions() {
    use crate::game_keys::pad::Port;
    let p = &PRODUCTS[&crate::catalog::onboard::joystick::PID];
    let menu = defaults::menu(p.model, "KEY_A");
    let drawer = Drawer {
        id: Id::new("keypad"),
        title: "A",
        current: Binding::new(ActionKind::Controller),
        display_kind: ActionKind::Controller,
        types: &[ActionKind::Controller],
        model: p.model,
        pid: p.pid,
        menu,
        local: false,
        dynamic: true,
        ports: [Some(Port::Controller), Some(Port::Joystick)],
        wheel: None,
        restore: true,
    };
    let onboard = Tab::Output(ActionKind::Controller);
    let local = Tab::Pad(Port::Controller);
    let tabs = drawer.tabs();
    assert!(tabs.contains(&onboard) && tabs.contains(&local));
    assert_ne!(onboard.label(p.model), local.label(p.model));
    assert_eq!(onboard.label(0x1025), "Controller");
    let found = drawer.results("onboard controller", &[]);
    assert!(found.iter().all(|r| r.group == onboard));
    assert!(found.iter().any(|r| {
        matches!(&r.choice, Pick::Set(b, None) if b.kind == ActionKind::Controller && b.value == 32)
    }));
}

#[test]
fn local_mouse_drawers_show_sensitivity_only_when_the_input_menu_allows_it() {
    let mut seen = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && p.family == "Mouse")
    {
        for b in &p.layout().buttons {
            let menu = defaults::menu(p.model, &b.id);
            if !b.assignment_allowed(p) || !menu.is_some_and(|m| m.has("SENSITIVITY")) {
                continue;
            }
            let local = crate::game_keys::assignments::available(p, b)
                || crate::catalog::onboard::inputs::route(p, b).is_some_and(|r| r.local());
            if !local {
                continue;
            }
            let mut drawer = Drawer {
                id: Id::new("mouse"),
                title: &b.label,
                current: Binding::default(),
                display_kind: ActionKind::Shortcut,
                types: &[ActionKind::Shortcut, ActionKind::Mouse],
                model: p.model,
                pid: p.pid,
                menu,
                local,
                dynamic: false,
                ports: [None; 2],
                wheel: None,
                restore: false,
            };
            let tab = Tab::More(Extra::Sensitivity);
            assert!(drawer.tabs().contains(&tab), "{:04X}/{}", p.pid, b.id);
            drawer.types = &[ActionKind::Dpi, ActionKind::Shortcut];
            assert!(!drawer.tabs().contains(&tab));
            drawer.types = &[ActionKind::Shortcut];
            drawer.menu = None;
            assert!(!drawer.tabs().contains(&tab));
            seen += 1;
        }
    }
    assert!(seen >= 61, "{seen}");
}
