//! Local keypads switch only inside an explicitly enabled session.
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
                && maps::isolated(p.model)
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
    fn desktop_keypads_can_select_copy_and_leave_eight_maps_without_a_slot() -> Result<()> {
        for pid in [0x0111, 0x0113, 0x0201, 0x0207, 0x0208] {
            assert!(maps::desktop(pid) && !maps::isolated(pid));
            let mut set = Profiles::default();
            for id in 2..=8 {
                let name = format!("Page {id}");
                update(pid, &mut set, Change::Create(name.clone(), id == 3))?;
                assert_eq!(maps::member(&set, &name).unwrap().id, id);
            }
            assert!(update(pid, &mut set, Change::Create("Ninth".into(), false)).is_err());
            update(pid, &mut set, Change::Select("Page 4".into()))?;
            update(pid, &mut set, Change::Leave)?;
            assert_eq!(maps::member(&set, "Page 5").unwrap().id, 5);
            assert!(set.entries.contains_key("Page 4"));
            update(pid, &mut set, Change::Select("Page 2".into()))?;
            update(pid, &mut set, Change::Create("Replacement".into(), true))?;
            assert_eq!(maps::member(&set, "Replacement").unwrap().id, 4);
            assert!(set.keymaps.is_empty() && set.onboard.is_empty());
        }
        Ok(())
    }

    #[test]
    fn older_keypad_customize_page_opens_the_local_map_editor() -> Result<()> {
        let ctx = Context::default();
        configure(&ctx);
        for (pid, language) in [
            (0x207, Language::English),
            (0x113, Language::German),
            (0x208, Language::Japanese),
            (0x201, Language::English),
            (0x111, Language::English),
        ] {
            language.activate();
            let p = &PRODUCTS[&pid];
            let mut app = App::workspace(&ctx);
            app.page = Screen::Product;
            app.product.select(p);
            app.hardware.select(pid);
            let set = app.library.products.entry(pid).or_default();
            update(pid, set, Change::Create("Build".into(), false))?;
            let frame = |width| RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1180.))),
                ..Default::default()
            };
            let layout = crate::ui::offscreen_frame(&ctx, frame(710.), |ui| {
                app.input_layout(ui, p);
            });
            let labels: Vec<_> = layout
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            assert!(
                labels.iter().any(|l| l == tr("Keymap")),
                "{pid:04X} {labels:?}"
            );
            assert!(
                labels.iter().any(|l| l == "2 · Build"),
                "{pid:04X} {labels:?}"
            );
            let (i, b) = p
                .layout()
                .buttons
                .iter()
                .enumerate()
                .find(|(_, b)| b.id == "KEY_Q")
                .unwrap();
            assert!(inputs::route(p, b).is_none());
            assert!(App::assignment_kinds(p, b, None).contains(&ActionKind::LocalKeymap));
            app.edit_product_button(i);
            assert_eq!(app.product.editing, Some(i));
            app.product.draft.binding = Action::Hold(1).binding();
            let mut labels = Vec::new();
            for _ in 0..3 {
                labels =
                    crate::ui::offscreen_frame(&ctx, frame(1010.), |_| app.edit_input(&ctx, p, b))
                        .shapes
                        .into_iter()
                        .filter_map(|s| match s.shape {
                            Shape::Text(t) => Some(t.galley.text().to_owned()),
                            _ => None,
                        })
                        .collect();
            }
            assert!(
                labels.iter().any(|l| l == tr("Switch back on release")),
                "{pid:04X} {labels:?}"
            );
            assert!(
                !labels
                    .iter()
                    .any(|l| l == tr("Check the local action above."))
            );
            assert!(app.pending.is_none() && app.playback.is_empty());
        }
        Language::English.activate();
        Ok(())
    }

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
