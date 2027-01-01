//! Native Snap Tap has no verified volatile table path. A user-approved
//! session pairs the UI with exactly one worker through an in-memory lease.
//! Losing the lease stops automation. A detached or changed keyboard must
//! never inherit recovery authority, even on the same port.
use super::*;
use crate::catalog::units::{self, Unit};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateStatus {
    Starting,
    Running,
    Stopping,
    /// Await another explicit gesture and a fresh snapshot on the same arrival.
    Recovery,
    Restoring,
    /// There is no longer a verified connection for a restore.
    Detached,
    Done,
}

struct Control {
    unit: Unit,
    slot: crate::model::Slot,
    driver: bool,
    map: Option<keymap::Address>,
    fixed_serial: Option<[u8; 22]>,
    op: u8,
    enabled: Vec<u8>,
    disabled: Vec<u8>,
    status: Mutex<GateStatus>,
    cancelled: AtomicBool,
    recovery_live: AtomicBool,
    held: AtomicBool,
}
impl Control {
    fn verified_profile(snapshot: &Snapshot) -> bool {
        if fixed(snapshot.pid) {
            // Fixed tables have no profile directory. Their identity is
            // the original serial validated when loading the snapshot.
            snapshot.fixed_serial.is_some()
        } else {
            snapshot
                .slot
                .identity
                .is_some_and(|id| id != [0; 16] && id != [u8::MAX; 16])
        }
    }
    fn new(unit: Unit, snapshot: &Snapshot) -> Result<Self> {
        ensure!(
            !unit.bluetooth && unit.pid == snapshot.pid && unit != unit.persistent(),
            "Read switches on the original USB keyboard first."
        );
        ensure!(
            !snapshot.snap_tap_gated && Self::verified_profile(snapshot),
            "Cannot verify the original keyboard profile."
        );
        let kind = Feature::Tap;
        let (op, _) = kind.wire(snapshot.pid)?;
        let enabled = snapshot
            .raw
            .get(&(op, 0, 0))
            .context("Read Snap Tap first")?
            .clone();
        let keys = keyset(&PRODUCTS[&snapshot.pid])?;
        let mut rule = kind.decode(snapshot.pid, &keys, &enabled)?;
        ensure!(
            rule.enabled
                && !rule.rows.is_empty()
                && snapshot.values.priority.get(&kind) == Some(&rule)
                && enabled.first() == Some(&snapshot.slot.id),
            "Enable and save Snap Tap first"
        );
        rule.enabled = false;
        let disabled = rule.encode(kind, snapshot.pid, snapshot.slot.id, &keys)?;
        Ok(Self {
            unit,
            slot: snapshot.slot.clone(),
            driver: snapshot.driver,
            map: snapshot.map,
            fixed_serial: snapshot.fixed_serial,
            op,
            enabled,
            disabled,
            status: Mutex::new(GateStatus::Starting),
            cancelled: AtomicBool::new(false),
            recovery_live: AtomicBool::new(false),
            held: AtomicBool::new(true),
        })
    }
    fn status(&self) -> GateStatus {
        let status = *self.status.lock().unwrap_or_else(|e| e.into_inner());
        match status {
            GateStatus::Starting | GateStatus::Running
                if self.cancelled.load(Ordering::Acquire) =>
            {
                GateStatus::Stopping
            }
            _ => status,
        }
    }
    fn mark(&self, status: GateStatus) {
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
    }
    fn same_scope(&self, snapshot: &Snapshot) -> bool {
        self.unit.pid == snapshot.pid
            && self.slot == snapshot.slot
            && self.driver == snapshot.driver
            && self.map == snapshot.map
            && self.fixed_serial == snapshot.fixed_serial
    }
    fn matches_recovery(&self, snapshot: &Snapshot) -> bool {
        !snapshot.snap_tap_gated
            && self.same_scope(snapshot)
            && snapshot
                .raw
                .get(&(self.op, 0, 0))
                .is_some_and(|data| *data == self.enabled || *data == self.disabled)
    }
    fn check_connection(&self) -> Result<()> {
        ensure!(
            units::unique_usb(self.unit.pid)? == self.unit,
            "Snap Tap connection changed"
        );
        Ok(())
    }
}

/// The UI owns the only lease. Replacing a profile, leaving the device or
/// dropping a window revokes it even if a start request is still in flight.
pub struct GateLease(Arc<Control>);
impl GateLease {
    pub fn unit(&self) -> Unit {
        self.0.unit
    }
    pub fn slot(&self) -> &crate::model::Slot {
        &self.0.slot
    }
    pub fn status(&self) -> GateStatus {
        self.0.status()
    }
    pub fn stop(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        self.0.recovery_live.store(false, Ordering::Release);
    }
    pub fn can_restore(&self, unit: Option<Unit>, snapshot: &Snapshot) -> bool {
        self.status() == GateStatus::Recovery
            && unit == Some(self.unit())
            && self.0.matches_recovery(snapshot)
    }
    pub fn restore(&self, unit: Option<Unit>, before: Box<Snapshot>) -> Result<GateRequest> {
        ensure!(self.can_restore(unit, &before), "Snap Tap profile changed");
        let mut status = self.0.status.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(*status == GateStatus::Recovery, "Snap Tap session ended");
        self.0.recovery_live.store(true, Ordering::Release);
        *status = GateStatus::Restoring;
        Ok(GateRequest::Restore(Recovery {
            control: self.0.clone(),
            before,
            requested_at: Instant::now(),
        }))
    }
}
impl Drop for GateLease {
    fn drop(&mut self) {
        self.stop();
        self.0.held.store(false, Ordering::Release);
    }
}

pub enum GateRequest {
    Start(Start),
    Restore(Recovery),
}
impl GateRequest {
    pub fn requested_at(&self) -> Instant {
        match self {
            Self::Start(start) => start.requested_at,
            Self::Restore(restore) => restore.requested_at,
        }
    }
    pub fn start(unit: Unit, before: Box<Snapshot>) -> Result<(GateLease, Self)> {
        ensure!(
            GamingGate::supported(before.pid),
            "No readable native Gaming Mode on this connection"
        );
        let control = Arc::new(Control::new(unit, &before)?);
        let owner = Owner {
            control: control.clone(),
            dirty: false,
        };
        Ok((
            GateLease(control),
            Self::Start(Start {
                before,
                owner,
                requested_at: Instant::now(),
            }),
        ))
    }
}

pub struct Start {
    before: Box<Snapshot>,
    owner: Owner,
    requested_at: Instant,
}
impl Start {
    pub fn open(
        self,
        pid: u16,
        unit: Unit,
        routes: &crate::pairing::radio::Routes,
    ) -> Result<GamingGate> {
        let control = &self.owner.control;
        ensure!(
            self.before.pid == pid && unit == control.unit && !routes.contains_key(&pid),
            "Snap Tap connection changed"
        );
        ensure!(
            control.status() == GateStatus::Starting,
            "Snap Tap session ended"
        );
        ensure!(
            !crate::TEST_SUPPORT,
            "Native Snap Tap requires a live device worker"
        );
        control.check_connection()?;
        let link =
            units::Scope::Device(unit).run(|| crate::pairing::radio::controls(pid, routes))?;
        control.check_connection()?;
        GamingGate::open(self, link)
    }
}

/// If queuing fails, leave the original recovery available. The request
/// carries the actual lease identity, never a PID-only replay token.
pub struct Recovery {
    control: Arc<Control>,
    before: Box<Snapshot>,
    requested_at: Instant,
}
impl Drop for Recovery {
    fn drop(&mut self) {
        let mut state = self
            .control
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *state == GateStatus::Restoring {
            self.control.recovery_live.store(false, Ordering::Release);
            *state = GateStatus::Recovery;
        }
    }
}

struct Owner {
    control: Arc<Control>,
    dirty: bool,
}
impl Drop for Owner {
    fn drop(&mut self) {
        // A rejected start has not changed anything. A lost connection or
        // worker after a possible SET needs visible manual recovery instead.
        self.control.mark(if self.dirty {
            GateStatus::Detached
        } else {
            GateStatus::Done
        });
    }
}

/// All reads, writes and cleanup stay on the original worker transport.
pub struct GamingGate {
    link: Link,
    current: Snapshot,
    gaming_read_failed: bool,
    owner: Owner,
    uncertain: bool,
    #[cfg(test)]
    simulated: bool,
}
impl GamingGate {
    pub fn available(unit: Option<Unit>, snapshot: &Snapshot) -> bool {
        unit.is_some_and(|unit| {
            !unit.bluetooth && unit.pid == snapshot.pid && unit != unit.persistent()
        }) && Control::verified_profile(snapshot)
            && Self::supported(snapshot.pid)
    }
    pub fn supported(pid: u16) -> bool {
        // A receiver arrival identifies the radio, not a particular
        // keyboard behind it. Never automate persistent table writes
        // without independent proof of the original physical keyboard.
        Feature::Tap.available(pid)
            && PRODUCTS.get(&pid).is_some_and(|p| {
                matches!(p.variant, "Main" | "USB")
                    && !p.bluetooth
                    && crate::catalog::gaming::control(p).is_some()
            })
    }
    fn open(start: Start, link: Link) -> Result<Self> {
        let mut gate = Self {
            link,
            current: *start.before,
            gaming_read_failed: false,
            owner: start.owner,
            uncertain: false,
            #[cfg(test)]
            simulated: false,
        };
        gate.verify()?;
        Ok(gate)
    }
    #[cfg(test)]
    pub(in crate::catalog::onboard::actuation) fn simulated(
        unit: Unit,
        current: Snapshot,
        link: Link,
    ) -> Result<(GateLease, Self)> {
        let (lease, GateRequest::Start(start)) = GateRequest::start(unit, Box::new(current))?
        else {
            unreachable!();
        };
        let mut gate = Self::open(start, link)?;
        gate.simulated = true;
        lease.0.mark(GateStatus::Running);
        Ok((lease, gate))
    }
    pub fn unit(&self) -> Unit {
        self.owner.control.unit
    }
    pub fn status(&self) -> GateStatus {
        self.owner.control.status()
    }
    /// Pending sessions keep only the original transport and table. They
    /// must never resume automatic Gaming Mode polling or write on return.
    pub fn retain(&self) -> bool {
        match self.status() {
            GateStatus::Done | GateStatus::Detached => false,
            GateStatus::Recovery => self.owner.control.held.load(Ordering::Acquire),
            _ => true,
        }
    }
    pub fn pause(&mut self) {
        self.owner.control.cancelled.store(true, Ordering::Release);
        self.owner.control.mark(if self.owner.dirty {
            GateStatus::Recovery
        } else {
            GateStatus::Done
        });
    }
    fn verify(&mut self) -> Result<()> {
        self.current.check(&mut self.link)?;
        let control = &self.owner.control;
        let actual = Feature::Tap.read(&mut self.link, self.current.slot.id)?;
        ensure!(
            self.current.raw.get(&(control.op, 0, 0)) == Some(&actual),
            "Snap Tap changed outside this session. Read the keyboard again."
        );
        Ok(())
    }
    fn check_connection(&self) -> Result<()> {
        #[cfg(test)]
        if self.simulated {
            return Ok(());
        }
        self.owner.control.check_connection()
    }
    /// Only change the enabled byte of the approved table. Reuse the
    /// reviewed writer's before-image checks, readback and rollback.
    pub(in crate::catalog::onboard::actuation) fn step_to(&mut self, active: bool) -> Result<()> {
        self.verify()?;
        let control = &self.owner.control;
        let rule = &self.current.values.priority[&Feature::Tap];
        if rule.enabled == active {
            return Ok(());
        }
        let mut rule = rule.clone();
        rule.enabled = active;
        let delta = Tuning {
            priority: BTreeMap::from([(Feature::Tap, rule)]),
            ..Default::default()
        };
        let plan = Plan::review(&mut self.link, self.current.slot.id, &delta)?;
        let [packet] = plan.packets.as_slice() else {
            bail!("Invalid Snap Tap request");
        };
        let (prior, next) = if active {
            (&control.disabled, &control.enabled)
        } else {
            (&control.enabled, &control.disabled)
        };
        ensure!(
            packet.op == control.op && &packet.prior == prior && &packet.next == next,
            "Snap Tap changed outside this session. Read the keyboard again."
        );
        let current = &self.current;
        plan.commit_tracked(
            &mut self.link,
            |link| {
                current.check(link)?;
                #[cfg(test)]
                let simulated = self.simulated;
                #[cfg(not(test))]
                let simulated = false;
                if !simulated {
                    control.check_connection()?;
                }
                Ok(())
            },
            || {
                // Cancellation rejects a new disable. It cannot prevent
                // rolling back a disable already sent to the device.
                ensure!(
                    active || !control.cancelled.load(Ordering::Acquire),
                    "Snap Tap session ended"
                );
                if control.status() == GateStatus::Restoring {
                    ensure!(
                        control.recovery_live.load(Ordering::Acquire),
                        "Snap Tap session ended"
                    );
                }
                // Even a refused restore must not be retried by finish().
                // Leave recovery to a fresh user-approved read and gesture.
                self.uncertain = true;
                Ok(())
            },
            || {
                // A refused disable must not claim an external edit that
                // happens to match the disabled table.
                self.owner.dirty = true;
            },
            if active {
                CommitIntent::RestoreOriginal
            } else {
                CommitIntent::Edit
            },
        )?;
        self.uncertain = false;
        self.current.raw.insert((control.op, 0, 0), next.clone());
        self.current.values.patch(&delta);
        self.owner.dirty = !active;
        Ok(())
    }
    pub fn tick(&mut self) -> Result<()> {
        let starting = match self.status() {
            GateStatus::Starting => true,
            GateStatus::Running => false,
            _ => bail!("Snap Tap session ended"),
        };
        self.current.check(&mut self.link)?;
        let active = match crate::catalog::gaming::active_on(&mut self.link) {
            Ok(active) => {
                self.gaming_read_failed = false;
                active
            }
            Err(_) if !starting && !self.gaming_read_failed => {
                self.verify()?;
                self.gaming_read_failed = true;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        self.step_to(active)?;
        self.owner.control.mark(GateStatus::Running);
        Ok(())
    }
    pub fn overlay(&self, snapshot: &mut Snapshot) -> Result<()> {
        let control = &self.owner.control;
        ensure!(
            self.status() == GateStatus::Running
                && control.same_scope(snapshot)
                && snapshot.raw.get(&(control.op, 0, 0))
                    == self.current.raw.get(&(control.op, 0, 0)),
            "Snap Tap table or profile changed. Read the keyboard again."
        );
        snapshot
            .values
            .priority
            .get_mut(&Feature::Tap)
            .context("Read Snap Tap first")?
            .enabled = true;
        snapshot.snap_tap_gated = true;
        Ok(())
    }
    pub fn view(&self) -> Result<Snapshot> {
        let mut snapshot = self.current.clone();
        self.overlay(&mut snapshot)?;
        Ok(snapshot)
    }
    fn restore_original(&mut self, reviewed: Option<&Snapshot>) -> Result<()> {
        if !self.owner.dirty {
            return Ok(());
        }
        self.check_connection()?;
        self.current.check(&mut self.link)?;
        let bytes = Feature::Tap.read(&mut self.link, self.current.slot.id)?;
        let control = &self.owner.control;
        if bytes == control.enabled {
            // An acknowledgement may be lost after restoration. Confirm
            // the original bytes without sending a duplicate SET.
            self.current.check(&mut self.link)?;
            self.check_connection()?;
            self.owner.dirty = false;
            return Ok(());
        }
        ensure!(
            bytes == control.disabled
                && reviewed.map_or(!self.uncertain, |before| {
                    before.raw.get(&(control.op, 0, 0)) == Some(&bytes)
                }),
            "Snap Tap could not be restored safely. Read switches again."
        );
        self.current.raw.insert((control.op, 0, 0), bytes);
        self.current
            .values
            .priority
            .get_mut(&Feature::Tap)
            .unwrap()
            .enabled = false;
        self.step_to(true)
    }
    /// On an uncertain SET, only observe. A retry requires the recovery
    /// gesture, a fresh matching read and the original connection.
    pub fn finish(&mut self) -> Result<()> {
        ensure!(
            matches!(
                self.status(),
                GateStatus::Starting | GateStatus::Running | GateStatus::Stopping
            ),
            "Snap Tap session ended"
        );
        let restored = self.restore_original(None);
        self.pause();
        restored
    }
    pub fn recover(&mut self, request: Recovery, unit: Unit) -> Result<()> {
        ensure!(
            self.status() == GateStatus::Restoring
                && self.owner.control.recovery_live.load(Ordering::Acquire)
                && self.owner.control.held.load(Ordering::Acquire)
                && Arc::ptr_eq(&self.owner.control, &request.control)
                && unit == self.unit()
                && self.owner.control.matches_recovery(&request.before),
            "Snap Tap profile changed"
        );
        let restored = self.restore_original(Some(&request.before));
        self.pause();
        restored
    }
}
