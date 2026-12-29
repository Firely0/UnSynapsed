//! A direct route to a solid color, including while Spectrum or Off hides
//! the effect's regular color picker. Only an explicit choice returns RGB.
use super::*;

const SWATCHES: [(&str, [u8; 3]); 8] = [
    ("Green", [0, 255, 0]),
    ("Cyan", [0, 255, 255]),
    ("Blue", [0, 0, 255]),
    ("Violet", [160, 0, 255]),
    ("Pink", [255, 0, 128]),
    ("Red", [255, 0, 0]),
    ("Orange", [255, 128, 0]),
    ("White", [255, 255, 255]),
];

fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let text = text.trim();
    let text = text.strip_prefix('#').unwrap_or(text);
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(text, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

/// The guarded `#RRGGBB` entry shared by the preset and Studio color
/// pickers. The draft stays outside the profile until Set or Enter; commit
/// nothing on blur, Tab, redraw, Escape or an invalid string.
pub(in crate::ui) fn hex_field(ui: &mut Ui, id: Id, current: Option<[u8; 3]>) -> Option<[u8; 3]> {
    let frame = ui.ctx().cumulative_frame_nr();
    let initial = current
        .map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}"))
        .unwrap_or_default();
    let mut text = ui
        .data_mut(|d| d.remove_temp::<(u64, Option<[u8; 3]>, String)>(id))
        .filter(|(last, source, _)| *last + 1 >= frame && *source == current)
        .map_or_else(|| initial.clone(), |(_, _, v)| v);
    let field = ui.add(
        TextEdit::singleline(&mut text)
            .id(id.with("input"))
            .desired_width(82.)
            .font(TextStyle::Monospace)
            .hint_text("#RRGGBB")
            .char_limit(24),
    );
    let escaped = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let parsed = parse_hex(&text);
    let set = ui
        .add_enabled(
            parsed.is_some() && parsed != current,
            Button::new(tr("Set")),
        )
        .clicked();
    let mut choice = None;
    if !escaped && (set || enter) && parsed.is_some() {
        choice = parsed;
    }
    if !escaped && text != initial && choice.is_none() && ui.is_enabled() {
        ui.data_mut(|d| d.insert_temp(id, (frame, current, text)));
    }
    choice.filter(|rgb| ui.is_enabled() && current != Some(*rgb))
}

pub(in crate::ui) fn static_color(ui: &mut Ui, current: Option<[u8; 3]>) -> Option<[u8; 3]> {
    swatches(ui, current, "Static")
}

pub(super) fn swatches(ui: &mut Ui, current: Option<[u8; 3]>, label: &str) -> Option<[u8; 3]> {
    let id = ui.id().with("solid-hex");
    let mut choice = None;
    let gap = 6.;
    let palette_width = text_width(ui, tr(label), 14.)
        + gap
        + SWATCHES.len() as f32 * (22. + gap)
        + if current.is_some() { 44. } else { 0. };
    let hex_width = 100. + text_width(ui, tr("Set"), 14.) + 20.;
    let inline = ui.available_width() >= palette_width + hex_width;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.label(tr(label));
        for (name, rgb @ [r, g, b]) in SWATCHES {
            let name = tr(name);
            let (rect, response) = ui.allocate_exact_size(vec2(22., 22.), Sense::click());
            let selected = current == Some(rgb);
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, name)
            });
            ui.painter()
                .rect_filled(rect.shrink(2.), 3., Color32::from_rgb(r, g, b));
            if selected || response.hovered() || response.has_focus() {
                border(ui, rect, 4, INK);
            }
            if response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(if label == "Static" {
                    trf!(
                        "Static {0} · #{1}",
                        name,
                        format_args!("{r:02X}{g:02X}{b:02X}")
                    )
                } else {
                    format!("{} · {name} · #{r:02X}{g:02X}{b:02X}", tr(label))
                })
                .clicked()
            {
                choice = Some(rgb);
            }
        }
        if let Some(mut rgb) = current
            && ui.color_edit_button_srgb(&mut rgb).changed()
            && current != Some(rgb)
        {
            choice = Some(rgb);
        }
        // The hex draft stays outside both the profile and the hardware
        // gesture until Set or Enter. Never commit on blur, Tab or redraw.
        if inline && let Some(rgb) = hex_field(ui, id, current) {
            choice = Some(rgb);
        }
    });
    if !inline {
        ui.horizontal_wrapped(|ui| {
            if let Some(rgb) = hex_field(ui, id, current) {
                choice = Some(rgb);
            }
        });
    }
    choice.filter(|rgb| ui.is_enabled() && current != Some(*rgb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_exposes_both_pickers_and_opens_the_swatch_menu_from_the_keyboard() {
        use accesskit::{Action, HasPopup, Role};
        let ctx = Context::default();
        configure(&ctx);
        ctx.enable_accesskit();
        let mut rgb = [12, 34, 56];
        let mut frame = |key: Option<Key>| {
            let events = key
                .into_iter()
                .flat_map(|key| {
                    [true, false].map(|pressed| Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    })
                })
                .collect();
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(!super::super::palette_button(ui, "Color 2", &mut rgb));
                },
            )
        };
        let _ = frame(None);
        for (role, popup) in [
            (Role::ColorWell, HasPopup::Dialog),
            (Role::Button, HasPopup::Menu),
        ] {
            let tree = frame(Some(Key::Tab))
                .platform_output
                .accesskit_update
                .unwrap();
            let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
            assert_eq!(node.role(), role);
            assert_eq!(node.has_popup(), Some(popup));
            assert_eq!(node.label(), Some(tr("Color 2")));
            assert_eq!(node.value(), Some("#0C2238"));
            assert!(node.supports_action(Action::Focus));
            assert!(node.supports_action(Action::Click));
        }
        let _ = frame(Some(Key::Enter));
        let tree = frame(None).platform_output.accesskit_update.unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Button && node.label() == Some(tr("Green")))
        );
        assert_eq!(rgb, [12, 34, 56]);
    }

    #[test]
    fn two_color_presets_keep_each_color_on_its_own_row() {
        use presets::{Palette, Preset};
        let pair = Palette::Pair([12, 34, 56], [78, 90, 123]);
        for language in [Language::English, Language::German, Language::Japanese] {
            language.activate();
            let ctx = Context::default();
            configure_fonts(&ctx);
            for effect in [
                Preset::Breathing(pair),
                Preset::Starlight {
                    duration: 2,
                    palette: pair,
                },
            ] {
                for width in [280., 620.] {
                    let mut value = Value::Preset(effect);
                    let frame = crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 480.))),
                            ..Default::default()
                        },
                        |ui| {
                            super::super::zone(ui, 0x022b, 0x1ff, &mut value);
                        },
                    );
                    assert_eq!(value, Value::Preset(effect));
                    let row = |label: &str| {
                        frame
                            .shapes
                            .iter()
                            .find_map(|shape| match &shape.shape {
                                Shape::Text(text) if text.galley.text() == label => {
                                    let rect = text.visual_bounding_rect();
                                    assert!(
                                        rect.right() <= width,
                                        "{language:?} {label}: {rect:?}"
                                    );
                                    Some(rect)
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| panic!("Missing {label}"))
                    };
                    let first = row("#0C2238");
                    let second = row("#4E5A7B");
                    assert!(first.bottom() < second.top());
                    assert!(second.bottom() < row(tr("Random color")).top());
                }
            }
        }
        Language::English.activate();
    }

    #[test]
    fn swatch_titles_follow_the_language_without_changing_the_color() {
        let ctx = Context::default();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for title in ["Static", "Color 1", "Color 2"] {
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    assert_eq!(swatches(ui, Some([12, 34, 56]), title), None);
                });
                assert!(
                    frame.shapes.iter().any(|shape| {
                        matches!(&shape.shape, Shape::Text(t) if t.galley.text() == tr(title))
                    }),
                    "{} · {title}",
                    language.code()
                );
            }
        }
        Language::English.activate();
    }

    #[test]
    fn hex_requires_exactly_three_bytes() {
        assert_eq!(parse_hex(" #fF00c3 "), Some([255, 0, 195]));
        assert_eq!(parse_hex("000000"), Some([0; 3]));
        for text in [
            "fff",
            "#AABBCCDD",
            "+12345",
            "AB01XY",
            "##ff00ff",
            "ß0134",
            "",
        ] {
            assert_eq!(parse_hex(text), None);
        }
    }
    #[test]
    fn spectrum_hex_only_switches_to_static_on_explicit_commit() {
        let ctx = Context::default();
        let mut value = Value::Effect(3, [0; 3]);
        let mut changes = vec![];
        let mut frame = |focus: bool, event: Option<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: event.into_iter().collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(540., 280.))),
                    ..Default::default()
                },
                |ui| {
                    if focus {
                        ui.memory_mut(|m| m.request_focus(ui.id().with("solid-hex").with("input")));
                    }
                    let old = value;
                    super::super::zone(ui, 0xa7, 0x10f, &mut value);
                    if crate::ui::hardware::finished_edit(
                        ui,
                        ui.id().with("zone"),
                        Some(old),
                        Some(value),
                    ) {
                        changes.push(value);
                    }
                },
            );
        };
        let key = |key, pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(false, None);
        for (rgb, end) in [("#ff0000", Key::Escape), ("0210Fe", Key::Enter)] {
            frame(true, None);
            frame(false, Some(Event::Paste(rgb.into())));
            frame(false, None);
            frame(false, Some(key(end, true)));
            frame(false, Some(key(end, false)));
        }
        frame(false, None);
        assert_eq!(changes, [Value::Effect(1, [2, 16, 254])]);
        assert_eq!(value, changes[0]);
    }

    #[test]
    fn static_hex_only_changes_color_on_explicit_commit() {
        let ctx = Context::default();
        let mut value = Value::Effect(1, [0; 3]);
        let mut changes = vec![];
        let mut frame = |focus: bool, event: Option<Event>| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events: event.into_iter().collect(),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(540., 280.))),
                    ..Default::default()
                },
                |ui| {
                    if focus {
                        ui.memory_mut(|m| m.request_focus(ui.id().with("solid-hex").with("input")));
                    }
                    let old = value;
                    super::super::zone(ui, 0xa7, 0x10f, &mut value);
                    if crate::ui::hardware::finished_edit(
                        ui,
                        ui.id().with("zone"),
                        Some(old),
                        Some(value),
                    ) {
                        changes.push(value);
                    }
                },
            );
            (value, changes.len())
        };
        let key = |key, pressed, modifiers| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        };
        frame(false, None);
        for (rgb, end) in [("#ff0000", Key::Escape), ("0210Fe", Key::Enter)] {
            frame(true, None);
            // The field displays the current #RRGGBB. Replace it as a user would.
            frame(false, Some(key(Key::A, true, Modifiers::COMMAND)));
            frame(false, Some(key(Key::A, false, Modifiers::COMMAND)));
            let unchanged = (Value::Effect(1, [0; 3]), 0);
            assert_eq!(frame(false, Some(Event::Paste(rgb.into()))), unchanged);
            assert_eq!(frame(false, None), unchanged);
            let result = frame(false, Some(key(end, true, Modifiers::NONE)));
            if end == Key::Enter {
                assert_eq!(result, (Value::Effect(1, [2, 16, 254]), 1));
            } else {
                assert_eq!(result, unchanged);
            }
            frame(false, Some(key(end, false, Modifiers::NONE)));
        }
        frame(false, None);
        assert_eq!(changes, [Value::Effect(1, [2, 16, 254])]);
        assert_eq!(value, changes[0]);
    }
}
