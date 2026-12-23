//! An explicit, short-lived preview on the connected camera page only.
use super::*;
use crate::catalog::camera::preview::{self, Mode, View};

#[derive(Default)]
pub(super) struct Video {
    view: Option<View>,
    surface: Option<TextureHandle>,
    error: Option<String>,
}
impl Video {
    pub(super) fn show(&mut self, ui: &mut Ui, pid: u16) {
        let mut mode = None;
        let mut modes = vec![];
        if let Some(view) = &self.view {
            ui.ctx().request_repaint_after(Duration::from_millis(32));
            match view.snapshot() {
                Ok((list, active, img)) => {
                    modes = list;
                    mode = active;
                    if let Some(frame) = img {
                        let image = ColorImage::from_rgb(frame.size, &frame.rgb);
                        if let Some(surface) = &mut self.surface {
                            surface.set(image, TextureOptions::LINEAR);
                        } else {
                            self.surface = Some(ui.ctx().load_texture(
                                "Live preview",
                                image,
                                TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
                Err(e) => {
                    *self = Self {
                        error: Some(e.to_string()),
                        ..Self::default()
                    };
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(view) = &self.view {
                if command(ui, tr("Stop preview")).clicked() {
                    *self = Self::default();
                    return;
                }
                if let Some(current) = mode {
                    let mut choice = current;
                    ComboBox::from_id_salt("video-format")
                        .selected_text(current.label())
                        .width(294.)
                        .show_ui(ui, |ui| {
                            for &m in &modes {
                                ui.selectable_value(&mut choice, m, m.label());
                            }
                        });
                    if choice != current {
                        self.surface = None;
                        view.select(choice);
                    }
                }
            } else {
                if command(ui, tr("Enable Preview")).clicked() {
                    self.error = None;
                    match preview::start(pid) {
                        Ok(view) => self.view = Some(view),
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
                if let Some(e) = self.error.as_deref() {
                    caption(ui, notice(e));
                }
            }
        });
        if self.view.is_some() {
            let aspect = mode
                .map(|m: Mode| m.width as f32 / m.height as f32)
                .unwrap_or(16. / 9.);
            let width = ui
                .available_width()
                .min(376. * aspect)
                .min(ui.ctx().content_rect().height() * 0.4 * aspect);
            ui.vertical_centered(|ui| {
                let size = vec2(width, width / aspect);
                if let Some(surface) = &self.surface {
                    ui.image((surface.id(), size));
                } else {
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    ui.painter().rect_filled(rect, 4., Color32::BLACK);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        tr("Starting camera…"),
                        FontId::proportional(15.),
                        Color32::LIGHT_GRAY,
                    );
                }
            });
        }
        ui.add_space(8.);
    }
}
