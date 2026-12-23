//! Engine 2.9.2014 uses little-endian BinaryWriter records, not GG JSON.
//! In the shipped SS.db more than 32,000 rows are factory bindings. Its
//! ActionState enum distinguishes Hidden (0), Default (1) and User (2).
use super::{
    Inputs, Library, Step,
    database::{columns, has},
};
use crate::bindings::MacroPart;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;

pub(super) fn read(
    db: &Connection,
    library: &mut Library,
    warnings: &mut Vec<String>,
) -> Result<bool> {
    if !has(&columns(db, "DBInfo")?, &["Version"])
        || !has(
            &columns(db, "DeviceActions")?,
            &["ActionID", "DeviceID", "State", "Name", "Actions"],
        )
    {
        return Ok(false);
    }
    for (table, required, select) in [
        (
            "DeviceActions",
            &["State", "Name", "Actions"][..],
            "SELECT Name, Actions FROM main.DeviceActions WHERE State=2",
        ),
        (
            "ProfileActions",
            &["State", "Name", "Actions"],
            "SELECT Name, Actions FROM main.ProfileActions WHERE State=2",
        ),
        (
            "HotKeyActions",
            &["Name", "Actions"],
            "SELECT Name, Actions FROM main.HotKeyActions",
        ),
        (
            "CustomTriggers",
            &["Name", "Action", "ProfileID"],
            "SELECT Name, Action FROM main.CustomTriggers
             WHERE ProfileID IN (SELECT id FROM main.Profiles WHERE State=2)",
        ),
    ] {
        if !has(&columns(db, table)?, required)
            || (table == "CustomTriggers" && !has(&columns(db, "Profiles")?, &["id", "State"]))
        {
            continue;
        }
        let mut query = db.prepare(select)?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let name = row.get_ref(0)?.as_str().unwrap_or_default();
            let steps = row
                .get_ref(1)?
                .as_blob()
                .context("Expected Engine 2 actions")
                .and_then(actions);
            library.record(name, steps, warnings)?;
        }
    }
    Ok(true)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (data, rest) = self
            .0
            .split_at_checked(n)
            .context("Truncated Engine 2 macro")?;
        self.0 = rest;
        Ok(data)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn flag(&mut self) -> Result<bool> {
        match self.take(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => bail!("Invalid action flag"),
        }
    }

    fn text(&mut self) -> Result<&'a str> {
        // .NET BinaryWriter prefixes UTF-8 with a 7-bit encoded byte count.
        let mut n = 0;
        for shift in [0, 7, 14] {
            let byte = self.take(1)?[0];
            n |= usize::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(std::str::from_utf8(self.take(n)?)?);
            }
        }
        bail!("Engine 2 text too long")
    }

    fn delta(&mut self) -> Result<i32> {
        let delta = f64::from_le_bytes(self.take(8)?.try_into()?);
        ensure!(
            (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&delta),
            "Invalid mouse delta"
        );
        Ok(delta as i32)
    }
}

#[derive(Default)]
struct Timeline {
    inputs: Inputs,
    steps: Vec<Step>,
    x: i32,
    y: i32,
}

impl Timeline {
    fn list(&mut self, reader: &mut Reader<'_>, nested: bool) -> Result<()> {
        ensure!(reader.u16()? == 0x7b83, "Unknown action list");
        let count = reader.u32()? as usize;
        ensure!(
            count <= 100_000usize.saturating_sub(self.steps.len()),
            "Too many macro events"
        );
        for _ in 0..count {
            let kind = reader.u16()?;
            ensure!(
                !reader.flag()?,
                "Simultaneous Engine 2 actions are unsupported"
            );
            reader.text()?; // display label, not the HID usage
            let action = match kind {
                1 => {
                    let code = i64::from(reader.u32()?);
                    self.inputs.edge(reader.u32()?, code, reader.flag()?)?
                }
                2 => Step::Delay(reader.u32()?),
                3 => {
                    let target = reader.text()?;
                    ensure!(!target.is_empty(), "Missing launch target");
                    Step::Launch {
                        website: target.starts_with("https://") || target.starts_with("http://"),
                        target: target.to_owned(),
                    }
                }
                4 => bail!("Device-driven repeat has no fixed loop count"),
                6 => {
                    self.x = self
                        .x
                        .checked_add(reader.delta()?)
                        .context("Mouse X overflow")?;
                    self.y = self
                        .y
                        .checked_add(reader.delta()?)
                        .context("Mouse Y overflow")?;
                    Step::Offset(self.x, self.y)
                }
                9 if !nested => {
                    let text = reader.text()?;
                    let before = reader.u32()? as usize;
                    let before = reader.take(before)?;
                    let after = reader.u32()? as usize;
                    let after = reader.take(after)?;
                    // Engine inserts this gap on each side of a paste.
                    let delay = reader.u32()?.max(1);
                    ensure!(delay <= i32::MAX as u32, "Invalid paste delay");
                    self.clipboard_keys(before)?;
                    self.steps.extend([
                        Step::Delay(delay),
                        Step::Text(text.to_owned()),
                        Step::Delay(delay),
                    ]);
                    self.clipboard_keys(after)?;
                    continue;
                }
                _ => bail!("Unsupported Engine 2 action {kind}"),
            };
            self.steps.push(action);
        }
        Ok(())
    }

    fn clipboard_keys(&mut self, bytes: &[u8]) -> Result<()> {
        let mut reader = Reader(bytes);
        self.list(&mut reader, true)?;
        ensure!(reader.0.is_empty(), "Unexpected clipboard data");
        Ok(())
    }
}

fn actions(bytes: &[u8]) -> Result<Vec<Step>> {
    let mut reader = Reader(bytes);
    let mut timeline = Timeline::default();
    if bytes.starts_with(&0x7b83u16.to_le_bytes()) {
        timeline.list(&mut reader, false)?;
    } else {
        let header = reader.u16()?;
        ensure!(matches!(header, 0x6f6f | 0x6f70), "Invalid Engine 2 header");
        let sections = reader.u32()?;
        ensure!(matches!(sections, 1 | 2), "Invalid Engine 2 sections");
        for index in 0..sections {
            match (sections, index, reader.u32()?) {
                (1, 0, 1 | 3) => {}
                (2, 0, 1) => timeline.steps.push(Step::Part(MacroPart::Press)),
                (2, 1, 2) => timeline
                    .steps
                    .extend([Step::Part(MacroPart::Hold), Step::Part(MacroPart::Release)]),
                _ => bail!("Unexpected press/release order"),
            }
            timeline.list(&mut reader, false)?;
        }
        if header == 0x6f70 {
            reader.u32()?; // last editor tab
        }
    }
    ensure!(
        reader.0.is_empty(),
        "Unexpected bytes after Engine 2 actions"
    );
    timeline.inputs.idle()?;
    Ok(timeline.steps)
}
