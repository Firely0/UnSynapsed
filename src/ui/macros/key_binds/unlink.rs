//! Keep the macro, the onboard copy, and every other profile intact.
use super::*;
use crate::ui::shortcuts::stand::StandLink;

#[derive(Clone)]
pub(super) struct MouseLink {
    pub profile: String,
    pub label: String,
    pub key: u16,
    pub expected: Assignment,
}
impl MouseLink {
    fn matches(&self, p: &Profile) -> bool {
        p.maps.get(&self.key) == Some(&self.expected.binding)
            && p.macro_names.get(&self.key) == self.expected.name.as_ref()
    }
    fn forget(&self, p: &mut Profile) {
        p.maps.remove(&self.key);
        p.macro_names.remove(&self.key);
    }
    fn unlink(&self, library: &mut Library) -> bool {
        let Some(p) = library
            .profiles
            .iter_mut()
            .find(|p| p.target == Target::Mouse && p.name == self.profile)
        else {
            return false;
        };
        if !self.matches(p) {
            return false;
        }
        self.forget(p);
        true
    }
}
#[derive(Clone)]
pub(super) enum Removal {
    Catalog(OldAssignment),
    Mouse(MouseLink),
    Stand(StandLink),
}
impl Removal {
    fn title(&self, app: &App) -> String {
        let (device, profile, label) = match self {
            Self::Catalog(l) => (PRODUCTS[&l.model].name, &l.profile, l.label.as_str()),
            Self::Mouse(l) => (route(app.pid).model.name, &l.profile, l.label.as_str()),
            Self::Stand(l) => (PRODUCTS[&l.pid].name, &l.profile, l.label),
        };
        format!("{device} · {profile} · {label}")
    }
    pub(super) fn open(self) -> Choice {
        Choice {
            removal: Some(self),
            ..Default::default()
        }
    }
    fn binding(&self) -> Option<&Binding> {
        match self {
            Self::Catalog(l) => Some(&l.expected.binding),
            Self::Mouse(l) => Some(&l.expected.binding),
            Self::Stand(_) => None,
        }
    }
}

impl App {
    fn unlink_assignment(&mut self, old: &Removal, name: &str) -> bool {
        if let Removal::Stand(link) = old {
            return self.unlink_stand_macro(link, name);
        }
        let mut next = self.library.clone();
        let mut refresh = None;
        let ok = match old {
            Removal::Mouse(link) => {
                if self.assignment_profile() == Some(link.profile.as_str()) && link.matches(&self.p)
                {
                    refresh = Some(link);
                }
                link.unlink(&mut next)
            }
            Removal::Catalog(link) => link.unlink(&mut next),
            Removal::Stand(_) => unreachable!(),
        };
        if !ok {
            self.info("This assignment changed. Reopen it to review the current binding.");
            return true;
        }
        if !self.update_library(next) {
            return false;
        }
        if let Removal::Catalog(link) = old
            && link.layer == 0
        {
            self.edit_local_approvals(link.model, |a| a.forget(&link.profile, &[&link.key]));
        }
        // A device read can own the live settings while Customize is
        // showing saved assignments. Never reset the remaining buttons.
        if let Some(link) = refresh {
            link.forget(&mut self.p);
            if !self.desk.assignment && self.selected == link.key as u8 {
                self.select_button(self.selected);
            }
        }
        true
    }

    pub(super) fn review_removal(&mut self, ui: &mut Ui, old: &Removal) -> bool {
        heading(ui, tr("Remove Key Bind"));
        ui.label(old.title(self));
        let Some(name) = self.editor.saved.clone() else {
            return true;
        };
        if let Some(key) = old.binding() {
            let desktop = self.desktop_macro_name(key);
            if !key.kind.is_macro() && desktop != Some(name.as_str()) {
                ui.label(tr("The shortcut changed. Reopen Key Binds to review it."));
                return ui.button(tr("Close")).clicked();
            }
            caption(
                ui,
                trf!(
                    "Remove “{0}” from this local profile? The macro stays in your library. Onboard buttons keep their current actions until you update the device.",
                    name
                ),
            );
            if desktop.is_some() {
                caption(
                    ui,
                    tr(
                        "The keyboard shortcut is shared. You can remove it separately in App Shortcuts.",
                    ),
                );
            }
        } else {
            caption(
                ui,
                trf!(
                    "Remove “{0}” from this stand event? Your other events and the macro stay intact.",
                    name
                ),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                return true;
            }
            if self.dirty() {
                caption(ui, tr("Save or discard your macro changes first."));
            } else if self.pending.is_some() {
                caption(ui, tr("Wait for the current device operation to finish."));
            } else if ui.button(tr("Clear local assignment")).clicked() {
                return self.unlink_assignment(old, &name);
            }
            false
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clearing_one_mouse_layer_verifies_the_name_even_with_equal_slot_ids() {
        let mut library = Library::default();
        let mut mouse = Profile {
            name: "First".into(),
            ..Default::default()
        };
        let mut b = Binding::new(ActionKind::MacroRepeat);
        b.value = 0;
        for id in [65, 321] {
            mouse.maps.insert(id, b.clone());
            mouse.macro_names.insert(id, "Jump".into());
        }
        library.profiles.push(mouse.clone());
        mouse.name = "Second".into();
        library.profiles.push(mouse);
        let link = MouseLink {
            profile: "First".into(),
            label: "1".into(),
            key: 321,
            expected: Assignment {
                binding: b,
                name: Some("Jump".into()),
            },
        };
        library.profiles[0]
            .macro_names
            .insert(321, "Changed".into());
        assert!(!link.unlink(&mut library));
        assert!(library.profiles[0].maps.contains_key(&321));
        library.profiles[0].macro_names.insert(321, "Jump".into());
        assert!(link.unlink(&mut library));
        assert!(!library.profiles[0].maps.contains_key(&321));
        assert!(!library.profiles[0].macro_names.contains_key(&321));
        assert!(library.profiles[0].maps.contains_key(&65));
        assert!(link.matches(&library.profiles[1]));
    }
}
