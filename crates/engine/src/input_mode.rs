//! Temporary device modes for controls mapped by the host. The hardware
//! worker owns each original link. Stop never reopens a device by PID.
pub mod legacy;
#[cfg(windows)]
use crate::catalog::units::{self, Unit};
use crate::{
    catalog::{
        PRODUCTS,
        onboard::{
            self,
            actuation::travel,
            cooling,
            inputs::{self, Route},
            joystick,
        },
    },
    link::Link,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Pod(crate::catalog::ble::pod::InputId),
    Buttons {
        special: bool,
        media_wheel: bool,
    },
    Stick {
        eight: bool,
    },
    Cooling(cooling::Buttons),
    Travel(travel::Selection),
    /// The Tartarus V2 reports its keys on the boot keyboard interface in
    /// standalone mode, out of reach of the Windows input filter.
    #[cfg(windows)]
    Keypad(Unit),
}

// USB reads stay on the hardware thread. A slow/disconnected control
// endpoint must not delay key releases on the listener thread.
type Health = Arc<Mutex<Result<Instant, String>>>;
const TIMEOUT: Duration = Duration::from_secs(5);

pub enum Command {
    Change(Change),
    Legacy(legacy::Request),
}
pub struct Change {
    pid: u16,
    start: Option<(Mode, Health)>,
    deadline: Instant,
    reply: SyncSender<Result<()>>,
}

// Preserve the typed failure for the listener. If it timed out while
// the worker was restoring the mode, report the error through the UI.
fn reply_change(reply: SyncSender<Result<()>>, result: Result<()>) -> Option<String> {
    match reply.send(result) {
        Err(std::sync::mpsc::SendError(Err(e))) => Some(format!("{e:#}")),
        _ => None,
    }
}

/// Queues a command on the thread that owns the device links. The sender
/// returns false once that thread has stopped.
#[derive(Clone)]
pub struct Host(Arc<dyn Fn(Command) -> bool + Send + Sync>);
impl Host {
    pub fn new(queue: impl Fn(Command) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(queue))
    }
    fn send(&self, cmd: Command) -> Result<()> {
        ensure!((self.0)(cmd), "Device worker stopped");
        Ok(())
    }
    fn change(&self, pid: u16, start: Option<(Mode, Health)>) -> Result<()> {
        let (reply, rx) = sync_channel(0);
        let deadline = Instant::now() + TIMEOUT;
        self.send(Command::Change(Change {
            pid,
            start,
            deadline,
            reply,
        }))?;
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("Device mode did not respond")?
    }
    pub fn enter(&self, pid: u16, mode: Mode) -> Result<Guard> {
        let health = Arc::new(Mutex::new(Ok(Instant::now())));
        self.change(pid, Some((mode, health.clone())))?;
        Ok(Guard {
            host: Some(self.clone()),
            pid,
            health,
        })
    }
}
pub struct Guard {
    host: Option<Host>,
    pid: u16,
    health: Health,
}
impl Guard {
    pub fn check(&self) -> Result<()> {
        check_health(&self.health)
    }
    pub fn finish(&mut self) -> Result<()> {
        if let Some(host) = self.host.take() {
            host.change(self.pid, None)?;
        }
        Ok(())
    }
}
fn check_health(health: &Health) -> Result<()> {
    let checked = health.lock().unwrap_or_else(|e| e.into_inner());
    match &*checked {
        Ok(last) if last.elapsed() < TIMEOUT => Ok(()),
        Ok(_) => bail!("Lost contact with the device. Test replacement again."),
        Err(msg) => bail!("Replacement stopped. {msg}"),
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

enum Temporary {
    Pod(crate::catalog::ble::pod::Playback),
    Device(Driver),
    Legacy(legacy::Keys),
    Cooling {
        link: Link,
        buttons: cooling::Buttons,
        changed: cooling::Buttons,
    },
}
impl Temporary {
    fn enter(mut link: Link, mode: Mode, deadline: Instant) -> Result<Self> {
        if let Mode::Cooling(buttons) = mode {
            let p = PRODUCTS.get(&link.pid).context("Unknown device")?;
            ensure!(
                cooling::supported(link.pid)
                    && buttons.iter().all(|button| p
                        .layout()
                        .buttons
                        .iter()
                        .any(|b| b.editable(p)
                            && inputs::route(p, b) == Some(Route::Cooling(button)))),
                "Unsupported cooling pad"
            );
            let mut changed = cooling::Buttons::default();
            if let Err(e) = buttons.enter(&mut link, deadline, &mut changed) {
                if let Err(restore) = changed.restore(&mut link) {
                    bail!("{e:#}. Could not restore the original buttons. {restore:#}")
                }
                return Err(e);
            }
            Ok(Self::Cooling {
                link,
                buttons,
                changed,
            })
        } else {
            Driver::enter(link, mode, deadline).map(Self::Device)
        }
    }
    fn verify(&mut self) -> Result<()> {
        match self {
            Self::Device(d) => d.verify(),
            Self::Legacy(keys) => keys.verify(),
            Self::Pod(session) => session.verify(),
            Self::Cooling { link, buttons, .. } => buttons.verify(link),
        }
    }
    fn finish(&mut self) -> Result<()> {
        match self {
            Self::Device(d) => d.finish(),
            Self::Legacy(keys) => keys.finish(),
            Self::Pod(session) => session.finish(),
            Self::Cooling { link, changed, .. } => changed.restore(link),
        }
    }
}

struct Driver {
    link: Link,
    tx: u8,
    restore_driver: bool,
    travel: Option<travel::Source>,
    // (original state, tested state). An existing digital mapping can
    // be borrowed, but a later change by another controller is never undone.
    stick: Option<(joystick::State, joystick::State)>,
}
impl Driver {
    fn enter(mut link: Link, mode: Mode, deadline: Instant) -> Result<Self> {
        let p = PRODUCTS.get(&link.pid).context("Unknown device")?;
        let tx = match mode {
            Mode::Travel(_) if link.pid == 0x244 => 1,
            #[cfg(windows)]
            Mode::Keypad(_) => 0x1f,
            _ => inputs::mode_tx(link.pid).context("Unknown input protocol")?,
        };
        let mut routes = p
            .layout()
            .buttons
            .iter()
            .filter_map(|b| inputs::route(p, b));
        match mode {
            Mode::Pod(_) => bail!("The Control Pod requires a paired Bluetooth connection"),
            Mode::Travel(_) => {}
            #[cfg(windows)]
            Mode::Keypad(unit) => ensure!(
                link.pid == 0x022b && unit.pid == link.pid && !unit.bluetooth,
                "Unsupported keypad"
            ),
            Mode::Cooling(_) => bail!("Cooling pads only use individual button modes"),
            Mode::Buttons {
                special,
                media_wheel,
            } => {
                ensure!(
                    (special || media_wheel) && (!media_wheel || p.family == "Keyboard"),
                    "Unknown input control"
                );
                ensure!(
                    !special || routes.clone().any(|r| r == Route::Special),
                    "No supported special key"
                );
                ensure!(
                    !media_wheel || routes.any(|r| matches!(r, Route::Volume(_))),
                    "No supported volume wheel"
                );
            }
            Mode::Stick { eight } => ensure!(
                link.pid == joystick::PID
                    && p.family == "Keypad"
                    && routes.any(|r| r == Route::Stick(eight)),
                "Unsupported thumbstick interface"
            ),
        }
        let driver = onboard::driver_mode(&mut link, tx)?;
        ensure!(
            !(driver
                && matches!(
                    mode,
                    Mode::Buttons {
                        media_wheel: true,
                        ..
                    }
                )),
            "This keyboard already uses software mode and still sends volume keys. Cannot isolate the wheel."
        );
        let travel = if let Mode::Travel(keys) = mode {
            ensure!(!driver, "The keyboard is already in software mode");
            Some(travel::Source::read(&mut link, keys)?)
        } else {
            None
        };
        let mut lease = Self {
            travel,
            link,
            tx,
            restore_driver: false,
            stick: None,
        };
        let stick = if let Mode::Stick { eight } = mode {
            let original = joystick::read(&mut lease.link)?;
            ensure!(
                original.mode().is_some(),
                "Mixed thumbstick mode. Review the keypad settings first."
            );
            Some((original, if eight { 2 } else { 1 }))
        } else {
            None
        };
        ensure!(
            Instant::now() < deadline,
            "Input setup timed out before the mode change"
        );
        let mut setup = || -> Result<()> {
            if !driver {
                // A lost acknowledgement can still mean the mode changed.
                lease.restore_driver = true;
                lease.set(true)?;
            }
            if let Some((original, target)) = stick {
                ensure!(Instant::now() < deadline, "Thumbstick setup timed out");
                let tested = original.apply(&mut lease.link, target)?;
                lease.stick = Some((original, tested));
            }
            lease.verify()
        };
        if let Err(e) = setup() {
            if let Err(restore) = lease.finish() {
                bail!("{e:#}. Could not restore the original mode. {restore:#}")
            }
            return Err(e);
        }
        Ok(lease)
    }
    fn set(&mut self, driver: bool) -> Result<()> {
        let tx = self.tx;
        if let Err(e) = self
            .link
            .request(tx, 0, 4, 2, &[if driver { 3 } else { 0 }, 0])
        {
            // A timed-out restoration can still have succeeded. Read the
            // original link once without sending a second mode change.
            if !driver && matches!(onboard::driver_mode(&mut self.link, tx), Ok(false)) {
                return Ok(());
            }
            return Err(e);
        }
        self.link.confirm(
            |l| Ok(onboard::driver_mode(l, tx)? == driver),
            "Device mode",
        )
    }
    fn verify(&mut self) -> Result<()> {
        if !onboard::driver_mode(&mut self.link, self.tx)? {
            // A later return to software mode belongs to another controller.
            // A missing reply still requires a fresh read at cleanup.
            self.restore_driver = false;
            bail!("The device left software mode.");
        }
        if let Some(source) = &self.travel {
            source.check(&mut self.link, true)?;
        }
        if let Some((_, tested)) = self.stick {
            ensure!(
                joystick::read(&mut self.link)? == tested,
                "The thumbstick mode changed."
            );
        }
        Ok(())
    }
    fn restore_stick(&mut self) -> Result<()> {
        if let Some((original, tested)) = self.stick.take().filter(|(o, t)| o != t) {
            let now = joystick::read(&mut self.link)?;
            if now != original {
                ensure!(
                    now == tested,
                    "Another controller changed the thumbstick. Its setting was left intact."
                );
                now.apply(
                    &mut self.link,
                    original
                        .mode()
                        .context("Unknown original thumbstick mode")?,
                )?;
            }
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        let stick = self.restore_stick();
        // Drop is a fallback for abandoned leases, never a second attempt
        // after an explicit restoration failed or another owner took over.
        if std::mem::take(&mut self.restore_driver)
            && onboard::driver_mode(&mut self.link, self.tx)?
        {
            self.set(false)?;
        }
        stick
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// The input filter lives on the listener thread. Pin the worker's control
/// link to that same USB arrival, even in a single-device workspace.
#[cfg(windows)]
fn keypad_link(
    pid: u16,
    unit: Unit,
    mut current: impl FnMut(u16) -> Result<Unit>,
    open: impl FnOnce() -> Result<Link>,
) -> Result<Link> {
    ensure!(
        pid == 0x022b && unit.pid == pid && !unit.bluetooth,
        "Unsupported keypad"
    );
    ensure!(current(pid)? == unit, "Input connection changed");
    let link = units::Scope::Device(unit).run(open)?;
    ensure!(
        link.pid == pid && current(pid)? == unit,
        "Input connection changed"
    );
    Ok(link)
}

#[derive(Default)]
pub struct Modes(BTreeMap<u16, (Temporary, Health)>);
impl Modes {
    pub fn tick(&mut self) {
        for (lease, health) in self.0.values_mut() {
            if health.lock().unwrap_or_else(|e| e.into_inner()).is_err() {
                continue;
            }
            let result = lease
                .verify()
                .map(|_| Instant::now())
                .map_err(|e| format!("{e:#}"));
            *health.lock().unwrap_or_else(|e| e.into_inner()) = result;
        }
    }
    /// The listener owns the device until its temporary mode is released,
    /// including the interval between a failed health check and cleanup.
    pub fn held(&self) -> impl Iterator<Item = u16> + '_ {
        self.0.keys().copied()
    }
    pub fn process(&mut self, cmd: Command, pairing: bool) -> Option<String> {
        let cmd = match cmd {
            Command::Change(cmd) => cmd,
            Command::Legacy(cmd) => return cmd.process(self, pairing),
        };
        let pid = cmd.pid;
        if let Some((mode, health)) = cmd.start {
            let start = || -> Result<Temporary> {
                ensure!(Instant::now() < cmd.deadline, "Input setup request expired");
                ensure!(!pairing, "Finish pairing before testing replacement");
                ensure!(
                    !self.0.contains_key(&pid),
                    "Stop the other replacement test first"
                );
                if let Mode::Pod(container) = mode {
                    ensure!(pid == onboard::pod::PID, "Wrong Control Pod interface");
                    return crate::catalog::ble::pod::Playback::start(container, cmd.deadline)
                        .map(Temporary::Pod);
                }
                let open = || {
                    PRODUCTS
                        .get(&pid)
                        .context("Unknown device")?
                        .open_controls()
                };
                #[cfg(windows)]
                if let Mode::Keypad(unit) = mode {
                    let link = keypad_link(pid, unit, units::unique_usb, open)?;
                    onboard::local::check_desktop()?;
                    return Temporary::enter(link, mode, cmd.deadline);
                }
                Temporary::enter(open()?, mode, cmd.deadline)
            };
            match start() {
                Ok(mut lease) => {
                    *health.lock().unwrap_or_else(|e| e.into_inner()) = Ok(Instant::now());
                    // If the listener already timed out, undo the change here.
                    if cmd.reply.send(Ok(())).is_ok() {
                        self.0.insert(pid, (lease, health));
                    } else if let Err(e) = lease.finish() {
                        return Some(restore_error(pid, &e));
                    }
                }
                Err(e) => return reply_change(cmd.reply, Err(e)),
            }
            return None;
        }
        let restored = self.0.remove(&pid).map_or(Ok(()), |(mut lease, _)| {
            lease
                .finish()
                .map_err(|e| anyhow::Error::msg(restore_error(pid, &e)))
        });
        reply_change(cmd.reply, restored)
    }
}
fn restore_error(pid: u16, e: &anyhow::Error) -> String {
    format!("Could not confirm the original mode on 1532:{pid:04X}. Reconnect the device. {e:#}")
}

#[cfg(test)]
mod tests;
