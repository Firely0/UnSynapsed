//! Choose one profile per input device. Keep the first keyboard in the
//! existing field, including when a user removes it and keeps a keypad.
use super::*;
use crate::games::LocalKeys;

fn pick(
    ui: &mut Ui,
    id: (&str, usize),
    label: &str,
    current: &mut Option<LocalKeys>,
    profiles: &[&LocalKeys],
) {
    if profiles.is_empty() && current.is_none() {
        return;
    }
    let title = |k: &LocalKeys| format!("{} · {}", device_name(k.model), k.profile);
    ui.label(label);
    ComboBox::from_id_salt(("game-local", id))
        .width(320.0f32.min(ui.available_width()))
        .truncate()
        .selected_text(current.as_ref().map_or_else(|| tr("None").into(), title))
        .show_ui(ui, |ui| {
            ui.selectable_value(current, None, tr("None"));
            for &profile in profiles {
                ui.selectable_value(current, Some(profile.clone()), title(profile));
            }
        });
}

fn available<'a>(
    profiles: &'a [LocalKeys],
    assigned: &BTreeSet<u16>,
    current: Option<&LocalKeys>,
) -> Vec<&'a LocalKeys> {
    profiles
        .iter()
        .filter(|key| {
            !assigned.contains(&key.model) || current.is_some_and(|k| k.model == key.model)
        })
        .collect()
}

pub(super) fn show(
    ui: &mut Ui,
    rule: &mut Game,
    keyboards: &[LocalKeys],
    mice: &[LocalKeys],
    lights: &[lighting::Choices],
) -> bool {
    let mut changed = false;
    let mut assigned = rule
        .local_inputs()
        .map(|k| k.model)
        .collect::<BTreeSet<_>>();
    let mut rows = rule
        .keyboard_inputs()
        .cloned()
        .map(Some)
        .collect::<Vec<_>>();
    rows.push(None);
    for (index, row) in rows.iter_mut().enumerate() {
        let old = row.clone();
        let options = available(keyboards, &assigned, old.as_ref());
        let label = if index != 0 && old.is_none() {
            tr("Add keyboard or keypad")
        } else {
            tr("Keyboard or keypad")
        };
        pick(ui, ("keyboard", index), label, row, &options);
        if *row != old {
            if let Some(key) = &old {
                assigned.remove(&key.model);
            }
            if let Some(key) = row.as_ref() {
                assigned.insert(key.model);
            }
            lighting::follow_selection(lights, rule, old.as_ref(), row.as_ref());
            changed = true;
        }
    }
    if changed {
        rule.set_keyboards(rows.into_iter().flatten());
    }
    let mut mouse = rule.mouse.clone();
    let options = available(mice, &assigned, mouse.as_ref());
    pick(ui, ("mouse", 0), tr("Mouse"), &mut mouse, &options);
    if mouse != rule.mouse {
        let old = rule.mouse.take();
        lighting::follow_selection(lights, rule, old.as_ref(), mouse.as_ref());
        rule.mouse = mouse;
        rule.local_dpi = false;
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extra_row_excludes_all_picked_models_and_an_existing_row_can_change_profiles() {
        let key = |model, profile: &str| LocalKeys {
            model,
            profile: profile.into(),
        };
        let profiles = [
            key(0x203, "A"),
            key(0x203, "B"),
            key(0x22b, "Pad"),
            key(0x244, "Pad"),
        ];
        let assigned = BTreeSet::from([0x203, 0x22b]);
        assert_eq!(available(&profiles, &assigned, None), [&profiles[3]]);
        assert_eq!(
            available(&profiles, &assigned, Some(&profiles[0])),
            [&profiles[0], &profiles[1], &profiles[3]]
        );
    }
}
