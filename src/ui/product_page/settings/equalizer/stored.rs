//! The hardware list and an offline curve editor have different jobs.
//! Moving a chip changes order or availability. It never copies gains
//! from the local template onto an existing headset preset.
use super::*;
use crate::catalog::bands::order::{Board, Edit, PRESETS, name};

#[derive(Copy, Clone, PartialEq, Eq)]
struct Drag {
    scope: Id,
    board: Board,
    id: u8,
}

fn list(ui: &mut Ui, scope: Id, b: Board, enabled: bool) -> Option<Edit> {
    let ids = b
        .ids
        .into_iter()
        .filter(|id| b.is_enabled(*id) == enabled)
        .collect::<Vec<_>>();
    let mut edit = None;
    let can_drop = |d: &Drag| d.scope == scope && d.board == b && (enabled || b.can_remove(d.id));
    for (index, &id) in ids.iter().enumerate() {
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
        let label = tr(name(id).unwrap_or("Unknown"));
        let area = rect.shrink2(vec2(0., 1.));
        let switch = area.with_min_x(area.right() - 32.);
        let body = area.with_max_x(switch.left() - 4.);
        let r = ui
            .interact(
                body,
                ui.id().with(("move-preset", scope, id)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::Grab);
        if r.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        let ink = if id == b.active {
            GREEN
        } else if enabled {
            INK
        } else {
            SOFT
        };
        ui.painter()
            .rect_filled(area, 3, if r.hovered() { BG } else { PANEL });
        let mark = if b.edited(id) { " *" } else { "" };
        let galley = input_line(
            ui,
            &format!("{label}{mark}"),
            14.,
            (body.width() - 30.).max(10.),
            ink,
        );
        ui.painter().galley(
            pos2(body.left() + 23., body.center().y - galley.size().y * 0.5),
            galley,
            ink,
        );
        for x in [9., 13.] {
            for y in [-4., 0., 4.] {
                ui.painter()
                    .circle_filled(pos2(body.left() + x, body.center().y + y), 1.1, SOFT);
            }
        }
        let may_toggle = !enabled || b.can_remove(id);
        let symbol = if enabled { "−" } else { "+" };
        let toggle = ui
            .interact(
                switch,
                ui.id().with(("enable-preset", scope, id)),
                if may_toggle {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            )
            .on_hover_text(if !may_toggle {
                tr("Keep at least one standard preset.")
            } else if enabled {
                tr("Move to unused presets")
            } else {
                tr("Add to stored presets")
            });
        text(
            ui,
            switch.center(),
            Align2::CENTER_CENTER,
            symbol,
            18.,
            if !may_toggle {
                EDGE
            } else if toggle.hovered() {
                GREEN
            } else {
                INK
            },
        );
        if may_toggle && toggle.clicked() {
            edit = Some(Edit::Place {
                id,
                enabled: !enabled,
                before: None,
            });
        } else if r.clicked() && enabled && id != b.active {
            edit = Some(Edit::Activate(id));
        }
        if primary_pointer(&r) && r.drag_started() {
            r.dnd_set_drag_payload(Drag {
                scope,
                board: b,
                id,
            });
        }
        if let Some(d) = row.dnd_hover_payload::<Drag>()
            && can_drop(&d)
            && d.id != id
        {
            let below = ui.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y > rect.center().y));
            let y = if below {
                rect.bottom() - 1.
            } else {
                rect.top() + 1.
            };
            ui.painter()
                .hline(rect.x_range(), y, Stroke::new(2., GREEN));
            if primary_drop(ui) && row.dnd_release_payload::<Drag>().is_some() {
                let before = ids
                    .iter()
                    .skip(index + usize::from(below))
                    .find(|v| **v != d.id)
                    .copied();
                edit = Some(Edit::Place {
                    id: d.id,
                    enabled,
                    before,
                });
            }
        }
    }
    let (space, end) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
    let drag = end.dnd_hover_payload::<Drag>().filter(|d| can_drop(d));
    let color = if drag.is_some() { GREEN } else { SOFT };
    border(ui, space.shrink(1.), 3, color);
    text(
        ui,
        space.center(),
        Align2::CENTER_CENTER,
        if enabled {
            tr("Drag here to add")
        } else {
            tr("Drag here to remove")
        },
        13.,
        color,
    );
    if let Some(d) = drag
        && primary_drop(ui)
        && end.dnd_release_payload::<Drag>().is_some()
    {
        edit = Some(Edit::Place {
            id: d.id,
            enabled,
            before: None,
        });
    }
    edit
}

fn organize(ui: &mut Ui, pid: u16, b: Board) -> Option<Edit> {
    let mut edit = None;
    // egui's drag payload is global. Both lists share this card's
    // connection and profile scope, even when another board is identical.
    let scope = ui.id().with(pid);
    ui.columns(2, |cols| {
        for (i, col) in cols.iter_mut().enumerate() {
            col.push_id(i, |ui| {
                caption(
                    ui,
                    if i == 0 {
                        trf!("Stored EQ Presets  ({0} / 9)", b.count())
                    } else {
                        tr("Unused EQ Presets").into()
                    },
                );
                if let Some(action) = list(ui, scope, b, i == 0) {
                    edit = Some(action);
                }
            });
        }
    });
    let key = ui.id().with(("swap", pid, b.ids));
    if let Some(&(with, other)) = PRESETS
        .iter()
        .find(|(id, _)| *id >= 10 && !b.ids.contains(id))
    {
        let mut swap = ui.data(|d| d.get_temp::<u8>(key));
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Swap Esports EQ"));
            ComboBox::from_id_salt(("replace", pid))
                .width(168.)
                .selected_text(tr(swap.and_then(name).unwrap_or("Select preset")))
                .show_ui(ui, |ui| {
                    for id in b.ids.into_iter().filter(|i| *i >= 10) {
                        ui.selectable_value(&mut swap, Some(id), tr(name(id).unwrap_or("Unknown")));
                    }
                });
            ui.label(trf!("with {0}", other));
        });
        if let Some(out) = swap {
            caption(
                ui,
                trf!(
                    "Replacing {0} will discard its stored curve.",
                    tr(name(out).unwrap_or("this preset"))
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Cancel")).clicked() {
                    swap = None;
                }
                if primary(ui, tr("Replace preset"), true) {
                    edit = Some(Edit::Replace { out, with });
                    swap = None;
                }
            });
            ui.data_mut(|d| {
                if let Some(s) = swap {
                    d.insert_temp(key, s);
                } else {
                    d.remove::<u8>(key)
                }
            });
        }
    }
    edit
}

impl App {
    pub(super) fn stored_eq(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        mut eq: Editor<'_>,
        b: Board,
        ready: bool,
    ) {
        let key = ui.id().with(("stored-eq", p.pid));
        if !eq.select("", b.title()) || !eq.set_curve(b.gains.map(i32::from).to_vec()) {
            caption(
                ui,
                tr("This headset reported an unrecognized equalizer curve. Read again."),
            );
            return;
        }
        let mut edit = None;
        if let Some(mut on) = b.processing {
            let response = ui
                .add_enabled_ui(ready, |ui| field_switch(ui, &mut on, tr("Onboard EQ")))
                .inner;
            if response.changed() {
                edit = Some(Edit::Power(on));
            }
            if !on {
                caption(
                    ui,
                    tr("Selecting a preset or changing a band will turn EQ on."),
                );
            }
        }
        let mut gains = b.gains;
        ui.add_enabled_ui(ready, |ui| {
            let active = b
                .ids
                .into_iter()
                .filter(|&id| b.is_enabled(id))
                .collect::<Vec<_>>();
            let labels = active
                .iter()
                .map(|id| tr(name(*id).unwrap_or("Unknown")))
                .collect::<Vec<_>>();
            let selected = active.iter().position(|id| *id == b.active).unwrap_or(0);
            if let Some(index) = option_strip_click(ui, &labels, selected)
                && (selected != index || b.processing == Some(false))
            {
                edit = Some(Edit::Activate(active[index]));
            }
            CollapsingHeader::new(tr("Manage EQ Presets"))
                .id_salt(key)
                .show(ui, |ui| {
                    if let Some(op) = organize(ui, p.pid, b) {
                        edit = Some(op);
                    }
                });
            let draft = key.with(("curve", b.active, b.gains));
            let snap = ui.data_mut(|d| d.remove_temp::<(u64, [i8; 10])>(draft));
            let frame = ui.ctx().cumulative_frame_nr();
            if let Some((last, g)) = snap
                && last + 1 >= frame
                && ui.input(|i| {
                    i.focused && (i.pointer.primary_down() || i.pointer.primary_released())
                })
            {
                gains = g;
                eq.set_curve(g.map(i32::from).to_vec());
            }
            let prior = gains;
            chart(ui, &mut eq, None);
            let label = trf!("{0} · Gain (dB)", tr(b.title()));
            let actions = [tr("Reset bands"), tr("Restore preset")];
            let count = if eq.changed() { 2 } else { 1 };
            match card_action_row(ui, Some(&label), &actions[..count]) {
                Some(0) => {
                    eq.edit(vec![0; 10]);
                }
                Some(1) => eq.reset(),
                _ => {}
            }
            gains = std::array::from_fn(|i| eq.gains()[i] as i8);
            if ready && ui.input(|i| i.focused && i.pointer.primary_down()) {
                ui.data_mut(|d| d.insert_temp(draft, (frame, gains)));
            }
            if hardware::completed_edit(ui, draft.with("edit"), prior, gains).is_some()
                && gains != b.gains
            {
                edit = Some(Edit::Curve(gains));
            }
        });
        if let Some(cmd) = edit.filter(|_| ready && ui.is_enabled()) {
            let cmd = match cmd {
                Edit::Activate(id) if b.processing == Some(false) => Edit::Play(id),
                other => other,
            };
            if matches!(cmd, Edit::Curve(_)) {
                let mut changed = Vec::new();
                for (k, v) in eq.preferences() {
                    if form.get(&k) != Some(&v) {
                        changed.push(k.clone());
                        form.set(k, v);
                    }
                }
                if !self.save_completed_preferences(p, form, &changed) {
                    return;
                }
            }
            self.send(Job::Change(Change {
                pid: p.pid,
                control: Control::PlaybackEq,
                previous: Value::StoredEq(b),
                next: Value::StoreEq(cmd),
            }));
        }
    }
}

#[test]
fn a_stored_preset_drag_belongs_to_its_original_editor() {
    let board: Board = serde_json::from_value(serde_json::json!({
        "ids": [0, 1, 2, 3, 10, 11, 12, 13, 14],
        "enabled": 15, "modified": 0, "active": 0, "gains": [0,0,0,0,0,0,0,0,0,0]
    }))
    .unwrap();
    let pid = 0x576;
    for (button, switched, interrupted) in [
        (PointerButton::Primary, false, false),
        (PointerButton::Primary, true, false),
        (PointerButton::Secondary, false, false),
        (PointerButton::Primary, false, true),
    ] {
        let ctx = Context::default();
        use crate::ui::test_input;
        let draw = |editor: u8, events| {
            let mut action = None;
            let output = test_input::frame(&ctx, 620., events, |ui| {
                action = ui.push_id(editor, |ui| organize(ui, pid, board)).inner;
            });
            (output, action)
        };
        let (output, _) = draw(1, vec![]);
        let from = test_input::label(&output, tr("Game"));
        let to = test_input::label(&output, tr("Drag here to remove"));
        let [hover, press, drag, release] = test_input::drag(from, to, button);
        assert!(draw(1, vec![hover, press]).1.is_none());
        assert!(draw(1, vec![drag]).1.is_none());
        let editor = if switched { 2 } else { 1 };
        let pause = if interrupted {
            vec![Event::WindowFocused(false), Event::WindowFocused(true)]
        } else {
            vec![]
        };
        assert!(draw(editor, pause).1.is_none());
        let (_, action) = draw(editor, vec![release]);
        let expected = (!switched && !interrupted && button == PointerButton::Primary).then_some(
            Edit::Place {
                id: 1,
                enabled: false,
                before: None,
            },
        );
        assert_eq!(
            action, expected,
            "{button:?} switched={switched} interrupted={interrupted}"
        );
    }
}
