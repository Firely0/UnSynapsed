//! Button previews are isolated editor gestures. The source picker takes
//! a snapshot of the chosen visual keys and ignores non-key decorations.
use super::*;
use crate::studio::trigger::{self, Edge, Keys, Stop, Trigger};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Clock,
    Random,
    Press,
    Release,
}
impl Start {
    fn current(layer: &Layer) -> Self {
        match layer.motion.trigger {
            None => Self::Clock,
            Some(Trigger::Random) => Self::Random,
            Some(Trigger::Input {
                edge: Edge::Press, ..
            }) => Self::Press,
            Some(Trigger::Input {
                edge: Edge::Release,
                ..
            }) => Self::Release,
        }
    }
    fn title(self, kind: Kind) -> &'static str {
        match self {
            Self::Clock if kind == Kind::Reactive => tr("Reactive"),
            Self::Clock => tr("Timeline"),
            Self::Random => tr("Random"),
            Self::Press => tr("Press"),
            Self::Release => tr("Release"),
        }
    }
    fn set(self, layer: &mut Layer) {
        let trigger = &mut layer.motion.trigger;
        *trigger = match self {
            Self::Clock => None,
            Self::Random => Some(Trigger::Random),
            Self::Press | Self::Release => {
                let (keys, mut stop) = match trigger.take() {
                    Some(Trigger::Input { keys, stop, .. }) => (keys, stop),
                    _ => (Keys::Selected, Stop::End),
                };
                let edge = if self == Self::Press {
                    Edge::Press
                } else {
                    Edge::Release
                };
                if edge == Edge::Release && stop == Stop::Release {
                    stop = Stop::End;
                }
                Some(Trigger::Input { keys, edge, stop })
            }
        };
    }
}

fn end_name(s: Stop) -> &'static str {
    match s {
        Stop::End => tr("Playback"),
        Stop::Release => tr("While held"),
        Stop::Toggle => tr("Toggle"),
    }
}

fn key_name(source: &Keys) -> String {
    match source {
        Keys::Any => tr("Any key").to_owned(),
        Keys::Selected => tr("Selected keys").to_owned(),
        Keys::Mouse { model, .. } => output_name(Output::Product(*model)).to_owned(),
        Keys::Linked { model, selection } => format!(
            "{} · {}",
            output_name(Output::Product(*model)),
            selection.cells.len()
        ),
    }
}

pub(in crate::ui::desktop::preferences::timeline) fn controls(
    ui: &mut Ui,
    draft: &mut Timeline,
    index: usize,
    buttons: &mut Option<trigger::Button>,
    maps: &canvas::Maps,
    mice: &[u16],
) {
    let layer = &draft.layers[index];
    if matches!(layer.kind, Kind::Audio | Kind::Battery) || layer.motion.toggle_on_keys {
        return;
    }
    let mut current = Start::current(layer);
    let before = current;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Start"));
        ComboBox::from_id_salt("start-trigger")
            .width(124.)
            .truncate()
            .selected_text(current.title(layer.kind))
            .show_ui(ui, |ui| {
                for choice in [Start::Clock, Start::Random, Start::Press, Start::Release] {
                    if layer.kind != Kind::Reactive || choice != Start::Random {
                        ui.selectable_value(&mut current, choice, choice.title(layer.kind));
                    }
                }
            });
    });
    if current != before {
        current.set(&mut draft.layers[index]);
        *buttons = None;
    }
    if current == Start::Random {
        ui.weak(tr(trigger::RANDOM_REVIEW));
    }
    if !matches!(current, Start::Press | Start::Release) {
        return;
    }
    let sources = draft
        .layers
        .iter()
        .enumerate()
        .filter_map(|(n, l)| {
            Some((
                format!("{} · {}", n + 1, layer_label(l)),
                l.trigger_selection()?,
            ))
        })
        .collect::<Vec<_>>();
    let layer = &mut draft.layers[index];
    let Some(Trigger::Input { keys, edge, stop }) = &mut layer.motion.trigger else {
        return;
    };
    let prior = (keys.clone(), *stop);
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Source"));
        ComboBox::from_id_salt("trigger-source")
            .width(148.)
            .truncate()
            .selected_text(key_name(keys))
            .show_ui(ui, |ui| {
                for source in [Keys::Selected, Keys::Any] {
                    let name = key_name(&source);
                    ui.selectable_value(keys, source, name);
                }
                for (&target, live) in maps {
                    if let (Output::Product(model), Some(layout)) = (target, live.id)
                        && live.frames.is_ok()
                        && let Some(source) = crate::ui::studio::buttons::all_keys(model, layout)
                    {
                        let text = format!("{} · {}", output_name(target), tr("Any key"));
                        ui.selectable_value(keys, source, text);
                    }
                }
                for &model in mice {
                    if let Some(button) = trigger::mouse_buttons(model).first().copied() {
                        let source = Keys::Mouse {
                            model,
                            buttons: [button].into(),
                        };
                        let text = format!("{} · {}", key_name(&source), tr("Mouse buttons"));
                        ui.selectable_value(keys, source, text);
                    }
                }
                if !sources.is_empty() {
                    ui.separator();
                    ui.weak(tr("Use keys from a layer"));
                }
                for (layer_name, source) in sources {
                    let label = format!("{layer_name} · {}", key_name(&source));
                    ui.selectable_value(keys, source, label);
                }
            });
    });
    if let Keys::Linked { model, selection } = keys {
        crate::ui::studio::buttons::select_keys(ui, *model, selection);
    }
    if let Keys::Mouse { model, buttons } = keys {
        ui.label(tr("Mouse buttons"));
        ui.horizontal_wrapped(|ui| {
            for button in trigger::mouse_buttons(*model) {
                let active = buttons.contains(&button);
                if ui.selectable_label(active, tr(button.label())).clicked() {
                    if !active {
                        buttons.insert(button);
                    } else if buttons.len() > 1 {
                        buttons.remove(&button);
                    }
                }
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Stop"));
        ComboBox::from_id_salt("end-trigger")
            .width(124.)
            .truncate()
            .selected_text(end_name(*stop))
            .show_ui(ui, |ui| {
                for choice in [Stop::End, Stop::Release, Stop::Toggle] {
                    if choice == Stop::Release && *edge == Edge::Release
                        || choice == Stop::Toggle && layer.kind == Kind::Reactive
                    {
                        continue;
                    }
                    ui.selectable_value(stop, choice, end_name(choice));
                }
            });
    });
    if *stop == Stop::Toggle {
        layer.motion.cycles = 0;
    }
    if prior != (keys.clone(), *stop) {
        *buttons = None
    }
    if let Keys::Mouse { model, .. } = keys {
        ui.weak(output_name(Output::Product(*model)));
        if !mice.contains(model) {
            ui.weak(tr(trigger::INPUT_REVIEW));
        }
    } else if let Some((model, _, usages)) = layer.trigger_keys() {
        let mut labels = usages
            .iter()
            .take(10)
            .map(|&k| crate::bindings::key_name(k))
            .collect::<Vec<_>>()
            .join(", ");
        if usages.len() > 10 {
            labels.push('…');
        }
        ui.weak(format!(
            "{} · {labels}",
            output_name(Output::Product(model))
        ));
    } else {
        ui.weak(tr(trigger::INPUT_REVIEW));
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Offline preview"));
        for (name, press) in [(tr("Press"), true), (tr("Release"), false)] {
            if small(ui, name).clicked() {
                buttons
                    .get_or_insert_default()
                    .update(press, !press, press, Instant::now());
            }
        }
        if small(ui, tr("Reset")).clicked() {
            *buttons = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_edges_keeps_the_source_and_excludes_an_impossible_stop() {
        let mut l = Layer::new(Kind::Wave, 2000);
        l.motion.trigger = Some(Trigger::Input {
            keys: Keys::Any,
            edge: Edge::Press,
            stop: Stop::Release,
        });
        Start::Release.set(&mut l);
        assert_eq!(
            l.motion.trigger,
            Some(Trigger::Input {
                keys: Keys::Any,
                edge: Edge::Release,
                stop: Stop::End
            })
        );
        Start::Random.set(&mut l);
        assert_eq!(l.motion.trigger, Some(Trigger::Random));
        Start::Clock.set(&mut l);
        assert!(l.motion.trigger.is_none());
    }

    #[test]
    fn offline_input_controls_fit_and_never_populate_the_saved_state() {
        let old = Language::current();
        let mut missing = Vec::new();
        for &language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            crate::ui::style::configure(&ctx);
            let mut draft = Timeline::default();
            Start::Press.set(&mut draft.layers[0]);
            let before = draft.clone();
            let mut buttons = None;
            let mut draw = |events: Vec<Event>| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(258., 600.))),
                        events,
                        ..Default::default()
                    },
                    |ui| controls(ui, &mut draft, 0, &mut buttons, &canvas::Maps::new(), &[]),
                )
            };
            draw(vec![]);
            let frame = draw(vec![]);
            for name in [
                "Source",
                "Start",
                "Stop",
                "Offline preview",
                "Press",
                "Release",
                "Reset",
            ] {
                let found = frame.shapes.iter().rev().find_map(|s| {
                    let Shape::Text(t) = &s.shape else {
                        return None;
                    };
                    (t.galley.text() == tr(name)
                        && !t.galley.elided
                        && s.clip_rect
                            .expand(1.)
                            .contains_rect(t.visual_bounding_rect()))
                    .then(|| t.visual_bounding_rect().center())
                });
                let Some(pos) = found else {
                    missing.push((language, name));
                    continue;
                };
                if name == "Press" {
                    for pressed in [true, false] {
                        draw(vec![
                            Event::PointerMoved(pos),
                            Event::PointerButton {
                                pos,
                                pressed,
                                button: PointerButton::Primary,
                                modifiers: Modifiers::NONE,
                            },
                        ]);
                    }
                }
            }
            if buttons.is_none() {
                missing.push((language, "Press preview"));
            }
            assert_eq!(before, draft);
        }
        old.activate();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
