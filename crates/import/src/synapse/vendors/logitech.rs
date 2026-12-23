//! Logitech G HUB stores JSON cards in its settings database. Older Gaming
//! Software profiles are Cassandra XML. Decode each macro as a unit so an
//! unsupported action cannot turn the remaining rows into a different macro.
mod ghub;
mod lgs;

use crate::{
    bindings::{Sequence, Step, key_name},
    synapse::{mouse, multimedia},
};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

pub(super) fn read_database(
    db: &rusqlite::Connection,
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    let mut batch = Batch::default();
    if !ghub::database(db, &mut batch)? {
        return Ok(None);
    }
    warnings.extend(batch.warnings);
    Ok(Some(batch.macros))
}

pub(super) fn parse(
    name: &str,
    bytes: &[u8],
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Sequence>>> {
    let mut batch = Batch::default();
    let matched = if let Ok(text) = std::str::from_utf8(bytes) {
        match text.trim_start().as_bytes().first() {
            Some(b'{' | b'[') => ghub::document(text, &mut batch)?,
            Some(b'<') => lgs::document(name, text, &mut batch)?,
            _ => false,
        }
    } else {
        false
    };
    if !matched {
        return Ok(None);
    }
    warnings.extend(batch.warnings);
    Ok(Some(batch.macros))
}

#[derive(Default)]
struct Batch {
    macros: Vec<Sequence>,
    warnings: Vec<String>,
    count: usize,
    rows: usize,
}

impl Batch {
    fn record(&mut self, name: &str, read: impl FnOnce(&mut Timeline) -> Result<()>) -> Result<()> {
        self.count += 1;
        ensure!(self.count <= 4096, "Too many Logitech macros");
        if name.trim().is_empty() || name.len() > 99 || name.contains('\0') {
            self.warnings.push(format!(
                "Skipped Logitech macro {} with an invalid name.",
                self.count
            ));
            return Ok(());
        }
        let mut timeline = Timeline::default();
        let result = read(&mut timeline);
        // Count failed conversions too. A short XML command can expand into
        // thousands of wheel movements or delayed text rows.
        self.rows += timeline.steps.len();
        ensure!(self.rows <= 500_000, "Too many Logitech macro rows");
        let Timeline {
            steps,
            keys,
            buttons,
            media,
            notes,
        } = timeline;
        let seq = Sequence {
            name: name.to_owned(),
            steps,
        };
        let checked = result.and_then(|_| {
            ensure!(!seq.steps.is_empty(), "empty macro");
            ensure!(
                keys.is_empty() && buttons == 0,
                "unreleased key or mouse button"
            );
            media.idle()?;
            seq.validate_structure()
        });
        if let Err(reason) = checked {
            self.warnings
                .push(format!("Skipped Logitech macro “{name}” · {reason}"));
        } else {
            for note in notes {
                self.warnings
                    .push(format!("Logitech macro “{name}” · {note}"));
            }
            self.macros.push(seq);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Timeline {
    steps: Vec<Step>,
    keys: BTreeSet<u8>,
    buttons: u8,
    media: multimedia::Press,
    notes: BTreeSet<&'static str>,
}

impl Timeline {
    fn push(&mut self, step: Step) -> Result<()> {
        ensure!(self.steps.len() < 100_000, "too many rows");
        self.steps.push(step);
        Ok(())
    }

    fn key(&mut self, key: u8, down: bool) -> Result<()> {
        ensure!(key_name(key) != "?", "unsupported keyboard usage");
        if down {
            ensure!(self.keys.insert(key), "duplicate key press");
            self.push(Step::Down(key))
        } else {
            ensure!(self.keys.remove(&key), "missing key press");
            self.push(Step::Up(key))
        }
    }

    fn chord(&mut self, key: u8, modifiers: &[u8]) -> Result<()> {
        for &m in modifiers {
            ensure!((224..=231).contains(&m), "unknown keyboard modifier");
            self.key(m, true)?;
        }
        self.key(key, true)?;
        self.key(key, false)?;
        for &m in modifiers.iter().rev() {
            self.key(m, false)?;
        }
        Ok(())
    }

    fn button(&mut self, button: u8, down: bool) -> Result<()> {
        let step = mouse(&mut self.buttons, button, down)?;
        self.push(step)
    }

    fn click(&mut self, button: u8) -> Result<()> {
        self.button(button, true)?;
        self.button(button, false)
    }

    fn double_click(&mut self) -> Result<()> {
        ensure!(self.buttons & 1 == 0, "left button already held");
        self.push(Step::DoubleClick(true))?;
        self.push(Step::DoubleClick(false))
    }

    fn media(&mut self, usage: &str, down: bool) -> Result<()> {
        let code = match usage {
            "PLAY_PAUSE" | "playpause" | "MEDIA_PLAY_PAUSE" => 0xcd,
            "STOP" | "stop" | "MEDIA_STOP" => 0xb7,
            "PREVIOUS_TRACK" | "previoustrack" | "MEDIA_PREV_TRACK" => 0xb6,
            "NEXT_TRACK" | "nexttrack" | "MEDIA_NEXT_TRACK" => 0xb5,
            "VOLUME_UP" | "volumeup" => 0xe9,
            "VOLUME_DOWN" | "volumedown" => 0xea,
            "MUTE" | "mute" | "VOLUME_MUTE" => 0xe2,
            "CALCULATOR" => 0x192,
            "MAIL" => 0x18a,
            _ => anyhow::bail!("unsupported media key"),
        };
        let step = self.media.event(code, down)?;
        self.push(step)
    }

    fn media_tap(&mut self, usage: &str) -> Result<()> {
        self.media(usage, true)?;
        self.media(usage, false)
    }

    fn launch(&mut self, target: &str) -> Result<()> {
        ensure!(
            !target.trim().is_empty() && target.len() <= Sequence::MAX_TEXT_BYTES,
            "invalid launch target"
        );
        self.push(Step::Launch {
            website: target.starts_with("https://") || target.starts_with("http://"),
            target: target.to_owned(),
        })
    }

    fn toggle(&mut self) {
        self.notes
            .insert("Choose “Toggle continuous playback” when assigning this macro.");
    }
}

#[cfg(test)]
mod tests;
