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
    // 00B3 sometimes reports two records even though the installed
    // firmware permits one peripheral of a single class.
    hyperpolling: Option<Kind>,
}

impl Inventory {
    pub(super) fn parse(receiver: u16, data: &[u8]) -> Result<Self> {
        let count = match (receiver, data.first()) {
            (id, Some(2)) if original::host(id) => 2,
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
                s[0] <= 1
                    && !matches!(id, 0 | 65535)
                    && (id != receiver || original::host(receiver)),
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
            hyperpolling: None,
        })
    }
    pub fn read(dock: &mut Link) -> Result<Self> {
        if original::host(dock.pid) {
            return original::read(dock);
        }
        let mut slots = Self::read_slots(dock)?;
        if dock.pid == HYPERPOLLING {
            let versions = dock.hyperpolling_chips()?;
            ensure!(
                versions[..4] == versions[4..] && versions != [0; 8],
                "The two HyperPolling firmware versions are missing or don’t match."
            );
            slots.hyperpolling = Some(match versions[0] {
                0..=2 => Kind::Mouse,
                3 => Kind::Keyboard,
                _ => bail!("Unknown HyperPolling firmware mode."),
            });
        }
        Ok(slots)
    }

    pub fn hyperpolling_mode(&self) -> Option<Kind> {
        self.hyperpolling
    }

    fn read_slots(dock: &mut Link) -> Result<Self> {
        Self::parse(dock.pid, &dock.request(BASE, 0, 0xbf, 80, &[])?)
    }

    // The firmware cannot change on the open handle without a USB reset.
    // Keep checking the live slots before every child write, without adding
    // a second firmware request to every keyboard lighting row.
    pub(super) fn refresh(&self, link: &mut Link) -> Result<Self> {
        if self.receiver == HYPERPOLLING && link.pid == self.receiver {
            let mut slots = Self::read_slots(link)?;
            slots.hyperpolling = self.hyperpolling;
            return Ok(slots);
        }
        Self::read(link)
    }
    /// The dedicated editor accepts a single Naga record in link::paired.
    /// Preserve its presence for reconnects. A scan cannot infer an empty
    /// second slot, authorize a pairing or release the dock lighting.
    pub(crate) fn read_for_scan(receiver: &mut Link) -> Result<Self> {
        if let Some(children) = fixed_children(receiver.pid) {
            let slots = children.map(|pid| {
                turret::probe(receiver, pid)
                    .ok()
                    .map(|_| Device { pid, awake: true })
            });
            return Ok(Self {
                receiver: receiver.pid,
                slots,
                count: 2,
                hyperpolling: None,
            });
        }
        if original::host(receiver.pid) || receiver.pid == HYPERPOLLING {
            return Self::read(receiver);
        }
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
                hyperpolling: None,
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

    /// The original receiver and its primary device share a PID. A verified
    /// sleeping primary is still attached, but cannot answer sensor queries.
    pub fn asleep(&self, pid: u16) -> bool {
        self.known()
            && self
                .devices()
                .any(|device| device.pid == pid && !device.awake)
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
        if let Some(children) = fixed_children(self.receiver) {
            return self.count == 2
                && self.hyperpolling.is_none()
                && self
                    .slots
                    .iter()
                    .zip(children)
                    .all(|(slot, pid)| slot.is_none_or(|d| d.pid == pid && d.awake));
        }
        let bundled = original::host(self.receiver);
        if bundled && self.slot(self.receiver).is_none() {
            return false;
        }
        if self.receiver == HYPERPOLLING && self.devices().count() > 1 {
            return false;
        }
        let mut classes = [false; 2];
        self.devices().all(|d| {
            let index = usize::from(keyboard(d.pid));
            (bundled && d.pid == self.receiver || supports(self.receiver, d.pid))
                && self.hyperpolling.is_none_or(|kind| kind == Kind::of(d.pid))
                && !std::mem::replace(&mut classes[index], true)
        })
    }
    /// The physical base owns a live zone independently of its children.
    /// A short single-Naga status cannot account for the other radio slot.
    pub fn complete_dock(&self) -> bool {
        self.receiver == DOCK && self.count == 2 && self.known()
    }
    /// A sleeping Naga still owns its stored dock profile. Only a complete,
    /// recognized two-slot list can release that dedicated route.
    pub fn standalone_dock(&self) -> bool {
        self.complete_dock() && !self.devices().any(|d| d.pid == DONGLE)
    }
    pub fn available(&self, kind: Kind) -> bool {
        self.known()
            && (self.receiver != HYPERPOLLING
                || (self.hyperpolling == Some(kind) && self.devices().next().is_none()))
            && self.devices().count() < usize::from(self.count)
            && !self.devices().any(|d| Kind::of(d.pid) == kind)
            && kind
                .radios()
                .iter()
                .any(|&(pid, _)| supports(self.receiver, pid))
    }
    pub fn status(&self, pid: u16) -> Status {
        if fixed_children(self.receiver).is_some() {
            return if self.known() && self.slot(pid).is_some() {
                Status::Awake
            } else {
                Status::Occupied
            };
        }
        if !supports(self.receiver, pid)
            || !self.known()
            || self.hyperpolling.is_some_and(|kind| kind != Kind::of(pid))
            || self.receiver == HYPERPOLLING && self.devices().any(|d| d.pid != pid)
        {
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
            && self.hyperpolling == other.hyperpolling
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
                && other.hyperpolling == self.hyperpolling
                && self.known()
                && other.known()
                && self.ids() == other.ids()
                && (!original::host(self.receiver) || self.same_pairing(other)),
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
            pid != self.inventory.receiver
                && self.inventory.known()
                && self.inventory.devices().any(|d| d.pid == pid),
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
