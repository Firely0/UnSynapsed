//! The 0.4.0 desktop preserves unknown top-level keys but rewrites each
//! timeline. It also rejects the entire settings file for one unknown
//! pixel layout. Keep editor options and offline layouts in extensions.
use super::Preferences;
use crate::studio::{
    Timeline,
    ambient::{Extents, Preset},
};
use crate::ui::studio::{offline_layer, offline_only};
use anyhow::{Result, ensure};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};

pub(super) const EXTENSION: &str = "studio_ambient_v1";
pub(super) const PREVIEWS: &str = "studio_preview_v1";
// Releases that understand PREVIEWS also validate its contents against
// their own maps. They must preserve later drawings as opaque extensions.
pub(super) const LAYOUTS: &str = "studio_layouts_v2";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    scene: [u8; 32],
    extents: Extents,
    preset: Option<Preset>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    timeline: Timeline,
    visible_in_legacy: bool,
}

// These outputs could be named in an older file, but had no Studio
// player. An existing game or startup link cannot authorize them.
fn new_player(l: &crate::studio::Layer) -> bool {
    matches!(
        l.target,
        Some(crate::studio::Output::Product(
            0x005c | 0x059f | 0x05ad | 0x05b6 | 0x05b9 | 0x1013
        ))
    )
}

// The wire positions were already present. A desktop which had no
// selectable shape for one of these keys rejects a mask that includes it.
const ADDED_LIGHTS: &[(u16, &[u8], &[u16])] = &[
    (0x0282, &[4], &[0x20c, 0x301]),
    (0x0282, &[12], &[0x00d, 0x20c, 0x30c, 0x403, 0x40a]),
    (
        0x028d,
        &[2],
        &[
            0x900, 0xa00, 0xb00, 0xc00, 0xd01, 0xd03, 0xd05, 0xd07, 0xd09, 0xd0b, 0xd0e, 0xd10,
            0xd12, 0xd14, 0xd16, 0xd18, 0xc19, 0xb19, 0xa19, 0x919,
        ],
    ),
    (0x02d8, &[1, 3, 4, 6], &[0x11]),
    (0x02d8, &[9], &[0x11, 0x20e, 0x301, 0x40e]),
    (
        0x02d8,
        &[12],
        &[0x11, 0x10d, 0x20e, 0x301, 0x40e, 0x503, 0x509, 0x50a],
    ),
    (0x02e4, &[4], &[0x10d]),
    (0x02e5, &[6], &[0x40d]),
    (0x02e5, &[12], &[0x30e]),
];

fn later_map(l: &crate::studio::Layer) -> bool {
    use crate::studio::Output;
    new_player(l)
        || matches!((l.target, &l.pixels), (Some(Output::Product(model)), Some(pixels))
            if model == 0x0f09
                || (model == 0x021e && pixels.layout == 12)
                || (model == 0x02f4 && matches!(pixels.layout, 3 | 4 | 6))
                || ADDED_LIGHTS.iter().any(|&(pid, layouts, ids)| {
                    pid == model && layouts.contains(&pixels.layout)
                        && ids.iter().any(|id| pixels.cells.contains(id))
                })
                || (offline_layer(l) && !matches!(model, 0x0221 | 0x0c00)))
}

fn needs_preview(t: &Timeline) -> bool {
    t.has_orientation()
        || t.has_extended_playback()
        || t.layers
            .iter()
            .any(|l| (l.pixels.is_some() && offline_layer(l)) || later_map(l))
}

// Some keyboards have both old and new regional maps. If removing a
// per-key layer would expose a global or whole-backlight layer on that
// same device, reserve the old name without allowing any fallback.
fn loses_selection(t: &Timeline) -> bool {
    t.layers.iter().any(|layer| {
        let Some(crate::studio::Output::Product(model)) = layer.target else {
            return false;
        };
        layer.enabled()
            && layer.pixels.is_some()
            && later_map(layer)
            && !new_player(layer)
            && !crate::studio::layout::design::preview_only(model)
            && t.layers.iter().any(|other| {
                other.enabled()
                    && !later_map(other)
                    && (other.target.is_none() || other.target == layer.target)
            })
    })
}

// Preserve enabled and hidden layers for every supported output exactly.
// Keeping the clock and positions matters for synchronized travel effects.
// Never turn a pixel selection into a whole-device layer.
fn legacy_view(t: &Timeline) -> Timeline {
    if t.has_extended_playback() || loses_selection(t) {
        // Earlier releases reject the whole settings file for a long
        // timeline. Keep linked names reserved without activating a
        // shortened loop or a new trigger. The dock only has zone 15.
        let mut empty = crate::studio::Layer::new(crate::studio::Kind::Static, 100);
        empty.target = Some(crate::studio::Output::Dock);
        empty.mask.insert(0);
        empty.opacity = 0;
        return Timeline {
            length: 100,
            layers: vec![empty],
            ..Default::default()
        };
    }
    let mut view = t.clone();
    view.layers.retain(|l| !offline_layer(l) && !later_map(l));
    if !view.layers.iter().any(crate::studio::Layer::enabled)
        && let Some(layer) = t
            .layers
            .iter()
            .find(|l| l.enabled() && later_map(l) && !offline_layer(l))
    {
        // Keep a linked name reserved even when *every* active layer is
        // newer. Older versions reject an empty timeline and could reuse
        // an absent name. Reserve an unused zone on each output.
        // Never replace a cell selection with a whole-device layer.
        let mut empty = crate::studio::Layer::new(crate::studio::Kind::Static, t.length);
        empty.target = layer.target;
        empty.name.clone_from(&layer.name);
        empty.opacity = 0;
        empty.mask.insert(
            if matches!(
                layer.target,
                Some(crate::studio::Output::Product(0x059f | 0x05ad))
            ) {
                1
            } else {
                0
            },
        );
        view.layers = vec![empty];
    }
    view.extents.clear();
    view.orientations.clear();
    for l in &mut view.layers {
        l.motion.canvas_center = None;
        l.instance = None;
    }
    view.ambient = None;
    view
}

// The key alone is insufficient. An older build could have replaced the
// timeline with a new one under the same name.
fn identity(t: &Timeline) -> Result<[u8; 32]> {
    let mut id = [0; 32];
    id.copy_from_slice(digest(&SHA256, &serde_json::to_vec(t)?).as_ref());
    Ok(id)
}

impl Preferences {
    pub(super) fn check_preview_link(&self, name: &str, t: &Timeline) -> Result<()> {
        // Removing the last supported layer would leave a game or shortcut
        // pointing to a free name in 0.4.0, where it could be reused.
        ensure!(
            !needs_preview(t) || !offline_only(t) || !self.scene_linked(name),
            "Use Save as copy to keep the linked timeline and save this offline preview."
        );
        Ok(())
    }

    pub(super) fn portable_preferences(&self) -> Result<Cow<'_, Self>> {
        if !self
            .timelines
            .values()
            .any(|t| t.has_ambient_settings() || needs_preview(t))
        {
            return Ok(Cow::Borrowed(self));
        }
        let mut disk = self.clone();
        let mut options = BTreeMap::new();
        let mut previews = BTreeMap::new();
        let mut layouts = BTreeMap::new();
        for (name, mut t) in std::mem::take(&mut disk.timelines) {
            if needs_preview(&t) {
                t.validate()?;
                let visible_in_legacy = self.scene_linked(&name);
                if visible_in_legacy {
                    self.check_preview_link(&name, &t)?;
                    let view = legacy_view(&t);
                    view.validate()?;
                    disk.timelines.insert(name.clone(), view);
                }
                let store = if t.has_orientation()
                    || t.has_extended_playback()
                    || t.layers.iter().any(later_map)
                {
                    &mut layouts
                } else {
                    &mut previews
                };
                store.insert(
                    name,
                    Preview {
                        timeline: t,
                        visible_in_legacy,
                    },
                );
                continue;
            }
            if t.has_ambient_settings() {
                t.validate()?;
                let extents = std::mem::take(&mut t.extents);
                let preset = t.ambient.take();
                options.insert(
                    name.clone(),
                    Options {
                        scene: identity(&t)?,
                        extents,
                        preset,
                    },
                );
            }
            disk.timelines.insert(name, t);
        }
        if !options.is_empty() {
            disk.extensions
                .insert(EXTENSION.into(), serde_json::to_value(options)?);
        }
        if !previews.is_empty() {
            disk.extensions
                .insert(PREVIEWS.into(), serde_json::to_value(previews)?);
        }
        if !layouts.is_empty() {
            disk.extensions
                .insert(LAYOUTS.into(), serde_json::to_value(layouts)?);
        }
        Ok(Cow::Owned(disk))
    }

    pub(super) fn restore_scene_options(&mut self) -> Result<()> {
        if let Some(data) = self.extensions.remove(EXTENSION) {
            let options: BTreeMap<String, Options> = serde_json::from_value(data)?;
            for (name, settings) in options {
                if let Some(t) = self.timelines.get_mut(&name) {
                    ensure!(!t.has_ambient_settings(), "Duplicate lighting name");
                    if identity(t)? == settings.scene {
                        t.extents = settings.extents;
                        t.ambient = settings.preset;
                    }
                }
            }
        }
        let mut copies = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        let mut current = std::collections::BTreeSet::new();
        for key in [PREVIEWS, LAYOUTS] {
            let Some(data) = self.extensions.remove(key) else {
                continue;
            };
            let previews: BTreeMap<String, Preview> = serde_json::from_value(data)?;
            for (name, preview) in previews {
                let t = preview.timeline;
                ensure!(
                    !name.is_empty() && names.insert(name.clone()) && needs_preview(&t),
                    "Invalid lighting scene"
                );
                let restore = if preview.visible_in_legacy {
                    let view = legacy_view(&t);
                    view.validate()?;
                    self.timelines.get(&name) == Some(&view)
                } else {
                    // A pending game suggestion reserves the name for new imports,
                    // but can refer to this very scene. It cannot start playback.
                    !self.scene_saved_or_linked(&name)
                };
                if restore {
                    if key == LAYOUTS {
                        current.insert(name.clone());
                    }
                    self.timelines.insert(name, t);
                } else {
                    copies.push((name, t));
                }
            }
        }
        // Old mixed timelines can contain a whole-device layer or a
        // preview alongside supported lights. Keep exactly the previously
        // playable targets linked. Return the full timeline for review.
        let legacy: Vec<_> = self
            .timelines
            .iter()
            .filter_map(|(name, t)| {
                (!current.contains(name)
                    && self.scene_linked(name)
                    && t.layers
                        .iter()
                        .any(|l| new_player(l) && l.enabled() && l.opacity > 0))
                .then_some(name.clone())
            })
            .collect();
        for name in legacy {
            let view = legacy_view(&self.timelines[&name]);
            view.validate()?;
            let full = self.timelines.insert(name.clone(), view).unwrap();
            copies.push((name, full));
        }
        // A legacy edit, rename or replacement wins. Keep the complete
        // scene under a free name without inheriting any stale triggers.
        for (name, t) in copies {
            let stem = name.chars().take(39).collect::<String>();
            for n in 2.. {
                let copy = format!("{stem} ({n})");
                if !self.scene_name_taken(&copy) {
                    self.timelines.insert(copy, t);
                    break;
                }
            }
        }
        // Preferences::decode validates the reassembled timelines next.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{Kind, Layer, Output, Program, ambient::Rate, layout};
    use crate::ui::studio::{Startup, StartupScope, saved_playback};

    fn preview(model: u16, id: u8) -> Timeline {
        let target = Output::Product(model);
        let mut t = Timeline::default();
        t.layers[0].target = Some(target);
        t.layers[0].pixels = Some(layout::Selection {
            layout: id,
            cells: layout::design::find(model, id).unwrap().all(),
        });
        t.positions.insert(target, [-200, 150]);
        t.extents.insert(target, [500, 250]);
        t.ambient = Some(Preset {
            region: [5, 8, 98, 75],
            spatial: true,
            rate: Rate::FIVE,
            tuning: Default::default(),
            overlay: None,
        });
        t
    }

    // Like v0.4.0, deserialize the desktop without restoring extensions, then
    // require a live layout for every pixel selection, including hidden ones.
    fn legacy(p: &Preferences) -> Result<Preferences> {
        let old: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&p.portable_preferences()?)?)?;
        for t in old.timelines.values() {
            t.validate()?;
            assert!(!t.has_ambient_settings());
            assert!(!t.has_extended_playback());
            for l in &t.layers {
                if let Some(s) = &l.pixels {
                    let Some(Output::Product(id)) = l.target else {
                        panic!()
                    };
                    let map = layout::find(id, s.layout).unwrap();
                    assert!(map.frames && !s.cells.is_empty() && s.cells.is_subset(&map.all()));
                }
            }
        }
        Ok(old)
    }

    #[test]
    fn only_masks_with_newly_selectable_keys_need_a_compatibility_extension() -> Result<()> {
        for &(model, layouts, ids) in ADDED_LIGHTS {
            for &id in layouts {
                let mut t = preview(model, id);
                let mask = &mut t.layers[0].pixels.as_mut().unwrap().cells;
                for &cell in ids {
                    assert!(mask.remove(&cell), "{model:04X}.{id} missing {cell:03X}");
                }
                assert!(!mask.is_empty());
                assert!(!later_map(&t.layers[0]));
                let mut prefs = Preferences::default();
                prefs.timelines.insert("Keys".into(), t.clone());
                let old = legacy(&prefs)?;
                assert_eq!(old.timelines["Keys"].layers, t.layers);
                for &cell in ids {
                    t.layers[0].pixels.as_mut().unwrap().cells = [cell].into();
                    prefs.timelines.insert("Keys".into(), t.clone());
                    let old = legacy(&prefs)?;
                    assert!(old.timelines.is_empty() && old.extensions.contains_key(LAYOUTS));
                    assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn regional_preview_cannot_expose_an_unmasked_background_on_an_older_desktop() -> Result<()> {
        for (pid, layout, offline) in [
            (0x021e, 12, false),
            (0x025d, 12, true),
            (0x0282, 4, false),
            (0x0282, 12, false),
            (0x02d8, 12, false),
            (0x02e3, 1, true),
            (0x02e4, 4, false),
            (0x02f4, 3, false),
        ] {
            let mut t = preview(pid, layout);
            let target = Output::Product(pid);
            assert_eq!(offline_only(&t), offline);
            let mut whole = t.clone();
            whole.layers[0].pixels = None;
            assert!(!offline_only(&whole));
            let mut prefs = Preferences::default();
            prefs.timelines.insert("Keys".into(), t.clone());
            let old = legacy(&prefs)?;
            assert!(old.extensions.contains_key(LAYOUTS) && old.timelines.is_empty());
            assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);
            let mut game = crate::games::Game::new_link();
            game.scenes.insert(target, "Keys".into());
            prefs.games.insert("game.exe".into(), game);
            assert_eq!(prefs.check_preview_link("Keys", &t).is_err(), offline);
            t.layers.push(Layer::new(Kind::Static, t.length));
            for scope in [None, Some(target), Some(Output::Mouse)] {
                t.layers[1].target = scope;
                prefs.timelines.insert("Keys".into(), t.clone());
                let old = legacy(&prefs)?;
                let view = &old.timelines["Keys"];
                assert!(view.selected(target).layers.is_empty());
                if scope == Some(Output::Mouse) {
                    assert_eq!(view.layers, t.layers[1..]);
                } else {
                    assert!(!view.uses(crate::model::DOCK_ZONE));
                }
                assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);
            }
        }
        Ok(())
    }

    #[test]
    fn linked_long_scene_reserves_its_name_but_never_plays_a_shorter_loop() -> Result<()> {
        let target = Output::Product(0x028d);
        let mut t = preview(0x028d, 1);
        t.length = crate::studio::MAX_LENGTH;
        t.layers[0].start = t.length - 400;
        t.layers[0].end = t.length;
        let mut prefs = Preferences::default();
        prefs.timelines.insert("Late".into(), t.clone());
        let unlinked = legacy(&prefs)?;
        assert!(!unlinked.timelines.contains_key("Late"));
        assert!(Preferences::decode(Some(&serde_json::to_vec(&unlinked)?))? == prefs);
        let mut game = crate::games::Game::new_link();
        game.scenes.insert(target, "Late".into());
        prefs.games.insert("game.exe".into(), game);
        let mut old = legacy(&prefs)?;
        assert!(old.extensions.contains_key(LAYOUTS));
        let view = &old.timelines["Late"];
        assert!(!view.uses(crate::model::DOCK_ZONE));
        assert!(view.selected(target).layers.is_empty());
        assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);
        old.timelines.get_mut("Late").unwrap().level = 15;
        let changed = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert_eq!(changed.timelines["Late (2)"], t);
        assert!(!changed.scene_linked("Late (2)"));
        Ok(())
    }

    #[test]
    fn linked_rotation_survives_an_older_desktop_and_binds_approval_to_geometry() -> Result<()> {
        let target = Output::Product(0x028d);
        let mut t = preview(0x028d, 1);
        t.layers[0].change(Kind::Wheel);
        let approval = |t: &Timeline| Startup::fingerprint(target, &saved_playback(t)).unwrap();
        let first = approval(&t);
        t.rotate(target, crate::studio::Orientation::Right);
        assert_ne!(first, approval(&t));
        let rotated = approval(&t);
        t.layers[0].motion.canvas_center = Some([760, 200]);
        assert_ne!(rotated, approval(&t));
        let anchored = approval(&t);
        t.extents.insert(target, [240, 360]);
        assert_ne!(anchored, approval(&t));
        let mut prefs = Preferences::default();
        prefs.timelines.insert("Spin".into(), t.clone());
        let mut game = crate::games::Game::new_link();
        game.scenes.insert(target, "Spin".into());
        prefs.games.insert("game.exe".into(), game);
        let mut old = legacy(&prefs)?;
        assert!(!old.timelines["Spin"].has_orientation());
        assert_eq!(old.timelines["Spin"].layers[0].pixels, t.layers[0].pixels);
        assert!(old.extensions.contains_key(LAYOUTS));
        assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);
        old.timelines.get_mut("Spin").unwrap().level = 90;
        let changed = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert_eq!(changed.timelines["Spin"].level, 90);
        assert_eq!(changed.timelines["Spin (2)"], t);
        assert!(!changed.scene_linked("Spin (2)"));
        Ok(())
    }

    #[test]
    fn new_led_maps_round_trip_without_exposing_pixel_addresses_or_reusing_linked_names()
    -> Result<()> {
        for (model, layout, ids) in [
            (0x1013, 0, &[5, 10, 11][..]),
            (0x0f09, 0, &[5, 26, 27, 28, 29]),
            (0x005c, 0, &[1, 4]),
            (0x021e, 12, &[5]),
            (0x0282, 4, &[5]),
            (0x0282, 12, &[5]),
            (0x02d8, 1, &[5]),
            (0x02d8, 9, &[5]),
            (0x02d8, 12, &[5]),
            (0x02e4, 4, &[5]),
            (0x02f4, 3, &[5]),
            (0x02f4, 4, &[5]),
            (0x02f4, 6, &[5]),
            (0x059f, 0, &[0, 4]),
            (0x05ad, 0, &[0]),
            (0x05b6, 0, &[4]),
            (0x05b9, 0, &[4]),
        ] {
            let target = Output::Product(model);
            let mut t = preview(model, layout);
            let pixels = &mut t.layers[0].pixels.as_mut().unwrap().cells;
            if pixels.len() > 1 {
                pixels.pop_last();
            }
            let mut prefs = Preferences::default();
            prefs.timelines.insert("Arcade".into(), t.clone());
            let mut old = legacy(&prefs)?;
            assert!(old.timelines.is_empty());
            assert!(old.extensions.contains_key(LAYOUTS));
            assert!(!old.extensions.contains_key(PREVIEWS));
            assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);

            let mut game = crate::games::Game::new_link();
            game.scenes.insert(target, "Arcade".into());
            prefs.games.insert("game.exe".into(), game);
            old = legacy(&prefs)?;
            let reserved = &old.timelines["Arcade"];
            assert!(
                reserved
                    .layers
                    .iter()
                    .all(|l| l.target == Some(target) && l.pixels.is_none())
            );
            assert!(ids.iter().all(|&zone| !reserved.uses(zone)));
            assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);

            let mut wave = Layer::new(Kind::Wave, t.length);
            wave.target = Some(Output::Mouse);
            t.layers.push(wave.clone());
            prefs.timelines.insert("Arcade".into(), t.clone());
            old = legacy(&prefs)?;
            assert_eq!(old.timelines["Arcade"].layers, [wave]);
            assert!(Preferences::decode(Some(&serde_json::to_vec(&old)?))? == prefs);
            old.timelines.get_mut("Arcade").unwrap().level = 13;
            let restored = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
            assert_eq!(restored.timelines["Arcade"].level, 13);
            assert_eq!(restored.timelines["Arcade (2)"], t);
            assert!(!restored.scene_linked("Arcade (2)"));
            old.extensions
                .insert(PREVIEWS.into(), old.extensions[LAYOUTS].clone());
            // Two full copies of one scene exclude each other. The first one
            // loads, and the second one stays saved.
            let restored = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
            assert_eq!(restored.timelines["Arcade (2)"], t);
            assert!(restored.extensions.contains_key("set_aside_v1"));
        }
        Ok(())
    }

    #[test]
    fn a_link_never_acquires_a_newly_playable_light_during_upgrade() -> Result<()> {
        for previous_extension in [false, true] {
            let mut prefs = Preferences::default();
            let mut t = preview(0x005c, 0);
            if !previous_extension {
                t.layers[0].pixels = None;
            }
            let mut mouse = Layer::new(Kind::Static, t.length);
            mouse.target = Some(Output::Mouse);
            t.layers.push(mouse.clone());
            let mut game = crate::games::Game::new_link();
            game.scenes.insert(Output::Mouse, "Night".into());
            prefs.games.insert("game.exe".into(), game);
            if previous_extension {
                prefs.timelines.insert("Night".into(), legacy_view(&t));
                prefs.extensions.insert(
                    PREVIEWS.into(),
                    serde_json::json!({
                        "Night":{"timeline":t,"visible_in_legacy":true}
                    }),
                );
            } else {
                prefs.timelines.insert("Night".into(), t.clone());
            }
            let restored = Preferences::decode(Some(&serde_json::to_vec(&prefs)?))?;
            assert_eq!(restored.timelines["Night"].layers, [mouse]);
            assert_eq!(restored.timelines["Night (2)"], t);
            assert!(restored.scene_linked("Night"));
            assert!(!restored.scene_linked("Night (2)"));
            let disk = legacy(&restored)?;
            assert!(Preferences::decode(Some(&serde_json::to_vec(&disk)?))? == restored);
        }
        Ok(())
    }

    #[test]
    fn legacy_desktop_keeps_offline_scenes_without_exposing_unknown_maps() -> Result<()> {
        let mut prefs = Preferences::default();
        prefs.timelines.insert("Day".into(), Timeline::default());
        for (model, id) in [(0x0221, 12), (0x0046, 0), (0x0c00, 0)] {
            prefs
                .timelines
                .insert(format!("{model:04X}"), preview(model, id));
        }
        prefs
            .extensions
            .insert("future".into(), serde_json::json!([1, 2]));
        // First development builds saved these maps inline.
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("desktop.json");
        std::fs::write(&path, serde_json::to_vec(&prefs)?)?;
        assert!(Preferences::read(&path)? == prefs);
        prefs.save(&path, &prefs)?;
        let mut old = legacy(&prefs)?;
        assert_eq!(old.timelines.len(), 1);
        assert_eq!(old.timelines["Day"], prefs.timelines["Day"]);
        assert!(!old.extensions.contains_key(EXTENSION));
        assert!(old.extensions.contains_key(PREVIEWS));
        old.start_in_tray = true;
        std::fs::write(&path, serde_json::to_vec(&old)?)?;
        prefs.start_in_tray = true;
        assert!(Preferences::read(&path)? == prefs);
        // Malformed extension data never loads, and every save keeps it.
        old.extensions.get_mut(PREVIEWS).unwrap()["0221"]["timeline"]["layers"][0]["pixels"]["cells"] =
            serde_json::json!([]);
        let bytes = serde_json::to_vec(&old)?;
        std::fs::write(&path, &bytes)?;
        // The editor still holds what was read before the file changed.
        assert!(prefs.save(&path, &prefs).is_err());
        assert_eq!(std::fs::read(&path)?, bytes);
        let read = Preferences::read(&path)?;
        assert!(!read.timelines.contains_key("0221") && read.timelines.contains_key("0C00"));
        assert!(read.scenes_aside().contains("0221"));
        read.save(&path, &read)?;
        assert!(Preferences::read(&path)? == read);
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(
            saved["set_aside_v1"][0]["value"],
            old.extensions[PREVIEWS]["0221"]
        );
        Ok(())
    }

    #[test]
    fn preview_library_is_editable_and_exported_in_full_but_cannot_be_bound_for_playback()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = eframe::egui::Context::default();
        let mut prefs = Preferences::default();
        let mut t = preview(0x0046, 0);
        prefs.timelines.insert("Offline".into(), t.clone());
        t.layers.push(Layer::new(Kind::Static, t.length));
        prefs.timelines.insert("Mixed".into(), t);
        prefs.save(&dir.path().join("desktop.json"), &Preferences::default())?;
        assert!(legacy(&prefs)?.timelines.is_empty());
        let mut app = crate::ui::App::workspace(&ctx);
        app.test_desktop(&dir);
        assert_eq!(app.timelines(), &prefs.timelines);
        assert!(!app.room_scenes().contains_key("Offline"));
        assert!(app.room_scenes().contains_key("Mixed"));
        assert!(app.startup_lighting().is_empty());
        let path = crate::studio::exchange::export(dir.path(), app.timelines().clone())?;
        let entries = crate::studio::exchange::open(&path)?;
        assert_eq!(entries.len(), 2);
        for entry in entries {
            assert!(!entry.selected);
            assert_eq!(entry.data.as_ref(), prefs.timelines.get(&entry.title));
        }
        Ok(())
    }

    #[test]
    fn a_linked_mixed_scene_keeps_only_the_exact_supported_outputs_on_legacy() -> Result<()> {
        let mut t = preview(0x0221, 12);
        let mut wave = Layer::new(Kind::Wave, t.length);
        wave.target = Some(Output::Mouse);
        wave.mask.insert(4);
        wave.start = 245;
        wave.reverse = true;
        t.layers.push(wave);
        t.positions.insert(Output::Mouse, [340, -80]);
        t.extents.insert(Output::Mouse, [123, 145]);
        let target = Output::Product(0x0226);
        let mut keys = Layer::new(Kind::Static, t.length);
        keys.target = Some(target);
        keys.pixels = Some(layout::Selection {
            layout: 3,
            cells: layout::find(0x0226, 3)
                .unwrap()
                .all()
                .into_iter()
                .take(2)
                .collect(),
        });
        t.layers.push(keys);
        let mut prefs = Preferences::default();
        let content = Startup::fingerprint(Output::Mouse, &saved_playback(&t)).unwrap();
        prefs.startup_lighting.insert(
            Output::Mouse,
            Startup {
                name: "Night".into(),
                scope: StartupScope {
                    endpoint: "test".into(),
                    profile: None,
                    local: false,
                    slot: None,
                },
                content,
            },
        );
        prefs.timelines.insert("Night".into(), t.clone());
        let mut old = legacy(&prefs)?;
        let visible = &old.timelines["Night"];
        assert_eq!(visible.layers, t.layers[1..]);
        assert_eq!(visible.positions, t.positions);
        for output in [Output::Mouse, target] {
            assert_eq!(
                saved_playback(&t).for_output(output),
                saved_playback(visible).for_output(output)
            );
        }
        let loaded = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert!(loaded == prefs);
        let mut renamed = old.clone();
        let renamed_view = renamed.timelines.remove("Night").unwrap();
        renamed.timelines.insert("Sun".into(), renamed_view.clone());
        let renamed = Preferences::decode(Some(&serde_json::to_vec(&renamed)?))?;
        assert_eq!(renamed.timelines["Sun"], renamed_view);
        assert_eq!(renamed.timelines["Night (2)"], t);
        assert!(!renamed.timelines.contains_key("Night"));
        assert!(renamed.startup_lighting.is_empty());
        old.timelines.get_mut("Night").unwrap().level = 63;
        let changed = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert_eq!(changed.timelines["Night"], old.timelines["Night"]);
        assert_eq!(changed.timelines["Night (2)"], t);
        assert!(changed.startup_lighting.is_empty());
        assert!(!changed.scene_linked("Night (2)"));
        assert!(Preferences::decode(Some(&serde_json::to_vec(&legacy(&changed)?)?))? == changed);
        Ok(())
    }

    #[test]
    fn pending_game_suggestions_keep_hidden_scenes_without_claiming_playback() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("desktop.json");
        let mut prefs = Preferences::default();
        let mut spin = preview(0x028d, 1);
        spin.rotate(Output::Product(0x028d), crate::studio::Orientation::Right);
        prefs.timelines.insert("Spin".into(), spin.clone());
        prefs.timelines.insert("Keys".into(), preview(0x0221, 12));
        prefs.imported_games.push(crate::ui::games::ImportedLink {
            program: dir.path().join("game.exe"),
            profiles: Vec::new(),
            scenes: vec!["Keys".into(), "Spin".into(), "Spin (2)".into()],
        });
        prefs.save(&path, &Preferences::default())?;
        assert!(Preferences::read(&path)? == prefs);
        let mut next = prefs.clone();
        next.start_in_tray = !prefs.start_in_tray;
        next.save(&path, &prefs)?;
        assert!(Preferences::read(&path)? == next);

        // An actual game link in the older desktop still owns its name.
        let mut old = legacy(&next)?;
        assert!(old.timelines.is_empty());
        let mut game = crate::games::Game::new_link();
        game.scenes.insert(Output::Mouse, "Spin".into());
        old.games.insert("game.exe".into(), game);
        let loaded = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert_eq!(loaded.timelines["Keys"], prefs.timelines["Keys"]);
        assert!(!loaded.timelines.contains_key("Spin"));
        assert_eq!(loaded.timelines["Spin (3)"], spin);
        assert!(!loaded.scene_linked("Spin (3)"));
        Ok(())
    }

    #[test]
    fn legacy_name_conflicts_and_missing_links_never_retarget_a_hidden_scene() -> Result<()> {
        let mut prefs = Preferences::default();
        let mut t = preview(0x0046, 0);
        t.extents.clear();
        t.ambient = None;
        prefs.timelines.insert("Night".into(), t.clone());
        prefs.timelines.insert("Night (2)".into(), t.clone());
        prefs.timelines.insert("Dock".into(), t.clone());
        let mut old = legacy(&prefs)?;
        assert!(old.timelines.is_empty());
        old.scenes.insert("Night".into(), Default::default());
        let mut game = crate::games::Game::new_link();
        game.scenes.insert(Output::Mouse, "Night (3)".into());
        game.scenes.insert(Output::Dock, "Dock".into());
        old.games.insert("game.exe".into(), game);
        let loaded = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert!(loaded.scenes == old.scenes && loaded.games == old.games);
        assert_eq!(loaded.timelines["Night (2)"], prefs.timelines["Night (2)"]);
        assert_eq!(loaded.timelines["Night (4)"], t);
        assert!(!loaded.timelines.contains_key("Night (3)"));
        assert_eq!(loaded.timelines["Dock (2)"], t);
        assert!(!loaded.timelines.contains_key("Dock"));
        Ok(())
    }

    #[test]
    fn ambient_survives_unrelated_legacy_edits_but_cannot_transfer_to_another_timeline()
    -> Result<()> {
        let mut t = Timeline {
            ambient: Some(Preset {
                region: [5, 8, 98, 75],
                spatial: true,
                rate: Rate::FIVE,
                tuning: Default::default(),
                overlay: None,
            }),
            ..Default::default()
        };
        t.positions.insert(Output::Product(0x226), [0, 0]);
        t.extents.insert(Output::Product(0x226), [300, 95]);
        let mut prefs = Preferences::default();
        prefs.timelines.insert("Sun".into(), t.clone());
        prefs
            .extensions
            .insert("unrelated".into(), serde_json::json!({"future":true}));
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.json");
        prefs.save(&path, &Preferences::default())?;
        assert!(Preferences::read(&path)? == prefs);

        // Simulate the 0.4.0 round trip. It can only see the base scene and
        // keeps all unrecognized desktop fields in its flattened extensions.
        let mut old: Preferences = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert!(!old.timelines["Sun"].has_ambient_settings());
        assert!(old.extensions.contains_key(EXTENSION));
        old.start_in_tray = true;
        let loaded = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert!(loaded.start_in_tray);
        assert_eq!(loaded.timelines["Sun"], t);
        assert_eq!(loaded.extensions, prefs.extensions);
        assert!(!Program::Layers(loaded.timelines["Sun"].clone()).screen());
        old.timelines.get_mut("Sun").unwrap().level = 85;
        let changed = Preferences::decode(Some(&serde_json::to_vec(&old)?))?;
        assert!(!changed.timelines["Sun"].has_ambient_settings());
        assert_eq!(changed.timelines["Sun"].level, 85);
        assert!(
            !changed
                .portable_preferences()?
                .extensions
                .contains_key(EXTENSION)
        );

        // Invalid settings bound to a matching scene never apply, and stay saved.
        let mut invalid = serde_json::to_value(prefs.portable_preferences()?)?;
        invalid[EXTENSION]["Sun"]["preset"]["region"] = serde_json::json!([50, 0, 50, 95]);
        let read = Preferences::decode(Some(&serde_json::to_vec(&invalid)?))?;
        assert!(!read.timelines["Sun"].has_ambient_settings());
        assert_eq!(
            read.extensions["set_aside_v1"][0]["value"],
            invalid[EXTENSION]["Sun"]
        );
        Ok(())
    }
}
