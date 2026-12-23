//! Read vendor macro libraries as data. Recognize the content first. A
//! filename alone never makes an unrelated settings file a macro source.
mod corsair;
mod database;
mod glorious;
mod logitech;
mod roccat;
mod steelseries;

use super::{Sequence, store};
use anyhow::{Context, Result, ensure};
use std::{fs, io::Read, path::Path};

pub(super) fn regular(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|info| info.is_file() && !link(&info))
}

pub(super) fn link(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    info.is_symlink()
}

fn read_bounded(path: &Path, limit: usize, budget: &mut usize) -> Result<Vec<u8>> {
    ensure!(regular(path), "Expected a regular local macro file");
    let file = fs::File::open(path)?;
    let limit = limit.min(*budget);
    let len = file.metadata()?.len();
    ensure!(len <= limit as u64, "Macro file or selection is too large");
    let mut data = Vec::with_capacity(len as usize);
    file.take(limit as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == len, "Macro file changed while reading");
    *budget -= data.len();
    Ok(data)
}

pub(super) fn read(path: &Path, budget: &mut usize) -> Result<Vec<u8>> {
    let large = path.extension().is_some_and(|ext| {
        ["db", "sqlite", "sqlite3"]
            .iter()
            .any(|s| ext.eq_ignore_ascii_case(s))
    }) || path
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("settings.json"));
    let data = read_bounded(
        path,
        if large {
            store::LIMIT
        } else {
            32 * 1024 * 1024
        },
        budget,
    )?;
    if data.starts_with(database::MAGIC) {
        return database::snapshot(path, data, budget);
    }
    text_bytes(data)
}

pub(super) fn text_bytes(mut data: Vec<u8>) -> Result<Vec<u8>> {
    match data.as_slice() {
        [0xef, 0xbb, 0xbf, ..] => {
            data.drain(..3);
        }
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => {
            let decode = if data[0] == 0xff {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            };
            ensure!(data.len().is_multiple_of(2), "Truncated UTF-16 macro file");
            let text = char::decode_utf16(
                data[2..]
                    .chunks_exact(2)
                    .map(|pair| decode([pair[0], pair[1]])),
            )
            .collect::<Result<String, _>>()
            .context("Invalid UTF-16 macro file")?;
            return Ok(text.into_bytes());
        }
        _ => {}
    }
    Ok(data)
}

// A SteelSeries database and G HUB's settings database can have the same
// filename. Probe the schema on one immutable snapshot, once per file.
fn parse_database(bytes: &[u8], warnings: &mut Vec<String>) -> Result<Option<Vec<Sequence>>> {
    let db = database::sqlite(bytes)?;
    if let Some(macros) = logitech::read_database(&db, warnings)? {
        return Ok(Some(macros));
    }
    steelseries::read_database(&db, warnings)
}

pub(super) fn parse(
    path: &Path,
    bytes: &[u8],
    warnings: &mut Vec<String>,
    budget: &mut usize,
) -> Result<Option<Vec<Sequence>>> {
    if bytes.starts_with(database::MAGIC) {
        return parse_database(bytes, warnings)?
            .context("No supported macro library in this database")
            .map(Some);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.eq_ignore_ascii_case("macro_list.dat") && bytes.starts_with(b"ROCCAT01") {
        let groups = path.with_file_name("custom_macro_list.dat");
        let index = groups
            .try_exists()?
            .then(|| read_bounded(&groups, 1024 * 1024, budget))
            .transpose()?;
        return roccat::parse_library(bytes, index.as_deref(), warnings).map(Some);
    }
    for decode in [
        roccat::parse,
        glorious::parse,
        logitech::parse,
        steelseries::parse,
        corsair::parse,
    ] {
        if let Some(macros) = decode(&name, bytes, warnings)? {
            return Ok(Some(macros));
        }
    }
    Ok(None)
}
