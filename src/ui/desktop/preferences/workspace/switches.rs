//! Review changes to macro targets and shortcut approvals against the same
//! pair of local files. A slot rename must also match the firmware identity.
use super::*;
use crate::{
    bindings::{Step, switch::Action},
    ui::{profiles::editor_name, switching::saved_slot},
};
use std::collections::BTreeSet;

type Rows = BTreeSet<(String, u8)>;

pub(super) struct Review {
    title: String,
    removing: bool,
    local: BTreeSet<String>,
    removed_keys: BTreeSet<String>,
    changed: Rows,
    callers: BTreeSet<String>,
    stale: Rows,
}

impl Review {
    pub(super) fn stage(
        before: &Library,
        after: &mut Library,
        desktop: &mut Preferences,
        group: Group,
        old: &str,
        new: Option<&str>,
    ) -> Option<Box<Self>> {
        // Resolve only names whose slot survived the rename with exactly
        // the same key. A missing or replaced slot needs manual selection.
        let model = group.editor_pid();
        let local_model = group.link_id();
        let mut removed_keys = BTreeSet::new();
        if let Some(model) = local_model {
            desktop.global.retain(|link| {
                if let Some(key) = link.local_switch_trigger(model, old) {
                    removed_keys.insert(key);
                    return false;
                }
                true
            });
        }
        let mut targets = BTreeMap::new();
        let mut parents = BTreeMap::<String, BTreeSet<String>>::new();
        for m in &before.macros {
            for step in &m.steps {
                match step {
                    Step::Switch(action) => {
                        if let Action::Profile {
                            model: target,
                            slot,
                            name,
                            ..
                        } = action.as_ref()
                            && *target == model
                            && name == old
                            && let Some(new) = new
                            && let Some((was, key)) = saved_slot(before, group, slot.id)
                            && was == old
                            && saved_slot(after, group, slot.id) == Some((new, key.clone()))
                        {
                            targets.insert(slot.id, key);
                        }
                    }
                    Step::Macro(callee) => {
                        parents
                            .entry(callee.clone())
                            .or_default()
                            .insert(m.name.clone());
                    }
                    _ => {}
                }
            }
        }
        let mut changed = Rows::new();
        let mut stale = Rows::new();
        let mut local = BTreeSet::new();
        for m in &mut after.macros {
            for step in &mut m.steps {
                let Step::Switch(action) = step else { continue };
                if let Action::Local(saved) = action.as_ref()
                    && Some(saved.model) == local_model
                    && saved.name == old
                {
                    **action = saved.unapproved(new);
                    local.insert(m.name.clone());
                } else if let Some(new) = new
                    && let Action::Profile {
                        model: target,
                        slot,
                        name,
                        ..
                    } = action.as_mut()
                    && *target == model
                    && name == old
                {
                    let row = (m.name.clone(), slot.id);
                    if targets.get(&slot.id) == Some(slot) {
                        new.clone_into(name);
                        changed.insert(row);
                    } else {
                        stale.insert(row);
                    }
                }
            }
        }
        if changed.is_empty() && stale.is_empty() && local.is_empty() && removed_keys.is_empty() {
            return None;
        }
        // Playback reviews the expanded sequence, including nested calls.
        // List callers here but do not replace any stored approvals.
        let mut pending = changed
            .iter()
            .map(|(name, _)| name.clone())
            .chain(local.iter().cloned())
            .collect::<Vec<_>>();
        let mut callers = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if let Some(used_by) = parents.remove(&name) {
                for parent in used_by {
                    if callers.insert(parent.clone()) {
                        pending.push(parent);
                    }
                }
            }
        }
        for (name, _) in &changed {
            callers.remove(name);
        }
        callers.retain(|n| !local.contains(n));
        let editor = editor_name(group.editor_pid());
        Some(Box::new(Self {
            title: match new {
                Some(new) => format!("{editor} · {old} → {new}"),
                None => format!("{editor} · {old}"),
            },
            removing: new.is_none(),
            local,
            removed_keys,
            changed,
            callers,
            stale,
        }))
    }

    pub(super) fn show(&self, ui: &mut Ui) {
        heading(
            ui,
            if self.removing {
                tr("Remove local profile?")
            } else {
                tr("Rename profile")
            },
        );
        ui.add(Label::new(&self.title).wrap());
        let rows = |ui: &mut Ui, list: &Rows| {
            for (name, slot) in list {
                ui.add(Label::new(trf!("Slot {0} · {1}", slot, name)).wrap());
            }
        };
        ScrollArea::vertical()
            .max_height(ui.ctx().content_rect().height() * 0.45)
            .show(ui, |ui| {
                if !self.changed.is_empty() {
                    caption(
                        ui,
                        tr("Update these macro switches. Review and save linked shortcuts again."),
                    );
                    rows(ui, &self.changed);
                }
                if !self.removed_keys.is_empty(){
                    caption(ui,tr("Remove these local profile shortcuts. Reassign any buttons that send these keys."));
                    for key in &self.removed_keys {ui.add(Label::new(key).wrap());}
                }
                if !self.local.is_empty(){
                    caption(ui,tr("These macro steps will need a new local profile review."));
                }
                for name in self.local.iter().chain(&self.callers) {
                    ui.add(Label::new(trf!("Macro · {0} · Review required", name)).wrap());
                }
                if !self.stale.is_empty() {
                    caption(
                        ui,
                        tr("These switches no longer match a saved slot and will stay unchanged."),
                    );
                    rows(ui, &self.stale);
                }
            });
        ui.separator();
    }
}
