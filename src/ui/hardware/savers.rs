//! Local previews of the three built-in OLED screen savers. These GIFs
//! are for the picker only. The display receives a two-byte selection.
use super::*;
use image::{AnimationDecoder, codecs::gif::GifDecoder};
use std::{
    io::Cursor,
    sync::{Arc, OnceLock},
};

type Frames = Vec<(u64, Vec<u8>)>;

#[derive(Clone)]
struct Movie {
    frames: Arc<OnceLock<Frames>>,
    current: usize,
    texture: TextureHandle,
}

fn decode(id: u8) -> Option<Frames> {
    let mut frames = Vec::new();
    let mut end = 0;
    for f in GifDecoder::new(Cursor::new(asset(id)?))
        .ok()?
        .into_frames()
        .take(300)
    {
        let f = f.ok()?;
        if f.buffer().dimensions() != (256, 64) {
            return None;
        }
        let (a, b) = f.delay().numer_denom_ms();
        end += u64::from((a / b).max(20));
        let data = f
            .buffer()
            .pixels()
            .map(|p| ((u16::from(p[0]) * u16::from(p[3])) / 255) as u8)
            .collect::<Vec<_>>();
        frames.push((end, data));
    }

    (!frames.is_empty()).then_some(frames)
}

fn asset(id: u8) -> Option<&'static [u8]> {
    let bytes: &[u8] = match id {
        1 => include_bytes!("../../../assets/devices/oled/saver-1.gif"),
        2 => include_bytes!("../../../assets/devices/oled/saver-2.gif"),
        3 => include_bytes!("../../../assets/devices/oled/saver-3.gif"),
        _ => return None,
    };

    Some(bytes)
}

impl Movie {
    fn new(ctx: &Context, id: u8) -> Option<Self> {
        // Decode only the poster on the UI thread. Building the full loop in
        // the picker would stall a frame when all three first scroll into view.
        let poster = GifDecoder::new(Cursor::new(asset(id)?))
            .ok()?
            .into_frames()
            .next()?
            .ok()?
            .into_buffer();
        let texture = ctx.load_texture(
            format!("screen-saver-{id}"),
            ColorImage::from_rgba_unmultiplied([256, 64], &poster),
            TextureOptions::LINEAR,
        );
        let frames = Arc::new(OnceLock::new());
        let dst = Arc::downgrade(&frames);
        let repaint = ctx.clone();
        let _ = std::thread::Builder::new()
            .name(format!("oled-saver-{id}"))
            .spawn(move || {
                if let Some(data) = decode(id)
                    && let Some(cache) = dst.upgrade()
                {
                    let _ = cache.set(data);
                    repaint.request_repaint();
                }
            });
        Some(Self {
            frames,
            current: 0,
            texture,
        })
    }
    fn draw(&mut self, ui: &Ui, rect: Rect) {
        if let Some(frames) = self.frames.get() {
            let duration = frames.last().unwrap().0;
            let now = (ui.input(|i| i.time) * 1000.) as u64 % duration;
            let index = frames.partition_point(|(t, _)| *t <= now);
            let (until, ref data) = frames[index];
            if index != self.current {
                self.current = index;
                self.texture.set(
                    ColorImage::from_gray([256, 64], data),
                    TextureOptions::LINEAR,
                );
            }

            ui.ctx()
                .request_repaint_after(Duration::from_millis(until - now));
        }
        ui.painter().image(
            self.texture.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
    }
}
pub(super) fn picker(ui: &mut Ui, value: &mut u8) {
    caption(
        ui,
        "Set the screensaver that appears after the OLED display dims.",
    );
    let w = ((ui.available_width() - 10.) / 2.).clamp(110., 260.);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        for id in 0..4u8 {
            let label = if id == 0 {
                "(No screensaver)".to_owned()
            } else {
                crate::catalog::oled::Setting::Saver.describe(id)
            };
            let response = ui
                .add_sized(
                    [w, w * 0.25 + 8.],
                    Button::new("")
                        .fill(Color32::BLACK)
                        .stroke(Stroke::new(1., if *value == id { GREEN } else { EDGE })),
                )
                .on_hover_text(&label);
            if response.clicked() {
                *value = id;
            }
            if !ui.is_rect_visible(response.rect) {
                continue;
            }
            let key = Id::new(("oled-saver", id));
            let cached = ui.ctx().data_mut(|d| d.get_temp::<Movie>(key));
            if let Some(mut movie) = cached.or_else(|| Movie::new(ui.ctx(), id)) {
                movie.draw(ui, response.rect.shrink(5.));
                ui.ctx().data_mut(|d| d.insert_temp(key, movie));
            } else {
                ui.painter().text(
                    response.rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(14.),
                    Color32::LIGHT_GRAY,
                );
            }
        }
    });
}
#[test]
fn built_in_savers_all_have_playable_previews() {
    for id in 1..=3 {
        let frames = decode(id).unwrap();
        assert_eq!(frames.len(), if id == 1 { 270 } else { 300 });
        assert!(
            frames
                .iter()
                .filter(|(_, p)| p.iter().any(|&v| v > 128))
                .count()
                > 100
        );
    }
}
