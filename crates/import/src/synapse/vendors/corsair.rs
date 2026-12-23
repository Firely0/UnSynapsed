//! CUE 2 and iCUE use Cereal XML in exports, installed profiles and action
//! libraries. Only follow recorded MacroAction data. Never run a linked
//! command or open files referenced by a profile. CUE 1 used plain XML.
mod events;
#[cfg(test)]
mod tests;

use crate::{
    bindings::{Sequence, Step},
    synapse::xml::movement::Canvas,
};
use anyhow::{Context, Result, ensure};
use events::Timeline;
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
};

fn child<'a>(n: Node<'a, '_>, tag: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.has_tag_name(tag))
}

fn text<'a>(n: Node<'a, '_>, tag: &str) -> Option<&'a str> {
    child(n, tag)?.text().map(str::trim)
}

fn number<T: std::str::FromStr>(n: Node<'_, '_>, tag: &str) -> Result<T> {
    text(n, tag)
        .and_then(|value| value.parse().ok())
        .with_context(|| format!("missing or invalid {tag}"))
}

pub(super) fn parse(
    name: &str,
    bytes: &[u8],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    let Ok(input) = std::str::from_utf8(bytes) else {
        return Ok(None);
    };
    if !input.trim_start().starts_with('<') {
        return Ok(None);
    }
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    let cue = ["cueprofile", "cueprofiledata", "cuelibrary"]
        .iter()
        .any(|s| ext.eq_ignore_ascii_case(s));
    let legacy = ext.eq_ignore_ascii_case("act") || ext.eq_ignore_ascii_case("prf");
    if !cue && !legacy && !input.contains("MacroAction") && !input.contains("<Action ") {
        return Ok(None);
    }
    let doc = Document::parse_with_options(
        input,
        ParsingOptions {
            nodes_limit: 300_000,
            ..Default::default()
        },
    )?;
    let mut batch = Batch::default();
    if doc.root_element().has_tag_name("cereal") {
        let archive = Archive::read(&doc)?;
        if archive.macros.is_empty() && !cue {
            return Ok(None);
        }
        for &data in &archive.macros {
            let base = child(data, "base");
            let name = base.and_then(|n| text(n, "name")).unwrap_or_default();
            // CUE 2 stores unnamed helper macros for the down/up halves of
            // ordinary key remaps. They aren't independent recorded macros.
            if name.is_empty()
                && data
                    .parent_element()
                    .and_then(|p| p.parent_element())
                    .is_some_and(|p| {
                        matches!(
                            p.tag_name().name(),
                            "command" | "commandKeyReleased" | "locked_ptr"
                        )
                    })
            {
                continue;
            }
            batch.record(name, warnings, |line| {
                let base = base.context("missing Corsair macro metadata")?;
                archive.rows(data, line)?;
                archive.attach(base, line)
            })?;
        }
    } else {
        // A CUE 1 library includes ordinary commands as well as macros.
        // Its .act exports use <actions>, while .prf can use <Actions>.
        let mut recognized = legacy && legacy_profile(doc.root_element());
        for action in doc.descendants().filter(|n| n.has_tag_name("Action")) {
            let in_list = action
                .parent_element()
                .is_some_and(|p| matches!(p.tag_name().name(), "actions" | "Actions"));
            if !in_list && child(action, "RepeatOptions").is_none() {
                continue;
            }
            if action.attribute("Type") != Some("macro") {
                if legacy && in_list {
                    ensure!(
                        action
                            .attribute("Type")
                            .is_some_and(|s| !s.trim().is_empty())
                            && child(action, "Name").is_some(),
                        "Invalid CUE action"
                    );
                    recognized = true;
                }
                continue;
            }
            if child(action, "Macro").is_none() {
                ensure!(!legacy, "Missing CUE macro events");
                continue;
            }
            recognized = true;
            batch.record(text(action, "Name").unwrap_or_default(), warnings, |line| {
                line.legacy(action)
            })?;
        }
        if !recognized {
            return Ok(None);
        }
    }
    Ok(Some(batch.sequences))
}

fn legacy_profile(root: Node<'_, '_>) -> bool {
    // A profile containing only lighting or device options has no actions.
    // Require the CUE profile structure even if the filename ends in .prf.
    let profile = |p: Node<'_, '_>| {
        p.has_tag_name("profile") && child(p, "name").is_some() && child(p, "devices").is_some()
    };
    profile(root)
        || (root.has_tag_name("ExportedEverything")
            && child(root, "profiles").is_some_and(|items| items.children().any(profile)))
}

// Cereal assigns IDs per archive, separately for classes and shared
// objects. Bit 31 introduces an ID. Subsequent uses can omit the class
// name, reuse an event, or refer back to an already recorded macro.
#[derive(Default)]
struct Archive<'a> {
    classes: HashMap<u32, &'a str>,
    objects: HashMap<u32, (&'a str, Node<'a, 'a>)>,
    macros: Vec<Node<'a, 'a>>,
    reused_bytes: Cell<usize>,
}

impl<'a> Archive<'a> {
    fn read(doc: &'a Document<'_>) -> Result<Self> {
        let mut archive = Self::default();
        for entry in doc.descendants().filter(Node::is_element) {
            let Some(raw) = text(entry, "polymorphic_id") else {
                continue;
            };
            let id = raw.parse::<u32>().context("Invalid Corsair class ID")? & 0x7fff_ffff;
            if let Some(class) = text(entry, "polymorphic_name") {
                ensure!(
                    class.len() <= 256
                        && archive
                            .classes
                            .insert(id, class)
                            .is_none_or(|old| old == class),
                    "Conflicting Corsair class names"
                );
            }
            let Some(&class) = archive.classes.get(&id) else {
                continue;
            };
            let Some(ptr) = child(entry, "ptr_wrapper") else {
                continue;
            };
            let Some(data) = child(ptr, "data") else {
                continue;
            };
            if class == "MacroAction" {
                ensure!(archive.macros.len() < 4096, "Too many Corsair macros");
                archive.macros.push(data);
            }
            if (class == "MacroAction" || class.ends_with("MacroActionEvent"))
                && let Some(raw) = text(ptr, "id")
            {
                let key = raw.parse::<u32>().context("Invalid Corsair object ID")? & 0x7fff_ffff;
                ensure!(
                    archive.objects.insert(key, (class, data)).is_none(),
                    "Duplicate Corsair object ID"
                );
            }
        }
        Ok(archive)
    }

    fn object(&self, entry: Node<'a, 'a>) -> Result<(&'a str, Node<'a, 'a>)> {
        let id = number::<u32>(entry, "polymorphic_id")? & 0x7fff_ffff;
        let &class = self.classes.get(&id).context("unknown event class")?;
        let ptr = child(entry, "ptr_wrapper").context("missing event pointer")?;
        if let Some(data) = child(ptr, "data") {
            return Ok((class, data));
        }
        let key = number::<u32>(ptr, "id")? & 0x7fff_ffff;
        let &(kind, data) = self.objects.get(&key).context("missing shared object")?;
        ensure!(kind == class, "shared object has the wrong type");
        // Repeated references can multiply a small document's parsing cost,
        // even if an invalid event at the very end prevents any import.
        let size = self.reused_bytes.get() + data.range().len();
        ensure!(size <= 64 * 1024 * 1024, "too many shared Corsair records");
        self.reused_bytes.set(size);
        Ok((class, data))
    }

    fn rows(&self, data: Node<'a, 'a>, line: &mut Timeline<'_>) -> Result<()> {
        let events = child(data, "events").context("missing events")?;
        for entry in events.children().filter(Node::is_element) {
            let (class, payload) = self.object(entry)?;
            line.event(class, payload)?;
        }
        line.repeat(child(data, "base").context("missing Corsair macro metadata")?)
    }

    fn attach(&self, base: Node<'a, 'a>, line: &mut Timeline<'_>) -> Result<()> {
        let mut links = attachments(base);
        let Some((kind, ptr)) = links.next() else {
            return Ok(());
        };
        // CUE can store a separate macro on release, including when the
        // main event list is empty. Only follow one level, never recurse
        // through a chain or invoke an attached app, file or other action.
        if kind == "ReleaseAction"
            && links.next().is_none()
            && finite_press(base)
            && let Ok(("MacroAction", data)) = self.object(ptr)
            && let Some(other) = child(data, "base")
            && finite_press(other)
            && attachments(other).next().is_none()
        {
            return line.with_release(|target| self.rows(data, target));
        }
        line.notes
            .push("Attached actions are separate. Only the recorded events were imported.");
        Ok(())
    }
}

fn finite_press(base: Node<'_, '_>) -> bool {
    child(base, "executionHints")
        .and_then(|n| text(n, "execHint"))
        .is_none_or(|h| h == "OnPress")
        && child(base, "repeatOptions").and_then(|n| text(n, "repeatMode"))
            != Some("RepeatConstantly")
}

fn attachments<'a>(base: Node<'a, 'a>) -> impl Iterator<Item = (&'a str, Node<'a, 'a>)> {
    child(base, "attachedActions")
        .into_iter()
        .flat_map(|a| a.children())
        .filter_map(|a| {
            let ptr = child(child(a, "value")?, "locked_ptr")?;
            (text(ptr, "polymorphic_id") != Some("0"))
                .then(|| (text(a, "key").unwrap_or_default(), ptr))
        })
}

#[derive(Default)]
struct Batch {
    sequences: Vec<Sequence>,
    count: usize,
    rows: usize,
    canvas: OnceCell<Canvas>,
}

impl Batch {
    fn record(
        &mut self,
        name: &str,
        warnings: &mut Vec<String>,
        read: impl FnOnce(&mut Timeline<'_>) -> Result<()>,
    ) -> Result<()> {
        self.count += 1;
        ensure!(self.count <= 4096, "Too many Corsair macros");
        if name.is_empty() || name.len() > 99 {
            warnings.push(format!(
                "Skipped Corsair macro {} with an invalid name.",
                self.count
            ));
            return Ok(());
        }
        let mut line = Timeline::new(&self.canvas);
        let result = read(&mut line);
        // Charge failed conversions as well, particularly wheel tick expansion.
        self.rows += line.steps.len();
        ensure!(self.rows <= 500_000, "Too many Corsair macro rows");
        let result = result.and_then(|()| line.finish(name));
        match result {
            Ok(seq) => {
                // A release action may specify the same trigger options.
                line.notes.sort_unstable();
                line.notes.dedup();
                for note in line.notes {
                    warnings.push(format!("Corsair macro “{name}” · {note}"));
                }
                self.sequences.push(seq);
            }
            Err(reason) => warnings.push(format!("Skipped Corsair macro “{name}” · {reason}")),
        }
        Ok(())
    }
}
