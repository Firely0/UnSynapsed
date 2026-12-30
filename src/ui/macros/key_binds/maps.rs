//! This picker shares Customize artwork, key outlines, and lock rules. It
//! returns only a proposed selection. Saving it still belongs to Customize.
use super::*;
use crate::ui::assignment::MapPick;

#[derive(Default, Clone)]
pub(super) struct Navigation {
    pub choose: bool,
    view: Option<(Option<usize>, usize)>,
}
impl Choice {
    pub(super) fn device(&mut self, selected: Option<u16>, default_button: u8) {
        if self.catalog != selected {
            self.catalog = selected;
            self.profile = None;
            self.input = None;
            self.button = default_button;
            self.replace = false;
            self.press = None;
            self.hint = None;
            self.map = Navigation::default();
        }
        self.map.choose = false;
    }
}
impl App {
    pub(super) fn binding_devices(
        &mut self,
        ui: &mut Ui,
        draft: &mut Choice,
        products: &[&Product],
        mouse: bool,
    ) {
        let mouse_label = self.profile_caption(Target::Mouse).to_owned();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(16., 16.);
            let mut device = |pid: Option<u16>, title: &str, profile: &str| {
                let (tile, response) = ui.allocate_exact_size(vec2(290., 220.), Sense::click());
                if ui.is_rect_visible(tile) {
                    ui.painter().rect_filled(tile, 5, PANEL);
                    if response.hovered() {
                        border(ui, tile, 5, GREEN);
                    }
                    let image =
                        Rect::from_center_size(tile.center() - vec2(0., 30.), vec2(220., 128.));
                    if let Some(pid) = pid {
                        if !self.photos.draw(ui, pid, image) {
                            self.artwork.symbol(ui, "usb", image.center(), 68.);
                        }
                    } else {
                        self.artwork.draw(ui, "v3", image.shrink2(vec2(64.5, 0.)));
                    }
                    for (y, line, col) in [
                        (161., title.to_uppercase(), INK),
                        (182., profile.to_owned(), GREEN),
                    ] {
                        let caption = input_line(ui, &line, 14., tile.width() - 16., col);
                        let size = caption.size();
                        ui.painter().galley(
                            tile.center_top() + vec2(-size.x / 2., y - size.y / 2.),
                            caption,
                            col,
                        );
                    }
                }
                if response
                    .on_hover_text(format!("{title} · {profile}"))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    draft.device(pid, self.selected);
                }
            };
            if mouse {
                device(None, route(self.pid).model.name, &mouse_label);
            }
            for p in products {
                let profile = self
                    .library
                    .products
                    .get(&p.model)
                    .map_or(tr("Default"), |s| s.selected.as_str());
                device(Some(p.model), &profiles::editor_name(p.pid), profile);
            }
        });
    }

    pub(super) fn binding_map(
        &mut self,
        ui: &mut Ui,
        draft: &mut Choice,
        product: Option<&Product>,
    ) {
        let (focus, view) = if let Some(p) = product {
            let views = product_page::input_views(p);
            if views.is_empty() {
                return;
            }
            let initial = draft
                .input
                .and_then(|i| p.layout().buttons.get(i))
                .and_then(|k| views.iter().position(|v| *v == k.view))
                .unwrap_or(0);
            (draft.input, initial)
        } else {
            let model = route(self.pid).model;
            let initial = model
                .plates
                .iter()
                .position(|&(base, n)| (base..base + n).contains(&draft.button))
                .unwrap_or(model.plates.len());
            (Some(usize::from(draft.button)), initial)
        };
        let mut pick = MapPick {
            view: draft
                .map
                .view
                .filter(|(i, _)| *i == focus)
                .map_or(view, |(_, v)| v),
            focus,
            profile: draft.profile.as_deref(),
            shift: draft.shift,
        };
        let selected = if let Some(p) = product {
            self.product_map(ui, p, Some(&mut pick)).filter(|&i| {
                p.layout().buttons.get(i).is_some_and(|k| {
                    self.function_row(p, pick.profile)
                        .can_bind(p, k, pick.shift)
                })
            })
        } else {
            let (area, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 418.), Sense::hover());
            self.mouse_map(ui, area, 0., Some(&mut pick))
                .map(usize::from)
        };
        draft.map.view = Some((selected.or(focus), pick.view));
        if let Some(i) = selected {
            if product.is_some() {
                draft.input = Some(i);
            } else {
                draft.button = i as u8;
            }
            draft.press = None;
            draft.hint = None;
            ui.ctx().request_repaint();
        }
    }
}
