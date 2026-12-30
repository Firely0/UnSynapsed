//! Per-device Windows replacement. Prefer UnSynapsed Controls. Existing
//! vendor installations can still use their own verified, empty table.
use super::super::Sample;
use super::accessory::{self, Input};
use super::{Listener, Plan, Result, ensure};
use anyhow::Context;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_VOLUME_DOWN,
    VK_VOLUME_UP,
};

mod endpoint;
pub(in crate::catalog::onboard::local) use endpoint::missing_wheel_filter;
pub use endpoint::{WindowsSupport, windows_support};
mod switches;
pub(super) use switches::Pad;
mod io;
#[cfg(test)]
mod tests;

type Entry = [u8; 0x124];
type Packet = [u8; 0x130];
const MOUSE: u32 = 2;
const VERTICAL: u16 = 0x0400;
const DETENT: i16 = 120;
const BATCHES: i16 = 10;

trait FilterPort {
    fn next(&mut self) -> std::io::Result<Option<Packet>>;
    fn entry(&self, index: usize) -> std::io::Result<Option<Entry>>;
    fn add(&self, entry: &Entry) -> std::io::Result<()>;
    fn remove(&self, entry: &Entry) -> std::io::Result<()>;
    fn enable(&self, enabled: bool) -> std::io::Result<()>;
}

fn registrations(plan: Plan) -> Vec<Entry> {
    let mut table = Vec::new();
    for sign in [1, -1] {
        // Switching out of standalone mode converts *both* directions to
        // scrolling. Restore the untouched direction as a volume step.
        if !plan.media && !plan.takes(sign) {
            continue;
        }
        for n in 1..=BATCHES {
            let delta = i16::from(sign) * n * DETENT;
            let mut entry = [0; size_of::<Entry>()];
            entry[4..8].copy_from_slice(&MOUSE.to_le_bytes());
            entry[12..14].copy_from_slice(&VERTICAL.to_le_bytes());
            entry[14..16].copy_from_slice(&delta.to_le_bytes());
            table.push(entry);
        }
    }
    table
}

struct Table<P: FilterPort> {
    port: P,
    ours: Vec<Entry>,
    enabled: bool,
}

impl<P: FilterPort> Table<P> {
    fn claim(port: P, plan: Plan) -> Result<Self> {
        Self::acquire(port, registrations(plan))
    }
    fn acquire(port: P, entries: Vec<Entry>) -> Result<Self> {
        ensure!(
            port.entry(0)?.is_none(),
            "Another controller has mappings for this device. Close it and try again."
        );
        let mut table = Self {
            port,
            ours: Vec::new(),
            enabled: false,
        };
        if let Err(e) = table.register(entries) {
            return Err(table.cleanup_error(e));
        }
        Ok(table)
    }

    fn cleanup_error(&mut self, e: anyhow::Error) -> anyhow::Error {
        match self.release() {
            Ok(()) => e,
            Err(cleanup) => e.context(format!(
                "Could not verify removal of input registrations. Reconnect the device. {cleanup:#}"
            )),
        }
    }

    fn register(&mut self, entries: Vec<Entry>) -> Result<()> {
        ensure!(!entries.is_empty(), "Select a direction");
        for entry in entries {
            // Include a possible timeout in the cleanup scope. An uncertain
            // add is removed only when a subsequent read finds our exact row.
            self.ours.push(entry);
            self.port.add(&entry)?;
        }
        self.verify()?;
        self.enabled = true;
        self.port.enable(true)?;
        ensure!(
            self.port.next()?.is_none(),
            "Release the controls before testing"
        );
        Ok(())
    }

    fn verify(&self) -> Result<()> {
        ensure!(
            self.matching_prefix()? == self.ours.len(),
            "Input registration was not confirmed"
        );
        Ok(())
    }

    fn matching_prefix(&self) -> Result<usize> {
        for i in 0..=self.ours.len() {
            let Some(entry) = self.port.entry(i)? else {
                return Ok(i);
            };
            ensure!(
                self.ours.get(i) == Some(&entry),
                "The device filter changed ownership. No entries were removed."
            );
        }
        anyhow::bail!("Unexpected device filter size")
    }

    fn release(&mut self) -> Result<()> {
        // There is no readback for the enable bit. Even if its acknowledgement
        // is lost, remove only verified rows and never repeat the write in Drop.
        let disabled = if std::mem::take(&mut self.enabled) {
            self.port.enable(false)
        } else {
            Ok(())
        };
        let cleared = self.clear_entries();
        self.ours.clear();
        match (disabled, cleared) {
            (Ok(()), result) => result,
            (Err(e), Ok(())) => Err(e.into()),
            (Err(e), Err(cleanup)) => Err(anyhow::Error::msg(format!("{e}\n{cleanup:#}"))),
        }
    }

    fn clear_entries(&self) -> Result<()> {
        if self.ours.is_empty() {
            return Ok(());
        }
        for index in (0..self.matching_prefix()?).rev() {
            // Continue after a lost acknowledgement only if the exact expected
            // prefix remains. Never retry the same removal on an uncertain table.
            if let Err(e) = self.port.remove(&self.ours[index])
                && self.matching_prefix()? != index
            {
                return Err(e.into());
            }
        }
        ensure!(
            self.port.entry(0)?.is_none(),
            "Input registrations were not cleared"
        );
        Ok(())
    }
}
impl<P: FilterPort> Drop for Table<P> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

fn turn(packet: &Packet) -> Result<i8> {
    let kind = u32::from_le_bytes(packet[8..12].try_into()?);
    let input = u32::from_le_bytes(packet[16..20].try_into()?);
    let unit = u16::from_le_bytes(packet[20..22].try_into()?);
    let flags = u16::from_le_bytes(packet[24..26].try_into()?);
    let delta = i16::from_le_bytes(packet[26..28].try_into()?);
    // Never interpret a notification, a paired mouse, or an unrelated
    // packet as approval for playback. The driver uses ABCD for a sibling.
    ensure!(
        kind == 2
            && input == MOUSE
            && unit != 0xabcd
            && flags == VERTICAL
            && delta != 0
            && delta.unsigned_abs() <= (DETENT * BATCHES) as u16
            && delta % DETENT == 0,
        "Unexpected wheel signal. Stopped replacement."
    );
    Ok(delta.signum() as i8)
}

fn volume(step: i8) -> Result<()> {
    let vk = if step > 0 {
        VK_VOLUME_UP
    } else {
        VK_VOLUME_DOWN
    };
    let events = [0, KEYEVENTF_KEYUP].map(|dw_flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: dw_flags,
                ..Default::default()
            },
        },
    });
    // SAFETY: a single volume press and release for the untouched direction.
    let n = unsafe { SendInput(2, events.as_ptr(), size_of::<INPUT>() as i32) };
    if n == 1 {
        unsafe {
            SendInput(1, &events[1], size_of::<INPUT>() as i32);
        }
    }
    ensure!(n == 2, "Windows blocked the other volume direction");
    Ok(())
}

pub(crate) fn check_desktop() -> Result<()> {
    ensure!(
        crate::foreground::interactive(),
        super::super::DesktopChanged
    );
    Ok(())
}

enum Backend {
    Direct(accessory::Session<io::Direct>),
    Existing(Table<io::Port>, Option<crate::catalog::units::Unit>),
}

impl Backend {
    fn open(
        pid: u16,
        mask: u32,
        legacy: impl FnOnce(io::Port) -> Result<Table<io::Port>>,
    ) -> Result<Self> {
        check_desktop()?;
        let route = endpoint::route(pid, mask)?;
        let unchanged = || -> Result<()> {
            ensure!(
                endpoint::route(pid, mask)? == route,
                "Input connection changed"
            );
            check_desktop()
        };
        match &route {
            endpoint::Route::Accessory(paths) => {
                let ports = paths.iter().map(|(source, path)| {
                    let port = io::Direct::open(path)
                        .context("Cannot open UnSynapsed Controls exclusively. Close other controllers and retry.")?;
                    Ok((*source, port))
                }).collect::<Result<_>>()?;
                unchanged()?;
                Ok(Self::Direct(accessory::Session::start(pid, mask, ports)?))
            }
            endpoint::Route::Existing { path, keypad } => {
                let port = io::Port::open(path)
                    .context("Cannot open the existing input filter exclusively. Close other controllers and retry.")?;
                unchanged()?;
                Ok(Self::Existing(legacy(port)?, *keypad))
            }
        }
    }

    fn finish(self) -> Result<()> {
        match self {
            Self::Direct(session) => session.finish(),
            Self::Existing(mut table, _) => table.release(),
        }
    }
}

pub(in crate::catalog::onboard::local) struct Capture {
    backend: Backend,
    plan: Plan,
}

impl Capture {
    pub(in crate::catalog::onboard::local) fn open(
        pid: u16,
        plan: Plan,
        listener: &mut Listener,
    ) -> Result<Self> {
        ensure!(
            listener.has_wheel(),
            "The keyboard has no separate USB wheel interface. Its normal controls are unchanged."
        );
        ensure!(
            super::super::raw_wheel::supported(pid),
            "Unsupported keyboard wheel"
        );
        let backend = Backend::open(pid, accessory::wheel_selection(plan), |port| {
            Table::claim(port, plan)
        })
        .context("Could not isolate this keyboard’s wheel")?;
        Ok(Self { backend, plan })
    }

    pub(in crate::catalog::onboard::local) fn finish(self) -> Result<()> {
        self.backend.finish()
    }

    pub(in crate::catalog::onboard::local) fn check(&self, sample: Sample<'_>) -> Result<()> {
        let raw = match sample {
            Sample::Pulse(n) => n,
            Sample::Media(n @ (-1 | 1)) => self.plan.convert(n),
            _ => return Ok(()),
        };
        ensure!(
            !self.plan.media && !self.plan.takes(raw),
            "Windows still received the original wheel action. Replacement stopped."
        );
        Ok(())
    }

    pub(in crate::catalog::onboard::local) fn drain(
        &mut self,
        mut send: impl FnMut(i8) -> Result<()>,
    ) -> Result<()> {
        let plan = self.plan;
        let mut deliver = |raw| {
            if plan.takes(raw) {
                send(raw)
            } else if plan.media {
                check_desktop()?;
                volume(plan.convert(raw))
            } else {
                anyhow::bail!("Unexpected direction from the wheel filter")
            }
        };
        match &mut self.backend {
            Backend::Direct(session) => session.drain(|event| {
                let Input::Rotation(raw) = event else {
                    anyhow::bail!("Unexpected keyboard wheel input");
                };
                deliver(raw)
            }),
            Backend::Existing(table, _) => {
                for _ in 0..32 {
                    let Some(packet) = table
                        .port
                        .next()
                        .context("Lost the existing wheel filter")?
                    else {
                        break;
                    };
                    let step = turn(&packet)?;
                    let delta = i16::from_le_bytes(packet[26..28].try_into()?);
                    for _ in 0..(delta.unsigned_abs() / DETENT as u16) {
                        deliver(step)?;
                    }
                }
                Ok(())
            }
        }
    }
}
