//! Mouse DPI tables use one-based active selection but different generations
//! number the individual records from either zero or one. Keep the device's IDs.
use super::{Control, Link, PRODUCTS, Value};
use anyhow::{Result, bail, ensure};

const LENGTH: u8 = 38;

// Exact connection IDs, including receiver aliases. The first two groups are
// in both read_dpi_stages and write_dpi_stages in the mouse driver. The last
// group uses the product middleware's variable-length Set Profile DPI Class
// Data report. The two-way editor also uses this variable report.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Fixed,
    Variable,
}

pub(super) fn middleware_table(pid: u16) -> bool {
    matches!(
        pid,
        0x64 | 0x67
            | 0x69
            | 0x6c
            | 0x72
            | 0x73
            | 0x75
            | 0x84
            | 0x85
            | 0x86
            | 0x88
            | 0x8d
            | 0x93
            | 0x98
            | 0xa22
    )
}

fn format(pid: u16, tx: u8) -> Option<Format> {
    match (tx, pid) {
        (0, id) if middleware_table(id) => Some(Format::Variable),
        (
            0xff,
            0x59
            | 0x5a
            | 0x60
            | 0x62
            | 0x65
            | 0x6f
            | 0x70
            | 0x78
            | 0x7a..=0x7d
            | 0x83
            | 0x8a
            | 0x8c
            | 0x91
            | 0x96
            | 0x99
            | 0xa1
            | 0xa3,
        ) => Some(Format::Fixed),
        (
            0x1f,
            0x77
            | 0x80
            | 0x8f
            | 0x90
            | 0x94
            | 0x9a
            | 0x9c
            | 0x9e
            | 0x9f
            | 0xa5..=0xa8
            | 0xaa
            | 0xab
            | 0xaf
            | 0xb0
            | 0xb2
            | 0xb4
            | 0xb6..=0xb9
            | 0xbe..=0xc5
            | 0xcb..=0xcd
            | 0xd3
            | 0xd4
            | 0xd6
            | 0xd7
            | 0xda
            | 0xdb
            | 0xde..=0xe0
            | 0xe5
            | 0xe6,
        ) => Some(Format::Fixed),
        (
            0x1f,
            0x68 | 0xc7 | 0xc8 | 0xd0 | 0xd1 | 0xdd | 0xe2 | 0xe3 | 0xea | 0xeb | 0xef | 0xf0
            | 0xb005 | 0xb007 | 0xb00a | 0xb00b,
        ) => Some(Format::Variable),
        _ => None,
    }
}

pub(super) fn can_resize(pid: u16) -> bool {
    PRODUCTS.get(&pid).is_some_and(|p| {
        p.controls
            .iter()
            .any(|c| matches!(c, Control::Stages { tx, .. } if format(pid,*tx).is_some()))
            && (super::two_way_dpi(p.pid)
                || crate::panels::for_tab(p.model, "Performance")
                    .iter()
                    .flat_map(|panel| &panel.fields)
                    .any(|field| field.label == "Sensitivity Stages" && field.kind == "toggle"))
    })
}

// Enforce the same model-specific limits for restored drafts and edits.
// Preserve unchanged rows when a firmware uses finer steps than the editor.
pub(super) fn check_pair(pid: u16, xy: [u16; 2]) -> Result<()> {
    let p = super::PRODUCTS
        .get(&pid)
        .ok_or_else(|| anyhow::anyhow!("Unknown DPI route"))?;
    if let Some(f) = crate::panels::sensitivity(p.model) {
        let step = f.input_step.map(i32::from).unwrap_or(f.step);
        ensure!(
            f.xy != Some(false) || xy[0] == xy[1],
            "Separate X/Y is unavailable on this mouse"
        );
        ensure!(
            step > 0
                && xy
                    .into_iter()
                    .map(i32::from)
                    .all(|n| (f.min..=f.max).contains(&n) && (n - f.min) % step == 0),
            "DPI outside this model's range or increment"
        );
    }
    Ok(())
}

// Fresh Lancehead TE slots repeat the stage DPI in the Z field until
// 04/06 rewrites it. Only accept an exact X/Y/Z match. The full table
// (including size, selector and IDs) still has to pass decode_slot.
fn mirrors_dpi(row: &[u8]) -> bool {
    row[1..3] == row[3..5] && row[5..7] == row[1..3]
}

fn normalize_mirrored_dpi(data: &mut [u8]) {
    let [_, _, count @ 1..=5, records @ ..] = data else {
        return;
    };
    for row in records.chunks_exact_mut(7).take(usize::from(*count)) {
        if mirrors_dpi(row) {
            row[5..7].copy_from_slice(&[0, 0]);
        }
    }
}

// Describe why a table might fail review without printing the DPI values,
// unknown fields or padding. Observe only the GET already made by the CLI.
pub(super) fn diagnostic(data: &[u8]) -> Option<String> {
    let &[_, _, count @ 1..=5, ref records @ ..] = data else {
        return None;
    };
    let rows = records.get(..7 * usize::from(count))?.chunks_exact(7);
    let first = records[0];
    let ids = if first <= 1
        && rows
            .clone()
            .enumerate()
            .all(|(i, row)| row[0] == first + i as u8)
    {
        "consecutive"
    } else {
        "irregular"
    };
    let mut z = "zero";
    for row in rows {
        if row[5..7] == [0, 0] {
            continue;
        }
        if !mirrors_dpi(row) {
            z = "unexpected";
            break;
        }
        z = "mirrors X/Y";
    }
    Some(format!("IDs {ids}, Z {z}"))
}

pub(super) fn fetch_slot(link: &mut Link, tx: u8, slot: u8) -> Result<Vec<u8>> {
    if format(link.pid, tx) != Some(Format::Variable) {
        let mut data = link.request(tx, 4, 0x86, LENGTH, &[slot])?;
        if tx == 0xff && link.direct_lancehead_te() && data.len() == usize::from(LENGTH) {
            normalize_mirrored_dpi(&mut data);
        }
        return Ok(data);
    }
    let mut data = link.request(tx, 4, 0x86, 80, &[slot])?;
    if data.len() == 80 {
        ensure!(
            data[LENGTH as usize..].iter().all(|n| *n == 0),
            "Unknown DPI table extension"
        );
        data.truncate(LENGTH as usize);
    }
    // Basilisk V4 Pro (product 226): loadProfilesFromDevice_DPI in
    // 7303.3730c5ce reads ID/X/Y, and addProfileDPI in 7846.ae8d7fab
    // sends zero for Z. Limit this to USB and the included receiver.
    if matches!(link.pid, 0xe2 | 0xe3) && link.io.paired_receiver().is_none() {
        normalize_mirrored_dpi(&mut data);
    }
    Ok(data)
}

#[cfg(test)]
fn decode(bytes: &[u8], max: u16) -> Result<Value> {
    decode_slot(bytes, max, 1)
}

pub(super) fn decode_slot(bytes: &[u8], max: u16, slot: u8) -> Result<Value> {
    let &[id, active, count, ref records @ ..] = bytes else {
        bail!("Missing DPI table header")
    };
    ensure!(id == slot && (1..=5).contains(&id), "Wrong DPI profile");
    ensure!(
        (1..=5).contains(&count) && (1..=count).contains(&active),
        "Unexpected DPI stage index"
    );
    let used = usize::from(count) * 7;
    ensure!(
        records.len() == used || bytes.len() == LENGTH as usize,
        "Invalid DPI table size"
    );
    let first = records[0];
    ensure!(first <= 1, "Unknown DPI table format");
    let mut dpi = [[0; 2]; 5];
    for (i, row) in records[..used].chunks_exact(7).enumerate() {
        ensure!(
            row[0] == first + i as u8 && row[5..] == [0, 0],
            "Unsupported DPI stage format"
        );
        dpi[i] = [
            u16::from_be_bytes([row[1], row[2]]),
            u16::from_be_bytes([row[3], row[4]]),
        ];
        ensure!(
            dpi[i].iter().all(|v| (100..=max).contains(v)),
            "DPI stage outside device range"
        );
    }
    Ok(Value::Stages { active, count, dpi })
}

pub(super) fn update(
    link: &mut Link,
    tx: u8,
    max: u16,
    slot: u8,
    previous: Value,
    next: Value,
) -> Result<()> {
    let data = fetch_slot(link, tx, slot)?;
    ensure!(
        decode_slot(&data, max, slot)? == previous,
        "DPI stages changed. Read controls again"
    );
    let (len, data) = encode_slot(link.pid, tx, max, slot, data, next)?;
    link.request(tx, 4, 6, len, &data)?;
    Ok(())
}

pub(super) fn encode_slot(
    pid: u16,
    tx: u8,
    max: u16,
    slot: u8,
    mut data: Vec<u8>,
    next: Value,
) -> Result<(u8, Vec<u8>)> {
    let Value::Stages { active, count, dpi } = next else {
        bail!("Expected DPI stages")
    };
    ensure!((1..=5).contains(&count), "Invalid stage count");
    ensure!(
        PRODUCTS
            .get(&pid)
            .is_some_and(|p| p.controls.contains(&Control::Stages { tx, max })),
        "Wrong DPI stage connection"
    );
    let previous = decode_slot(&data, max, slot)?;
    let first = data[3];
    if data[2] != count {
        ensure!(super::can_resize_stages(pid), "DPI stage count changed");
        data[2] = count;
        // Rebuild the fixed-size table so removed slots are zeroed.
        data.truncate(3);
        data.resize(LENGTH as usize, 0);
    }
    data[1] = active;
    for (i, record) in data[3..].chunks_exact_mut(7).take(count.into()).enumerate() {
        let [x, y] = dpi[i];
        if !matches!(previous, Value::Stages {dpi: old, count: n, ..} if i < n as usize && old[i] == [x,y])
        {
            check_pair(pid, [x, y])?;
        }
        record[0] = first + i as u8;
        record[1..3].copy_from_slice(&x.to_be_bytes());
        record[3..5].copy_from_slice(&y.to_be_bytes());
    }
    ensure!(
        decode_slot(&data, max, slot)? == next,
        "Invalid DPI stage edit"
    );
    Ok(payload(pid, tx, data))
}

// Called only after validating the whole table, including record IDs.
fn payload(pid: u16, tx: u8, mut data: Vec<u8>) -> (u8, Vec<u8>) {
    let len = if format(pid, tx) == Some(Format::Variable) {
        // This protocol returns one-based IDs on some firmware and checks
        // them against the zero-based write index plus one. Only serialize
        // the active records. Do not infer this convention for other PIDs.
        data.truncate(3 + usize::from(data[2]) * 7);
        for (index, row) in data[3..].chunks_exact_mut(7).enumerate() {
            row[0] = index as u8;
        }
        data.len() as u8
    } else {
        LENGTH
    };
    (len, data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resize_evidence_covers_exact_registered_connections() {
        let mut totals = [0usize; 3];
        for p in PRODUCTS.values() {
            let Some(&Control::Stages { tx, max }) = p
                .controls
                .iter()
                .find(|c| matches!(c, Control::Stages { .. }))
            else {
                assert!(!can_resize(p.pid));
                continue;
            };
            let field = crate::panels::sensitivity(p.model).unwrap();
            assert_eq!(i32::from(max), field.max, "{:04X}", p.pid);
            assert!(can_resize(p.pid), "{:04X}", p.pid);
            totals[0] += usize::from(p.variant == "Main");
            let fmt = format(p.pid, tx).unwrap();
            totals[1 + usize::from(fmt == Format::Variable)] += 1;
            assert!(format(p.pid, tx ^ 0xe0).is_none());
            for count in 1u8..=5 {
                let mut bytes = vec![1, count, count];
                for slot in 1..=count {
                    bytes.extend([slot, 3, 32, 3, 32, 0, 0]);
                }
                bytes.resize(38, 0);
                let value = decode(&bytes, max).unwrap();
                let (length, report) = payload(p.pid, tx, bytes);
                assert_eq!(decode(&report, max).unwrap(), value);
                if fmt == Format::Fixed {
                    assert_eq!((length, report[3]), (38, 1));
                } else {
                    assert_eq!((length, report[3]), (3 + count * 7, 0));
                }
                assert_eq!(report.len(), usize::from(length));
            }
        }
        assert_eq!(totals, [66, 65, 31]);
    }

    #[test]
    fn imported_and_manual_dpi_use_the_same_limits() {
        for pid in [0xa7, 0xa8] {
            assert!(check_pair(pid, [2600, 30000]).is_ok());
            assert!(check_pair(pid, [2601, 2600]).is_err());
            assert!(check_pair(pid, [50000; 2]).is_err());
        }
        assert!(check_pair(0x9c, [100; 2]).is_err());
        assert!(check_pair(0x9c, [200, 300]).is_err());
        assert!(check_pair(0x9c, [200, 200]).is_ok());
        assert!(check_pair(0xe7, [2601, 50000]).is_ok());
    }
    #[test]
    fn reject_truncated_unknown_or_out_of_range_dpi_stages() {
        let data = [1, 2, 2, 1, 3, 32, 3, 32, 0, 0, 2, 6, 64, 6, 64, 0, 0];
        assert!(decode(&data, 1600).is_ok());
        assert!(decode(&data, 1599).is_err());
        for end in 0..data.len() {
            assert!(decode(&data[..end], 1600).is_err());
        }
        for (offset, byte) in [(0, 0), (1, 0), (1, 3), (2, 6), (3, 2), (10, 1), (16, 3)] {
            let mut malformed = data;
            malformed[offset] = byte;
            assert!(decode(&malformed, 1600).is_err());
        }
    }

    #[test]
    fn lancehead_te_normalizes_fresh_slot_reserved_stage_bytes_and_rejects_corruption() {
        let fresh = [
            4, 2, 5, 1, 0x03, 0x20, 0x03, 0x20, 0x03, 0x20, 2, 0x07, 0x08, 0x07, 0x08, 0x07, 0x08,
            3, 0x11, 0x94, 0x11, 0x94, 0x11, 0x94, 4, 0x23, 0x28, 0x23, 0x28, 0x23, 0x28, 5, 0x3e,
            0x80, 0x3e, 0x80, 0x3e, 0x80,
        ];
        let mut corrupt = fresh;
        corrupt[8..10].copy_from_slice(&[0, 3]);
        normalize_mirrored_dpi(&mut corrupt);
        assert!(decode_slot(&corrupt, 16_000, 4).is_err());

        let mut normalized = fresh.to_vec();
        normalize_mirrored_dpi(&mut normalized);
        let Value::Stages {
            active,
            count,
            mut dpi,
        } = decode_slot(&normalized, 16_000, 4).unwrap()
        else {
            panic!("expected stages");
        };
        assert_eq!((active, count, dpi[1]), (2, 5, [1800, 1800]));
        dpi[1] = [1600, 1600];
        let next = Value::Stages { active, count, dpi };
        let (len, encoded) = encode_slot(0x0060, 0xff, 16_000, 4, normalized, next).unwrap();
        assert_eq!(len, LENGTH);
        assert!(encoded[3..].chunks_exact(7).all(|row| row[5..7] == [0, 0]));
        assert_eq!(decode_slot(&encoded, 16_000, 4).unwrap(), next);
    }
}
