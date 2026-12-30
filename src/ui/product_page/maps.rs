//! The two software keypads switch only inside an explicitly enabled session.
//! Reuse named local profiles so import, rename, deletion and undo share the
//! same assignment data as the rest of Customize.
use super::*;
use crate::{
    bindings::keymaps::Action,
    product::keymaps::{self as maps, Member},
};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeMap;

enum Change {
    Select(String),
    Create(String, bool),
    Attach(String, String, u8),
    Leave,
}
fn free(names: &BTreeMap<u8, String>) -> Option<u8> {
    (1..=8).find(|id| !names.contains_key(id))
}
fn update(model: u16, p: &mut Profiles, op: Change) -> Result<()> {
    let previous = p.selected.clone();
    let bank = maps::member(p, &previous).map(|m| m.bank.clone());
    match op {
        Change::Leave => maps::attach(p, &previous, None)?,
        Change::Select(name) => {
            ensure!(
                p.entries.contains_key(&name),
                "The keymap has been removed."
            );
            p.selected = name;
        }
        Change::Create(name, duplicate) => {
            ensure!(
                !name.is_empty()
                    && name.len() <= 512
                    && !name.chars().any(char::is_control)
                    && !p.entries.contains_key(&name),
                "Enter an unused keymap name."
            );
            let tag = if let Some(b) = bank {
                b
            } else {
                let mut tag = previous.clone();
                let used = |s: &str| {
                    p.entries
                        .keys()
                        .any(|n| maps::member(p, n).is_some_and(|m| m.bank == s))
                };
                let mut i = 1;
                while used(&tag) {
                    i += 1;
                    tag = format!("Keymaps {i}");
                }
                maps::attach(
                    p,
                    &previous,
                    Some(Member {
                        bank: tag.clone(),
                        id: 1,
                    }),
                )?;
                tag
            };
            let id = free(&maps::members(p, &tag)?)
                .context("This bank already contains eight keymaps.")?;
            if duplicate {
                p.copy_active(name.clone(), false)
            } else {
                p.entries.insert(name.clone(), Default::default());
                crate::game_input::quick::Keyboard::initialize(model, p, &name);
                p.selected = name.clone();
            }
            maps::attach(p, &name, Some(Member { bank: tag, id }))?;
        }
        Change::Attach(name, bank, id) => maps::attach(p, &name, Some(Member { bank, id }))?,
    }
    Ok(())
}
impl App {
    pub(super) fn local_keymap_choice(&mut self, ui: &mut Ui, p: &Product, pulse: bool) {
        let Some(mut action) = Action::from_binding(&self.product.draft.binding) else {
            return;
        };
        let names = self
            .library
            .products
            .get(&p.model)
            .and_then(|set| maps::members(set, &maps::member(set, &set.selected)?.bank).ok())
            .unwrap_or_default();
        shortcuts::keymaps::editor(ui, &mut action, &names, !pulse);
        self.product.draft.binding = action.binding();
        if names.len() < 2 {
            caption(
                ui,
                tr("Add another map under Keymap to use local switching."),
            );
        } else {
            caption(ui, tr("Switches your saved local assignments."));
        }
    }

    pub(super) fn map_bar(&mut self, ui: &mut Ui, p: &Product) {
        if !maps::supported(p.model) {
            return;
        }
        let empty = Profiles::default();
        let set = self.library.products.get(&p.model).unwrap_or(&empty);
        let active = maps::member(set, &set.selected);
        let names = active.map(|m| maps::members(set, &m.bank)).transpose();
        if let Err(e) = &names {
            caption(ui, format!("{e:#}"));
        }
        let names = names.ok().flatten().unwrap_or_default();
        let playing = self.playback.get(&p.pid);
        let mut op = None;
        ui.horizontal_wrapped(|ui| {
            overline(ui, tr("Keymap"));
            let shown = active.map_or_else(
                || set.selected.clone(),
                |m| format!("{} · {}", m.id, set.selected),
            );
            let editable = playing.is_none_or(|s| s.automatic()) && !self.product.assigning();
            ui.add_enabled_ui(editable, |ui| {
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt(("local-keymap", p.model))
                        .selected_text(shown)
                        .width(196.)
                        .show_ui(ui, |ui| {
                            for (id, name) in &names {
                                if ui
                                    .selectable_label(
                                        *name == set.selected,
                                        format!("{id} · {name}"),
                                    )
                                    .clicked()
                                {
                                    op = Some(Change::Select(name.clone()));
                                }
                            }
                            if names.is_empty() {
                                ui.label(tr("Add a second keymap with •••"));
                            }
                        });
                    crate::ui::style::editable_menu(ui, "•••", |ui| {
                        ui.set_width(236.);
                        ui.add(
                            TextEdit::singleline(&mut self.product.keymap_name)
                                .hint_text(tr("New keymap name"))
                                .char_limit(80)
                                .desired_width(225.),
                        );
                        let name = self.product.keymap_name.trim().to_owned();
                        let ok = free(&names).is_some()
                            && !name.is_empty()
                            && !set.entries.contains_key(&name);
                        for (label, copy) in
                            [(tr("Add keymap"), false), (tr("Duplicate keymap"), true)]
                        {
                            if ui.add_enabled(ok, Button::new(label)).clicked() {
                                op = Some(Change::Create(name.clone(), copy));
                                ui.close();
                            }
                        }
                        if ui.button(tr("Rename…")).clicked() {
                            self.product.profile_name = set.selected.clone();
                            self.product.manage = true;
                            ui.close();
                        }
                        if let Some(m) = active {
                            if let Some(id) = free(&names) {
                                ui.menu_button(tr("Add existing profile"), |ui| {
                                    let mut count = 0;
                                    for name in set
                                        .entries
                                        .keys()
                                        .filter(|name| maps::member(set, name).is_none())
                                    {
                                        count += 1;
                                        if ui.button(name).clicked() {
                                            op = Some(Change::Attach(
                                                name.clone(),
                                                m.bank.clone(),
                                                id,
                                            ));
                                            ui.close();
                                        }
                                    }
                                    if count == 0 {
                                        caption(ui, tr("No unlinked profiles."));
                                    }
                                });
                            }
                            if ui
                                .button(tr("Remove from bank"))
                                .on_hover_text(tr(
                                    "Keeps the saved profile and all its assignments",
                                ))
                                .clicked()
                            {
                                op = Some(Change::Leave);
                                ui.close();
                            }
                        } else {
                            let tags = set
                                .entries
                                .keys()
                                .filter_map(|n| maps::member(set, n))
                                .map(|m| m.bank.as_str())
                                .collect::<std::collections::BTreeSet<_>>();
                            for tag in tags {
                                if let Ok(list) = maps::members(set, tag)
                                    && let Some(id) = free(&list)
                                    && ui
                                        .button(trf!(
                                            "Join {0}",
                                            list.values()
                                                .next()
                                                .map_or(tr("keymaps"), String::as_str)
                                        ))
                                        .clicked()
                                {
                                    op = Some(Change::Attach(
                                        set.selected.clone(),
                                        tag.to_owned(),
                                        id,
                                    ));
                                    ui.close();
                                }
                            }
                        }
                    });
                });
            });
            if let Some(id) = playing
                .filter(|s| {
                    maps::member(set, s.profile())
                        .zip(active)
                        .is_some_and(|(a, b)| a.bank == b.bank)
                })
                .and_then(|s| s.keymap())
                && let Some(name) = names.get(&id)
            {
                ui.colored_label(GREEN, trf!("Active · {0} · {1}", id, name));
            } else {
                caption(ui, trf!("{0}/8 · Local playback", names.len().max(1)));
            }
        });
        if let Some(change) = op {
            let select = matches!(change, Change::Select(_))
                && !self.catalog_preview(p.pid)
                && self.hardware.connected.contains(&p.pid);
            let mut next = self.library.clone();
            if let Err(e) = update(p.model, next.products.entry(p.model).or_default(), change) {
                self.info(format!("{e:#}"));
            } else if self.update_library(next) {
                if select {
                    let name = self.library.products[&p.model].selected.clone();
                    if self.select_local_playback(p.pid, &name) {
                        self.remember_playback(p);
                    }
                }
                self.product.keymap_name.clear();
                self.product.profile_selected();
            }
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_maps_survive_rename_and_occupied_numbers_are_guarded() -> Result<()> {
        let mut p = Profiles::default();
        let model = 0x02eb;
        use crate::game_input::quick::Keyboard;
        update(model, &mut p, Change::Create("New".into(), false))?;
        assert!(!Keyboard::get(&p).override_mapped);
        Keyboard::default().save(&mut p);
        p.entries.get_mut("Default").unwrap()[0].insert(
            "KEY_1".into(),
            Assignment {
                binding: Action::Hold(2).binding(),
                name: None,
            },
        );
        p.copy_active("Renamed".into(), true);
        assert_eq!(maps::member(&p, "Renamed").unwrap().id, 2);
        assert!(update(model, &mut p, Change::Leave).is_err());
        assert!(maps::in_use(&p, "Renamed").unwrap().contains("KEY_1"));
        p.copy_active("Other".into(), false);
        assert!(maps::member(&p, "Other").is_none());
        update(model, &mut p, Change::Select("Renamed".into()))?;
        update(model, &mut p, Change::Create("More".into(), true))?;
        assert!(Keyboard::get(&p).override_mapped);
        assert_eq!(maps::member(&p, "More").unwrap().id, 3);
        update(model, &mut p, Change::Leave)?;
        assert!(p.entries.contains_key("More"));
        assert!(maps::member(&p, "More").is_none());
        Ok(())
    }
}
