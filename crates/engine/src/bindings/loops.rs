//! Loops are paired rows in a draft. Only a hardware payload needs flat events.
use super::{Sequence, Step, type_text};
use anyhow::{Context, Result, bail, ensure};
use std::borrow::Cow;

pub(super) const MAX_EVENTS: usize = 8192;
const MAX_ROWS: usize = 100_000;
const DOUBLE_CLICK_GAP_MS: u32 = 10;

/// Only a reviewed desktop shortcut can invoke the host text service.
/// A local button remap and an onboard slot both emit physical key codes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Expansion {
    Onboard,
    Mapped,
    Desktop,
}

/// Each press emits both clicks immediately. Its matching release is only
/// an editor marker. Expand after unrolling to preserve other held buttons.
fn expand_double_clicks(events: Vec<Step>, rows: &mut Vec<usize>) -> Result<Vec<Step>> {
    let presses = events
        .iter()
        .filter(|s| matches!(s, Step::DoubleClick(true)))
        .count();
    let size = events.len() + 3 * presses;
    let mut out = Vec::with_capacity(size.min(MAX_EVENTS));
    let origins = std::mem::take(rows);
    let mut buttons = 0;
    let mut awaiting_release = false;
    for (i, event) in events.into_iter().enumerate() {
        let row = origins.get(i).copied().unwrap_or(i + 1);
        match event {
            Step::DoubleClick(true) => {
                ensure!(
                    !awaiting_release,
                    "Row {row} · Missing double-click release"
                );
                ensure!(
                    buttons & 1 == 0,
                    "Row {row} · Release left click before starting a double click"
                );
                awaiting_release = true;
                out.extend([
                    Step::Buttons(buttons | 1),
                    Step::Buttons(buttons),
                    Step::Delay(DOUBLE_CLICK_GAP_MS),
                    Step::Buttons(buttons | 1),
                    Step::Buttons(buttons),
                ]);
            }
            Step::DoubleClick(false) => {
                ensure!(
                    awaiting_release,
                    "Row {row} · Missing double-click press before release"
                );
                awaiting_release = false;
            }
            Step::Buttons(mask) => {
                buttons = mask;
                out.push(Step::Buttons(mask));
            }
            other => out.push(other),
        }
        ensure!(
            out.len() <= MAX_EVENTS,
            "Row {row} · Use at most 8192 events"
        );
        if !origins.is_empty() {
            rows.resize(out.len(), row);
        }
    }
    ensure!(!awaiting_release, "Missing double-click release");
    Ok(out)
}

impl Sequence {
    pub const MAX_PLAYBACK_EVENTS: usize = MAX_EVENTS;
    pub const MAX_REPEATS: u32 = 99_999;
    pub const MAX_TEXT_BYTES: usize = 64 * 1024;

    /// Local editing permits unfinished actions and empty, paired loops.
    pub fn validate_structure(&self) -> Result<()> {
        ensure!(self.steps.len() <= MAX_ROWS, "Too many rows in this draft");
        super::parts::layout(&self.steps)?;
        let mut depth = 0usize;
        let mut rows = self.steps.len();
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::Switch(s) => s.validate()?,
                Step::Path(path) => {
                    rows += path.validate()? - 1;
                    ensure!(rows <= MAX_ROWS, "Too many positions in this draft");
                }
                Step::MouseEdge(bit, _) => ensure!(
                    bit.is_power_of_two() && *bit <= 16,
                    "Invalid mouse button on row {}",
                    i + 1
                ),
                Step::Part(_) => ensure!(
                    depth == 0,
                    "A loop cannot cross a macro section on row {}",
                    i + 1
                ),
                Step::LoopStart(count) => {
                    ensure!(
                        (1..=Self::MAX_REPEATS).contains(count),
                        "Loop on row {} needs 1–99,999 passes",
                        i + 1
                    );
                    depth += 1;
                }
                Step::LoopEnd => {
                    ensure!(depth > 0, "Unmatched End Loop on row {}", i + 1);
                    depth -= 1;
                }
                Step::RandomDelay(low, high) => {
                    ensure!(
                        low <= high && *high <= 5000,
                        "Row {} needs a delay range from 0 to 5000 ms, minimum first",
                        i + 1
                    );
                }
                Step::Text(text) | Step::RunCommand(text) | Step::Launch { target: text, .. } => {
                    ensure!(
                        text.len() <= Self::MAX_TEXT_BYTES && !text.contains('\0'),
                        "Row {} needs at most 64 KiB of text without null characters",
                        i + 1
                    );
                }
                Step::Macro(name) | Step::LegacyMacro(name) => {
                    ensure!(
                        name.len() <= 99 && !name.contains('\0'),
                        "Invalid macro name on row {}",
                        i + 1
                    );
                }
                _ => {}
            }
        }
        ensure!(depth == 0, "Missing End Loop");
        Ok(())
    }

    pub fn expanded_steps(&self) -> Result<Vec<Step>> {
        self.expand_with(&Default::default(), Expansion::Onboard, None)
    }

    /// Repeat row indices before resolving calls. A child inherits the buttons
    /// and media key held at that invocation, which can change between passes.
    /// Bound the row list here and the expanded events separately below.
    fn unrolled_rows(&self) -> Result<Vec<usize>> {
        self.validate_structure()?;
        let mut starts = Vec::new();
        let mut order = Vec::with_capacity(self.steps.len().min(MAX_EVENTS));
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::LoopStart(n) => starts.push((order.len(), *n as usize)),
                Step::LoopEnd => {
                    let (start, count) = starts.pop().context("Missing Start Loop")?;
                    let end = order.len();
                    let len = end - start;
                    ensure!(len != 0, "Add an event between Start Loop and End Loop");
                    ensure!(
                        count <= (MAX_EVENTS - start) / len,
                        "Row {} · Use at most 8192 events",
                        i + 1
                    );
                    for _ in 1..count {
                        order.extend_from_within(start..end);
                    }
                }
                _ => {
                    ensure!(
                        order.len() < MAX_EVENTS,
                        "Row {} · Use at most 8192 events",
                        i + 1
                    );
                    order.push(i);
                }
            }
        }
        Ok(order)
    }

    pub(super) fn expand_with(
        &self,
        children: &std::collections::BTreeMap<&str, Self>,
        destination: Expansion,
        check: Option<super::nested::StepCheck>,
    ) -> Result<Vec<Step>> {
        let local = destination != Expansion::Onboard;
        let order = self.unrolled_rows()?;
        let mut out = Vec::with_capacity(order.len());
        let mut rows = Vec::new();
        for i in order {
            let step = &self.steps[i];
            match step {
                Step::MouseEdge(..) => bail!(
                    "Restore or delete the incomplete mouse click on row {}",
                    i + 1
                ),
                Step::UnassignedMouse(_) | Step::Down(0) | Step::Up(0) => {
                    bail!("Choose a key or mouse button on row {}", i + 1);
                }
                Step::LegacyMacro(name) | Step::Macro(name) if name.is_empty() => {
                    bail!("Choose a macro on row {}", i + 1)
                }
                Step::LegacyMacro(name) => bail!(
                    "Reselect “{name}” on row {} to verify this reference",
                    i + 1
                ),
                Step::Macro(name) => {
                    let child = children
                        .get(name.as_str())
                        .with_context(|| format!("Missing macro “{name}” on row {}", i + 1))?;
                    child.append_call(&self.steps, i, &mut out)?;
                }
                Step::Path(path) => {
                    ensure!(
                        local,
                        "Mouse movement on row {} requires local playback",
                        i + 1
                    );
                    ensure!(
                        path.validate()? <= MAX_EVENTS - out.len(),
                        "Mouse movement on row {} exceeds the 8192-event limit",
                        i + 1
                    );
                    out.extend(path.events());
                }
                Step::Switch(s) if matches!(s.as_ref(), super::switch::Action::Choose { .. }) => {
                    bail!(
                        "Select a local {} on row {}.",
                        if s.lighting() {
                            "lighting scene"
                        } else {
                            "profile"
                        },
                        i + 1
                    )
                }
                Step::MouseDelta(..) if local => {
                    bail!(
                        "Row {} · Mouse deltas require onboard playback on a compatible mouse.",
                        i + 1
                    )
                }
                Step::Audio(_) | Step::Switch(_) if destination == Expansion::Mapped => {
                    bail!(
                        "Row {} · Text, microphone and device controls need a desktop macro shortcut.",
                        i + 1
                    )
                }
                Step::Switch(_)
                | Step::Cursor(..)
                | Step::Foreground(..)
                | Step::Offset(..)
                | Step::Part(_)
                | Step::Audio(_)
                    if !local =>
                {
                    bail!(
                        "Row {} needs UnSynapsed running for local playback. It cannot be stored on the mouse.",
                        i + 1
                    )
                }
                Step::HorizontalWheel(_) if !local => bail!(
                    "Horizontal scrolling on row {} cannot run on the mouse",
                    i + 1
                ),
                Step::RandomDelay(_, _) if !local => {
                    bail!("Choose a fixed delay on row {} for onboard playback", i + 1)
                }
                Step::Launch { .. } | Step::RunCommand(_) => {
                    if local {
                        bail!(
                            "{} on row {} cannot run in local playback",
                            step.label(),
                            i + 1
                        );
                    }
                    bail!("{} on row {} cannot run on the mouse", step.label(), i + 1);
                }
                Step::Text(text) if destination == Expansion::Desktop => {
                    ensure!(!text.is_empty(), "Enter text on row {}", i + 1);
                    ensure!(
                        text.encode_utf16().count() <= 250
                            && text
                                .chars()
                                .all(|c| !c.is_control() || matches!(c, '\n' | '\t')),
                        "Use at most 250 units of printable text on row {}",
                        i + 1
                    );
                    ensure!(
                        out.len() < MAX_EVENTS,
                        "Row {} · Use at most 8192 events",
                        i + 1
                    );
                    // Preserve the row rather than guessing a keyboard layout.
                    // Only an explicitly approved desktop shortcut can play it.
                    out.push(step.clone());
                }
                Step::Text(text) if local && !text.is_ascii() => {
                    bail!(
                        "Row {} · Choose a desktop macro shortcut to type Unicode text.",
                        i + 1
                    )
                }
                Step::Text(text) => {
                    ensure!(!text.is_empty(), "Enter text on row {}", i + 1);
                    // Only US keyboard characters can be encoded. Each needs
                    // at least a press and release, with two more for Shift.
                    let left = MAX_EVENTS - out.len();
                    ensure!(
                        text.len() <= left / 2,
                        "Row {} · Use at most 8192 events",
                        i + 1
                    );
                    let events =
                        type_text(text).map_err(|e| anyhow::anyhow!("Row {} · {e:#}", i + 1))?;
                    ensure!(
                        events.len() <= left,
                        "Row {} · Use at most 8192 events",
                        i + 1
                    );
                    out.extend(events);
                }
                event => {
                    ensure!(
                        out.len() < MAX_EVENTS,
                        "Row {} · Use at most 8192 events",
                        i + 1
                    );
                    out.push(event.clone());
                }
            }
            if check.is_some() {
                rows.resize(out.len(), i + 1);
            }
        }
        ensure!(!out.is_empty(), "Use 1–8192 steps");
        if out.iter().any(|s| matches!(s, Step::DoubleClick(_))) {
            out = expand_double_clicks(out, &mut rows)?;
        }
        if let Some(validate) = check {
            validate(&out, &rows)?;
        }
        Ok(out)
    }

    pub(super) fn wire_steps(&self) -> Result<Cow<'_, [Step]>> {
        if self.steps.iter().all(|step| {
            matches!(
                step,
                Step::Media(_)
                    | Step::Down(1..)
                    | Step::Up(1..)
                    | Step::Buttons(_)
                    | Step::Wheel(_)
                    | Step::Delay(_)
                    | Step::MouseDelta(_, _)
            )
        }) {
            ensure!(
                (1..=MAX_EVENTS).contains(&self.steps.len()),
                "Use 1–8192 steps"
            );
            return Ok(Cow::Borrowed(&self.steps));
        }
        Ok(Cow::Owned(self.expanded_steps()?))
    }

    /// A mouse returns the flat event stream. Compare it without altering the
    /// original draft or equating unrelated drafts based solely on a name.
    pub fn matches_onboard(&self, onboard: &Self) -> bool {
        self.name == onboard.name
            && self
                .wire_steps()
                .is_ok_and(|events| events.as_ref() == onboard.steps)
    }

    /// Timing is also useful for drafts too large to upload. Restore the
    /// previous multiplier exactly on exit, even if the inner one saturated.
    pub fn duration_range_ms(&self) -> (u64, u64) {
        let mut outer = Vec::new();
        let mut multiplier = 1u64;
        let (mut min, mut max) = (0u64, 0u64);
        for step in &self.steps {
            let span = match *step {
                Step::LoopStart(count) => {
                    outer.push(multiplier);
                    multiplier = multiplier.saturating_mul(u64::from(count));
                    continue;
                }
                Step::LoopEnd => {
                    multiplier = outer.pop().unwrap_or(1);
                    continue;
                }
                Step::Path(ref p) => (p.duration(), p.duration()),
                Step::Delay(ms) => (u64::from(ms), u64::from(ms)),
                Step::RandomDelay(low, high) => (u64::from(low), u64::from(high)),
                Step::DoubleClick(true) => (
                    u64::from(DOUBLE_CLICK_GAP_MS),
                    u64::from(DOUBLE_CLICK_GAP_MS),
                ),
                _ => continue,
            };
            min = min.saturating_add(multiplier.saturating_mul(span.0));
            max = max.saturating_add(multiplier.saturating_mul(span.1));
        }
        (min, max)
    }

    #[cfg(test)]
    pub fn duration_ms(&self) -> u64 {
        self.duration_range_ms().1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;

    fn seq(steps: Vec<Step>) -> Sequence {
        Sequence {
            name: "Nested test".into(),
            steps,
        }
    }

    #[test]
    fn random_delay_and_horizontal_wheel_are_lossless_local_rows() -> Result<()> {
        let draft = seq(vec![
            LoopStart(2),
            RandomDelay(0, 5000),
            HorizontalWheel(true),
            HorizontalWheel(false),
            LoopEnd,
        ]);
        draft.validate_structure()?;
        assert_eq!(draft.duration_ms(), 10_000);
        assert_eq!(
            serde_json::from_slice::<Sequence>(&serde_json::to_vec(&draft)?)?,
            draft
        );
        for row in [
            RandomDelay(0, 0),
            RandomDelay(25, 250),
            HorizontalWheel(false),
            HorizontalWheel(true),
        ] {
            let draft = seq(vec![row]);
            draft.validate_structure()?;
            assert!(draft.encode().is_err());
        }
        for row in [RandomDelay(1, 0), RandomDelay(0, 5001)] {
            assert!(seq(vec![row]).validate_structure().is_err());
        }
        Ok(())
    }

    #[test]
    fn double_click_keeps_interleaved_buttons_and_timing() -> Result<()> {
        let draft = seq(vec![
            Buttons(2),
            LoopStart(2),
            DoubleClick(true),
            Delay(12),
            Buttons(6),
            DoubleClick(false),
            Buttons(2),
            LoopEnd,
            Buttons(0),
        ]);
        let one_pass = [
            Buttons(3),
            Buttons(2),
            Delay(10),
            Buttons(3),
            Buttons(2),
            Delay(12),
            Buttons(6),
            Buttons(2),
        ];
        let mut expected = vec![Buttons(2)];
        expected.extend_from_slice(&one_pass);
        expected.extend_from_slice(&one_pass);
        expected.push(Buttons(0));
        assert_eq!(draft.duration_ms(), 44);
        assert_eq!(draft.expanded_steps()?, expected);
        let (bytes, count) = draft.encode_and_count()?;
        assert_eq!(count, expected.len());
        assert_eq!(bytes, seq(expected).encode()?);
        assert!(draft.matches_onboard(&Sequence::decode(draft.name.clone(), &bytes)?));
        Ok(())
    }

    #[test]
    fn double_click_release_leaves_later_left_click_untouched() -> Result<()> {
        let draft = seq(vec![
            DoubleClick(true),
            Delay(23),
            Buttons(1),
            DoubleClick(false),
            Delay(42),
            Buttons(0),
        ]);
        assert_eq!(
            draft.expanded_steps()?,
            [
                Buttons(1),
                Buttons(0),
                Delay(10),
                Buttons(1),
                Buttons(0),
                Delay(23),
                Buttons(1),
                Delay(42),
                Buttons(0),
            ]
        );
        assert_eq!(seq(vec![DoubleClick(true)]).duration_ms(), 10);
        assert_eq!(seq(vec![DoubleClick(false)]).duration_ms(), 0);
        Ok(())
    }

    #[test]
    fn unsafe_double_clicks_are_never_uploaded() {
        for rows in [
            vec![DoubleClick(false)],
            vec![DoubleClick(true)],
            vec![
                DoubleClick(true),
                DoubleClick(true),
                DoubleClick(false),
                DoubleClick(false),
            ],
            vec![
                Buttons(1),
                DoubleClick(true),
                DoubleClick(false),
                Buttons(0),
            ],
            vec![
                LoopStart(1639),
                DoubleClick(true),
                DoubleClick(false),
                LoopEnd,
            ],
            vec![LoopStart(2), DoubleClick(true), LoopEnd, DoubleClick(false)],
        ] {
            assert!(seq(rows).encode().is_err());
        }
    }

    #[test]
    fn nested_loop_is_compact_locally_and_flat_onboard() -> Result<()> {
        let draft = seq(vec![
            Delay(5),
            LoopStart(2),
            Down(4),
            LoopStart(3),
            Delay(10),
            Wheel(false),
            LoopEnd,
            Up(4),
            LoopEnd,
            Delay(7),
        ]);
        let original = draft.clone();
        let playback = seq(vec![
            Delay(5),
            Down(4),
            Delay(10),
            Wheel(false),
            Delay(10),
            Wheel(false),
            Delay(10),
            Wheel(false),
            Up(4),
            Down(4),
            Delay(10),
            Wheel(false),
            Delay(10),
            Wheel(false),
            Delay(10),
            Wheel(false),
            Up(4),
            Delay(7),
        ]);
        assert_eq!(draft.duration_ms(), 72);
        let (wire, count) = draft.encode_and_count()?;
        assert_eq!(count, 18);
        assert_eq!(wire, playback.encode()?);
        assert_eq!(draft, original);
        let mut onboard = Sequence::decode(draft.name.clone(), &wire)?;
        assert!(draft.matches_onboard(&onboard));
        onboard.name.push('!');
        assert!(!draft.matches_onboard(&onboard));
        onboard.name = draft.name.clone();
        onboard.steps.pop();
        assert!(!draft.matches_onboard(&onboard));
        Ok(())
    }

    #[test]
    fn drafts_need_pairs_and_valid_counts_but_can_be_incomplete() {
        for rows in [
            vec![LoopEnd, Delay(2)],
            vec![LoopStart(2), Delay(2)],
            vec![LoopStart(1), LoopStart(1), LoopEnd],
            vec![LoopStart(0), Delay(2), LoopEnd],
            vec![LoopStart(100_000), Delay(2), LoopEnd],
        ] {
            let draft = seq(rows);
            assert!(draft.validate_structure().is_err());
            assert!(draft.encode().is_err());
        }
        for rows in [
            vec![Delay(1), LoopStart(1), LoopEnd],
            vec![LoopStart(2), Down(4), LoopEnd, Up(4)],
            vec![LoopStart(99_999), Delay(1), LoopEnd],
        ] {
            let draft = seq(rows);
            assert!(draft.validate_structure().is_ok());
            assert!(draft.encode().is_err());
        }
    }

    #[test]
    fn text_and_draft_only_rows_survive_json_without_sending_placeholders() -> Result<()> {
        let draft = seq(vec![LoopStart(2), Text("A!".into()), LoopEnd]);
        let keys = type_text("A!")?;
        let mut flat = keys.clone();
        flat.extend(keys);
        assert_eq!(draft.expanded_steps()?, flat);
        assert_eq!(draft.encode_and_count()?.1, 16);
        assert_eq!(draft.steps.len(), 3);
        for row in [
            Down(0),
            Up(0),
            UnassignedMouse(true),
            UnassignedMouse(false),
            Text(String::new()),
            Text("€".into()),
            Text("A".repeat(2049)),
            Text("b".repeat(4097)),
            RunCommand("example".into()),
            Launch {
                website: false,
                target: "sample".into(),
            },
            Launch {
                website: true,
                target: "https://example.invalid/".into(),
            },
            Macro(String::new()),
        ] {
            let draft = seq(vec![row]);
            assert!(draft.validate_structure().is_ok());
            assert_eq!(
                serde_json::from_slice::<Sequence>(&serde_json::to_vec(&draft)?)?,
                draft
            );
            assert!(draft.encode().is_err());
        }
        assert!(
            seq(vec![RunCommand("x".repeat(Sequence::MAX_TEXT_BYTES + 1))])
                .validate_structure()
                .is_err()
        );
        assert!(seq(vec![Text("a\0b".into())]).validate_structure().is_err());
        Ok(())
    }

    #[test]
    fn expansion_accounts_for_prefix_suffix_and_repeated_events() -> Result<()> {
        let mut draft = seq(vec![Delay(1), LoopStart(8191), Delay(2), LoopEnd]);
        assert_eq!(draft.expanded_steps()?.len(), MAX_EVENTS);
        assert_eq!(draft.duration_ms(), 16_383);
        draft.steps.push(Delay(1));
        assert!(draft.expanded_steps().is_err());
        draft.steps[1] = LoopStart(8192);
        assert!(draft.expanded_steps().is_err());
        Ok(())
    }

    #[test]
    fn extreme_nesting_is_iterative_and_timing_saturates_only_when_needed() {
        let mut rows = vec![LoopStart(99_999); 49_999];
        rows.push(Delay(0));
        rows.extend(std::iter::repeat_n(LoopEnd, 49_999));
        rows.push(Delay(7));
        let mut draft = seq(rows);
        assert!(draft.validate_structure().is_ok());
        assert!(draft.expanded_steps().is_err());
        assert_eq!(draft.duration_ms(), 7);
        draft.steps[49_999] = Delay(1);
        assert_eq!(draft.duration_ms(), u64::MAX);
        draft.steps.push(Delay(3));
        assert!(draft.validate_structure().is_err());
    }
}
