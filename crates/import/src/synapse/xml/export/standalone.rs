//! A Synapse import can give a child a new identifier without repairing
//! existing callers. Prepare self-contained XML without changing the library.
use super::{Sequence, Step};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

const LIMIT: usize = Sequence::MAX_PLAYBACK_EVENTS;

pub(super) fn build(macros: &[Sequence]) -> Result<Vec<Sequence>> {
    ensure!(
        (1..=4096).contains(&macros.len()),
        "Export 1–4096 macros at a time"
    );
    let order = Sequence::dependency_order(macros, macros)?;
    let mut children = BTreeMap::new();
    // Reserve before cloning. A shared child may itself contain many
    // large text rows, or be called thousands of times by many parents.
    let mut budget = LIMIT * 32;
    for seq in &order {
        let flat = inline(seq, &children, &mut budget)
            .map_err(|e| anyhow::anyhow!("Macro {} · {e:#}", seq.name))?;
        ensure!(
            children.insert(seq.name.as_str(), flat).is_none(),
            "Duplicate macro names"
        );
    }
    Ok(order
        .into_iter()
        .map(|seq| children.remove(seq.name.as_str()).unwrap().0)
        .collect())
}

fn inline(
    seq: &Sequence,
    children: &BTreeMap<&str, (Sequence, usize)>,
    budget: &mut usize,
) -> Result<(Sequence, usize)> {
    seq.validate_structure()?;
    let before = *budget;
    let mut steps = Vec::new();
    for (i, step) in seq.steps.iter().enumerate() {
        let cost = match step {
            Step::Macro(name) => {
                children
                    .get(name.as_str())
                    .context("Missing nested macro")?
                    .1
            }
            Step::Text(s) | Step::RunCommand(s) | Step::Launch { target: s, .. } => {
                1 + s.len().div_ceil(size_of::<Step>())
            }
            Step::Path(p) => p.validate()?,
            // Never let a call consume a sequence or phase boundary, or
            // clone arbitrary opaque switch metadata in an unsupported row.
            Step::Part(_) => bail!("Synapse XML import loses sequence or phased boundaries"),
            Step::Switch(_) => bail!(
                "Use JSON to keep device and lighting targets. XML stores only list positions."
            ),
            Step::MouseDelta(..) => bail!("Use JSON to keep mouse deltas in device counts."),
            Step::RandomDelay(..) => bail!("Synapse XML import loses randomized delays"),
            Step::LegacyMacro(_) | Step::MouseEdge(..) | Step::UnassignedMouse(_) => {
                bail!("Complete the unfinished action before exporting")
            }
            Step::Down(0) | Step::Up(0) => bail!("Choose a key or mouse button on row {}", i + 1),
            _ => 1,
        };
        *budget = budget
            .checked_sub(cost)
            .context("Nested macros require too much memory")?;
        if let Step::Macro(name) = step {
            children[name.as_str()]
                .0
                .append_call(&seq.steps, i, &mut steps)?;
        } else {
            ensure!(steps.len() < LIMIT, "Use at most 8192 events");
            steps.push(step.clone());
        }
    }
    check_timeline(&steps)?;
    Ok((
        Sequence {
            name: seq.name.clone(),
            steps,
        },
        before - *budget,
    ))
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Held {
    keys: [u64; 4],
    buttons: u8,
    media: bool,
    double: bool,
}

/// Playback compilers replace gestures and text with destination-specific
/// events, or reject XML-only rows. Check control ownership and bound the
/// expanded timeline here without changing those rows or unrolling loops.
fn check_timeline(steps: &[Step]) -> Result<()> {
    let mut held = Held::default();
    let mut loops = Vec::new();
    let mut total = 0usize;
    for (i, step) in steps.iter().enumerate() {
        let row = i + 1;
        let count = match *step {
            Step::LoopStart(passes) => {
                loops.push((total, passes as usize, held));
                continue;
            }
            Step::LoopEnd => {
                let (start, passes, original) = loops.pop().context("Missing Start Loop")?;
                let body = total - start;
                ensure!(body != 0, "Add an event between Start Loop and End Loop");
                ensure!(
                    passes <= (LIMIT - start) / body,
                    "Row {row} · Use at most 8192 events"
                );
                ensure!(
                    passes == 1 || held == original,
                    "Row {row} · Use matched key and button presses and releases"
                );
                total = start + passes * body;
                continue;
            }
            Step::Down(k) | Step::Up(k) => {
                let word = &mut held.keys[usize::from(k / 64)];
                let bit = 1 << (k % 64);
                ensure!(
                    (*word & bit == 0) == matches!(step, Step::Down(_)),
                    "Unmatched key event on row {row}"
                );
                *word ^= bit;
                1
            }
            Step::Buttons(mask) => {
                ensure!(
                    mask < 32 && (held.buttons ^ mask).count_ones() == 1,
                    "A mouse row must change exactly one button"
                );
                held.buttons = mask;
                1
            }
            Step::DoubleClick(true) => {
                ensure!(!held.double, "Row {row} · Missing double-click release");
                ensure!(
                    held.buttons & 1 == 0,
                    "Row {row} · Release left click before starting a double click"
                );
                held.double = true;
                5
            }
            Step::DoubleClick(false) => {
                ensure!(
                    held.double,
                    "Row {row} · Missing double-click press before release"
                );
                held.double = false;
                0
            }
            Step::Media(key) => {
                ensure!(
                    held.media == (key == 0),
                    "Row {row} · Use matched key and button presses and releases"
                );
                held.media = key != 0;
                1
            }
            Step::Text(_) | Step::RunCommand(_) | Step::Launch { .. } | Step::Audio(_) => {
                ensure!(
                    held == Held::default(),
                    "Release all keys and buttons before the desktop action on row {row}"
                );
                1
            }
            Step::Path(ref p) => p.validate()?,
            _ => 1,
        };
        total += count;
        ensure!(total <= LIMIT, "Row {row} · Use at most 8192 events");
    }
    ensure!(total != 0, "Use 1–8192 steps");
    ensure!(
        held == Held::default(),
        "Use matched key and button presses and releases"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bindings::MacroPart, synapse::standalone_xml};
    use Step::*;
    fn m(name: &str, steps: Vec<Step>) -> Sequence {
        Sequence {
            name: name.into(),
            steps,
        }
    }

    #[test]
    fn every_document_stands_alone_after_import_rekeys_the_file() -> Result<()> {
        let pair = m("Right", vec![Buttons(2), Buttons(0)]);
        let drag = m("Drag", vec![Buttons(1), Macro("Right".into()), Buttons(0)]);
        let parent = m(
            "Parent",
            vec![
                LoopStart(2),
                Macro("Drag".into()),
                LoopEnd,
                Text("a<&b".into()),
                RunCommand("inert".into()),
            ],
        );
        let input = [parent, pair.clone(), drag];
        let before = input.clone();
        let mut folders = super::super::Folders::default();
        folders.set_delay_mode("Parent", 2);
        let all = standalone_xml(&input, &folders, None)?;
        assert_eq!(
            all,
            [
                pair,
                m("Drag", vec![Buttons(1), Buttons(3), Buttons(1), Buttons(0)]),
                m(
                    "Parent",
                    vec![
                        LoopStart(2),
                        Buttons(1),
                        Buttons(3),
                        Buttons(1),
                        Buttons(0),
                        LoopEnd,
                        Text("a<&b".into()),
                        RunCommand("inert".into())
                    ]
                ),
            ]
        );
        let only = standalone_xml(&input, &folders, Some("Parent"))?;
        assert_eq!(only, all[2..]);
        let canvas = super::super::Canvas {
            screen: Some([1024, 768]),
            scale: 1.0,
        };
        super::super::render(&all, canvas, &folders, |_, seq, xml| {
            assert!(!xml.contains("<Type>7</Type>"));
            let mut docs = super::super::parse_at(xml.as_bytes(), || canvas)?;
            assert_eq!(docs.len(), 1);
            assert_eq!(docs[0].delay_mode, folders.delay_mode(&seq.name));
            docs[0].guid = Some(super::super::guid()?);
            assert_eq!(super::super::resolve(docs)?, std::slice::from_ref(seq));
            Ok(())
        })?;
        assert_eq!(input, before);
        Ok(())
    }

    #[test]
    fn invalid_calls_and_unrepresentable_or_unsafe_combinations_never_get_a_preview() {
        let review = |parent, child| {
            standalone_xml(
                &[m("P", parent), m("C", child)],
                &Default::default(),
                Some("P"),
            )
        };
        let call = || Macro("C".into());
        for child in [
            vec![Macro("P".into())],
            vec![Macro("Missing".into())],
            vec![Part(MacroPart::Sequence), Delay(5)],
            vec![RandomDelay(0, 1)],
            vec![Buttons(1)],
            vec![Up(4)],
            vec![Media(0)],
            vec![DoubleClick(true)],
            vec![LoopStart(0), Wheel(false), LoopEnd],
            vec![LoopStart(2), Down(4), LoopEnd, Up(4)],
            vec![LoopStart(2), LoopEnd],
        ] {
            assert!(review(vec![call()], child).is_err());
        }
        assert!(review(vec![Down(4), call(), Up(4)], vec![Down(4), Up(4)]).is_err());
        assert!(
            review(
                vec![Buttons(1), call(), Buttons(0)],
                vec![Buttons(1), Buttons(0)]
            )
            .is_err()
        );
        assert!(
            review(
                vec![Buttons(1), call(), Buttons(0)],
                vec![DoubleClick(true), DoubleClick(false)]
            )
            .is_err()
        );
    }

    #[test]
    fn bounds_include_nested_loops_and_cloned_text() -> Result<()> {
        let child = m("C", vec![LoopStart(64), Wheel(false), LoopEnd]);
        let parent = |passes| m("P", vec![LoopStart(passes), Macro("C".into()), LoopEnd]);
        build(&[parent(128), child.clone()])?;
        assert!(build(&[parent(129), child]).is_err());
        let large = m("C", vec![Text("a".repeat(Sequence::MAX_TEXT_BYTES))]);
        let many = m("P", vec![Macro("C".into()); 512]);
        assert!(
            build(&[many, large])
                .unwrap_err()
                .to_string()
                .contains("too much memory")
        );
        Ok(())
    }
}
