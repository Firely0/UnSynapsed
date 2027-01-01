//! Dependency order is shared by import, export, and onboard conversion.
//! Keep references in the editor. Only pass resolved events to device code.
use super::{
    Sequence, Step,
    loops::{Expansion, MAX_EVENTS},
};
use anyhow::{Context, Result, ensure};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

/// Local checks report the original editor row even when a preceding
/// gesture, text row, loop or nested call expanded to several events.
pub(super) type StepCheck = fn(&[Step], &[usize]) -> Result<()>;

impl Sequence {
    /// Resolve calls within the supplied group only. A pre-existing local
    /// macro with the same name cannot stand in for a missing import.
    pub fn dependency_order<'a>(
        roots: impl IntoIterator<Item = &'a Self>,
        group: &'a [Self],
    ) -> Result<Vec<&'a Self>> {
        let mut lookup = BTreeMap::new();
        for seq in group {
            lookup
                .entry(seq.name.as_str())
                .and_modify(|m| *m = None)
                .or_insert(Some(seq));
        }
        let mut seen = BTreeSet::new();
        let mut visiting = BTreeSet::new();
        let mut order = Vec::new();
        for root in roots {
            let mut stack = vec![(root, 0)];
            while let Some((seq, from)) = stack.pop() {
                let key = seq.name.as_str();
                if from == 0 {
                    if seen.contains(key) {
                        continue;
                    }
                    ensure!(visiting.insert(key), "Circular macro reference to “{key}”");
                }
                let next = seq
                    .steps
                    .iter()
                    .enumerate()
                    .skip(from)
                    .find_map(|(i, step)| {
                        if let Step::Macro(name) = step
                            && !name.is_empty()
                        {
                            Some((i + 1, name.as_str()))
                        } else {
                            None
                        }
                    });
                if let Some((row, name)) = next {
                    let child = lookup.get(name).copied().flatten().with_context(|| {
                        format!(
                            "“{key}” row {row} references a missing or ambiguous macro “{name}”"
                        )
                    })?;
                    stack.push((seq, row));
                    stack.push((child, 0));
                } else {
                    visiting.remove(key);
                    // Two independent drafts can legitimately share an import
                    // name, but a call to such a name cannot be resolved.
                    if !matches!(lookup.get(key), Some(None)) {
                        seen.insert(key);
                    }
                    order.push(seq);
                }
            }
        }
        Ok(order)
    }

    pub fn encode_in(&self, library: &[Self]) -> Result<Vec<u8>> {
        self.resolved(library)?.encode()
    }

    pub fn playable<'a>(&'a self, library: &[Self]) -> Result<Cow<'a, Self>> {
        let seq = self.resolved(library)?;
        seq.encode()?;
        Ok(seq)
    }

    pub fn resolved<'a>(&'a self, library: &[Self]) -> Result<Cow<'a, Self>> {
        self.resolve_for(library, None)
    }

    /// Local playback can keep random delays and horizontal scroll events.
    /// Check every child independently before merging its held controls.
    pub(crate) fn local_steps(&self, library: &[Self], validate: StepCheck) -> Result<Vec<Step>> {
        self.playback_steps(library, Expansion::Desktop, validate)
    }

    pub(crate) fn mapped_steps(&self, library: &[Self], validate: StepCheck) -> Result<Vec<Step>> {
        self.playback_steps(library, Expansion::Mapped, validate)
    }

    fn playback_steps(
        &self,
        library: &[Self],
        destination: Expansion,
        validate: StepCheck,
    ) -> Result<Vec<Step>> {
        match self.resolve_for(library, Some((destination, validate)))? {
            Cow::Borrowed(seq) => seq.expand_with(&Default::default(), destination, Some(validate)),
            Cow::Owned(seq) => Ok(seq.steps),
        }
    }

    fn resolve_for<'a>(
        &'a self,
        library: &[Self],
        local: Option<(Expansion, StepCheck)>,
    ) -> Result<Cow<'a, Self>> {
        if !self.steps.iter().any(|s| matches!(s, Step::Macro(_))) {
            return Ok(Cow::Borrowed(self));
        }
        let mut children = BTreeMap::new();
        let destination = local.map_or(Expansion::Onboard, |(mode, _)| mode);
        let check = local.map(|(_, validate)| validate);
        // A deep chain can repeat the same 8192 events at every level.
        // Limit aggregate scratch storage as well as each output.
        let mut budget = MAX_EVENTS * 32;
        let mut order = Self::dependency_order([self], library)?;
        order.pop(); // root is last, and does not need a cached copy
        for seq in order {
            let mut steps = seq
                .expand_with(&children, destination, check)
                .map_err(|e| anyhow::anyhow!("Macro {} · {e:#}", seq.name))?;
            budget = budget
                .checked_sub(
                    steps
                        .iter()
                        .map(|s| match s {
                            Step::Text(t) => 1 + t.len().div_ceil(std::mem::size_of::<Step>()),
                            _ => 1,
                        })
                        .sum(),
                )
                .context("Nested macros require too much memory")?;
            steps.shrink_to_fit();
            let flat = Self {
                name: seq.name.clone(),
                steps,
            };
            ensure!(
                super::parts::layout(&flat.steps)? != super::parts::Layout::Phased,
                "“{}” requires its own button presses. Assign it directly.",
                seq.name
            );
            // A child must be playable independently. Never let its final
            // release consume a press from another macro.
            if local.is_none() {
                flat.encode()
                    .map_err(|e| anyhow::anyhow!("Macro {} · {e:#}", seq.name))?;
            }
            children.insert(seq.name.as_str(), flat);
        }
        Ok(Cow::Owned(Self {
            name: self.name.clone(),
            steps: self.expand_with(&children, destination, check)?,
        }))
    }

    /// Inline one verified call after the caller's preceding steps. Share
    /// mouse mask and media ownership rules between playback and export.
    pub fn append_call(&self, parent: &[Step], at: usize, out: &mut Vec<Step>) -> Result<()> {
        ensure!(
            matches!(parent.get(at), Some(Step::Macro(name)) if name == &self.name),
            "Missing nested macro"
        );
        let row = at + 1;
        let steps = super::parts::call_body(parent, at, &self.steps)
            .with_context(|| format!("Macro “{}” on row {row}", self.name))?;
        ensure!(
            out.len() <= MAX_EVENTS && steps.len() <= MAX_EVENTS - out.len(),
            "Row {row} · Use at most 8192 events"
        );
        // Mouse reports describe a full mask. Preserve a button already
        // held by the caller throughout a child's independent gestures.
        if steps.iter().any(|s| matches!(s, Step::Media(_))) {
            ensure!(
                !held_media(out),
                "Release the media key before “{}” on row {row}",
                self.name
            );
        }
        let mut held = None;
        for event in steps.iter() {
            out.push(match *event {
                Step::Buttons(mask) => {
                    let parent = *held.get_or_insert_with(|| {
                        out.iter()
                            .rev()
                            .find_map(|s| {
                                if let Step::Buttons(m) = s {
                                    Some(*m)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0)
                    });
                    ensure!(
                        mask & parent == 0,
                        "Macro “{}” on row {row} presses an already held mouse button",
                        self.name
                    );
                    Step::Buttons(mask | parent)
                }
                _ => event.clone(),
            });
        }
        Ok(())
    }
}

fn held_media(events: &[Step]) -> bool {
    events
        .iter()
        .rev()
        .find_map(|s| {
            if let Step::Media(code) = s {
                Some(*code != 0)
            } else {
                None
            }
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;

    fn sequence(name: &str, steps: Vec<Step>) -> Sequence {
        Sequence {
            name: name.into(),
            steps,
        }
    }

    #[test]
    fn nested_loops_match_wire_without_changing_the_editor() -> Result<()> {
        let mut library = vec![
            sequence(
                "Root",
                vec![LoopStart(2), Macro("Combo".into()), Delay(5), LoopEnd],
            ),
            sequence("Combo", vec![Macro("Tap".into()), Macro("Tap".into())]),
            sequence(
                "Tap",
                vec![LoopStart(3), Down(4), Delay(12), Up(4), LoopEnd],
            ),
        ];
        let original = library.clone();
        let flat = library[0].playable(&library)?;
        let (bytes, count) = flat.encode_and_count()?;
        assert_eq!(count, 38);
        assert_eq!(flat.duration_ms(), 154);
        let read = Sequence::decode("Root".into(), &bytes)?;
        assert!(flat.matches_onboard(&read));
        assert_eq!(library, original);
        library[2].steps[2] = Delay(15);
        assert!(!library[0].playable(&library)?.matches_onboard(&read));
        Ok(())
    }

    #[test]
    fn nested_mouse_and_media_events_preserve_the_callers_held_buttons() -> Result<()> {
        let child = sequence("Tap", vec![Buttons(2), Media(0xcd), Media(0), Buttons(0)]);
        let caller = sequence("Root", vec![Buttons(1), Macro("Tap".into()), Buttons(0)]);
        assert_eq!(
            caller.playable(std::slice::from_ref(&child))?.steps,
            [
                Buttons(1),
                Buttons(3),
                Media(0xcd),
                Media(0),
                Buttons(1),
                Buttons(0)
            ]
        );
        for (press, release) in [(Buttons(2), Buttons(0)), (Media(0xcd), Media(0))] {
            let caller = sequence("Root", vec![press, Macro("Tap".into()), release]);
            assert!(caller.playable(std::slice::from_ref(&child)).is_err());
        }
        Ok(())
    }

    #[test]
    fn repeated_calls_use_the_buttons_held_on_each_pass() -> Result<()> {
        let child = sequence("Tap", vec![Buttons(2), Buttons(0)]);
        let caller = sequence(
            "Root",
            vec![
                Buttons(1),
                LoopStart(2),
                Macro("Tap".into()),
                Buttons(0),
                LoopEnd,
            ],
        );
        let library = [child];
        let expected = [
            Buttons(1),
            Buttons(3),
            Buttons(1),
            Buttons(0),
            Buttons(2),
            Buttons(0),
            Buttons(0),
        ];
        assert_eq!(caller.playable(&library)?.steps, expected);
        for mode in [Expansion::Desktop, Expansion::Mapped] {
            let steps = caller.playback_steps(&library, mode, |_, rows| {
                if rows.len() == 7 {
                    assert_eq!(rows, [1, 3, 3, 4, 3, 3, 4]);
                }
                Ok(())
            })?;
            assert_eq!(steps, expected);
        }
        Ok(())
    }

    #[test]
    fn repeated_calls_recheck_mouse_and_media_conflicts_after_the_first_pass() {
        for (press, release) in [(Buttons(2), Buttons(0)), (Media(0xcd), Media(0))] {
            let child = sequence("Tap", vec![press.clone(), release.clone()]);
            let caller = sequence(
                "Root",
                vec![LoopStart(2), Macro("Tap".into()), press, LoopEnd, release],
            );
            assert!(caller.encode_in(&[child]).is_err());
        }
    }

    #[test]
    fn nested_calls_never_bypass_local_only_or_input_validation() {
        let caller = sequence("Root", vec![Down(4), Macro("Child".into()), Up(4)]);
        for events in [
            vec![Launch {
                target: "example".into(),
                website: false,
            }],
            vec![RunCommand("example".into())],
            vec![RandomDelay(1, 2)],
            vec![Down(4), Up(4)],
            vec![Up(4), Down(4)],
            vec![Down(5)],
            vec![],
        ] {
            let child = sequence("Child", events);
            assert!(caller.encode_in(&[child]).is_err());
        }
    }

    #[test]
    fn nested_calls_reject_missing_ambiguous_circular_and_oversize_expansions() -> Result<()> {
        let root = sequence("Root", vec![Macro("Child".into())]);
        let child = sequence("Child", vec![Delay(1)]);
        assert!(root.encode_in(&[]).is_err());
        assert!(root.encode_in(&[child.clone(), child]).is_err());
        let cycle = sequence("Child", vec![Macro("Root".into())]);
        assert!(
            root.encode_in(&[root.clone(), cycle])
                .unwrap_err()
                .to_string()
                .contains("Circular")
        );
        let mut tree = vec![sequence("0", vec![Delay(1)])];
        for i in 1..=14 {
            tree.push(sequence(
                &i.to_string(),
                vec![Macro((i - 1).to_string()); 2],
            ));
        }
        assert_eq!(tree[13].playable(&tree)?.steps.len(), MAX_EVENTS);
        assert!(tree[14].playable(&tree).is_err());
        Ok(())
    }

    #[test]
    fn legacy_passive_rows_do_not_pick_an_unverified_name() -> Result<()> {
        let raw = r#"{"name":"Root","steps":[{"Macro":"Child"}]}"#;
        let mut old: Sequence = serde_json::from_str(raw)?;
        let children = [sequence("Child", vec![Delay(1)])];
        assert_eq!(old.steps, [LegacyMacro("Child".into())]);
        assert_eq!(serde_json::to_string(&old)?, raw);
        assert!(
            old.encode_in(&children)
                .unwrap_err()
                .to_string()
                .contains("Reselect")
        );
        old.steps[0] = Macro("Child".into());
        let new: Sequence = serde_json::from_slice(&serde_json::to_vec(&old)?)?;
        assert_eq!(new.playable(&children)?.steps, [Delay(1)]);
        Ok(())
    }
}
