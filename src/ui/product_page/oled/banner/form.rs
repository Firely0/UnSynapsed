use super::*;
use oled::Banner;

const ART: &[u8] = include_bytes!("../../../../../assets/devices/oled/banners.art");
fn strip(index: u8) -> Option<ColorImage> {
    if index >= 8 {
        return None;
    }
    let mut data = ART;
    for n in 0..=index {
        let len = u16::from_le_bytes(data.get(..2)?.try_into().ok()?) as usize;
        let source = data.get(2..2 + len)?;
        data = data.get(2 + len..)?;
        if n == index {
            let image = image::load_from_memory_with_format(source, image::ImageFormat::Png)
                .ok()?
                .into_luma8();
            if image.dimensions() != (WIDTH as u32, 20) {
                return None;
            }
            return Some(ColorImage::from_gray([WIDTH, 20], image.as_raw()));
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Format {
    pub(in crate::ui::product_page::oled) layout: Banner,
    style: Style,
    size: u8,
    font: Option<usize>,
}
impl Default for Format {
    fn default() -> Self {
        Self {
            size: 20,
            layout: Banner::default(),
            style: Style::default(),
            font: None,
        }
    }
}
impl Format {
    fn render(self, ui: &Ui, pid: u16, text: &str) -> Result<Picture> {
        ensure!(!text.trim().is_empty(), "Enter a message first.");
        let render = |u: &Ui| {
            draw_text(
                u,
                pid,
                text,
                self.size.into(),
                self.layout.rows(),
                false,
                Style {
                    vertical: self.layout.direction >= 2,
                    ..self.style
                },
            )
        };
        let picture = if let Some(id) = self.font {
            let ctx = Context::default();
            ctx.set_fonts(fonts::definitions(id)?);
            let mut output = None;
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |u| output = Some(render(u)));
            output.ok_or_else(|| anyhow::anyhow!("Cannot draw this font"))??
        } else {
            render(ui)?
        };
        ensure!(
            self.layout.valid(picture.width, picture.height),
            "Banner dimensions do not fit this layout."
        );
        Ok(picture)
    }
}
#[derive(Default)]
pub(in crate::ui::product_page::oled) struct Panel {
    settings: Format,
    text: String,
    search: String,
    images: Vec<TextureHandle>,
}
impl Panel {
    pub(in crate::ui::product_page::oled) fn layout(&self) -> Banner {
        self.settings.layout
    }
    fn options(&mut self, ui: &mut Ui) -> bool {
        let before = self.settings;
        let mut edited = false;
        ui.horizontal_wrapped(|ui| {
            let mut enabled = self.settings.layout.image.is_some();
            if field_switch(ui, &mut enabled, tr("Banner image")).changed() {
                self.settings.layout.image = enabled.then_some(0);
            }
            if enabled {
                radio_value(ui, &mut self.settings.layout.bottom, false, tr("Top"));
                radio_value(ui, &mut self.settings.layout.bottom, true, tr("Bottom"));
            }
            if command(ui, tr("Reset to default")).clicked() {
                self.settings = Format::default();
                self.text.clear();
                edited = true;
            }
        });
        if let Some(selected) = self.settings.layout.image.as_mut() {
            if self.images.is_empty() {
                self.images = (0..8)
                    .filter_map(|i| {
                        Some(ui.ctx().load_texture(
                            format!("oled-border-{i}"),
                            strip(i)?,
                            TextureOptions::NEAREST,
                        ))
                    })
                    .collect();
            }
            ui.horizontal_wrapped(|ui| {
                for (i, tex) in self.images.iter().enumerate() {
                    let w = ui.max_rect().width().clamp(24., 182.);
                    let (rect, r) = ui.allocate_exact_size(vec2(w, 30.), Sense::click());
                    let color = if i == usize::from(*selected) {
                        GREEN
                    } else if r.hovered() {
                        INK
                    } else {
                        EDGE
                    };
                    ui.painter().rect(
                        rect,
                        3,
                        Color32::BLACK,
                        Stroke::new(1., color),
                        StrokeKind::Inside,
                    );
                    let size = vec2(w - 12., (w - 12.) * 20. / WIDTH as f32);
                    ui.painter().image(
                        tex.id(),
                        Rect::from_center_size(rect.center(), size),
                        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                        Color32::WHITE,
                    );
                    if r.on_hover_text(trf!("Image {0}", i + 1)).clicked() {
                        *selected = i as u8;
                    }
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            let w = ui.available_width().min(420.);
            let text = TextEdit::singleline(&mut self.text)
                .char_limit(512)
                .desired_width(w)
                .hint_text(tr("Banner text"));
            edited |= ui.add(text).changed();
            caption(ui, trf!("{0} characters", self.text.chars().count()));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Font"));
            let f = &mut self.settings;
            let current = fonts::installed(false)
                .and_then(|list| f.font.and_then(|i| list.get(i)))
                .map_or(tr("Default"), |face| face.name.as_str());
            ComboBox::from_id_salt("oled-font")
                .width(175.)
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.set_min_width(202.);
                    ui.add(
                        TextEdit::singleline(&mut self.search)
                            .hint_text(tr("Find a font"))
                            .desired_width(188.),
                    );
                    ui.selectable_value(&mut f.font, None, tr("Default"));
                    if let Some(list) = fonts::installed(true) {
                        let query = self.search.trim().to_lowercase();
                        for (index, face) in list.iter().enumerate() {
                            if query.is_empty() || face.name.to_lowercase().contains(&query) {
                                ui.selectable_value(&mut f.font, Some(index), &face.name);
                            }
                        }
                    } else {
                        ui.spinner();
                        ui.label(tr("Reading installed fonts…"));
                    }
                });
            ui.add(DragValue::new(&mut f.size).range(8..=50).suffix(" px"));
            ui.toggle_value(&mut f.style.bold, RichText::new(tr("Bold")).strong());
            ui.toggle_value(&mut f.style.italic, RichText::new(tr("Italic")).italics());
            ui.toggle_value(
                &mut f.style.underline,
                RichText::new(tr("Underline")).underline(),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Scroll"));
            for (i, d) in [tr("Left"), tr("Right"), tr("Up"), tr("Down")]
                .into_iter()
                .enumerate()
            {
                ui.selectable_value(&mut self.settings.layout.direction, i as u8, d);
            }
        });
        before != self.settings || edited
    }
    pub(in crate::ui::product_page::oled) fn show(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        preview: &mut Option<Preview>,
        message: &mut String,
    ) {
        let changed = self.options(ui);
        if changed {
            *preview = None;
            message.clear();
        }
        if command(ui, tr("Preview text")).clicked() || (changed && !self.text.trim().is_empty()) {
            match self.settings.render(ui, pid, &self.text) {
                Ok(art) => {
                    message.clear();
                    *preview = Some(Preview::new(art));
                }
                Err(e) => *message = e.to_string(),
            }
        }
    }
    pub(in crate::ui::product_page::oled) fn show_preview(&self, ui: &mut Ui, p: &mut Preview) {
        let b = self.layout();
        if !b.valid(p.art.width, p.art.height) {
            caption(
                ui,
                tr("Choose a matching image size or render the text again."),
            );
            return;
        }
        if p.texture.is_none() {
            let pixels = ColorImage::from_gray_iter([p.art.width, p.art.height], p.art.frame(0));
            p.texture = Some((
                0,
                ui.ctx()
                    .load_texture("banner-preview", pixels, TextureOptions::NEAREST),
            ));
        }
        let width = ui.available_width().min(2. * WIDTH as f32);
        let scale = width / WIDTH as f32;
        let (r, _) = ui.allocate_exact_size(vec2(width, scale * HEIGHT as f32), Sense::hover());
        let mut text = r;
        let painter = ui.painter();
        painter.rect_filled(r, 0, Color32::BLACK);
        if let Some(i) = b.image.and_then(|id| self.images.get(usize::from(id))) {
            let mut band = r;
            if b.bottom {
                band.min.y = r.bottom() - 20. * scale;
                text.max.y = band.top();
            } else {
                band.max.y = r.top() + 20. * scale;
                text.min.y = band.bottom();
            }
            painter.image(
                i.id(),
                band,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        let view = vec2(
            WIDTH as f32 / p.art.width as f32,
            b.rows() as f32 / p.art.height as f32,
        );
        let max = vec2(1., 1.) - view;
        let seconds = p
            .paused
            .map_or_else(|| p.start.elapsed().as_secs_f32(), |ms| ms as f32 / 1000.);
        let period = 3.4
            + 0.028
                * (if b.direction < 2 {
                    p.art.width
                } else {
                    p.art.height
                }) as f32;
        let t = ((seconds % period - 1.) / (period - 2.)).clamp(0., 1.);
        let start = max * if b.direction % 2 == 1 { 1. - t } else { t };
        if let Some((_, tex)) = &p.texture {
            painter.image(
                tex.id(),
                text,
                Rect::from_min_size(start.to_pos2(), view),
                Color32::WHITE,
            );
        }
        if max.length_sq() > 0. {
            if command(
                ui,
                if p.paused.is_some() {
                    tr("Play banner")
                } else {
                    tr("Pause banner")
                },
            )
            .clicked()
            {
                if let Some(ms) = p.paused.take() {
                    p.start = Instant::now()
                        .checked_sub(Duration::from_millis(ms as u64))
                        .unwrap_or_else(Instant::now);
                } else {
                    p.paused = Some(((seconds % period) * 1000.) as usize);
                }
            }
            if p.paused.is_none() {
                ui.ctx().request_repaint_after(Duration::from_millis(40));
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_eight_borders_parse() {
        for i in 0..8 {
            assert_eq!(strip(i).unwrap().size, [232, 20]);
        }
        assert!(strip(8).is_none());
    }
    #[test]
    fn styled_text_fits_each_scroll_axis_and_image_position() {
        let ctx = Context::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            for direction in 0..4 {
                for image in [None, Some(7)] {
                    let mut form = Format::default();
                    form.layout.direction = direction;
                    form.layout.image = image;
                    form.style = Style {
                        bold: true,
                        italic: true,
                        underline: true,
                        vertical: false,
                    };
                    let art = form
                        .render(ui, 691, "A short test of the scrolling display")
                        .unwrap();
                    assert!(form.layout.valid(art.width, art.height));
                    assert!(art.frame(0).any(|v| v > 160));
                }
            }
        });
    }
}
