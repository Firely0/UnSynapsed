//! SteelSeries GG / Engine 3 library records. The 125.0 macro editor writes
//! final timing as type 4 events. Its recordingOptions and timestamps are
//! editing metadata, not a second set of delays to apply during playback.
mod database;
mod engine2;
#[cfg(test)]
mod tests;

use super::super::{mouse, multimedia};
use crate::bindings::{self, Sequence, Step};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

const MAX_RECORD: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Keys,
    Text,
}

#[derive(Default)]
struct Library {
    drafts: Vec<Sequence>,
    // Assignment options are stored separately. A single macro can be used by
    // several different configurations, each with its own repeat policy.
    ids: BTreeMap<(Kind, String), usize>,
    options: BTreeSet<(usize, String)>,
    seen: usize,
    rows: usize,
}

impl Library {
    fn add(
        &mut self,
        kind: Kind,
        id: Option<&str>,
        name: &str,
        payload: &Value,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        let steps = match kind {
            Kind::Keys => decode(payload).and_then(timeline),
            Kind::Text => decode(payload).and_then(text_macro),
        };
        let index = self.drafts.len();
        self.record(name, steps, warnings)?;
        if self.drafts.len() > index
            && let Some(id) = id.filter(|id| !matches!(*id, "" | "0") && id.len() <= 128)
        {
            self.ids.insert((kind, id.to_owned()), index);
        }
        Ok(())
    }
    fn record(
        &mut self,
        name: &str,
        steps: Result<Vec<Step>>,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        self.seen += 1;
        ensure!(self.seen <= 4096, "Too many SteelSeries macros");
        match steps.and_then(|steps| sequence(name, steps)) {
            Ok(draft) => {
                self.rows += draft.steps.len();
                ensure!(self.rows <= 500_000, "SteelSeries library is too large");
                if draft.steps.iter().any(|s| matches!(s, Step::Launch { .. })) {
                    warnings.push(format!("SteelSeries macro “{name}” contains a program or link. Review its target before assigning it."));
                }
                self.drafts.push(draft);
            }
            Err(error) => {
                let title: String = name.chars().take(99).collect();
                warnings.push(format!("SteelSeries · skipped “{title}” · {error:#}"));
            }
        }
        Ok(())
    }
}

pub(super) fn read_database(
    db: &rusqlite::Connection,
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    let mut library = Library::default();
    if !database::read(db, &mut library, warnings)? && !engine2::read(db, &mut library, warnings)? {
        return Ok(None);
    }
    Ok(Some(library.drafts))
}

pub(super) fn parse(
    _name: &str,
    bytes: &[u8],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    let mut library = Library::default();
    if !matches!(bytes.trim_ascii_start().first(), Some(b'{' | b'[')) {
        return Ok(None);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(None);
    };
    if !(text.contains("extraData")
        || text.contains("text_macro")
        || text.contains("recordingOptions")
        || text.contains("recording_options"))
    {
        return Ok(None);
    }
    let Ok(doc) = serde_json::from_slice::<Value>(bytes) else {
        return Ok(None);
    };
    if !json_records(&doc, &mut library, warnings)? {
        return Ok(None);
    }
    Ok(Some(library.drafts))
}

// The Engine API returns JSON strings inside its records. A JSON export of
// the same database can already contain decoded arrays and objects.
fn decode<T: serde::de::DeserializeOwned>(data: &Value) -> Result<T> {
    if let Some(raw) = data.as_str() {
        ensure!(raw.len() <= MAX_RECORD, "Macro record is too large");
        Ok(serde_json::from_str(raw)?)
    } else {
        Ok(T::deserialize(data)?)
    }
}

fn text_command(row: &Value) -> bool {
    row["command_type"] == "text_macro" || (row["type"] == "text_macro" && !row["params"].is_null())
}

// Engine 3 used integer IDs before switching to GG UUIDs.
fn record_id(id: &Value) -> Option<Cow<'_, str>> {
    match id {
        Value::String(s) if s.len() <= 128 => Some(Cow::Borrowed(s)),
        _ => Some(Cow::Owned(id.as_u64()?.to_string())),
    }
}

fn flag(value: &Value) -> bool {
    value == 1 || value == true || value == "1"
}

fn json_records(doc: &Value, library: &mut Library, warnings: &mut Vec<String>) -> Result<bool> {
    let rows = doc.as_array().or_else(|| doc["macros"].as_array());
    let commands = doc["sse_commands"].as_array();
    let single = doc
        .get("macro")
        .or_else(|| doc.get("sse_command"))
        .unwrap_or(doc);
    let iter = rows
        .into_iter()
        .flatten()
        .chain(commands.into_iter().flatten())
        .chain((rows.is_none() && commands.is_none()).then_some(single));
    if !iter.clone().any(|row| {
        let events = &row["events"];
        text_command(row)
            || (row["name"].is_string()
                && (events.as_str().is_some_and(|s| s.contains("\"extraData\""))
                    || events.as_array().is_some_and(|a| {
                        a.iter()
                            .any(|e| e["type"].is_number() && e["extraData"].is_number())
                    })
                    || (!events.is_null()
                        && (row.get("recordingOptions").is_some()
                            || row.get("recording_options").is_some()))))
    }) {
        return Ok(false);
    }
    let mut users = doc["users"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|user| flag(&user["current"]));
    let active = users
        .next()
        .map(|user| record_id(&user["id"]).context("Invalid SteelSeries account"))
        .transpose()?;
    ensure!(
        users.next().is_none(),
        "Multiple active SteelSeries accounts"
    );
    let mut owner = None;
    for row in iter {
        if flag(&row["is_deleted"]) {
            continue;
        }
        let (kind, data) = match row["command_type"].as_str() {
            _ if text_command(row) => (Kind::Text, &row["params"]),
            Some(_) => continue,
            None => (Kind::Keys, &row["events"]),
        };
        let name = row["name"]
            .as_str()
            .or_else(|| row["display_name"].as_str())
            .unwrap_or("");
        if !row["user_id"].is_null() {
            let id = record_id(&row["user_id"]).context("Invalid SteelSeries account")?;
            if active.as_ref().is_some_and(|current| *current != id) {
                continue;
            }
            ensure!(
                owner.as_ref().is_none_or(|first| *first == id),
                "Select an account in SteelSeries Engine before importing"
            );
            owner = Some(id);
        }
        library.add(kind, record_id(&row["id"]).as_deref(), name, data, warnings)?;
    }
    if let Some(bindings) = doc["bindings"].as_array() {
        if bindings.len() > 65_536 {
            warnings.push("Too many SteelSeries bindings to check all playback options.".into());
        }
        for b in bindings.iter().take(65_536) {
            if flag(&b["is_deleted"]) {
                continue;
            }
            library.binding(
                record_id(&b["macro_id"]).as_deref(),
                record_id(&b["sse_command_id"]).as_deref(),
                &b["playback_options_data"],
                b.get("trigger").unwrap_or(&b["trigger_data"]),
                warnings,
            );
        }
    }
    Ok(true)
}

fn sequence(name: &str, steps: Vec<Step>) -> Result<Sequence> {
    ensure!(
        !name.trim().is_empty() && !name.contains('\0') && name.len() <= 99,
        "Invalid macro name"
    );
    ensure!(
        steps.iter().any(|s| !matches!(s, Step::Part(_))),
        "Empty macro"
    );
    let result = Sequence {
        name: name.to_owned(),
        steps,
    };
    result.validate_structure()?;
    Ok(result)
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: u8,
    code: Option<i64>,
    page: Option<u8>,
    #[serde(rename = "extraData")]
    extra: Option<i64>,
}

fn key(code: i64, down: bool) -> Result<Step> {
    let usage = u8::try_from(code).context("Invalid keyboard usage")?;
    ensure!(
        bindings::key_name(usage) != "?",
        "Unsupported keyboard usage {code}"
    );
    Ok(if down {
        Step::Down(usage)
    } else {
        Step::Up(usage)
    })
}

fn button(buttons: &mut u8, code: i64, down: bool) -> Result<Step> {
    ensure!((1..=5).contains(&code), "Unsupported mouse button {code}");
    mouse(buttons, code as u8 - 1, down)
}

#[derive(Default)]
struct Inputs {
    buttons: u8,
    held: BTreeSet<i64>,
    media: multimedia::Press,
}

impl Inputs {
    fn edge(&mut self, page: u32, code: i64, down: bool) -> Result<Step> {
        // Keyboard-page mute and volume keys have equivalent consumer usages.
        if page == 7 && (127..=129).contains(&code) {
            return self.edge(12, [0xe2, 0xe9, 0xea][(code - 127) as usize], down);
        }
        match page {
            9 => button(&mut self.buttons, code, down),
            12 => {
                let usage = u16::try_from(code).context("Invalid consumer key")?;
                ensure!(
                    bindings::label(bindings::MEDIA, usage) != "?",
                    "Unsupported consumer key {code}"
                );
                self.media.event(usage, down)
            }
            7 => {
                if down {
                    ensure!(self.held.insert(code), "Duplicate key press");
                } else {
                    ensure!(self.held.remove(&code), "Unmatched key release");
                }
                key(code, down)
            }
            _ => bail!("Unsupported HID page {page}"),
        }
    }

    fn idle(&self) -> Result<()> {
        self.media.idle()?;
        ensure!(
            self.buttons == 0 && self.held.is_empty(),
            "Unreleased key or mouse button"
        );
        Ok(())
    }
}

fn timeline(events: Vec<Event>) -> Result<Vec<Step>> {
    ensure!(events.len() <= 100_000, "Too many macro events");
    let mut steps = Vec::with_capacity(events.len());
    let mut inputs = Inputs::default();
    for (i, event) in events.into_iter().enumerate() {
        let row = i + 1;
        let step = match event.kind {
            0 | 2 => {
                let code = event.code.context("Missing button or key code")?;
                let down = match event.extra {
                    Some(1) => true,
                    Some(0) => false,
                    _ => bail!("Invalid key direction on row {row}"),
                };
                let page = match (event.kind, event.page) {
                    (0, _) => 9,
                    (_, Some(12)) => 12,
                    (_, None | Some(1 | 7)) => 7,
                    (_, Some(page)) => bail!("Unsupported key page {page} on row {row}"),
                };
                inputs
                    .edge(page, code, down)
                    .with_context(|| format!("Row {row}"))?
            }
            1 | 12 => {
                let positive = match event.extra.or(event.code) {
                    Some(1) => true,
                    Some(-1 | 255 | 4_294_967_295) => false,
                    Some(0) => continue, // wheel reset
                    _ => bail!("Unsupported scroll value on row {row}"),
                };
                if event.kind == 1 {
                    Step::Wheel(positive)
                } else {
                    Step::HorizontalWheel(positive)
                }
            }
            4 => Step::Delay(
                event
                    .extra
                    .and_then(|v| v.try_into().ok())
                    .context("Invalid delay")?,
            ),
            kind => bail!("Unsupported event type {kind} on row {row}"),
        };
        steps.push(step);
    }
    inputs.idle()?;
    Ok(steps)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextMacro {
    text: String,
    #[serde(default)]
    pre_text_events: Vec<Action>,
    #[serde(default)]
    post_text_events: Vec<Action>,
    #[serde(default)]
    delay: u32,
}

#[derive(Deserialize)]
struct Action {
    #[serde(rename = "type")]
    kind: String,
    code: i64,
}

fn chord(actions: &[Action], steps: &mut Vec<Step>) -> Result<()> {
    ensure!(actions.len() <= 9, "Invalid text macro chord");
    let mut inputs = Inputs::default();
    for (action, down) in actions
        .iter()
        .map(|a| (a, true))
        .chain(actions.iter().rev().map(|a| (a, false)))
    {
        let page = match action.kind.as_str() {
            "key" => 7,
            "mouseButton" => 9,
            _ => bail!("Unsupported text macro chord"),
        };
        steps.push(inputs.edge(page, action.code, down)?);
    }
    inputs.idle()
}

fn text_macro(data: TextMacro) -> Result<Vec<Step>> {
    ensure!(!data.text.is_empty(), "Empty text macro");
    let mut steps = Vec::new();
    chord(&data.pre_text_events, &mut steps)?;
    if !steps.is_empty() && data.delay > 0 {
        steps.push(Step::Delay(data.delay));
    }
    steps.push(Step::Text(data.text));
    if !data.post_text_events.is_empty() && data.delay > 0 {
        steps.push(Step::Delay(data.delay));
    }
    chord(&data.post_text_events, &mut steps)?;
    Ok(steps)
}
