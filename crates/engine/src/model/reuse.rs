//! A reuse decision belongs to one preview. Never persist aliases or
//! infer the user's intent from a name, folder, or numbered suffix.
use super::Library;
use crate::bindings::{Sequence, Step, motion};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, OnceLock},
};

type Owners = HashMap<Slot, String>;

/// The user may change aliases during review. Keep the destination's
/// shortcut targets fixed across every preview of that same input.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Choices {
    pub aliases: BTreeMap<String, String>,
    macro_links: BTreeSet<String>,
    reviewed: Option<Arc<OnceLock<Owners>>>,
}

impl Choices {
    pub fn protecting(macro_links: BTreeSet<String>) -> Self {
        Self {
            macro_links,
            ..Self::default()
        }
    }

    /// Start a new selection. On replay, an automatic match must not take
    /// a saved macro used by another source in the original preview.
    pub fn begin_review(&mut self) {
        self.aliases.clear();
        self.reviewed = Some(Default::default());
    }

    /// A read can be retried even after verification. Keep new claims private
    /// to one attempt, but let a replay use its already accepted owners.
    pub fn for_snapshot(&self) -> Self {
        let mut attempt = self.clone();
        if self.reviewed.as_ref().is_some_and(|r| r.get().is_none()) {
            attempt.reviewed = Some(Default::default());
        }
        attempt
    }

    pub fn accept_snapshot(&self, attempt: Self) {
        if let (Some(review), Some(candidate)) = (&self.reviewed, attempt.reviewed)
            && review.get().is_none()
            && let Some(owners) = Arc::unwrap_or_clone(candidate).into_inner()
        {
            let _ = review.set(owners);
        }
    }

    fn owners(&self) -> Option<&Owners> {
        self.reviewed.as_ref()?.get()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn reusing(aliases: BTreeMap<String, String>) -> Self {
        Self {
            aliases,
            ..Self::default()
        }
    }
}

/// Keep the original preview's names even when reusing a child makes its
/// caller identical to a saved macro. A later literal "Name (2)" must not
/// take the caller's choice or metadata. Copy the added actions only while
/// replaying choices. The saved prefix is shared with the working library.
#[derive(Default)]
pub struct Session {
    choices: Choices,
    saved: usize,
    // Resolve every button against the same original library. A skipped
    // assignment or a reuse decision must not change which names are free.
    reserved: OnceLock<BTreeSet<String>>,
    staged: Vec<Staged>,
    // A profile can resolve a separate dependency graph for each button.
    // Keep automatic ownership across those graphs without cloning events.
    owners: Owners,
    undo: Vec<Change>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Preview(usize),
    Actual(usize),
}

enum Change {
    Claimed(Slot),
    Staged,
}

struct Staged {
    original: Sequence,
    destination: usize,
}

/// Only one append-only merge uses these indexes. A subsequent group, edit
/// or rollback always starts with the names actually in the library.
#[derive(Default)]
pub(super) struct Resolver<'a> {
    originals: BTreeMap<&'a str, String>,
    ambiguous: BTreeSet<&'a str>,
    preview: Names,
    actual: Names,
}

#[derive(Default)]
struct Names {
    indexed: Option<usize>,
    // None is an ambiguous saved name. It occupies a slot but cannot match.
    exact: HashMap<String, Option<usize>>,
    numbered: HashMap<String, Vec<Option<usize>>>,
}

impl Names {
    fn resolve(
        &mut self,
        seq: &mut Sequence,
        saved: &[Sequence],
        staged: &[Staged],
        reserved: &BTreeSet<String>,
        available: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        let get = |i: usize| {
            saved
                .get(i)
                .unwrap_or_else(|| &staged[i - saved.len()].original)
        };
        let count = saved.len() + staged.len();
        // Single-action profile imports are common. Pay for an index only
        // on a second lookup, including the first numbered-name collision.
        let start = self.indexed.replace(0);
        if start.is_none() && !reserved.contains(&seq.name) {
            let mut matches = (0..count).filter(|&i| get(i).name == seq.name);
            let i = matches.next()?;
            if matches.next().is_none() && available(i) && get(i).same_import(seq) {
                return Some(i);
            }
        }
        for i in start.unwrap_or(0)..count {
            self.exact
                .entry(get(i).name.clone())
                .and_modify(|e| *e = None)
                .or_insert(Some(i));
        }
        self.indexed = Some(count);
        let lookup = |name: &str| {
            self.exact
                .get(name)
                .copied()
                .or_else(|| reserved.contains(name).then_some(None))
        };
        if let Some(i) = lookup(&seq.name)?
            && available(i)
            && get(i).same_import(seq)
        {
            return Some(i);
        }
        let base = &seq.name[..seq.name.floor_char_boundary(80)];
        // Track only the uninterrupted run starting at (2). Never infer an
        // alias from a literal suffix, or reuse a copy beyond a numbering gap.
        let occupied = self.numbered.entry(base.to_owned()).or_default();
        let mut n = 0;
        loop {
            if n == occupied.len() {
                let name = format!("{base} ({})", n + 2);
                let Some(entry) = lookup(&name) else {
                    seq.name = name;
                    return None;
                };
                occupied.push(entry);
            }
            if let Some(i) = occupied[n]
                && available(i)
                && get(i).same_actions(seq)
            {
                seq.name.clone_from(&get(i).name);
                return Some(i);
            }
            n += 1;
        }
    }
}

impl<'a> Resolver<'a> {
    pub(super) fn for_group(drafts: &'a [Sequence]) -> Self {
        let mut resolver = Self::default();
        if drafts.len() < 2 {
            return resolver;
        }
        // Mixed actions under one name cannot be a call target. Keep
        // their established matching rules without weakening other names.
        let mut seen = BTreeMap::new();
        for seq in drafts {
            if let Some(previous) = seen.insert(seq.name.as_str(), seq)
                && !previous.same_actions(seq)
            {
                resolver.ambiguous.insert(&seq.name);
            }
        }
        resolver
    }

    pub(super) fn insert(
        &mut self,
        library: &mut Library,
        mut seq: Sequence,
        reserved: &BTreeSet<String>,
        available: impl Fn(usize) -> bool,
    ) -> usize {
        if let Some(i) = self
            .actual
            .resolve(&mut seq, &library.macros, &[], reserved, available)
        {
            return i;
        }
        library.macros.push(seq);
        library.macros.len() - 1
    }
}

impl Library {
    /// Imports append macros. Check only the final selection against current
    /// shortcuts before saving. If the desktop couldn't be read, a change
    /// that doesn't add any macros can still proceed.
    pub fn preserves_macro_links(&self, before: &Self, links: Option<&BTreeSet<String>>) -> bool {
        self.macros
            .iter()
            .skip(before.macros.len())
            .all(|m| links.is_some_and(|names| !names.contains(&m.name)))
    }

    pub(super) fn missing_macro_targets(&self, mut names: BTreeSet<String>) -> BTreeSet<String> {
        for profile in &self.profiles {
            names.extend(profile.macro_names.values().cloned());
        }
        for set in self.products.values() {
            names.extend(set.assignments().filter_map(|a| a.name.clone()));
        }
        for step in self.macros.iter().flat_map(|m| &m.steps) {
            if let Step::Macro(name) = step {
                names.insert(name.clone());
            }
        }
        for saved in &self.macros {
            names.remove(&saved.name);
        }
        names
    }

    /// Keep absent targets of local shortcuts and assignments absent. An
    /// imported macro must not become the missing half of a local action,
    /// even when the action currently points to a numbered alias.
    pub fn merge_avoiding<'a>(
        &mut self,
        drafts: &'a [Sequence],
        reserved: BTreeSet<String>,
    ) -> Result<BTreeMap<&'a str, String>> {
        self.merge_group(drafts, &Choices::protecting(reserved))
    }
}

fn redirect(source: &Sequence, names: &BTreeMap<&str, String>) -> Sequence {
    let mut seq = source.clone();
    for step in &mut seq.steps {
        if let Step::Macro(name) = step
            && !name.is_empty()
        {
            name.clone_from(&names[name.as_str()]);
        }
    }
    seq
}

pub struct Match {
    pub incoming: String,
    pub candidates: Arc<Vec<String>>,
    pub references: Vec<String>,
}

/// Confirm leaves first. A missing, ambiguous, passive or circular call
/// never reaches the ready list, including through another saved macro.
pub fn linkable(group: &[Sequence]) -> BTreeSet<&str> {
    let mut counts = BTreeMap::new();
    for m in group {
        *counts.entry(m.name.as_str()).or_insert(0usize) += 1;
    }
    let mut parents = BTreeMap::<&str, Vec<&str>>::new();
    let mut pending = BTreeMap::new();
    let mut ready = vec![];
    for m in group {
        let name = m.name.as_str();
        if counts[name] != 1
            || name.trim().is_empty()
            || name.len() > 99
            || name.contains('\0')
            || m.steps.iter().all(|s| matches!(s, Step::Part(_)))
            || m.steps.iter().any(|s| matches!(s, Step::LegacyMacro(_)))
        {
            continue;
        }
        let mut calls = 0;
        for step in &m.steps {
            if let Step::Macro(child) = step {
                parents.entry(child).or_default().push(name);
                calls += 1;
            }
        }
        if calls == 0 {
            ready.push(name);
        } else {
            pending.insert(name, calls);
        }
    }
    let mut verified = BTreeSet::new();
    while let Some(child) = ready.pop() {
        verified.insert(child);
        for &parent in parents.get(child).into_iter().flatten() {
            let calls = pending.get_mut(parent).unwrap();
            *calls -= 1;
            if *calls == 0 {
                ready.push(parent);
            }
        }
    }
    verified
}

/// Use final, collision-safe names from an ordinary import. For a new
/// installation the first incoming copy can be kept as the shared target.
/// A target is never itself a choice, so aliases cannot form chains.
pub fn matches(before: &Library, after: &Library) -> Vec<Match> {
    let first = before.macros.len();
    if first == after.macros.len() {
        return vec![];
    }
    let saved = linkable(&before.macros);
    let staged = linkable(&after.macros);
    let mut groups = BTreeMap::<usize, Vec<(&Sequence, Arc<Vec<String>>)>>::new();
    let mut rows = Vec::new();
    for (i, m) in after.macros.iter().enumerate() {
        let group = if i < first { &saved } else { &staged };
        if !group.contains(m.name.as_str()) {
            continue;
        }
        let bucket = groups.entry(motion::size(&m.steps)).or_default();
        if let Some((_, names)) = bucket.iter_mut().find(|(s, _)| s.same_actions(m)) {
            if i < first {
                Arc::make_mut(names).push(m.name.clone());
            } else {
                rows.push(Match {
                    incoming: m.name.clone(),
                    candidates: names.clone(),
                    references: Vec::new(),
                });
            }
        } else {
            bucket.push((m, Arc::new(vec![m.name.clone()])));
        }
    }
    rows
}

impl Session {
    pub fn new(choices: &Choices, saved: usize) -> Self {
        Self {
            choices: choices.clone(),
            saved,
            ..Default::default()
        }
    }

    pub fn checkpoint(&self) -> usize {
        self.undo.len()
    }

    pub fn rollback(&mut self, checkpoint: usize) {
        while self.undo.len() > checkpoint {
            match self.undo.pop().unwrap() {
                Change::Claimed(slot) => {
                    self.owners.remove(&slot);
                }
                Change::Staged => {
                    self.staged.pop();
                }
            }
        }
    }

    fn available(&self, slot: Slot, source: Option<&str>) -> bool {
        source.is_none_or(|name| {
            self.owners.get(&slot).is_none_or(|owner| owner == name)
                && self
                    .choices
                    .owners()
                    .and_then(|saved| saved.get(&slot))
                    .is_none_or(|owner| owner == name)
        })
    }

    fn claim(&mut self, slot: Slot, source: Option<&str>) {
        if let Some(source) = source
            && let std::collections::hash_map::Entry::Vacant(entry) = self.owners.entry(slot)
        {
            entry.insert(source.into());
            self.undo.push(Change::Claimed(slot));
        }
    }

    fn reserved(&self, library: &Library) -> &BTreeSet<String> {
        self.reserved
            .get_or_init(|| library.missing_macro_targets(self.choices.macro_links.clone()))
    }

    fn automatic(
        &mut self,
        library: &mut Library,
        seq: Sequence,
        owner: Option<&str>,
        resolver: &mut Resolver<'_>,
    ) -> usize {
        let reserved = self.reserved(library);
        let i = resolver.insert(library, seq, reserved, |i| {
            self.available(Slot::Actual(i), owner)
        });
        self.claim(Slot::Actual(i), owner);
        i
    }

    // Older imports could put a redirected caller and a literal name on two
    // separate saved copies. Keep that pair only when the ordinary replay
    // would append and the displaced source has a separate, unused match.
    fn previous_pair(
        &mut self,
        library: &Library,
        source: &str,
        redirected: &Sequence,
        names: &mut Names,
    ) -> Option<usize> {
        let reviewed = self.choices.owners()?;
        if reviewed.is_empty() {
            return None;
        }
        let mut probe = redirected.clone();
        source.clone_into(&mut probe.name);
        let reserved = self.reserved(library);
        let free = |i| i < self.saved && !self.owners.contains_key(&Slot::Actual(i));
        let first = names.resolve(&mut probe, &library.macros, &[], reserved, free)?;
        let displaced = reviewed.get(&Slot::Actual(first))?.clone();
        probe.name.clone_from(&displaced);
        let second = names.resolve(&mut probe, &library.macros, &[], reserved, |i| {
            free(i) && !reviewed.contains_key(&Slot::Actual(i))
        })?;
        self.claim(Slot::Actual(second), Some(&displaced));
        Some(first)
    }

    /// A tolerant profile importer may skip a row after resolving a macro.
    /// Never report a reuse solely because the source name is absent.
    pub fn verify(&self) -> Result<()> {
        let mut pending = self.choices.aliases.keys().collect::<BTreeSet<_>>();
        for item in &self.staged {
            pending.remove(&item.original.name);
        }
        if let Some(source) = pending.first() {
            anyhow::bail!(
                "Could not apply the reuse choice for “{source}”. Review the imported names again."
            );
        }
        // Only keep claims that survived all assignment rollbacks. The
        // saved prefix is stable across replays, appended indices are not.
        if let Some(reviewed) = &self.choices.reviewed {
            reviewed.get_or_init(|| {
                self.owners
                    .iter()
                    .filter(|(slot, _)| matches!(slot, Slot::Actual(i) if *i < self.saved))
                    .map(|(&slot, name)| (slot, name.clone()))
                    .collect()
            });
        }
        Ok(())
    }

    pub(super) fn merge<'a>(
        &mut self,
        library: &mut Library,
        source: &'a Sequence,
        names: &BTreeMap<&str, String>,
        resolver: &mut Resolver<'a>,
    ) -> Result<usize> {
        let mut seq = redirect(source, names);
        let owner =
            (!resolver.ambiguous.contains(source.name.as_str())).then_some(source.name.as_str());
        if self.choices.aliases.is_empty() {
            return Ok(self.automatic(library, seq, owner, resolver));
        }
        let mut original = redirect(source, &resolver.originals);
        let existing = resolver.preview.resolve(
            &mut original,
            &library.macros[..self.saved],
            &self.staged,
            self.reserved(library),
            |i| self.available(Slot::Preview(i), owner),
        );
        self.claim(
            Slot::Preview(existing.unwrap_or(self.saved + self.staged.len())),
            owner,
        );
        resolver
            .originals
            .insert(&source.name, original.name.clone());
        if let Some(index) = existing {
            let destination = if index < self.saved {
                index
            } else {
                self.staged[index - self.saved].destination
            };
            ensure!(
                library.macros[destination].same_actions(&seq),
                "The calls in “{}” no longer match the original import. Review the child macros again.",
                original.name
            );
            if index < self.saved {
                // A child choice can make a different caller match this
                // saved entry after preview. The user approved the child
                // alone, so resolve independent callers separately.
                if !self.available(Slot::Actual(index), owner) {
                    return Ok(self.automatic(library, seq, owner, resolver));
                }
                self.claim(Slot::Actual(index), owner);
            }
            return Ok(destination);
        }
        let destination = if let Some(target) = self.choices.aliases.get(&original.name) {
            Self::target(&library.macros, &seq, target)?
        } else {
            // Resolving children can make a repeated import an exact match.
            let index = resolver
                .actual
                .resolve(
                    &mut seq,
                    &library.macros,
                    &[],
                    self.reserved(library),
                    |i| self.available(Slot::Actual(i), owner),
                )
                .or_else(|| {
                    if original.steps == seq.steps {
                        return None;
                    }
                    self.previous_pair(library, &source.name, &seq, &mut resolver.actual)
                })
                .unwrap_or_else(|| {
                    // Direct callers can replay aliases without a preview.
                    // Keep the fresh, unoccupied name if a displaced caller
                    // has already taken this one.
                    if seq.name != original.name
                        && !library.macros[self.saved..]
                            .iter()
                            .any(|m| m.name == original.name)
                    {
                        seq.name.clone_from(&original.name);
                    }
                    library.macros.push(seq);
                    library.macros.len() - 1
                });
            self.claim(Slot::Actual(index), owner);
            index
        };
        self.undo.push(Change::Staged);
        self.staged.push(Staged {
            original,
            destination,
        });
        Ok(destination)
    }

    fn target(earlier: &[Sequence], added: &Sequence, name: &str) -> Result<usize> {
        let mut candidates = earlier.iter().enumerate().filter(|(_, m)| m.name == name);
        let (index, target) = candidates.next().context("Missing macro reuse target")?;
        ensure!(
            candidates.next().is_none()
                && target.same_actions(added)
                && (!target
                    .steps
                    .iter()
                    .any(|s| matches!(s, Step::Macro(_) | Step::LegacyMacro(_)))
                    || linkable(earlier).contains(name)),
            "The selected copy of “{name}” is ambiguous or its actions have changed. Review the import again."
        );
        Ok(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::MacroPart;
    use Step::*;

    fn seq(name: &str, steps: Vec<Step>) -> Sequence {
        Sequence {
            name: name.into(),
            steps,
        }
    }

    #[test]
    fn missing_local_macro_links_reserve_names_without_satisfying_incoming_calls() -> Result<()> {
        let incoming = [
            seq("Parent", vec![Macro("Child".into())]),
            seq("Child", vec![Delay(40)]),
        ];
        let reserved = || ["Child".into(), "Child (2)".into(), "Parent".into()].into();
        let mut lib = Library::default();
        let aliases = lib.merge_avoiding(&incoming, reserved())?;
        assert_eq!(aliases["Child"], "Child (3)");
        assert_eq!(aliases["Parent"], "Parent (2)");
        assert_eq!(lib.macros[1].steps, [Macro("Child (3)".into())]);
        let prior = lib.clone();
        assert_eq!(lib.merge_avoiding(&incoming, reserved())?, aliases);
        assert_eq!(lib, prior);
        let missing = [seq("Broken", vec![Macro("Child (3)".into())])];
        assert!(lib.merge_avoiding(&missing, reserved()).is_err());
        assert_eq!(lib, prior);
        Ok(())
    }

    #[test]
    fn a_shortcut_to_a_saved_macro_keeps_its_target_through_review() -> Result<()> {
        let saved = seq("Tap", vec![Delay(40)]);
        let before = Library {
            macros: vec![saved.clone()],
            ..Default::default()
        };
        let incoming = [saved, seq("Missing", vec![Delay(40)])];
        let links = BTreeSet::from(["Tap".into(), "Missing".into()]);
        let mut choices = Choices::protecting(links.clone());
        for reuse in [false, true] {
            if reuse {
                choices.aliases.insert("Missing (2)".into(), "Tap".into());
            }
            let mut preview = before.clone();
            let names = preview.merge_group(&incoming, &choices)?;
            assert_eq!(names["Tap"], "Tap");
            assert_eq!(names["Missing"], if reuse { "Tap" } else { "Missing (2)" });
            assert!(preview.preserves_macro_links(&before, Some(&links)));
            assert_eq!(preview.preserves_macro_links(&before, None), reuse);
            assert_eq!(preview.macros[0], before.macros[0]);
        }
        Ok(())
    }

    #[test]
    fn ordinary_import_preserves_missing_calls_assignments_and_reviewed_aliases() -> Result<()> {
        use crate::bindings::{ActionKind, Binding};
        let binding = Binding {
            kind: ActionKind::MacroRepeat,
            value: 0,
            count: 2,
            mods: 0,
        };
        let mut before = Library {
            macros: vec![
                seq("Caller", vec![Macro("Tap".into())]),
                seq("Inactive", vec![LegacyMacro("New".into())]),
                seq("Saved", vec![Delay(80)]),
            ],
            profiles: vec![crate::model::Profile {
                maps: [(2, binding.clone())].into(),
                macro_names: [(2, "Tap (2)".into())].into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let keyboard = before.products.entry(0x258).or_default();
        keyboard.entries.get_mut("Default").unwrap()[1].insert(
            "KEY_2".into(),
            crate::product::Assignment {
                binding,
                name: Some("Tap (3)".into()),
            },
        );
        before.validate(crate::model::default_route().model)?;
        let incoming = [
            seq("Tap", vec![Delay(80)]),
            seq("New", vec![Macro("Tap".into())]),
        ];
        for reuse in [false, true] {
            let mut lib = before.clone();
            let mut choices = Choices::default();
            if reuse {
                choices.aliases.insert("Tap (4)".into(), "Saved".into());
            }
            let names = lib.merge_group(&incoming, &choices)?;
            assert_eq!(names["Tap"], if reuse { "Saved" } else { "Tap (4)" });
            assert_eq!(names["New"], "New");
            assert_eq!(&lib.macros[..before.macros.len()], &before.macros);
            assert_eq!(lib.profiles, before.profiles);
            assert_eq!(lib.products, before.products);
            assert!(!linkable(&lib.macros).contains("Caller"));
            assert!(
                lib.macros
                    .contains(&seq("New", vec![Macro(names["Tap"].clone())]))
            );
            let added = lib.clone();
            assert_eq!(lib.merge_group(&incoming, &choices)?, names);
            assert_eq!(lib, added);
        }
        Ok(())
    }

    #[test]
    fn independent_macro_names_retain_both_call_targets_on_repeated_transfers() -> Result<()> {
        let source = [
            seq("Parent", vec![Macro("Tap".into()), Macro("Tap (2)".into())]),
            seq("Tap", vec![Delay(2)]),
            seq("Tap (2)", vec![Delay(2)]),
        ];
        let original = Library {
            macros: vec![seq("Tap", vec![Delay(1)])],
            ..Default::default()
        };
        for restore in [false, true] {
            let apply = |lib: &mut Library| {
                if restore {
                    lib.merge_avoiding(&source, BTreeSet::new())
                } else {
                    lib.merge_group(&source, &Choices::default())
                }
            };
            let mut lib = original.clone();
            let names = apply(&mut lib)?;
            assert_eq!(names["Tap"], "Tap (2)");
            assert_eq!(names["Tap (2)"], "Tap (2) (2)");
            assert_eq!(lib.macros[0], original.macros[0]);
            assert!(lib.macros.contains(&seq(
                "Parent",
                vec![Macro("Tap (2)".into()), Macro("Tap (2) (2)".into())]
            )));
            let first = lib.clone();
            assert_eq!(apply(&mut lib)?, names);
            assert_eq!(lib, first);
        }
        // An explicit choice can still reuse a saved action.
        let mut lib = original;
        lib.macros.push(seq("Saved", vec![Delay(2)]));
        let choice = Choices::reusing([("Tap (2)".into(), "Saved".into())].into());
        let names = lib.merge_group(&source, &choice)?;
        assert_eq!(names["Tap"], "Saved");
        assert_eq!(names["Tap (2)"], "Tap (2) (2)");
        assert!(lib.macros.contains(&seq(
            "Parent",
            vec![Macro("Saved".into()), Macro("Tap (2) (2)".into())]
        )));
        Ok(())
    }

    #[test]
    fn reusing_a_child_cannot_silently_reuse_two_independent_callers() -> Result<()> {
        let mut lib = Library {
            macros: vec![
                seq("Child", vec![Delay(1)]),
                seq("Saved", vec![Delay(2)]),
                seq("Caller", vec![Delay(3)]),
                seq("Caller (2)", vec![Macro("Saved".into())]),
            ],
            ..Default::default()
        };
        let incoming = [
            seq("Child", vec![Delay(2)]),
            seq("Caller", vec![Macro("Child".into())]),
            seq("Saved", vec![Delay(2)]),
            seq("Caller (2)", vec![Macro("Saved".into())]),
        ];
        let choices = Choices::reusing([("Child (2)".into(), "Saved".into())].into());
        let mut literal_first = lib.clone();
        let names = lib.merge_group(&incoming, &choices)?;
        assert_eq!(names["Child"], "Saved");
        assert_eq!(names["Caller"], "Caller (2)");
        assert_eq!(names["Caller (2)"], "Caller (2) (2)");
        let imported = lib.clone();
        assert_eq!(lib.merge_group(&incoming, &choices)?, names);
        assert_eq!(lib, imported);

        // Older imports kept the literal in place when it came first.
        let mut reversed = incoming.clone();
        reversed.rotate_left(2);
        let reverse_names = literal_first.merge_group(&reversed, &choices)?;
        assert_eq!(reverse_names["Caller"], "Caller (3)");
        assert_eq!(reverse_names["Caller (2)"], "Caller (2)");

        // Replaying the same file and choice must preserve either order.
        let mut reviewed = Choices::default();
        for (source, saved, expected) in [
            (&incoming, &imported, &names),
            (&reversed, &literal_first, &reverse_names),
        ] {
            reviewed.begin_review();
            saved.clone().merge_group(source, &reviewed)?;
            reviewed.aliases.clone_from(&choices.aliases);
            let mut replay = saved.clone();
            assert_eq!(&replay.merge_group(source, &reviewed)?, expected);
            assert_eq!(&replay, saved);
        }

        // The same pair is unavailable if the accepted snapshot also selected
        // the second saved name as a separate literal.
        let mut all = incoming.to_vec();
        all.push(seq("Caller (2) (2)", vec![Macro("Saved".into())]));
        reviewed.begin_review();
        let attempt = reviewed.for_snapshot();
        lib.clone().merge_group(&all, &attempt)?;
        reviewed.accept_snapshot(attempt);
        reviewed.aliases = choices.aliases;
        let names = lib.merge_group(&all, &reviewed)?;
        assert_eq!(names["Caller"], "Caller (3)");
        assert_eq!(names["Caller (2)"], "Caller (2)");
        assert_eq!(names["Caller (2) (2)"], "Caller (2) (2)");
        Ok(())
    }

    #[test]
    fn reusing_a_child_does_not_displace_a_literal_name_into_a_duplicate() -> Result<()> {
        let mut lib = Library {
            macros: vec![
                seq("Saved", vec![Delay(2)]),
                seq("Caller (2)", vec![Macro("Saved".into())]),
            ],
            ..Default::default()
        };
        let incoming = [
            seq("Child", vec![Delay(2)]),
            seq("Caller", vec![Macro("Child".into())]),
            seq("Saved", vec![Delay(2)]),
            seq("Caller (2)", vec![Macro("Saved".into())]),
            seq("Caller (2) (2)", vec![Delay(3)]),
            seq(
                "Parent",
                vec![Macro("Caller (2)".into()), Macro("Caller (2) (2)".into())],
            ),
        ];
        let mut choices = Choices::protecting(["Caller".into()].into());
        choices.aliases.insert("Child".into(), "Saved".into());
        let names = lib.merge_group(&incoming, &choices)?;
        assert_ne!(names["Caller (2)"], names["Caller (2) (2)"]);
        assert!(linkable(&lib.macros).contains("Parent"));
        let imported = lib.clone();
        assert_eq!(lib.merge_group(&incoming, &choices)?, names);
        assert_eq!(lib, imported);
        Ok(())
    }

    #[test]
    fn replay_preserves_a_saved_caller_and_a_matching_numbered_literal() -> Result<()> {
        let mut lib = Library {
            macros: vec![
                seq("Saved", vec![Delay(2)]),
                seq("Caller (2)", vec![Macro("Saved".into())]),
            ],
            ..Default::default()
        };
        let incoming = [
            seq("Child", vec![Delay(2)]),
            seq("Caller", vec![Macro("Child".into())]),
            seq("Saved", vec![Delay(2)]),
            seq("Caller (2)", vec![Macro("Saved".into())]),
            seq("Caller (2) (2)", vec![Macro("Saved".into())]),
            seq("Parent", vec![Macro("Caller (2) (2)".into())]),
        ];
        // A database profile can resolve one dependency graph per button.
        let stage = |lib: &mut Library, choices: &Choices| -> Result<_> {
            let mut session = Session::new(choices, lib.macros.len());
            let mut names = lib.merge_session(&incoming[..2], &mut session)?;
            names.extend(lib.merge_session(&incoming[2..], &mut session)?);
            session.verify()?;
            Ok(names)
        };
        for _ in 0..2 {
            let mut choices = Choices::protecting(["Caller".into()].into());
            choices.begin_review();
            let mut preview = lib.clone();
            stage(&mut preview, &choices)?;
            choices.aliases.insert("Child".into(), "Saved".into());
            let names = stage(&mut lib, &choices)?;
            assert_eq!(names["Caller"], "Caller (3)");
            assert_eq!(names["Caller (2)"], "Caller (2)");
            assert_eq!(names["Caller (2) (2)"], "Caller (2) (2)");
            assert_eq!(lib.macros.len(), 5);
            // Omitting the second assignment starts a new review. It no
            // longer reserves the saved caller for a different source.
            choices.begin_review();
            lib.clone().merge_group(&incoming[..2], &choices)?;
            choices.aliases.insert("Child".into(), "Saved".into());
            assert_eq!(
                lib.merge_group(&incoming[..2], &choices)?["Caller"],
                "Caller (2)"
            );
        }
        Ok(())
    }

    #[test]
    fn rollback_releases_an_existing_numbered_match_for_the_next_profile() -> Result<()> {
        let saved = Library {
            macros: vec![
                seq("Tap", vec![Delay(1)]),
                seq("Tap (2)", vec![Delay(2)]),
                seq("Saved", vec![Delay(3)]),
            ],
            ..Default::default()
        };
        for explicit in [false, true] {
            let mut choices = Choices::default();
            if explicit {
                choices.aliases.insert("Extra".into(), "Saved".into());
            }
            let mut session = Session::new(&choices, saved.macros.len());
            let mut lib = saved.clone();
            let mark = session.checkpoint();
            let proposed = [seq("Tap", vec![Delay(2)])];
            assert_eq!(
                lib.merge_session(&proposed, &mut session)?["Tap"],
                "Tap (2)"
            );
            session.rollback(mark);
            let literal = [seq("Tap (2)", vec![Delay(2)])];
            assert_eq!(
                lib.merge_session(&literal, &mut session)?["Tap (2)"],
                "Tap (2)"
            );
            if explicit {
                let extra = [seq("Extra", vec![Delay(3)])];
                assert_eq!(lib.merge_session(&extra, &mut session)?["Extra"], "Saved");
            }
            session.verify()?;
            assert_eq!(lib, saved);
        }
        Ok(())
    }

    #[test]
    fn unrelated_repeated_sources_cannot_collapse_independent_aliases() -> Result<()> {
        for last in [4, 5] {
            let source = [
                seq("Tap", vec![Delay(2)]),
                seq("Tap", vec![Delay(2)]),
                seq("Duplicate", vec![Delay(4)]),
                seq("Duplicate", vec![Delay(last)]),
                seq("Tap (2)", vec![Delay(2)]),
            ];
            let mut lib = Library {
                macros: vec![seq("Tap", vec![Delay(1)])],
                ..Default::default()
            };
            let names = lib.merge_group(&source, &Choices::default())?;
            assert_eq!(names["Tap"], "Tap (2)");
            assert_eq!(names["Tap (2)"], "Tap (2) (2)");
            assert_eq!(lib.macros.len(), 4 + usize::from(last != 4));
            let previous = lib.clone();
            assert_eq!(lib.merge_group(&source, &Choices::default())?, names);
            assert_eq!(lib, previous);
        }
        Ok(())
    }

    #[test]
    fn identical_actions_with_distinct_long_names_keep_independent_numbered_copies() -> Result<()> {
        let prefix = "x".repeat(80);
        let labels = [format!("{prefix} one"), format!("{prefix} two")];
        let mut lib = Library {
            macros: labels.iter().map(|s| seq(s, vec![Delay(1)])).collect(),
            ..Default::default()
        };
        let source = labels
            .iter()
            .map(|s| seq(s, vec![Delay(2)]))
            .collect::<Vec<_>>();
        let names = lib.merge_group(&source, &Choices::default())?;
        assert_ne!(names[labels[0].as_str()], names[labels[1].as_str()]);
        assert_eq!(lib.macros.len(), 4);
        let first = lib.clone();
        assert_eq!(lib.merge_group(&source, &Choices::default())?, names);
        assert_eq!(lib, first);
        Ok(())
    }

    #[test]
    fn same_name_import_uses_first_gap_and_ignores_ambiguous_matches() -> Result<()> {
        let delay = |name, ms| seq(name, vec![Delay(ms)]);
        let mut lib = Library {
            macros: vec![
                delay("Tap", 1),
                delay("Tap (2)", 2),
                delay("Tap (2)", 2),
                delay("Tap (4)", 4),
            ],
            ..Default::default()
        };
        let incoming = [
            delay("Tap", 4),
            delay("Tap", 2),
            delay("Tap (2)", 2),
            delay("Tap (6)", 6),
            delay("Tap", 6),
            delay("Tap", 4),
        ];
        let names = lib.merge_group(&incoming, &Choices::default())?;
        assert_eq!(names["Tap"], "Tap (3)");
        assert_eq!(
            &lib.macros[4..],
            &[
                delay("Tap (3)", 4),
                delay("Tap (5)", 2),
                delay("Tap (2) (2)", 2),
                delay("Tap (6)", 6),
            ]
        );
        let imported = lib.clone();
        lib.merge_group(&incoming, &Choices::default())?;
        assert_eq!(lib, imported);
        Ok(())
    }

    #[test]
    fn repeated_long_names_share_a_utf8_safe_numbering_prefix_only_on_conflict() -> Result<()> {
        let prefix = "x".repeat(79);
        let a = format!("{prefix}é");
        let b = format!("{prefix}ö");
        let mut lib = Library::default();
        let incoming = (0..64)
            .map(|n| seq(if n % 2 == 0 { &a } else { &b }, vec![Delay(n)]))
            .collect::<Vec<_>>();
        lib.merge_group(&incoming, &Choices::default())?;
        assert_eq!(&lib.macros[..2], &incoming[..2]);
        for (n, m) in lib.macros.iter().enumerate().skip(2) {
            assert_eq!(m.name, format!("{prefix} ({n})"));
            assert_eq!(m.steps, incoming[n].steps);
        }
        lib.merge_group(&incoming, &Choices::default())?;
        assert_eq!(lib.macros.len(), incoming.len());
        Ok(())
    }

    #[test]
    fn failed_reuse_rolls_back_nested_names_before_retry() -> Result<()> {
        let mut lib = Library {
            macros: vec![
                seq("Child", vec![Delay(1)]),
                seq("Saved", vec![Delay(2)]),
                seq("Caller", vec![Macro("Saved".into())]),
            ],
            ..Default::default()
        };
        let before = lib.clone();
        let choices = Choices::reusing(
            [
                ("Child (2)".into(), "Saved".into()),
                ("Last".into(), "Saved".into()),
            ]
            .into(),
        );
        let mut session = Session::new(&choices, lib.macros.len());
        let mut incoming = [
            seq("Caller", vec![Macro("Child".into())]),
            seq("Child", vec![Delay(2)]),
            seq("Caller (2)", vec![Delay(3)]),
            seq("Last", vec![Delay(9)]),
        ];
        assert!(lib.merge_session(&incoming, &mut session).is_err());
        assert_eq!(lib, before);
        assert_eq!(session.checkpoint(), 0);
        incoming[3].steps = vec![Delay(2)];
        let names = lib.merge_session(&incoming, &mut session)?;
        session.verify()?;
        assert_eq!(names["Caller"], "Caller");
        assert_eq!(names["Child"], "Saved");
        assert_eq!(names["Caller (2)"], "Caller (2) (2)");
        assert_eq!(&lib.macros[3..], &[seq("Caller (2) (2)", vec![Delay(3)])]);
        Ok(())
    }

    #[test]
    fn matching_is_action_based_and_preserves_timing_layout_and_deliberate_names() -> Result<()> {
        let points = vec![Cursor(1, 4), Delay(5), Cursor(9, 11), RandomDelay(8, 20)];
        let before = Library {
            macros: vec![
                seq("Draw", points.clone()),
                seq("Also draw", points.clone()),
            ],
            ..Default::default()
        };
        let mut grouped = points.clone();
        motion::collect(&mut grouped, 0, false);
        let mut slower = points.clone();
        slower[1] = Delay(6);
        let mut wider = points.clone();
        wider[3] = RandomDelay(8, 21);
        let mut sequence = points.clone();
        sequence.insert(0, Part(MacroPart::Sequence));
        let incoming = vec![
            seq("Draw (2)", grouped),
            seq("Separate", points),
            seq("Draw (3)", slower),
            seq("Wider", wider),
            seq("Sequence", sequence),
        ];
        let mut kept = before.clone();
        kept.merge_group(&incoming, &Choices::default())?;
        assert_eq!(&kept.macros[2..], incoming);
        let rows = matches(&before, &kept);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].incoming, "Draw (2)");
        assert_eq!(rows[1].incoming, "Separate");
        assert_eq!(rows[0].candidates.as_slice(), ["Draw", "Also draw"]);
        let choices = Choices::reusing([("Draw (2)".into(), "Also draw".into())].into());
        let mut selected = before.clone();
        let names = selected.merge_group(&incoming, &choices)?;
        assert_eq!(names["Draw (2)"], "Also draw");
        assert_eq!(&selected.macros[..2], &before.macros);
        assert_eq!(&selected.macros[2..], &incoming[1..]);
        let initial = selected.clone();
        selected.merge_group(&incoming, &choices)?;
        assert_eq!(selected, initial);
        Ok(())
    }

    #[test]
    fn ambiguous_missing_passive_and_circular_names_never_become_reuse_targets() {
        let one = seq("One", vec![Delay(10)]);
        let old = seq("Old", vec![LegacyMacro("One".into())]);
        let mut lib = Library {
            macros: vec![
                one.clone(),
                one.clone(),
                old.clone(),
                seq("Broken", vec![Macro("One".into())]),
                seq("Cycle1", vec![Macro("Cycle2".into())]),
                seq("Cycle2", vec![Macro("Cycle1".into())]),
                seq("Stale", vec![Macro("Missing".into())]),
                seq("Nested", vec![Macro("Old".into())]),
                seq("Unset", vec![Macro(String::new())]),
            ],
            ..Default::default()
        };
        assert!(linkable(&lib.macros).is_empty());
        let before = lib.clone();
        let incoming = [seq("Keep", vec![Delay(2)]), seq("Copy", one.steps.clone())];
        for target in ["One", "Old", "Cycle1", "Missing", "Keep"] {
            let choices = Choices::reusing([("Copy".into(), target.into())].into());
            assert!(lib.merge_group(&incoming, &choices).is_err());
            assert_eq!(lib, before);
        }
        assert_eq!(lib.merge_one(one), before.macros.len());
        assert_eq!(lib.macros.last().unwrap().name, "One (2)");
        assert!(matches(&before, &lib).is_empty());
    }

    #[test]
    fn an_absent_or_rolled_back_source_cannot_count_as_reused() -> Result<()> {
        let mut lib = Library {
            macros: vec![seq("Saved", vec![Delay(7)])],
            ..Default::default()
        };
        let before = lib.clone();
        let choices = Choices::reusing([("Child".into(), "Saved".into())].into());
        assert!(
            lib.merge_group(&[seq("Unrelated", vec![Delay(9)])], &choices)
                .is_err()
        );
        assert_eq!(lib, before);
        let mut session = Session::new(&choices, lib.macros.len());
        let first = session.checkpoint();
        let child = [seq("Child", vec![Delay(7)])];
        assert_eq!(lib.merge_session(&child, &mut session)?["Child"], "Saved");
        session.verify()?;
        session.rollback(first);
        assert!(session.verify().is_err());
        assert_eq!(lib.merge_session(&child, &mut session)?["Child"], "Saved");
        session.verify()?;
        assert_eq!(lib, before);
        Ok(())
    }

    #[test]
    fn first_import_keeps_the_earliest_concrete_entry_and_redirects_only_verified_calls()
    -> Result<()> {
        let incoming = [
            seq("First", vec![HorizontalWheel(false)]),
            seq("Second", vec![HorizontalWheel(false)]),
            seq("Third", vec![HorizontalWheel(false)]),
            seq("Active", vec![Macro("Second".into())]),
            seq("Old", vec![LegacyMacro("Second".into())]),
        ];
        let mut kept = Library::default();
        kept.merge_group(&incoming, &Choices::default())?;
        let rows = matches(&Library::default(), &kept);
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.candidates.as_slice() == ["First"])
        );
        let mut selected = Library::default();
        let choices = Choices::reusing([("Second".into(), "First".into())].into());
        selected.merge_group(&incoming, &choices)?;
        assert_eq!(selected.macros[1], incoming[2]);
        assert_eq!(selected.macros[2].steps, [Macro("First".into())]);
        assert_eq!(selected.macros[3], incoming[4]);
        assert_eq!(selected.macros.len(), 4);
        Ok(())
    }
}
