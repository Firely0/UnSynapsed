//! Non-executing reader for Chromium's structured-clone records.
use super::{
    json::{KEY, TooLarge, VALUE},
    store::{byte, field, int, take},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

// IndexedDB compresses individual values independently of LevelDB blocks.
// Blink uses the otherwise unused version-17 tag space for these wrappers.
// See third_party/blink/renderer/modules/indexeddb/idb_value_wrapping.cc.
pub(super) fn unpack<'a>(
    mut s: &'a [u8],
    budget: &mut usize,
    blob: impl FnOnce(usize) -> Result<Vec<u8>>,
) -> Result<std::borrow::Cow<'a, [u8]>> {
    int(&mut s)?; // object store version
    let mut data = if let Some(mut wrapper) = s.strip_prefix(&[255, 17, 1]) {
        let size = int(&mut wrapper)?;
        ensure!(
            int(&mut wrapper)? == 0 && wrapper.is_empty(),
            "Unsupported multi-part Synapse record"
        );
        std::borrow::Cow::Owned(blob(size)?)
    } else {
        std::borrow::Cow::Borrowed(s)
    };
    if let Some(compressed) = data.strip_prefix(&[255, 17, 2]) {
        let size = snap::raw::decompress_len(compressed).context("Invalid compressed record")?;
        ensure!(
            size <= super::store::LIMIT,
            "Compressed record exceeds the import limit"
        );
        *budget = budget
            .checked_sub(size)
            .ok_or(TooLarge)
            .context("Compressed records exceed the import limit")?;
        data = std::borrow::Cow::Owned(
            snap::raw::Decoder::new()
                .decompress_vec(compressed)
                .context("Damaged compressed record")?,
        );
    }
    Ok(data)
}

pub(super) fn decode_record(mut s: &[u8], budget: &mut usize) -> Result<Value> {
    ensure!(byte(&mut s)? == 255, "Missing Chromium value header");
    let version = int(&mut s)?;
    if version >= 21 {
        ensure!(
            byte(&mut s)? == 254,
            "Unsupported wrapped or external record"
        );
        take(&mut s, 12)?;
    }
    // Before Blink version 16 there was only the V8 envelope.
    if version >= 16 {
        ensure!(
            byte(&mut s)? == 255,
            "Unrecognized Synapse record format (missing V8 header)"
        );
        int(&mut s)?;
    }
    let mut count = 0;
    // The input bytes have their own limits. Account for the root and
    // the slots in every retained container, across the whole snapshot.
    *budget = budget.checked_sub(VALUE).ok_or(TooLarge)?;
    let result = parse(&mut s, 0, &mut count, budget)?;
    ensure!(s.iter().all(|b| *b == 0), "Unexpected trailing data");
    Ok(result)
}
fn tag(s: &mut &[u8]) -> Result<u8> {
    loop {
        let t = byte(s)?;
        if t != 0 {
            return Ok(t);
        }
    }
}
fn parse(s: &mut &[u8], depth: usize, count: &mut usize, budget: &mut usize) -> Result<Value> {
    *count += 1;
    ensure!(depth < 64 && *count < 1_000_000, "Macro object too complex");
    Ok(match tag(s)? {
        b'0' | b'_' => Value::Null,
        b'T' => true.into(),
        b'F' => false.into(),
        b'I' => {
            let n = u32::try_from(int(s)?)?;
            (((n >> 1) as i32) ^ -((n & 1) as i32)).into()
        }
        b'U' => u32::try_from(int(s)?)?.into(),
        b'N' => {
            let n = f64::from_le_bytes(take(s, 8)?.try_into()?);
            if n.fract() == 0. && n.abs() < 9e15 {
                (n as i64).into()
            } else {
                n.into()
            }
        }
        b'"' => field(s)?
            .iter()
            .copied()
            .map(char::from)
            .collect::<String>()
            .into(),
        b'S' => std::str::from_utf8(field(s)?)?.into(),
        b'c' => {
            let b = field(s)?;
            ensure!(b.len() % 2 == 0, "Invalid Unicode");
            String::from_utf16(
                &b.chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>(),
            )?
            .into()
        }
        b'o' => {
            let mut m = Map::new();
            loop {
                let mut look = *s;
                if tag(&mut look)? == b'{' {
                    *s = look;
                    break;
                }
                *budget = budget.checked_sub(KEY + VALUE).ok_or(TooLarge)?;
                let Value::String(k) = parse(s, depth + 1, count, budget)? else {
                    bail!("Non-string macro property");
                };
                let v = parse(s, depth + 1, count, budget)?;
                m.insert(k, v);
            }
            ensure!(int(s)? == m.len(), "Invalid property count");
            Value::Object(m)
        }
        // Synapse also serializes ordinary, fully populated event lists
        // as V8 sparse arrays. Their indices, not wire order, define playback.
        b'a' => {
            let len = int(s)?;
            ensure!(len <= 100_000, "Macro array too large");
            // A few bytes can describe a very large number of empty slots.
            *budget = budget.checked_sub(len * VALUE).ok_or(TooLarge)?;
            let mut slots = vec![None; len];
            let mut entries = 0;
            loop {
                let mut look = *s;
                if tag(&mut look)? == b'@' {
                    *s = look;
                    break;
                }
                let key = parse(s, depth + 1, count, budget)?;
                let index = key
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .or_else(|| {
                        let text = key.as_str()?;
                        let n = text.parse::<usize>().ok()?;
                        (n.to_string() == text).then_some(n)
                    })
                    .context("Invalid array index")?;
                let slot = slots.get_mut(index).context("Array index out of bounds")?;
                ensure!(slot.is_none(), "Duplicate array index");
                *slot = Some(parse(s, depth + 1, count, budget)?);
                entries += 1;
            }
            ensure!(int(s)? == entries && int(s)? == len, "Invalid array counts");
            Value::Array(slots.into_iter().map(Option::unwrap_or_default).collect())
        }
        b'A' => {
            let len = int(s)?;
            ensure!(len <= 100_000, "Macro array too large");
            *budget = budget.checked_sub(len * VALUE).ok_or(TooLarge)?;
            let mut a = Vec::new();
            for _ in 0..len {
                a.push(parse(s, depth + 1, count, budget)?)
            }
            ensure!(
                tag(s)? == b'$' && int(s)? == 0 && int(s)? == len,
                "Unexpected array properties"
            );
            Value::Array(a)
        }
        other => bail!("Unsupported structured value 0x{other:02x}"),
    })
}
#[cfg(test)]
fn decode(s: &[u8]) -> Result<Value> {
    let mut budget = super::store::LIMIT;
    decode_record(s, &mut budget)
}

#[test]
fn unicode_and_truncation() {
    let bytes = b"\xff\x14\xff\x0fo\x22\x01nc\x02\x22\x6f{\x01";
    assert_eq!(decode(bytes).unwrap()["n"], "漢");
    assert_eq!(decode(&bytes[2..]).unwrap()["n"], "漢");
    for i in 0..bytes.len() {
        assert!(decode(&bytes[..i]).is_err());
    }
}

#[test]
fn sparse_arrays_respect_indices_holes_and_declared_counts() -> Result<()> {
    let record = b"\xff\x0fa\x03I\x04TI\x00F@\x02\x03";
    assert_eq!(decode(record)?, serde_json::json!([false, null, true]));
    let mut budget = 4 * 32;
    decode_record(record, &mut budget)?;
    assert_eq!(budget, 0);
    assert!(decode_record(record, &mut budget).is_err());
    for bad in [
        &b"\xff\x0fa\x01I\x00TI\x00F@\x02\x01"[..],
        b"\xff\x0fa\x01I\x02T@\x01\x01",
        b"\xff\x0fa\x01I\x00T@\x00\x01",
        b"\xff\x0fa\x01I\x00T@\x01\x02",
        b"\xff\x0fa\xff\xff\xff\xff\x0f",
    ] {
        assert!(decode(bad).is_err());
    }
    Ok(())
}

#[test]
fn dense_and_sparse_values_share_the_same_object_and_array_costs() -> Result<()> {
    let dense = b"\xff\x0foS\x01kA\x03FTT$\x00\x03{\x01";
    let sparse = b"\xff\x0foS\x01ka\x03I\x00FI\x02TI\x04T@\x03\x03{\x01";
    let cost = 5 * 32 + 24;
    for bytes in [dense.as_slice(), sparse.as_slice()] {
        let mut budget = cost;
        assert_eq!(
            decode_record(bytes, &mut budget)?,
            serde_json::json!({"k":[false,true,true]})
        );
        assert_eq!(budget, 0);
        let mut too_small = cost - 1;
        assert!(
            decode_record(bytes, &mut too_small)
                .unwrap_err()
                .is::<TooLarge>()
        );
    }
    Ok(())
}

#[test]
fn indexed_db_snappy_is_bounded_and_distinct_from_blink_17() -> Result<()> {
    let raw = b"\xff\x11\xff\x0fT";
    let mut budget = raw.len();
    let plain = unpack(
        b"\x81\x01\xff\x11\xff\x0fT",
        &mut budget,
        |_| unreachable!(),
    )?;
    assert_eq!(decode(&plain)?, true);
    let mut record = vec![1, 255, 17, 2];
    record.extend(snap::raw::Encoder::new().compress_vec(raw)?);
    let expanded = unpack(&record, &mut budget, |_| unreachable!())?;
    assert_eq!(decode(&expanded)?, true);
    assert_eq!(budget, 0);
    assert!(
        unpack(&record, &mut budget, |_| unreachable!())
            .unwrap_err()
            .is::<TooLarge>()
    );
    record.pop();
    let mut budget = raw.len();
    assert!(unpack(&record, &mut budget, |_| unreachable!()).is_err());
    Ok(())
}
