//! Saving a library entry does not update a flash copy. Find every affected
//! assignment, including callers, and reuse the normal hardware review.
//! Never run a write from migration, a slot notification or opening a page.
use super::*;
use crate::catalog::{
    PRODUCTS,
    onboard::{self as storage, Request, Response},
};
use crate::ui::product_page::memory;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Copy {
    model: u16,
    slot: u8,
    map: Option<u8>,
    name: String,
    actions: Vec<String>,
    local_only: Option<String>,
}
#[derive(Default)]
pub(super) struct Changes {
    saved: String,
    copies: Vec<Copy>,
    reading: Option<(u16, Copy)>,
    preview: Option<Box<storage::Review>>,
}

fn changed_roots(
    before: &[Sequence],
    after: &[Sequence],
    old: &str,
    name: &str,
) -> BTreeMap<String, Option<String>> {
    // Traverse the reverse call graph only once. An unrelated invalid draft
    // must not prevent the changed macro's assignments being reviewed.
    let mut parents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for m in after {
        for s in &m.steps {
            if let Step::Macro(child) = s {
                parents.entry(child).or_default().push(&m.name);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec![name];
    let mut changed = BTreeMap::new();
    while let Some(root) = stack.pop() {
        if !seen.insert(root) {
            continue;
        }
        if let Some(p) = parents.get(root) {
            stack.extend(p.iter().copied());
        }
        let Some(next) = after.iter().find(|m| m.name == root) else {
            continue;
        };
        let previous = before
            .iter()
            .find(|m| m.name == if root == name { old } else { root });
        let encoded = next.encode_in(after);
        if let (Ok(bytes), Some(Ok(original))) = (&encoded, previous.map(|m| m.encode_in(before)))
            && *bytes == original
        {
            continue;
        }
        changed.insert(root.to_owned(), encoded.err().map(|e| format!("{e:#}")));
    }
    changed
}

impl Changes {
    pub(super) fn between(
        before: &Library,
        after: &Library,
        old: Option<&str>,
        name: &str,
    ) -> Self {
        let Some(old) = old else {
            return Self::default();
        };
        if before
            .macros
            .iter()
            .find(|s| s.name == old)
            .map(|m| &m.steps)
            == after
                .macros
                .iter()
                .find(|s| s.name == name)
                .map(|m| &m.steps)
        {
            return Self::default();
        }
        let affected = changed_roots(&before.macros, &after.macros, old, name);
        let mut copies = vec![];
        let mut collect = |model, slot, map, name: &str, roots: BTreeSet<&String>| {
            let names = roots
                .into_iter()
                .filter(|r| affected.contains_key(*r))
                .cloned()
                .collect::<Vec<_>>();
            if !names.is_empty() {
                copies.push(Copy {
                    model,
                    slot,
                    map,
                    name: name.to_owned(),
                    local_only: names.iter().find_map(|n| affected[n].clone()),
                    actions: names,
                });
            }
        };
        for (&slot, n) in &after.onboard {
            if let Some(p) = after
                .profiles
                .iter()
                .find(|p| p.target == Target::Mouse && p.name == *n)
            {
                collect(WIRED, slot, None, n, p.local_names().collect());
            }
        }
        for (&model, profiles) in &after.products {
            let mut collect_profile = |slot, map, n: &String| {
                if let Some(layers) = profiles.entries.get(n) {
                    collect(
                        model,
                        slot,
                        map,
                        n,
                        layers
                            .iter()
                            .flat_map(|l| l.values())
                            .filter(|a| a.binding.kind.is_macro() && a.binding.value == 0)
                            .filter_map(|a| a.name.as_ref())
                            .collect(),
                    );
                }
            };
            for (&slot, n) in &profiles.onboard {
                if !profiles.keymaps.contains_key(&slot) {
                    collect_profile(slot, None, n);
                }
            }
            for (&slot, keymaps) in &profiles.keymaps {
                for (&map, n) in keymaps {
                    collect_profile(slot, Some(map), n);
                }
            }
        }
        Self {
            saved: name.into(),
            copies,
            ..Default::default()
        }
    }
}
impl App {
    pub(in crate::ui) fn macro_update_open(&self) -> bool {
        let d = &self.editor.updates;
        !d.copies.is_empty() || d.reading.is_some() || d.preview.is_some()
    }
    pub(in crate::ui) fn macro_review_reply(
        &mut self,
        pid: u16,
        result: Result<Response, String>,
    ) -> Option<Result<Response, String>> {
        let Some((target, copy)) = &self.editor.updates.reading else {
            return Some(result);
        };
        if *target != pid {
            return Some(result);
        }
        if let Ok(Response::Preview(plan)) = result {
            let matches = self.library.products.get(&copy.model).is_some_and(|set| {
                set.onboard.get(&copy.slot) == Some(&copy.name)
                    && plan.keymap() == copy.map
                    && copy.map.is_none_or(|id| {
                        set.keymaps.get(&copy.slot).and_then(|m| m.get(&id)) == Some(&copy.name)
                    })
                    && plan.inventory.key(copy.slot).is_ok_and(|now| {
                        set.stored_slots
                            .get(&copy.slot)
                            .is_none_or(|k| k.matches(&now))
                    })
            });
            if matches
                && plan.source.pid == pid
                && plan.slot == copy.slot
                && plan.source.name == copy.name
            {
                self.editor.updates.preview = Some(plan);
            } else {
                self.info(
                    "The onboard slot changed. Open Onboard profiles and review the device again.",
                );
            }
            self.editor.updates.reading = None;
            return None;
        }
        self.editor.updates.reading = None;
        Some(result)
    }
    pub(in crate::ui) fn macro_updates_dialog(&mut self, ctx: &Context) {
        if !self.macro_update_open()
            || self.closing
            || self.onboard.is_some()
            || self.editor.pending.is_some()
            || self.editor.rename.is_some()
            || self.confirmation.is_some()
            || self.desk.message.is_some()
            || self.import_modal()
            || self.recorder.is_some()
            || self.pending.is_some()
        {
            return;
        }
        let mut d = std::mem::take(&mut self.editor.updates);
        let mut close = false;
        let mut open = None;
        let mut store = false;
        let mut back = false;
        let m = Modal::new(Id::new("saved-macro-copies")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(260., 530.));
            heading(ui, tr("Onboard macro copies"));
            if let Some(review) = &d.preview {
                let p = &PRODUCTS[&review.source.pid];
                ui.label(p.name);
                let upload = ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 235.).max(100.))
                    .show(ui, |ui| memory::summary(ui, p, review))
                    .inner;
                let unchanged =
                    self.hardware.connected.contains(&p.pid) && memory::named_source(&self.library, p, &review.source.name).as_ref() == Some(&review.source);
                if !unchanged {
                    ui.label(tr("The device or profile changed. Review it again."));
                }
                let warning = self.hardware.lighting_save_warning(
                    p.pid,
                    tr("This update includes lighting. Enable Manage device lighting in Settings to save it to the device.")
                ).filter(|_| review.settings.has_lighting());
                if let Some(warning) = warning {
                    caption(ui, warning);
                }
                ui.horizontal_wrapped(|ui| {
                    back = command(ui, tr("Back")).clicked();
                    store = primary(ui, if upload { tr("Upload macros and save to device") } else { tr("Save to device") }, unchanged && warning.is_none());
                });
                return;
            }
            ui.label(trf!("Saved “{0}” locally. These profiles still have separate onboard copies.", d.saved));
            caption(
                ui,
                tr("Review each profile before replacing its settings and assignments. Keeping the local edit leaves the device unchanged."),
            );
            ScrollArea::vertical().max_height((ctx.content_rect().height() - 255.).max(100.)).show(ui, |ui| {
                for (i, c) in d.copies.iter().enumerate() {
                    ui.separator();
                    ui.push_id(i, |ui| {
                        ui.strong(trf!("{0} · {1} · Slot {2}", games::device_name(c.model), c.name, c.slot));
                        if let Some(id) = c.map {
                            ui.label(trf!("Keymap {0}", id));
                            if self.library.products.get(&c.model).is_none_or(|s| s.onboard.get(&c.slot) != Some(&c.name)) {
                                caption(ui, tr("Switch to this keymap in Onboard profiles before updating its assignments."));
                                return;
                            }
                        }
                        ui.label(c.actions.join(", "));
                        if let Some(reason) = &c.local_only {
                            caption(ui, reason);
                            return;
                        }
                        if c.model == WIRED && self.hardware.lighting_paused(route(self.pid).pid) {
                            caption(ui, tr("This update includes lighting. Enable Manage device lighting in Settings to save it to the mouse."));
                            return;
                        }
                        let pid = if c.model == WIRED {
                            self.ready().then_some(self.pid)
                        } else {
                            self.hardware
                                .profile_connection(c.model)
                                .filter(|p| self.hardware.connected.contains(p) && storage::spec(*p).is_some())
                        };
                        if let Some(pid) = pid {
                            if command(ui, tr("Review update")).clicked() {
                                open = Some((i, pid));
                            }
                        } else {
                            caption(ui, tr("Connect the device to review this copy."));
                        }
                    });
                }
            });
            ui.separator();
            close = command(ui, tr("Keep local only")).clicked();
        });
        if close || m.should_close() {
            return;
        }
        if back {
            d.preview = None;
        }
        if store && let Some(plan) = d.preview.take() {
            d.copies.retain(|c| {
                c.model != PRODUCTS[&plan.source.pid].model
                    || c.slot != plan.slot
                    || c.map != plan.keymap()
            });
            self.send(Job::Memory(Request::Store(plan)));
        }
        if let Some((index, pid)) = open {
            let copy = d.copies[index].clone();
            if copy.model == WIRED {
                self.review_changed_mouse(&copy.name, copy.slot);
                if self.onboard.is_some() {
                    d.copies.remove(index);
                }
            } else if let Some(source) =
                memory::named_source(&self.library, &PRODUCTS[&pid], &copy.name)
            {
                self.send(Job::Memory(Request::Review(
                    Box::new(source),
                    copy.slot,
                    false,
                )));
                if self.pending.is_some() {
                    d.reading = Some((pid, copy));
                }
            }
        }
        self.editor.updates = d;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Library {
        let mut b = Binding::new(ActionKind::MacroRepeat);
        b.value = 0;
        let mut p = Profile {
            name: "Game".into(),
            ..Default::default()
        };
        for k in [321, 65] {
            p.maps.insert(k, b.clone());
            p.macro_names.insert(k, "Caller".into());
        }
        let mut lib = Library::default();
        lib.profiles.push(p);
        lib.onboard.insert(1, "Game".into());
        let set = lib.products.entry(NAGA_V2).or_default();
        set.entries.get_mut("Default").unwrap()[0].insert(
            "Side".into(),
            crate::product::Assignment {
                binding: b,
                name: Some("Jump".into()),
            },
        );
        set.onboard.insert(1, "Default".into());
        lib.macros = vec![
            Sequence {
                name: "Jump".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            },
            Sequence {
                name: "Caller".into(),
                steps: vec![Step::Macro("Jump".into())],
            },
        ];
        lib
    }
    #[test]
    fn direct_and_nested_assignments_are_reviewed_once_per_location() {
        let before = example();
        let mut after = before.clone();
        after.macros[0].steps = vec![Step::Down(6), Step::Up(6)];
        let changes = Changes::between(&before, &after, Some("Jump"), "Jump");
        assert_eq!(changes.copies.len(), 2);
        assert_eq!(changes.copies[0].actions, ["Caller"]);
        assert_eq!(changes.copies[1].actions, ["Jump"]);
        assert!(changes.copies.iter().all(|c| c.local_only.is_none()));
        after.products.get_mut(&NAGA_V2).unwrap().keymaps.insert(
            1,
            BTreeMap::from([(1, "Default".into()), (2, "Default".into())]),
        );
        let changes = Changes::between(&before, &after, Some("Jump"), "Jump");
        assert_eq!(
            changes.copies.iter().map(|c| c.map).collect::<Vec<_>>(),
            [None, Some(1), Some(2)]
        );
    }
    #[test]
    fn unchanged_encoded_actions_do_not_require_new_uploads() {
        let before = example();
        let mut after = before.clone();
        after.macros[0].steps.insert(0, Step::LoopStart(1));
        after.macros[0].steps.push(Step::LoopEnd);
        assert!(
            Changes::between(&before, &after, Some("Jump"), "Jump")
                .copies
                .is_empty()
        );
        let mut after = before.clone();
        after.macros[0].name = "Leap".into();
        after.macros[1].steps = vec![Step::Macro("Leap".into())];
        assert!(
            Changes::between(&before, &after, Some("Jump"), "Leap")
                .copies
                .is_empty()
        );
    }
    #[test]
    fn offline_only_edits_survive_and_do_not_propose_an_invalid_upload() {
        let before = example();
        let mut after = before.clone();
        after.macros[0].steps.push(Step::Offset(10, 15));
        let changes = Changes::between(&before, &after, Some("Jump"), "Jump");
        assert_eq!(changes.copies.len(), 2);
        assert!(changes.copies.iter().all(|c| c.local_only.is_some()));
        after.onboard.clear();
        after.products.clear();
        assert!(
            Changes::between(&before, &after, Some("Jump"), "Jump")
                .copies
                .is_empty()
        );
    }
}
