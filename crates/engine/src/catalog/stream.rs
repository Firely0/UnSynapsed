//! Razer Stream Controller and Stream Controller X. The USB serial protocol
//! acknowledges a brightness command but has no brightness getter. Follow
//! mode and profile selection belong to the desktop Loupedeck process.
use super::{Change, Control, Readings, Value};
use anyhow::{Result, ensure};

#[cfg(windows)]
pub mod companion;

// A local profile request and a direct serial transaction must not race.
// The OS keeps the actual serial handle exclusive across processes.
#[cfg(windows)]
static ACTIVITY: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn known(pid: u16) -> bool {
    matches!(pid, 0x0d06 | 0x0d09)
}

pub(super) struct Session {
    pid: u16,
    // Only retained until the next action or disconnect. Never expose the
    // serial to the UI, an error message, logs or saved settings.
    identity: protocol::Identity,
}

fn with_port<T>(pid: u16, run: impl FnOnce(&mut std::fs::File, u8) -> Result<T>) -> Result<T> {
    use anyhow::Context;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
        time::Duration,
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    ensure!(known(pid), "Stream Controller unavailable");
    #[cfg(windows)]
    let _owner = ACTIVITY
        .try_lock()
        .ok()
        .context("The Stream Controller is busy. Try again.")?;
    super::serial::with(pid, |port| {
        thread::sleep(Duration::from_millis(100));
        // Each exchange uses up to three consecutive transaction IDs in 2..=30.
        let first = 2 + (NEXT.fetch_add(1, Ordering::Relaxed) % 27) as u8;
        run(port, first)
    })
    .context("Cannot access the Stream Controller. Close Loupedeck and check permissions")
}

pub(super) fn firmware(pid: u16) -> Result<[u8; 3]> {
    with_port(pid, protocol::firmware)
}

fn connect(pid: u16, edit: Option<(&protocol::Identity, u8)>) -> Result<protocol::Identity> {
    with_port(pid, |port, first| protocol::exchange(port, first, edit))
}

pub(super) fn open(pid: u16) -> Result<(Session, Readings)> {
    let session = Session {
        pid,
        identity: connect(pid, None)?,
    };
    let rows = session.readings();
    Ok((session, rows))
}

impl Session {
    pub(super) fn pid(&self) -> u16 {
        self.pid
    }

    fn readings(&self) -> Readings {
        vec![
            (
                Control::StreamFirmware,
                Ok(Value::StreamFirmware(self.identity.firmware())),
            ),
            (Control::StreamBrightness, Ok(Value::StreamLevel(None))),
        ]
    }

    fn level(&self, change: Change) -> Result<u8> {
        ensure!(
            known(self.pid) && change.pid == self.pid,
            "Wrong Stream Controller"
        );
        let (
            Control::StreamBrightness,
            Value::StreamLevel(None),
            Value::StreamLevel(Some(n @ 1..=10)),
        ) = (change.control, change.previous, change.next)
        else {
            anyhow::bail!("Choose a Stream Controller brightness from 1 to 10")
        };
        Ok(n)
    }

    pub(super) fn apply(self, change: Change) -> Result<()> {
        let level = self.level(change)?;
        connect(self.pid, Some((&self.identity, level)))?;
        Ok(())
    }
}

mod protocol;
