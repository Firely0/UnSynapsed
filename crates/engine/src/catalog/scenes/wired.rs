//! Direct USB audio players. The lighting engine enters driver mode with
//! 00/04 03 00, selects effect 8 on profile zero and sends one RGB row
//! to all regions. The three headsets have a single pixel. Mako X has
//! ten, in the order given by DevicePos in lighting manifest 1453.
//! Require the exact matching discovery and selector reads before writing.
//! In particular, never use profile one or the separate Cosplay bank to
//! restore an effect. Frame reports receive no acknowledgement.
use super::*;

const TX: u8 = 31;
const DRIVER: u8 = 3;
const SPECTRUM: Value = Value::Effect(3, [0; 3]);
const STREAM: u16 = 1 << 8;
pub(super) const MAKO_X: u16 = 0x05ad;

pub(in crate::catalog) fn supported(pid: u16) -> bool {
    // 05AB also uses rzDeviceJolie but declares twelve addresses for a
    // ten-pixel sender. Do not truncate it or infer the extra two pixels.
    matches!(pid, 0x059f | MAKO_X | 0x05b6 | 0x05b9)
}

pub(super) fn width(pid: u16) -> u8 {
    if pid == MAKO_X { 10 } else { 1 }
}

fn address(pid: u16, id: u8) -> bool {
    // Kitty V3 and Hammerhead V3 Chroma have a single logo region.
    // The Kraken V4 X Sensa map carries no individual region IDs.
    if pid == MAKO_X {
        id == 0
    } else {
        id == 4 || (pid == 0x059f && id == 0)
    }
}

// Both transports accept the same canonical requests. Their report IDs,
// transaction counters, checksums and length fields differ on the wire.
pub(in crate::catalog) fn allowed(pid: u16, p: &[u8; 90]) -> bool {
    if !supported(pid)
        || p[..5] != [0, TX, 0, 0, 0]
        || p[89] != 0
        || !crate::link::valid_checksum(p)
    {
        return false;
    }
    if p[6..8] == [15, 3] {
        let cols = width(pid);
        let len = 5 + cols * 3;
        return p[5..13] == [len, 15, 3, 0, 0, 0, 0, cols - 1]
            && p[8 + usize::from(len)..88].iter().all(|&b| b == 0);
    }
    if p[16..88].iter().any(|&b| b != 0) {
        return false;
    }
    match p[5..16] {
        [2, 0, 0x84, 0, 0, 0, 0, 0, 0, 0, 0]
        | [2, 0, 4, 0 | DRIVER, 0, 0, 0, 0, 0, 0, 0]
        | [80, 15, 0x80 | 0x82, 0, 0, 0, 0, 0, 0, 0, 0]
        | [6, 15, 2, 0, 0, 3 | 8, 0, 0, 0, 0, 0] => true,
        [0, 7, 0x9a, 0, 0, 0, 0, 0, 0, 0, 0] => pid == MAKO_X,
        [80, 15, 0x81, id, 0, 0, 0, 0, 0, 0, 0] => address(pid, id),
        _ => false,
    }
}

fn direct(l: &Link) -> Result<()> {
    ensure!(
        supported(l.pid) && l.io.paired_receiver().is_none(),
        "Unexpected lighting interface"
    );
    Ok(())
}

pub(super) fn region(l: &mut Link) -> Result<Region> {
    direct(l)?;
    let list = l.request(TX, 15, 0x80, 80, &[])?;
    let &[id, _, 3, 1, cols] = crate::catalog::region_records(&list)? else {
        bail!("No compatible lighting zones")
    };
    ensure!(
        address(l.pid, id) && cols == width(l.pid),
        "Lighting layout changed"
    );
    let effects = l.request(TX, 15, 0x81, 80, &[id])?;
    let mask = crate::catalog::effect_mask(&effects, id)?;
    ensure!(
        mask & STREAM != 0 && mask & (1 << 3) != 0,
        "Check the lighting layout and live frame support"
    );
    Ok(Region::new(TX, id, STREAM))
}

fn owner(l: &mut Link) -> Result<()> {
    direct(l)?;
    #[cfg(any(windows, test))]
    if matches!(l.pid, 0x059f | 0x05b6) {
        ensure!(
            l.request(TX, 15, 0x90, 1, &[])? == [1],
            "Stop the other lighting controller before using Studio"
        );
    }
    Ok(())
}

fn mode(l: &mut Link) -> Result<u8> {
    match l.request(TX, 0, 0x84, 2, &[])?[..] {
        [v @ (0 | DRIVER), 0] => Ok(v),
        _ => bail!("Unexpected lighting response"),
    }
}

fn selector(l: &mut Link) -> Result<Value> {
    let data = l.request(TX, 15, 0x82, 80, &[0, 0])?;
    match data.as_slice() {
        [0, 0, 3, 0, 0, 0, tail @ ..] if tail.iter().all(|&v| v == 0) => Ok(SPECTRUM),
        [0, 0, 8, 0, 0, 0, tail @ ..] if tail.iter().all(|&v| v == 0) => Ok(matrix::CUSTOM),
        _ => bail!("No verified native lighting restoration"),
    }
}

fn read(l: &mut Link) -> Result<Frame> {
    direct(l)?;
    if l.pid == MAKO_X {
        // rzPowerCommand40.GetPowerConnectionStatus (07/9A) returns
        // [PC, PD]. Jolie marks every PD supply except 45/30 W as low.
        // Check before sending a row, never gate guarded release on PD.
        ensure!(
            matches!(l.request(TX, 7, 0x9a, 0, &[])?[..], [1 | 2, 1 | 2]),
            "Check the power adapter"
        );
    }
    let level = l.request(TX, 15, 0x84, 3, &[1, 0])?;
    let [1, 0, level @ 1..=255] = level[..] else {
        bail!("Turn on color lighting before starting a Studio effect.")
    };
    let m = mode(l)?;
    let color = selector(l)?;
    owner(l)?;
    ensure!(
        (m, color) == (0, SPECTRUM) || (m, color) == (DRIVER, matrix::CUSTOM),
        "Stop the other lighting controller before using Studio"
    );
    Ok(Frame {
        level: Value::Brightness(level),
        color,
    })
}

pub(super) fn capture(
    l: &mut Link,
    routes: &radio::Routes,
    prior: Option<&BTreeMap<u8, Zone>>,
) -> Result<(Panel, Profile, BTreeMap<u8, Frame>)> {
    ensure!(!routes.contains_key(&l.pid), "Lighting connection changed");
    let r = region(l)?;
    let current = read(l)?;
    ensure!(
        current.color != matrix::CUSTOM
            || prior.and_then(|p| p.get(&r.id)).is_some_and(|z| {
                z.region == r && z.last == current && z.saved.color == SPECTRUM
            }),
        "Stop the other lighting controller before using Studio"
    );
    let zones = BTreeMap::from([(r.id, r)]);
    let panel = Panel {
        pid: l.pid,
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

fn change_mode(l: &mut Link, next: u8, record: impl FnOnce()) -> Result<()> {
    owner(l)?;
    require_device_management(l.pid)?;
    verified_set(l, TX, (0, 4), &[next, 0], |l| {
        record();
        ensure!(mode(l)? == next, "Lighting changed during verification");
        Ok(())
    })
}

fn select(l: &mut Link, id: u8, record: impl FnOnce()) -> Result<()> {
    owner(l)?;
    require_device_management(l.pid)?;
    verified_set(l, TX, (15, 2), &[0, 0, id, 0, 0, 0], |l| {
        record();
        ensure!(
            selector(l)? == Value::Effect(id, [0; 3]),
            "Lighting changed during verification"
        );
        Ok(())
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    TakingMode,
    TakingEffect,
    Playing,
}

fn release(l: &mut Link, r: Region, phase: Phase) -> Result<()> {
    // A lost acknowledgement is ambiguous. Undo only the portion of
    // startup that could be ours. Never switch another user's driver mode.
    ensure!(region(l)? == r, "Lighting layout changed");
    owner(l)?;
    let state = (mode(l)?, selector(l)?);
    if state == (0, SPECTRUM) && phase == Phase::TakingMode {
        return Ok(());
    }
    if state == (DRIVER, matrix::CUSTOM) && phase != Phase::TakingMode {
        select(l, 3, || {})?;
    } else {
        ensure!(
            state == (DRIVER, SPECTRUM) && phase != Phase::Playing,
            "Lighting control changed while stopping effects. Refresh and try again."
        );
    }
    ensure!(
        mode(l)? == DRIVER && selector(l)? == SPECTRUM,
        "Lighting control changed while stopping effects. Refresh and try again."
    );
    change_mode(l, 0, || {})?;
    ensure!(
        selector(l)? == SPECTRUM,
        "Lighting changed during verification"
    );
    Ok(())
}

fn activate(l: &mut Link, r: Region) -> Result<()> {
    let mut phase = None;
    let started = (|| {
        change_mode(l, DRIVER, || phase = Some(Phase::TakingMode))?;
        ensure!(
            selector(l)? == SPECTRUM,
            "Lighting changed before entering Studio"
        );
        select(l, 8, || phase = Some(Phase::TakingEffect))?;
        ensure!(
            read(l)?.color == matrix::CUSTOM,
            "Lighting changed during verification"
        );
        Ok(())
    })();
    if started.is_err()
        && let Some(phase) = phase
    {
        release(l, r, phase).context("Scene interrupted. Check device lighting")?;
    }
    started
}

pub(super) fn present(l: &mut Link, zones: &mut BTreeMap<u8, Zone>, image: &[u8]) -> Result<()> {
    ensure!(
        zones.len() == 1 && image.len() == usize::from(width(l.pid)) * 3,
        "Lighting layout changed"
    );
    let z = zones.values_mut().next().unwrap();
    let current = read(l)?;
    ensure!(
        z.saved.color == SPECTRUM && z.last.color == current.color,
        "Stop the other lighting controller before using Studio"
    );
    z.follow_level(current);
    if current.color != matrix::CUSTOM {
        activate(l, z.region)?;
        z.last.color = matrix::CUSTOM;
    }
    l.lighting_row(TX, 0, image)
}

pub(super) fn stop(l: &mut Link, zones: BTreeMap<u8, Zone>) -> Result<()> {
    if let Some(z) = zones.values().next()
        && z.last.color == matrix::CUSTOM
    {
        ensure!(
            zones.len() == 1 && z.saved.color == SPECTRUM,
            "Lighting changed during recovery"
        );
        release(l, z.region, Phase::Playing)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
