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
            2 => "For Gamers. By Gamers.",
            3 if pid == oled::RECEIVER => "OLED Control Hub",
            3 => "Keyboard",
            6 => "CPU   ·   Memory",
            _ => "—",
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional((rect.width() / 12.0).clamp(9., 16.)),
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
        3 if pid != oled::RECEIVER => "Keyboard Info".into(),
        5 => "Audio Meter".into(),
        _ => oled::Setting::Active.describe(n),
    }
}
fn cell_width(ui: &Ui, ideal: f32, max: usize) -> f32 {
    let w = ui.available_width();
    let columns = ((w + 9.) / (ideal + 9.)).floor().clamp(1., max as f32);
    ((w + 9.) / columns - 9.).min(240.).floor()
}
impl Editor {
    pub(in crate::ui) fn select(&mut self, ui: &mut Ui, pid: u16, current: &mut u8) {
        self.device(pid);
        let mut enabled = *current != 7;
        let last_id = Id::new(("oled-last-enabled", pid));
        if enabled {
            ui.data_mut(|d| d.insert_temp(last_id, *current));
        }
        if ui.checkbox(&mut enabled, "Home screen enabled").changed() {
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
            "Customize the Home screen display that appears after a period of inactivity.",
        );
        let w = cell_width(ui, 161., 4);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 9.);
            for n in [0, 1, 4, 2, 5, 6, 3] {
                let kind = artwork(n);
                let edit = kind.is_some() || matches!(n, 5 | 6);
                let selected = *current == n;
                let height = w * HEIGHT as f32 / WIDTH as f32;
                let (rect, _) = ui.allocate_exact_size(vec2(w, height + 20.), Sense::hover());
                let art = Rect::from_min_max(rect.min + vec2(0., 20.), rect.max);
                preview(ui, pid, art, n, kind);
                ui.painter().text(
                    rect.min + vec2(0., 8.),
                    Align2::LEFT_CENTER,
                    label(pid, n).to_uppercase(),
                    FontId::proportional(13.),
                    if selected { GREEN } else { INK },
                );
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
                let actions = if edit {
                    vec![(true, center.x - w * 0.25), (false, center.x + w * 0.25)]
                } else {
                    vec![(false, center.x)]
                };
                for (is_edit, x) in actions {
                    let id = ui
                        .id()
                        .with((if is_edit { "oled-edit" } else { "oled-apply" }, n));
                    let hit = Rect::from_center_size(pos2(x, center.y), vec2(64., height.min(46.)));
                    let r = ui.interact(hit, id, Sense::click());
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
                        ui.painter().text(
                            pos2(x, center.y + 13.),
                            Align2::CENTER_CENTER,
                            if is_edit {
                                "EDIT"
                            } else if selected {
                                "ACTIVE"
                            } else {
                                "APPLY"
                            },
                            FontId::proportional(11.),
                            color,
                        );
                    }
                    if r.clicked() {
                        if is_edit {
                            self.editing = Some(n);
                            self.index = 0;
                            if let Some(k) = kind {
                                self.kind = k;
                            }
                            self.reset_art();
                            self.jump = true;
                        } else {
                            *current = n;
                        }
                    }
                }
            }
        });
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
                        .hint_text("Search emotes")
                        .desired_width(210.),
                );
                if !self.search.is_empty() && small(ui, "Clear").clicked() {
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
                    caption(ui, "No matching emotes.");
                }
            });
        if let Some(preset) = chosen {
            self.files.close();
            self.preset = Some(preset.name);
            self.load(move |pid, k| preset.load(pid, k));
        }
    }
}
