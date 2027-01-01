//! Physical key identity and display positions are independent. The profile,
//! macro editor and assignment drawer all use the same ID, on either layer.
use super::*;

use std::{collections::BTreeMap, sync::LazyLock};

#[derive(Clone, Copy, serde::Deserialize)]
pub(super) struct Callout([f32; 2], pub f32, [f32; 2]);
impl Callout {
    pub fn start(self) -> Vec2 {
        self.0.into()
    }
    pub fn right(self) -> bool {
        self.0[0] > 0.
    }
    pub fn end(self) -> Vec2 {
        self.2.into()
    }
    pub fn draw(self, ui: &Ui, origin: Pos2, color: Color32) {
        customize::leader(
            ui,
            origin + self.start(),
            origin.x + self.1,
            origin + self.end(),
            color,
        );
    }
}

#[derive(serde::Deserialize)]
pub(super) struct Diagram {
    image: [f32; 4],
    pub labels: BTreeMap<String, Callout>,
    #[serde(default)]
    pub groups: BTreeMap<String, String>,
    #[serde(default)]
    pub underlay: Vec<String>,
}
impl Diagram {
    pub fn bounds(&self, origin: Pos2) -> Rect {
        let [x, y, w, h] = self.image;
        rect(origin, x, y, w, h)
    }
}

pub(super) static DIAGRAMS: LazyLock<BTreeMap<u16, Diagram>> = LazyLock::new(|| {
    serde_json::from_slice(include_bytes!("../../assets/devices/diagrams.json"))
        .expect("embedded device diagrams")
});

/// Share only the illustration between switches with matching geometry.
/// Actions, button IDs, profiles and capabilities keep their real model.
pub(super) fn mouse_art(model: u16, view: &str) -> (u16, Option<u16>) {
    use crate::game_keys::mouse_ports;
    let (art, view) = match model {
        mouse_ports::EPIC_WIRED | mouse_ports::EPIC_DOCK | 0x0040 => (
            0x0053,
            if view == mouse_ports::SIDE {
                "Side view 1"
            } else {
                view
            },
        ),
        0x0044 | 0x0045 => (0x0046, view),
        _ => (model, view),
    };
    (art, side_id(art, view))
}

pub(super) fn callout_id(art: u16, id: &str) -> &str {
    match (art, id) {
        (0x0053, "ScrollLeft") => "RepeatScrollLeft",
        (0x0053, "ScrollRight") => "RepeatScrollRight",
        (0x0046, "ScrollLeft") => "DKM_M_04",
        (0x0046, "ScrollRight") => "DKM_M_03",
        _ => id,
    }
}

pub(super) fn draw_top(
    ui: &Ui,
    art: &art::Artwork,
    tops: &mut photos::Photos,
    model: u16,
    origin: Pos2,
    plate: Option<u8>,
) -> bool {
    let Some(diagram) = DIAGRAMS.get(&model) else {
        return false;
    };
    if model == NAGA_V2 {
        v2_top(ui, art, origin, plate);
        return true;
    }
    let bounds = diagram.bounds(origin);
    let drawn = tops.draw(ui, model, bounds);
    // Only the large V3 diagram uses the matching, registered plate layer.
    // The dashboard and the view selector keep their full-color photo.
    if drawn && model == WIRED {
        let count = plate.filter(|n| matches!(n, 2 | 6 | 12)).unwrap_or(12);
        if let Some(layer) = plate_id(model, count) {
            tops.draw(ui, layer, bounds);
        }
    }
    drawn
}

fn v2_top(ui: &Ui, art: &art::Artwork, o: Pos2, plate: Option<u8>) {
    let panel = match plate {
        Some(2) => "v2-plate2",
        Some(6) => "v2-plate6",
        _ => "v2-plate12",
    };
    for key in ["v2-shadow", panel, "v2-shell"] {
        art.draw(ui, key, rect(o, -150., 0., 300., 340.));
    }
}

pub(super) fn side_id(model: u16, view: &str) -> Option<u16> {
    let index = view.strip_prefix("Side view ")?.parse::<u16>().ok()?;
    (1..=3).contains(&index).then_some(())?;
    model.checked_add(index * 4096)
}

// The dedicated editor tracks a receiver PID. The artwork is indexed by
// mouse model, view, and the physical input, independent of the active layer.
fn plate_view(count: u8) -> Option<&'static str> {
    match count {
        2 => Some("Side view 1"),
        6 => Some("Side view 2"),
        12 => Some("Side view 3"),
        _ => None,
    }
}
pub(super) fn plate_id(model: u16, count: u8) -> Option<u16> {
    side_id(model, plate_view(count)?)
}
pub(super) fn plate_key(model: u16, count: u8, index: usize) -> Option<&'static str> {
    // The six-key layout is stored in column order 1,2,3,6,5,4.
    // Mouse buttons 4 and 5 are also in reverse drawing order.
    let view = plate_view(count)?;
    let names = [
        "KEY_1",
        "KEY_2",
        "KEY_3",
        "KEY_4",
        "KEY_5",
        "KEY_6",
        "KEY_7",
        "KEY_8",
        "KEY_9",
        "KEY_0",
        "KEY_HYPEN",
        "KEY_EQUAL",
    ];
    let input = if count == 2 {
        *["Button4", "Button5"].get(index)?
    } else {
        *names[..count as usize].get(index)?
    };
    crate::product::LAYOUTS
        .get(&model)?
        .buttons
        .iter()
        .find(|b| b.view == view && b.input == input)
        .map(|b| b.id.as_str())
}

// Paths use both clockwise and counter-clockwise winding. A pointer in
// the bounding rectangle but outside the switch must not light the key.
pub(super) fn inside_cap(points: &[Pos2], at: Pos2) -> bool {
    let mut inside = false;
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        if (a.y > at.y) != (b.y > at.y) && at.x < (b.x - a.x) * (at.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}
pub(super) fn thumbnail_border(ui: &Ui, b: Rect, highlighted: bool) {
    ui.painter().rect_stroke(
        b,
        0,
        Stroke::new(2., if highlighted { GREEN } else { EDGE }),
        StrokeKind::Inside,
    );
}

pub(super) fn attached(ui: &Ui, center: Pos2) {
    ui.painter().circle_filled(center, 9., PANEL);
    ui.painter().circle_filled(center, 8., GREEN);
    let knee = center + vec2(-1.5, 3.);
    let pen = Stroke::new(2., BLACK);
    ui.painter()
        .line_segment([center + vec2(-4., 0.), knee], pen);
    ui.painter()
        .line_segment([knee, center + vec2(4., -3.)], pen);
}

pub(super) fn label(base: u8, count: u8, id: u8) -> String {
    if count == 2 {
        crate::i18n::trf!("Mouse Button {0}", id)
    } else {
        (id.saturating_sub(base) + 1).to_string()
    }
}

pub(super) fn position(model: u16, n: u8, i: u8) -> (bool, f32, Vec2) {
    let (right, row) = match n {
        2 => {
            let diagram = &DIAGRAMS[&plate_id(model, n).unwrap()];
            let anchor = diagram.labels[if i == 0 { "Button4" } else { "Button5" }];
            return (
                anchor.right(),
                anchor.start().y + 22.,
                anchor.end() + vec2(0., 22.),
            );
        }
        6 if i < 3 => (true, i),
        6 => (false, 5 - i),
        _ => (i >= n / 2, i % (n / 2)),
    };
    (
        right,
        if n == 6 { 38. } else { 36. } + 50. * row as f32,
        Vec2::ZERO,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_thumb_views_share_the_image_but_not_the_model_or_assignment_ids() {
        use crate::{catalog::PRODUCTS, game_keys::mouse_ports};
        let sides = photos::Photos::sides();
        for pid in [0x003e, 0x003f, 0x0040, 0x0044, 0x0045] {
            let p = &PRODUCTS[&pid];
            let mut points = Vec::new();
            for key in &p.layout().buttons {
                let (model, side) = mouse_art(p.model, &key.view);
                if key.view == mouse_ports::SIDE {
                    let id = side.unwrap();
                    assert!(DIAGRAMS.contains_key(&id));
                    assert!(sides.has_outline(id, &key.id));
                } else {
                    assert!(side.is_none());
                    let at = DIAGRAMS[&model].labels[callout_id(model, &key.id)].end();
                    assert!(points.iter().all(|pt: &Vec2| (*pt - at).length() >= 15.));
                    points.push(at);
                }
            }
            assert_eq!(points.len(), 9);
            assert_eq!(p.pid, p.model);
        }
        for pid in [0x0015, 0x001f, 0x002e, 0x0036] {
            assert_eq!(mouse_art(pid, mouse_ports::SIDE), (pid, None));
        }
    }
    #[test]
    fn v2_top_has_a_distinct_target_for_each_control() {
        let mut targets = Vec::new();
        for b in &crate::product::LAYOUTS[&0xa7].buttons {
            if b.view == "Top view" {
                let at = DIAGRAMS[&0xa7].labels[&b.id].end();
                assert!(at.x.abs() < 100. && (0.0..340.).contains(&at.y));
                assert!(
                    targets
                        .iter()
                        .all(|p: &Vec2| (at - *p).abs().max_elem() >= 15.)
                );
                targets.push(at);
            } else {
                assert!(!DIAGRAMS[&0xa7].labels.contains_key(&b.id));
            }
        }
        assert_eq!(targets.len(), 10);
    }
    #[test]
    fn dedicated_grid_matches_the_v3_pack_in_physical_order() {
        assert_eq!(side_id(WIRED, "Side view 3"), Some(12519));
        assert_eq!(plate_id(WIRED, 12), Some(12519));
        assert_ne!(side_id(0xa7, "Side view 3"), Some(12519));
        for (i, name) in [
            "side-3-KEY_1",
            "side-3-KEY_2",
            "side-3-KEY_3",
            "side-3-KEY_4",
            "side-3-KEY_5",
            "side-3-KEY_6",
            "KEY_7",
            "KEY_8",
            "KEY_9",
            "KEY_0",
            "KEY_HYPEN",
            "KEY_EQUAL",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(plate_key(WIRED, 12, i), Some(*name));
        }
        assert!(plate_key(WIRED, 12, 12).is_none());
    }

    #[test]
    fn v3_overhead_uses_the_original_diagram_on_every_route() {
        let top = &DIAGRAMS[&WIRED];
        assert_eq!(top.image, [-100., 5., 200., 320.]);
        assert_eq!(top.labels.len(), 13);
        let mut left: Vec<_> = top.labels.iter().filter(|(_, v)| !v.right()).collect();
        left.sort_by(|(_, a), (_, b)| a.start().y.total_cmp(&b.start().y));
        assert_eq!(
            left.iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            [
                "LeftClick",
                "ScrollButton",
                "DKM_M_01",
                "DKM_M_02",
                "RepeatScrollLeft",
                "DKM_SB_210"
            ]
        );
        assert_eq!(top.labels["DKM_HYPERSHIFT"].end(), vec2(62.5, 122.5));
        for pid in [DOCK, DONGLE, WIRED] {
            for &(base, n) in route(pid).model.plates {
                for i in 0..n {
                    assert!(route(pid).model.has_key(base + i));
                    assert!(plate_key(WIRED, n, usize::from(i)).is_some());
                }
            }
        }
    }
}
