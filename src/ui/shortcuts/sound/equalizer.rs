use super::*;
use presets::{Bank, Choice, Speaker, banks};

#[derive(Default)]
pub(super) struct Picker {
    target: Option<Speaker>,
    direction: usize,
    specific: Option<Bank>,
}

pub(in crate::ui::shortcuts) fn select_device(
    ui: &mut Ui,
    selected: &mut Option<Speaker>,
    list: Option<Result<&List, &String>>,
) -> bool {
    let list = match list {
        Some(Ok(list)) => list,
        Some(Err(e)) => {
            caption(ui, notice(e));
            return false;
        }
        None => {
            caption(ui, tr("Reading playback devices…"));
            return false;
        }
    };
    let devices = list
        .available
        .iter()
        .filter_map(|o| {
            let pid = o.pid?;
            (!banks(pid).is_empty()).then_some((Speaker { pid, key: o.key }, &o.label))
        })
        .collect::<Vec<_>>();
    if devices.is_empty() {
        caption(ui, tr("Connect a USB speaker with onboard EQ presets."));
        return false;
    }
    if devices.len() == 1 && selected.is_none() {
        *selected = Some(devices[0].0);
    }
    ui.label(tr("Playback device"));
    ComboBox::from_id_salt("eq-speaker")
        .width(ui.available_width().min(211.))
        .truncate()
        .selected_text(selected.map_or(tr("Select device"), |s| {
            list.label_or(s.key, tr("Unavailable"))
        }))
        .show_ui(ui, |ui| {
            for (item, label) in devices {
                ui.selectable_value(selected, Some(item), label);
            }
        });
    if selected.is_some_and(|s| s.resolve(list)) {
        true
    } else {
        caption(ui, tr("Select a connected USB speaker."));
        false
    }
}

impl Picker {
    pub(super) fn select(&mut self, a: presets::Action) {
        self.target = Some(a.target);
        self.direction = match a.choice {
            Choice::Up => 0,
            Choice::Down => 1,
            Choice::Specific(b) => {
                self.specific = Some(b);
                2
            }
        };
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        list: Option<Result<&List, &String>>,
    ) -> (Option<presets::Action>, bool) {
        let mut changed = false;
        let old = self.target;
        let ready = select_device(ui, &mut self.target, list);
        changed |= old.is_some() && old != self.target;
        let Some(target) = self.target.filter(|_| ready) else {
            return (None, changed);
        };
        let labels = [tr("Cycle up"), tr("Cycle down"), tr("Specific EQ")];
        let before = self.direction;
        ComboBox::from_id_salt("eq-mode")
            .width(ui.available_width().min(211.))
            .selected_text(labels[self.direction])
            .show_ui(ui, |ui| {
                for (i, name) in labels.into_iter().enumerate() {
                    ui.selectable_value(&mut self.direction, i, name);
                }
            });
        changed |= before != self.direction;
        let choice = match self.direction {
            0 => Choice::Up,
            1 => Choice::Down,
            _ => {
                let options = banks(target.pid);
                if !self.specific.is_some_and(|b| options.contains(&b)) {
                    self.specific = options.first().copied();
                }
                let before = self.specific;
                ComboBox::from_id_salt("eq-specific")
                    .width(ui.available_width().min(211.))
                    .selected_text(tr(self.specific.map_or("Choose preset", Bank::label)))
                    .show_ui(ui, |ui| {
                        for &b in options {
                            ui.selectable_value(&mut self.specific, Some(b), tr(b.label()));
                        }
                    });
                changed |= self.specific != before;
                let Some(bank) = self.specific else {
                    return (None, changed);
                };
                Choice::Specific(bank)
            }
        };
        let action = presets::Action { target, choice };
        (
            primary(ui, tr("Use audio function"), action.valid()).then_some(action),
            changed,
        )
    }
}
impl App {
    pub(in crate::ui) fn preset_received(
        &mut self,
        pid: u16,
        result: Result<crate::catalog::Value, String>,
    ) {
        use crate::catalog::Control;
        self.msg = match &result {
            Ok(v) => format!(
                "{} · {}",
                games::device_name(pid),
                hardware::control_value(*v)
            ),
            Err(e) => e.clone(),
        };
        if self.hardware.selected == Some(pid)
            && let Some((_, observed, draft)) = self
                .hardware
                .readings
                .iter_mut()
                .find(|r| r.0 == Control::PlaybackEq)
        {
            *draft = result.as_ref().ok().copied();
            *observed = result;
        }
    }
}
