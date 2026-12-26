//! Per-slot Smart Illumination Control. See docs/basilisk-v3-pro-smart-dimming.md.
use super::{Link, Value, onboard};
use anyhow::{Result, bail, ensure};

pub fn unofficial_native(pid: u16) -> bool {
    matches!(pid, 0x00aa | 0x00ab)
}
/// Only explicit connection capabilities can enable a hardware command.
/// The panel name is used for provenance in the UI, never to infer a route.
pub fn supported(pid: u16) -> bool {
    super::PRODUCTS
        .get(&pid)
        .is_some_and(|p| p.controls.contains(&super::Control::SmartDimming))
}
/// Existing panel metadata describes feature provenance, not hardware routing.
pub fn official_model(model: u16) -> bool {
    model != 0xaa
        && crate::panels::for_tab(model, "Lighting")
            .iter()
            .any(|p| p.title == "Smart Dimming")
}
/// Existing callers use model() with the connection PID.
pub fn model(pid: u16) -> bool {
    supported(pid)
}
pub fn official_native(pid: u16) -> bool {
    supported(pid) && !unofficial_native(pid)
}
pub fn available(pid: u16, receiver: Option<u16>) -> bool {
    supported(pid)
        && match pid {
            0xaa => receiver.is_none(),
            0xab => receiver == Some(0xa4),
            // The radio transport separately verifies the paired child before each transfer.
            _ => receiver.is_none() || super::PRODUCTS[&pid].variant == "Receiver",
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
    check(l)?;
    let slot = onboard::active(l)?;
    let receiver = l.io.paired_receiver();
    let value = read_slot(l, slot)?;
    guard(l, slot, receiver)?;
    Ok(value)
}
// Keep the verified connection and active bank pinned across every read.
fn guard(l: &mut Link, slot: u8, receiver: Option<(u16, bool)>) -> Result<()> {
    check(l)?;
    ensure!(
        l.io.paired_receiver() == receiver,
        "Receiver changed. Refresh the device."
    );
    ensure!(
        onboard::active(l)? == slot,
        "The active profile changed. Read controls again."
    );
    ensure!(
        l.io.paired_receiver() == receiver,
        "Receiver changed. Refresh the device."
    );
    Ok(())
}
pub(super) fn change(l: &mut Link, old: Value, new: Value, expected: Option<u8>) -> Result<()> {
    check(l)?;
    // An intervening slot switch must not transfer permission to another
    // bank even when both banks have the same original dimming setting.
    let slot = match expected {
        Some(slot) => slot,
        None => onboard::active(l)?,
    };
    let receiver = l.io.paired_receiver();
    let target = encode(slot, new)?;
    ensure!(
        read_slot(l, slot)? == old,
        "Smart Dimming changed. Refresh the mouse"
    );
    guard(l, slot, receiver)?;
    let sent = crate::link::commands::SMART_DIMMING.write(l, 3, &target);
    // Retry reads only, as the dedicated native path does.
    let verified = l.confirm(
        |l| {
            guard(l, slot, receiver)?;
            let actual = read_slot(l, slot)?;
            guard(l, slot, receiver)?;
            Ok(actual == new)
        },
        "Smart Dimming",
    );
    if verified.is_ok() {
        return Ok(());
    }
    sent?;
    verified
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
