//! Select profiles before resolving their macro dependencies. The worker
//! will rebuild every collision and assignment from the same snapshot.

use super::*;
use crate::ui::games::device_name;
use synapse::profiles::Installed;

const PAGE: usize = 8;

#[derive(Default)]
pub(super) struct Picker {
    pub available: bool,
    pub pending: bool,
    pub source: Option<&'static str>,
    offer_named: bool,
    empty: bool,
    search: String,
    page: usize,
}

impl Picker {
    pub fn new(data: &Data, dir: Option<&std::path::Path>) -> Self {
        match data {
            Data::Database {
                snapshot,
                product,
                macros,
                ..
            } => Self {
                available: !snapshot.installed.is_empty(),
                offer_named: product.is_none() && *macros,
                source: dir.map(synapse::app_engine_label),
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    pub fn ready(&self) -> bool {
        !self.empty
    }

    fn matches(&self, list: &Installed) -> Vec<(u16, usize)> {
        let search = self.search.trim().to_lowercase();
        list.rows()
            .filter_map(|(pid, i, row)| {
                let p = &row.choice;
                (search.is_empty()
                    || p.name.to_lowercase().contains(&search)
                    || device_name(pid).to_lowercase().contains(&search)
                    || format!("{pid:04x}").contains(&search)
                    || (list.accounts() > 1
                        && trf!("Account {0}", row.account)
                            .to_lowercase()
                            .contains(&search))
                    || p.assignments
                        .iter()
                        .any(|a| a.name.to_lowercase().contains(&search)))
                .then_some((pid, i))
            })
            .collect()
    }

    fn pages(&mut self, ui: &mut Ui, n: usize) {
        let pages = n.div_ceil(PAGE);
        self.page = self.page.min(pages.saturating_sub(1));
        if n == 0 {
            caption(ui, tr("No matching profiles."));
        } else if pages > 1 {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(self.page > 0, Button::new(tr("Previous")))
                    .clicked()
                {
                    self.page -= 1;
                }
                ui.label(trf!("{0} of {1}", self.page + 1, pages));
                if ui
                    .add_enabled(self.page + 1 < pages, Button::new(tr("Next")))
                    .clicked()
                {
                    self.page += 1;
                }
            });
        }
    }

    pub fn show(&mut self, ui: &mut Ui, data: &mut Data) -> bool {
        let Data::Database {
            snapshot, macros, ..
        } = data
        else {
            return false;
        };
        if !self.available {
            return false;
        }
        let list = &mut snapshot.installed;
        let accounts = list.accounts();
        let mut changed = false;
        let total = list.rows().count();
        let n = list.rows().filter(|(_, _, row)| row.choice.enabled).count();
        ui.horizontal_wrapped(|ui| {
            ui.strong(trf!("{0} of {1} profiles", n, total));
            for (enabled, text) in [(true, tr("Select all")), (false, tr("Deselect all"))] {
                if ui.link(text).clicked() {
                    let all: Vec<_> = list.rows().map(|(pid, i, _)| (pid, i)).collect();
                    for (pid, i) in all {
                        let p = &mut list.row_mut(pid, i).unwrap().choice;
                        changed |= p.enabled != enabled
                            || enabled && p.assignments.iter().any(|a| !a.enabled);
                        p.select(enabled);
                    }
                }
            }
            if accounts > 1 {
                ui.menu_button(tr("Select one account"), |ui| {
                    ScrollArea::vertical()
                        .id_salt("profile-accounts")
                        .max_height(180.)
                        .show(ui, |ui| {
                            for account in 1..=accounts {
                                if ui.button(trf!("Account {0}", account)).clicked() {
                                    changed |= list.select_account(account) || *macros;
                                    self.search.clear();
                                    self.page = list
                                        .rows()
                                        .position(|(_, _, row)| row.choice.enabled)
                                        .unwrap_or_default()
                                        / PAGE;
                                    ui.close();
                                }
                            }
                        });
                });
            }
        });
        if accounts > 1 {
            caption(
                ui,
                tr("Profiles are grouped by account. The macro cache is shared."),
            );
        }
        if (total > 6 || accounts > 1 || !self.search.is_empty())
            && ui
                .add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(tr("Find a profile, device or macro"))
                        .desired_width(f32::INFINITY),
                )
                .changed()
        {
            self.page = 0;
        }
        let matches = self.matches(list);
        self.pages(ui, matches.len());
        for (pid, i) in matches.into_iter().skip(self.page * PAGE).take(PAGE) {
            let row = list.row_mut(pid, i).unwrap();
            let p = &mut row.choice;
            ui.push_id(("database-profile", pid, i), |ui| {
                ui.separator();
                if ui
                    .checkbox(&mut p.enabled, RichText::new(&p.name).strong())
                    .changed()
                {
                    p.select(p.enabled);
                    changed = true;
                }
                let mut label = format!("{} · {pid:04X} · #{}", device_name(pid), i + 1);
                if accounts > 1 {
                    label.push_str(" · ");
                    label.push_str(&trf!("Account {0}", row.account));
                }
                if row.active && p.enabled {
                    label.push_str(" · ");
                    label.push_str(tr("Active profile"));
                }
                caption(ui, label);
                if p.enabled && !p.assignments.is_empty() {
                    ui.indent("profile-macros", |ui| {
                        for (j, m) in p.assignments.iter_mut().enumerate() {
                            let name = if m.name.is_empty() {
                                tr("Missing or ambiguous macro")
                            } else {
                                &m.name
                            };
                            changed |= ui
                                .checkbox(&mut m.enabled, format!("{name} · #{}", j + 1))
                                .changed();
                        }
                    });
                }
            });
        }
        if list
            .rows()
            .any(|(_, _, row)| !row.choice.assignments.is_empty())
        {
            caption(
                ui,
                tr(
                    "Unchecked macros leave out their button assignments. Selected macros include any macros they call.",
                ),
            );
        }
        if self.offer_named {
            if changed {
                *macros = false;
            }
            changed |= ui
                .checkbox(macros, tr("Include all named macros"))
                .changed();
        }
        if changed {
            self.pending = true;
            self.empty = !(*macros || list.rows().any(|(_, _, row)| row.choice.enabled));
        }
        if self.pending {
            caption(
                ui,
                tr(
                    "Changing the selection resets macro matches. Review them again after updating.",
                ),
            );
        }
        ui.separator();
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::Step::Delay;
    use serde_json::json;
    use synapse::profiles::fixtures::{doc, example, installed};

    const PID: u16 = 167;

    fn two_profiles(names: [&str; 2]) -> Vec<serde_json::Value> {
        let mut docs = vec![
            json!({"path":"/account/devices/167/profiles/","common":{"itemsMap":{"a":true,"b":true}}}),
            doc(
                "/account/devices/167/deviceMetadatas/private",
                json!({"activeProfileGuid":"b"}),
            ),
        ];
        for (id, name) in ["a", "b"].into_iter().zip(names) {
            let mut profile = example();
            profile["guid"] = json!(id);
            profile["name"] = json!(name);
            profile["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["guid"] = json!(id);
            docs.push(doc(&format!("/account/devices/167/profiles/{id}"), profile));
        }
        docs
    }

    fn preview(existing: bool, both: bool) -> Result<Change> {
        let mut before = Library::default();
        if existing {
            before.macros.push(Sequence {
                name: "Saved".into(),
                steps: vec![Delay(7)],
            });
        }
        let docs = two_profiles(["Discard", "Keep"]);
        let macros = vec![
            json!({"name":"Copy","guid":"a","appEngine":{"events":[{"type":"delay","ms":7}]}}),
            json!({"name":"Copy","guid":"b","appEngine":{"events":[{"type":"delay","ms":9}]}}),
            json!({"name":"Unrelated","guid":"c","appEngine":{"events":[{"type":"delay","ms":17}]}}),
        ];
        Change::read(
            before.into(),
            route(WIRED).model,
            Data::Database {
                snapshot: installed(docs, macros, vec![]),
                product: (!both).then_some(PID),
                profiles: true,
                macros: both,
            },
            None,
        )
    }

    fn click(change: &mut Change, text: &str) {
        click_in(&Context::default(), change, text);
    }

    fn click_in(ctx: &Context, change: &mut Change, text: &str) {
        let mut frame = |events| {
            crate::ui::offscreen_frame(
                ctx,
                RawInput {
                    screen_rect: Some(rect(Pos2::ZERO, 0., 0., 650., 1050.)),
                    events,
                    ..Default::default()
                },
                |ui| change.show(ui),
            )
        };
        frame(vec![]);
        let out = frame(vec![]);
        assert!(!out.shapes.iter().any(|s| matches!(&s.shape,
            Shape::Text(t) if t.galley.text().contains("private-"))));
        let pos = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {text}"));
        frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    #[test]
    fn account_menu_limits_the_preview_and_resets_the_named_macro_option() -> Result<()> {
        let mut docs = vec![];
        for (account, guid) in [("private-two", "b"), ("private-one", "a")] {
            let path = format!("/{account}/devices/167/profiles/");
            docs.push(json!({"path":path,"common":{"itemsMap":{"id":true}}}));
            let mut profile = example();
            profile["sidePanelMappings"]["12ButtonSide"][0]["macroGroup"]["guid"] = json!(guid);
            docs.push(doc(&format!("{path}id"), profile));
        }
        let macros = vec![
            json!({"name":"Copy","guid":"a","appEngine":{"events":[{"type":"delay","ms":7}]}}),
            json!({"name":"Copy","guid":"b","appEngine":{"events":[{"type":"delay","ms":9}]}}),
            json!({"name":"Unrelated","guid":"c","appEngine":{"events":[{"type":"delay","ms":17}]}}),
        ];
        let mut change = Change::read(
            Library::default().into(),
            route(WIRED).model,
            Data::Database {
                snapshot: installed(docs, macros, vec![]),
                product: None,
                profiles: true,
                macros: true,
            },
            Some(std::path::Path::new(
                "private-folder/https_apps-mac.razer.com_0.indexeddb.leveldb",
            )),
        )?;
        assert_eq!(change.picker.source, Some("Synapse 4 · macOS"));
        assert_eq!(change.after.macros.len(), 3);
        let ctx = Context::default();
        click_in(&ctx, &mut change, "Select one account");
        click_in(&ctx, &mut change, "Account 2");
        assert!(change.pending() && change.can_refresh() && !change.can_save());
        let mut change = change.refresh_dialog()?;
        assert_eq!(change.after.macros.len(), 1);
        assert_eq!(change.after.macros[0].steps, [Delay(9)]);
        assert!(change.can_save());
        let Data::Database { snapshot, .. } = &change.original.as_ref().unwrap().data else {
            unreachable!();
        };
        change.picker.search = "account 2".into();
        assert_eq!(change.picker.matches(&snapshot.installed), [(PID, 1)]);
        Ok(())
    }

    #[test]
    fn a_profile_change_resets_reuse_before_a_different_guid_gets_the_name() -> Result<()> {
        let mut change = preview(true, true)?;
        assert_eq!(change.after.macros.len(), 4);
        assert_eq!(change.rows.len(), 1);
        click(&mut change, "Reuse “Saved”");
        let mut change = change.refresh()?;
        assert_eq!(change.applied.aliases["Copy"], "Saved");
        click(&mut change, "Discard");
        assert!(change.choices.aliases.is_empty() && change.applied.aliases.is_empty());
        assert!(change.pending() && !change.can_save() && change.can_refresh());
        assert!(change.apply_selection().is_err());
        let mut change = change.refresh_dialog()?;
        assert!(change.can_save());
        assert!(change.rows.is_empty());
        let profiles = &change.after.products[&PID];
        assert_eq!(profiles.selected, "Keep");
        assert!(!profiles.entries.contains_key("Discard"));
        assert_eq!(
            profiles.entries["Keep"][0]["side-3-KEY_2"].name.as_deref(),
            Some("Copy")
        );
        assert_eq!(change.after.macros.len(), 2);
        assert_eq!(change.after.macros[1].steps, [Delay(9)]);
        click(&mut change, "Include all named macros");
        let change = change.refresh_dialog()?;
        assert_eq!(change.after.macros.len(), 4);
        assert_eq!(change.rows.len(), 1);
        assert!(!change.after.products[&PID].entries.contains_key("Discard"));
        assert!(change.after.macros.iter().any(|m| m.name == "Unrelated"));
        Ok(())
    }

    #[test]
    fn reviewing_an_older_import_keeps_both_profile_assignments() -> Result<()> {
        use crate::bindings::Step::Macro;
        let docs = two_profiles(["First", "Literal"]);
        let macros = vec![
            json!({"name":"Child","guid":"child","appEngine":{"events":[{"type":"delay","ms":2}]}}),
            json!({"name":"Caller","guid":"a","appEngine":{"events":[{"type":"macro","flag":0,"guid":"child"}]}}),
            json!({"name":"Saved","guid":"saved","appEngine":{"events":[{"type":"delay","ms":2}]}}),
            json!({"name":"Caller (2)","guid":"b","appEngine":{"events":[{"type":"macro","flag":0,"guid":"saved"}]}}),
        ];
        let mut snapshot = installed(docs, macros, vec![]);
        let seq = |name: &str, action| Sequence {
            name: name.into(),
            steps: vec![action],
        };
        let before = Library {
            macros: vec![
                seq("Child", Delay(1)),
                seq("Saved", Delay(2)),
                seq("Caller", Delay(3)),
                seq("Caller (2)", Macro("Saved".into())),
            ],
            ..Default::default()
        };
        let old = Choices::reusing([("Child (2)".into(), "Saved".into())].into());
        let (saved, _) = snapshot.preview(None, &before, Some(PID), true, false, &old)?;
        let profiles = &saved.products[&PID].entries;
        for (name, target) in [("First", "Caller (2)"), ("Literal", "Caller (2) (2)")] {
            assert_eq!(
                profiles[name][0]["side-3-KEY_2"].name.as_deref(),
                Some(target)
            );
        }
        let mut change = Change::read(
            saved.clone().into(),
            route(WIRED).model,
            Data::Database {
                snapshot,
                product: Some(PID),
                profiles: true,
                macros: false,
            },
            None,
        )?;
        click(&mut change, "Reuse “Saved”");
        let change = change.refresh()?;
        assert_eq!(change.after.macros, saved.macros);
        assert_eq!(change.after.products, saved.products);
        Ok(())
    }

    #[test]
    fn product_review_keeps_the_picker_without_any_reuse_candidates() -> Result<()> {
        let mut change = preview(false, false)?;
        assert!(change.rows.is_empty());
        assert_eq!(change.after.macros.len(), 2);
        click(&mut change, "Deselect all");
        assert!(change.pending() && !change.can_refresh() && !change.can_save());
        click(&mut change, "Keep");
        let mut change = change.refresh_dialog()?;
        assert_eq!(change.after.macros.len(), 1);
        click(&mut change, "Copy · #1");
        let mut change = change.refresh_dialog()?;
        assert!(change.after.macros.is_empty());
        let layers = &change.after.products[&PID].entries["Keep"];
        assert!(!layers[0].contains_key("side-3-KEY_2"));
        assert!(layers[1].contains_key("side-3-KEY_1"));
        click(&mut change, "Select all");
        let change = change.refresh_dialog()?;
        assert_eq!(change.after.macros.len(), 2);
        assert!(change.after.products[&PID].entries.contains_key("Discard"));
        Ok(())
    }
}
