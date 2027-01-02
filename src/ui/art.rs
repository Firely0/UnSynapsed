//! Embedded device artwork and native interface symbols.
use super::*;
use std::collections::HashMap;
mod device_symbols;

const LOGO: &[u8] = include_bytes!("../../assets/sidewinder.png");

// Alternate hardware views stay embedded. Only upload the layers the UI uses.
const DEVICE_LAYERS: &[&str] = &[
    "v2",
    "dock",
    "v3",
    "thumb0",
    "thumb1",
    "thumb2",
    "thumb3",
    "v2-shell",
    "v2-shadow",
    "v2-plate2",
    "v2-plate6",
    "v2-plate12",
];

// The order matches the dashboard row and the two control rows in interface.svg.
const MODULES: &[&str] = &["wifi", "profiles", "games", "macro", "studio"];
const SYMBOLS: &[&str] = &[
    "delay",
    "keys",
    "buttons",
    "insert-macro",
    "scroll",
    "cursor",
    "media",
    "text",
    "loop",
    "gear",
    "mouse",
    "usb",
    "refresh",
    "grid",
    "layers",
    "memory",
    "help",
    "book",
    "pair",
    "undo",
    "redo",
    "down",
    "up",
];

fn png(bytes: &[u8]) -> image::RgbaImage {
    image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .expect("bundled interface PNG")
        .into_rgba8()
}

pub fn icon() -> IconData {
    let image = png(LOGO);
    IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

fn texture(bytes: &[u8]) -> ColorImage {
    let image = png(bytes);
    ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], &image)
}

#[derive(Default, Clone)]
pub(super) struct Artwork(HashMap<String, TextureHandle>);
impl Artwork {
    pub fn load(ctx: &Context) -> Self {
        let mut art = Self::parse(ctx, include_bytes!("../../assets/devices/UnSynapsed.skin"))
            .expect("bundled device artwork");
        art.install_interface(ctx);
        art
    }

    fn install_interface(&mut self, ctx: &Context) {
        // The same mark can be 21 points in the header and 101 on the
        // dashboard. Filter at the displayed scale to preserve thin strokes.
        let options = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));
        let mut put = |key: &str, image| {
            self.0
                .insert(key.to_owned(), ctx.load_texture(key, image, options));
        };
        put("home", texture(LOGO));
        for language in Language::ALL {
            put(language.code(), texture(language.flag()));
        }
        // Separate textures keep neighboring icons from bleeding into one another.
        let sheet = texture(include_bytes!("../../assets/interface.png"));
        for (i, &key) in MODULES.iter().enumerate() {
            put(key, sheet.region_by_pixels([192 * i, 0], [192; 2]));
        }
        for (i, &key) in SYMBOLS.iter().enumerate() {
            put(
                key,
                sheet.region_by_pixels([64 * (i % 12), 192 + 64 * (i / 12)], [64; 2]),
            );
        }
    }

    fn parse(ctx: &Context, bytes: &[u8]) -> Option<Self> {
        if snap::raw::decompress_len(bytes).ok()? > 8_388_608 {
            return None;
        }
        let raw = snap::raw::Decoder::new().decompress_vec(bytes).ok()?;
        let mut d = raw.as_slice();
        let mut icons = HashMap::new();
        while let Some((&n, rest)) = d.split_first() {
            let (name, tail) = rest.split_at_checked(n as usize)?;
            let name = std::str::from_utf8(name).ok()?;
            let [a, b, c, e, ..] = *tail else { return None };
            let (w, h) = (
                u16::from_le_bytes([a, b]) as usize,
                u16::from_le_bytes([c, e]) as usize,
            );
            if !(1..=512).contains(&w) || !(1..=512).contains(&h) {
                return None;
            }
            let (rgba, rest) = tail[4..].split_at_checked(w * h * 4)?;
            if DEVICE_LAYERS.contains(&name) {
                if icons.contains_key(name) {
                    return None;
                }
                let image = ColorImage::from_rgba_unmultiplied([w, h], rgba);
                icons.insert(
                    name.to_owned(),
                    ctx.load_texture(name, image, TextureOptions::LINEAR),
                );
            }
            d = rest;
        }
        (icons.len() == DEVICE_LAYERS.len()).then_some(Self(icons))
    }
    pub fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }
    pub(super) fn paint_icon(&self, painter: &Painter, key: &str, r: Rect, tint: Color32) -> bool {
        if let Some(t) = self.0.get(key) {
            painter.image(
                t.id(),
                r,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                tint,
            );
            return true;
        }
        false
    }
    pub fn draw(&self, ui: &Ui, key: &str, r: Rect) {
        let painted = self.paint_icon(ui.painter(), key, r, Color32::WHITE);
        debug_assert!(painted, "missing bundled artwork for {key}");
    }

    pub fn symbol(&self, ui: &Ui, key: &str, c: Pos2, size: f32) {
        self.draw(ui, key, Rect::from_center_size(c, Vec2::splat(size)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_logo_matches_the_largest_windows_icon() {
        let ico = include_bytes!("../../assets/sidewinder.ico");
        let logo = icon();
        assert_eq!((logo.width, logo.height), (256, 256));
        assert!(ico.windows(LOGO.len()).any(|bytes| bytes == LOGO));
    }

    #[test]
    fn embedded_device_layers_and_interface_symbols_have_unique_keys() {
        let ctx = Context::default();
        let art = Artwork::load(&ctx);
        let expected = DEVICE_LAYERS
            .iter()
            .chain(MODULES)
            .chain(SYMBOLS)
            .copied()
            .chain(Language::ALL.iter().map(|language| language.code()));
        assert_eq!(art.0.len(), 1 + expected.clone().count());
        assert!(art.has("home"));
        for key in expected {
            assert!(art.has(key), "Missing artwork for {key}");
        }
    }
}
