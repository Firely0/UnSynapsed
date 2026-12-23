//! ROCCAT Swarm and Turtle Beach Swarm II exports use the same QDataStream
//! envelope as the installed library. Group lengths are big endian. The
//! fixed-size macro records inside each group are little endian.
mod legacy;
#[cfg(test)]
mod tests;

use crate::{
    bindings::{Sequence, Step, key_name},
    synapse::mouse,
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;

const MAGIC: &[u8] = b"ROCCAT01";
const OLD_SLOT: usize = 35 + 480 * 4;
const SLOT: usize = 87 + 2048 * 8;
const MAX_MACROS: usize = 4096;

pub(super) fn parse(
    name: &str,
    bytes: &[u8],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    if let Some(payload) = bytes.strip_prefix(MAGIC) {
        return database(payload, None, warnings).map(Some);
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or_default();
    if ext.eq_ignore_ascii_case("dat") && legacy_swarm(bytes) {
        return database(bytes, None, warnings).map(Some);
    }
    if ext.eq_ignore_ascii_case("dat") || ext.eq_ignore_ascii_case("ini") {
        return legacy::decode(bytes, warnings);
    }
    Ok(None)
}

// An explicitly exported group may intentionally contain stock shortcuts.
// Only suppress unchanged presets when reading an installed library.
pub(super) fn parse_library(
    bytes: &[u8],
    groups: Option<&[u8]>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Sequence>> {
    let payload = bytes
        .strip_prefix(MAGIC)
        .context("Invalid Swarm macro database")?;
    let custom = match groups {
        Some(index) if !index.is_empty() => {
            match custom_groups(index) {
                Ok(list) => list,
                Err(_) => {
                    warnings.push("Could not read the Swarm group index. Only known preset groups were excluded.".into());
                    BTreeSet::new()
                }
            }
        }
        _ => BTreeSet::new(),
    };
    database(payload, Some(custom), warnings)
}

// Older Swarm exports start with the group count. Require an actual
// packed macro, not merely a plausible integer at the start of a DAT.
fn legacy_swarm(bytes: &[u8]) -> bool {
    let mut stream = Stream(bytes);
    let Ok(groups @ 1..=MAX_MACROS) = stream.u32() else {
        return false;
    };
    for _ in 0..groups {
        if stream.name().is_err() {
            return false;
        }
        match stream.u32() {
            Ok(0) => continue,
            Ok(1..=MAX_MACROS) => return stream.u32().is_ok_and(|len| len == OLD_SLOT),
            _ => return false,
        }
    }
    false
}

struct Stream<'a>(&'a [u8]);

impl<'a> Stream<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (head, tail) = self
            .0
            .split_at_checked(len)
            .context("Truncated Swarm data")?;
        self.0 = tail;
        Ok(head)
    }

    fn u32(&mut self) -> Result<usize> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into()?) as usize)
    }

    fn name(&mut self) -> Result<String> {
        let len = self.u32()?;
        ensure!(
            (2..=4096).contains(&len) && len.is_multiple_of(2),
            "Invalid Swarm macro group name"
        );
        let units = self
            .take(len)?
            .chunks_exact(2)
            .map(|v| u16::from_be_bytes([v[0], v[1]]));
        let value = char::decode_utf16(units).collect::<Result<String, _>>()?;
        ensure!(!value.contains('\0'), "Invalid Swarm group name");
        Ok(value)
    }
}

// custom_macro_list.dat is only a list of user-created group names.
fn custom_groups(index: &[u8]) -> Result<BTreeSet<String>> {
    let mut stream = Stream(index);
    let count = stream.u32()?;
    ensure!(count <= MAX_MACROS, "Too many Swarm macro groups");
    (0..count).map(|_| stream.name()).collect()
}

fn database(
    payload: &[u8],
    installed: Option<BTreeSet<String>>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Sequence>> {
    let mut stream = Stream(payload);
    let groups = stream.u32()?;
    ensure!(groups <= MAX_MACROS, "Too many Swarm macro groups");
    let mut batch = Batch::default();
    let mut total = 0;
    for _ in 0..groups {
        let start = stream.0;
        let group = stream.name()?;
        let count = stream.u32()?;
        ensure!(count <= MAX_MACROS - total, "Too many Swarm macros");
        total += count;
        let mut slots = Vec::with_capacity(count);
        for _ in 0..count {
            let len = stream.u32()?;
            ensure!(
                matches!(len, SLOT | OLD_SLOT),
                "Unsupported Swarm macro size {len}"
            );
            slots.push(stream.take(len)?);
        }
        if let Some(custom) = &installed
            && !custom.contains(&group)
            && preset(&start[..start.len() - stream.0.len()])
        {
            continue;
        }
        for slot in slots {
            batch.record(decode_slot(slot), warnings)?;
        }
    }
    // Swarm can leave stale bytes after a shorter rewrite. Import only
    // declared records, never scan for slot markers inside discarded data.
    Ok(batch.sequences)
}

// Swarm 1.9478 ships 41 default groups, Swarm II 1.0.0.48 ships the
// same 41 plus two. CRC32C covers the whole serialized group including
// its name and every record. Renaming or editing one keeps it visible.
fn preset(group: &[u8]) -> bool {
    const STOCK: &[u32] = &[
        0x03d6e387, 0x049cccc2, 0x09086ff2, 0x09930808, 0x120f426c, 0x199c510d, 0x21dbfd03,
        0x295da8cc, 0x423eaf17, 0x4429ffd3, 0x44c4e559, 0x46e5a2da, 0x484e6105, 0x4b1ae4c5,
        0x4f354a45, 0x591f4b6d, 0x63f90632, 0x6466a92a, 0x6cc40c84, 0x6de79139, 0x768b2801,
        0x77116c54, 0x7ea1be26, 0x86547486, 0x891eb63a, 0x8a7ec2eb, 0x92f8e9ca, 0xa27b28eb,
        0xa84dd992, 0xa8a35b4f, 0xc45acb2d, 0xc88c8bde, 0xc8df417e, 0xd4b4de83, 0xd8a3e1e9,
        0xd8abc67a, 0xdc982e0c, 0xdd774ac4, 0xdf8d8bf2, 0xe09c16b0, 0xe7b95441, 0xeb606677,
        0xf5d1040f,
    ];
    STOCK.binary_search(&crc32c::crc32c(group)).is_ok()
}

#[derive(Default)]
struct Batch {
    rows: usize,
    sequences: Vec<Sequence>,
}

impl Batch {
    fn record(
        &mut self,
        result: Result<(Sequence, u16)>,
        warnings: &mut Vec<String>,
    ) -> Result<()> {
        match result {
            Ok((sequence, mode)) => {
                ensure!(self.sequences.len() < MAX_MACROS, "Too many ROCCAT macros");
                self.rows += sequence.steps.len();
                ensure!(self.rows <= 500_000, "Too many ROCCAT macro rows");
                if mode != 0 {
                    let option = if mode == 1 {
                        "Play while assigned key is pressed"
                    } else {
                        "Toggle continuous playback"
                    };
                    warnings.push(format!(
                        "ROCCAT macro “{}” · Choose “{option}” when assigning it to match Swarm.",
                        sequence.name
                    ));
                }
                self.sequences.push(sequence);
            }
            Err(reason) => warnings.push(format!("Skipped ROCCAT macro · {reason:#}")),
        }
        Ok(())
    }
}

fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn decode_slot(slot: &[u8]) -> Result<(Sequence, u16)> {
    match slot.len() {
        SLOT => {
            ensure!(slot[0] == 1, "unknown Swarm record version {}", slot[0]);
            let mode = word(slot, 1);
            let passes = u32::from(word(slot, 3));
            let count = word(slot, 85) as usize;
            sequence(&slot[5..85], mode, passes, &slot[87..], count, 8, 1)
        }
        OLD_SLOT => {
            // Swarm's legacy importer splits the top four count bits
            // into the trigger mode, and promotes a zero loop count to 1.
            let packed = word(slot, 33);
            sequence(
                &slot[1..33],
                packed >> 12,
                u32::from(slot[0]),
                &slot[35..],
                (packed & 0xfff) as usize,
                4,
                1,
            )
        }
        _ => bail!("unknown Swarm record length"),
    }
}

fn sequence(
    raw: &[u8],
    mode: u16,
    passes: u32,
    events: &[u8],
    count: usize,
    stride: usize,
    press: u8,
) -> Result<(Sequence, u16)> {
    // A renamed macro can have leftover bytes beyond the first NUL.
    let name = raw.split(|&b| b == 0).next().unwrap_or_default();
    let name = std::str::from_utf8(name)
        .map(str::to_owned)
        .unwrap_or_else(|_| name.iter().copied().map(char::from).collect());
    ensure!(!name.trim().is_empty() && name.len() <= 99, "invalid name");
    let steps = decode_events(mode, passes, events, count, stride, press)
        .with_context(|| format!("“{name}”"))?;
    let sequence = Sequence { name, steps };
    sequence.validate_structure()?;
    Ok((sequence, mode))
}

fn decode_events(
    mode: u16,
    passes: u32,
    events: &[u8],
    count: usize,
    stride: usize,
    press: u8,
) -> Result<Vec<Step>> {
    ensure!(mode <= 2, "unknown playback trigger {mode}");
    ensure!(passes <= Sequence::MAX_REPEATS, "invalid loop count");
    ensure!(
        count > 0 && count <= events.len() / stride,
        "invalid event count"
    );
    let mut rows = Vec::with_capacity(count * 2 + 2);
    if passes > 1 {
        rows.push(Step::LoopStart(passes));
    }
    let mut keys = BTreeSet::new();
    let mut buttons = 0;
    for event in events.chunks_exact(stride).take(count) {
        let id = event[0];
        let down = match event[1].checked_sub(press) {
            Some(0) => true,
            Some(1) => false,
            _ => bail!("unknown key direction"),
        };
        let row = if (0xf0..=0xf4).contains(&id) {
            mouse(&mut buttons, id - 0xf0, down)?
        } else {
            ensure!(key_name(id) != "?", "unsupported key {id:02X}");
            if down {
                ensure!(keys.insert(id), "duplicate key press");
                Step::Down(id)
            } else {
                ensure!(keys.remove(&id), "missing key press");
                Step::Up(id)
            }
        };
        rows.push(row);
        let delay = if stride == 8 {
            ensure!(word(event, 2) == 0, "unsupported event flags");
            u32::from_le_bytes(event[4..8].try_into()?)
        } else {
            u32::from(word(event, 2))
        };
        if delay > 0 {
            rows.push(Step::Delay(delay));
        }
    }
    ensure!(
        buttons == 0 && keys.is_empty(),
        "unreleased mouse button or key"
    );
    if passes > 1 {
        rows.push(Step::LoopEnd);
    }
    Ok(rows)
}
