//! Captured keyboard/keypad geometry. Points are normalized within each
//! key, so repeated key silhouettes share one path across product layouts.
use super::*;
use crate::product::Input;
use std::{collections::BTreeMap, sync::LazyLock};

#[derive(serde::Deserialize)]
struct Library {
    art: BTreeMap<u16, Canvas>,
    groups: BTreeMap<u16, Vec<Group>>,
    shapes: Vec<Vec<[f32; 2]>>,
    boards: BTreeMap<u16, (f32, BTreeMap<String, usize>)>,
}
static KEYS: LazyLock<Library> = LazyLock::new(|| {
    crate::product::embedded_json(include_bytes!(concat!(env!("OUT_DIR"), "/keys.json.snap")))
});

// The dashboard thumbnail is cropped. Customize uses the full image, including
// margins and any wrist rest. Its key extents are in the original view box.
#[derive(serde::Deserialize)]
struct Canvas {
    photo: u16,
    size: [f32; 2],
    keys: [f32; 4],
    #[serde(default)]
    outline: bool,
    #[serde(default)]
    labels: bool,
}

impl Canvas {
    fn project(&self, bounds: Rect) -> (Rect, Rect) {
        let native = Vec2::from(self.size);
        let photo = photos::fit(bounds, native);
        let scale = photo.size() / native;
        let [x, y, x2, y2] = self.keys;
        (
            photo,
            Rect::from_min_max(
                photo.min + scale * vec2(x, y),
                photo.min + scale * vec2(x2, y2),
            ),
        )
    }
}

// One visible switch may provide several independently assignable actions.
#[derive(serde::Deserialize)]
pub(super) struct Group {
    name: String,
    area: [f32; 4],
    shape: usize,
    pub inputs: Vec<String>,
}

impl Group {
    fn bounds(&self, board: Rect) -> Rect {
        let [x, y, w, h] = self.area;
        Rect::from_center_size(
            board.min + board.size() * vec2(x, y),
            board.size() * vec2(w, h),
        )
    }
    pub fn multi(&self) -> bool {
        self.inputs.len() > 1
    }
    pub fn select(
        &self,
        ui: &mut Ui,
        board: &mut Board,
        index: usize,
        product: &crate::catalog::Product,
        app: &App,
        layer: &product_page::MapLayer<'_>,
    ) -> Option<usize> {
        let (shift, profile) = (layer.shift, layer.profile);
        let members = self
            .inputs
            .iter()
            .filter_map(|id| {
                product
                    .layout()
                    .buttons
                    .iter()
                    .enumerate()
                    .find(|(_, k)| k.id == *id)
            })
            .collect::<Vec<_>>();
        let editable = |key: &Input| {
            layer.can_select(product, key) && !app.shift_key_at(product, key, shift, profile)
        };
        let active = members.iter().any(|(_, b)| editable(b));
        let custom = members
            .iter()
            .any(|(_, b)| app.action_at(product, b, shift, profile).1);
        let tip = members
            .iter()
            .map(|(_, b)| input_caption(&b.label))
            .collect::<Vec<_>>()
            .join("  ·  ");
        let (hover, clicked) = board.show(ui, index, active, custom, tip);
        let r = board.bounds(index);
        let color = if !active {
            EDGE
        } else if hover || custom {
            GREEN
        } else {
            INK
        };
        if board.labels() {
            fit_label(
                ui,
                r,
                Align::Center,
                tr(&self.name),
                (r.width() / 4.).clamp(8., 12.),
                color,
            );
        }
        let id = ui.id().with(("assign-control", product.model, index));
        if clicked {
            Popup::toggle_id(ui.ctx(), id);
        }
        let mut selected = None;
        Popup::new(id, ui.ctx().clone(), r, ui.layer_id())
            .open_memory(None)
            .close_behavior(if layer.macro_picker {
                PopupCloseBehavior::CloseOnClickOutside
            } else {
                PopupCloseBehavior::default()
            })
            .show(|ui| {
                for (i, key) in &members {
                    let mut title = input_caption(&key.label);
                    let (label, changed, kind) = app.action_at(product, key, shift, profile);
                    if changed
                        || kind == "Modifier"
                        || shift
                            && crate::catalog::onboard::inputs::route(product, key)
                                .is_some_and(|r| r.local_layers(product.model))
                    {
                        title.push_str("  ·  ");
                        title.push_str(&label);
                    }
                    if ui.add_enabled(editable(key), Button::new(title)).clicked() {
                        selected = Some(*i);
                        ui.close();
                    }
                }
            });
        selected
    }
}

pub(super) fn group(model: u16, key: &str) -> Option<&'static Group> {
    KEYS.groups
        .get(&model)?
        .iter()
        .find(|g| g.inputs.iter().any(|id| id == key))
}

// Some dials extend past the bounding box of the ordinary key rows.
fn frames(model: u16, bounds: Rect) -> (Rect, Rect) {
    let Some((aspect, _)) = KEYS.boards.get(&model) else {
        return (bounds, bounds);
    };
    let unit = Rect::from_min_size(Pos2::ZERO, vec2(1., 1.));
    let all = KEYS
        .groups
        .get(&model)
        .into_iter()
        .flatten()
        .fold(unit, |r, g| r.union(g.bounds(unit)));
    let surface = photos::fit(bounds, all.size() * vec2(*aspect, 1.));
    let size = surface.size() / all.size();
    (
        surface,
        Rect::from_min_size(surface.min - all.min.to_vec2() * size, size),
    )
}

struct Key {
    bounds: Rect,
    path: Vec<Pos2>,
}

impl Key {
    fn project(board: Rect, key: &Input, shape: Option<usize>) -> Option<Self> {
        let center = board.min + board.size() * vec2(key.x?, key.y?);
        let bounds = Rect::from_center_size(center, board.size() * vec2(key.w?, key.h?));
        Some(Self::from_bounds(bounds, shape))
    }
    fn from_bounds(bounds: Rect, shape: Option<usize>) -> Self {
        let path = if let Some(points) = shape.and_then(|ix| KEYS.shapes.get(ix)) {
            points
                .iter()
                .map(|&[x, y]| bounds.min + bounds.size() * vec2(x, y))
                .collect()
        } else {
            vec![
                bounds.left_top(),
                bounds.right_top(),
                bounds.right_bottom(),
                bounds.left_bottom(),
            ]
        };
        Self { bounds, path }
    }
    // An angled or L-shaped key may have empty corners. Move the
    // indicator inwards until it fits entirely on the keycap.
    fn marker(&self) -> Option<Pos2> {
        let center = self.bounds.center();
        let corner = self.bounds.right_top() + vec2(-5., 5.);
        let inset = |at: Pos2| {
            [-2.2, 2.2].into_iter().all(|x| {
                [-2.2, 2.2]
                    .into_iter()
                    .all(|y| plates::inside_cap(&self.path, at + vec2(x, y)))
            })
        };
        for dest in [
            center,
            self.bounds.left_top() + vec2(5., 5.),
            self.bounds.right_bottom() + vec2(-5., -5.),
        ] {
            for i in 0..=10 {
                let at = corner.lerp(dest, i as f32 / 10.);
                if inset(at) {
                    return Some(at);
                }
            }
        }
        None
    }
}

pub(super) struct Board {
    keys: BTreeMap<usize, Key>,
    surface: regions::Surface,
    over: Option<usize>,
    pressed: Option<usize>,
    canvas: Option<&'static Canvas>,
}

// A few original keys genuinely overlap. Only one can own the event.
fn pick(keys: &BTreeMap<usize, Key>, at: Pos2) -> Option<usize> {
    keys.iter()
        .filter(|(_, k)| k.bounds.contains(at) && plates::inside_cap(&k.path, at))
        .min_by(|(_, a), (_, b)| {
            a.bounds
                .center()
                .distance_sq(at)
                .total_cmp(&b.bounds.center().distance_sq(at))
        })
        .map(|(&i, _)| i)
}

impl Board {
    pub fn illustrated(
        ui: &mut Ui,
        model: u16,
        bounds: Rect,
        visible: &[(usize, &Input)],
        images: &mut photos::Photos,
    ) -> Self {
        if let Some(canvas) = KEYS.art.get(&model) {
            let (photo, keys) = canvas.project(bounds);
            if images.draw(ui, canvas.photo, photo) {
                let mut result = Self::from_layout(ui, model, (photo, keys), visible);
                result.canvas = Some(canvas);
                return result;
            }
        }
        Self::new(ui, model, bounds, visible)
    }

    pub fn labels(&self) -> bool {
        self.canvas.is_none_or(|c| c.labels)
    }

    pub fn new(ui: &mut Ui, model: u16, bounds: Rect, visible: &[(usize, &Input)]) -> Self {
        // Reuse the keycap contours, never another keyboard's illustration.
        let frames = if let Some(ratio) = crate::product::portable_aspect(model) {
            let rect = photos::fit(bounds, vec2(ratio, 1.));
            (rect, rect)
        } else {
            let layout = crate::product::legacy_keyboard_layout(model).unwrap_or(model);
            frames(layout, bounds)
        };
        Self::from_layout(ui, model, frames, visible)
    }

    fn from_layout(
        ui: &mut Ui,
        model: u16,
        (surface_bounds, board): (Rect, Rect),
        visible: &[(usize, &Input)],
    ) -> Self {
        let layout = crate::product::legacy_keyboard_layout(model).unwrap_or(model);
        let source = KEYS.boards.get(&layout);
        let keys = visible
            .iter()
            .filter_map(|&(i, key)| {
                if let Some(slot) = group(model, &key.id) {
                    return (key.id == slot.inputs[0])
                        .then(|| (i, Key::from_bounds(slot.bounds(board), Some(slot.shape))));
                }
                let ix = source.and_then(|(_, map)| map.get(&key.id)).copied();
                Some((i, Key::project(board, key, ix)?))
            })
            .collect();
        let surface = regions::Surface::new(ui, surface_bounds, model);
        let over = surface.pointer.and_then(|p| pick(&keys, p));
        let pressed = surface.pressed.and_then(|p| pick(&keys, p));
        Self {
            keys,
            surface,
            over,
            pressed,
            canvas: None,
        }
    }

    pub fn at(&self, pos: Pos2) -> Option<usize> {
        pick(&self.keys, pos)
    }

    pub fn contains(&self, i: usize) -> bool {
        self.keys.contains_key(&i)
    }
    pub fn marker(&self, i: usize) -> Option<Pos2> {
        self.keys.get(&i)?.marker()
    }
    pub fn bounds(&self, i: usize) -> Rect {
        self.keys[&i].bounds
    }

    pub fn show(
        &mut self,
        ui: &Ui,
        i: usize,
        enabled: bool,
        custom: bool,
        tooltip: String,
    ) -> (bool, bool) {
        self.draw_key(ui, i, enabled, custom, tooltip, false)
    }
    pub fn draw_key(
        &mut self,
        ui: &Ui,
        i: usize,
        enabled: bool,
        custom: bool,
        tooltip: String,
        highlight: bool,
    ) -> (bool, bool) {
        self.draw_key_status(ui, i, enabled, custom, tooltip, (highlight, false))
    }
    pub fn draw_key_status(
        &mut self,
        ui: &Ui,
        i: usize,
        enabled: bool,
        custom: bool,
        tooltip: String,
        (highlight, blocked): (bool, bool),
    ) -> (bool, bool) {
        let hover = self.over == Some(i) && enabled;
        let clicked = hover
            && self.surface.feedback(tooltip)
            && (self.surface.pressed.is_none() || self.pressed == Some(i));
        let hover = hover || highlight && enabled;
        let key = self.keys.get_mut(&i).unwrap();
        if blocked {
            regions::paint(
                ui,
                std::mem::take(&mut key.path),
                Color32::from_rgba_unmultiplied(220, 35, 35, 100),
                Stroke::new(if hover { 2.5 } else { 1.5 }, Color32::LIGHT_RED),
            );
        } else if let Some(canvas) = self.canvas {
            if custom || hover || canvas.outline {
                let (fill, mut stroke) = customize::keycap_overlay(custom, hover);
                if canvas.outline && !hover {
                    stroke = Stroke::new(1., Color32::from_gray(71));
                }
                regions::paint(ui, std::mem::take(&mut key.path), fill, stroke);
            }
        } else {
            regions::paint(
                ui,
                std::mem::take(&mut key.path),
                if custom { SELECTED } else { PANEL },
                Stroke::new(1., if hover { GREEN } else { EDGE }),
            );
        }
        (hover, clicked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::LAYOUTS;

    #[test]
    fn every_keyboard_canvas_keeps_all_keys_and_dials_inside_its_image() {
        let images = photos::Photos::boards();
        assert!(KEYS.art.keys().eq(KEYS.boards.keys()));
        let mut used = vec![false; KEYS.shapes.len()];
        for (_, keys) in KEYS.boards.values() {
            for &index in keys.values() {
                used[index] = true;
            }
        }
        for group in KEYS.groups.values().flatten() {
            used[group.shape] = true;
        }
        assert!(used.into_iter().all(|v| v), "Unreferenced key outline");
        for (&model, canvas) in &KEYS.art {
            let (w, h) = images.board_dimensions(canvas.photo);
            let [x, y] = canvas.size;
            assert!(w <= 3200 && h <= 2048 && w >= x as u32 && h >= y as u32);
            assert!((w as f32 / h as f32 - x / y).abs() < 0.001, "{model}");
            for width in [576., 940., 1760.] {
                let bounds = Rect::from_min_size(pos2(32., 41.), vec2(width, 425.));
                let (image, keys) = canvas.project(bounds);
                assert!(
                    (keys.aspect_ratio() - KEYS.boards[&model].0).abs() < 0.002,
                    "{model}"
                );
                assert!(bounds.expand(0.01).contains_rect(image));
                assert!(image.contains_rect(keys), "{model}");
                for g in KEYS.groups.get(&model).into_iter().flatten() {
                    assert!(
                        image.expand(0.1).contains_rect(g.bounds(keys)),
                        "{model}: {}",
                        g.name
                    );
                }
            }
        }
    }

    #[test]
    fn angled_thumb_key_marker_is_inside_the_polygon() {
        let model = 580;
        let b = LAYOUTS[&model]
            .buttons
            .iter()
            .find(|b| b.input == "KEY_SPACEBAR")
            .unwrap();
        let (ratio, shapes) = &KEYS.boards[&model];
        let key = Key::project(
            Rect::from_min_size(pos2(0., 0.), vec2(*ratio * 320., 320.)),
            b,
            shapes.get(&b.id).copied(),
        )
        .unwrap();
        let marker = key.marker().unwrap();
        for dx in [-2., 2.] {
            for dy in [-2., 2.] {
                assert!(plates::inside_cap(&key.path, marker + vec2(dx, dy)));
            }
        }
    }
    #[test]
    fn every_positioned_device_has_a_scaled_key_group() {
        let mut total = 0;
        let mut plain = 0;
        for (&model, layout) in LAYOUTS.iter() {
            for key in layout
                .buttons
                .iter()
                .filter(|b| b.view == "Top view" && b.x.is_some())
            {
                let (ratio, shapes) = &KEYS.boards[&model];
                let board = photos::fit(
                    Rect::from_min_size(pos2(32., 46.), vec2(1040., 336.)),
                    vec2(*ratio, 1.),
                );
                assert!((board.aspect_ratio() - ratio).abs() < 0.001);
                let index = shapes.get(&key.id).copied();
                if let Some(ix) = index {
                    assert!(ix < KEYS.shapes.len());
                } else {
                    assert_eq!((model, key.id.as_str()), (653, "DKM_KB_SIDE2"));
                    plain += 1;
                }
                let shape = Key::project(board, key, index).unwrap();
                assert!(
                    shape
                        .path
                        .iter()
                        .all(|&p| shape.bounds.expand(0.01).contains(p))
                );
                regions::verify_path(&shape.path);
                total += 1;
            }
        }
        assert_eq!(KEYS.boards.len(), 114);
        assert_eq!((total, plain), (9957, 1));
    }

    #[test]
    fn enter_cutout_belongs_to_the_neighboring_bracket_key() {
        let (ratio, shapes) = &KEYS.boards[&617];
        let board = Rect::from_min_size(Pos2::ZERO, vec2(*ratio * 350., 350.));
        let keys: BTreeMap<_, _> = ["KEY_ENTER", "KEY_CLOSE_BRACKET"]
            .iter()
            .enumerate()
            .map(|(i, &name)| {
                let key = LAYOUTS[&617].buttons.iter().find(|b| b.id == name).unwrap();
                (i, Key::project(board, key, Some(shapes[name])).unwrap())
            })
            .collect();
        let probe = board.min + board.size() * vec2(0.909, 0.5);
        assert!(keys.values().all(|key| key.bounds.contains(probe)));
        assert_eq!(pick(&keys, probe), Some(1));
        assert_eq!(pick(&keys, keys[&0].bounds.center()), Some(0));
    }

    #[test]
    fn each_group_keeps_independent_actions_on_one_physical_key() {
        let mut actions = 0;
        let mut controls = 0;
        for (&model, slots) in &KEYS.groups {
            let mut seen = std::collections::BTreeSet::new();
            let buttons = &LAYOUTS[&model].buttons;
            let (frame, board) = frames(
                model,
                Rect::from_min_size(pos2(30., 230.), vec2(1080., 336.)),
            );
            for slot in slots {
                controls += 1;
                assert!(!slot.inputs.is_empty());
                if slot.multi() {
                    assert!(!slot.name.is_empty());
                }
                for id in &slot.inputs {
                    assert!(seen.insert(id), "{model} {id}");
                    let b = buttons
                        .iter()
                        .find(|b| b.id == *id && b.view == "Top view")
                        .unwrap();
                    actions += usize::from(b.x.is_none());
                }
                assert!(slot.shape < KEYS.shapes.len());
                let key = Key::from_bounds(slot.bounds(board), Some(slot.shape));
                assert!(frame.expand(0.02).contains_rect(key.bounds));
                regions::verify_path(&key.path);
            }
        }
        assert_eq!((controls, actions), (57, 174));
    }
}
