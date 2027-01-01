//! Lighting-only devices can follow an application without any input link.
//! A named Studio scene and a device profile with the same name are distinct.
use super::*;
use crate::{games::LocalKeys, studio::Output};

pub(super) struct Choices {
    pub(super) target: Output,
    pub(super) label: &'static str,
    pub(super) profiles: Vec<String>,
    pub(super) scenes: Vec<String>,
}

pub(super) fn choices(app: &App, rule: &Game) -> Vec<Choices> {
    let scenes = app.room_scenes();
    let mut outputs = app.scene_outputs();
    outputs.extend(
        rule.scenes
            .keys()
            .chain(rule.profile_lighting.keys())
            .copied(),
    );
    let mut result = Vec::new();
    for target in outputs {
        let linked =
            rule.scenes.contains_key(&target) || rule.profile_lighting.contains_key(&target);
        let present = target.dedicated().map_or_else(
            || app.can_play_target(target),
            |t| app.has_profile_target(t),
        );
        if !present && !linked {
            continue;
        }
        let mut profiles: Vec<String> = match target {
            Output::Product(model) => app
                .library
                .products
                .get(&model)
                .into_iter()
                .flat_map(|set| set.entries.keys())
                .cloned()
                .collect(),
            _ => app
                .library
                .profiles
                .iter()
                .filter(|p| Some(p.target) == target.dedicated())
                .map(|p| p.name.clone())
                .collect(),
        };
        profiles.retain(|name| app.lighting_profile(target, name).is_some());
        let names: Vec<_> = scenes
            .iter()
            .filter(|(_, p)| app.scene_supported(p, target))
            .map(|(name, _)| name.clone())
            .collect();
        if linked || !profiles.is_empty() || !names.is_empty() {
            result.push(Choices {
                target,
                label: target.dedicated().map_or_else(
                    || studio::output_name(target),
                    |t| app.profile_device_name(t),
                ),
                profiles,
                scenes: names,
            });
        }
    }
    result
}

/// Selecting an input profile suggests its supported lighting in the same
/// dialog. Leave a previously chosen scene, different profile or None alone.
pub(super) fn follow_selection(
    choices: &[Choices],
    game: &mut Game,
    old: Option<&LocalKeys>,
    next: Option<&LocalKeys>,
) {
    if old == next {
        return;
    }
    if let Some(old) = old {
        let target = Output::model(old.model);
        if game.profile_lighting.get(&target) == Some(&old.profile) {
            game.profile_lighting.remove(&target);
        } else if next.is_some_and(|key| key.model == old.model) {
            return;
        }
    }
    if let Some(key) = next {
        let target = Output::model(key.model);
        if !game.scenes.contains_key(&target)
            && choices
                .iter()
                .any(|c| c.target == target && c.profiles.contains(&key.profile))
        {
            game.profile_lighting
                .entry(target)
                .or_insert_with(|| key.profile.clone());
        }
    }
}

/// Separate selectors share the existing mutually exclusive storage. Merely
/// opening a card (including a missing scene) never changes either field.
fn select_light(rule: &mut Game, target: Output, scene: bool, selected: Option<String>) {
    if scene {
        rule.scenes.remove(&target);
        if let Some(name) = selected {
            rule.profile_lighting.remove(&target);
            rule.scenes.insert(target, name);
        }
    } else {
        rule.profile_lighting.remove(&target);
        if let Some(name) = selected {
            rule.scenes.remove(&target);
            rule.profile_lighting.insert(target, name);
        }
    }
}

pub(super) fn show_model(ui: &mut Ui, c: &Choices, rule: &mut Game) {
    for (scene, label, names) in [
        (false, "Lighting", &c.profiles),
        (true, "Studio", &c.scenes),
    ] {
        let old = if scene {
            rule.scenes.get(&c.target)
        } else {
            rule.profile_lighting.get(&c.target)
        }
        .cloned();
        if old.is_none() && names.is_empty() {
            continue;
        }
        let mut selected = old.clone();
        let title = old.as_ref().map_or_else(
            || tr("None").to_owned(),
            |name| {
                if names.contains(name) {
                    name.clone()
                } else {
                    trf!("{0} · Unavailable", name)
                }
            },
        );
        ui.label(tr(label));
        ComboBox::from_id_salt(("game-lighting", c.target, scene))
            .width(ui.available_width().max(1.))
            .truncate()
            .selected_text(title)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, tr("None"));
                for name in names {
                    ui.selectable_value(&mut selected, Some(name.clone()), name);
                }
            });
        if selected != old {
            select_light(rule, c.target, scene, selected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_lighting_and_studio_remain_exclusive_without_touching_siblings() {
        let mut game = Game::new_link();
        let target = Output::Product(0xa7);
        let other = Output::Mouse;
        game.profile_lighting.insert(other, "Other".into());
        select_light(&mut game, target, false, Some("Profile".into()));
        select_light(&mut game, target, true, Some("Scene".into()));
        assert!(!game.profile_lighting.contains_key(&target));
        assert_eq!(game.scenes[&target], "Scene");
        select_light(&mut game, target, false, None);
        assert_eq!(game.scenes[&target], "Scene");
        select_light(&mut game, target, false, Some("Profile".into()));
        assert!(!game.scenes.contains_key(&target));
        assert_eq!(game.profile_lighting[&other], "Other");
    }
    #[test]
    fn lighting_follows_new_profiles_but_keeps_previous_none_and_scene_choices() {
        let model = 0xa7;
        let target = Output::Product(model);
        let choices = [Choices {
            target,
            label: "Mouse",
            profiles: vec!["One".into(), "Two".into()],
            scenes: vec!["One".into()],
        }];
        let key = |name: &str| LocalKeys {
            model,
            profile: name.into(),
        };
        let mut game = Game {
            mouse: Some(key("One")),
            ..Game::new_link()
        };
        follow_selection(&choices, &mut game, None, Some(&key("One")));
        assert_eq!(game.profile_lighting[&target], "One");
        game.mouse = Some(key("Two"));
        follow_selection(&choices, &mut game, Some(&key("One")), Some(&key("Two")));
        assert_eq!(game.profile_lighting[&target], "Two");
        game.profile_lighting.clear();
        game.mouse = Some(key("One"));
        follow_selection(&choices, &mut game, Some(&key("Two")), Some(&key("One")));
        assert!(game.profile_lighting.is_empty());
        game.scenes.insert(target, "One".into());
        follow_selection(&choices, &mut game, None, Some(&key("One")));
        assert!(game.profile_lighting.is_empty());
        assert_eq!(game.scenes[&target], "One");
    }
}
