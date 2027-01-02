//! A saved item this version can't read must not take the whole file down.
//! It moves to a key of its own, out of every list a device, game or shortcut
//! reads from. Unknown keys survive every save, restore and older version, so
//! nothing is lost. Each new version tries to put the lighting back once.
//! Everything else can allow input, playback or device access, so it waits for
//! the user to set it up again.
use super::scene_options::{EXTENSION, LAYOUTS, PREVIEWS};
use super::*;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const KEY: &str = "set_aside_v1";
const STARTUP: &str = "startup_lighting";
const LIGHTING: &[&str] = &["scenes", "timelines", EXTENSION, PREVIEWS, LAYOUTS];

// Scenes come before everything that belongs to one. Permissions, opt-outs
// and audio settings are missing on purpose. Without them the app could do
// more than the user allowed, so they still reject the file.
const MAPS: &[&str] = &[
    "scenes",
    "timelines",
    EXTENSION,
    PREVIEWS,
    LAYOUTS,
    STARTUP,
    "games",
    "local_playback",
    "media_rows",
    "active_profiles",
    "device_restore",
    "headset_restore",
    "room",
    "tested_switches",
];
const LISTS: &[&str] = &["global", "speaker_pairs", "mouse_settings"];

#[derive(Serialize, Deserialize)]
struct Item {
    section: String,
    /// Map entry name or fixed shortcut slot. Variable-length lists have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    /// The version that could not use it.
    version: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    seen: bool,
    value: Value,
}

impl Item {
    fn new(section: &str, key: Option<String>, value: Value) -> Self {
        Self {
            // A save writes the current name of a renamed section.
            section: match section {
                "headset_restore" => "device_restore",
                name => name,
            }
            .into(),
            key,
            version: crate::update::CURRENT.into(),
            seen: false,
            value,
        }
    }
    fn is(&self, section: &str, key: &str) -> bool {
        self.section == section && self.key.as_deref() == Some(key)
    }
    /// Lets this scene start with the app.
    fn approves(&self, scene: &str) -> bool {
        self.section == STARTUP && self.value["name"] == scene
    }
}

/// None if another version saved them in a way this one can't read.
fn items(saved: Option<&Value>) -> Option<Vec<Item>> {
    saved.map_or(Some(Vec::new()), |v| Vec::deserialize(v).ok())
}

impl Preferences {
    fn set_aside(&self) -> Vec<Item> {
        items(self.extensions.get(KEY)).unwrap_or_default()
    }

    /// Tell the user about each item once, not at every start.
    pub(super) fn note_items_aside(&mut self) -> bool {
        let mut new = false;
        self.edit_aside(|aside| {
            for item in aside.iter_mut() {
                new |= !std::mem::replace(&mut item.seen, true);
            }
        });
        new
    }

    /// Lighting names stay taken, so a later version can put the scene back.
    pub(super) fn scenes_aside(&self) -> BTreeSet<String> {
        self.set_aside()
            .into_iter()
            .filter(|i| {
                ["scenes", "timelines", PREVIEWS, LAYOUTS].contains(&i.section.as_str())
                    && i.key
                        .as_ref()
                        .is_some_and(|k| !self.timelines.contains_key(k))
            })
            .filter_map(|i| i.key)
            .collect()
    }

    /// A new choice for this device also replaces the approval that waits for
    /// its scene. It must not come back after the user turned it off.
    pub(super) fn forget_startup_aside(&mut self, target: crate::studio::Output) {
        let target = serde_json::to_value(target).ok();
        let target = target.as_ref().and_then(Value::as_str);
        self.edit_aside(|aside| {
            aside.retain(|i| i.section != STARTUP || i.key.as_deref() != target);
        });
    }

    /// The parts of a playable scene that wait follow its new name. Removing
    /// the scene removes them too.
    pub(super) fn retarget_aside(&mut self, old: &str, new: Option<&str>) {
        self.edit_aside(|aside| {
            // A different scene waits under this name, with its own approval.
            if aside.iter().any(|i| i.is("timelines", old)) {
                return;
            }
            aside.retain_mut(|i| {
                if [EXTENSION, PREVIEWS, LAYOUTS].iter().any(|s| i.is(s, old)) {
                    i.key = new.map(str::to_owned);
                    new.is_some()
                } else if i.approves(old) {
                    i.value["name"] = new.into();
                    new.is_some()
                } else {
                    true
                }
            });
        });
    }

    fn edit_aside(&mut self, edit: impl FnOnce(&mut Vec<Item>)) {
        let Some(mut aside) = self.extensions.get(KEY).and_then(|v| items(Some(v))) else {
            return;
        };
        edit(&mut aside);
        if aside.is_empty() {
            self.extensions.remove(KEY);
        } else if let Ok(value) = serde_json::to_value(aside) {
            self.extensions.insert(KEY.into(), value);
        }
    }
}

/// Read the file and set aside only what can't be read.
pub(super) fn read(bytes: &[u8]) -> Result<Preferences> {
    let all = Preferences::parse(bytes);
    if all.as_ref().is_ok_and(|p| {
        p.set_aside()
            .iter()
            .all(|i| i.version == crate::update::CURRENT)
    }) {
        return all;
    }
    match sort(bytes) {
        Some(rest) => Preferences::parse(&rest).or(all),
        None => all,
    }
}

fn sort(bytes: &[u8]) -> Option<Vec<u8>> {
    let Value::Object(mut file) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    // The format of another schema is unknown. Leave that file alone.
    if file
        .get("schema_version")
        .is_some_and(|v| v.as_u64() != Some(1))
    {
        return None;
    }
    let mut waiting = items(file.get(KEY))?;
    let mut aside = Vec::new();
    repair_shortcuts(&mut file, &mut aside);
    for &section in MAPS {
        sort_map(&mut file, section, &mut aside);
    }
    for &section in LISTS {
        sort_list(&mut file, section, &mut aside);
    }
    hold_approvals(&mut file, &mut aside);
    let before = held_scenes(waiting.iter());
    for &section in LIGHTING {
        waiting.retain(|item| {
            item.section != section
                || item.version == crate::update::CURRENT
                || !put_back(&mut file, item)
        });
    }
    // An approval belongs to one exact scene. It returns with that scene, or
    // not at all. `Preferences::parse` checks that the scene is unchanged.
    let held = held_scenes(aside.iter().chain(&waiting));
    waiting.retain(|item| {
        let returned = before.difference(&held).any(|scene| item.approves(scene));
        if returned {
            put_back(&mut file, item);
        }
        !returned
    });
    for mut item in waiting {
        item.version = crate::update::CURRENT.into();
        aside.push(item);
    }
    if aside.is_empty() {
        file.remove(KEY);
    } else {
        file.insert(KEY.into(), serde_json::to_value(aside).ok()?);
    }
    serde_json::to_vec(&file).ok()
}

/// Number shortcuts are positional. Removing an entry would change every
/// shortcut after it. Use only that slot's default, preserving the raw value.
fn repair_shortcuts(file: &mut Map<String, Value>, aside: &mut Vec<Item>) {
    let Some(Value::Array(pages)) = file.get_mut("pages") else {
        return;
    };
    let defaults = Preferences::default().pages;
    if pages.len() != defaults.len() {
        return;
    }
    for (index, value) in pages.iter_mut().enumerate() {
        if !value
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .is_some_and(known_destination)
        {
            let original = std::mem::replace(value, Value::from(defaults[index]));
            aside.push(Item::new("pages", Some(index.to_string()), original));
        }
    }
}

/// Scenes that are not complete without an item that waits.
fn held_scenes<'a>(aside: impl Iterator<Item = &'a Item>) -> BTreeSet<String> {
    aside
        .filter(|i| LIGHTING[1..].contains(&i.section.as_str()))
        .filter_map(|i| i.key.clone())
        .collect()
}

/// The approval of a scene that waits would count as an orphan and be dropped.
fn hold_approvals(file: &mut Map<String, Value>, aside: &mut Vec<Item>) {
    let held = held_scenes(aside.iter());
    let Some(Value::Object(all)) = file.get_mut(STARTUP) else {
        return;
    };
    for (key, value) in std::mem::take(all) {
        if value["name"]
            .as_str()
            .is_some_and(|name| held.contains(name))
        {
            aside.push(Item::new(STARTUP, Some(key), value));
        } else {
            all.insert(key, value);
        }
    }
}

fn sort_map(file: &mut Map<String, Value>, section: &str, aside: &mut Vec<Item>) {
    let Some(Value::Object(all)) = file.get(section).cloned() else {
        return;
    };
    // The options of a scene would be dropped if they loaded without it.
    let waits = |key: &String| {
        section == EXTENSION
            && aside
                .iter()
                .any(|i| i.section == "timelines" && i.key.as_ref() == Some(key))
    };
    if !all.keys().any(waits) && usable(file, section, Value::Object(all.clone())) {
        return;
    }
    let mut good = Map::new();
    let mut bad = Vec::new();
    for (key, value) in all {
        let alone = Map::from_iter([(key.clone(), value.clone())]);
        if !waits(&key) && usable(file, section, Value::Object(alone)) {
            good.insert(key, value);
        } else {
            bad.push(Item::new(section, Some(key), value));
        }
    }
    aside.extend(bad);
    file.insert(section.into(), Value::Object(good));
}

fn sort_list(file: &mut Map<String, Value>, section: &str, aside: &mut Vec<Item>) {
    let Some(Value::Array(all)) = file.get(section).cloned() else {
        return;
    };
    if usable(file, section, Value::Array(all.clone())) {
        return;
    }
    // Two entries can also exclude each other. The first one stays.
    let mut good = Vec::new();
    for value in all {
        good.push(value);
        if !usable(file, section, Value::Array(good.clone())) {
            aside.extend(good.pop().map(|value| Item::new(section, None, value)));
        }
    }
    file.insert(section.into(), Value::Array(good));
}

/// Anything saved since under the same name wins.
fn put_back(file: &mut Map<String, Value>, item: &Item) -> bool {
    let section = item.section.as_str();
    let Some(key) = &item.key else {
        return false;
    };
    if section == EXTENSION
        && file
            .get("timelines")
            .is_none_or(|scenes| scenes.get(key).is_none())
    {
        return false;
    }
    let Value::Object(mut all) = file
        .get(section)
        .cloned()
        .unwrap_or_else(|| Map::new().into())
    else {
        return false;
    };
    if all.contains_key(key) {
        return false;
    }
    all.insert(key.clone(), item.value.clone());
    let next = Value::Object(all);
    let fits = usable(file, section, next.clone());
    if fits {
        file.insert(section.into(), next);
    }
    fits
}

/// Would these items load on their own? This runs the same checks as the whole
/// file, so a new check in `Preferences::parse` applies here as well.
fn usable(file: &Map<String, Value>, section: &str, items: Value) -> bool {
    let related = match section {
        "timelines" => Some("scenes"),
        EXTENSION => Some("timelines"),
        LAYOUTS => Some(PREVIEWS),
        "global" => Some("mixer"),
        _ => None,
    };
    let mut small = Map::new();
    if let Some((name, value)) = related.and_then(|name| file.get_key_value(name)) {
        small.insert(name.clone(), value.clone());
    }
    small.insert(section.into(), items);
    serde_json::to_vec(&small).is_ok_and(|bytes| Preferences::parse(&bytes).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(file: &Value) -> Result<Preferences> {
        Preferences::decode(Some(&serde_json::to_vec(file)?))
    }

    // One playable scene, and one for lights that no version has.
    fn saved() -> Result<Value> {
        let mut prefs = Preferences::default();
        let mut layer = crate::studio::Layer::new(crate::studio::Kind::Static, 4000);
        layer.target = Some(crate::studio::Output::Mouse);
        let scene = crate::studio::Timeline {
            length: 4000,
            layers: vec![layer],
            ..Default::default()
        };
        prefs.timelines.insert("Mouse".into(), scene);
        prefs.welcome_complete = true;
        prefs.scenes.insert("Day".into(), Light::default());
        let mut file = serde_json::to_value(&prefs)?;
        let mut keys = file["timelines"]["Mouse"].clone();
        keys["layers"][0]["target"] = json!("Product-029F");
        keys["layers"][0]["pixels"] = json!({"layout": 200, "cells": [60000]});
        file["timelines"]["Keys"] = keys;
        Ok(file)
    }

    #[test]
    fn an_obsolete_destination_preserves_the_other_numbered_shortcuts() -> Result<()> {
        let mut prefs = Preferences::default();
        prefs.pages[0] = Screen::Settings as usize;
        prefs.pages[3] = product_shortcut(NAGA_V2);
        prefs.pages[8] = Screen::AboutSettings as usize;
        prefs.welcome_complete = true;
        let mut file = serde_json::to_value(&prefs)?;
        file["pages"][2] = json!(21);
        file["pages"][6] = json!({"future": true});
        assert!(Preferences::parse(&serde_json::to_vec(&file)?).is_err());
        let mut loaded = decode(&file)?;
        assert!(loaded.welcome_complete);
        assert_eq!(loaded.pages, prefs.pages);
        loaded.hide_notices = true;
        let again = decode(&serde_json::to_value(&loaded)?)?;
        assert_eq!(again.pages, prefs.pages);
        let aside = again.set_aside();
        assert_eq!(aside.len(), 2);
        assert!(aside[0].is("pages", "2") && aside[0].value == file["pages"][2]);
        assert!(aside[1].is("pages", "6") && aside[1].value == file["pages"][6]);
        file["pages"].as_array_mut().unwrap().pop();
        assert!(decode(&file).is_err());
        Ok(())
    }

    #[test]
    fn one_unreadable_scene_waits_and_every_save_keeps_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("desktop.json");
        let original = saved()?;
        assert!(Preferences::parse(&serde_json::to_vec(&original)?).is_err());
        std::fs::write(&path, serde_json::to_vec_pretty(&original)?)?;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.test_desktop(&dir);
        assert!(!app.devices.desktop_unavailable);
        let prefs = &app.desk.prefs.data;
        assert!(prefs.manage_lighting && prefs.welcome_complete);
        // Everything that plays, links or exports a scene reads this list.
        assert_eq!(prefs.timelines.keys().collect::<Vec<_>>(), ["Mouse"]);
        assert!(prefs.scene_name_taken("Keys"));
        assert!(prefs.scenes_aside().contains("Keys"));
        for hidden in [true, false] {
            let mut next = app.desk.prefs.data.clone();
            next.hide_notices = hidden;
            assert!(app.store_preferences(next));
            let file: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
            assert_eq!(file["hide_notices"], hidden);
            assert_eq!(file[KEY][0]["value"], original["timelines"]["Keys"]);
            assert!(decode(&file)? == app.desk.prefs.data);
        }
        Ok(())
    }

    #[test]
    fn unreadable_shortcuts_games_and_playback_are_set_aside_alone() -> Result<()> {
        let link = |action: Value| json!({"chord": {"usage": 4, "mods": 1}, "action": action, "enabled": true});
        let playback = json!({"buttons": {}, "paused": true});
        let mut file = saved()?;
        file["scenes"]["Odd"] = json!({"effect": 250, "rgb": [1, 2, 3]});
        file["local_playback"] = json!({"555": playback.clone(), "99999": playback});
        file["games"] = json!({"broken.exe": {"title": 5}});
        // The second link repeats the keys of the first. The third is unknown.
        file["global"] = json!([
            link(json!({"Room": "Up"})),
            link(json!({"Room": "Down"})),
            link(json!({"Teleport": 1}))
        ]);
        let prefs = decode(&file)?;
        assert_eq!(prefs.scenes.keys().collect::<Vec<_>>(), ["Day"]);
        assert_eq!(prefs.local_playback.keys().collect::<Vec<_>>(), [&555]);
        assert!(prefs.games.is_empty());
        assert_eq!(prefs.global.len(), 1);
        let aside = prefs.set_aside();
        for (section, key, value) in [
            ("scenes", Some("Odd"), &file["scenes"]["Odd"]),
            ("timelines", Some("Keys"), &file["timelines"]["Keys"]),
            (
                "local_playback",
                Some("99999"),
                &file["local_playback"]["99999"],
            ),
            ("games", Some("broken.exe"), &file["games"]["broken.exe"]),
            ("global", None, &file["global"][1]),
            ("global", None, &file["global"][2]),
        ] {
            assert!(
                aside
                    .iter()
                    .any(|i| i.section == section && i.key.as_deref() == key && i.value == *value),
                "{section}"
            );
        }
        assert_eq!(aside.len(), 6);
        // Freeing the keys does not add a shortcut behind the user's back.
        let mut next = prefs;
        next.global.clear();
        assert!(decode(&serde_json::to_value(&next)?)? == next);
        Ok(())
    }

    #[test]
    fn a_new_version_puts_back_what_it_can_read_again() -> Result<()> {
        let mut file = saved()?;
        let good = file["timelines"]["Mouse"].clone();
        let bad = file["timelines"]["Keys"].take();
        file["timelines"].as_object_mut().unwrap().remove("Keys");
        let item = |key: &str, value: &Value| json!({"section": "timelines", "key": key, "version": "0.0.1", "value": value});
        file[KEY] = json!([item("Back", &good), item("Keys", &bad), item("Mouse", &bad)]);
        let prefs = decode(&file)?;
        assert_eq!(
            prefs.timelines.keys().collect::<Vec<_>>(),
            ["Back", "Mouse"]
        );
        assert!(prefs.timelines["Back"] == prefs.timelines["Mouse"]);
        let aside = prefs.set_aside();
        assert_eq!(aside.len(), 2);
        assert!(aside.iter().all(|i| i.version == crate::update::CURRENT));
        // The name of a scene saved since is not listed a second time.
        assert_eq!(
            prefs.scenes_aside().into_iter().collect::<Vec<_>>(),
            ["Keys"]
        );
        assert!(decode(&serde_json::to_value(&prefs)?)? == prefs);
        Ok(())
    }

    fn approval(scene: &str, t: &Value) -> Result<Value> {
        let t: crate::studio::Timeline = serde_json::from_value(t.clone())?;
        let target = crate::studio::Output::Mouse;
        Ok(serde_json::to_value(Startup {
            name: scene.into(),
            scope: crate::ui::studio::StartupScope {
                endpoint: "test".into(),
                profile: None,
                local: false,
                slot: None,
            },
            content: Startup::fingerprint(target, &crate::studio::Program::Layers(t)).unwrap(),
        })?)
    }

    #[test]
    fn a_startup_approval_waits_for_its_exact_scene() -> Result<()> {
        let target = crate::studio::Output::Mouse;
        let mut file = saved()?;
        let good = file["timelines"]["Mouse"].clone();
        file[STARTUP] = json!({"Mouse": approval("Keys", &good)?});
        let prefs = decode(&file)?;
        assert!(prefs.startup_lighting.is_empty());
        assert!(
            prefs
                .set_aside()
                .iter()
                .any(|i| i.is(STARTUP, "Mouse") && i.value == file[STARTUP]["Mouse"])
        );
        let stored = serde_json::to_value(&prefs)?;
        assert!(decode(&stored)? == prefs);

        // A later version reads the scene, or a changed scene of that name.
        let later = |prefs: &Preferences, scene: &Value| -> Result<Preferences> {
            let mut file = serde_json::to_value(prefs)?;
            for item in file[KEY].as_array_mut().unwrap() {
                item["version"] = json!("0.0.1");
                if item["section"] == "timelines" {
                    item["value"] = scene.clone();
                }
            }
            decode(&file)
        };
        let back = later(&prefs, &good)?;
        assert_eq!(back.startup_lighting[&target].name, "Keys");
        assert!(back.set_aside().is_empty());
        let mut changed = good.clone();
        changed["level"] = json!(99);
        let back = later(&prefs, &changed)?;
        assert!(back.timelines.contains_key("Keys"));
        assert!(back.startup_lighting.is_empty() && back.set_aside().is_empty());

        // Turning startup off also ends the approval that waits.
        let mut off = prefs.clone();
        off.forget_startup_aside(target);
        let back = later(&off, &good)?;
        assert!(back.timelines.contains_key("Keys"));
        assert!(back.startup_lighting.is_empty());
        Ok(())
    }

    #[test]
    fn what_waits_for_a_scene_follows_its_rename_and_removal() -> Result<()> {
        for section in [PREVIEWS, LAYOUTS] {
            let mut file = saved()?;
            let t = file["timelines"]["Mouse"].clone();
            file["timelines"].as_object_mut().unwrap().remove("Keys");
            file[section] = json!({"Mouse": {"future": true}});
            file[STARTUP] = json!({"Mouse": approval("Mouse", &t)?});
            let mut prefs = decode(&file)?;
            // The part that older versions show is still there.
            assert!(prefs.timelines.contains_key("Mouse"));
            assert!(prefs.startup_lighting.is_empty());
            assert_eq!(prefs.set_aside().len(), 2);
            prefs.retarget_aside("Other", None);
            prefs.retarget_aside("Mouse", Some("Desk"));
            let aside = prefs.set_aside();
            assert!(aside.iter().any(|i| i.is(section, "Desk")));
            assert!(aside.iter().any(|i| i.approves("Desk")));
            prefs.retarget_aside("Desk", None);
            assert!(!prefs.extensions.contains_key(KEY));
        }
        Ok(())
    }

    #[test]
    fn only_lighting_returns_without_the_user() -> Result<()> {
        let playback = json!({"buttons": {}, "paused": true});
        let link =
            json!({"chord": {"usage": 4, "mods": 1}, "action": {"Room": "Up"}, "enabled": true});
        let item = |section: &str, key: Option<&str>, value: &Value| {
            let mut item = json!({"section": section, "version": "0.0.1", "value": value});
            if let Some(key) = key {
                item["key"] = json!(key);
            }
            item
        };
        let mut file = serde_json::to_value(Preferences::default())?;
        file[KEY] = json!([
            item(
                "scenes",
                Some("Day"),
                &serde_json::to_value(Light::default())?
            ),
            item("local_playback", Some("555"), &playback),
            item("room", Some("light"), &json!({})),
            item("games", Some("game.exe"), &json!({})),
            item("global", None, &link)
        ]);
        let prefs = decode(&file)?;
        assert!(prefs.scenes.contains_key("Day"));
        assert!(prefs.local_playback.is_empty() && prefs.room.is_empty());
        assert!(prefs.games.is_empty() && prefs.global.is_empty());
        assert_eq!(prefs.set_aside().len(), 4);
        Ok(())
    }

    #[test]
    fn the_notice_shows_once() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("desktop.json"),
            serde_json::to_vec(&saved()?)?,
        )?;
        let ctx = Context::default();
        let start = || {
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            assert!(app.desk.message.is_none());
            assert!(app.desk.prefs.data.scenes_aside().contains("Keys"));
            app.msg.contains("saved items")
        };
        assert!(start());
        assert!(!start());
        Ok(())
    }

    #[test]
    fn an_unknown_list_of_set_aside_items_is_never_overwritten() -> Result<()> {
        let mut file = serde_json::to_value(Preferences::default())?;
        file[KEY] = json!({"future": []});
        assert_eq!(decode(&file)?.extensions[KEY], file[KEY]);
        file["games"] = json!({"broken.exe": {"title": 5}});
        assert!(decode(&file).is_err());
        Ok(())
    }

    #[test]
    fn permissions_opt_outs_and_other_schemas_still_reject_the_file() -> Result<()> {
        for (key, value) in [
            ("lighting_excluded", json!(["029f"])),
            ("gaming_fullscreen_folders", json!(["relative"])),
            ("schema_version", json!(2)),
        ] {
            let mut file = saved()?;
            file[key] = value;
            assert!(decode(&file).is_err(), "{key}");
        }
        Ok(())
    }
}
