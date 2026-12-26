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
    pub fn devices(&self) -> impl Iterator<Item = Device> + '_ {
        self.slots.iter().flatten().copied()
    }
    pub fn known(&self) -> bool {
        let mut classes = [false; 2];
        self.devices().all(|d| {
            let index = usize::from(keyboard(d.pid));
            supports(self.receiver, d.pid) && !std::mem::replace(&mut classes[index], true)
        })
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
    pub(super) fn claim(mut self, receiver: u16) -> Result<Link> {
        ensure!(
            !self.expired() && self.dock.pid == receiver,
            "Check the receiver again before continuing."
        );
        self.inventory
            .unchanged(&Inventory::read(&mut self.dock)?)?;
        Ok(self.dock)
    }
    /// Read-only preflight before the worker releases any live sessions.
    /// remove() still revalidates immediately before the actual write.
    pub fn validate_remove(&mut self, receiver: u16, pid: u16) -> Result<()> {
        ensure!(
            self.inventory.known() && self.inventory.devices().any(|d| d.pid == pid),
            "Choose a paired device from this receiver."
        );
        ensure!(
            !self.expired() && self.dock.pid == receiver,
            "Check the receiver again before continuing."
        );
        self.inventory.unchanged(&Inventory::read(&mut self.dock)?)
    }

    /// One SET, then independent read-back. A missing acknowledgment never
    /// triggers a second removal. Do not claim undo for a lost radio pairing.
    pub fn remove(self, receiver: u16, pid: u16) -> Result<Inventory> {
        let before = self.inventory;
        ensure!(
            before.known() && before.devices().any(|d| d.pid == pid),
            "Choose a paired device from this receiver."
        );
        let mut dock = self.claim(receiver)?;
        before.unchanged(&Inventory::read(&mut dock)?)?;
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
