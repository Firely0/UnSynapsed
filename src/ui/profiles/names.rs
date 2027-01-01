//! Local names are aliases. Renaming a profile cannot rename or replace
//! a device slot. Keep the identity we last verified, including legacy slots.
use super::*;
use anyhow::{Context as _, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Action {
    New,
    Duplicate,
    Rename,
}
impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::New => tr("New"),
            Self::Duplicate => tr("Duplicate"),
            Self::Rename => tr("Rename"),
        }
    }
}
pub(in crate::ui) struct Dialog {
    group: Group,
    old: String,
    op: Action,
    name: String,
    error: String,
    focus: bool,
}

impl Group {
    pub(super) fn contains(self, lib: &Library, name: &str) -> bool {
        match self {
            Self::Dedicated(t) => lib.profiles.iter().any(|p| p.target == t && p.name == name),
            Self::Catalog(m) => lib
                .products
                .get(&m)
                .is_some_and(|set| set.entries.contains_key(name)),
        }
    }

    // Imports can contain two distinct, case-sensitive names. Exempt only
    // the exact source when changing capitalization. Legacy previews also
    // share their names with catalog reset and deletion.
    pub(super) fn name_taken(self, lib: &Library, name: &str, source: Option<&str>) -> bool {
        let taken = |n: &str| Some(n) != source && n.eq_ignore_ascii_case(name);
        let dedicated = |t| lib.profiles.iter().any(|p| p.target == t && taken(&p.name));
        match self {
            Self::Dedicated(t) => dedicated(t),
            Self::Catalog(m) => {
                lib.products
                    .get(&m)
                    .is_some_and(|set| set.entries.keys().any(|n| taken(n)))
                    || (m == NAGA_V2 && dedicated(Target::V2))
            }
        }
    }

    pub(super) fn change(self, lib: &mut Library, op: Action, old: &str, name: &str) -> Result<()> {
        ensure!(
            !name.trim().is_empty()
                && !name.chars().any(char::is_control)
                && name.chars().count() <= 128,
            "Use a name with 1 to 128 characters."
        );
        ensure!(
            !Profile::reserved_name(name),
            "That name identifies live settings. Choose another name."
        );
        let rename = op == Action::Rename;
        if rename && name == old {
            ensure!(
                self.contains(lib, old),
                "This profile was removed. Reopen Profiles."
            );
            return Ok(());
        }
        ensure!(
            !self.name_taken(lib, name, (rename && old != name).then_some(old)),
            "That profile already exists for this device."
        );
        match self {
            Self::Dedicated(t) => {
                let mut p = if op == Action::New {
                    Profile {
                        target: t,
                        ..Profile::default()
                    }
                } else {
                    lib.named_editor_mut(t, old)?.clone()
                };
                p.name = name.into();
                if rename {
                    *lib.named_editor_mut(t, old)? = p;
                    if let Some(selected) = lib.selected.get_mut(&t).filter(|n| *n == old) {
                        *selected = name.into();
                    }
                    if t == Target::Mouse {
                        for (&id, n) in &mut lib.onboard {
                            if n == old {
                                lib.stored_slots.entry(id).or_insert_with(|| {
                                    Slot::named(id, if id == 1 { "Default" } else { old })
                                });
                                *n = name.into();
                            }
                        }
                    }
                } else {
                    lib.profiles.push(p);
                }
            }
            Self::Catalog(m) => {
                let set = lib
                    .products
                    .get_mut(&m)
                    .context("This device no longer has a local profile.")?;
                if op == Action::New {
                    set.entries.insert(name.into(), Default::default());
                    crate::game_input::quick::Keyboard::initialize(m, set, name);
                } else {
                    ensure!(
                        set.entries.contains_key(old),
                        "This profile was removed. Reopen Profiles."
                    );
                    // Older imports stored a second preview and its macro
                    // references. Keep a later delete/reset on the same name.
                    if rename && m == NAGA_V2 {
                        for legacy in lib
                            .profiles
                            .iter_mut()
                            .filter(|p| p.target == Target::V2 && p.name == old)
                        {
                            name.clone_into(&mut legacy.name);
                        }
                        if let Some(local) = lib.selected.get_mut(&Target::V2).filter(|s| *s == old)
                        {
                            name.clone_into(local);
                        }
                    }
                    let selected = std::mem::replace(&mut set.selected, old.into());
                    set.copy_active(name.into(), rename);
                    if !rename || selected != old {
                        set.selected = selected;
                    }
                }
            }
        }
        Ok(())
    }
}
impl Dialog {
    fn new(group: Group, old: &str, op: Action, lib: &Library) -> Self {
        let base = if op == Action::New {
            tr("New profile")
        } else {
            old
        };
        let mut name = base.to_owned();
        if op != Action::Rename {
            let mut i = 1;
            while group.name_taken(lib, &name, None) {
                name = format!("{base} ({i})");
                i += 1;
            }
        }
        Self {
            group,
            op,
            old: old.into(),
            name,
            error: String::new(),
            focus: true,
        }
    }
    pub(super) fn actions(
        ui: &mut Ui,
        group: Group,
        old: &str,
        lib: &Library,
        dialog: &mut Option<Dialog>,
    ) {
        for op in [Action::Rename, Action::Duplicate] {
            if small(ui, op.label()).clicked() {
                *dialog = Some(Self::new(group, old, op, lib));
            }
        }
    }
}
impl App {
    pub(in crate::ui) fn profile_actions(&mut self, ui: &mut Ui, target: Target) {
        let group = Group::Dedicated(target);
        let old = self.profile_label(target).to_owned();
        ui.horizontal_wrapped(|ui| {
            for op in [Action::New, Action::Duplicate, Action::Rename] {
                if (op == Action::New || group.contains(&self.library, &old))
                    && command(ui, op.label()).clicked()
                {
                    self.desk.more = false;
                    self.profile_name = Some(Dialog::new(group, &old, op, &self.library));
                }
            }
            self.profile_file_buttons(ui, Some(if target == Target::Dock { DOCK } else { WIRED }));
        });
    }
    pub(in crate::ui) fn profile_name_dialog(&mut self, ctx: &eframe::egui::Context) {
        if self.desk.message.is_some() {
            return;
        }
        let Some(mut d) = self.profile_name.take() else {
            return;
        };
        let mut submit = false;
        let mut close = false;
        let response = Modal::new(Id::new("local-profile-name")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.).clamp(240., 414.));
            heading(ui, match d.op {
                Action::New => tr("New profile"),
                Action::Duplicate => tr("Duplicate profile"),
                Action::Rename => tr("Rename profile"),
            });
            let edit = ui.add(TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
            if std::mem::take(&mut d.focus) {
                edit.request_focus();
            }
            caption(
                ui,
                match d.op {
                    Action::Rename => tr("Changes the local name. Linked slots and macros stay connected."),
                    Action::Duplicate => {
                        tr("Copies the settings and assignments locally. Both profiles use the same macro library.")
                    }
                    Action::New => tr("Creates a local profile. Use Onboard profiles to store it on the device."),
                },
            );
            if !d.error.is_empty() {
                ui.colored_label(Color32::LIGHT_RED, notice(&d.error));
            }
            ui.horizontal_wrapped(|ui| {
                close = command(ui, tr("Cancel")).clicked();
                submit = self.pending.is_none()
                    && (primary(ui, d.op.label(), !d.name.trim().is_empty())
                        || (edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))));
            });
        });
        if close || response.should_close() {
            return;
        }
        if submit && d.op == Action::Rename && d.name.trim() == d.old {
            return;
        }
        if submit && self.save_profile_edits() {
            match self.save_profile_name(d.group, d.op, &d.old, d.name.trim(), None) {
                Ok(()) => return,
                Err(e) => d.error = format!("{e:#}"),
            }
        }
        self.profile_name = Some(d);
    }
    // The ellipsis and Settings use the same conflict checks and alias updates.
    // The menu selects a new local copy without selecting a firmware slot.
    pub(in crate::ui) fn save_profile_name(
        &mut self,
        group: Group,
        op: Action,
        old: &str,
        name: &str,
        menu_pid: Option<u16>,
    ) -> Result<()> {
        if op == Action::Rename && old == name {
            ensure!(
                group.contains(&self.library, old),
                "This profile was removed. Reopen Profiles."
            );
            return Ok(());
        }
        let mut next = self.library.clone();
        let menu_product = match (group, menu_pid) {
            (Group::Catalog(model), Some(pid)) => {
                let p = PRODUCTS
                    .get(&pid)
                    .filter(|p| p.model == model)
                    .context("The selected device changed.")?;
                let set = next.products.entry(model).or_default();
                ensure!(set.selected == old, "The selected profile changed.");
                Some(p)
            }
            _ => None,
        };
        group.change(&mut next, op, old, name)?;
        if op != Action::Rename {
            match group {
                Group::Dedicated(target) => {
                    next.selected.insert(target, name.into());
                }
                Group::Catalog(model) if menu_product.is_some() => {
                    next.products.get_mut(&model).unwrap().selected = name.into();
                }
                _ => {}
            }
        }
        if op == Action::Rename {
            return self.save_profile_links(next, group, old, Some(name), false);
        }
        self.commit_library(next)?;
        if let Some(p) = menu_product {
            self.preview_catalog_profile(p, name);
        } else if let Group::Dedicated(target) = group
            && let Some(i) = self
                .library
                .profiles
                .iter()
                .position(|p| p.target == target && p.name == name)
        {
            self.load_local_profile(target, Some(i), menu_pid.is_some());
        }
        self.msg = format!("Saved “{name}” on this computer.");
        Ok(())
    }
    pub(in crate::ui) fn profile_renamed(&mut self, group: Group, old: &str, name: &str) {
        match group {
            Group::Dedicated(target) => {
                if target == Target::Mouse {
                    self.remembered.rename_local_mouse(old, name);
                }
                let draft = if target == Target::Dock {
                    &mut self.desk.dock
                } else {
                    &mut self.p
                };
                if draft.name == old {
                    name.clone_into(&mut draft.name);
                }
                if let Some(n) = self.save_as.get_mut(&target).filter(|n| n.as_str() == old) {
                    name.clone_into(n);
                }
            }
            Group::Catalog(model) => self.product.renamed_profile(model, old, name),
        }
        self.switching.rename_local(group, old, name);
        self.msg = format!("Saved “{name}” on this computer.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_name_is_a_no_op_even_with_case_sensitive_imports() {
        let mut lib = Library::default();
        let p = lib.products.entry(NAGA_V2).or_default();
        p.entries.insert("default".into(), Default::default());
        let before = lib.clone();
        let group = Group::Catalog(NAGA_V2);
        group
            .change(&mut lib, Action::Rename, "Default", "Default")
            .unwrap();
        assert_eq!(lib, before);
        assert!(
            group
                .change(&mut lib, Action::Rename, "Missing", "Missing")
                .is_err()
        );
    }

    #[test]
    fn changing_case_cannot_overwrite_a_separate_imported_profile() {
        for group in [Group::Dedicated(Target::Mouse), Group::Catalog(NAGA_V2)] {
            let mut lib = Library::default();
            for name in ["Desk", "desk", "Work"] {
                lib.profiles.push(Profile {
                    name: name.into(),
                    ..Default::default()
                });
                lib.products
                    .entry(NAGA_V2)
                    .or_default()
                    .entries
                    .insert(name.into(), Default::default());
            }
            let original = lib.clone();
            assert!(
                group
                    .change(&mut lib, Action::Rename, "Desk", "desk")
                    .is_err()
            );
            assert_eq!(lib, original);
            group
                .change(&mut lib, Action::Rename, "Work", "WORK")
                .unwrap();
            assert!(group.contains(&lib, "WORK"));
            assert!(!group.contains(&lib, "Work"));
        }
    }

    #[test]
    fn rename_preserves_firmware_identity_and_duplicate_gets_no_slot() {
        let mut lib = Library::default();
        for t in [Target::Mouse, Target::Dock] {
            let p = Profile {
                target: t,
                name: "Desk".into(),
                ..Default::default()
            };
            lib.profiles.push(p);
            lib.selected.insert(t, "Desk".into());
        }
        lib.onboard.insert(2, "Desk".into());
        let group = Group::Dedicated(Target::Mouse);
        group
            .change(&mut lib, Action::Rename, "Desk", "Office")
            .unwrap();
        assert_eq!(lib.mouse_slot(2).unwrap().label, "Desk");
        assert_eq!(lib.onboard[&2], "Office");
        assert_eq!(lib.selected[&Target::Mouse], "Office");
        assert_eq!(lib.selected[&Target::Dock], "Desk");
        group
            .change(&mut lib, Action::Duplicate, "Office", "Second")
            .unwrap();
        assert_eq!(lib.onboard.len(), 1);
        assert_eq!(lib.profiles[2].name, "Second");
        assert!(
            group
                .change(&mut lib, Action::Rename, "Second", "OFFICE")
                .is_err()
        );
        assert!(group.change(&mut lib, Action::New, "", "On mouse").is_err());
    }
    #[test]
    fn renaming_an_inactive_catalog_profile_preserves_alias_and_selection() {
        let mut lib = Library::default();
        let model = 7;
        let p = lib.products.entry(model).or_default();
        p.entries.insert("Away".into(), Default::default());
        p.link_slot(2, Some(1), "Away".into());
        Group::Catalog(model)
            .change(&mut lib, Action::Rename, "Away", "Play")
            .unwrap();
        let p = &lib.products[&model];
        assert_eq!(p.stored_slots[&2].label, "Away");
        assert_eq!(p.keymaps[&2][&1], "Play");
        assert_eq!(p.selected, "Default");
    }
}
