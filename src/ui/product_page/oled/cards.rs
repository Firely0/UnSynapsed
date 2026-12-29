//! A tile selects an already stored display mode. Editing the contents
//! of that mode is a separate gesture, even when the tile is active.
use super::*;
use crate::catalog::oled::Preset;

fn poster(ui: &Ui, pid: u16, kind: Kind, art: Preset, rect: Rect) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let id = Id::new(("oled-cover", pid, kind.active(), art.name));
    let img = ui
        .data_mut(|d| d.get_temp::<TextureHandle>(id))
        .or_else(|| {
            let pic = art.cover().ok()?;
            let size = [pic.width() as usize, pic.height() as usize];
            let gray = pic.pixels().map(|p| {
                let [r, g, b, a] = p.0;
                (((u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b)) * u32::from(a)) / 2550) as u8
            });
            let handle = ui.ctx().load_texture(
                art.name,
                ColorImage::from_gray_iter(size, gray),
                TextureOptions::LINEAR,
            );
            ui.data_mut(|d| d.insert_temp(id, handle.clone()));
            Some(handle)
        });
    if let Some(tex) = img {
        ui.painter().image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    }
}
fn cover(pid: u16, k: Kind) -> Option<Preset> {
    let mut choices = Preset::list(pid, k);
    match k {
        Kind::Emote => choices.find(|e| e.name == "Face Tongue Animated"),
        _ => choices.next(),
    }
}

fn preview(ui: &Ui, pid: u16, rect: Rect, n: u8, kind: Option<Kind>) {
    ui.painter().rect_filled(rect, 2, Color32::BLACK);
    if let Some(k) = kind
        && let Some(preset) = cover(pid, k)
    {
        poster(ui, pid, k, preset, rect);
    } else if n == 5 {
        let step = rect.width() / 25.;
        for j in 1..24 {
            let fraction = 0.5 + 0.32 * (j as f32 * 1.7).sin() + 0.14 * (j as f32 * 0.55).cos();
            let x = rect.left() + j as f32 * step;
            let bottom = rect.bottom() - 4.;
            ui.painter().vline(
                x,
                (bottom - (rect.height() - 8.) * fraction)..=bottom,
                Stroke::new(step * 0.6, Color32::LIGHT_GRAY),
            );
        }
    } else {
        let text = match n {
            2 => tr("For Gamers. By Gamers."),
            3 if pid == oled::RECEIVER => tr("OLED Control Hub"),
            3 => tr("Keyboard"),
            6 => tr("CPU   ·   Memory"),
            _ => "—",
        };
        fit_label(
            ui,
            rect,
            Align::Center,
            text,
            (rect.width() / 12.0).clamp(9., 16.),
            Color32::LIGHT_GRAY,
        );
    }
}
fn artwork(n: u8) -> Option<Kind> {
    [Kind::Animation, Kind::Image, Kind::Emote, Kind::Banner]
        .into_iter()
        .find(|k| k.active() == n)
}
fn label(pid: u16, n: u8) -> String {
    match n {
        3 if pid != oled::RECEIVER => tr("Keyboard Info").into(),
        5 => tr("Audio Meter").into(),
        _ => notice(oled::Setting::Active.describe(n)),
    }
}
fn cell_width(ui: &Ui, ideal: f32, max: usize) -> f32 {
    let w = ui.available_width();
    let columns = ((w + 9.) / (ideal + 9.)).floor().clamp(1., max as f32);
    ((w + 9.) / columns - 9.).min(240.).floor()
}
impl Editor {
    fn edit_tile(&mut self, n: u8) {
        self.editing = Some(n);
        self.index = 0;
        if let Some(k) = artwork(n) {
            self.kind = k;
        }
        self.reset_art();
        self.jump = true;
    }

    pub(in crate::ui) fn select(
        &mut self,
        ui: &mut Ui,
        pid: u16,
        current: &mut u8,
        header: Option<CardHeaderSwitch>,
    ) {
        self.device(pid);
        let mut enabled = *current != 7;
        let last_id = ui.id().with(("oled-last-enabled", pid));
        if enabled {
            ui.data_mut(|d| d.insert_temp(last_id, *current));
        }
        if master_switch(ui, header, &mut enabled, tr("Home screen enabled")).changed() {
            *current = if enabled {
                ui.data(|d| d.get_temp::<u8>(last_id))
                    .filter(|n| *n < 7)
                    .unwrap_or(3)
            } else {
                7
            };
        }
        caption(
            ui,
            tr("Choose the home screen shown after a period of inactivity."),
        );
        let w = cell_width(ui, 161., 4);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 9.);
            for n in [0, 1, 4, 2, 5, 6, 3] {
                let kind = artwork(n);
                let edit = kind.is_some() || matches!(n, 5 | 6);
                let selected = *current == n;
                let height = w * HEIGHT as f32 / WIDTH as f32;
                // The caption can wrap independently of the artwork. A second
                // row must not spill onto the display or the adjacent tile.
                let ink = if selected { GREEN } else { INK };
                let title = ui.painter().layout(
                    crate::i18n::uppercase(&label(pid, n)),
                    FontId::proportional(13.),
                    ink,
                    w,
                );
                let header = (title.size().y + 4.).max(20.);
                let (rect, _) = ui.allocate_exact_size(vec2(w, height + header), Sense::hover());
                let art = Rect::from_min_max(rect.min + vec2(0., header), rect.max);
                preview(ui, pid, art, n, kind);
                ui.painter().galley(rect.min, title, ink);
                ui.painter().rect_stroke(
                    art,
                    0,
                    Stroke::new(
                        if selected { 2. } else { 1. },
                        if selected { GREEN } else { EDGE },
                    ),
                    StrokeKind::Inside,
                );
                let focused = ui.memory(|m| {
                    m.has_focus(ui.id().with(("oled-edit", n)))
                        || m.has_focus(ui.id().with(("oled-apply", n)))
                });
                if ui.rect_contains_pointer(art) || focused {
                    ui.painter()
                        .rect_filled(art.shrink(2.), 0, Color32::from_black_alpha(190));
                }
                // Keep independent hit regions; hovering never opens an editor.
                let center = art.center();
                // Keep each hit region inside its own half at narrow widths.
                for is_edit in [true, false] {
                    if is_edit && !edit {
                        continue;
                    }
                    let hit = match (edit, is_edit) {
                        (true, true) => art.with_max_x(center.x),
                        (true, false) => art.with_min_x(center.x),
                        _ => art,
                    };
                    let x = hit.center().x;
                    let id = ui
                        .id()
                        .with((if is_edit { "oled-edit" } else { "oled-apply" }, n));
                    let action = if is_edit {
                        tr("Edit")
                    } else if selected {
                        tr("Active")
                    } else {
                        tr("APPLY")
                    };
                    let r = ui.interact(hit, id, Sense::click());
                    r.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), action)
                    });
                    if ui.rect_contains_pointer(art) || r.hovered() || r.has_focus() || focused {
                        let color = if r.hovered() || (!is_edit && selected) {
                            GREEN
                        } else {
                            INK
                        };
                        let p = pos2(x, center.y - 8.);
                        if is_edit {
                            ui.painter().line_segment(
                                [p + vec2(-6., 6.), p + vec2(6., -6.)],
                                Stroke::new(4., color),
                            );
                        } else {
                            ui.painter().circle_stroke(p, 9., Stroke::new(1.5, color));
                            ui.painter().line_segment(
                                [p + vec2(-4., 0.), p + vec2(-1., 3.)],
                                Stroke::new(2., color),
                            );
                            ui.painter().line_segment(
                                [p + vec2(-1., 3.), p + vec2(5., -4.)],
                                Stroke::new(2., color),
                            );
                        }
                        let label_rect = hit.shrink2(vec2(3., 1.)).with_min_y(center.y + 3.);
                        fit_label(ui, label_rect, Align::Center, action, 11., color);
                    }
                    if r.clicked() {
                        if is_edit {
                            self.edit_tile(n);
                        } else {
                            *current = n;
                        }
                    }
                }
            }
        });
        // Selecting the stored System Info page does not opt in to host
        // monitoring or replace the three slide backgrounds on the hub.
        if pid == oled::RECEIVER && *current == 6 && self.editing.is_none() {
            caption(
                ui,
                tr(
                    "To show live CPU and memory usage, preview the readings and apply System Info. Keep UnSynapsed running.",
                ),
            );
            if command(ui, tr("Edit System Info")).clicked() {
                self.edit_tile(6);
            }
        }
    }

    pub(super) fn reset_art(&mut self) {
        self.leave();
        self.preview = None;
        self.reading = None;
        self.files.close();
        self.message.clear();
        self.preset = None;
        self.search.clear();
    }
    pub(super) fn gallery(&mut self, ui: &mut Ui) {
        if self.kind == Kind::Banner {
            return;
        }
        let w = cell_width(ui, 141., 5);
        let h = (w - 10.) * HEIGHT as f32 / WIDTH as f32 + 32.;
        let pid = self.pid;
        let kind = self.kind;
        if kind == Kind::Emote {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(tr("Search emotes"))
                        .desired_width(210.),
                );
                if !self.search.is_empty() && small(ui, tr("Clear")).clicked() {
                    self.search.clear();
                }
            });
        }
        let normalize = |s: &str| s.split_whitespace().collect::<String>().to_lowercase();
        let query = normalize(&self.search);
        let mut chosen = None;
        ScrollArea::vertical()
            .id_salt(("oled-presets", pid, kind.active()))
            .min_scrolled_height(h * 2. + 11.)
            .max_height(h * 2. + 11.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut any = false;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8., 8.);
                    for art in Preset::list(pid, kind)
                        .filter(|p| query.is_empty() || normalize(p.name).contains(&query))
                    {
                        any = true;
                        let stroke = if self.preset == Some(art.name) {
                            GREEN
                        } else {
                            EDGE
                        };
                        let (tile, r) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                        let r = r.on_hover_text(art.name);
                        ui.painter().rect(
                            tile,
                            3,
                            Color32::BLACK,
                            Stroke::new(1., if r.hovered() { INK } else { stroke }),
                            StrokeKind::Inside,
                        );
                        if !ui.is_rect_visible(tile) {
                            continue;
                        }
                        let thumb =
                            Rect::from_min_size(tile.min + vec2(5., 5.), vec2(w - 10., h - 32.));
                        poster(ui, pid, kind, art, thumb);
                        let mut job = eframe::egui::text::LayoutJob::simple_singleline(
                            art.name.into(),
                            FontId::proportional(13.),
                            INK,
                        );
                        job.wrap.max_rows = 1;
                        job.wrap.max_width = w - 10.;
                        let galley = ui.painter().layout_job(job);
                        let start = pos2(
                            tile.center().x - galley.size().x.min(w - 10.) / 2.,
                            thumb.bottom() + 4.,
                        );
                        ui.painter()
                            .with_clip_rect(ui.clip_rect().intersect(tile.shrink(3.)))
                            .galley(start, galley, INK);
                        if r.clicked() {
                            chosen = Some(art);
                        }
                    }
                });
                if !any {
                    caption(ui, tr("No matching emotes."));
                }
            });
        if let Some(preset) = chosen {
            self.files.close();
            self.preset = Some(preset.name);
            self.load(move |pid, k| preset.load(pid, k));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_system_info_shows_the_setup_step_without_opening_it() {
        let ctx = Context::default();
        let previous = Language::current();
        let mut editor = Editor::default();
        let mut current = 6;
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            let hint = "To show live CPU and memory usage, preview the readings and apply System Info. Keep UnSynapsed running.";
            if language != Language::English {
                assert_ne!(tr(hint), hint);
            }
            let shown = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(240., 2000.))),
                    ..Default::default()
                },
                |ui| editor.select(ui, oled::RECEIVER, &mut current, None),
            );
            for text in [tr(hint), tr("Edit System Info")] {
                let bounds = shown
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect()),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{language:?} {text}"));
                assert!(bounds.right() <= 241., "{language:?} {bounds:?}");
            }
            assert!(editor.editing.is_none());
            assert_eq!(current, 6);
        }
        previous.activate();
    }

    #[test]
    fn display_tiles_keep_edit_and_apply_separate_in_every_language() {
        let ctx = Context::default();
        let mut editor = Editor::default();
        let mut current = 3;
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for (pid, width) in [(0x2b3, 240.), (0x2b4, 390.), (oled::RECEIVER, 520.)] {
                let mut frame = |events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1600.))),
                            ..Default::default()
                        },
                        |ui| editor.select(ui, pid, &mut current, None),
                    )
                };
                let shown = frame(vec![]);
                let tiles = shown
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Rect(r) if r.fill == Color32::BLACK && r.rect.width() > 100. => {
                            Some(r.rect)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                assert_eq!(tiles.len(), 7);
                for (i, tile) in tiles.iter().enumerate() {
                    assert!(tile.right() <= width + 1.);
                    assert!(
                        tiles
                            .iter()
                            .skip(i + 1)
                            .all(|other| !other.intersects(*tile))
                    );
                }
                let tile = tiles[0];
                let hovered = frame(vec![Event::PointerMoved(tile.center())]);
                for (action, area) in [
                    (tr("Edit"), tile.with_max_x(tile.center().x)),
                    (tr("APPLY"), tile.with_min_x(tile.center().x)),
                ] {
                    let bounds = hovered
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            Shape::Text(t) if t.galley.text() == action => {
                                Some(t.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("{language:?} {action}"));
                    assert!(
                        area.expand(1.).contains_rect(bounds),
                        "{language:?} {action} {bounds:?} {area:?}"
                    );
                }
                assert!(editor.editing.is_none());
                assert_eq!(current, 3);
            }
        }
        Language::English.activate();
    }
}
