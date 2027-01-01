//! The original full-size BlackWidows can send M1–M5 as F13–F17.
//! Linux drivers/hid/hid-razer.c documents the mode 2 feature report on
//! interface 2. OpenRazer razerkbd_driver.c reads 00:84 on the keyboard's
//! control interface. Some firmware also changes Fn while in this mode.
use super::{Command, Health, Host, Link, Modes, TIMEOUT, Temporary};
use crate::foreground::Target;
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::{Arc, Mutex, Weak},
    time::Instant,
};

/// This mode changes all five physical keys, even when just one is assigned.
pub const FIRST: u8 = 104;
pub const USAGES: std::ops::RangeInclusive<u8> = FIRST..=108;

pub fn supports(pid: u16) -> bool {
    matches!(pid, 0x011a | 0x011b)
}

/// Foreground polling runs on the UI thread. Queue both edges on the same
/// worker so rapid focus changes never wait on USB or release a newer lease.
pub struct Guard {
    host: Host,
    pid: u16,
    health: Health,
    active: Arc<()>,
}
impl Host {
    pub fn legacy_keys(&self, pid: u16, target: &Target) -> Result<Guard> {
        ensure!(supports(pid), "No macro keys on this keyboard");
        let guard = Guard {
            host: self.clone(),
            pid,
            health: Arc::new(Mutex::new(Ok(Instant::now()))),
            active: Arc::new(()),
        };
        guard.queue(Some((
            target.clone(),
            Arc::downgrade(&guard.active),
            Instant::now() + TIMEOUT,
        )))?;
        Ok(guard)
    }
}
impl Guard {
    fn queue(&self, start: Option<(Target, Weak<()>, Instant)>) -> Result<()> {
        let request = Request {
            pid: self.pid,
            health: self.health.clone(),
            start,
        };
        self.host.send(Command::Legacy(request))
    }
    pub fn check(&self) -> Result<()> {
        super::check_health(&self.health)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.queue(None);
    }
}

pub struct Request {
    pid: u16,
    health: Health,
    start: Option<(Target, Weak<()>, Instant)>,
}
impl Request {
    pub(super) fn process(self, modes: &mut Modes, pairing: bool) -> Option<String> {
        let Self { pid, health, start } = self;
        let Some((target, owner, deadline)) = start else {
            if modes
                .0
                .get(&pid)
                .is_some_and(|(_, active)| Arc::ptr_eq(active, &health))
                && let Some((mut lease, _)) = modes.0.remove(&pid)
                && let Err(e) = lease.finish()
            {
                return Some(super::restore_error(pid, &e));
            }
            return None;
        };
        if owner.strong_count() == 0 {
            return None;
        }
        let focused = || owner.strong_count() != 0 && Instant::now() < deadline && target.focused();
        let begin = || -> Result<Keys> {
            ensure!(!pairing, "Finish pairing before enabling M1–M5");
            ensure!(
                !modes.0.contains_key(&pid),
                "The keyboard is already in use"
            );
            ensure!(focused(), "The focused keyboard mapping expired");
            let (keys, initial) = open(pid)?;
            keys.enter(&initial, focused())
        };
        match begin() {
            Ok(keys) => {
                let mut lease = Temporary::Legacy(keys);
                if focused() {
                    *health.lock().unwrap_or_else(|e| e.into_inner()) = Ok(Instant::now());
                    modes.0.insert(pid, (lease, health));
                } else {
                    *health.lock().unwrap_or_else(|e| e.into_inner()) =
                        Err("The focused keyboard mapping expired".into());
                    if let Err(e) = lease.finish() {
                        return Some(super::restore_error(pid, &e));
                    }
                }
            }
            Err(e) => {
                *health.lock().unwrap_or_else(|e| e.into_inner()) =
                    Err(format!("Could not enable M1–M5. {e:#}"));
            }
        }
        None
    }
}

// Probe only with GET. Once a keyboard replies, keep that exact handle for
// all mode changes, including restoration on disconnect or application exit.
fn open(pid: u16) -> Result<(Keys, Vec<u8>)> {
    ensure!(supports(pid), "Unsupported keyboard");
    let probe = |index, usage| {
        let io = crate::link::open_interface(pid, index, usage)?;
        Keys::probe(Link { pid, io })
    };
    probe(2, Some((1, 2))).or_else(|first| {
        probe(1, None)
            .with_context(|| format!("Cannot read keyboard mode over interface 2 ({first:#}) or 1"))
    })
}
fn read(link: &mut Link, tx: u8) -> Result<Vec<u8>> {
    link.request(tx, 0, 0x84, 2, &[])
}
pub(super) struct Keys {
    link: Link,
    tx: u8,
    restore: bool,
}
impl Keys {
    pub(super) fn probe(mut link: Link) -> Result<(Self, Vec<u8>)> {
        ensure!(supports(link.pid), "Unsupported keyboard");
        let (tx, initial) = read(&mut link, 0xff)
            .map(|data| (0xff, data))
            .or_else(|_| read(&mut link, 0).map(|data| (0, data)))?;
        Ok((
            Self {
                link,
                tx,
                restore: false,
            },
            initial,
        ))
    }
    pub(super) fn enter(mut self, initial: &[u8], active: bool) -> Result<Self> {
        ensure!(active, "The focused keyboard mapping expired");
        self.restore = match initial {
            [0, 0] => true,
            [2, 0] => false,
            _ => bail!("Unknown keyboard mode. Close other keyboard controllers first."),
        };
        if self.restore
            && let Err(e) = self.set(2)
        {
            if let Err(restore) = self.finish() {
                bail!(
                    "{e:#}. Could not confirm the original keyboard mode. Reconnect the keyboard. {restore:#}"
                );
            }
            return Err(e);
        }
        Ok(self)
    }
    fn set(&mut self, mode: u8) -> Result<()> {
        // The legacy SET may have no acknowledgement. Send it exactly once
        // and require an independent, validated GET on the same interface.
        let ack = self.link.request(0, 0, 4, 2, &[mode, 0]);
        let tx = self.tx;
        self.link
            .confirm(|link| Ok(read(link, tx)? == [mode, 0]), "Keyboard mode")
            .with_context(|| match ack {
                Err(e) => format!("Keyboard mode was not acknowledged. {e:#}"),
                Ok(_) => "Could not verify keyboard mode".into(),
            })
    }
    pub(super) fn verify(&mut self) -> Result<()> {
        if read(&mut self.link, self.tx)? != [2, 0] {
            // A different controller might re-enable mode 2 before the
            // foreground session stops. That later change is not ours.
            self.restore = false;
            bail!("The keyboard left M1–M5 mode");
        }
        Ok(())
    }
    pub(super) fn finish(&mut self) -> Result<()> {
        if std::mem::take(&mut self.restore) {
            match read(&mut self.link, self.tx)?.as_slice() {
                [2, 0] => self.set(0)?,
                [0, 0] => (),
                _ => {
                    bail!("Another controller changed keyboard mode. Its setting was left intact.")
                }
            }
        }
        Ok(())
    }
}
