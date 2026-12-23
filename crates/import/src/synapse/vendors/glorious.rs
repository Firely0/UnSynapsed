//! Glorious CORE 2.1.25 writes schedule entries to datastore/Macros.json.
//! 2.1.3 uses a NeDB log and the version 1 export's per-input timeline.
//! Both record intervals that can overlap, rather than a list of taps.
use super::super::{mouse, multimedia};
use crate::bindings::{Sequence, Step, key_id};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
enum Input {
    Key(u8),
    Mouse(u8),
    Media(u16),
}

fn input(id: &str) -> Result<Input> {
    let key = match id {
        // CORE encodes mouse buttons with DOM button numbers. Keyboard
        // digits are always prefixed with Digit in this representation.
        "0" | "LeftButton" | "mouse_left" | "Left Click" => return Ok(Input::Mouse(0)),
        "2" | "RightButton" | "mouse_right" | "Right Click" => return Ok(Input::Mouse(1)),
        "1" | "MiddleButton" | "mouse_middle" | "Scroll Click" => return Ok(Input::Mouse(2)),
        "3" | "BackButton" | "mouse_back" | "Back Key" => return Ok(Input::Mouse(3)),
        "4" | "ForwardButton" | "mouse_forward" | "Forward Key" => return Ok(Input::Mouse(4)),
        "AudioVolumeMute" => return Ok(Input::Media(0xe2)),
        "AudioVolumeUp" => return Ok(Input::Media(0xe9)),
        "AudioVolumeDown" => return Ok(Input::Media(0xea)),
        "MediaPlayPause" => return Ok(Input::Media(0xcd)),
        "MediaTrackNext" => return Ok(Input::Media(0xb5)),
        "MediaTrackPrevious" => return Ok(Input::Media(0xb6)),
        "MediaStop" => return Ok(Input::Media(0xb7)),
        "Esc" => 41,
        "Break" => 72,
        "Minus" => 45,
        "Equal" => 46,
        "BracketLeft" => 47,
        "BracketRight" => 48,
        "Backslash" | "IntlBackslash" | "|" => 49,
        "Hashtag" => 50,
        "Semicolon" => 51,
        "Quote" => 52,
        "Backquote" | "~" => 53,
        "Comma" => 54,
        "Period" | "dot" => 55,
        "Slash" => 56,
        "CapsLock" => 57,
        "PrintScreen" => 70,
        "ScrollLock" => 71,
        "PageUp" => 75,
        "PageDown" => 78,
        "ArrowRight" => 79,
        "ArrowLeft" => 80,
        "ArrowDown" => 81,
        "ArrowUp" => 82,
        "NumLock" => 83,
        "NumpadDivide" | "Num /" => 84,
        "NumpadMultiply" | "Num *" => 85,
        "NumpadSubtract" | "Num -" => 86,
        "NumpadAdd" | "Num +" => 87,
        "NumpadEnter" => 88,
        "NumpadDecimal" => 99,
        "BackslashLeft" => 100,
        "ContextMenu" => 101,
        "NumpadEqual" => 103,
        "ControlLeft" | "Ctrl" => 224,
        "ShiftLeft" | "Shift" => 225,
        "AltLeft" | "Alt" => 226,
        "MetaLeft" | "Left Win" => 227,
        "ControlRight" => 228,
        "ShiftRight" => 229,
        "AltRight" => 230,
        "MetaRight" | "Right Win" => 231,
        _ => {
            ensure!(id.len() <= 64, "invalid input name");
            let mapped = if let Some(n) = id.strip_prefix("Numpad") {
                key_id(&format!("Pad {n}"))
            } else {
                key_id(
                    id.strip_prefix("Key")
                        .or_else(|| id.strip_prefix("Digit"))
                        .unwrap_or(id),
                )
            };
            mapped.with_context(|| format!("unsupported input “{id}”"))?
        }
    };
    Ok(Input::Key(key))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    input_name: Option<String>,
    start_time: f64,
    end_time: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Track {
    component_identifier: Option<String>,
    #[serde(alias = "data")]
    actions: Vec<Action>,
}

#[derive(Deserialize)]
struct Schedule {
    entries: Vec<Track>,
}

#[derive(Deserialize)]
struct Record<'a> {
    name: String,
    #[serde(borrow)]
    schedule: Option<&'a RawValue>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
    mode: Option<String>,
    #[serde(rename = "m_Identifier")]
    legacy_mode: Option<Value>,
}

// CORE iterates the original object's properties before stable-sorting the
// edges. Alphabetizing tracks could press a letter before its modifier.
fn legacy_tracks(data: &RawValue) -> Result<Vec<Track>> {
    use serde::de::{MapAccess, Visitor};
    struct Tracks;
    impl<'de> Visitor<'de> for Tracks {
        type Value = Vec<Track>;
        fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            fmt.write_str("a CORE input map")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut tracks = Vec::new();
            while let Some((id, mut track)) = map.next_entry::<String, Track>()? {
                track.component_identifier = Some(id);
                tracks.push(track);
            }
            Ok(tracks)
        }
    }
    use serde::Deserializer;
    if data.get().trim_ascii_start().starts_with('[') {
        // The preinstalled, unrecorded Macro 1 has content: [].
        ensure!(
            serde_json::from_str::<Vec<serde::de::IgnoredAny>>(data.get())?.is_empty(),
            "unsupported CORE track list"
        );
        return Ok(Vec::new());
    }
    Ok(serde_json::Deserializer::from_str(data.get()).deserialize_map(Tracks)?)
}

fn timeline(tracks: Vec<Track>, rows: &mut usize) -> Result<Vec<Step>> {
    let mut edges = Vec::new();
    for track in tracks {
        for action in track.actions {
            ensure!(edges.len() < 100_000, "too many actions");
            let id = action
                .input_name
                .as_deref()
                .or(track.component_identifier.as_deref())
                .context("missing input name")?;
            let input = input(id)?;
            let (start, end) = (action.start_time, action.end_time);
            ensure!(
                start >= 0. && end >= start && end <= f64::from(u32::MAX),
                "incomplete or invalid interval for {id}"
            );
            edges.push((start, input, true));
            edges.push((end, input, false));
        }
    }
    // Like CORE's device encoder, start at the first press. Round relative
    // timestamps once so fractional intervals don't accumulate drift.
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let origin = edges.first().context("empty macro")?.0;
    let mut keys = BTreeSet::new();
    let mut buttons = 0;
    let mut media = multimedia::Press::default();
    let mut steps = Vec::new();
    let mut last = 0;
    for (when, input, down) in edges {
        let now = (when - origin).round() as u32;
        if now > last {
            steps.push(Step::Delay(now - last));
        }
        last = now;
        steps.push(match input {
            Input::Mouse(key) => mouse(&mut buttons, key, down)?,
            Input::Media(code) => media.event(code, down)?,
            Input::Key(key) if down => {
                ensure!(keys.insert(key), "overlapping presses of the same key");
                Step::Down(key)
            }
            Input::Key(key) => {
                ensure!(keys.remove(&key), "key released before its press");
                Step::Up(key)
            }
        });
    }
    *rows += steps.len();
    media.idle()?;
    Ok(steps)
}

fn convert(
    data: &RawValue,
    version: Option<u64>,
    rows: &mut usize,
    warnings: &mut Vec<String>,
) -> Result<Sequence> {
    let record: Record<'_> = serde_json::from_str(data.get())?;
    let name = record.name.trim();
    ensure!(
        !name.is_empty() && name.len() <= 99 && !name.contains('\0'),
        "invalid macro name"
    );
    let (tracks, note) = match (record.schedule, record.content, version) {
        (Some(s), None, None | Some(2)) => {
            let note = match record.mode.as_deref() {
                None | Some("NoRepeat") => None,
                Some("RepeatWhileHolding") => Some("Select repeat while held when assigning it."),
                Some("Toggle") => Some("Select toggle when assigning it."),
                _ => bail!("unsupported playback mode"),
            };
            (serde_json::from_str::<Schedule>(s.get())?.entries, note)
        }
        (None, Some(data), None | Some(1)) => {
            // Older CORE editors and the v2 migration tool disagree on which
            // of 2 and 3 means toggle. Do not choose a binding for the user.
            let note = record
                .legacy_mode
                .filter(|m| m == "2" || m == "3")
                .map(|_| "Check the original repeat or toggle setting when assigning it.");
            (legacy_tracks(data)?, note)
        }
        _ => bail!("unsupported CORE recording version"),
    };
    let seq = Sequence {
        name: name.to_owned(),
        steps: timeline(tracks, rows)?,
    };
    seq.validate_structure()?;
    if let Some(note) = note {
        warnings.push(format!("Glorious CORE macro “{name}” · {note}"));
    }
    Ok(seq)
}

#[derive(Deserialize)]
struct LogEntry {
    #[serde(rename = "_id")]
    id: Option<String>,
    #[serde(rename = "$$deleted", default)]
    deleted: bool,
    #[serde(rename = "$$indexCreated", alias = "$$indexRemoved")]
    index: Option<serde::de::IgnoredAny>,
}

fn live_records(text: &str) -> Result<Vec<&RawValue>> {
    let mut active = BTreeMap::new();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        ensure!(number < 100_000, "Too many entries in the CORE database");
        let meta: LogEntry = serde_json::from_str(line)
            .with_context(|| format!("Invalid CORE record on line {}", number + 1))?;
        if meta.index.is_some() {
            continue;
        }
        let id = meta.id.context("Missing CORE record ID")?;
        ensure!(!id.is_empty() && id.len() <= 128, "Invalid CORE record ID");
        if meta.deleted {
            active.remove(&id);
        } else {
            active.insert(id, (number, serde_json::from_str::<&RawValue>(line)?));
        }
    }
    let mut rows: Vec<_> = active.into_values().collect();
    rows.sort_unstable_by_key(|(n, _)| *n);
    Ok(rows.into_iter().map(|(_, row)| row).collect())
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    macros: Option<Vec<&'a RawValue>>,
    #[serde(rename = "exportVersion")]
    version: Option<u64>,
    #[serde(borrow)]
    value: Option<&'a RawValue>,
}

pub(super) fn parse(
    name: &str,
    bytes: &[u8],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Ok(None);
    }
    let text = std::str::from_utf8(bytes)?;
    let (records, version) = if name.eq_ignore_ascii_case("MacroDB.db") {
        (live_records(text)?, None)
    } else {
        if !text.contains("\"schedule\"") && !text.contains("\"m_Identifier\"") {
            return Ok(None);
        }
        let root: Envelope<'_> = serde_json::from_str(text)?;
        let docs = match (root.macros, root.value) {
            (Some(items), _) => items,
            (None, Some(value)) if root.version.is_some() => vec![value],
            _ => vec![serde_json::from_str(text)?],
        };
        if !docs.iter().any(|r| {
            serde_json::from_str::<Record>(r.get()).is_ok_and(|r| {
                r.schedule.is_some() || r.legacy_mode.is_some() && r.content.is_some()
            })
        }) {
            return Ok(None);
        }
        (docs, root.version)
    };
    ensure!(records.len() <= 4096, "Too many Glorious CORE macros");
    let mut rows = 0;
    let mut macros = Vec::new();
    for (i, record) in records.iter().enumerate() {
        match convert(record, version, &mut rows, warnings) {
            Ok(seq) => macros.push(seq),
            Err(e) => {
                let label = serde_json::from_str::<Record>(record.get())
                    .ok()
                    .map(|r| r.name.chars().take(99).collect())
                    .unwrap_or_else(|| format!("#{}", i + 1));
                warnings.push(format!("Glorious CORE · skipped “{label}” · {e:#}"));
            }
        }
        ensure!(rows <= 500_000, "Too many CORE macro rows");
    }
    Ok(Some(macros))
}

#[cfg(test)]
mod tests;
