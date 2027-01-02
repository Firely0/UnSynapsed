//! Original Kitty Bluetooth EQs keep the local editors and add explicit,
//! single-side actions. No slider gesture, page open or profile change sends
//! an EQ command. The worker compares both current banks around every SET.
use super::*;
use crate::catalog::{
    Readings,
    ble::equalizer::{Curve, History},
};

fn load(eq: &mut Editor<'_>, state: Curve) -> bool {
    if !eq.select("", state.name()) {
        return false;
    }
    if state.custom() {
        state
            .levels()
            .is_some_and(|g| eq.set_curve(g.map(i32::from).to_vec()))
    } else {
        eq.reset();
        true
    }
}

fn target(eq: &Editor<'_>, state: Curve) -> Option<Curve> {
    state.target(eq.title(), eq.changed(), eq.gains())
}

impl App {
    pub(in crate::ui) fn remember_bluetooth_eq(&mut self, edit: Change, rows: &Readings) {
        let scope = self.card_scope(&PRODUCTS[&edit.pid]);
        let history = &mut self.hardware.bluetooth_eq;
        if history.as_ref().is_some_and(|(id, _)| *id != scope) {
            *history = None;
        }
        history
            .get_or_insert_with(|| (scope, History::default()))
            .1
            .record(edit, rows);
    }

    pub(super) fn bluetooth_eq_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        mut eq: Editor<'_>,
        control: Control,
    ) {
        let pid = p.pid;
        let linked = self.hardware.selected == Some(pid)
            && self.hardware.connected.contains(&pid)
            && self
                .hardware
                .arrival(pid)
                .is_some_and(|u| u.pid == pid && u.bluetooth)
            && !self.hardware.radios.contains_key(&pid)
            && !self.catalog_preview(pid);
        let waiting = linked && (self.hardware.pending_read(pid) || self.pending.is_some());
        let ready = linked && !waiting && self.confirmation.is_none();
        if linked && !ready {
            ui.disable();
        }
        let scope = self.card_scope(p);
        let mut import = None;
        let row = self
            .hardware
            .display_rows()
            .iter()
            .find(|r| r.0 == control)
            .filter(|_| linked);
        if waiting {
            caption(ui, tr("Waiting for the device…"));
        } else if let Some((_, Ok(Value::BluetoothEq(live)), _)) = row
            && live.side().control() == control
            && self
                .hardware
                .display_rows()
                .iter()
                .any(|(other, value, _)| {
                    matches!(value, Ok(Value::BluetoothEq(v))
                    if v.side().control() == *other && live.paired_with(*v))
                })
        {
            let live = *live;
            let local = eq.preferences().keys().any(|k| form.get(k).is_some());
            if !local {
                load(&mut eq, live);
            }
            caption(
                ui,
                trf!(
                    "On device · {0}",
                    hardware::control_value(Value::BluetoothEq(live))
                ),
            );
            caption(
                ui,
                tr("Edits stay local until you send them to the headset."),
            );
            let preview = target(&eq, live);
            let undo = self
                .hardware
                .bluetooth_eq
                .as_ref()
                .filter(|(id, _)| *id == scope)
                .and_then(|(_, history)| history.restore(live));
            let buttons = (scope, self.hardware.tray_generation, live, preview, undo);
            let mut send = None;
            ui.push_id(buttons, |ui| {
                let action = preview.map(|next| {
                    if !next.custom() {
                        trf!("Apply {0} on headset", tr(next.name()))
                    } else if !live.custom() {
                        caption(ui, tr("Recall Custom first. Review the headset’s bands before replacing them."));
                        tr("Recall Custom").into()
                    } else {
                        caption(ui, tr("Writing this preview replaces all ten Custom bands on the headset."));
                        tr("Write preview to device").into()
                    }
                });
                if action.is_some() || !local {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(action) = action
                            && primary(ui, &action, ready)
                        {
                            send = preview;
                        }
                        let label = if live.custom() { tr("Use device curve") } else { tr("Use device preset") };
                        if command(ui, label).clicked() {
                            import = Some(live);
                        }
                    });
                }
                if let Some(previous) = undo {
                    ui.horizontal_wrapped(|ui| {
                        if command(ui, tr("Restore headset EQ")).clicked() {
                            send = Some(previous);
                        }
                        caption(ui, hardware::control_value(Value::BluetoothEq(previous)));
                    });
                }
            });
            if ready && let Some(next) = send {
                self.send(Job::Change(Change {
                    pid,
                    control,
                    previous: Value::BluetoothEq(live),
                    next: Value::BluetoothEq(next),
                }));
                return;
            }
        } else {
            if let Some((_, Err(e), _)) = row {
                caption(ui, notice(e));
            }
            caption(
                ui,
                tr("Editing the local equalizer. Read the device to change its sound."),
            );
        }
        if linked && !waiting && command(ui, tr("Read controls")).clicked() && ready {
            self.send(Job::Inspect(pid));
            return;
        }

        ui.push_id((scope, control.label()), |ui| {
            self.local_gesture(ui, p, form, |ui, form| {
                if let Some(state) = import
                    && load(&mut eq, state)
                {
                    for (name, value) in eq.preferences() {
                        form.set(name, value);
                    }
                }
                form.equalizer(ui, &mut eq, Some(-5..=5));
            });
        });
    }
}

#[cfg(test)]
mod tests;
