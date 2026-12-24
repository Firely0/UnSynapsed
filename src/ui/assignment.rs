//! Both editors use the same fixed assignment drawer. Scrolling its contents
//! must never move the selected key or hide the close affordance.
use super::*;
mod changes;
pub(super) use changes::{Changes, Leave, MouseTarget};
mod list;
mod navigator;
pub(super) use list::{List, Row};
pub(super) use navigator::{Extra, Navigator, Pick, Tab};

pub(super) fn mouse_kind(key: u16, kind: ActionKind) -> bool {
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
                    let title = input_line(ui, self.title, 13., 210., INK);
                    if title.elided {
                        ui.interact(
                            rect(o, 39., 0., 214., 35.),
                            self.id.with("title"),
                            Sense::hover(),
                        )
                        .on_hover_text(self.title);
                    }
                    ui.painter()
                        .galley(o + vec2(146., 18.) - title.size() * 0.5, title, INK);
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

/// Return a request for the reviewed desktop action without encoding a
/// speculative mouse function in the hardware binding.
pub(super) fn mouse_output(
    ui: &mut Ui,
    b: &mut Binding,
    kinds: &[ActionKind],
    can_trigger: bool,
) -> bool {
    use ActionKind::*;
    let mut button6 = false;
    let basic = matches!(b.kind, Mouse | TurboMouse);
    let name = if basic {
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
                if ui.selectable_label(basic && b.value == v, tr(t)).clicked() {
                    if !basic {
                        *b = Binding::new(Mouse);
                    }
                    b.value = v;
                }
            }
            if can_trigger && crate::catalog::onboard::local::desktop::Session::supports_button6() {
                button6 = ui
                    .selectable_label(false, tr("Mouse Button 6 (local)"))
                    .on_hover_text(tr(
                        "Uses a free function key with all modifiers. Keep UnSynapsed running.",
                    ))
                    .clicked();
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
    if matches!(b.kind, Mouse | TurboMouse) && kinds.contains(&TurboMouse) {
        toggle_turbo(ui, b, Mouse, TurboMouse);
    }
    button6
}
pub(super) fn toggle_turbo(ui: &mut Ui, b: &mut Binding, plain: ActionKind, repeat: ActionKind) {
    let mut turbo = b.kind == repeat;
    if ui.checkbox(&mut turbo, tr("Enable Turbo")).changed() {
        b.kind = if turbo { repeat } else { plain };
        b.count = b.count.max(1);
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
    fn hardware_cycle_is_kept_on_application_button_but_not_a_wheel_pulse() {
        assert!(mouse_kind(128, ActionKind::Profile));
        assert!(mouse_kind(384, ActionKind::Profile));
        assert!(mouse_kind(14, ActionKind::Profile));
        assert!(!mouse_kind(9, ActionKind::Profile));
        assert!(!mouse_kind(266, ActionKind::HyperShift));
        assert!(mouse_kind(106, ActionKind::WheelMode));
    }
}
