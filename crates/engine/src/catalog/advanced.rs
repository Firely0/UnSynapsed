//! Proximity sensor settings on products with the Advanced tab. The feature
//! protocol uses selector 1 even on the multi-slot model. Never infer writes
//! to inactive storage or to Bluetooth interfaces from the panel alone.
use super::{Control, Link, Value, onboard};
use crate::model::MOUSE;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
mod curve;
pub use curve::Points;

pub const MODES: [&str; 4] = ["Classic", "Natural", "Jump", "Custom"];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Curve {
    Points(Points),
    // Read-only. A device returns samples, not the five editable handles.
    // Only use saved handles again when they recreate every sample.
    OnDevice([u8; 32]),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Dynamic {
    pub enabled: bool,
    pub mode: u8,
    pub custom: Curve,
}

impl Default for Dynamic {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: 0,
            custom: Curve::Points(Points::preset(0)),
        }
    }
}

/// Read the controls from an exported profile. Some revisions omit handles
/// for a preset template. Never silently turn an unrelated sample table into
/// an editable preset.
pub fn imported(d: &serde_json::Value) -> Option<Dynamic> {
    let mode = u8::try_from(d["mode"].as_u64()?).ok()?;
    let enabled = match d["state"].as_u64()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let template = if d["templateId"].is_null() {
        None
    } else {
        Some(d["templateId"].as_u64()?)
    };
    let points = if let Some(p) = d["points"].as_array().filter(|p| !p.is_empty()) {
        if p.len() != 5 {
            return None;
        }
        let mut a = [[0.; 2]; 5];
        for (slot, value) in a.iter_mut().zip(p) {
            *slot = [value["x"].as_f64()?, value["y"].as_f64()?];
        }
        Points::new(a).ok()?
    } else {
        match template {
            Some(id @ 0..=2) => Points::preset(id as u8),
            _ if mode != 3 => Points::preset(0),
            _ => return None,
        }
    };
    if mode == 3 && !d["customSensorAccelerations"].is_null() {
        let samples = d["customSensorAccelerations"].as_array()?;
        if !samples.is_empty()
            && (samples.len() != 250
                || !points
                    .samples()
                    .ok()?
                    .chunks_exact(4)
                    .zip(samples)
                    .all(|(b, v)| {
                        v.as_f64().is_some_and(|n| {
                            (n - f64::from(f32::from_le_bytes(b.try_into().unwrap()))).abs()
                                < 0.00001
                        })
                    }))
        {
            return None;
        }
    }
    let result = Dynamic {
        enabled,
        mode,
        custom: Curve::Points(points),
    };
    result.validate().ok()?;
    Some(result)
}

fn fingerprint(table: &[u8; 1000]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, table)
        .as_ref()
        .try_into()
        .unwrap()
}

impl Dynamic {
    pub fn validate(self) -> Result<()> {
        ensure!(self.mode < 4, "Unknown sensitivity curve");
        if let Curve::Points(points) = self.custom {
            points.validate()?;
        }
        Ok(())
    }
    fn normalized(self) -> Result<Self> {
        self.validate()?;
        let mut read = self;
        if self.mode != 3 {
            read.custom = Self::default().custom;
        } else if let Curve::Points(p) = self.custom {
            read.custom = Curve::OnDevice(fingerprint(&p.samples()?));
        }
        Ok(read)
    }
    pub fn matches(self, other: Self) -> bool {
        self.enabled == other.enabled
            && (!self.enabled
                || self
                    .normalized()
                    .is_ok_and(|a| other.normalized().is_ok_and(|b| a == b)))
    }
    pub fn label(self) -> String {
        if !self.enabled {
            return "Off".into();
        }
        MODES
            .get(usize::from(self.mode))
            .unwrap_or(&"Unknown")
            .to_string()
    }
}

pub fn supported(pid: u16) -> bool {
    matches!(
        pid,
        0xbe..=0xc1
            | 0xc4
            | 0xc5
            | 0xde
            | 0xdf
            | 0xe2
            | 0xe3
            | 0xe5
            | 0xe6
            | 0xef
            | 0xf0
            | 0xb005
            | 0xb007
    )
}

fn gate(link: &mut Link, rotation: bool) -> Result<()> {
    let required = match link.pid {
        0xbe | 0xbf | 0xe5 | 0xe6 | 0xb005 => [0, 0, 18, 8],
        0xc0 | 0xc1 => [1, 2, 9, 9],
        0xc4 | 0xc5 if rotation => [1, 10, 1, 0],
        0xc4 | 0xc5 => [1, 0, 1, 0],
        pid if supported(pid) => [0; 4],
        _ => bail!("Advanced sensor controls are unavailable on this connection"),
    };
    if required != [0; 4] {
        let v = link.request(MOUSE, 0, 0x87, 4, &[])?;
        let current: [u8; 4] = v
            .as_slice()
            .try_into()
            .context("Missing sensor firmware version")?;
        ensure!(
            current != [255; 4] && current >= required,
            "This control requires mouse firmware {}.{}.{}.{} or newer",
            required[0],
            required[1],
            required[2],
            required[3]
        );
    }
    check_slot(link)
}

fn check_slot(link: &mut Link) -> Result<()> {
    ensure!(
        onboard::baseline(link)?.unwrap_or(1) == 1,
        "Select onboard slot 1 to edit this sensor setting."
    );
    Ok(())
}

fn setting(link: &mut Link, id: u8) -> Result<u8> {
    let data = link.request(MOUSE, 11, id | 0x80, 2, &[1])?;
    ensure!(
        data.len() == 2 && data[0] == 1 && data[1] <= if id == 16 { 1 } else { 3 },
        "Unexpected dynamic sensitivity response"
    );
    Ok(data[1])
}

fn rotation(link: &mut Link) -> Result<Value> {
    let data = link.request(MOUSE, 11, 0x94, 3, &[1])?;
    ensure!(
        data.len() == 3 && data[0] == 1 && data[1] <= 1 && (-44..=44).contains(&(data[2] as i8)),
        "Unexpected rotation response"
    );
    check_slot(link)?;
    Ok(Value::Rotation(data[1] != 0, data[2] as i8))
}

type Table = [u8; 1000];

fn packet(offset: usize) -> [u8; 37] {
    let mut page = [0; 37];
    page[..5].copy_from_slice(&[1, 3, 250, offset as u8, (250 - offset).min(8) as u8]);
    page
}

fn read_page(link: &mut Link, i: usize) -> Result<Vec<u8>> {
    let header = packet(i * 8);
    let data = link.request(MOUSE, 11, 0x93, 37, &header[..5])?;
    ensure!(
        data.len() == 37 && data[..5] == header[..5],
        "Unexpected sensitivity data at point {}",
        i * 8
    );
    Ok(data)
}

fn table(link: &mut Link) -> Result<Table> {
    let mut bytes = [0; 1000];
    for (i, chunk) in bytes.chunks_mut(32).enumerate() {
        let data = read_page(link, i)?;
        chunk.copy_from_slice(&data[5..5 + chunk.len()]);
    }
    Ok(bytes)
}

fn valid(table: &Table) -> bool {
    table
        .chunks_exact(4)
        .all(|bytes| (0.1..=6.).contains(&f32::from_le_bytes(bytes.try_into().unwrap())))
}

fn dynamic(
    l: &mut Link,
    backup: bool,
    expected: Option<Dynamic>,
) -> Result<(Dynamic, Option<Table>)> {
    let enabled = setting(l, 16)? != 0;
    let mode = setting(l, 17)?;
    // A stale selection already rules out a write. Only read the 32
    // backup pages if the selection still belongs to the reviewed edit.
    ensure!(
        expected.is_none_or(|old| old.enabled == enabled && old.mode == mode),
        "Sensitivity changed. Refresh the device."
    );
    let mut value = Dynamic {
        enabled,
        mode,
        ..Dynamic::default()
    };
    let saved = if mode == 3 || backup {
        let data = table(l)?;
        ensure!(
            valid(&data) || ((mode != 3 || !enabled) && data == [0; 1000]),
            "The stored curve cannot be backed up safely"
        );
        if mode == 3 {
            value.custom = Curve::OnDevice(fingerprint(&data));
        }
        ensure!(
            setting(l, 16)? == u8::from(enabled) && setting(l, 17)? == mode,
            "Sensitivity changed while reading"
        );
        Some(data)
    } else {
        None
    };
    // A profile button can switch slots during a 32-page read. An edit
    // preflight already rechecks the slot in gate() before its first SET.
    if expected.is_none() {
        check_slot(l)?;
    }
    Ok((value, saved))
}

pub(super) fn read(link: &mut Link, control: Control) -> Result<Value> {
    gate(link, control == Control::Rotation)?;
    match control {
        Control::Rotation => rotation(link),
        Control::Dynamic => Ok(Value::Dynamic(dynamic(link, false, None)?.0)),
        _ => bail!("Unknown sensor setting"),
    }
}

fn check_selection(l: &mut Link, enabled: bool, mode: u8) -> Result<()> {
    ensure!(
        setting(l, 16)? == u8::from(enabled) && setting(l, 17)? == mode,
        "Sensitivity changed. Refresh the device."
    );
    check_slot(l)
}

enum Transfer<'a> {
    Upload(&'a mut usize),
    Restore { attempted: usize },
}

fn put_table(
    l: &mut Link,
    before: &Table,
    bytes: &Table,
    mut transfer: Transfer<'_>,
) -> Result<()> {
    for (i, (old, data)) in before.chunks(32).zip(bytes.chunks(32)).enumerate() {
        // A full transfer spans 32 reports. Check each page against the
        // snapshot immediately before replacing it, including in recovery.
        ensure!(
            &read_page(l, i)?[5..5 + old.len()] == old,
            "Another curve is now present"
        );
        check_selection(l, true, 3)?;
        // A normal upload still sends the complete ordered table. During
        // recovery keep checking every page for outside edits, but never
        // rewrite a refused, unsent or already restored page.
        if let Transfer::Restore { attempted } = transfer
            && (i >= attempted || old == data)
        {
            continue;
        }
        let mut page = packet(i * 8);
        page[5..5 + data.len()].copy_from_slice(data);
        l.set_tracked(MOUSE, (11, 19), &page, || {
            if let Transfer::Upload(end) = &mut transfer {
                **end = i + 1;
            }
        })?;
        if data.len() == 32 && !crate::TEST_SUPPORT {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    Ok(())
}

fn restore(
    l: &mut Link,
    old: Dynamic,
    attempted: Dynamic,
    curve: Option<(&Table, &Table, usize)>,
) -> Result<()> {
    gate(l, false)?;
    let mode = setting(l, 17)?;
    let enabled = setting(l, 16)? != 0;
    ensure!(
        (mode == old.mode || mode == attempted.mode)
            && (enabled == old.enabled || enabled == attempted.enabled),
        "The active setting has changed"
    );
    if let Some((before, after, pages)) = curve {
        let actual = table(l)?;
        // A matching target on an unsent page cannot be our write.
        ensure!(
            actual
                .chunks(32)
                .zip(before.chunks(32).zip(after.chunks(32)))
                .enumerate()
                .all(|(i, (now, (a, b)))| now == a || (i < pages && now == b)),
            "Another curve is now present"
        );
        if &actual != before {
            ensure!(mode == 3, "The curve is no longer active");
            put_table(l, &actual, before, Transfer::Restore { attempted: pages })?;
            ensure!(&table(l)? == before, "Curve recovery failed");
        }
    }
    if mode != old.mode {
        check_selection(l, enabled, mode)?;
        l.set(11, 17, 2, &[1, old.mode])?;
    }
    if enabled != old.enabled {
        check_selection(l, enabled, old.mode)?;
        l.set(11, 16, 2, &[1, u8::from(old.enabled)])?;
    }
    ensure!(
        dynamic(l, false, None)?.0 == old,
        "Sensitivity recovery failed"
    );
    Ok(())
}

fn apply(l: &mut Link, old: Dynamic, mut next: Dynamic) -> Result<()> {
    next.validate()?;
    // Use the exact bytes we will send for both comparisons. Interpolate
    // the handles once, including when the original curve is already active.
    let upload = if let (true, 3, Curve::Points(p)) = (next.enabled, next.mode, next.custom) {
        let bytes = p.samples()?;
        next.custom = Curve::OnDevice(fingerprint(&bytes));
        Some(bytes)
    } else {
        None
    };
    ensure!(!old.matches(next), "No change");
    let reuse = next.enabled && next.mode == 3 && upload.is_none();
    if reuse {
        ensure!(
            old.mode == 3 && old.custom == next.custom,
            "Select a custom template first"
        );
    }
    let (current, before) = dynamic(l, upload.is_some(), Some(old))?;
    ensure!(current == old, "Sensitivity changed. Refresh the device.");
    if reuse {
        ensure!(
            before.as_ref().is_some_and(valid),
            "Choose a template before enabling this curve"
        );
    }
    let curve = before.as_ref().zip(upload.as_ref()).filter(|(a, b)| a != b);
    gate(l, false)?;
    let mut attempted = old;
    let mut pages = 0;
    let result = (|| -> Result<()> {
        if next.enabled != old.enabled {
            l.set_tracked(MOUSE, (11, 16), &[1, u8::from(next.enabled)], || {
                attempted.enabled = next.enabled;
            })?;
        }
        if next.enabled {
            if next.mode != old.mode || curve.is_some() {
                check_selection(l, true, old.mode)?;
                l.set_tracked(MOUSE, (11, 17), &[1, next.mode], || {
                    attempted.mode = next.mode;
                })?;
            }
            if let Some((before, bytes)) = curve {
                put_table(l, before, bytes, Transfer::Upload(&mut pages))?;
            }
        }
        gate(l, false)?;
        let confirmed = dynamic(l, false, None)?.0;
        ensure!(confirmed.matches(next), "Sensitivity was not confirmed");
        Ok(())
    })();
    if let Err(error) = result {
        if attempted == old && pages == 0 {
            return Err(error);
        }
        if let Err(why) = restore(l, old, attempted, curve.map(|(a, b)| (a, b, pages))) {
            return Err(error.context(format!(
                "Could not verify recovery of the previous sensitivity. {why:#}"
            )));
        }
        return Err(error.context("Previous sensitivity restored"));
    }
    Ok(())
}

pub(super) fn change(l: &mut Link, control: Control, previous: Value, next: Value) -> Result<()> {
    gate(l, control == Control::Rotation)?;
    match (control, previous, next) {
        (Control::Dynamic, Value::Dynamic(before), Value::Dynamic(after)) => {
            apply(l, before, after)
        }
        (Control::Rotation, Value::Rotation(..), Value::Rotation(enabled, degrees))
            if (-44..=44).contains(&degrees) =>
        {
            ensure!(
                rotation(l)? == previous,
                "Rotation changed. Refresh the device."
            );
            l.set(11, 20, 3, &[1, u8::from(enabled), degrees as u8])?;
            ensure!(
                rotation(l)? == next,
                "Rotation was not confirmed. Refresh the device."
            );
            Ok(())
        }
        _ => bail!("Invalid sensor setting"),
    }
}

#[cfg(test)]
mod tests;
