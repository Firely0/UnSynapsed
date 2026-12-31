//! Reset an editor copy only. Keep slot identities, keymap membership,
//! application links, and macro definitions even when clearing assignments.
use super::*;
use crate::product::{Preference, boss};
use anyhow::{Context as _, Result, ensure};

fn clear_bindings(profile: &mut Profile) {
    profile.maps.clear();
    profile.macro_names.clear();
}

pub(super) fn reset(lib: &mut Library, group: Group, name: &str, all: bool) -> Result<()> {
    ensure!(group.resettable(), "This device has no profile reset.");
    match group {
        Group::Dedicated(target) => {
            let p = lib.named_editor_mut(target, name)?;
            if all {
                *p = Profile {
                    target,
                    name: name.into(),
                    ..Default::default()
                };
            } else {
                clear_bindings(p);
            }
        }
        Group::Catalog(model) => {
            let set = lib
                .products
                .get_mut(&model)
                .context("This device no longer has a local profile.")?;
            *set.entries
                .get_mut(name)
                .context("The selected profile was removed.")? = Default::default();
            if all {
                set.stage_options.remove(name);
                set.settings.remove(name);
            }
            if let Some(prefs) = set.preferences.get_mut(name) {
                prefs.retain(|_, v| {
                    matches!(v, Preference::Keymap(_))
                        || !all
                            && !matches!(
                                v,
                                Preference::Combined(_)
                                    | Preference::Strokes(_)
                                    | Preference::LocalInterrupt(_)
                                    | Preference::Turn(_)
                                    | Preference::BossKey(_)
                                    | Preference::KeyPairs(_)
                            )
                });
                if model == boss::MODEL {
                    for id in boss::BUTTONS {
                        prefs.remove(&boss::marker(id));
                    }
                }
                if prefs.is_empty() {
                    set.preferences.remove(name);
                }
            }
            if all {
                crate::game_input::quick::Keyboard::initialize(model, set, name);
            }
            if model == NAGA_V2 {
                for old in lib
                    .profiles
                    .iter_mut()
                    .filter(|p| p.target == Target::V2 && p.name == name)
                {
                    clear_bindings(old);
                }
            }
        }
    }
    Ok(())
}

impl App {
    fn reset_profile(&mut self, owner: &Owner, all: bool) -> Result<()> {
        ensure!(
            owner.current(self),
            "The device or profile changed. Open the menu again."
        );
        ensure!(
            self.pending.is_none() && !self.writes.in_progress() && self.confirmation.is_none(),
            "Wait for the current changes to finish, then try again."
        );
        ensure!(
            self.save_profile_edits(),
            "Could not save the current edits."
        );
        let name = &owner.name;
        let model = owner.group.model();
        let mut next = self.library.clone();
        reset(&mut next, owner.group, name, all)?;
        self.commit_library(next)?;
        self.follow_active_profile(owner.group, name, None);
        self.forget_local_activation(owner.group, name);
        match owner.group {
            Group::Dedicated(target) => {
                if all {
                    self.follow_mouse_settings(target, name, None);
                } else {
                    self.clear_saved_buttons(target, name);
                }
                let profile = self.library.named_editor_mut(target, name)?.clone();
                self.set_editor(profile);
                if target == Target::Mouse {
                    self.preview_mouse = true;
                    self.following_slot = false;
                }
            }
            Group::Catalog(_) => {
                self.edit_local_approvals(model, |a| a.follow(name, None));
                if all {
                    self.follow_restore_settings(model, name, None);
                    self.product.forget_profile(model, name, true);
                    self.hardware.forget_profile(model, name);
                } else if !self.restore_settings().is_empty() {
                    self.save_restore_settings(|book| {
                        for device in book.values_mut() {
                            if PRODUCTS.get(&device.pid).is_some_and(|p| p.model == model)
                                && let Some(saved) = device.profiles.get_mut(name)
                            {
                                saved.buttons.clear();
                            }
                        }
                    });
                }
                self.preview_catalog_profile(&PRODUCTS[&owner.pid], name);
            }
        }
        self.msg = format!("Reset “{name}” on this computer.");
        Ok(())
    }

    pub(in crate::ui) fn confirm_profile_reset(&mut self, ctx: &Context) {
        if let Some(edit) = &self.profile_menu.rename
            && !edit.owner.current(self)
        {
            self.profile_menu.rename = None;
        }
        let Some(owner) = self.profile_menu.reset.as_ref() else {
            return;
        };
        if !owner.current(self) {
            self.profile_menu.reset = None;
            self.info("The device or profile changed. Open the menu again.");
            return;
        }
        let modal = Modal::new(Id::new("profile-reset")).show(ctx, |ui|{
            ui.set_width(440.);
            heading(ui,tr("Reset profile?"));
            ui.label(&owner.name);
            caption(ui,tr("Reset assignments on both layers or reset all settings in this local profile. Your macros, linked games and onboard memory stay unchanged."));
            ui.horizontal_wrapped(|ui|{
                if command(ui,tr("Cancel")).clicked() {Some(None)}
                else if command(ui,tr("Assignments only")).clicked(){Some(Some(false))}
                else if command(ui,tr("All settings")).clicked(){Some(Some(true))}
                else {None}
            }).inner
        });
        if modal.should_close() {
            self.profile_menu.reset = None;
        } else if let Some(choice) = modal.inner
            && let Some(owner) = self.profile_menu.reset.take()
            && let Some(all) = choice
            && let Err(e) = self.reset_profile(&owner, all)
        {
            self.info(format!("{e:#}"));
        }
    }
}
