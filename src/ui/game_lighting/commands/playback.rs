use super::*;
use crate::chroma::events::playback::{Condition, Mode, Playback};

fn name(mode: Mode) -> &'static str {
    match mode {
        Mode::Auto => tr("Automatic"),
        Mode::Once => tr("Play once"),
        Mode::Loop => tr("Loop"),
        Mode::Idle => tr("Play as idle lighting"),
        Mode::Health => tr("Health bar"),
        Mode::Stop => tr("Stop named effect"),
        Mode::StopCategory => tr("Stop category"),
        Mode::StopAll => tr("Stop all lighting events"),
    }
}

fn select(action: &mut Action, mode: Mode) {
    let old = action.playback.mode;
    if old == mode {
        return;
    }
    if old == Mode::StopCategory {
        action.target.clear();
    }
    if mode == Mode::StopCategory {
        action.target = action.playback.category.clone();
    } else if mode == Mode::StopAll {
        action.target.clear();
    }
    action.playback.mode = mode;
    normalize(action);
}

fn normalize(action: &mut Action) {
    let mode = action.playback.mode;
    if mode != Mode::Once {
        action.playback.resume_previous = false;
    }
    if mode == Mode::Health {
        action.classes = Kind::Keyboard.bit();
        action.playback.protected = false;
        action.playback.fade_ms = 0;
        action.playback.health.get_or_insert_default();
    } else {
        action.playback.health = None;
    }
    if mode.stops(&action.target) {
        action.playback = Playback {
            mode,
            when: action.playback.when,
            ..Playback::default()
        };
    } else if mode.resolve(&action.target) == Mode::Idle {
        action.playback.protected = false;
    }
}

pub(super) fn controls(ui: &mut Ui, action: &mut Action, library: &Library) {
    ui.collapsing(tr("Playback"), |ui| options(ui, action));
    let mode = action.playback.mode;
    if mode != Mode::Auto {
        caption(ui, name(mode));
    }
    if let Some(bar) = &mut action.playback.health {
        text(ui, tr("Key names"), &mut bar.keys, 256);
        if let Some(count) = bar.key_count() {
            bar.lit = bar.lit.min(count);
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Lit keys"));
                ui.add(numeric_drag(&mut bar.lit, 0..=count, |field| field));
            });
        } else {
            caption(ui, tr("Enter 1 to 22 different keys, separated by commas."));
        }
    }
    match mode {
        Mode::StopAll => {}
        Mode::StopCategory => text(ui, tr("Category"), &mut action.target, 48),
        _ => target(
            ui,
            tr("Lighting event"),
            &mut action.target,
            library,
            mode == Mode::Auto,
        ),
    }
    normalize(action);
}

fn options(ui: &mut Ui, action: &mut Action) {
    let mut mode = action.playback.mode;
    for choice in [
        Mode::Auto,
        Mode::Once,
        Mode::Loop,
        Mode::Idle,
        Mode::Health,
        Mode::Stop,
        Mode::StopCategory,
        Mode::StopAll,
    ] {
        ui.radio_value(&mut mode, choice, name(choice));
    }
    select(action, mode);
    let stop = mode.stops(&action.target);
    let s = &mut action.playback;
    ui.separator();
    for (when, label) in [
        (Condition::Always, tr("Always")),
        (Condition::Idle, tr("Only while idle")),
        (Condition::Busy, tr("Only during playback")),
    ] {
        ui.radio_value(&mut s.when, when, label);
    }
    if stop {
        return;
    }
    ui.separator();
    text(ui, tr("Category"), &mut s.category, 48);
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Priority"));
        ui.add(numeric_drag(&mut s.priority, 0..=9, |field| field));
    });
    caption(ui, tr("Higher numbers take precedence within this game."));
    if mode == Mode::Health {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Crossfade (ms)"));
        ui.add(numeric_drag(&mut s.fade_ms, 0..=5000, |field| field));
    });
    if mode.resolve(&action.target) != Mode::Idle {
        ui.checkbox(&mut s.protected, tr("Block interruptions"));
    }
    if mode == Mode::Once {
        ui.checkbox(&mut s.resume_previous, tr("Resume previous effect"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_to_a_stop_cannot_keep_hidden_settings_or_a_stale_target() {
        let mut action = Action {
            classes: 1,
            target: "Clip".into(),
            playback: Playback {
                mode: Mode::Loop,
                priority: 8,
                category: "status".into(),
                protected: true,
                ..Playback::default()
            },
        };
        select(&mut action, Mode::StopCategory);
        assert_eq!(action.target, "status");
        assert!(action.playback.category.is_empty() && !action.playback.protected);
        assert_eq!(action.playback.priority, 0);
        select(&mut action, Mode::StopAll);
        assert!(action.target.is_empty());
        select(&mut action, Mode::Once);
        assert!(action.target.is_empty());
        action.playback.resume_previous = true;
        action.playback.protected = true;
        select(&mut action, Mode::Idle);
        assert!(!action.playback.protected);
        assert!(!action.playback.resume_previous);
        assert_eq!(action.classes, 1);
        action.target = "@Idle_Green".into();
        action.playback.protected = true;
        select(&mut action, Mode::Auto);
        assert!(!action.playback.protected);
        action.target = "@Rain_OFF".into();
        action.playback.priority = 5;
        action.playback.when = Condition::Busy;
        normalize(&mut action);
        assert_eq!(action.playback.priority, 0);
        assert_eq!(action.playback.when, Condition::Busy);
        action.classes = 63;
        action.playback.fade_ms = 500;
        select(&mut action, Mode::Health);
        assert_eq!(action.classes, Kind::Keyboard.bit());
        assert_eq!(action.playback.fade_ms, 0);
        assert_eq!(
            action.playback.health.as_ref().unwrap().key_count(),
            Some(12)
        );
        select(&mut action, Mode::Loop);
        assert!(action.playback.health.is_none());
    }

    #[test]
    fn action_controls_fit_a_narrow_panel_in_all_languages() {
        use crate::i18n::Language;
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        let before = Language::current();
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let mut action = Action::default();
            select(&mut action, Mode::Once);
            let expected = action.clone();
            let mut bar = Action::default();
            select(&mut bar, Mode::Health);
            bar.target = "@Idle_Green".into();
            bar.playback.health.as_mut().unwrap().keys = "F1,F2,f3".into();
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(280., 1700.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(224.);
                    options(ui, &mut action);
                    controls(ui, &mut bar, &Library::default());
                },
            );
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(&t.galley),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(labels.iter().any(|t| t.text() == tr("Block interruptions")));
            assert_eq!(bar.playback.health.unwrap().lit, 3);
            assert!(labels.iter().any(|t| t.text() == tr("Lit keys")));
            assert!(
                labels
                    .iter()
                    .any(|t| t.text() == tr("Resume previous effect"))
            );
            for t in labels {
                assert!(t.size().x <= 225., "{lang:?} {:?} {}", t.size(), t.text());
            }
            assert_eq!(action, expected);
        }
        before.activate();
    }
}
