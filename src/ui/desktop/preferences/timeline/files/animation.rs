//! A native lighting backup may contain many timelines. A .chroma file
//! contains one device canvas. Keep this selection separate from the
//! backup checklist and resolve all coordinates through Studio's catalog.
use super::*;
use crate::{
    chroma::{animation::Animation, events::files},
    studio::{
        exchange::animation::{Device, device_type},
        layout::design,
    },
    ui::game_lighting::kind_name,
};
use anyhow::Context as _;
use std::path::Path;

// Rendering can collapse repeated colors, so only the finished clip can
// say how many frames will reach the native reader. Keep it immutable
// between the budget warning and the user's export.
pub(super) struct Rendered {
    pub clip: Animation,
    pub folder: PathBuf,
}

impl Rendered {
    pub fn checked(self) -> anyhow::Result<Phase> {
        if self.clip.fits_native_player() {
            self.write()
        } else {
            Ok(Phase::LargeClip(self))
        }
    }

    pub fn write(&self) -> anyhow::Result<Phase> {
        let clip = self.clip.clone();
        let path = self.folder.clone();
        Ok(Phase::Writing(Pending::spawn(move || {
            files::export(&path, &clip)
        })?))
    }
}

#[derive(Default)]
pub(super) struct Picker {
    pub enabled: bool,
    pub clip: Option<Animation>,
    name: Option<String>,
    model: Option<u16>,
    edition: u8,
    search: String,
}

impl Picker {
    pub fn new(name: Option<String>) -> Self {
        Self {
            name,
            ..Default::default()
        }
    }
    pub fn reset(&mut self) {
        self.model = None;
        self.edition = 0;
        self.clip = None;
        self.search.clear();
    }

    fn timeline<'a>(&mut self, ui: &mut Ui, p: &'a Preferences) -> Option<&'a Timeline> {
        caption(
            ui,
            tr(
                "Render one saved timeline for one device at up to 30 fps. Device brightness stays separate.",
            ),
        );
        caption(
            ui,
            tr(
                "The animation combines layers into one color plane. Keep a Studio backup to edit the layers.",
            ),
        );
        if self.name.is_none() && p.timelines.len() == 1 {
            self.name = p.timelines.keys().next().cloned();
        }
        ui.label(tr("Timeline"));
        let old = self.name.clone();
        ComboBox::from_id_salt("animation-timeline")
            .width(ui.available_width())
            .truncate()
            .selected_text(self.name.as_deref().unwrap_or(tr("Select")))
            .show_ui(ui, |ui| {
                for name in p.timelines.keys() {
                    ui.selectable_value(&mut self.name, Some(name.clone()), name);
                }
            });
        if old != self.name {
            self.reset();
        }
        p.timelines.get(self.name.as_ref()?)
    }

    fn candidates(&self, timeline: Option<&Timeline>) -> Vec<u16> {
        let mut models = design::models()
            .filter(|&model| {
                let Some(kind) = device_type(model) else {
                    return false;
                };
                self.clip.as_ref().is_none_or(|clip| clip.kind() == kind)
                    && timeline.is_none_or(|t| {
                        t.layers.iter().any(|l| {
                            l.enabled() && l.target.is_none_or(|o| o == Output::model(model))
                        })
                    })
            })
            .collect::<Vec<_>>();
        models.sort_by_key(|&id| output_name(Output::model(id)));
        models
    }

    fn select(&mut self, ui: &mut Ui, timeline: Option<&Timeline>) {
        let models = self.candidates(timeline);
        if models.is_empty() {
            self.model = None;
            ui.weak(tr("No matching layouts"));
            return;
        }
        if self.model.is_none_or(|id| !models.contains(&id)) {
            self.model = if models.len() == 1 {
                Some(models[0])
            } else {
                None
            };
        }
        crate::ui::style::editable_menu(ui, tr("Choose a device"), |ui| {
            let width = (ui.ctx().content_rect().width() - 80.).clamp(140., 350.);
            ui.set_width(width);
            ui.add(
                TextEdit::singleline(&mut self.search)
                    .hint_text(tr("Find a lighting layout"))
                    .desired_width(width),
            );
            let query = self.search.trim().to_lowercase();
            ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                let mut found = false;
                for &model in &models {
                    let name = output_name(Output::model(model));
                    if !name.to_lowercase().contains(&query) {
                        continue;
                    }
                    found = true;
                    if ui
                        .selectable_value(&mut self.model, Some(model), name)
                        .clicked()
                    {
                        self.search.clear();
                        self.edition = 0;
                        ui.close();
                    }
                }
                if !found {
                    ui.weak(tr("No matching layouts"));
                }
            });
        });
        let Some(model) = self.model else { return };
        let target = Output::model(model);
        ui.label(output_name(target));
        let saved = timeline.and_then(|t| {
            t.layers
                .iter()
                .filter(|l| l.enabled() && l.target == Some(target))
                .find_map(|l| l.pixels.as_ref().map(|p| p.layout))
        });
        let editions = design::variants(model)
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        if let Some(id) = saved {
            self.edition = id;
        } else if !editions.contains(&self.edition) {
            self.edition = editions[0];
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(kind) = device_type(model).filter(|_| timeline.is_some()) {
                caption(ui, kind_name(kind));
            }
            if editions.len() > 1 {
                let label = canvas::layout_name(self.edition);
                if saved.is_some() {
                    caption(ui, label);
                } else {
                    ComboBox::from_id_salt("animation-layout")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            for id in editions {
                                ui.selectable_value(&mut self.edition, id, canvas::layout_name(id));
                            }
                        });
                }
            }
        });
    }

    pub fn show(&mut self, ui: &mut Ui, p: &Preferences, path: &Path, export: bool) {
        if export {
            if let Some(t) = self.timeline(ui, p) {
                self.select(ui, Some(t));
                if self.device().is_some_and(|d| d.reduced_rate(t)) {
                    caption(
                        ui,
                        tr(
                            "This long animation will export at a lower frame rate to fit the file limit.",
                        ),
                    );
                }
            }
        } else {
            caption(
                ui,
                tr(
                    "Map colors to one device as editable layers. Lights outside this layout are skipped.",
                ),
            );
            if let Some(clip) = &self.clip {
                let (rows, cols) = clip.dimensions();
                ui.add(Label::new(exchange::file_label(path)).wrap());
                ui.horizontal_wrapped(|ui| {
                    ui.label(kind_name(clip.kind()));
                    caption(
                        ui,
                        format!("{cols} × {rows} · {:.2} s", clip.duration().as_secs_f32()),
                    );
                });
                self.select(ui, None);
            }
        }
    }

    fn device(&self) -> Option<Device> {
        Device::new(self.model?, self.edition)
    }

    pub fn ready(&self, p: &Preferences, export: bool) -> bool {
        if export {
            self.name
                .as_ref()
                .is_some_and(|n| p.timelines.contains_key(n))
                && self.device().is_some()
        } else {
            self.clip.is_none() || self.device().is_some()
        }
    }

    pub fn start(&self, p: &Preferences, path: PathBuf, export: bool) -> anyhow::Result<Phase> {
        if export {
            let device = self.device().context("Choose a device")?;
            let t = self
                .name
                .as_ref()
                .and_then(|n| p.timelines.get(n))
                .context("Timeline")?
                .clone();
            Ok(Phase::Rendering(Pending::spawn(move || {
                Ok(Rendered {
                    folder: path,
                    clip: device.render(&t)?,
                })
            })?))
        } else if let Some(clip) = self.clip.clone() {
            let device = self.device().context("Choose a device")?;
            Ok(Phase::Reading(Pending::spawn(move || {
                let title = path.file_stem().unwrap_or_default().to_string_lossy();
                device.review(&title, &clip)
            })?))
        } else {
            Ok(Phase::Opening(Pending::spawn(move || {
                files::import(&path)
            })?))
        }
    }
}

#[cfg(test)]
mod tests;
