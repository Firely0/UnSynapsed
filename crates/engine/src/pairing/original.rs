//! Multi-device receivers supplied with a mouse or keyboard. A catalog
//! match permits inspection. Before a pairing operation we also require a
//! live primary identity (00/C5) and a consistent device list (00/BF).
use super::*;

#[cfg(test)]
mod tests;

// The receiver's own DevicePairingBuddies list governs discovery. Some
// radios are guest-only (Joro), some host-only (Reclusa Mini) and the two
// directions can differ. Use typed DeviceDonglePid values, never cable,
// Bluetooth or sibling aliases from the same row. The three untyped early
// mice and bundled high-speed receivers have no verified recovery path.
const MOUSE_HOSTS: &[u16] = &[
    0x007d, 0x0090, 0x0094, 0x009c, 0x00a6, 0x00a8, 0x00ab, 0x00b0, 0x00b4, 0x00b7, 0x00b8, 0x00b9,
    0x00c5, 0x00cd, 0x00d4, 0x00d7, 0x00db, 0x00df, 0x00e3, DONGLE, 0x00ea, 0xb005, 0xb007, 0xb00b,
];
const KEYBOARD_HOSTS: &[u16] = &[
    0x025c, 0x0271, 0x0290, 0x0296, 0x02ba, 0x02c9, 0x02d2, 0x02d5, 0x02f5,
];

pub fn host(pid: u16) -> bool {
    matches!(pid, 0x009a | 0x027b) || MOUSE_HOSTS.contains(&pid) || KEYBOARD_HOSTS.contains(&pid)
}

pub(super) fn compatible(receiver: u16, pid: u16) -> bool {
    if matches!((receiver, pid), (0x009a, 0x027b) | (0x027b, 0x009a)) {
        return true;
    }
    if MOUSE_HOSTS.contains(&receiver) {
        return (pid == 0x02da || KEYBOARD_HOSTS.contains(&pid) && pid != 0x02f5)
            && (receiver, pid) != (0x00df, 0x02d5);
    }
    if !KEYBOARD_HOSTS.contains(&receiver) || !MOUSE_HOSTS.contains(&pid) {
        return false;
    }
    !matches!(
        (receiver, pid),
        (_, 0x00b4 | 0x00b8)
            | (0x0271, DONGLE | 0x00df)
            | (0x0296, 0x00b7)
            | (0x02c9 | 0x02d2 | 0x02d5 | 0x02f5, 0x00d4 | 0x00b7)
            | (0x02d5 | 0x02f5, 0x00db)
            | (0x02f5, 0xb005 | 0xb007)
    )
}

// rzDevice25DualLinkKeyboard uses the upper channel, DualLinkMouse the
// lower. Only scan (46) and bind (41) invert that bit. Removal (42) uses
// the primary channel. The low five bits rotate through 0..30.
pub(super) fn address(receiver: u16, pairing: bool) -> u8 {
    let channel = if keyboard(receiver) ^ pairing {
        0x80
    } else {
        0
    };
    channel | crate::link::fresh_transaction()
}

// These older mouse definitions use standalone addresses for selected
// operations. When a keyboard is the physical host, use the mouse channel
// before framing, so normal transaction and reply checks still apply.
pub(crate) fn control_address(link: &Link, tx: u8, class: u8, op: u8) -> u8 {
    let routed = matches!(
        (link.pid, tx, class, op & 0x7f),
        (0x007d, 0x3f, 0, 5 | 0x0e)
            | (0x007d, 0x3f, 4, 5 | 6)
            | (0x007d, 0x3f, 5, 4)
            | (0x007d, 0x3f, 15, 0 | 2..=4)
            | (0x007d | 0x0094, BASE, 7, 3)
            | (0x007d, BASE, 4, 6)
    );
    if routed
        && link
            .io
            .paired_receiver()
            .is_some_and(|(rx, _)| host(rx) && compatible(rx, link.pid))
    {
        MOUSE
    } else {
        tx
    }
}

pub(super) fn read(link: &mut Link) -> Result<Inventory> {
    let receiver = link.pid;
    ensure!(
        host(receiver) && link.io.paired_receiver().is_none(),
        "Use the original USB receiver"
    );
    let status = link.request(address(receiver, false), 0, 0xbf, 80, &[])?;
    let slots = Inventory::parse(receiver, &status)?;
    let primary = link.request(address(receiver, false), 0, 0xc5, 3, &[])?;
    let class = if keyboard(receiver) { 2 } else { 1 };
    let [hi, lo] = receiver.to_be_bytes();
    ensure!(
        primary == [class, hi, lo] && slots.devices().filter(|d| d.pid == receiver).count() == 1,
        "The receiver did not confirm its original device. Check the receiver firmware."
    );
    Ok(slots)
}
