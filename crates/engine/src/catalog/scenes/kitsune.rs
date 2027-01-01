//! The Kitsune PC strip uses SagePC's numbered controller reports. A live
//! effect addresses all regions, while brightness addresses the physical
//! region on selector one. Do not create general Chroma or storage controls.
use super::*;
use crate::catalog::presets;

pub(super) const PID: u16 = 0x1013;
const RESTORABLE: u16 = 1 << 3;
const STREAM: u16 = 1 << 8;

fn direct(l: &Link) -> Result<()> {
    ensure!(
        l.pid == PID && l.io.paired_receiver().is_none(),
        "Lighting connection changed"
    );
    Ok(())
}

pub(super) fn region(l: &mut Link) -> Result<Region> {
    direct(l)?;
    let list = l.request(0, 15, 0x80, 80, &[])?;
    let &[id @ (5 | 10 | 11), _, 3, a, b] = crate::catalog::region_records(&list)? else {
        bail!("No compatible lighting zones")
    };
    ensure!(
        matches!((a, b), (1, 32) | (32, 1)),
        "Lighting layout changed"
    );
    let effects = l.request(0, 15, 0x81, 80, &[id])?;
    let mask = crate::catalog::effect_mask(&effects, id)?;
    ensure!(
        mask & STREAM != 0 && mask & RESTORABLE != 0,
        "Check the lighting layout and live frame support"
    );
    // Only expose host rendering. Restoring the original setting is
    // narrower than supporting the controller's onboard preset editor.
    Ok(Region::new(0, id, STREAM))
}

fn selector(l: &mut Link) -> Result<Value> {
    direct(l)?;
    #[cfg(any(windows, test))]
    ensure!(
        l.request(0, 15, 0x90, 1, &[])? == [1],
        "Stop the other lighting controller before using Studio"
    );
    let data = l.request(0, 15, 0x82, 80, &[0, 0])?;
    // The controller exposes Spectrum with three rate bytes. Its Static
    // Extended selector references a separate table and cannot be replayed
    // as a standard RGB preset. Unknown flags or palettes also stay alone.
    ensure!(
        matches!(&data[..],
            [0, 0, 3, 0, 0..=2, 0, tail @ ..] | [0, 0, 8, 0, 0, 0, tail @ ..]
            if tail.iter().all(|&v| v == 0)
        ),
        "No verified native lighting restoration"
    );
    presets::decode(&data, RESTORABLE | STREAM, 0, 0)
}

fn read(l: &mut Link, r: Region) -> Result<Frame> {
    direct(l)?;
    let raw = l.request(0, 15, 0x84, 3, &[1, r.id])?;
    let &[1, id, level] = raw.as_slice() else {
        bail!("Invalid brightness response")
    };
    ensure!(id == r.id, "Invalid brightness response");
    ensure!(level > 0, "All lighting zones are off");
    Ok(Frame {
        level: Value::Brightness(level),
        color: selector(l)?,
    })
}

pub(super) fn capture(
    l: &mut Link,
    routes: &radio::Routes,
    prior: Option<&BTreeMap<u8, Zone>>,
) -> Result<(Panel, Profile, BTreeMap<u8, Frame>)> {
    ensure!(!routes.contains_key(&PID), "Lighting connection changed");
    let r = region(l)?;
    let current = read(l, r)?;
    ensure!(
        current.color != matrix::CUSTOM
            || prior
                .and_then(|p| p.get(&r.id))
                .is_some_and(|z| z.region == r && z.last == current),
        "Stop the other lighting controller before using Studio"
    );
    let zones = BTreeMap::from([(r.id, r)]);
    let panel = Panel {
        pid: PID,
        receiver: None,
        slot: None,
        map: matrix::probe(l, &zones),
        wiring: None,
        zones,
    };
    panel
        .frame_check()
        .map_err(|_| anyhow::anyhow!("Lighting layout changed"))?;
    Ok((panel, Profile(None), BTreeMap::from([(r.id, current)])))
}

fn select(l: &mut Link, color: Value) -> Result<()> {
    direct(l)?;
    require_device_management(PID)?;
    let data = if color == matrix::CUSTOM {
        vec![0, 0, 8, 0, 0, 0]
    } else {
        let data = presets::data(0, 0, color)?;
        ensure!(
            matches!(&data[..], [0, 0, 3, 0, 0..=2, 0]),
            "No verified native lighting restoration"
        );
        data
    };
    verified_set(l, 0, (15, 2), &data, |l| {
        ensure!(
            selector(l)? == color,
            "Lighting changed during verification"
        );
        Ok(())
    })
}

pub(super) fn present(l: &mut Link, zones: &mut BTreeMap<u8, Zone>, image: &[u8]) -> Result<()> {
    ensure!(
        zones.len() == 1 && image.len() == 96,
        "Lighting layout changed"
    );
    let z = zones.values_mut().next().unwrap();
    let current = read(l, z.region)?;
    ensure!(
        current.color == z.last.color,
        "Stop the other lighting controller before using Studio"
    );
    // The strip's physical level is independent. It may have changed
    // since the last picture, but no brightness write is ever needed.
    z.follow_level(current);
    if z.last.color != matrix::CUSTOM {
        select(l, matrix::CUSTOM)?;
        z.last.color = matrix::CUSTOM;
    }
    l.lighting_row(0, 0, image)
}

pub(super) fn stop(l: &mut Link, zones: BTreeMap<u8, Zone>) -> Result<()> {
    // An empty set transferred the restore point to a replacement player.
    let Some(z) = zones.values().next() else {
        return Ok(());
    };
    if z.last.color == matrix::CUSTOM {
        ensure!(
            zones.len() == 1 && region(l)? == z.region && selector(l)? == matrix::CUSTOM,
            "Lighting changed during recovery"
        );
        select(l, z.saved.color)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
