//! Pre-Swarm files are INI sections with numbered, hex-encoded records.
//! Layouts follow libgaminggear's ROCCAT, Valo, Arvo and Kone converters.
//! A section called “Main” alone is too common to identify this format.
use super::{Batch, MAX_MACROS, Sequence, sequence};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

pub(super) fn decode(bytes: &[u8], warnings: &mut Vec<String>) -> Result<Option<Vec<Sequence>>> {
    // Group names can use the local Windows code page. They are only
    // lookup keys, so compare bytes without guessing their encoding.
    let lines = || bytes.split(|&b| b == b'\n').map(<[u8]>::trim_ascii);
    let Some(section) = lines().find(|s| matches!(*s, b"[SetMacro]" | b"[Main]")) else {
        return Ok(None);
    };
    let mut groups = BTreeSet::new();
    let mut current: &[u8] = b"";
    for line in lines() {
        if line.starts_with(b"[") {
            current = line;
        } else if current == section
            && let Some(value) = numeric(line)
        {
            ensure!(groups.len() < MAX_MACROS, "Too many ROCCAT groups");
            groups.insert(value);
        }
    }
    let mut recognized = false;
    let mut count = 0;
    let mut malformed = 0;
    let mut active = false;
    let mut batch = Batch::default();
    for line in lines() {
        if line.starts_with(b"[") {
            active = line
                .strip_prefix(b"[")
                .and_then(|s| s.strip_suffix(b"]"))
                .is_some_and(|name| groups.contains(name));
        } else if active && let Some(value) = numeric(line) {
            let (count_at, press, loop_field) = match (section, value.len()) {
                (b"[SetMacro]", 4122) => (56, 1, true),
                (b"[SetMacro]", 4114) => (52, 1, false),
                (b"[Main]", 4218) => (56, 0, false),
                (b"[Main]", 4210) => (52, 0, false),
                _ => {
                    malformed += 1;
                    continue;
                }
            };
            recognized = true;
            count += 1;
            ensure!(count <= MAX_MACROS, "Too many ROCCAT macros");
            batch.record(slot(value, count_at, press, loop_field), warnings)?;
        }
    }
    if recognized && malformed > 0 {
        warnings.push(format!(
            "Skipped {malformed} truncated or unsupported ROCCAT records."
        ));
    }
    Ok(recognized.then_some(batch.sequences))
}

fn numeric(line: &[u8]) -> Option<&[u8]> {
    let split = line.iter().position(|&b| b == b'=')?;
    let key = line[..split].trim_ascii();
    (!key.is_empty() && key.iter().all(u8::is_ascii_digit)).then(|| line[split + 1..].trim_ascii())
}

fn slot(hex: &[u8], count_at: usize, press: u8, loop_field: bool) -> Result<(Sequence, u16)> {
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.chunks_exact(2) {
        let digit = |x: u8| {
            char::from(x)
                .to_digit(16)
                .context("invalid hexadecimal data")
        };
        bytes.push(((digit(pair[0])? << 4) | digit(pair[1])?) as u8);
    }
    let check = bytes.pop().context("missing checksum")?;
    ensure!(
        bytes.iter().copied().fold(0u8, u8::wrapping_add) == check,
        "invalid record checksum"
    );
    let count = u32::from_le_bytes(bytes[count_at..count_at + 4].try_into()?) as usize;
    let passes = if loop_field {
        u32::from_le_bytes(bytes[52..56].try_into()?)
    } else {
        1
    };
    sequence(
        &bytes[..52],
        0,
        passes,
        &bytes[count_at + 4..],
        count,
        4,
        press,
    )
}
