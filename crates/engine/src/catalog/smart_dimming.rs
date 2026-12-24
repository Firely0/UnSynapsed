//! Native Smart Dimming on the original Basilisk V3 Pro. See docs/basilisk-v3-pro-smart-dimming.md.
use super::{Link, Value, onboard};
use anyhow::{Result, bail, ensure};

pub fn unofficial_native(pid: u16) -> bool {
    matches!(pid, 0x00aa | 0x00ab)
}
pub fn official_model(model: u16) -> bool {
    model != 0xaa
        && crate::panels::for_tab(model, "Lighting")
            .iter()
            .any(|p| p.title == "Smart Dimming")
}
pub fn official_native(pid: u16) -> bool {
    super::PRODUCTS.get(&pid).is_some_and(|p| {
        official_model(p.model) && p.controls.contains(&super::Control::SmartDimming)
    })
}
pub fn model(pid: u16) -> bool {
    unofficial_native(pid) || official_native(pid)
}
fn route(pid: u16, receiver: Option<(u16, bool)>) -> bool {
    if unofficial_native(pid) {
        matches!(
            (pid, receiver),
            (0x00aa, None) | (0x00ab, Some((0x00a4, _)))
        )
    } else {
        official_native(pid)
    }
}
fn check(l: &Link) -> Result<()> {
    ensure!(
        route(l.pid, l.io.paired_receiver()),
        "Unsupported native Smart Dimming connection"
    );
    Ok(())
}
#[cfg(test)]
fn decode(slot: u8, data: &[u8]) -> Result<Value> {
    match data {
        [id, on @ 0..=1, raw @ 0..=2] if *id == slot && (1..=5).contains(&slot) => {
            Ok(Value::SmartDimming(*on == 1, (2 - *raw) * 25))
        }
        _ => bail!("Invalid Smart Dimming profile or reply"),
    }
}
fn encode(slot: u8, value: Value) -> Result<[u8; 3]> {
    match value {
        Value::SmartDimming(on, level @ (0 | 25 | 50)) if (1..=5).contains(&slot) => {
            Ok([slot, u8::from(on), 2 - level / 25])
        }
        _ => bail!("Invalid Smart Dimming value"),
    }
}
fn read_slot(l: &mut Link, slot: u8) -> Result<Value> {
    check(l)?;
    ensure!((1..=5).contains(&slot), "Invalid Smart Dimming slot");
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
        "Receiver pairing changed; refresh"
    );
    ensure!(
        onboard::active(l)? == slot,
        "Active profile changed; refresh"
    );
    ensure!(
        l.io.paired_receiver() == receiver,
        "Receiver pairing changed; refresh"
    );
    Ok(())
}
pub(super) fn change(l: &mut Link, old: Value, new: Value) -> Result<()> {
    check(l)?;
    let slot = onboard::active(l)?;
    let receiver = l.io.paired_receiver();
    let target = encode(slot, new)?;
    ensure!(read_slot(l, slot)? == old, "Smart Dimming changed; refresh");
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
    fn observed_levels_and_route_scope() {
        for (raw, level) in [(0, 50), (1, 25), (2, 0)] {
            for on in [false, true] {
                let bytes = [1, u8::from(on), raw];
                let value = Value::SmartDimming(on, level);
                assert_eq!(decode(1, &bytes).unwrap(), value);
                assert_eq!(encode(1, value).unwrap(), bytes);
            }
        }
        for bytes in [&[2, 1, 1][..], &[1, 2, 1], &[1, 1, 3], &[1, 1]] {
            assert!(decode(1, bytes).is_err());
        }
        assert!(encode(0, Value::SmartDimming(true, 25)).is_err());
        assert!(encode(1, Value::SmartDimming(true, 75)).is_err());
        assert!(route(0xaa, None));
        assert!(route(0xab, Some((0xa4, false))));
        assert!(!route(0xab, None));
        assert!(!route(0xab, Some((0x1234, false))));
        assert!(route(0xcc, None));
        assert!(route(0xcd, None));
        assert!(route(0xcd, Some((0xa4, false))));
        assert!(!route(0xce, None));
        // Official routes still require a successful native read before any write.
        assert!(official_native(0xcd));
        for model in [175, 199, 204, 208, 211, 214, 218, 221, 226, 235, 45066] {
            assert!(official_model(model), "missing official model {model}");
        }
        assert!(!unofficial_native(0xcd));
    }
}
