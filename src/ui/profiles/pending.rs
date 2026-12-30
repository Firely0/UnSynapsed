//! Inert profile suggestions. Import and Profiles can change the suggested
//! name or omit a button. Only an ordinary Customize edit can bind a trigger.
use super::*;
use crate::model::switches::{Button as Source, Hint, Local};
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

fn name(local: &Local) -> String {
    format!("{} · {}", games::device_name(local.model), local.name)
}

fn button(hint: &Hint) -> String {
    let (label, shift) = match &hint.button {
        Source::Mouse(key) => (macros::button_label(route(WIRED).model, *key), *key >= 256),
        Source::Catalog { input, shift } => {
            let label = PRODUCTS
                .get(&hint.source.model)
                .and_then(|p| {
                    p.layout()
                        .buttons
                        .iter()
                        .find(|b| b.id == *input)
                        .map(|b| input_location(p, b))
                })
                .unwrap_or_else(|| input.clone());
            (label, *shift)
        }
    };
    format!(
        "{} · {} · {label}",
        name(&hint.source),
        if shift { "Hypershift" } else { tr("Standard") }
    )
}

fn target(ui: &mut Ui, hint: &Hint) {
    let dest = &hint.target;
    caption(
        ui,
        format!(
            "{} · {} · {}",
            games::device_name(dest.model),
            tr("Profile ID"),
            dest.id
        ),
    );
    if let Some(id) = &dest.lighting {
        caption(ui, format!("{} · {id}", tr("Lighting profile")));
    }
}

fn targets(lib: &Library) -> impl Iterator<Item = Local> + '_ {
    let mouse = lib
        .profiles
        .iter()
        .filter(|p| p.target == Target::Mouse)
        .map(|p| Local {
            model: WIRED,
            name: p.name.clone(),
        });
    mouse.chain(lib.products.iter().flat_map(|(&model, set)| {
        set.entries.keys().filter_map(move |name| {
            let p = crate::catalog::Product::catalog_editor(model)?;
            [true, false]
                .into_iter()
                .any(|pointer| {
                    crate::game_keys::assignments::linkable_profile(p, pointer, set, name)
                })
                .then(|| Local {
                    model: p.pid,
                    name: name.clone(),
                })
        })
    }))
}

#[derive(Clone)]
struct Edit {
    original: Hint,
    skip: bool,
    choice: Option<Local>,
}

impl Edit {
    fn new(hint: &Hint) -> Self {
        Self {
            original: hint.clone(),
            skip: false,
            choice: hint.suggestion.clone(),
        }
    }

    fn show(&mut self, ui: &mut Ui, lib: &Library) {
        ui.strong(button(&self.original));
        target(ui, &self.original);
        ui.checkbox(&mut self.skip, tr("Skip"));
        ui.add_enabled_ui(!self.skip, |ui| {
            ComboBox::from_id_salt("profile-suggestion")
                .width(ui.available_width().min(420.))
                .truncate()
                .selected_text(
                    self.choice
                        .as_ref()
                        .map_or_else(|| tr("Choose a profile").into(), name),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.choice, None, tr("Choose a profile"));
                    for local in targets(lib) {
                        let title = name(&local);
                        ui.selectable_value(&mut self.choice, Some(local), title);
                    }
                });
        });
    }

    fn changed(&self) -> bool {
        self.skip || self.choice != self.original.suggestion
    }
}

#[derive(Default, Clone)]
pub(in crate::ui) struct Review {
    page: usize,
    search: String,
    edits: BTreeMap<usize, Edit>,
}

impl Review {
    pub(in crate::ui) fn apply(&mut self, lib: &mut Library, start: usize) -> Result<()> {
        if self.edits.is_empty() {
            return Ok(());
        }
        ensure!(
            self.edits.iter().all(|(&index, edit)| index >= start
                && lib.pending_switches.get(index) == Some(&edit.original)
                && (edit.skip || edit.choice.as_ref().is_none_or(|l| l.exists(lib)))),
            "The local profile changed. Go back and review it again."
        );
        let mut index = 0;
        lib.pending_switches.retain_mut(|hint| {
            let edit = self.edits.remove(&index);
            index += 1;
            if let Some(edit) = edit {
                if edit.skip {
                    return false;
                }
                hint.suggestion = edit.choice;
            }
            true
        });
        Ok(())
    }

    fn matches(&self, lib: &Library, start: usize) -> Vec<usize> {
        let term = self.search.trim().to_lowercase();
        lib.pending_switches
            .iter()
            .enumerate()
            .skip(start)
            .filter_map(|(i, h)| {
                (term.is_empty()
                    || button(h).to_lowercase().contains(&term)
                    || h.target.id.to_lowercase().contains(&term)
                    || h.target
                        .lighting
                        .as_ref()
                        .is_some_and(|id| id.to_lowercase().contains(&term))
                    || h.suggestion
                        .as_ref()
                        .is_some_and(|s| name(s).to_lowercase().contains(&term)))
                .then_some(i)
            })
            .collect()
    }

    pub(in crate::ui) fn show(
        &mut self,
        ui: &mut Ui,
        lib: &Library,
        start: usize,
        import: bool,
    ) -> bool {
        const PER_PAGE: usize = 4;
        let count = lib.pending_switches.len().saturating_sub(start);
        if count == 0 {
            return false;
        }
        let mut save = false;
        CollapsingHeader::new(format!("{} · {count}",tr("Pending profile switches")))
            .id_salt(("pending-switches",import))
            .default_open(import)
            .show(ui,|ui| {
                caption(ui,tr("Choose a suggested profile or skip a button. To activate a switch, review the button and any lighting in Customize."));
                self.edits.retain(|&index,edit|lib.pending_switches.get(index)==Some(&edit.original));
                if count>1 && ui.add(TextEdit::singleline(&mut self.search)
                    .hint_text(tr("Find a profile, device or field")).desired_width(f32::INFINITY)).changed(){
                    self.page=0;
                }
                if count<=1 { self.search.clear(); }
                let matches=self.matches(lib,start);
                let pages=matches.len().div_ceil(PER_PAGE);
                if pages==0 {caption(ui,tr("No matching profiles."));}
                self.page=self.page.min(pages.saturating_sub(1));
                if pages>1 {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(self.page>0,Button::new(tr("Previous"))).clicked(){self.page-=1;}
                        ui.label(trf!("{0} of {1}",self.page+1,pages));
                        if ui.add_enabled(self.page+1<pages, Button::new(tr("Next"))).clicked(){self.page+=1;}
                    });
                }
                for index in matches.into_iter().skip(self.page*PER_PAGE).take(PER_PAGE) {
                    let hint=&lib.pending_switches[index];
                    ui.separator();
                    let edit=self.edits.entry(index).or_insert_with(||Edit::new(hint));
                    ui.push_id(hint,|ui|edit.show(ui,lib));
                    if !edit.changed(){self.edits.remove(&index);}
                }
                if !import && !self.edits.is_empty(){
                    ui.horizontal_wrapped(|ui| {
                        save=command(ui,tr("Save")).clicked();
                        if small(ui,tr("Cancel")).clicked(){self.edits.clear();}
                    });
                }
            });
        ui.separator();
        save
    }
}

impl App {
    pub(super) fn pending_profile_switches(&mut self, ui: &mut Ui) {
        if self.library.pending_switches.is_empty() {
            return;
        }
        let id = ui.make_persistent_id("pending-local-switches");
        let mut review = ui.data(|d| d.get_temp::<Review>(id)).unwrap_or_default();
        if review.show(ui, &self.library, 0, false) {
            let mut next = self.library.clone();
            if let Err(e) = review
                .apply(&mut next, 0)
                .and_then(|_| self.commit_library(next))
            {
                self.info(format!("{e:#}"));
            }
        }
        ui.data_mut(|d| d.insert_temp(id, review));
    }

    fn switch_hint(&self, model: u16) -> Option<&Hint> {
        if self.library.pending_switches.is_empty() {
            return None;
        }
        let (profile, source) = if model == WIRED {
            let key = u16::from(self.selected) + 256 * u16::from(self.shift);
            let name = match self.button_target(key) {
                assignment::MouseTarget::Local(name) => name,
                assignment::MouseTarget::Current => self.assignment_profile()?,
                assignment::MouseTarget::Stale => return None,
            };
            (name, Source::Mouse(key))
        } else {
            let owner = crate::catalog::Product::catalog_model(model)?;
            let p = self.library.products.get(&owner)?;
            (p.selected.as_str(), self.product.switch_input(owner)?)
        };
        self.library.pending_switches.iter().find(|hint| {
            hint.source.model == model
                && hint.source.name == profile
                && hint.button == source
                && hint.vacant(&self.library)
        })
    }

    pub(in crate::ui) fn switch_profile_picker(
        &self,
        ui: &mut Ui,
        model: u16,
    ) -> Option<Box<crate::bindings::switch::Local>> {
        let Some(hint) = self.switch_hint(model) else {
            return self.local_profile_picker(ui, None, None);
        };
        ui.push_id(hint, |ui| {
            ui.strong(tr("Pending profile switches"));
            target(ui, hint);
            let suggestion = hint.suggestion.as_ref().filter(|t| t.exists(&self.library));
            let source = serde_json::json!({
                "guid":hint.target.id,
                "targetModel":suggestion.map(|s|s.model),
                "localProfile":suggestion.map(|s|&s.name),
            });
            self.local_profile_picker(ui, None, Some(&source))
        })
        .inner
    }
}
