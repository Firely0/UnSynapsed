//! Keep the actual receiver handle between inspection and user confirmation.
//! A detached or swapped receiver cannot inherit an outstanding approval.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device {
    pub pid: u16,
    pub awake: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inventory {
    pub receiver: u16,
    slots: [Option<Device>; 2],
    count: u8,
}

impl Inventory {
    pub(super) fn parse(receiver: u16, data: &[u8]) -> Result<Self> {
        let count = match (receiver, data.first()) {
            (DOCK_PRO | HYPERPOLLING, Some(1)) => 1,
            (DOCK | HYPERFLUX | DOCK_PRO | HYPERPOLLING, Some(2)) => 2,
            _ => bail!("Unexpected receiver slot count"),
        };
        let used = 1 + count * 3;
        ensure!(
            data.len() >= used && data[used..].iter().all(|b| *b == 0),
            "Unrecognized receiver slot list"
        );
        let mut slots = [None; 2];
        for (i, s) in data[1..used].chunks_exact(3).enumerate() {
            if s == [0, 255, 255] {
                continue;
            }
            let id = u16::from_be_bytes([s[1], s[2]]);
            ensure!(
                s[0] <= 1 && !matches!(id, 0 | 65535) && id != receiver,
                "Invalid receiver slot"
            );
            slots[i] = Some(Device {
                pid: id,
                awake: s[0] == 1,
            });
        }
        Ok(Self {
            receiver,
            slots,
            count: count as u8,
        })
    }
    pub fn read(dock: &mut Link) -> Result<Self> {
        Self::parse(dock.pid, &dock.request(BASE, 0, 0xbf, 80, &[])?)
    }
    /// The dedicated editor accepts a single Naga record in link::paired.
    /// Preserve its presence for reconnects. A scan cannot infer an empty
    /// second slot, authorize a pairing or release the dock lighting.
    pub(crate) fn read_for_scan(receiver: &mut Link) -> Result<Self> {
        let data = receiver.request(BASE, 0, 0xbf, 80, &[])?;
        if receiver.pid == DOCK
            && let [1, online, high, low, padding @ ..] = data.as_slice()
            && *online <= 1
            && u16::from_be_bytes([*high, *low]) == DONGLE
            && padding.iter().all(|&b| b == 0)
        {
            return Ok(Self {
                receiver: DOCK,
                slots: [
                    Some(Device {
                        pid: DONGLE,
                        awake: *online == 1,
                    }),
                    None,
                ],
                count: 1,
            });
        }
        Self::parse(receiver.pid, &data)
    }
    /// The dock may still control its own live zone while the paired
    /// mouse is charging. Never accept an unknown or replaced child.
    pub(crate) fn dock_mouse_status(receiver: &mut Link) -> Result<Status> {
        ensure!(receiver.pid == DOCK, "Wrong lighting connection");
        Ok(Self::read_for_scan(receiver)?.status(DONGLE))
    }

    pub fn devices(&self) -> impl Iterator<Item = Device> + '_ {
        self.slots.iter().flatten().copied()
    }
    /// The OS can merge both radio children into one mouse collection.
    /// A short dock scan identifies the Naga but cannot exclude a second slot.
    pub fn sole_mouse(&self, pid: u16) -> bool {
        !keyboard(pid)
            && (!matches!(self.receiver, DOCK | HYPERFLUX) || self.count == 2)
            && self.status(pid) == Status::Awake
            && self.devices().count() == 1
    }
    pub fn known(&self) -> bool {
        let mut classes = [false; 2];
        self.devices().all(|d| {
            let index = usize::from(keyboard(d.pid));
            supports(self.receiver, d.pid) && !std::mem::replace(&mut classes[index], true)
        })
    }
    /// A sleeping Naga still owns its dock. Only a complete, recognized
    /// two-slot list can release that dedicated route.
    pub fn standalone_dock(&self) -> bool {
        self.receiver == DOCK && self.known() && !self.devices().any(|d| d.pid == DONGLE)
    }
    pub fn available(&self, kind: Kind) -> bool {
        self.known()
            && self.devices().count() < usize::from(self.count)
            && !self.devices().any(|d| Kind::of(d.pid) == kind)
            && kind
                .radios()
                .iter()
                .any(|&(pid, _)| supports(self.receiver, pid))
    }
    pub fn status(&self, pid: u16) -> Status {
        if !supports(self.receiver, pid) || !self.known() {
            return Status::Occupied;
        }
        let class = keyboard(pid);
        match self.devices().find(|d| keyboard(d.pid) == class) {
            Some(d) if d.pid != pid => Status::Occupied,
            Some(d) if d.awake => Status::Awake,
            Some(_) => Status::Asleep,
            None if self.devices().count() >= usize::from(self.count) => Status::Occupied,
            None => Status::Empty,
        }
    }
    pub(super) fn require_free(&self, pid: u16) -> Result<()> {
        ensure!(
            self.status(pid) == Status::Empty,
            "This slot is occupied or unavailable. Review the receiver before pairing."
        );
        Ok(())
    }
    fn ids(&self) -> std::collections::BTreeSet<u16> {
        self.devices().map(|d| d.pid).collect()
    }
    /// A paused dedicated lighting claim belongs to the same physical
    /// slots. Only the two devices' awake flags may change.
    pub(crate) fn same_pairing(&self, other: &Self) -> bool {
        self.receiver == other.receiver
            && self.count == other.count
            && self.known()
            && other.known()
            && self.slots.map(|s| s.map(|d| d.pid)) == other.slots.map(|s| s.map(|d| d.pid))
    }
    fn slot(&self, pid: u16) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.is_some_and(|d| d.pid == pid))
    }

    /// Bind a local review to one awake slot and the observed directory
    /// size. A short inventory cannot stand in for a full one.
    pub fn awake_slot(&self, pid: u16) -> Option<(usize, u8)> {
        (self.status(pid) == Status::Awake).then_some((self.slot(pid)?, self.count))
    }

    /// Recheck the same logical child's slot without treating another
    /// child's sleep/wake as a change of this lighting target.
    pub fn same_awake_child(&self, other: &Self, pid: u16) -> bool {
        if self.receiver != other.receiver
            || self.count != other.count
            || !self.known()
            || !other.known()
            || other.status(pid) != Status::Awake
        {
            return false;
        }
        self.slot(pid)
            .is_some_and(|prior| other.slot(pid) == Some(prior))
    }

    pub(super) fn unchanged(&self, other: &Self) -> Result<()> {
        ensure!(
            other.receiver == self.receiver
                && other.count == self.count
                && self.known()
                && other.known()
                && self.ids() == other.ids(),
            "Receiver pairings changed. Check the receiver again."
        );
        Ok(())
    }
    pub(super) fn paired(&self, other: &Self, pid: u16) -> Result<bool> {
        let mut remaining = *other;
        for slot in &mut remaining.slots {
            if slot.is_some_and(|d| d.pid == pid) {
                *slot = None;
            }
        }
        self.unchanged(&remaining)?;
        ensure!(other.known(), "Unexpected radio on the receiver.");
        Ok(other.status(pid) == Status::Awake)
    }
    fn removed(&self, other: &Self, pid: u16) -> Result<bool> {
        let mut expected = *self;
        for slot in &mut expected.slots {
            if slot.is_some_and(|d| d.pid == pid) {
                *slot = None;
            }
        }
        if other.devices().any(|d| d.pid == pid) {
            self.unchanged(other)?;
            return Ok(false);
        }
        expected.unchanged(other)?;
        Ok(true)
    }
}

pub struct Review {
    dock: Link,
    pub inventory: Inventory,
    examined: Instant,
}
impl Review {
    pub fn open(receiver: u16) -> Result<Self> {
        Self::from_link(open_receiver(receiver)?)
    }
    pub(super) fn from_link(mut dock: Link) -> Result<Self> {
        let inventory = Inventory::read(&mut dock)?;
        Ok(Self {
            dock,
            inventory,
            examined: Instant::now(),
        })
    }
    pub fn expired(&self) -> bool {
        self.examined.elapsed() >= TIMEOUT
    }
    /// Check the reviewed device before the caller unwinds temporary input
    /// state. This does not authorize a write. Claim checks the live slots again.
    pub fn validate(&mut self, receiver: u16, removing: Option<u16>) -> Result<()> {
        ensure!(
            !self.expired() && self.dock.pid == receiver,
            "Check the receiver again before continuing."
        );
        if let Some(pid) = removing {
            self.require_device(pid)?;
        }
        self.inventory.unchanged(&Inventory::read(&mut self.dock)?)
    }
    fn require_device(&self, pid: u16) -> Result<()> {
        ensure!(
            self.inventory.known() && self.inventory.devices().any(|d| d.pid == pid),
            "Choose a paired device from this receiver."
        );
        Ok(())
    }
    pub(super) fn claim(mut self, receiver: u16) -> Result<Link> {
        self.validate(receiver, None)?;
        Ok(self.dock)
    }
    /// One SET, then independent read-back. A missing acknowledgment never
    /// triggers a second removal. Do not claim undo for a lost radio pairing.
    pub fn remove(self, receiver: u16, pid: u16) -> Result<Inventory> {
        self.remove_after(receiver, pid, |_| Ok(()))
    }
    /// The worker can unwind temporary effects on the still-verified
    /// occupants before the receiver changes its connection limits.
    pub fn remove_after(
        self,
        receiver: u16,
        pid: u16,
        release: impl FnOnce(Inventory) -> Result<()>,
    ) -> Result<Inventory> {
        let before = self.inventory;
        self.require_device(pid)?;
        let examined = self.examined;
        let mut dock = self.claim(receiver)?;
        let current = Inventory::read(&mut dock)?;
        before.unchanged(&current)?;
        release(current)?;
        before.unchanged(&Inventory::read(&mut dock)?)?;
        ensure!(
            examined.elapsed() < TIMEOUT,
            "Check the receiver again before continuing."
        );
        // UMA's unbind payload has a product ID only, so its middleware
        // stays on the linker instead of selecting the mouse endpoint.
        let tx = if receiver == HYPERPOLLING {
            BASE
        } else {
            Kind::of(pid).tx(receiver)
        };
        let ack = dock.request(tx, 0, 0x42, 2, &pid.to_be_bytes());
        let verify = || "Unpair was sent. Check the receiver to confirm its current state.";
        for _ in 0..=10 {
            let after = Inventory::read(&mut dock).with_context(verify)?;
            if before.removed(&after, pid)? {
                let second = Inventory::read(&mut dock).with_context(verify)?;
                ensure!(
                    before.removed(&second, pid)?,
                    "Pairing changed during verification. Check the receiver again."
                );
                return Ok(second);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        ack.with_context(verify)?;
        bail!("The device is still paired. Check the receiver and wake the device.");
    }
}

#[cfg(test)]
mod lighting_release_tests {
    use super::*;

    #[test]
    fn release_rejects_a_moved_or_sleeping_child() -> Result<()> {
        let [hi, lo] = DONGLE.to_be_bytes();
        let old = Inventory::parse(DOCK, &[2, 1, hi, lo, 0, 255, 255])?;
        let moved = Inventory::parse(DOCK, &[2, 0, 255, 255, 1, hi, lo])?;
        let sleeping = Inventory::parse(DOCK, &[2, 0, hi, lo, 0, 255, 255])?;
        assert!(old.same_awake_child(&old, DONGLE));
        assert!(old.awake_slot(DONGLE).is_some());
        assert_ne!(old.awake_slot(DONGLE), moved.awake_slot(DONGLE));
        assert!(sleeping.awake_slot(DONGLE).is_none());
        assert!(!old.same_awake_child(&moved, DONGLE));
        assert!(!old.same_awake_child(&sleeping, DONGLE));
        Ok(())
    }
}
