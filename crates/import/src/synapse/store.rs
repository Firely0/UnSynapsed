//! Read-only LevelDB snapshot for the Synapse app's IndexedDB origin.
//! Never open the live DB for recovery, acquire LOCK or follow a path from a record.
//! Read just the live SSTs named by CURRENT/MANIFEST, then replay current WAL batches.
use super::value;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};

mod external;
#[cfg(test)]
mod import_tests;

pub(super) const LIMIT: usize = 128 * 1024 * 1024;
type Rows = BTreeMap<Vec<u8>, (u64, Vec<u8>)>;

pub(super) fn take<'a>(src: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (a, b) = src.split_at_checked(n).context("Truncated Razer record")?;
    *src = b;
    Ok(a)
}
pub(super) fn byte(s: &mut &[u8]) -> Result<u8> {
    Ok(take(s, 1)?[0])
}
fn word(s: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(s, 4)?.try_into()?))
}
fn wide(s: &mut &[u8]) -> Result<u64> {
    Ok(u64::from_le_bytes(take(s, 8)?.try_into()?))
}
pub(super) fn int(s: &mut &[u8]) -> Result<usize> {
    let mut n = 0u64;
    for i in 0..10 {
        let b = byte(s)?;
        ensure!(i < 9 || b < 2, "Invalid variable integer");
        n |= u64::from(b & 127) << (i * 7);
        if b < 128 {
            return Ok(n.try_into()?);
        }
    }
    bail!("Bad integer")
}
pub(super) fn field<'a>(s: &mut &'a [u8]) -> Result<&'a [u8]> {
    let n = int(s)?;
    take(s, n)
}

fn checksum(data: &[u8], expected: u32) -> Result<()> {
    ensure!(
        crc32c::crc32c(data)
            .rotate_right(15)
            .wrapping_add(0xa282ead8)
            == expected,
        "Database checksum failed. Close the Razer software and retry"
    );
    Ok(())
}

fn records(b: &[u8], mut read: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut pending = None;
    for mut block in b.chunks(32768) {
        while block.len() >= 7 {
            let crc = word(&mut block)?;
            let len = u16::from_le_bytes(take(&mut block, 2)?.try_into()?) as usize;
            let fragment = take(&mut block, len + 1)?;
            if fragment[0] == 0 && crc == 0 && len == 0 {
                break;
            }
            checksum(fragment, crc)?;
            let data = &fragment[1..];
            match fragment[0] {
                1 if pending.is_none() => read(data)?,
                2 if pending.is_none() => pending = Some(data.to_vec()),
                3 | 4 => {
                    pending
                        .as_mut()
                        .context("Incomplete log record")?
                        .extend_from_slice(data);
                    if fragment[0] == 4 {
                        read(&pending.take().context("Missing log fragment")?)?;
                    }
                }
                _ => bail!("Unexpected database log fragment"),
            }
        }
        ensure!(
            block.iter().all(|b| *b == 0),
            "Partial database write, retry after closing the Razer software"
        );
    }
    ensure!(pending.is_none(), "Unfinished Razer record");
    Ok(())
}

#[derive(Default)]
struct Manifest {
    tables: BTreeSet<usize>,
    log: usize,
    prev: usize,
}
fn manifest(data: &[u8]) -> Result<Manifest> {
    let mut files = Manifest::default();
    records(data, |mut item| {
        while !item.is_empty() {
            match int(&mut item)? {
                1 => ensure!(field(&mut item)? == b"idb_cmp1", "Not a Chromium IndexedDB"),
                2 => files.log = int(&mut item)?,
                3 | 4 => {
                    int(&mut item)?;
                }
                5 => {
                    int(&mut item)?;
                    field(&mut item)?;
                }
                6 => {
                    int(&mut item)?;
                    files.tables.remove(&int(&mut item)?);
                }
                7 => {
                    int(&mut item)?;
                    files.tables.insert(int(&mut item)?);
                    int(&mut item)?;
                    field(&mut item)?;
                    field(&mut item)?;
                }
                9 => files.prev = int(&mut item)?,
                _ => bail!("Unsupported Razer database version"),
            }
        }
        Ok(())
    })?;
    Ok(files)
}

fn block(
    file: &[u8],
    mut handle: &[u8],
    budget: &mut usize,
    mut row: impl FnMut(&[u8], &[u8]) -> Result<()>,
) -> Result<()> {
    let offset = int(&mut handle)?;
    let n = int(&mut handle)?;
    let mut bytes = file.get(offset..).context("Invalid table offset")?;
    ensure!(n <= LIMIT, "Oversized database block");
    let payload = take(&mut bytes, n + 1)?;
    checksum(payload, word(&mut bytes)?)?;
    let buf;
    let mut src = match payload[n] {
        0 => &payload[..n],
        1 => {
            let size = snap::raw::decompress_len(&payload[..n])?;
            ensure!(size <= *budget, "Large compressed block");
            buf = snap::raw::Decoder::new().decompress_vec(&payload[..n])?;
            &buf[..]
        }
        _ => bail!("Unsupported table compression"),
    };
    let end = src.len().checked_sub(4).context("Missing table restarts")?;
    let count = word(&mut &src[end..])? as usize;
    ensure!(count <= end / 4, "Invalid table restarts");
    src = &src[..end - 4 * count];
    let mut key = Vec::new();
    while !src.is_empty() {
        let prefix = int(&mut src)?;
        let suffix = int(&mut src)?;
        let len = int(&mut src)?;
        ensure!(prefix <= key.len(), "Invalid compressed key");
        key.truncate(prefix);
        key.extend_from_slice(take(&mut src, suffix)?);
        let data = take(&mut src, len)?;
        *budget = budget
            .checked_sub(key.len() + len)
            .context("Razer records exceed the import limit")?;
        row(&key, data)?;
    }
    Ok(())
}

fn update(rows: &mut Rows, key: &[u8], sequence: u64, kind: u8, v: &[u8]) -> Result<()> {
    ensure!(kind <= 1, "Unknown record type");
    // Keep metadata, object rows and their external object references.
    if !matches!(prefix(key), Some((_, _, 0 | 1 | 3, _))) {
        return Ok(());
    }
    if rows.get(key).is_none_or(|old| sequence > old.0) {
        rows.insert(
            key.to_vec(),
            (sequence, if kind == 1 { v.to_vec() } else { vec![] }),
        );
    }
    Ok(())
}

fn table(file: &[u8], rows: &mut Rows, budget: &mut usize) -> Result<()> {
    let start = file.len().checked_sub(48).context("Missing table footer")?;
    ensure!(
        file.ends_with(&0xdb4775248b80fb57u64.to_le_bytes()),
        "Invalid table footer"
    );
    let mut footer = &file[start..];
    int(&mut footer)?;
    int(&mut footer)?;
    let mut handles = vec![];
    block(file, footer, budget, |_, item| {
        handles.push(item.to_vec());
        Ok(())
    })?;
    for handle in handles {
        block(file, &handle, budget, |k, v| {
            let split = k.len().checked_sub(8).context("Missing table key")?;
            let seq = wide(&mut &k[split..])?;
            update(rows, &k[..split], seq >> 8, seq as u8, v)
        })?;
    }
    Ok(())
}

fn wal(file: &[u8], rows: &mut Rows) -> Result<()> {
    records(file, |mut batch| {
        let seq = wide(&mut batch)?;
        let count = word(&mut batch)?;
        for i in 0..count {
            let op = byte(&mut batch)?;
            let key = field(&mut batch)?;
            let val = if op == 1 { field(&mut batch)? } else { &[] };
            update(
                rows,
                key,
                seq.checked_add(i as u64).context("Invalid sequence")?,
                op,
                val,
            )?;
        }
        ensure!(batch.is_empty(), "Bad log count");
        Ok(())
    })
}

fn prefix(k: &[u8]) -> Option<(u64, u64, u64, &[u8])> {
    let (&first, mut rest) = k.split_first()?;
    let mut next = |n: u8| {
        let mut out = [0; 8];
        out[..n as usize].copy_from_slice(take(&mut rest, n as usize).ok()?);
        Some(u64::from_le_bytes(out))
    };
    Some((
        next(1 + (first >> 5))?,
        next(1 + ((first >> 2) & 7))?,
        next(1 + (first & 3))?,
        rest,
    ))
}

// Check the file set before and after reading. Chromium may be writing to the
// active log or replacing tables during compaction.
fn inventory(dir: &Path) -> Result<BTreeMap<String, (u64, std::time::SystemTime)>> {
    ensure!(super::sources::directory(dir), "Unexpected database link");
    let mut list = BTreeMap::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().into_string().unwrap_or_default();
        if name == "CURRENT"
            || name.starts_with("MANIFEST-")
            || [".ldb", ".log", ".sst"]
                .iter()
                .any(|ext| name.ends_with(ext))
        {
            let info = fs::symlink_metadata(entry.path())?;
            ensure!(
                info.is_file() && !super::vendors::link(&info),
                "Unexpected database link"
            );
            list.insert(name, (info.len(), info.modified()?));
        }
    }
    Ok(list)
}
#[derive(Debug)]
struct SnapshotChanged;

impl std::fmt::Display for SnapshotChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Source database changed during import. Close the Razer software and retry")
    }
}
impl std::error::Error for SnapshotChanged {}

pub(super) struct Reader<'a> {
    dir: &'a Path,
    rows: Rows,
    blobs: external::Blobs,
    budget: usize,
    changed: bool,
}

impl Reader<'_> {
    pub(super) fn read(&mut self, store: &str, warnings: &mut Vec<String>) -> Result<Vec<Value>> {
        let mut notes = Vec::new();
        let rows = documents(
            self.dir,
            &self.rows,
            store,
            &mut self.blobs,
            &mut self.budget,
            &mut notes,
        );
        // A caller can treat an unavailable folder or macro as an optional
        // omission, but must still retry all stores if the source changed.
        self.changed |= rows.as_ref().is_err_and(|e| e.is::<SnapshotChanged>());
        let rows = rows?;
        if rows.is_empty() && !notes.is_empty() {
            bail!("Could not read any matching records. {}", notes.join("\n"));
        }
        warnings.extend(notes);
        Ok(rows)
    }
}

/// Every preview uses one manifest, one WAL replay and one combined size
/// limit. Keep effects outside this closure: a retry discards the whole read.
pub(super) fn capture<T>(
    dir: &Path,
    mut inspect: impl FnMut(&mut Reader<'_>) -> Result<T>,
) -> Result<T> {
    retry_snapshot(|| snapshot(dir, &mut inspect))
}
fn retry_snapshot<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    // A running Synapse can append to its WAL while we take a snapshot.
    // Retry complete reads only. Never combine records from two snapshots.
    for attempt in 0..3 {
        match read() {
            Err(e) if attempt < 2 && e.is::<SnapshotChanged>() => {
                std::thread::sleep(std::time::Duration::from_millis(70))
            }
            result => return result,
        }
    }
    unreachable!()
}
fn snapshot<T>(dir: &Path, inspect: impl FnOnce(&mut Reader<'_>) -> Result<T>) -> Result<T> {
    let list = inventory(dir).context("Could not open the Synapse 4 database folder")?;
    let mut remaining = LIMIT;
    let mut load = |name: &str| -> Result<Vec<u8>> {
        let len = usize::try_from(list.get(name).context("Database changed or incomplete")?.0)?;
        remaining = remaining
            .checked_sub(len)
            .context("Razer database exceeds 128 MiB")?;
        let path = dir.join(name);
        ensure!(super::vendors::regular(&path), SnapshotChanged);
        let mut data = Vec::with_capacity(len.min(1 << 20));
        fs::File::open(path)?
            .take(len as u64 + 1)
            .read_to_end(&mut data)?;
        ensure!(data.len() == len, SnapshotChanged);
        Ok(data)
    };
    let current = load("CURRENT")?;
    let name = std::str::from_utf8(&current)?.trim();
    ensure!(
        name.strip_prefix("MANIFEST-")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        "Bad manifest name"
    );
    let files = manifest(&load(name)?)?;
    let mut rows = Rows::new();
    let mut budget = LIMIT * 3;
    for n in files.tables {
        let mut name = format!("{n:06}.ldb");
        if !list.contains_key(&name) {
            name = format!("{n:06}.sst")
        }
        table(&load(&name)?, &mut rows, &mut budget)?;
    }
    for name in list.keys() {
        if let Some(n) = name
            .strip_suffix(".log")
            .and_then(|s| s.parse::<usize>().ok())
            && (n >= files.log || n == files.prev)
        {
            wal(&load(name)?, &mut rows)?;
        }
    }
    ensure!(list == inventory(dir)?, SnapshotChanged);
    let mut reader = Reader {
        dir,
        rows,
        blobs: external::Blobs::new(remaining),
        budget,
        changed: false,
    };
    let result = inspect(&mut reader);
    // The browser may have replaced a blob reference while we read its file.
    ensure!(
        !reader.changed && reader.blobs.unchanged() && list == inventory(dir)?,
        SnapshotChanged
    );
    result
}

// IndexedDB string keys contain a type tag and a count of UTF-16 code units.
// Only use a verified absolute path to rule out a node before unpacking.
fn node_path(mut key: &[u8]) -> Option<&[u8]> {
    if byte(&mut key).ok()? != 1 {
        return None;
    }
    let len = int(&mut key).ok()?.checked_mul(2)?;
    (len == key.len() && key.starts_with(b"\0/")).then_some(key)
}

// Synapse uses remoteStorage.getLatest(node, true). A directory is a
// complete index, never a patch. For a file, an explicit local deletion
// wins even without a content type. A partial local record must not
// hide a usable synced copy. Older stores can omit both content types.
fn effective(mut doc: Value) -> Value {
    let local = &doc["local"];
    let has_text = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty());
    if doc["path"].as_str().is_some_and(|s| s.ends_with('/')) {
        if local["itemsMap"].is_object() {
            doc["common"] = doc["local"].take();
        }
    } else if local["body"] == false
        || (has_text(&local["body"]) && has_text(&local["contentType"]))
    {
        doc["common"] = doc["local"].take();
    } else if !has_text(&doc["common"]["body"]) {
        if has_text(&doc["body"]) && has_text(&doc["contentType"]) {
            // Legacy flat nodes predate the split between synced and local.
            let body = doc["body"].take();
            doc["common"] = serde_json::json!({"body": body});
        } else if has_text(&local["body"]) && local.get("contentType").is_none() {
            doc["common"] = doc["local"].take();
        }
    }
    doc
}

fn documents(
    dir: &Path,
    rows: &Rows,
    category: &str,
    blobs: &mut external::Blobs,
    budget: &mut usize,
    notes: &mut Vec<String>,
) -> Result<Vec<Value>> {
    let (name, label, filter) = match category {
        "nodes" => ("nodes", "device profile", "/devices/"),
        "editorProfiles" => ("nodes", "macro folder", "/macro/editorProfiles"),
        "macros" => ("macros", "macro", ""),
        _ => bail!("Unknown Synapse store"),
    };
    let store_name: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut stores = BTreeSet::new();
    for (k, (_, v)) in rows {
        if let Some((db, 0, 0, [50, tail @ ..])) = prefix(k)
            && v == &store_name
        {
            let mut key = tail;
            let id = int(&mut key)?;
            if key == [0] {
                stores.insert((db, id as u64));
            }
        }
    }
    ensure!(!stores.is_empty(), "Razer data store missing");
    let mut result = vec![];
    // Synapse uses UTF-16BE path keys. For older opaque keys, look for
    // the path inside the unpacked value before parsing a shared node.
    let key_path = filter
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    let wide = filter
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let mut skipped = 0;
    for (k, (_, v)) in rows {
        let Some((db, store, 1, key)) = prefix(k) else {
            continue;
        };
        if !stores.contains(&(db, store)) || v.is_empty() {
            continue;
        }
        let path = node_path(key);
        if !filter.is_empty()
            && path.is_some_and(|p| !p.windows(key_path.len()).any(|w| w == key_path))
        {
            continue;
        }
        let data = value::unpack(v, budget, |size| {
            blobs.read(dir, rows, k, db, key.len(), size)
        });
        if !filter.is_empty()
            && path.is_none()
            && let Ok(bytes) = &data
            && ![filter.as_bytes(), wide.as_slice()]
                .iter()
                .any(|p| bytes.windows(p.len()).any(|w| w == *p))
        {
            continue;
        }
        match data.and_then(|bytes| value::decode_record(&bytes, budget)) {
            Ok(doc) if name == "nodes" => result.push(effective(doc)),
            Ok(doc) => result.push(doc),
            // Invalid individual records are reviewable. An exhausted
            // snapshot budget cannot safely identify what comes later.
            Err(e) if e.is::<SnapshotChanged>() || e.is::<super::json::TooLarge>() => {
                return Err(e);
            }
            Err(e) => {
                skipped += 1;
                if skipped <= 8 {
                    notes.push(format!(
                        "Skipped {label} record {} · {e:#}",
                        result.len() + skipped
                    ));
                }
            }
        }
    }
    if skipped > 8 {
        notes.push(format!(
            "Skipped {} more unreadable {label} records",
            skipped - 8
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_typed_snapshot_change_is_retried() {
        let mut attempts = 0;
        retry_snapshot(|| {
            attempts += 1;
            if attempts == 1 {
                return Err(SnapshotChanged).context("Reading local profiles");
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(attempts, 2);
        attempts = 0;
        assert!(
            retry_snapshot::<()>(|| {
                attempts += 1;
                bail!("Source database changed during import")
            })
            .is_err()
        );
        assert_eq!(attempts, 1);
    }
    #[test]
    fn unsynced_local_changes_replace_the_synced_copy() {
        use serde_json::json;
        // Shapes from a Synapse 4 database whose last sync predates a new profile.
        let index = effective(json!({
            "path": "/account/devices/167/profiles/",
            "common": {"itemsMap": {"old": true, "kept": true}},
            "local": {"itemsMap": {"kept": true, "new": true, "gone": false}},
        }));
        assert_eq!(
            index["common"]["itemsMap"],
            json!({"kept": true, "new": true, "gone": false})
        );
        let created = effective(json!({
            "path": "/account/devices/167/profiles/new",
            "common": {},
            "local": {"body": "{\"payload\":\"{}\"}"},
        }));
        assert_eq!(created["common"]["body"], "{\"payload\":\"{}\"}");
        let deleted = effective(json!({"common": {"body": "x"}, "local": {"body": false}}));
        assert_eq!(deleted["common"]["body"], false);
        let synced = json!({"common": {"body": "x"}});
        assert_eq!(effective(synced.clone()), synced);
    }
    #[test]
    fn incomplete_local_nodes_do_not_mask_valid_synced_or_legacy_copies() {
        use serde_json::json;
        for local in [
            json!({}),
            json!({"body":null}),
            json!({"body":"incomplete"}),
            json!({"body":"", "contentType":"application/json"}),
            json!({"itemsMap": {"stray": true}}),
        ] {
            let copy = effective(json!({"path":"/file", "local":local,
                "common":{"body":"synced","contentType":"application/json"}}));
            assert_eq!(copy["common"]["body"], "synced");
        }
        let legacy = effective(json!({"path":"/file", "local":{"timestamp":45},
            "body":"legacy","contentType":"application/json"}));
        assert_eq!(legacy["common"]["body"], "legacy");
        let mut dir = json!({"path":"/dir/", "common":{"itemsMap":{"id":true}},
            "local":{"timestamp":45}});
        assert_eq!(effective(dir.clone())["common"]["itemsMap"]["id"], true);
        dir["local"]["itemsMap"] = json!({});
        assert_eq!(effective(dir)["common"]["itemsMap"], json!({}));
    }

    #[test]
    fn deleted_and_superseded_records_stay_out() {
        let key = [0, 1, 1, 1, 99];
        let mut rows = Rows::new();
        update(&mut rows, &key, 10, 1, b"old").unwrap();
        update(&mut rows, &key, 12, 0, b"").unwrap();
        update(&mut rows, &key, 11, 1, b"stale").unwrap();
        assert!(rows[&key[..]].1.is_empty());
        assert!(records(&[0, 0, 0, 0, 2, 0, 1, 1], |_| Ok(())).is_err());
    }
}
