//! Format the linked-game review separately from its stored approval.
//! Key legends and names chosen by the user are never message keys.
use super::*;
use crate::{
    game_input::{TravelRule, blocking::Keys},
    game_keys::depth,
    product::AssignmentLabel,
};

fn input(name: &str) -> String {
    if let Some(key) = name.strip_prefix("Hypershift + ") {
        format!("Hypershift + {}", input_caption(key))
    } else {
        input_caption(name)
    }
}

fn map_prefix(text: &str) -> (&str, &str) {
    if let Some((id, rest)) = text.split_once(" · ")
        && matches!(id.as_bytes(), [b'1'..=b'8'])
    {
        return (&text[..text.len() - rest.len()], rest);
    }
    ("", text)
}

pub(in crate::ui) fn assignment(label: &AssignmentLabel) -> String {
    let Some((source, action)) = label.text.split_once(" → ") else {
        return label.text.clone();
    };
    let (source, arrow, action) = match (source.strip_suffix("  "), action.strip_prefix("  ")) {
        (Some(s), Some(a)) => (s, "   →   ", a),
        _ => (source, " → ", action),
    };
    let (prefix, source) = map_prefix(source);
    let source = match source.split_once(" · keyboard ") {
        Some((button, key)) => trf!("{0} · keyboard {1}", input(button), key),
        None => input(source),
    };
    let action = if label.literal {
        action.to_owned()
    } else {
        notice(action)
    };
    format!("{prefix}{source}{arrow}{action}")
}

pub(super) fn skipped(line: &str) -> String {
    let (prefix, line) = map_prefix(line);
    format!("{prefix}{}", skipped_reason(line))
}

fn skipped_reason(line: &str) -> String {
    if let Some(key) = line.strip_suffix(" is already used by a keyboard rule") {
        return trf!("{0} is already used by a keyboard rule", input(key));
    }
    let Some((key, reason)) = line.split_once(" · ") else {
        return notice(line);
    };
    if let Some(media) = reason.strip_suffix(" needs a system function") {
        return trf!(
            "{0} · {1} needs a system function",
            input(key),
            input_caption(media)
        );
    }
    // Some reasons are errors from compiling the action. Only the complete
    // message knows where the button appears in the translated sentence.
    let name = input(key);
    let message = format!("{name} · {reason}");
    let localized = notice(&message);
    if localized == message {
        format!("{name} · {}", notice(reason))
    } else {
        localized
    }
}

pub(in crate::ui) fn blocked(keys: Keys) -> String {
    keys.description()
        .split(", ")
        .map(|key| match key {
            "Sleep (including dedicated Sleep keys)" => tr(key).to_owned(),
            "Copilot" => format!("{} · Win + Shift + F23", tr("Copilot")),
            _ => key.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(in crate::ui) fn summary(rule: &depth::Action) -> String {
    match rule {
        depth::Action::Keys(stroke) => stroke.summary(),
        depth::Action::Pad(mapping) => notice(mapping.summary()),
        depth::Action::Stages(s) => s.stages.map(|v| notice(v.output.summary())).join("  →  "),
    }
}

pub(super) fn travel(name: &str, rule: &TravelRule) -> String {
    format!("{}   →   {}", input_caption(name), travel_detail(rule))
}
pub(in crate::ui) fn travel_detail(rule: &TravelRule) -> String {
    match rule {
        TravelRule::Mapping(m) => format!("{}   ·   {}", tr(m.title()), summary(m)),
        TravelRule::Switch(k) => {
            let distance = |value| format!("{:.1}", f32::from(value) / 10.);
            let point = distance(k.point.unwrap_or(15));
            if let Some(r) = k.rapid.filter(|r| r.enabled) {
                trf!(
                    "Rapid Trigger   ·   {0} mm   ·   ↑ {1}   ↓ {2} mm",
                    point,
                    distance(r.up),
                    distance(r.down)
                )
            } else {
                trf!("Actuation   ·   {0} mm", point)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::onboard::actuation::{Key, Rapid};

    #[test]
    fn review_distinguishes_macro_names_from_actions_and_physical_keys() {
        Language::Japanese.activate();
        let mut row = AssignmentLabel {
            text: "Hypershift + Delete   →   Disabled".into(),
            literal: true,
        };
        assert_eq!(assignment(&row), row.text);
        row.literal = false;
        assert_eq!(
            assignment(&row),
            format!("Hypershift + Delete   →   {}", tr("Disabled"))
        );
        row.text = "4 · Hypershift + Delete   →   Disabled".into();
        assert_eq!(
            assignment(&row),
            format!("4 · Hypershift + Delete   →   {}", tr("Disabled"))
        );
        assert_eq!(
            skipped("8 · Q · Keymap is missing."),
            format!("8 · {}", skipped("Q · Keymap is missing."))
        );
        let live = AssignmentLabel {
            text: "Volume up → Save · Delete   →   Settings".into(),
            literal: true,
        };
        assert_eq!(
            assignment(&live),
            format!("{} → Save · Delete   →   Settings", tr("Volume up"))
        );
        let error = skipped("Volume up · No matching local input on this device or plate");
        assert_eq!(
            error,
            trf!(
                "{0} · No matching local input on this device or plate",
                tr("Volume up")
            )
        );
        let switch = TravelRule::Switch(Key {
            point: Some(12),
            rapid: Some(Rapid {
                enabled: true,
                up: 3,
                down: 4,
            }),
            ..Key::default()
        });
        let detail = travel("Delete", &switch);
        assert!(
            detail.starts_with("Delete   →   ")
                && detail.contains("1.2")
                && detail.contains("0.3")
                && detail.contains("0.4")
        );
        assert!(!detail.contains("Rapid Trigger"));
        Language::English.activate();
    }
}
