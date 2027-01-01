//! Turret kits have a fixed pair on interface zero. They do not use
//! HyperSpeed's pairing table or the 0x80 keyboard channel.
use super::*;

/// Mouse first, keyboard second. The cable IDs are also the editor IDs.
const KITS: [(u16, [u16; 2]); 2] = [(0x0904, [0x0075, 0x023e]), (0x0a21, [0x0a22, 0x0a23])];

pub fn fixed_children(receiver: u16) -> Option<[u16; 2]> {
    KITS.iter()
        .find_map(|&(id, children)| (receiver == id).then_some(children))
}
pub fn fixed_receiver(pid: u16) -> Option<u16> {
    KITS.iter()
        .find_map(|&(id, children)| children.contains(&pid).then_some(id))
}

pub(super) fn receivers() -> impl Iterator<Item = u16> {
    KITS.into_iter().map(|(id, _)| id)
}

fn channel(receiver: u16, pid: u16) -> Option<u8> {
    let [mouse, keys] = fixed_children(receiver)?;
    if pid == mouse {
        Some(0)
    } else if pid == keys {
        Some(0xf0)
    } else {
        None
    }
}

// rzDevice25MikaWirelessKeyboard ORs the keyboard channel with the
// ordinary rolling transaction, even when its low bits cross 0x0f.
fn transaction(channel: u8) -> u8 {
    channel | crate::link::fresh_transaction()
}

pub(crate) fn address(link: &Link) -> Option<u8> {
    let (rx, _) = link.io.paired_receiver()?;
    channel(rx, link.pid).map(transaction)
}

// The firmware's getEdition reply is also the per-child power probe.
// No reply is inconclusive. Don't infer sleep from a broken USB transfer
// or replay the other child's profile when only one responds.
pub(super) fn probe(receiver: &mut Link, pid: u16) -> Result<()> {
    let endpoint = channel(receiver.pid, pid).context("Unsupported connection")?;
    ensure!(
        receiver.io.paired_receiver().is_none(),
        "Unsupported connection"
    );
    let data = receiver.request(transaction(endpoint), 0, 0x86, 3, &[])?;
    ensure!(
        data.len() == 3 && data != [0xff; 3],
        "Invalid edition response"
    );
    Ok(())
}

// Check only the requested endpoint on open. A sleeping peer can take
// several retries, and is never a prerequisite for this child's controls.
pub(crate) fn attach(mut receiver: Link, pid: u16) -> Result<Link> {
    probe(&mut receiver, pid).context("Wake the paired device and refresh.")?;
    Ok(Link {
        pid,
        io: Box::new(Child { receiver, pid }),
    })
}

struct Child {
    receiver: Link,
    pid: u16,
}
impl crate::link::Transport for Child {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        Some((self.receiver.pid, true))
    }
    fn send(&mut self, report: &[u8; 90]) -> Result<()> {
        self.send_observed(report, &std::cell::Cell::new(false))
    }
    fn send_observed(&mut self, report: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        self.send_guarded(report, written, None)
    }
    fn send_guarded(
        &mut self,
        report: &[u8; 90],
        written: &std::cell::Cell<bool>,
        check: Option<crate::link::WriteCheck<'_>>,
    ) -> Result<()> {
        let receiver = &mut self.receiver;
        let pid = self.pid;
        let endpoint = channel(receiver.pid, pid).context("Unsupported connection")?;
        ensure!(
            (endpoint == 0 && report[1] < 31 || endpoint == 0xf0 && report[1] >= 0xf0)
                && !(report[6] == 0 && matches!(report[7] & 127, 0x3f..=0x42 | 0x46)),
            "Unsupported connection"
        );
        if report[7] < 128 {
            probe(receiver, pid).context("Wake the paired device and refresh.")?;
            crate::catalog::scenes::require_transport_management(pid)?;
        }
        receiver.io.send_guarded(report, written, check)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.receiver.io.recv()
    }
}
