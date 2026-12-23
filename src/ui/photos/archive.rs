//! The build and the renderer use the same bounded reader. Source archives
//! contain only images. The embedded variant may also point back to an
//! earlier ID with exactly the same bytes, using a zero length and a u16 ID.
use std::collections::BTreeMap;

pub(super) type Index<'a> = BTreeMap<u16, &'a [u8]>;
const MAX_IMAGE: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;

pub(super) const PACKED: &[u8] = b"ORART002";

pub(super) fn index(bytes: &[u8]) -> Option<Index<'_>> {
    let compact = bytes.starts_with(PACKED);
    let mut rest = bytes.strip_prefix(if compact { PACKED } else { b"ORART001" })?;
    let mut entries = Index::new();
    while !rest.is_empty() {
        let (h, data) = rest.split_at_checked(6)?;
        let id = u16::from_le_bytes([h[0], h[1]]);
        let n = u32::from_le_bytes(h[2..].try_into().ok()?) as usize;
        if entries.len() >= MAX_ENTRIES || n > MAX_IMAGE || n == 0 && !compact {
            return None;
        }
        let (image, tail) = if n == 0 {
            let (target, tail) = data.split_at_checked(2)?;
            let previous = u16::from_le_bytes(target.try_into().ok()?);
            (*entries.get(&previous)?, tail)
        } else {
            data.split_at_checked(n)?
        };
        if entries.insert(id, image).is_some() {
            return None;
        }
        rest = tail;
    }
    Some(entries)
}
