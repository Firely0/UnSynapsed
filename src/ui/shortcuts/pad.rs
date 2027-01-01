//! The saved chord contains just the eligible Blade model. A fresh,
//! read-only check enables the action for the current pair and fixed
//! speeds. No accessory registration, Fn mapping or rearm on reconnect.
use super::*;
use crate::catalog::{
    Control, Value,
    vent::{
        self, PAD, Program,
        shortcut::{Pair, Ready, Request},
    },
};
use crate::product::Preference;
use std::time::Duration;

pub(super) use crate::catalog::system::cooling::hyperboost::supported;

const NEXT: &str = "Next cooling pad mode";
const ENABLE: &str = "Check and enable pad shortcuts";
const PERMISSION: &str = "Enables saved shortcuts for this connection. Power the pad and select Quiet, Balanced or Performance first.";
const FRESH: Duration = Duration::from_secs(30);

pub(super) fn title(blade: u16) -> String {
    format!("{} · {}", games::device_name(blade), tr(NEXT))
}

#[derive(Default)]
pub(super) struct Status {
    armed: Option<(Ready, PressTime)>,
    waiting: Option<(Pair, u64)>,
}

impl App {
    fn pad_pair(&self) -> Option<Pair> {
        let h = &self.hardware;
        let blade = h.connected.iter().copied().find(|&id| supported(id))?;
        if h.fan_sessions.contains_key(&PAD) || h.fan_rules.values().any(|s| s.pad_rpm.is_some()) {
            return None;
        }
        let setting = self
            .library
            .products
            .get(&PRODUCTS[&PAD].model)
            .and_then(|p| p.preferences.get(&p.selected))
            .and_then(|prefs| prefs.get(&vent::key(PAD)));
        let levels = match setting {
            None => Program::default_for(PAD).levels,
            Some(Preference::Fans(plans)) if plans.validate(PAD).is_ok() => {
                plans.channels.get(&1)?.levels
            }
            _ => return None,
        };
        let direct = |id| {
            h.arrivals
                .get(&id)
                .copied()
                .filter(|_| !h.radios.contains_key(&id))
        };
        let pair = Pair {
            blade: direct(blade)?,
            pad: direct(PAD)?,
            levels,
        };
        pair.matches(&h.connected, &h.units, direct).then_some(pair)
    }

    pub(in crate::ui) fn disconnect_pad_shortcut(&mut self, pid: u16) {
        if pid == PAD || supported(pid) {
            self.shortcuts.pad = Status::default();
        }
    }

    pub(super) fn retire_pad_shortcut(&mut self) {
        if self
            .shortcuts
            .pad
            .armed
            .is_some_and(|(r, _)| self.pad_pair() != Some(r.pair()))
            || self
                .shortcuts
                .pad
                .waiting
                .is_some_and(|(pair, _)| self.pending.is_none() || self.pad_pair() != Some(pair))
        {
            self.shortcuts.pad = Status::default();
        }
    }

    fn active_pad(&self) -> Option<(Ready, PressTime)> {
        self.shortcuts
            .pad
            .armed
            .filter(|(ready, _)| self.pad_pair() == Some(ready.pair()))
    }

    pub(super) fn pad_enabled(&self, blade: u16) -> bool {
        self.active_pad()
            .is_some_and(|(ready, _)| ready.pair().blade.pid == blade)
    }

    // Only the global editor gets this choice. Older checks can still
    // use a saved registration (verified again on every press), but
    // require a refresh before offering or editing the destination.
    pub(super) fn pad_destination(&self, actions: &mut Vec<(Destination, String)>) -> Option<u16> {
        let (ready, since) = self.active_pad()?;
        let blade = ready.pair().blade.pid;
        if self.shortcuts.pad.waiting.is_none() && since.elapsed() < FRESH {
            actions.push((Destination::NextPad { blade }, title(blade)));
        }
        Some(blade)
    }

    fn submit_pad(&mut self, action: Request, at: PressTime) {
        if !self.scene_ready()
            || self.shortcuts.pad.waiting.is_some()
            || self.pad_pair() != Some(action.pair())
        {
            return;
        }
        let Some(generation) = self.input_generation() else {
            return;
        };
        self.send(Job::PadShortcut {
            action,
            generation,
            at,
        });
        if self.pending.is_some() {
            self.shortcuts.pad.waiting = Some((action.pair(), generation));
        }
    }

    pub(super) fn run_pad_shortcut(&mut self, key: Chord, blade: u16, at: PressTime) {
        let Some((ready, since)) = self.active_pad() else {
            return;
        };
        if ready.pair().blade.pid == blade
            && since.instant() <= at.instant()
            && at.elapsed() < crate::hotkeys::TRIGGER_LIFETIME
            && self.shortcuts.waiting.is_empty()
            && self
                .global_links()
                .iter()
                .any(|l| l.enabled && l.chord == key && l.action == Destination::NextPad { blade })
        {
            self.submit_pad(Request::Next(ready), at);
        }
    }

    pub(in crate::ui) fn receive_pad_shortcut(
        &mut self,
        generation: u64,
        result: Result<Ready, String>,
    ) {
        let Some((pair, expected)) = self.shortcuts.pad.waiting.take() else {
            return;
        };
        self.shortcuts.pad.armed = None;
        if generation != expected
            || self.input_generation() != Some(generation)
            || self.pad_pair() != Some(pair)
        {
            return;
        }
        let result = result.and_then(|ready| {
            if ready.pair() == pair {
                Ok(ready)
            } else {
                Err("The cooling pad changed.".into())
            }
        });
        if self.hardware.selected == Some(PAD)
            && let Some((_, read, edit)) = self
                .hardware
                .readings
                .iter_mut()
                .find(|(c, _, _)| *c == Control::Vent(1))
        {
            *read = result
                .as_ref()
                .map(|ready| Value::Vent(ready.setting()))
                .map_err(Clone::clone);
            *edit = read.as_ref().ok().copied();
        }
        match result {
            Ok(ready) => {
                self.shortcuts.pad.armed = Some((ready, PressTime::now()));
            }
            Err(message) => self.info(message),
        }
    }

    pub(super) fn pad_shortcut_card(&mut self, ui: &mut Ui) {
        let Some(pair) = self.pad_pair() else { return };
        let current = self.active_pad();
        ui.separator();
        caption(ui, title(pair.blade.pid));
        caption(ui, tr(PERMISSION));
        let steps = ["Low", "Medium", "High"]
            .into_iter()
            .zip(pair.levels)
            .map(|(label, rpm)| format!("{} {rpm} RPM", tr(label)))
            .chain(
                ["Quiet", "Balanced", "Performance"]
                    .into_iter()
                    .map(|name| tr(name).into()),
            )
            .collect::<Vec<String>>();
        caption(ui, steps.join(" → "));
        if let Some((ready, since)) = current {
            caption(
                ui,
                format!("{} · {}", tr("Active"), notice(ready.setting().title())),
            );
            if since.elapsed() >= FRESH {
                caption(ui, tr("Refresh to edit the pad shortcut."));
            }
        }
        if self.shortcuts.pad.waiting.is_some() {
            caption(ui, tr("Waiting for the device…"));
        } else {
            ui.horizontal_wrapped(|ui| {
                let check = if current.is_some() { "Refresh" } else { ENABLE };
                if primary(
                    ui,
                    tr(check),
                    self.scene_ready() && self.input_generation().is_some(),
                ) {
                    self.submit_pad(
                        current.map_or(Request::Check(pair), |(r, _)| Request::Refresh(r)),
                        PressTime::now(),
                    );
                }
                if current.is_some() && command(ui, tr("Pause")).clicked() {
                    self.shortcuts.pad = Status::default();
                }
            });
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests;
