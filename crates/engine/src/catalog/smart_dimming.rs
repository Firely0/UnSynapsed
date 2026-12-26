//! Per-slot Smart Illumination Control. See docs/basilisk-v3-pro-smart-dimming.md.
use super::{Link, Value, onboard};
use anyhow::{Result, bail, ensure};

/// Keep the public catalog tied to the same restrictions as the writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExperimentalRoute {
    UsbConfiguration,
    Dock(u16),
}

pub fn experimental_route(pid: u16) -> Option<ExperimentalRoute> {
    match pid {
        0x00aa => Some(ExperimentalRoute::UsbConfiguration),
        0x00ab => Some(ExperimentalRoute::Dock(0x00a4)),
        _ => None,
    }
}

pub fn unofficial_native(pid: u16) -> bool {
    experimental_route(pid).is_some()
}
/// Only explicit connection capabilities can enable a hardware command.
/// The panel name is used for provenance in the UI, never to infer a route.
pub fn supported(pid: u16) -> bool {
    super::PRODUCTS
        .get(&pid)
        .is_some_and(|p| p.controls.contains(&super::Control::SmartDimming))
}
pub fn official_native(pid: u16) -> bool {
    supported(pid) && !unofficial_native(pid)
}
pub fn available(pid: u16, receiver: Option<u16>) -> bool {
    supported(pid)
        && match experimental_route(pid) {
            Some(ExperimentalRoute::UsbConfiguration) => receiver.is_none(),
            Some(ExperimentalRoute::Dock(dock)) => receiver == Some(dock),
            // The radio transport separately verifies the paired child before each transfer.
            None => receiver.is_none() || super::PRODUCTS[&pid].variant == "Receiver",
        }
}
fn check(l: &Link) -> Result<()> {
    ensure!(
        available(l.pid, l.io.paired_receiver().map(|(pid, _)| pid)),
        "Unsupported connection"
    );
    Ok(())
}
fn encode(slot: u8, value: Value) -> Result<[u8; 3]> {
    match value {
        Value::SmartDimming(on, level @ (0 | 25 | 50)) if (1..=5).contains(&slot) => {
            Ok([slot, u8::from(on), 2 - level / 25])
        }
        _ => bail!("Unknown Smart Dimming level."),
    }
}
fn read_slot(l: &mut Link, slot: u8) -> Result<Value> {
    check(l)?;
    ensure!((1..=5).contains(&slot), "Invalid onboard slot");
    let (on, index) = l.smart_dim(slot)?;
    Ok(Value::SmartDimming(on, index as u8 * 25))
}
pub(super) fn read(l: &mut Link) -> Result<Value> {
    Review::read(l).map(|(_, value)| value)
}

pub(super) struct Review {
    key: crate::model::Slot,
    receiver: Option<(u16, bool)>,
}
impl Review {
    pub(super) fn slot(&self) -> u8 {
        self.key.id
    }
    pub(super) fn read(l: &mut Link) -> Result<(Self, Value)> {
        check(l)?;
        let receiver = l.io.paired_receiver();
        let slot = onboard::active(l)?;
        let key = onboard::polling_key(l, slot)?;
        // A replacement can reuse both the slot number and the profile name.
        ensure!(
            key.identifies_bank(),
            "Refresh the mouse to identify the active onboard profile."
        );
        let review = Self { key, receiver };
        let value = read_slot(l, slot)?;
        review.guard(l)?;
        Ok((review, value))
    }
    fn guard(&self, l: &mut Link) -> Result<()> {
        check(l)?;
        ensure!(
            l.io.paired_receiver() == self.receiver,
            "Receiver changed. Refresh the device."
        );
        ensure!(
            onboard::polling_key(l, self.slot())? == self.key,
            "The active profile changed. Read controls again."
        );
        ensure!(
            l.io.paired_receiver() == self.receiver,
            "Receiver changed. Refresh the device."
        );
        Ok(())
    }
    pub(super) fn change(&self, l: &mut Link, old: Value, new: Value) -> Result<()> {
        let target = encode(self.slot(), new)?;
        self.guard(l)?;
        ensure!(
            read_slot(l, self.slot())? == old,
            "Smart Dimming changed. Refresh the mouse"
        );
        self.guard(l)?;
        let sent = crate::link::commands::SMART_DIMMING.write(l, 3, &target);
        // A device may apply the level before acknowledging it. Retry
        // the level read, never a write or a change of identity, even if
        // the original bank returns before the next attempt.
        for ms in [15, 100, 320, 700, 1100] {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            self.guard(l)?;
            let observed = read_slot(l, self.slot());
            self.guard(l)?;
            if observed.is_ok_and(|v| v == new) {
                return Ok(());
            }
        }
        sent?;
        bail!("Smart Dimming was sent but read-back did not match. Refresh before retrying.")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn routes_require_a_protocol_and_an_explicit_catalog_entry() {
        assert!(available(0xaa, None));
        assert!(!available(0xaa, Some(0xa4)));
        assert!(available(0xab, Some(0xa4)));
        assert!(!available(0xab, None));
        assert!(!available(0xab, Some(0x1234)));
        assert!(available(0xcc, None));
        assert!(available(0xcd, None));
        assert!(available(0xcd, Some(0xa4)));
        assert!(!available(0xce, None));
        assert!(!available(0xe7, None)); // Dedicated editor.
        for &pid in super::super::PRODUCTS.keys().filter(|&&pid| supported(pid)) {
            let spec = onboard::spec(pid).unwrap();
            assert_eq!((spec.protocol, spec.tx), ("rz25", 0x1f));
            assert!((1..=5).contains(&spec.slots));
        }
    }
}
