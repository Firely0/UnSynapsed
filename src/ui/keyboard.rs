//! Focused, one-shot shortcut entry shared by both button editors and
//! Global Shortcuts. The only input source is the current egui window.
use super::*;

#[derive(Clone, Copy)]
struct Group {
    label: &'static str,
    keys: &'static [u8],
}

// Preserve the assignment panel's ordering, including 0 before 1 in both
// number rows. Keep the additional USB usages available on this desktop.
const GROUPS: [Group; 7] = [
    Group {
        label: "Key Recording",
        keys: &[],
    },
    Group {
        label: "Alphanumeric",
        keys: &[
            4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
            27, 28, 29, 39, 30, 31, 32, 33, 34, 35, 36, 37, 38,
        ],
    },
    Group {
        label: "Function",
        keys: &[
            58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 104, 105, 106, 107, 108, 109, 110, 111,
            112, 113, 114, 115,
        ],
    },
    Group {
        label: "Numpad",
        keys: &[
            83, 98, 89, 90, 91, 92, 93, 94, 95, 96, 97, 84, 85, 86, 87, 99, 88, 103,
        ],
    },
    Group {
        label: "Navigation",
        keys: &[
            82, 81, 80, 79, 75, 78, 42, 43, 44, 40, 41, 73, 74, 76, 77, 70, 72, 101, 102,
        ],
    },
    Group {
        label: "Modifiers",
        keys: &[224, 228, 225, 229, 226, 230, 227, 231, 57, 71],
    },
    Group {
        label: "Symbols",
        keys: &[53, 50, 45, 46, 47, 48, 49, 51, 52, 54, 55, 56, 100],
    },
];

#[derive(Clone, Copy)]
struct Armed {
    id: Id,
    frame: u64,
}
fn capture_id() -> Id {
    Id::new("focused-key-entry")
}
fn active(ctx: &Context) -> Option<Id> {
    let current = ctx.cumulative_frame_nr();
    ctx.data(|m| m.get_temp::<Armed>(capture_id()))
        .filter(|a| current.saturating_sub(a.frame) <= 1)
        .map(|a| a.id)
}
pub(super) fn listening(ctx: &Context) -> bool {
    active(ctx).is_some()
}

pub(super) fn capture(input: &InputState) -> Option<(u8, u8)> {
    let mut mods = input.modifiers;
    input.events.iter().find_map(|event| {
        let (key, m) = match event {
            Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                modifiers,
            } => (physical_key.unwrap_or(*key), *modifiers),
            Event::ModifiersChanged(m) => {
                mods = *m;
                return None;
            }
            _ => (crate::recorder::edit_key(event, mods)?, mods),
        };
        let mask = crate::recorder::modifier_bits(m);
        Some((crate::recorder::usage(key)?, mask))
    })
}

pub(super) fn field(ui: &mut Ui, label: &str, accept: impl Fn(u8, u8) -> bool) -> Option<(u8, u8)> {
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width().min(300.), 28.), Sense::click());
    let id = response.id;
    let ctx = ui.ctx();
    let mut live = active(ctx) == Some(id);
    let mut value = None;
    let error = id.with("invalid");
    if live {
        if !ui.is_enabled()
            || !ui.is_rect_visible(r)
            || !ui.input(|i| i.focused)
            || response.clicked_elsewhere()
            || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            live = false;
        } else if let Some((key, mods)) = ui.input(capture) {
            if accept(key, mods) {
                value = Some((key, mods));
                live = false;
            } else {
                ctx.data_mut(|d| d.insert_temp(error, true));
            }
        }
        if !live {
            ctx.data_mut(|d| d.remove::<Armed>(capture_id()));
            response.surrender_focus();
        }
    } else if response.clicked() {
        response.request_focus();
        ctx.data_mut(|d| d.remove::<bool>(error));
        ctx.request_repaint();
        live = true;
    }
    if live {
        let frame = ctx.cumulative_frame_nr();
        ctx.data_mut(|d| d.insert_temp(capture_id(), Armed { id, frame }));
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    vertical_arrows: true,
                    horizontal_arrows: true,
                    escape: true,
                },
            )
        });
    }
    let invalid = live && ctx.data(|d| d.get_temp::<bool>(error) == Some(true));
    let title = if invalid {
        tr("Try another shortcut")
    } else if live {
        tr("Press a key combination")
    } else {
        label
    };
    let color = if invalid {
        Color32::LIGHT_RED
    } else if live || response.hovered() {
        GREEN
    } else {
        INK
    };
    ui.painter().rect_filled(r, 2, PANEL);
    border(
        ui,
        r,
        2,
        if live || response.hovered() {
            color
        } else {
            EDGE
        },
    );
    let line = input_line(ui, title, 14., r.width() - 16., color);
    ui.painter().galley(
        pos2(r.left() + 8., r.center().y - line.size().y / 2.),
        line,
        color,
    );
    response.on_hover_text(trf!(
        "{0}\nClick and press a key combination. Esc cancels.",
        label
    ));
    value
}

pub(super) fn assignment(ui: &mut Ui, action: &mut Binding, supported: impl Fn(u8) -> bool) {
    let group_id = ui.make_persistent_id("key-group");
    let frame = ui.ctx().cumulative_frame_nr();
    let mut group = ui
        .data(|m| m.get_temp::<(usize, u64, u16)>(group_id))
        .filter(|(i, last, key)| {
            frame.saturating_sub(*last) <= 1 && *i < GROUPS.len() && *key == action.value
        })
        .map_or(0, |(i, _, _)| i);
    let width = ui.available_width().min(300.);
    ComboBox::from_id_salt("category")
        .width(width)
        .selected_text(tr(GROUPS[group].label))
        .show_ui(ui, |ui| {
            for (i, g) in GROUPS.iter().enumerate() {
                if i != 0 && !g.keys.iter().copied().any(&supported) {
                    continue;
                }
                if ui.selectable_value(&mut group, i, tr(g.label)).changed() && i != 0 {
                    if i == 5 || action.value >= 224 {
                        action.mods = 0;
                    }
                    if let Some(&first) = g.keys.iter().find(|&&k| supported(k)) {
                        action.value = u16::from(first);
                    }
                }
            }
        });
    if group == 0 {
        let label = action.encode().map_or_else(
            |_| tr("Enter a key").to_string(),
            |b| describe(&b, |_| String::new()),
        );
        if let Some((key, mods)) = field(ui, &label, |k, _| supported(k)) {
            action.value = u16::from(key);
            action.mods = mods;
        }
    } else {
        ComboBox::from_id_salt("key")
            .width(width)
            .selected_text(key_name(action.value as u8))
            .show_ui(ui, |ui| {
                for &k in GROUPS[group].keys {
                    if supported(k) {
                        ui.selectable_value(&mut action.value, u16::from(k), key_name(k));
                    }
                }
            });
    }
    ui.data_mut(|d| d.insert_temp(group_id, (group, frame, action.value)));
    if group != 5 {
        let include = ui.make_persistent_id("modifiers");
        let mut enabled = action.mods != 0
            || ui.data(|d| {
                d.get_temp::<u64>(include)
                    .is_some_and(|last| frame.saturating_sub(last) <= 1)
            });
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut enabled, tr("Include modifiers")).changed() && !enabled {
                action.mods = 0;
            }
            if !cfg!(target_os = "macos")
                && action.mods & 0x88 == 0
                && (1..224).contains(&action.value)
                && ui
                    .button(tr("+ Super (Win)"))
                    .on_hover_text(tr("Capture the other keys first, then add Super without triggering a desktop shortcut."))
                    .clicked()
            {
                enabled = true;
                action.mods |= 8;
            }
        });
        if enabled {
            ui.data_mut(|d| d.insert_temp(include, frame));
            ui.horizontal_wrapped(|ui| {
                for (i, &name) in MODS.iter().enumerate() {
                    if ui
                        .selectable_label(action.mods & (1 << i) != 0, name)
                        .clicked()
                    {
                        action.mods ^= 1 << i;
                    }
                }
            });
        } else {
            ui.data_mut(|d| d.remove::<u64>(include));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bindable_key_is_available_in_exactly_one_group() {
        let mut all: Vec<u8> = GROUPS.iter().flat_map(|g| g.keys.iter().copied()).collect();
        all.sort_unstable();
        let allowed: Vec<u8> = (0..=u8::MAX).filter(|k| key_name(*k) != "?").collect();
        assert_eq!(all, allowed);
    }
    fn key(key: Key, m: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: m,
        }
    }
    fn frame(ctx: &Context, events: Vec<Event>, focus: bool) -> Option<(u8, u8)> {
        let mut v = None;
        crate::ui::offscreen_frame(
            ctx,
            RawInput {
                events,
                focused: focus,
                ..Default::default()
            },
            |ui| {
                if let Some(k) = field(ui, "Press a key", |k, _| k != 68) {
                    v = Some(k);
                }
            },
        );
        v
    }
    fn arm(ctx: &Context) {
        let pos = pos2(20., 12.);
        frame(ctx, vec![Event::PointerMoved(pos)], true);
        for pressed in [true, false] {
            frame(
                ctx,
                vec![Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                }],
                true,
            );
        }
        assert!(listening(ctx));
    }
    #[test]
    fn focused_combination_is_one_shot_and_respects_the_device_filter() {
        let ctx = Context::default();
        assert_eq!(frame(&ctx, vec![key(Key::G, Modifiers::CTRL)], true), None);
        arm(&ctx);
        assert_eq!(
            frame(&ctx, vec![key(Key::F11, Modifiers::NONE)], true),
            None
        );
        assert!(listening(&ctx));
        assert_eq!(
            frame(
                &ctx,
                vec![key(Key::ArrowRight, Modifiers::CTRL | Modifiers::SHIFT)],
                true
            ),
            Some((79, 3))
        );
        assert!(!listening(&ctx));
        assert_eq!(frame(&ctx, vec![key(Key::G, Modifiers::CTRL)], true), None);
    }
    #[test]
    fn focus_loss_and_escape_leave_the_previous_binding_intact() {
        let ctx = Context::default();
        arm(&ctx);
        assert_eq!(
            frame(&ctx, vec![key(Key::Escape, Modifiers::NONE)], true),
            None
        );
        assert!(!listening(&ctx));
        arm(&ctx);
        assert_eq!(frame(&ctx, vec![key(Key::G, Modifiers::CTRL)], false), None);
        assert!(!listening(&ctx));
    }
}
