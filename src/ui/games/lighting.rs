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

#[derive(Clone, PartialEq, Eq)]
enum Source {
    None,
    Profile(String),
    Scene(String),
}
impl Source {
    fn label(&self) -> String {
        match self {
            Self::None => tr("None").into(),
            Self::Profile(name) => trf!("Profile · {0}", name),
            Self::Scene(name) => trf!("Scene · {0}", name),
        }
    }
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

pub(super) fn show(ui: &mut Ui, choices: &[Choices], rule: &mut Game) {
    if choices.is_empty() {
        return;
    }
    ui.separator();
    overline(ui, tr("LIGHTING"));
    caption(
        ui,
        tr(
            "Choose device profile lighting or a Studio scene. None leaves that device alone. Previous lighting returns when the link ends.",
        ),
    );
    for c in choices {
        let t = c.target;
        let mut selected = if let Some(name) = rule.profile_lighting.get(&t) {
            Source::Profile(name.clone())
        } else if let Some(name) = rule.scenes.get(&t) {
            Source::Scene(name.clone())
        } else {
            Source::None
        };
        let mut items = vec![Source::None];
        items.extend(c.profiles.iter().cloned().map(Source::Profile));
        items.extend(c.scenes.iter().cloned().map(Source::Scene));
        let label = if items.contains(&selected) {
            selected.label()
        } else {
            trf!("{0} · Unavailable", selected.label())
        };
        ui.label(c.label);
        ComboBox::from_id_salt(("scene", t))
            .width(ui.available_width())
            .truncate()
            .selected_text(label)
            .show_ui(ui, |ui| {
                for item in items {
                    let label = item.label();
                    ui.selectable_value(&mut selected, item, label);
                }
            });
        rule.scenes.remove(&t);
        rule.profile_lighting.remove(&t);
        match selected {
            Source::Profile(name) => {
                rule.profile_lighting.insert(t, name);
            }
            Source::Scene(name) => {
                rule.scenes.insert(t, name);
            }
            Source::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
