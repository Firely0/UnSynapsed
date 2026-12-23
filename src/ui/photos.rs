//! Bundled photos and button outlines. Borrow compressed images directly from
//! the executable, decoding only visible entries into a bounded texture cache.
use super::*;
use std::{
    collections::{BTreeMap, VecDeque},
    io::Cursor,
    sync::LazyLock,
};

// Keep artwork and interactive paths in the same coordinate system, even
// when the view is letterboxed or scaled for a different display.
pub(super) fn fit(bounds: Rect, native: Vec2) -> Rect {
    let size = native * (bounds.width() / native.x).min(bounds.height() / native.y);
    Rect::from_center_size(bounds.center(), size)
}

type Index<'a> = BTreeMap<u16, &'a [u8]>;
type Hotspots = BTreeMap<u16, BTreeMap<String, Vec<[f32; 2]>>>;
const MAX_IMAGE: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
static SURFACES: &[u8] = include_bytes!("../../assets/devices/surfaces.art");

static PRODUCTS: &[u8] = include_bytes!("../../assets/devices/products.art");
static BOARDS: &[u8] = include_bytes!("../../assets/devices/boards.art");
static TOP: &[u8] = include_bytes!("../../assets/devices/top.art");
static GUIDES: &[u8] = include_bytes!("../../assets/devices/guides.art");
static SIDES: &[u8] = include_bytes!("../../assets/devices/sides.art");
static PADDLES: LazyLock<Hotspots> = LazyLock::new(|| {
    serde_json::from_slice(include_bytes!("../../assets/devices/paddles.json"))
        .expect("embedded paddle contours")
});

static OUTLINES: LazyLock<Hotspots> = LazyLock::new(|| {
    let json: &[u8] = include_bytes!("../../assets/devices/sides.json");
    if json.len() > 512 * 1024 {
        return Hotspots::new();
    }
    serde_json::from_slice(json).unwrap_or_default()
});

fn index(bytes: &[u8]) -> Option<Index<'_>> {
    let mut rest = bytes.strip_prefix(b"ORART001")?;
    let mut entries = Index::new();
    while !rest.is_empty() {
        let (h, data) = rest.split_at_checked(6)?;
        let id = u16::from_le_bytes([h[0], h[1]]);
        let n = u32::from_le_bytes(h[2..].try_into().ok()?) as usize;
        if entries.len() >= MAX_ENTRIES || !(1..=MAX_IMAGE).contains(&n) {
            return None;
        }
        let (image, tail) = data.split_at_checked(n)?;
        if entries.insert(id, image).is_some() {
            return None;
        }
        rest = tail;
    }
    Some(entries)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Photo,
    Board,
    Surface,
}
pub(super) struct Photos {
    entries: Index<'static>,
    hotspots: Option<&'static LazyLock<Hotspots>>,
    visible: VecDeque<(u16, TextureHandle)>,
    encoding: Encoding,
}
impl Photos {
    pub fn guides() -> Self {
        Self::png(GUIDES)
    }
    pub fn products() -> Self {
        let mut photos = Self::png(PRODUCTS);
        // Both Mouse Dock generations use the original Mouse Dock Pro artwork.
        if let Some(&dock) = photos.entries.get(&crate::pairing::DOCK_PRO) {
            photos.entries.insert(crate::model::DOCK, dock);
        }
        photos
    }
    fn png(bytes: &'static [u8]) -> Self {
        Self {
            entries: index(bytes).unwrap_or_default(),
            hotspots: None,
            visible: VecDeque::new(),
            encoding: Encoding::Photo,
        }
    }

    pub fn surfaces() -> Self {
        Self {
            entries: index(SURFACES).unwrap_or_default(),
            hotspots: None,
            visible: VecDeque::new(),
            encoding: Encoding::Surface,
        }
    }
    pub fn boards() -> Self {
        Self {
            entries: index(BOARDS).unwrap_or_default(),
            hotspots: None,
            visible: VecDeque::new(),
            encoding: Encoding::Board,
        }
    }

    pub fn top() -> Self {
        Self {
            entries: index(TOP).unwrap_or_default(),
            hotspots: Some(&PADDLES),
            visible: VecDeque::new(),
            encoding: Encoding::Photo,
        }
    }

    pub fn sides() -> Self {
        Self {
            entries: index(SIDES).unwrap_or_default(),
            hotspots: Some(&OUTLINES),
            visible: VecDeque::new(),
            encoding: Encoding::Photo,
        }
    }

    fn decode(&self, ctx: &Context, id: u16) -> Option<TextureHandle> {
        let &bytes = self.entries.get(&id)?;
        let format = if self.encoding != Encoding::Photo {
            image::ImageFormat::WebP
        } else {
            image::ImageFormat::Png
        };
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        let (width, height, mb) = match self.encoding {
            Encoding::Photo => (1024, 1024, 16),
            Encoding::Surface => (1600, 1024, 32),
            Encoding::Board => (3200, 2048, 64),
        };
        limits.max_image_width = Some(width);
        limits.max_image_height = Some(height);
        limits.max_alloc = Some(mb * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().ok()?;
        let limit = ctx.input(|i| i.max_texture_side as u32);
        let limit = if self.encoding == Encoding::Surface {
            limit.min(512)
        } else {
            limit
        };
        let rgba = if image.width().max(image.height()) > limit {
            image.thumbnail(limit, limit).into_rgba8()
        } else {
            image.into_rgba8()
        };
        let size = [rgba.width() as usize, rgba.height() as usize];
        Some(ctx.load_texture(
            format!("product-{id}"),
            ColorImage::from_rgba_unmultiplied(size, &rgba),
            TextureOptions::LINEAR,
        ))
    }
    fn outline(&self, id: u16, key: &str) -> Option<&[[f32; 2]]> {
        let raw = self.hotspots?.get(&id)?.get(key)?;
        if !(3..=128).contains(&raw.len()) || !raw.iter().flatten().all(|v| (0.0..=1.0).contains(v))
        {
            return None;
        }
        Some(raw)
    }
    pub fn has_regions(&self, id: u16) -> bool {
        self.hotspots.is_some_and(|map| map.contains_key(&id))
    }

    #[cfg(test)]
    pub fn board_dimensions(&self, id: u16) -> (u32, u32) {
        image::ImageReader::with_format(Cursor::new(self.entries[&id]), image::ImageFormat::WebP)
            .into_dimensions()
            .unwrap()
    }
    #[cfg(test)]
    pub fn has_outline(&self, id: u16, key: &str) -> bool {
        self.outline(id, key).is_some()
    }
    pub fn hotspot(&self, id: u16, key: &str, bounds: Rect) -> Option<Vec<Pos2>> {
        let raw = self.outline(id, key)?;
        let native = self
            .visible
            .iter()
            .find(|(key, _)| *key == id)?
            .1
            .size_vec2();
        let image = fit(bounds, native);
        Some(
            raw.iter()
                .map(|&[x, y]| image.min + image.size() * vec2(x, y))
                .collect(),
        )
    }
    pub fn draw(&mut self, ui: &Ui, id: u16, bounds: Rect) -> bool {
        if !self.entries.contains_key(&id) {
            return false;
        }
        if !ui.is_rect_visible(bounds) {
            return true;
        }
        let entry = if let Some(i) = self.visible.iter().position(|e| e.0 == id) {
            self.visible.remove(i).unwrap()
        } else if let Some(t) = self.decode(ui.ctx(), id) {
            (id, t)
        } else {
            self.entries.remove(&id);
            return false;
        };
        let tex = &entry.1;
        ui.painter().image(
            tex.id(),
            fit(bounds, tex.size_vec2()),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        // A full keyboard can be ten times larger than a dashboard thumbnail.
        let large = self.encoding == Encoding::Board;
        self.visible.push_front(entry);
        self.visible.truncate(if large { 2 } else { 32 });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::LAYOUTS;
    use std::collections::BTreeSet;

    #[test]
    fn hardware_shortcut_diagrams_fit_the_offline_photo_cache() {
        let ctx = Context::default();
        let photos = Photos::guides();
        assert_eq!(photos.entries.len(), 17);
        for &key in photos.entries.keys() {
            assert!(photos.decode(&ctx, key).is_some(), "{key}");
        }
    }
    #[test]
    fn every_surface_decodes_at_bounded_gallery_size() {
        let photos = Photos::surfaces();
        assert_eq!(photos.entries.len(), 26);
        let ctx = Context::default();
        for id in 1..=26 {
            let tex = photos
                .decode(&ctx, id)
                .unwrap_or_else(|| panic!("Surface {id}"));
            assert!(tex.size().iter().all(|v| (200..=512).contains(v)));
        }
    }
    #[test]
    fn art_index_rejects_truncation_duplicates_and_oversized_entries() {
        let mut pack = b"ORART001\x34\x12\x02\0\0\0ab".to_vec();
        let entry = index(&pack).unwrap()[&0x1234];
        assert_eq!(entry, b"ab");
        assert_eq!(entry.as_ptr(), pack[14..].as_ptr());
        for n in [0, 7, 10, 15] {
            assert!(index(&pack[..n]).is_none());
        }
        pack.extend_from_within(8..);
        assert!(index(&pack).is_none());
        pack[10..14].fill(255);
        assert!(index(&pack).is_none());
    }

    #[test]
    fn bundled_photos_and_outlines_match_the_entire_catalog() {
        let products = Photos::products();
        let sides = Photos::sides();
        let mut models = BTreeSet::new();
        let mut views = BTreeMap::<u16, BTreeSet<&str>>::new();
        for (&model, layout) in LAYOUTS.iter() {
            if !layout.tabs.is_empty() {
                models.insert(model);
            }
            for button in &layout.buttons {
                if let Some(id) = plates::side_id(model, &button.view) {
                    views.entry(id).or_default().insert(&button.id);
                    assert!(sides.has_outline(id, &button.id), "{id} {}", button.id);
                }
            }
        }
        assert!(products.entries.keys().eq(models.iter()));
        assert!(sides.entries.keys().eq(views.keys()));
        assert!(OUTLINES.keys().eq(views.keys()));
        for (id, keys) in views {
            assert_eq!(OUTLINES[&id].len(), keys.len());
        }
        for &png in products.entries.values().chain(sides.entries.values()) {
            let (w, h) = image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png)
                .into_dimensions()
                .unwrap();
            assert!((1..=1024).contains(&w) && (1..=1024).contains(&h));
        }
        assert!(products.visible.is_empty() && sides.visible.is_empty());
    }

    #[test]
    fn drawing_bundled_views_decodes_only_visible_photos_and_reuses_textures() {
        let mut products = Photos::products();
        let mut sides = Photos::sides();
        let ctx = Context::default();
        let bounds = Rect::from_min_size(pos2(10., 10.), vec2(200., 260.));
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            assert!(products.draw(ui, WIRED, bounds));
            let texture = products.visible[0].1.id();
            assert!(products.draw(ui, WIRED, bounds));
            assert_eq!(products.visible[0].1.id(), texture);
            assert!(sides.draw(ui, 12519, bounds));
            let key = plates::plate_key(WIRED, 12, 0).unwrap();
            let points = sides.hotspot(12519, key, bounds).unwrap();
            assert!(points.iter().all(|&p| bounds.contains(p)));
        });
        assert_eq!(products.visible.len(), 1);
        assert_eq!(sides.visible.len(), 1);
        for (_, texture) in products.visible.iter().chain(sides.visible.iter()) {
            assert!(frame.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::Mesh(mesh) if mesh.texture_id == texture.id())
            }));
        }
    }

    #[test]
    fn side_switches_follow_their_physical_ids_after_scaling_and_translation() {
        let mut sides = Photos::sides();
        let ctx = Context::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            for (n, samples) in [
                (2, &[(128., 286.), (122., 227.)][..]),
                (
                    6,
                    &[
                        (119., 212.),
                        (130., 258.),
                        (127., 301.),
                        (106., 299.),
                        (106., 259.),
                        (98., 219.),
                    ][..],
                ),
                (12, &[(38., 215.), (73., 208.), (107., 202.)][..]),
            ] {
                let image = plates::plate_id(WIRED, n).unwrap();
                let bounds = plates::DIAGRAMS[&image].bounds(pos2(410., 22.));
                assert!(sides.draw(ui, image, bounds));
                let native = vec2(175., if n == 12 { 483. } else { 482. });
                for r in [
                    bounds,
                    Rect::from_min_size(pos2(90., 18.), vec2(264., 219.)),
                    Rect::from_min_size(pos2(35., 27.), vec2(75., 340.)),
                ] {
                    let canvas = fit(r, native);
                    let paths = (0..usize::from(n))
                        .map(|i| {
                            let name = plates::plate_key(WIRED, n, i).unwrap();
                            sides.hotspot(image, name, r).unwrap()
                        })
                        .collect::<Vec<_>>();
                    for (index, &(x, y)) in samples.iter().enumerate() {
                        let at = canvas.min + canvas.size() * vec2(x, y) / native;
                        let owners = paths
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| plates::inside_cap(p, at))
                            .map(|(i, _)| i)
                            .collect::<Vec<_>>();
                        assert_eq!(owners, [index], "plate {n}, physical index {index}");
                    }
                    for path in &paths {
                        let corner = Rect::from_points(path).left_top();
                        assert!(!plates::inside_cap(path, corner));
                    }
                }
            }
        });
    }

    #[test]
    fn all_side_fills_follow_the_clickable_outline() {
        for view in OUTLINES.values() {
            for shape in view.values() {
                regions::verify_path(
                    &shape
                        .iter()
                        .map(|&[x, y]| pos2(x * 125., y * 295.))
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    #[test]
    fn diagram_assets_match_their_model_and_input_ids() {
        let top = Photos::top();
        let sides = Photos::sides();
        let mut seen = BTreeSet::new();
        let mut labels = 0;
        for (&model, layout) in LAYOUTS.iter() {
            let Some(view) = plates::DIAGRAMS.get(&model) else {
                continue;
            };
            assert!(top.entries.contains_key(&model) || model == 0xa7);
            seen.insert(model);
            for key in layout.buttons.iter().filter(|b| b.view == "Top view") {
                let name = view.groups.get(&key.id).unwrap_or(&key.id);
                if model == 108 && name == "DKM_SB_01" {
                    assert!(!view.labels.contains_key(name));
                } else {
                    assert!(view.labels.contains_key(name), "{model} {name}");
                }
            }
            for name in view.labels.keys() {
                assert!(
                    view.groups.values().any(|id| id == name)
                        || layout
                            .buttons
                            .iter()
                            .any(|b| b.view == "Top view" && &b.id == name)
                );
            }
            for id in &view.underlay {
                assert!(view.labels.contains_key(id));
            }
        }
        for (&id, view) in plates::DIAGRAMS.iter() {
            let bounds = view.bounds(Pos2::ZERO);
            assert!(bounds.is_finite() && bounds.is_positive());
            assert!(seen.contains(&id) || sides.entries.contains_key(&id));
            for line in view.labels.values() {
                assert!(bounds.contains(Pos2::ZERO + line.end()), "{id}");
                labels += 1;
            }
        }
        for (id, view) in PADDLES.iter() {
            for (key, points) in view {
                assert!(plates::DIAGRAMS[id].labels.contains_key(key));
                assert!(top.has_outline(*id, key));
                regions::verify_path(
                    &points
                        .iter()
                        .map(|&[x, y]| pos2(x * 420., y * 340.))
                        .collect::<Vec<_>>(),
                );
            }
        }
        assert_eq!(PADDLES.values().map(BTreeMap::len).sum::<usize>(), 48);
        assert_eq!(seen.len(), 89);
        assert_eq!(labels, 721 + 10 + 52 + 8);
        assert_eq!(top.entries.len(), 91);
        for count in [2, 6, 12] {
            let layer = plates::plate_id(WIRED, count).unwrap();
            assert!(top.entries.contains_key(&layer));
            for id in [WIRED, layer] {
                let size = image::ImageReader::with_format(
                    Cursor::new(top.entries[&id]),
                    image::ImageFormat::Png,
                )
                .into_dimensions()
                .unwrap();
                assert_eq!(size, (600, 960));
            }
        }
        assert!(
            sides
                .entries
                .keys()
                .all(|id| plates::DIAGRAMS.contains_key(id))
        );
        for &png in top.entries.values() {
            let (w, h) = image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png)
                .into_dimensions()
                .unwrap();
            assert!((1..=1024).contains(&w) && (1..=1024).contains(&h));
        }
    }
}
