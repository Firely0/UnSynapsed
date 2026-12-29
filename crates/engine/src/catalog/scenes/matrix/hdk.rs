//! The original Chroma HDK has four short strips and uses ordinary
//! volatile 0F/03 rows. It does not use the later ARGB port-table protocol.
use super::*;

fn lengths(data: &[u8]) -> Result<[u8; 4], FrameIssue> {
    let [1, a, b, c, d, rest @ ..] = data else {
        return Err(FrameIssue::Unverified);
    };
    let strips = [*a, *b, *c, *d];
    if !rest.iter().all(|&b| b == 0)
        || strips.iter().all(|&n| n == 0)
        || strips.iter().any(|&n| n > 16)
    {
        return Err(FrameIssue::Unverified);
    }
    Ok(strips)
}

fn validate(raw: &[u8], strips: [u8; 4], zones: &BTreeMap<u8, Region>) -> Result<(), FrameIssue> {
    // Only the exact full backlight or an explicit record for each
    // occupied port authorizes a transition on the all-regions selector.
    if let [5, _, 3, a, b] = raw
        && zones.len() == 1
        && zones.contains_key(&5)
    {
        return match [*a, *b] {
            [4, 16] | [16, 4] => Ok(()),
            dimensions => Err(FrameIssue::Dimensions(dimensions)),
        };
    }
    let mut seen = [false; 4];
    if raw.len() != zones.len() * 5 {
        return Err(FrameIssue::OtherRegions);
    }
    for entry in raw.chunks_exact(5) {
        let [id @ 26..=29, _, 3, a, b] = entry else {
            return Err(FrameIssue::OtherRegions);
        };
        let i = usize::from(id - 26);
        if seen[i] || !zones.contains_key(id) || strips[i] == 0 {
            return Err(FrameIssue::OtherRegions);
        }
        if !((*a == 1 && [strips[i], 16].contains(b)) || (*b == 1 && [strips[i], 16].contains(a))) {
            return Err(FrameIssue::Dimensions([*a, *b]));
        }
        seen[i] = true;
    }
    if seen != strips.map(|n| n != 0) {
        return Err(FrameIssue::OtherRegions);
    }
    Ok(())
}

pub(super) fn verify(
    l: &mut Link,
    tx: u8,
    zones: &BTreeMap<u8, Region>,
    layout: &Layout,
    raw: &[u8],
) -> Result<Coverage, FrameIssue> {
    if l.pid != strips::HDK
        || tx != 0x1f
        || l.io.paired_receiver().is_some()
        || (layout.rows, layout.cols) != (4, 16)
    {
        return Err(FrameIssue::Unverified);
    }
    // Synapse lighting engine getDeviceHWInfo([1], 5). Only read the
    // existing count table. Never force a rescan or configure a port.
    let data = l
        .request(tx, 0, 0xb5, 5, &[1])
        .map_err(|_| FrameIssue::Unverified)?;
    let strips = lengths(&data)?;
    validate(raw, strips, zones)?;
    for (&id, zone) in zones {
        if effect_control(l, tx, id).map_err(|_| FrameIssue::Unverified)? != zone.color() {
            return Err(FrameIssue::Unverified);
        }
    }
    Ok(Coverage::Hdk(strips))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_hdk_has_a_separate_count_table_and_checks_every_region() {
        for bad in [
            &[0, 16, 16, 0, 0][..],
            &[1, 16, 16, 16],
            &[1, 16, 17, 16, 16],
            &[1, 0, 0, 0, 0],
            &[1, 16, 0, 0, 16, 1],
            &[3, 6, 0, 16, 0, 16],
        ] {
            assert!(lengths(bad).is_err());
        }
        let strips = lengths(&[1, 16, 0, 8, 0, 0, 0]).unwrap();
        let zone = |id| (id, Region::new(31, id, 0x10b));
        let one = BTreeMap::from([zone(5)]);
        let two = BTreeMap::from([zone(26), zone(28)]);
        for raw in [[5, 0, 3, 4, 16], [5, 0, 3, 16, 4]] {
            assert!(validate(&raw, strips, &one).is_ok());
        }
        for raw in [[5, 0, 3, 2, 32], [5, 0, 3, 0, 0], [5, 0, 1, 16, 4]] {
            assert!(validate(&raw, strips, &one).is_err());
        }
        let raw = [28, 0, 3, 8, 1, 26, 0, 3, 1, 16];
        assert!(validate(&raw, strips, &two).is_ok());
        for wrong in [[16, 1, 8, 0], [16, 0, 0, 0], [16, 0, 16, 0]] {
            assert!(validate(&raw, wrong, &two).is_err());
        }
        for (i, n) in [(0, 26), (0, 27), (2, 1), (3, 9), (5, 31), (8, 2)] {
            let mut bad = raw;
            bad[i] = n;
            assert!(validate(&bad, strips, &two).is_err());
        }
    }
}
