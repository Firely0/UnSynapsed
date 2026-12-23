//! One selector for all device editors. Anchor the arrow to the utility
//! buttons so opening the list moves only the flag and the left border.
use super::*;

const CLOSED: f32 = 58.;
const HEIGHT: f32 = 27.;
const ROW: f32 = 29.;
const FLAG: f32 = 19.;
const INSET: f32 = 4.;

fn bounds(right: Pos2, width: f32) -> Rect {
    Rect::from_min_size(right - vec2(width, HEIGHT * 0.5), vec2(width, HEIGHT))
}

fn flag(ui: &Ui, art: &art::Artwork, lang: Language, center: Pos2) {
    art.paint_icon(
        ui.painter(),
        lang.code(),
        Rect::from_center_size(center, Vec2::splat(FLAG)),
        Color32::WHITE,
    );
    ui.painter()
        .circle_stroke(center, FLAG / 2., Stroke::new(0.6, EDGE));
}

fn label(ui: &Ui, art: &art::Artwork, lang: Language, left: Pos2, ink: Color32) {
    let center = left + vec2(18., 0.);
    flag(ui, art, lang, center);
    text(
        ui,
        center + vec2(18., 0.),
        Align2::LEFT_CENTER,
        lang.name(),
        14.,
        ink,
    );
}

impl App {
    pub(in crate::ui) fn language_menu(&mut self, ui: &mut Ui, right: Pos2) -> Rect {
        let id = ui.id().with("language-menu");
        let current = Language::current();
        let was_open = Popup::is_id_open(ui.ctx(), id);
        let expanded = |ui: &Ui| {
            let longest = Language::ALL
                .iter()
                .map(|lang| {
                    ui.painter()
                        .layout_no_wrap(lang.name().into(), FontId::proportional(14.), INK)
                        .size()
                        .x
                })
                .fold(0., f32::max);
            longest.ceil() + 76.
        };
        let width = if was_open { expanded(ui) } else { CLOSED };
        let button = hit(ui, bounds(right, width), "language-button");
        button.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::ComboBox,
                ui.is_enabled(),
                format!("{} · {}", tr("Language"), current.name()),
            )
        });
        if button.clicked() {
            Popup::toggle_id(ui.ctx(), id);
        }
        let open = Popup::is_id_open(ui.ctx(), id);
        let width = if open && !was_open {
            expanded(ui)
        } else if open {
            width
        } else {
            CLOSED
        };
        let r = bounds(right, width);
        let highlight = open || button.hovered() || button.has_focus();
        let ink = if highlight { GREEN } else { INK };
        ui.painter()
            .rect_filled(r, 2, if open { SELECTED } else { BG });
        border(ui, r, 2, if highlight { GREEN } else { EDGE });
        if open {
            label(ui, &self.artwork, current, r.left_center(), ink);
        } else {
            flag(ui, &self.artwork, current, r.left_center() + vec2(18., 0.));
            button.on_hover_text(format!("{} · {}", tr("Change language"), current.name()));
        }
        let center = r.right_center() - vec2(14., 0.);
        let dy = if open { -2. } else { 2. };
        ui.painter().add(Shape::line(
            vec![
                center + vec2(-4.5, -dy),
                center + vec2(0., dy),
                center + vec2(4.5, -dy),
            ],
            Stroke::new(1.6, ink),
        ));
        if open {
            let height = (ui.ctx().content_rect().bottom() - r.bottom() - 20.)
                .clamp(ROW, ROW * Language::ALL.len() as f32);
            Popup::new(id, ui.ctx().clone(), r, ui.layer_id())
                .open_memory(None)
                .align(RectAlign::BOTTOM_END)
                .align_alternatives(&[])
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .gap(3.)
                .width(width)
                .frame(
                    Frame::popup(ui.style())
                        .fill(PANEL)
                        .inner_margin(INSET as i8),
                )
                .show(|ui| {
                    ui.set_width(width - 2. * (INSET + 1.));
                    ui.set_height(height);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    ScrollArea::vertical()
                        .max_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for &lang in Language::ALL {
                                let (row, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), ROW),
                                    Sense::click(),
                                );
                                let response = response.on_hover_cursor(CursorIcon::PointingHand);
                                let selected = lang == current;
                                let active = response.hovered() || response.has_focus();
                                response.widget_info(|| {
                                    WidgetInfo::selected(
                                        WidgetType::SelectableLabel,
                                        ui.is_enabled(),
                                        selected,
                                        lang.name(),
                                    )
                                });
                                if selected || active {
                                    ui.painter().rect_filled(
                                        row,
                                        2,
                                        if selected { SELECTED } else { BG },
                                    );
                                }
                                let left = pos2(r.left(), row.center().y);
                                label(
                                    ui,
                                    &self.artwork,
                                    lang,
                                    left,
                                    if selected || active { GREEN } else { INK },
                                );
                                if response.clicked() {
                                    if !selected {
                                        self.devices.language_request = Some(lang);
                                    }
                                    ui.close();
                                }
                            }
                        });
                });
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(pos: Pos2) -> Vec<Event> {
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), press(true), press(false)]
    }

    #[test]
    fn language_picker_expands_left_and_selects_a_native_name() {
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let right = pos2(1135., 60.);
        let mut frame = |events| {
            let mut button = Rect::NOTHING;
            let out = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 740.)),
                    events,
                    ..Default::default()
                },
                |ui| button = app.language_menu(ui, right),
            );
            let labels = out
                .shapes
                .iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = &s.shape {
                        assert!(
                            s.clip_rect
                                .expand(1.)
                                .contains_rect(t.visual_bounding_rect()),
                            "{} at {:?} clipped to {:?}",
                            t.galley.text(),
                            t.visual_bounding_rect(),
                            s.clip_rect
                        );
                        Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            (button, labels)
        };
        let (closed, first) = frame(vec![]);
        assert_eq!(closed.width(), CLOSED);
        assert!(first.is_empty());
        let (opened, _) = frame(click(closed.center()));
        assert!(opened.left() < closed.left());
        assert_eq!(opened.right(), closed.right());
        let (_, labels) = frame(vec![]);
        for lang in Language::ALL {
            assert!(
                labels.iter().any(|(name, r)| name == lang.name()
                    && r.top() > closed.bottom()
                    && r.right() < right.x),
                "missing {}",
                lang.name()
            );
        }
        let current = Language::current().name();
        let positions: Vec<_> = labels
            .iter()
            .filter(|(name, _)| name == current)
            .map(|(_, bounds)| bounds.left())
            .collect();
        assert_eq!(positions.len(), 2);
        assert!((positions[0] - positions[1]).abs() < 1.);
        let thai = labels.iter().find(|(name, _)| name == "ภาษาไทย").unwrap().1;
        frame(click(thai.center()));
        assert_eq!(frame(vec![]).0, closed);
        assert_eq!(app.devices.language_request, Some(Language::Thai));
    }
}
