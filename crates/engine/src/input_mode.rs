//! Temporary device modes for controls mapped by the host. The hardware
//! worker owns each original link. Stop never reopens a device by PID.
pub mod legacy;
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
        units::{self, Unit},
    },
    link::Link,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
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
    Hybrid {
        slot: Option<u8>,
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
type StopReceipt = Arc<Mutex<Option<Result<(), String>>>>;
const TIMEOUT: Duration = Duration::from_secs(5);

pub enum Command {
    Change(Change),
    Legacy(legacy::Request),
    VerifyHybridNative(VerifyHybridNative),
}
pub struct VerifyHybridNative {
    unit: Unit,
    deadline: Instant,
    reply: SyncSender<Result<(), String>>,
}
pub struct Change {
    pid: u16,
    start: Option<(Mode, Health, Option<HybridStart>)>,
    owner: Health,
    unit: Option<Unit>,
    stop_receipt: Option<StopReceipt>,
    deadline: Instant,
    // Keep typed interruptions intact. Only a verified desktop change
    // can resume automatic playback after a clean release.
    reply: SyncSender<Result<()>>,
}

struct HybridStart {
    unit: Unit,
    identity: crate::model::Slot,
    live: Arc<AtomicBool>,
    power_generation: u64,
}

impl HybridStart {
    fn authorized(&self) -> Result<()> {
        ensure!(
            self.live.load(Ordering::Acquire)
                && crate::catalog::gaming::hybrid::test_connection(self.unit.pid)
                && !self.unit.bluetooth
                && self.unit != self.unit.persistent()
                && self.identity.identifies_bank()
                && onboard::spec(self.unit.pid)
                    .is_some_and(|spec| (1..=spec.slots).contains(&self.identity.id)),
            "Advanced Shortcut Control input not authorized"
        );
        Ok(())
    }
    fn check_unit(&self) -> Result<()> {
        ensure!(
            units::unique_usb(self.unit.pid)? == self.unit,
            "Input connection changed"
        );
        Ok(())
    }
    fn preflight(
        &self,
        link: &mut Link,
        deadline: Instant,
        mut current: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        self.authorized()?;
        current()?;
        ensure!(link.pid == self.unit.pid, "Input connection changed");
        crate::catalog::gaming::hybrid_identity(link, &self.identity)?;
        if !crate::catalog::gaming::active_on(link)? {
            // A real Fn toggle after the UI sample ends this attempt
            // without revoking the independently approved UI session.
            self.live.store(false, Ordering::Release);
            bail!("Waiting for Gaming Mode");
        }
        onboard::guard(link, Some(self.identity.id))?;
        current()?;
        // Cancellation or another physical switch can race the LED GET.
        self.authorized()?;
        ensure!(Instant::now() < deadline, "Input setup request expired");
        Ok(())
    }
}

#[derive(Debug)]
struct ModeUncertain(String);
impl std::fmt::Display for ModeUncertain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ModeUncertain {}

/// True only when the worker could not acknowledge or verify restoration.
pub fn restoration_uncertain(error: &anyhow::Error) -> bool {
    error.downcast_ref::<ModeUncertain>().is_some()
}

pub(crate) fn uncertain_restoration(message: String) -> anyhow::Error {
    ModeUncertain(message).into()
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
    fn change(
        &self,
        pid: u16,
        start: Option<(Mode, Health, Option<HybridStart>)>,
        owner: Health,
        unit: Option<Unit>,
        stop_receipt: Option<StopReceipt>,
    ) -> Result<()> {
        let (reply, rx) = sync_channel(0);
        let deadline = Instant::now() + TIMEOUT;
        self.send(Command::Change(Change {
            pid,
            start,
            owner,
            unit,
            stop_receipt,
            deadline,
            reply,
        }))?;
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| ModeUncertain(format!("Device mode did not respond: {e}")))?
    }
    /// Explicit recovery on the original scoped unit. A retained owned
    /// lease may restore its mode. Unknown modes are only ever read.
    /// The caller polls this reply without blocking the UI.
    pub fn verify_hybrid_native(
        &self,
        unit: Unit,
    ) -> Result<std::sync::mpsc::Receiver<Result<(), String>>> {
        ensure!(
            !unit.bluetooth && crate::catalog::gaming::hybrid::test_connection(unit.pid),
            "Unvalidated Advanced Shortcut Control interface"
        );
        let (reply, rx) = sync_channel(1);
        self.send(Command::VerifyHybridNative(VerifyHybridNative {
            unit,
            deadline: Instant::now() + TIMEOUT,
            reply,
        }))?;
        Ok(rx)
    }
    pub(crate) fn enter_travel(&self, unit: Unit, selection: travel::Selection) -> Result<Guard> {
        ensure!(
            !unit.bluetooth && unit.pid == 0x0244,
            "Wrong physical interface"
        );
        self.enter_inner(unit.pid, Mode::Travel(selection), Some(unit), None)
    }

    pub fn enter(&self, pid: u16, mode: Mode) -> Result<Guard> {
        ensure!(
            !matches!(mode, Mode::Hybrid { .. }),
            "Advanced Shortcut Control requires a physical scope"
        );
        self.enter_inner(pid, mode, None, None)
    }
    /// Only a locally approved, live session can request the scoped lease.
    /// The worker checks that permission again immediately before SET.
    #[cfg(windows)]
    pub fn enter_hybrid(
        &self,
        unit: Unit,
        identity: crate::model::Slot,
        live: Arc<AtomicBool>,
        power_generation: u64,
    ) -> Result<Guard> {
        ensure!(
            !crate::TEST_SUPPORT,
            "Local input is unavailable in test builds"
        );
        let mode = Mode::Hybrid {
            slot: Some(identity.id),
        };
        let approved = HybridStart {
            unit,
            identity,
            live,
            power_generation,
        };
        approved.authorized()?;
        self.enter_inner(unit.pid, mode, Some(unit), Some(approved))
    }
    fn enter_inner(
        &self,
        pid: u16,
        mode: Mode,
        unit: Option<Unit>,
        hybrid: Option<HybridStart>,
    ) -> Result<Guard> {
        let health = Arc::new(Mutex::new(Ok(Instant::now())));
        self.change(
            pid,
            Some((mode, health.clone(), hybrid)),
            health.clone(),
            unit,
            None,
        )?;
        Ok(Guard {
            host: Some(self.clone()),
            pid,
            health,
            unit,
            stop_receipt: Arc::new(Mutex::new(None)),
            stop_requested: false,
        })
    }
}
pub struct Guard {
    host: Option<Host>,
    pid: u16,
    health: Health,
    unit: Option<Unit>,
    stop_receipt: StopReceipt,
    stop_requested: bool,
}
impl Guard {
    pub fn check(&self) -> Result<()> {
        check_health(&self.health)
    }
    pub fn check_unit(&self, unit: Unit) -> Result<()> {
        ensure!(self.unit == Some(unit), "Input lease scope changed");
        self.check()
    }
    pub fn finish(&mut self) -> Result<()> {
        let prior = self
            .stop_receipt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(result) = prior {
            if result.is_ok() {
                self.host = None;
            }
            return result.map_err(uncertain_restoration);
        }
        if let Some(host) = self.host.as_ref() {
            self.stop_requested = true;
            let result = host.change(
                self.pid,
                None,
                self.health.clone(),
                self.unit,
                Some(self.stop_receipt.clone()),
            );
            if result.is_ok() {
                self.host = None;
            }
            return result;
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
        // An explicit stop already submitted a cleanup to the hardware
        // owner. Do not enqueue an unobserved second stop after its error.
        if !self.stop_requested {
            let _ = self.finish();
        }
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
            Driver::enter(link, mode, deadline, None).map(Self::Device)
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
    fn finish_reported(&mut self) -> Result<()> {
        let result = self.finish();
        if let Self::Device(driver) = self {
            driver.cleanup_reported = true;
        }
        result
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

enum ModeReply {
    Standard,
    Buttons { short: bool },
    Changed,
}

impl ModeReply {
    fn read(&mut self, link: &mut Link, tx: u8) -> Result<bool> {
        match self {
            Self::Standard => return onboard::driver_mode(link, tx),
            Self::Buttons { short } => {
                let (driver, current) = onboard::button_mode(link, tx)?;
                if *short == current {
                    return Ok(driver);
                }
                // Confirmation may retry a read. A changed reply shape
                // invalidates this lease even if the next reply matches.
                *self = Self::Changed;
            }
            Self::Changed => {}
        }
        bail!("Device mode changed")
    }
}

struct Driver {
    link: Link,
    tx: u8,
    reply: ModeReply,
    restore_driver: bool,
    cleanup_reported: bool,
    hybrid_slot: Option<Option<u8>>,
    hybrid: Option<HybridStart>,
    travel: Option<travel::Source>,
    // (original state, tested state). An existing digital mapping can
    // be borrowed, but a later change by another controller is never undone.
    stick: Option<(joystick::State, joystick::State)>,
}
impl Driver {
    fn enter(
        mut link: Link,
        mode: Mode,
        deadline: Instant,
        hybrid: Option<HybridStart>,
    ) -> Result<Self> {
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
            Mode::Hybrid { slot } => {
                ensure!(
                    crate::catalog::gaming::hybrid::test_connection(link.pid),
                    "Unvalidated Advanced Shortcut Control interface"
                );
                onboard::guard(&mut link, slot)?;
            }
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
                    !special || routes.clone().any(|r| matches!(r, Route::Special(_))),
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
        let (driver, reply) = if matches!(mode, Mode::Hybrid { .. }) {
            // A receiver can still report the previous mode immediately
            // after a profile transition. Wait for native mode without
            // writing anything or adopting an unknown software-mode owner.
            (false, await_hybrid_native(&mut link, tx, deadline)?)
        } else if matches!(mode, Mode::Buttons { .. }) {
            let (driver, short) = onboard::button_mode(&mut link, tx)?;
            (driver, ModeReply::Buttons { short })
        } else {
            (onboard::driver_mode(&mut link, tx)?, ModeReply::Standard)
        };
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
            reply,
            restore_driver: false,
            cleanup_reported: false,
            hybrid_slot: match mode {
                Mode::Hybrid { slot } => Some(slot),
                _ => None,
            },
            hybrid,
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
            if let Some(slot) = lease.hybrid_slot {
                onboard::guard(&mut lease.link, slot)?;
            }
            if let Some(approval) = &lease.hybrid {
                approval.preflight(&mut lease.link, deadline, || {
                    #[cfg(windows)]
                    onboard::local::check_desktop()?;
                    approval.check_unit()
                })?;
                ensure!(
                    !lease.reply.read(&mut lease.link, tx)?,
                    "The keyboard is already in software mode"
                );
                onboard::guard(&mut lease.link, Some(approval.identity.id))?;
                approval.authorized()?;
                ensure!(Instant::now() < deadline, "Input setup request expired");
            }
            if !driver {
                // A lost acknowledgement can still mean the mode changed.
                lease.restore_driver = true;
                lease.set(true)?;
                if let Some(approval) = &lease.hybrid {
                    approval.authorized()?;
                }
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
                return Err(ModeUncertain(format!(
                    "{e:#}. Could not restore the original mode. {restore:#}"
                ))
                .into());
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
            if !driver && matches!(self.reply.read(&mut self.link, tx), Ok(false)) {
                return Ok(());
            }
            return Err(e);
        }
        self.link
            .confirm(|l| Ok(self.reply.read(l, tx)? == driver), "Device mode")
    }
    fn verify(&mut self) -> Result<()> {
        if let Some(approval) = &self.hybrid {
            approval.check_unit()?;
            crate::catalog::gaming::hybrid_identity(&mut self.link, &approval.identity)?;
        }
        if let Some(slot) = self.hybrid_slot {
            onboard::guard(&mut self.link, slot)?;
        }
        if !self.reply.read(&mut self.link, self.tx)? {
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
        // Drop is a fallback for abandoned leases. Explicit Hybrid recovery
        // retains ownership on failure; other modes remain single-attempt.
        if self.restore_driver {
            if let Some(approval) = &self.hybrid {
                approval.check_unit()?;
            }
            // Only Hybrid retains a failed restoration for explicit, scoped recovery.
            if self.hybrid_slot.is_none() {
                self.restore_driver = false;
            }
            // Retry only the read on the original owned Hybrid transport.
            // A transient missing reply must not strand our Driver Mode.
            // Never retry a mode-changing command or borrow an unknown owner.
            let mut mode = self.reply.read(&mut self.link, self.tx);
            if self.hybrid_slot.is_some() && mode.is_err() {
                std::thread::sleep(Duration::from_millis(40));
                mode = self.reply.read(&mut self.link, self.tx);
            }
            if mode? {
                if let Some(approval) = &self.hybrid {
                    approval.check_unit()?;
                }
                self.set(false)?;
            }
            self.restore_driver = false;
        }
        stick
    }
}
impl Drop for Temporary {
    fn drop(&mut self) {
        if matches!(&*self, Self::Device(driver) if driver.cleanup_reported) {
            return;
        }
        if let Err(error) = self.finish() {
            // The original transport is being released. Do not silently
            // discard an unconfirmed cleanup outcome.
            eprintln!("Temporary input restoration unconfirmed: {error:#}");
        }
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

/// A single worker wake can observe an entire suspend and resume. An
/// approval from before sleep stays invalid even when power is back.
#[derive(Default, PartialEq, Eq)]
struct HybridPower {
    blocked: bool,
    generation: u64,
}
impl HybridPower {
    fn permits(&self, approval: &HybridStart) -> bool {
        !self.blocked && self.generation == approval.power_generation
    }
}

#[derive(Default)]
pub struct Modes(
    BTreeMap<u16, (Temporary, Health)>,
    BTreeSet<Unit>,
    HybridPower,
    BTreeMap<Unit, Temporary>,
);
impl Modes {
    pub fn set_hybrid_power_blocked(&mut self, blocked: bool, generation: u64) {
        self.2 = HybridPower {
            blocked,
            generation,
        };
        for (lease, health) in self.0.values() {
            if let Temporary::Device(driver) = lease
                && let Some(approval) = &driver.hybrid
                && !self.2.permits(approval)
            {
                // Revoke without waiting for the UI to process its wake.
                // Only the owner releases the mode, after closing input.
                approval.live.store(false, Ordering::Release);
                *health.lock().unwrap_or_else(|e| e.into_inner()) =
                    Err("Advanced Shortcut Control input closed".into());
            }
        }
    }
    /// True while this exact Hybrid arrival is in temporary mode or its
    /// restoration is unknown. Only confirmed native mode clears the lock.
    pub fn hybrid_protected(&self, unit: Unit) -> bool {
        self.1.contains(&unit)
    }

    pub fn hybrid_protected_pid(&self, pid: u16) -> Option<Unit> {
        self.1.iter().copied().find(|unit| unit.pid == pid)
    }

    pub fn forget_replaced_hybrid(&mut self, current: impl Fn(u16) -> Option<Unit>) {
        self.3
            .retain(|unit, _| current(unit.pid).is_none_or(|present| present == *unit));
        let active = &self.0;
        self.1.retain(|unit| {
            active.contains_key(&unit.pid)
                || current(unit.pid).is_none_or(|present| present == *unit)
        });
    }

    pub fn active(&self, pid: u16) -> bool {
        self.0.contains_key(&pid)
    }
    pub fn tick(&mut self) {
        for (lease, health) in self.0.values_mut() {
            if health.lock().unwrap_or_else(|e| e.into_inner()).is_err() {
                // Health failure revokes the consumer. Its owner must close
                // input before releasing mode; never auto-resume or restore
                // from this tick while a hook may still be running.
                continue;
            }
            let result = lease
                .verify()
                .map(|_| Instant::now())
                .map_err(|e| format!("{e:#}"));
            *health.lock().unwrap_or_else(|e| e.into_inner()) = result;
        }
    }
    fn verify_hybrid_native(&mut self, unit: Unit, deadline: Instant, pairing: bool) -> Result<()> {
        ensure!(
            !unit.bluetooth && crate::catalog::gaming::hybrid::test_connection(unit.pid),
            "Unvalidated Advanced Shortcut Control interface"
        );
        ensure!(Instant::now() < deadline, "Input setup request expired");
        ensure!(!pairing, "Finish pairing before testing replacement");
        ensure!(
            !self.0.contains_key(&unit.pid),
            "Stop the other replacement test first"
        );
        // Retry only a lease we previously owned and stopped. Never reopen
        // a replacement transport for a mode-changing command.
        if let Some(lease) = self.3.get_mut(&unit) {
            units::Scope::Device(unit).run(|| {
                ensure!(
                    units::unique_usb(unit.pid)? == unit,
                    "Input connection changed"
                );
                lease.finish_reported()?;
                if let Temporary::Device(driver) = lease {
                    confirm_hybrid_native(&mut driver.link, driver.tx)?;
                }
                Ok::<(), anyhow::Error>(())
            })?;
            self.3.remove(&unit);
            return Ok(());
        }
        let product = PRODUCTS.get(&unit.pid).context("Unknown device")?;
        let tx = inputs::mode_tx(unit.pid).context("Unknown input protocol")?;
        units::Scope::Device(unit).run(|| {
            ensure!(
                units::discover()?.usb.contains(&unit.pid),
                "Advanced Shortcut Control USB arrival disconnected"
            );
            let mut link = product.open_controls()?;
            // The HID protocol read is not a mode-changing command.
            confirm_hybrid_native(&mut link, tx)?;
            ensure!(
                units::discover()?.usb.contains(&unit.pid),
                "Advanced Shortcut Control USB arrival disconnected"
            );
            ensure!(Instant::now() < deadline, "Input setup request expired");
            Ok(())
        })
    }
    pub fn process(&mut self, cmd: Command, pairing: bool) -> Option<String> {
        let cmd = match cmd {
            Command::Change(cmd) => cmd,
            Command::Legacy(cmd) => return cmd.process(self, pairing),
            Command::VerifyHybridNative(check) => {
                let result = self.verify_hybrid_native(check.unit, check.deadline, pairing);
                if result.is_ok() {
                    self.1.remove(&check.unit);
                }
                // A dropped UI/replaced arrival cannot block this worker.
                let _ = check.reply.try_send(result.map_err(|e| format!("{e:#}")));
                return None;
            }
        };
        let pid = cmd.pid;
        if let Some((mode, health, hybrid)) = cmd.start {
            let hybrid_unit = if matches!(mode, Mode::Hybrid { .. }) {
                cmd.unit
            } else {
                None
            };
            let start = || -> Result<Temporary> {
                ensure!(Instant::now() < cmd.deadline, "Input setup request expired");
                ensure!(!pairing, "Finish pairing before testing replacement");
                ensure!(
                    !self.0.contains_key(&pid),
                    "Stop the other replacement test first"
                );
                if let Mode::Hybrid { slot } = mode {
                    let unit = hybrid_unit
                        .context("Advanced Shortcut Control requires a validated physical scope")?;
                    let approval = hybrid
                        .as_ref()
                        .context("Advanced Shortcut Control input not authorized")?;
                    ensure!(
                        self.2.permits(approval),
                        "Advanced Shortcut Control input not authorized"
                    );
                    ensure!(
                        !crate::TEST_SUPPORT
                            && approval.unit == unit
                            && slot == Some(approval.identity.id),
                        "Advanced Shortcut Control requires a validated physical scope"
                    );
                    approval.authorized()?;
                    approval.check_unit()?;
                }
                let guarded = cmd.unit.map_or_else(
                    || self.hybrid_protected_pid(pid).is_some(),
                    |unit| self.hybrid_protected(unit),
                );
                if guarded {
                    return Err(uncertain_restoration(
                        "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
                            .into(),
                    ));
                }
                if let Mode::Pod(container) = mode {
                    ensure!(pid == onboard::pod::PID, "Wrong Control Pod interface");
                    return crate::catalog::ble::pod::Playback::start(container, cmd.deadline)
                        .map(Temporary::Pod);
                }
                let open = || -> Result<Link> {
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
                let link = if let Some(unit) = cmd.unit {
                    ensure!(
                        unit.pid == pid && !unit.bluetooth,
                        "Wrong physical interface"
                    );
                    units::Scope::Device(unit).run(open)?
                } else {
                    open()?
                };
                if let Some(approval) = hybrid {
                    approval.check_unit()?;
                    return Driver::enter(link, mode, cmd.deadline, Some(approval))
                        .map(Temporary::Device);
                }
                Temporary::enter(link, mode, cmd.deadline)
            };
            match start() {
                Ok(mut lease) => {
                    *health.lock().unwrap_or_else(|e| e.into_inner()) = Ok(Instant::now());
                    // If the listener already timed out, undo the change here.
                    if cmd.reply.send(Ok(())).is_ok() {
                        self.0.insert(pid, (lease, health));
                        if let Some(unit) = hybrid_unit {
                            self.1.insert(unit);
                        }
                    } else if let Err(e) = lease.finish_reported() {
                        if let Some(unit) = hybrid_unit {
                            self.1.insert(unit);
                            self.3.insert(unit, lease);
                        }
                        return Some(restore_error(pid, &e));
                    }
                }
                Err(e) => {
                    if restoration_uncertain(&e)
                        && let Some(unit) = hybrid_unit
                    {
                        self.1.insert(unit);
                    }
                    if let Err(std::sync::mpsc::SendError(Err(failure))) = cmd.reply.send(Err(e)) {
                        return Some(format!("{failure:#}"));
                    }
                }
            }
            return None;
        }
        // Replay the terminal result of this same stop, never a new lease.
        if let Some(receipt) = &cmd.stop_receipt {
            let prior = receipt.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(prior) = prior {
                let _ = cmd.reply.send(prior.map_err(uncertain_restoration));
                return None;
            }
        }
        // A delayed stop must not remove a newer lease, even for the same PID.
        let owned = self
            .0
            .get(&pid)
            .is_some_and(|(_, active)| Arc::ptr_eq(active, &cmd.owner));
        let hybrid_owned = owned && self.0.get(&pid).is_some_and(|(lease, _)| {
            matches!(lease, Temporary::Device(driver) if driver.hybrid_slot.is_some())
        });
        let mut failure = if !owned && cmd.unit.is_some_and(|unit| self.hybrid_protected(unit)) {
            Some(
                "Advanced Shortcut Control restoration unconfirmed. Reconnect the device."
                    .to_owned(),
            )
        } else {
            None
        };
        if owned
            && let Some((mut lease, _)) = self.0.remove(&pid)
            && let Err(error) = lease.finish_reported()
        {
            failure = Some(restore_error(pid, &error));
            if hybrid_owned && let Some(unit) = cmd.unit {
                self.3.insert(unit, lease);
            }
        }
        if hybrid_owned
            && failure.is_none()
            && let Some(unit) = cmd.unit
        {
            // Hook and auxiliary LED link were closed before Guard::finish
            // was sent. Device Mode is now positively restored.
            self.1.remove(&unit);
        }
        if let Some(receipt) = &cmd.stop_receipt {
            *receipt.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(failure.clone().map_or(Ok(()), Err));
        }
        if cmd
            .reply
            .send(
                failure
                    .clone()
                    .map_or(Ok(()), |message| Err(uncertain_restoration(message))),
            )
            .is_err()
        {
            return failure;
        }
        None
    }
}
// Bounded read-only settling for a new Hybrid acquisition. A persistent
// software mode is not ours to reset, even on a supported keyboard.
fn await_hybrid_native(link: &mut Link, tx: u8, deadline: Instant) -> Result<ModeReply> {
    let mut shape = None;
    for attempt in 0..4 {
        ensure!(Instant::now() < deadline, "Input setup request expired");
        match onboard::button_mode(link, tx) {
            Ok((driver, short)) => {
                ensure!(
                    shape.is_none_or(|previous| previous == short),
                    "Device mode changed"
                );
                shape = Some(short);
                if !driver {
                    return Ok(ModeReply::Buttons { short });
                }
                ensure!(
                    attempt < 3,
                    "The keyboard is already in software mode. Close other controllers, then power-cycle the keyboard and refresh."
                );
            }
            Err(error) if attempt == 3 => return Err(error),
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    unreachable!()
}

fn confirm_hybrid_native(link: &mut Link, tx: u8) -> Result<()> {
    // Never borrow or clear another owner's driver mode. A read proving
    // native mode is the only way this check can succeed.
    ensure!(
        !onboard::driver_mode(link, tx)?,
        "The keyboard is already in software mode"
    );
    Ok(())
}

fn restore_error(pid: u16, e: &anyhow::Error) -> String {
    format!("Could not confirm the original mode on 1532:{pid:04X}. Reconnect the device. {e:#}")
}

#[cfg(test)]
mod tests;
