//! System sound choices use stable IDs and follow the live output order.
use super::*;
use crate::catalog::levels::outputs::{Action, List};

mod equalizer;
mod watch;
use crate::catalog::speakers::presets;
pub(super) use equalizer::select_device;
pub(super) use watch::Watch;
pub(super) const CYCLE: [Action; 2] = [Action::CycleUp, Action::CycleDown];
#[derive(Default)]
pub(super) struct Picker {
    initialized: bool,
    eq: bool,
    preset: equalizer::Picker,
    pub(super) changed: bool,
    selected: usize,
    pair: [Option<[u8; 32]>; 2],
}
impl Picker {
    fn select(&mut self, action: Option<Action>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        match action {
            Some(Action::Toggle(a, b)) => {
                self.selected = 2;
                self.pair = [Some(a), Some(b)];
            }
            Some(Action::CycleDown) => self.selected = 1,
            _ => {}
        }
    }
    fn show(
        &mut self,
        ui: &mut Ui,
        list: Option<&Result<std::sync::Arc<List>, String>>,
    ) -> Option<Action> {
        let labels = [
            tr("Cycle up"),
            tr("Cycle down"),
            tr("Toggle playback devices"),
        ];
        let before = (self.selected, self.pair);
        ComboBox::from_id_salt("sound-action")
            .width(ui.available_width().min(220.))
            .selected_text(labels[self.selected])
            .show_ui(ui, |ui| {
                for (i, name) in labels.iter().enumerate() {
                    ui.selectable_value(&mut self.selected, i, *name);
                }
            });
        self.changed |= self.selected != before.0;
        let mut action = CYCLE.get(self.selected).copied();
        match list {
            Some(Ok(list)) => {
                caption(
                    ui,
                    trf!(
                        "Playing through {0}",
                        list.label_or(list.active, tr("Unavailable"))
                    ),
                );
                if self.selected == 2 {
                    for (i, name) in [tr("First device"), tr("Second device")].iter().enumerate() {
                        ui.label(*name);
                        let display = self.pair[i]
                            .map_or(tr("Select device"), |k| list.label_or(k, tr("Unavailable")));
                        ComboBox::from_id_salt(("speaker", i))
                            .width(ui.available_width().min(220.))
                            .truncate()
                            .selected_text(display)
                            .show_ui(ui, |ui| {
                                for item in &list.available {
                                    ui.selectable_value(
                                        &mut self.pair[i],
                                        Some(item.key),
                                        &item.label,
                                    );
                                }
                            });
                    }
                    self.changed |= self.pair != before.1;
                    if let [Some(a), Some(b)] = self.pair
                        && a != b
                        && [a, b]
                            .into_iter()
                            .all(|k| list.available.iter().any(|o| o.key == k))
                    {
                        action = Some(Action::Toggle(a, b));
                    } else {
                        caption(ui, tr("Choose two different connected outputs."));
                    }
                } else if list.available.len() < 2 {
                    caption(
                        ui,
                        tr("Connect a second output before using this shortcut."),
                    );
                }
                if let Some(next) = action.and_then(|a| list.target_label(a)) {
                    caption(ui, trf!("Next playback device · {0}", next));
                }
            }
            Some(Err(e)) => caption(ui, notice(e)),
            None => caption(ui, tr("Reading playback devices…")),
        }
        if primary(ui, tr("Use audio function"), action.is_some()) {
            action
        } else {
            None
        }
    }
}
impl App {
    pub(in crate::ui) fn output_list(&self) -> Option<&Result<std::sync::Arc<List>, String>> {
        self.shortcuts.speakers.as_ref()
    }
    pub(super) fn sound_title(&self, a: Action) -> String {
        if let Action::Toggle(left, right) = a
            && let Some(Ok(list)) = &self.shortcuts.speakers
        {
            return format!(
                "{} ↔ {}",
                list.label_or(left, tr("Unavailable")),
                list.label_or(right, tr("Unavailable"))
            );
        }
        tr(a.label()).into()
    }
    pub(in crate::ui) fn refresh_speakers(&mut self) {
        if self.pending.is_none() {
            self.shortcuts.speakers = None;
            self.send(Job::Speakers(None));
        }
    }
    pub(in crate::ui) fn speakers_received(&mut self, write: bool, result: Result<List, String>) {
        if write {
            self.msg = match &result {
                Ok(list) => trf!(
                    "Playback device · {0}",
                    list.label_or(list.active, tr("Unavailable"))
                ),
                Err(e) => e.clone(),
            }
        }
        self.shortcuts.speakers = Some(result.map(std::sync::Arc::new));
    }
    pub(super) fn sound_picker(&mut self, ui: &mut Ui, current: &Binding) -> Option<Destination> {
        if self.output_list().is_none() && self.pending.is_none() {
            self.refresh_speakers();
        }
        let initial = self
            .global_links()
            .iter()
            .find(|l| l.chord.binding() == *current)
            .map(|l| &l.action);
        let (action, eq) = match initial {
            Some(Destination::Speakers(a)) => (Some(*a), None),
            Some(Destination::AudioEq(a)) => (None, Some(*a)),
            // Control Pod 0566 uses Cycle down for a single unassigned
            // Source click. It is a suggestion in this picker only.
            None if self.suggest_pod_cycle(current) => (Some(Action::CycleDown), None),
            _ => (None, None),
        };
        let state = &mut self.shortcuts;
        let picker = &mut state.inline.sound;
        if !picker.initialized
            && let Some(a) = eq
        {
            picker.eq = true;
            picker.preset.select(a);
        }
        picker.select(action);
        let before = picker.eq;
        let playback = tr("Switch playback device");
        let audio = tr("Switch audio EQ");
        ComboBox::from_id_salt("audio-function")
            .width(ui.available_width().min(220.))
            .selected_text(if picker.eq { audio } else { playback })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut picker.eq, false, playback);
                ui.selectable_value(&mut picker.eq, true, audio);
            });
        picker.changed |= before != picker.eq;
        let chosen = if picker.eq {
            let (action, changed) = picker
                .preset
                .show(ui, state.speakers.as_ref().map(|s| s.as_deref()));
            picker.changed |= changed;
            action.map(Destination::AudioEq)
        } else {
            caption(
                ui,
                tr("Changes the default audio output when the button is pressed."),
            );
            picker
                .show(ui, state.speakers.as_ref())
                .map(Destination::Speakers)
        };
        if ui
            .add_enabled(self.pending.is_none(), Button::new(tr("Refresh devices")))
            .clicked()
        {
            self.refresh_speakers()
        }
        chosen
    }
}
