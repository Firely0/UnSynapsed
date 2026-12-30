//! A reuse decision belongs to one preview. Never persist aliases or
//! infer the user's intent from a name, folder, or numbered suffix.
use super::Library;
use crate::bindings::{Sequence, Step, motion};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Choices(pub BTreeMap<String, String>);

/// Keep the original preview's names even when reusing a child makes its
/// caller identical to a saved macro. A later literal "Name (2)" must not
/// take the caller's choice or metadata. Only track additions while replaying
/// choices. The saved prefix is shared with the working library.
#[derive(Default)]
pub struct Session {
    choices: Choices,
    saved: usize,
    staged: Vec<Staged>,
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
    preview: Names,
    actual: Names,
}

#[derive(Default)]
struct Names {
    indexed: Option<usize>,
    claimed: Option<BTreeSet<usize>>,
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
    ) -> Option<usize> {
        let resolved = self.choose(seq, saved, staged);
        if let Some(claimed) = &mut self.claimed {
            // A miss appends one draft. Remember its index even when an
            // explicit reuse choice later changes its preview label.
            claimed.insert(resolved.unwrap_or(saved.len() + staged.len()));
        }
        resolved
    }

    fn choose(
        &mut self,
        seq: &mut Sequence,
        saved: &[Sequence],
        staged: &[Staged],
    ) -> Option<usize> {
        let available = |i: usize| self.claimed.as_ref().is_none_or(|c| !c.contains(&i));
        let get = |i: usize| {
            saved
                .get(i)
                .unwrap_or_else(|| &staged[i - saved.len()].original)
        };
        let count = saved.len() + staged.len();
        // Single-action profile imports are common. Pay for an index only
        // on a second lookup, including the first numbered-name collision.
        let start = self.indexed.replace(0);
        if start.is_none() {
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
        if let Some(i) = *self.exact.get(&seq.name)?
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
                let Some(&entry) = self.exact.get(&name) else {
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

impl Resolver<'_> {
    pub(super) fn for_group(drafts: &[Sequence]) -> Self {
        let mut resolver = Self::default();
        // Unique source names are independent call targets. Preserve the
        // established preview order and do not fold a later literal into
        // a numbered alias. Repeated source names keep their existing rules.
        let mut seen = BTreeSet::new();
        if drafts.len() > 1 && drafts.iter().all(|d| seen.insert(&d.name)) {
            resolver.preview.claimed = Some(BTreeSet::new());
            resolver.actual.claimed = Some(BTreeSet::new());
        }
        resolver
    }

    pub(super) fn insert(&mut self, library: &mut Library, mut seq: Sequence) -> usize {
        if let Some(i) = self.actual.resolve(&mut seq, &library.macros, &[]) {
            return i;
        }
        library.macros.push(seq);
        library.macros.len() - 1
    }
}

impl Library {
    /// Keep absent targets of local shortcuts and assignments absent. An
    /// imported macro must not become the missing half of a local action,
    /// even when the action currently points to a numbered alias.
    pub fn merge_avoiding<'a>(
        &mut self,
        drafts: &'a [Sequence],
        mut reserved: BTreeSet<String>,
    ) -> Result<BTreeMap<&'a str, String>> {
        for saved in &self.macros {
            reserved.remove(&saved.name);
        }
        let mut resolver = Resolver::for_group(drafts);
        resolver.actual.indexed = Some(0);
        resolver
            .actual
            .exact
            .extend(reserved.into_iter().map(|name| (name, None)));
        let mut names = BTreeMap::new();
        for source in Sequence::dependency_order(drafts, drafts)? {
            let seq = redirect(source, &names);
            let index = resolver.insert(self, seq);
            names.insert(source.name.as_str(), self.macros[index].name.clone());
        }
        Ok(names)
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
            staged: Vec::new(),
        }
    }

    pub fn checkpoint(&self) -> usize {
        self.staged.len()
    }

    pub fn rollback(&mut self, checkpoint: usize) {
        self.staged.truncate(checkpoint);
    }

    /// A tolerant profile importer may skip a row after resolving a macro.
    /// Never report a reuse solely because the source name is absent.
    pub fn verify(&self) -> Result<()> {
        let mut pending = self.choices.0.keys().collect::<BTreeSet<_>>();
        for item in &self.staged {
            pending.remove(&item.original.name);
        }
        if let Some(source) = pending.first() {
            anyhow::bail!(
                "Could not apply the reuse choice for “{source}”. Review the imported names again."
            );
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
        if self.choices.0.is_empty() {
            return Ok(resolver.insert(library, seq));
        }
        let mut original = redirect(source, &resolver.originals);
        let existing =
            resolver
                .preview
                .resolve(&mut original, &library.macros[..self.saved], &self.staged);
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
            return Ok(destination);
        }
        let destination = if let Some(target) = self.choices.0.get(&original.name) {
            Self::target(&library.macros, &seq, target)?
        } else if let Some(index) = resolver.actual.resolve(&mut seq, &library.macros, &[]) {
            // Resolving children can make a repeated import an exact match.
            index
        } else {
            seq.name.clone_from(&original.name);
            library.macros.push(seq);
            library.macros.len() - 1
        };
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
        let choice = Choices([("Tap (2)".into(), "Saved".into())].into());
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
        let choices = Choices(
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
        let choices = Choices([("Draw (2)".into(), "Also draw".into())].into());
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
            let choices = Choices([("Copy".into(), target.into())].into());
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
        let choices = Choices([("Child".into(), "Saved".into())].into());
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
        let choices = Choices([("Second".into(), "First".into())].into());
        selected.merge_group(&incoming, &choices)?;
        assert_eq!(selected.macros[1], incoming[2]);
        assert_eq!(selected.macros[2].steps, [Macro("First".into())]);
        assert_eq!(selected.macros[3], incoming[4]);
        assert_eq!(selected.macros.len(), 4);
        Ok(())
    }
}
