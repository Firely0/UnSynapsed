//! Engine 3 began with macros(id, name, events). Later migrations added
//! accounts, UUIDs, deletion markers, and separate Engine text commands.
//! Keep queries on real tables and never inspect launch commands or paths.
use super::{Kind, Library, decode};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn columns(db: &Connection, table: &str) -> Result<BTreeSet<String>> {
    let ordinary: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_list
                        WHERE schema='main' AND type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?;
    let mut names = BTreeSet::new();
    if ordinary {
        let mut query = db.prepare("SELECT name, hidden FROM pragma_table_xinfo(?1, 'main')")?;
        let mut columns = query.query([table])?;
        while let Some(column) = columns.next()? {
            // Never select a generated expression in place of a stored field.
            if column.get::<_, i64>(1)? != 0 {
                return Ok(BTreeSet::new());
            }
            names.insert(column.get(0)?);
        }
    }
    Ok(names)
}

pub(super) fn has(columns: &BTreeSet<String>, names: &[&str]) -> bool {
    names.iter().all(|name| columns.contains(*name))
}

fn active_user(db: &Connection) -> Result<Option<i64>> {
    if !has(&columns(db, "users")?, &["current", "id"]) {
        return Ok(None);
    }
    let mut query = db.prepare("SELECT id FROM main.users WHERE current = 1 LIMIT 2")?;
    let mut rows = query.query([])?;
    let id = rows.next()?.map(|row| row.get(0)).transpose()?;
    ensure!(
        rows.next()?.is_none(),
        "Multiple active SteelSeries accounts"
    );
    Ok(id)
}

pub(super) fn read(
    db: &Connection,
    library: &mut Library,
    warnings: &mut Vec<String>,
) -> Result<bool> {
    let macros = columns(db, "macros")?;
    let commands = columns(db, "sse_commands")?;
    let keys = has(&macros, &["id", "name", "events"]);
    let text = has(&commands, &["id", "command_type", "display_name", "params"]);
    if !keys && !text {
        return Ok(false);
    }

    // Table/column names and filters are fixed here. User IDs are bound as
    // values. Signed-out legacy stores must resolve to a single owner.
    let active = active_user(db)?;
    let mut owner = None;
    for (kind, supported, columns) in [(Kind::Keys, keys, macros), (Kind::Text, text, commands)] {
        if !supported {
            continue;
        }
        let (table, fields, condition) = match kind {
            Kind::Keys => ("macros", "name, events", "1"),
            Kind::Text => (
                "sse_commands",
                "display_name, params",
                "command_type='text_macro'",
            ),
        };
        let user = if columns.contains("user_id") {
            "user_id"
        } else {
            "NULL"
        };
        let live = if columns.contains("is_deleted") {
            "is_deleted=0"
        } else {
            "1"
        };
        let mut query = db.prepare(&format!(
            "SELECT CAST(id AS TEXT), {fields}, {user} FROM main.{table}
             WHERE {condition} AND {live} AND (?1 IS NULL OR {user}=?1)"
        ))?;
        let mut rows = query.query([active.filter(|_| columns.contains("user_id"))])?;
        while let Some(row) = rows.next()? {
            if let Some(id) = row.get::<_, Option<i64>>(3)? {
                ensure!(
                    owner.is_none_or(|first| first == id),
                    "Select an account in SteelSeries Engine before importing"
                );
                owner = Some(id);
            }
            let name = row.get_ref(1)?.as_str().unwrap_or_default();
            let data = row
                .get_ref(2)?
                .as_bytes()
                .ok()
                .and_then(|b| std::str::from_utf8(b).ok());
            match data {
                Some(raw) if raw.len() <= super::MAX_RECORD => {
                    let id = row.get_ref(0)?.as_str().ok();
                    library.add(kind, id, name, &Value::String(raw.to_owned()), warnings)?;
                }
                _ => library.record(
                    name,
                    Err(anyhow::anyhow!("Invalid or oversized record")),
                    warnings,
                )?,
            }
        }
    }

    let bindings = columns(db, "bindings")?;
    if !library.ids.is_empty() && has(&bindings, &["macro_id", "playback_options_data"]) {
        let command = if bindings.contains("sse_command_id") {
            "CAST(sse_command_id AS TEXT)"
        } else {
            "NULL"
        };
        let trigger = if bindings.contains("trigger_data") {
            "trigger_data"
        } else {
            "NULL"
        };
        let live = if bindings.contains("is_deleted") {
            "is_deleted=0"
        } else {
            "1"
        };
        let mut query = db.prepare(&format!(
            "SELECT CAST(macro_id AS TEXT), {command}, playback_options_data, {trigger}
             FROM main.bindings WHERE {live} LIMIT 65537"
        ))?;
        let mut rows = query.query([])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > 65_536 {
                warnings
                    .push("Too many SteelSeries bindings to check all playback options.".into());
                break;
            }
            let field = |i: usize| -> Result<Value> {
                Ok(row
                    .get_ref(i)?
                    .as_str()
                    .ok()
                    .filter(|raw| raw.len() <= 4096)
                    .map_or(Value::Null, |s| Value::String(s.to_owned())))
            };
            library.binding(
                row.get_ref(0)?.as_str().ok(),
                row.get_ref(1)?.as_str().ok(),
                &field(2)?,
                &field(3)?,
                warnings,
            );
        }
    }
    Ok(true)
}

fn number(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .or_else(|| value.as_str()?.parse().ok())
}

fn playback(options: &Value, trigger: &Value) -> Option<String> {
    let data = decode::<Value>(options).unwrap_or_default();
    let trigger = decode::<Value>(trigger).unwrap_or_default();
    let release = matches!(number(&trigger["type"]), Some(0 | 2 | 13))
        && number(&trigger["direction"]) == Some(0);
    let mode = number(&data["type"]);
    let mut action = match mode {
        Some(0) if release => "play once".to_owned(),
        Some(0) => return None,
        Some(1) => number(&data["num_repeat"])
            .map_or_else(|| "repeat".to_owned(), |n| format!("repeat {n} times")),
        Some(2) => "repeat while pressed".into(),
        Some(3) => "toggle repeat".into(),
        Some(4) => "toggle hold".into(),
        _ => "unknown playback mode".into(),
    };
    if matches!(mode, Some(1..=3))
        && let Some(ms) = number(&data["repeat_delay"])
    {
        action.push_str(&format!(" with a {ms} ms interval"));
    }
    if release {
        action.push_str(" on release");
    }
    Some(action)
}

impl Library {
    pub(super) fn binding(
        &mut self,
        key: Option<&str>,
        text: Option<&str>,
        options: &Value,
        trigger: &Value,
        warnings: &mut Vec<String>,
    ) {
        for (kind, id) in [(Kind::Keys, key), (Kind::Text, text)] {
            let Some(id) = id.filter(|s| !matches!(*s, "" | "0") && s.len() <= 128) else {
                continue;
            };
            let Some(&index) = self.ids.get(&(kind, id.to_owned())) else {
                continue;
            };
            if let Some(mode) = playback(options, trigger)
                && self.options.insert((index, mode.clone()))
            {
                let name = &self.drafts[index].name;
                warnings.push(format!("SteelSeries macro “{name}” · {mode} is a separate binding option. Imported the original timeline."));
            }
        }
    }
}
