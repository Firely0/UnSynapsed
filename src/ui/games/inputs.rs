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
        .width(ui.available_width().max(1.))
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
            !assigned.contains(&key.device_model())
                || current.is_some_and(|k| k.device_model() == key.device_model())
        })
        .collect()
}

/// A card edits only one model. Never remove another mouse or keyboard
/// to make room for a new choice. Slot conflicts must be removed explicitly.
pub(super) fn show_model(
    ui: &mut Ui,
    model: u16,
    rule: &mut Game,
    keyboards: &[LocalKeys],
    mice: &[LocalKeys],
    lights: &[lighting::Choices],
) -> bool {
    let old_keyboard = rule
        .keyboard_inputs()
        .find(|k| k.device_model() == model)
        .cloned();
    let old_mouse = rule
        .mouse
        .as_ref()
        .filter(|k| k.device_model() == model)
        .cloned();
    let assigned = rule
        .local_inputs()
        .map(LocalKeys::device_model)
        .collect::<BTreeSet<_>>();
    let keys: Vec<_> = available(keyboards, &assigned, old_keyboard.as_ref())
        .into_iter()
        .filter(|k| k.device_model() == model)
        .collect();
    let mouse_keys: Vec<_> = mice.iter().filter(|k| k.device_model() == model).collect();
    let mut changed = false;
    let blocked = rule.devices.contains_key(&model);
    let mut keyboard = old_keyboard.clone();
    ui.add_enabled_ui(
        (!blocked && old_mouse.is_none()) || old_keyboard.is_some(),
        |ui| {
            pick(
                ui,
                ("keyboard", model as usize),
                tr("Keyboard or keypad"),
                &mut keyboard,
                &keys,
            );
        },
    );
    if keyboard != old_keyboard && (!blocked || keyboard.is_none()) {
        lighting::follow_selection(lights, rule, old_keyboard.as_ref(), keyboard.as_ref());
        let mut rows = rule.keyboard_inputs().cloned().collect::<Vec<_>>();
        if let Some(index) = rows.iter().position(|k| k.device_model() == model) {
            if let Some(key) = keyboard {
                rows[index] = key;
            } else {
                rows.remove(index);
            }
        } else if let Some(key) = keyboard {
            rows.push(key);
        }
        rule.set_keyboards(rows);
        changed = true;
    }
    let mut mouse = old_mouse.clone();
    let other_mouse = rule.mouse.is_some() && old_mouse.is_none();
    ui.add_enabled_ui(
        (!blocked && !other_mouse && !rule.keyboard_inputs().any(|k| k.device_model() == model))
            || old_mouse.is_some(),
        |ui| {
            pick(
                ui,
                ("mouse", model as usize),
                tr("Mouse"),
                &mut mouse,
                &mouse_keys,
            );
        },
    );
    if mouse != old_mouse && !other_mouse && (!blocked || mouse.is_none()) {
        lighting::follow_selection(lights, rule, old_mouse.as_ref(), mouse.as_ref());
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
