//! Both editors use the same fixed assignment drawer. Scrolling its contents
//! must never move the selected key or hide the close affordance.
use super::*;
mod changes;
pub(super) use changes::{Changes, Leave, MouseTarget};
mod list;
mod navigator;
pub(super) use list::{List, Row};
pub(super) use navigator::{Extra, Navigator, Pick, Tab};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum SaveKind {
    Device,
    Local,
    Draft,
}

/// The drawer reserves 221 × 39 points. Let the longer action use spare
/// width, then wrap within its own button instead of growing past the rail.
pub(super) fn save_actions(ui: &mut Ui, kind: SaveKind, enabled: bool) -> (bool, Response) {
    let label = match kind {
        SaveKind::Device => tr("SAVE"),
        SaveKind::Local => tr("SAVE LOCALLY"),
        SaveKind::Draft => tr("SAVE DRAFT"),
    };
    let cancel = tr("CANCEL");
    ui.horizontal(|ui| {
        let gap = 6.;
        ui.spacing_mut().item_spacing.x = gap;
        ui.spacing_mut().button_padding = vec2(5., 2.);
        let width = ui.available_width() - gap;
        let cancel_width = (text_width(ui, cancel, 12.) + 14.).clamp(68., 88.);
        let button = |text| Button::new(RichText::new(text).size(12.)).wrap();
        let cancelled = ui.add_sized([cancel_width, 32.], button(cancel)).clicked();
        let response = ui
            .push_id(label, |ui| {
                let button = if kind == SaveKind::Draft {
                    button(label)
                } else {
                    Button::new(RichText::new(label).size(12.).color(if enabled {
                        BLACK
                    } else {
                        SOFT
                    }))
                    .wrap()
                    .fill(if enabled { GREEN } else { TILE })
                };
                ui.add_enabled_ui(enabled, |ui| {
                    ui.add_sized([width - cancel_width, 32.], button)
                })
                .inner
            })
            .inner;
        (cancelled, response)
    })
    .inner
}

#[cfg(test)]
#[test]
fn assignment_footer_displays_both_actions_in_every_language() {
    let old = Language::current();
    let ctx = Context::default();
    for &lang in Language::ALL {
        lang.activate();
        configure_fonts(&ctx);
        for kind in [SaveKind::Device, SaveKind::Local, SaveKind::Draft] {
            let bounds = Rect::from_min_size(pos2(40., 40.), vec2(221., 39.));
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                let mut footer = child(ui, bounds, "binding-save");
                let (cancelled, response) = save_actions(&mut footer, kind, false);
                assert!(!cancelled && !response.enabled());
                assert!(
                    bounds.expand(1.).contains_rect(response.rect),
                    "{lang:?} {:?}",
                    response.rect
                );
            });
            let mut labels = 0;
            for s in frame.shapes {
                if let Shape::Text(t) = s.shape {
                    assert!(
                        !t.galley.elided
                            && bounds.expand(1.).contains_rect(t.visual_bounding_rect()),
                        "{lang:?} {}",
                        t.galley.text()
                    );
                    labels += 1;
                }
            }
            assert_eq!(labels, 2);
        }
    }
    old.activate();
}

pub(super) fn wheel_step(key: u16) -> bool {
    matches!(key as u8, 9 | 10)
}

pub(super) fn mouse_kind(key: u16, kind: ActionKind) -> bool {
    if kind.is_turbo() && wheel_step(key) {
        return false;
    }
    let Some(menu) = crate::product::defaults::mouse_menu(key) else {
        return kind == ActionKind::SavedSetting;
    };
    // The physical application switch can cycle stored profiles without a
    // vendor launcher. Keep that hardware option on both layers.
    menu.offers(kind)
        || (menu.has("APP_SPECIFIC")
            && matches!(kind, ActionKind::Profile | ActionKind::ProfileSlot))
}
pub(super) const MOUSE: &[ActionKind] = &{
    use ActionKind::*;
    [
        SavedSetting,
        Shortcut,
        Mouse,
        Dpi,
        HyperShift,
        MacroRepeat,
        Profile,
        WheelMode,
        ScrollStage,
        Media,
        DoubleClick,
        TurboKey,
        TurboMouse,
        DpiClutch,
        Disabled,
    ]
};

fn icon(kind: ActionKind) -> &'static str {
    use ActionKind::*;
    match kind {
        SavedSetting | NativeDefault => "⟳",
        Shortcut => "keys",
        Mouse => "buttons",
        Dpi | DpiStage => "D",
        HyperShift => "H",
        MacroRepeat | MacroHeld | MacroToggle | MacroQueue => "macro",
        Profile | ProfileSlot => "layers",
        WheelMode => "scroll",
        ScrollStage => "S",
        Media => "media",
        DoubleClick => "2×",
        TurboKey => "T",
        TurboMouse => "T+",
        DpiClutch => "C",
        Disabled => "×",
        Perfect180 | Controller => "games",
        LocalKeymap => "memory",
    }
}

pub(super) struct Drawer<'a> {
    pub id: Id,
    pub title: &'a str,
    pub current: Binding,
    pub display_kind: ActionKind,
    pub types: &'a [ActionKind],
    pub model: u16,
    pub pid: u16,
    pub menu: Option<crate::product::defaults::Menu>,
    pub local: bool,
    pub dynamic: bool,
    pub ports: [Option<crate::game_keys::pad::Port>; 2],
    pub wheel: Option<bool>,
    pub restore: bool,
}
impl Drawer<'_> {
    pub fn show(
        self,
        ctx: &Context,
        app: &mut App,
        body: impl FnOnce(&mut App, &mut Ui, &mut Ui, Option<Pick>),
    ) -> bool {
        let nav = &mut app.desk.navigator;
        if !app.desk.changes.asking()
            && !keyboard::listening(ctx)
            && (nav.searching || !ctx.egui_wants_keyboard_input())
            && !Popup::is_any_open(ctx)
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            && !nav.escape()
        {
            return true;
        }
        let mut close = false;
        let bounds = ctx.content_rect();
        let x = app.desk.buttons.editor_left(self.pid, bounds);
        Area::new(self.id)
            .order(Order::Middle)
            .fixed_pos(bounds.min + vec2(x, 132.))
            .movable(false)
            .show(ctx, |ui| {
                let h = (ctx.content_rect().height() - 151.).clamp(270., 606.);
                let (r, _) = ui.allocate_exact_size(vec2(292., h), Sense::hover());
                ui.painter().rect_filled(r, 4, PANEL);
                border(ui, r, 4, EDGE);
                let o = r.min;
                ui.painter().rect_filled(rect(o, 1., 1., 290., 35.), 3, BG);
                if !app.desk.navigator.searching {
                    let mut job = text::LayoutJob::simple(
                        self.title.into(),
                        FontId::proportional(13.),
                        INK,
                        210.,
                    );
                    job.halign = Align::Center;
                    job.wrap.max_rows = 2;
                    let title = ui.painter().layout_job(job);
                    if title.elided {
                        ui.interact(
                            rect(o, 39., 0., 214., 35.),
                            self.id.with("title"),
                            Sense::hover(),
                        )
                        .on_hover_text(self.title);
                    }
                    let y = 18. - title.size().y * 0.5;
                    ui.painter().galley(o + vec2(146., y), title, INK);
                    text(
                        ui,
                        o + vec2(273., 18.),
                        Align2::CENTER_CENTER,
                        "×",
                        24.,
                        INK,
                    );
                    close = hit(ui, rect(o, 258., 3., 30., 30.), "close")
                        .on_hover_text(tr("Cancel"))
                        .clicked();
                }
                let was_searching = app.desk.navigator.searching;
                let mut next = self.controls(ui, r, app);
                if app.desk.navigator.searching
                    || app.desk.navigator.expanded
                    || was_searching && next.is_none()
                {
                    return;
                }
                if next.is_some() {
                    app.product.pad = None;
                }
                if let Some(Pick::Tab(Tab::More(action))) = next {
                    app.start_extra(action);
                    next = None;
                } else if next.is_some() {
                    app.reset_assignment_link();
                }
                let mut footer = child(ui, rect(o, 58., h - 43., 221., 39.), "binding-save");
                line(ui, o + vec2(53., h - 52.), o + vec2(279., h - 52.), EDGE);
                let mut sub = child(ui, rect(o, 60., 52., 211., h - 111.), "binding");
                ScrollArea::vertical()
                    .id_salt((
                        "binding-options",
                        u8::from(self.display_kind),
                        app.shortcuts.panel(),
                        app.product.pad.as_ref().map(|e| e.port.title()),
                    ))
                    .show(&mut sub, |ui| {
                        let width = (ui.available_width() - 6.).clamp(90., 204.);
                        ui.set_width(width);
                        ui.spacing_mut().combo_width = width;
                        ui.spacing_mut().slider_width = (width - 86.).max(64.);
                        ui.spacing_mut().text_edit_width = width;
                        if app.shortcuts.panel().is_some() {
                            if let Some(binding) = app.assignment_actions(
                                ui,
                                self.local,
                                self.model,
                                &self.current,
                                false,
                            ) {
                                next = Some(Pick::Set(binding, None));
                            } else {
                                if footer
                                    .add_sized([205., 26.], Button::new(tr("BACK")))
                                    .clicked()
                                {
                                    app.back_to_assignment();
                                }
                                return;
                            }
                        }
                        body(app, ui, &mut footer, next);
                    });
            });
        close
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalMouse {
    Button6,
    Scroll(bool),
}
impl LocalMouse {
    pub(super) fn action(self, model: u16) -> shortcuts::Destination {
        match self {
            Self::Button6 => shortcuts::Destination::MouseButton6 { model },
            Self::Scroll(right) => shortcuts::Destination::HorizontalScroll { model, right },
        }
    }
}
pub(super) fn scroll_label(right: bool) -> String {
    trf!(
        "{0} (local)",
        tr(if right { "Scroll right" } else { "Scroll left" })
    )
}

const REPEAT_SCROLL: &[(u16, &str)] = &[
    (9, "Repeat Scroll Up"),
    (10, "Repeat Scroll Down"),
    (104, "Repeat Scroll Left"),
    (105, "Repeat Scroll Right"),
];

/// Return a request for the reviewed desktop action without encoding a
/// speculative mouse function in the hardware binding.
pub(super) fn mouse_output(
    ui: &mut Ui,
    b: &mut Binding,
    kinds: &[ActionKind],
    can_trigger: bool,
) -> Option<LocalMouse> {
    use ActionKind::*;
    let mut request = None;
    let basic = matches!(b.kind, Mouse | TurboMouse);
    let repeat = kinds.contains(&TurboMouse);
    let preset = repeat
        && b.kind == TurboMouse
        && b.count == Binding::REPEAT_RATE
        && REPEAT_SCROLL.iter().any(|&(v, _)| v == b.value);
    let name = if preset {
        label(REPEAT_SCROLL, b.value)
    } else if basic {
        label(MICE, b.value)
    } else {
        b.kind.label()
    };
    ComboBox::from_id_salt("mouse")
        .selected_text(tr(name))
        .width(ui.available_width())
        .truncate()
        .show_ui(ui, |ui| {
            for &(v, t) in MICE {
                if ui
                    .selectable_label(basic && !preset && b.value == v, tr(t))
                    .clicked()
                {
                    if !basic || preset {
                        *b = Binding::new(Mouse);
                    }
                    b.value = v;
                }
            }
            if repeat {
                for &(value, name) in REPEAT_SCROLL {
                    if ui
                        .selectable_label(preset && b.value == value, tr(name))
                        .clicked()
                    {
                        *b = Binding {
                            value,
                            ..Binding::new(TurboMouse)
                        };
                    }
                }
            }
            if can_trigger {
                for right in [false, true] {
                    if ui
                        .selectable_label(false, scroll_label(right))
                        .on_hover_text(tr("Keep UnSynapsed running to use this shortcut."))
                        .clicked()
                    {
                        request = Some(LocalMouse::Scroll(right));
                    }
                }
                if crate::catalog::onboard::local::desktop::Session::supports_button6()
                    && ui
                        .selectable_label(false, tr("Mouse Button 6 (local)"))
                        .on_hover_text(tr(
                            "Uses a free function key with all modifiers. Keep UnSynapsed running.",
                        ))
                        .clicked()
                {
                    request = Some(LocalMouse::Button6);
                }
            }
            for kind in [DoubleClick, WheelMode] {
                if kinds.contains(&kind)
                    && ui
                        .selectable_label(b.kind == kind, tr(kind.label()))
                        .clicked()
                {
                    *b = Binding::new(kind);
                }
            }
        });
    if b.kind == TurboMouse || b.kind == Mouse && repeat {
        toggle_turbo(ui, b, Mouse, TurboMouse);
    }
    request
}
pub(super) fn turbo_key_limit() -> &'static str {
    tr("A Turbo key won't fit in this onboard slot. Choose a shortcut or a Turbo mouse action.")
}

pub(super) fn toggle_turbo(ui: &mut Ui, b: &mut Binding, plain: ActionKind, repeat: ActionKind) {
    let mut turbo = b.kind == repeat;
    if ui.checkbox(&mut turbo, tr("Enable Turbo")).changed() {
        b.kind = if turbo { repeat } else { plain };
        b.count = if turbo { Binding::REPEAT_RATE } else { 1 };
    }
}

pub(super) fn repeat_controls(ui: &mut Ui, b: &mut Binding, local: bool, pulse: bool) {
    if pulse
        && matches!(
            b.kind,
            ActionKind::Shortcut
                | ActionKind::Mouse
                | ActionKind::TurboMouse
                | ActionKind::TurboKey
        )
    {
        caption(
            ui,
            tr("Turbo needs a button you can hold. A wheel step only triggers once."),
        );
        return;
    }
    if !b.kind.is_turbo() {
        return;
    }
    ui.add(numeric_drag(
        &mut b.count,
        1..=if local { 30 } else { 50 },
        |field| field.suffix(format!(" {}", tr("/ sec"))),
    ));
    let ms = b.repeat_period_ms();
    if !local && ms * u16::from(b.count) != 1000 && b.count > 0 {
        caption(
            ui,
            trf!(
                "Stored as {0} ms per repeat (about {1}/s).",
                ms,
                format!("{:.2}", 1000. / f64::from(ms))
            ),
        );
    }
}
// An isolated picker reuses the physical diagrams in the Macro module.
// It can change the visible side and return a key, never open an editor.
pub(super) struct MapPick<'a> {
    pub view: usize,
    pub focus: Option<usize>,
    pub shift: bool,
    pub profile: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turbo_rate_only_changes_on_a_primary_drag() {
        let binding = Binding {
            kind: ActionKind::TurboMouse,
            count: 10,
            ..Binding::default()
        };
        crate::ui::test_input::assert_primary_field(binding, "10", |ui, draft| {
            repeat_controls(ui, draft, false, false)
        });
    }

    #[test]
    fn hardware_cycle_is_kept_on_application_button_but_not_a_wheel_pulse() {
        assert!(mouse_kind(128, ActionKind::Profile));
        assert!(mouse_kind(384, ActionKind::Profile));
        assert!(mouse_kind(14, ActionKind::Profile));
        assert!(!mouse_kind(9, ActionKind::Profile));
        assert!(!mouse_kind(266, ActionKind::HyperShift));
        for kind in [ActionKind::TurboKey, ActionKind::TurboMouse] {
            for layer in [0, 256] {
                for key in [9, 10] {
                    assert!(!mouse_kind(key + layer, kind));
                }
                for key in [3, 52, 53] {
                    assert!(mouse_kind(key + layer, kind));
                }
            }
        }
        assert!(mouse_kind(106, ActionKind::WheelMode));
    }
}
