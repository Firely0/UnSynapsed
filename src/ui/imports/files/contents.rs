//! Selection-specific review of .unsynapsed contents. Cache the dependency
//! graph between frames. The underlying snapshot never changes in a picker.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Review {
    profiles: Vec<bool>,
    bindings: Vec<bool>,
    data: Option<Result<crate::profile_file::Contents, String>>,
}

impl Review {
    fn refresh(&mut self, file: &mut File) {
        let profiles: Vec<_> = file.options.rows.iter().map(|p| p.enabled).collect();
        if self.profiles != profiles {
            // Re-check private inclusions if the user adds another profile.
            if !self.profiles.is_empty() {
                file.options.sharing.app_lists = false;
                file.options.sharing.audio_devices = false;
                file.options.include_turn_paths = false;
            }
            self.profiles = profiles;
            self.data = None;
        }
        let bindings: Vec<_> = file
            .options
            .rows
            .iter()
            .filter(|p| p.enabled)
            .flat_map(|p| {
                p.assignments
                    .iter()
                    .map(|a| a.enabled)
                    .chain(p.switches.iter().map(|s| s.enabled))
            })
            .collect();
        if self.data.is_none() || self.bindings != bindings {
            self.bindings = bindings;
            self.data = file
                .contents()
                .map(|review| review.map_err(|e| e.to_string()));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, file: &mut File) -> bool {
        if file.vendor() {
            return true;
        }
        self.refresh(file);
        let report = match &self.data {
            None => return true,
            Some(Ok(data)) => data,
            Some(Err(message)) => {
                ui.colored_label(ui.visuals().warn_fg_color, notice(message));
                return false;
            }
        };
        let sharing = &mut file.options.sharing;
        let apps = !report.polling.is_empty() || !report.wheel.is_empty();
        if apps || report.audio_devices || report.artwork {
            ui.separator();
        }
        if apps {
            ui.checkbox(&mut sharing.app_lists, tr("Include application lists"));
            caption(
                ui,
                tr("Omitting the lists also disables their polling and wheel rules in the copy."),
            );
            if sharing.app_lists {
                for (label, names) in [
                    (tr("Smart Polling Rate Switcher"), &report.polling),
                    (tr("Browser Detection"), &report.wheel),
                ] {
                    if !names.is_empty() {
                        ui.label(label);
                        for name in names {
                            ui.add(Label::new(name).wrap());
                        }
                    }
                }
            }
        }
        if report.audio_devices {
            ui.checkbox(&mut sharing.audio_devices, tr("Include audio device IDs"));
            caption(
                ui,
                tr("Without these IDs, choose mixer devices and speaker pairs again after import."),
            );
        }
        if report.artwork {
            ui.checkbox(&mut sharing.artwork, tr("Include custom device images"));
        }
        if report.assignments != [0; 2] || report.omitted > 0 {
            ui.separator();
            caption(
                ui,
                trf!(
                    "{0} standard assignments · {1} Hypershift · {2} omitted",
                    report.assignments[0],
                    report.assignments[1],
                    report.omitted
                ),
            );
        }
        if !report.macros.is_empty() {
            let direct = report.macros.iter().filter(|m| m.direct).count();
            caption(
                ui,
                tr("Anyone with the file can read recorded keystrokes and text."),
            );
            if report
                .macros
                .iter()
                .any(|m| m.command || m.launch || m.website)
            {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    tr("Selected macros include launch or command steps. Permissions stay local."),
                );
            }
            ui.collapsing(
                trf!(
                    "Macros · {0} assigned · {1} nested",
                    direct,
                    report.macros.len() - direct
                ),
                |ui| {
                    for item in &report.macros {
                        if !item.folder.is_empty() {
                            caption(ui, item.folder.join(" / "));
                        }
                        ui.add(Label::new(RichText::new(&item.name).strong()).wrap());
                        ui.horizontal_wrapped(|ui| {
                            if !item.direct {
                                ui.label(tr("Called by another macro"));
                            }
                            caption(
                                ui,
                                trf!("{0} steps · {1} delay rows", item.steps, item.delays),
                            );
                            for (show, label) in [
                                (item.text, tr("Text Function")),
                                (item.launch, tr("Launch Program")),
                                (item.website, tr("Open Website")),
                                (item.command, tr("Run Command")),
                            ] {
                                if show {
                                    ui.label(label);
                                }
                            }
                        });
                    }
                },
            );
        }
        true
    }
}
