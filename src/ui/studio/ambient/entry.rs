//! A device-page shortcut opens the Studio editor. It is not a saved
//! Quick Effect, a change of profile or permission to start sharing.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::ui) struct Entry {
    target: Output,
    pid: u16,
    unit: Unit,
    stop: Option<u64>,
}

impl Entry {
    pub(in crate::ui) fn clicked(self, ui: &mut Ui) -> bool {
        ui.push_id(self, |ui| {
            if self.stop.is_some() {
                command(ui, tr("Stop Ambient")).clicked()
            } else {
                command(ui, tr("Ambient"))
                    .on_hover_text(tr("Open Studio"))
                    .clicked()
            }
        })
        .inner
    }
}

impl App {
    pub(in crate::ui) fn ambient_entry(&self, target: Output, pid: u16) -> Option<Entry> {
        let unit = self.hardware.arrival(pid)?;
        let stop = self.studio.running(target).and_then(|(id, run)| {
            (run.routes.get(&target) == Some(&(pid, unit)) && run.targets[&target].screen())
                .then_some(id)
        });
        let entry = Entry {
            target,
            pid,
            unit,
            stop,
        };
        if stop.is_some() {
            return Some(entry);
        }
        if self.hardware.inventory_failed() || !self.hardware.allows_lighting(pid) || unit.bluetooth
        {
            return None;
        }
        match target {
            Output::Product(model) => {
                if self.hardware.profile_connection(model) != Some(pid)
                    || !self.product.opened(pid)
                    || self.hardware.selected != Some(pid)
                    || self.catalog_preview(pid)
                    || !scenes::ambient_candidate(pid)
                    || self
                        .prepared_panel(model)
                        .is_some_and(|panel| panel.pid != pid || panel.ambient_lights().is_none())
                {
                    return None;
                }
            }
            Output::Mouse | Output::Dock => {
                if route(self.pid).pid != pid || self.dedicated_ambient_unit(target) != Some(unit) {
                    return None;
                }
            }
        }
        Some(entry)
    }

    pub(in crate::ui) fn follow_ambient_entry(&mut self, entry: Entry) {
        if self.ambient_entry(entry.target, entry.pid) != Some(entry) {
            return;
        }
        if let Some(id) = entry.stop {
            self.stop_scene(id, Some(entry.target));
            return;
        }
        if self.defer_assignment(assignment::Leave::Ambient(entry)) {
            return;
        }
        self.go(Screen::GamerRoom);
        if self.page == Screen::GamerRoom {
            self.open_ambient_tab();
            self.studio.ambient.focus = Some(entry);
            self.studio.ambient.checked.clear();
        }
    }
}

impl Controls {
    pub(super) fn focus_device(&mut self, choices: &BTreeMap<Output, (Unit, usize)>) {
        // Only preselect a fully verified live output. If Studio still needs
        // to read a panel, let the user check it after it is ready.
        if let Some(entry) = self.focus.take()
            && choices
                .get(&entry.target)
                .is_some_and(|(unit, _)| *unit == entry.unit)
        {
            self.checked.insert(entry.target, entry.unit);
        }
    }
}
