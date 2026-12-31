//! Some USB keyboards publish both a boot and an extended typing interface.
//! Never choose by enumeration order or take both. Only a user-initiated,
//! unambiguous Left Shift check can resolve this particular tie.
use super::{identity::NodeId, *};
use std::sync::Mutex;

const SHIFT: u16 = 42; // Linux KEY_LEFTSHIFT

fn id(file: &File) -> io::Result<NodeId> {
    NodeId::of(file)
}

// The ordered pair is specific to a physical arrival and both device nodes.
// Nothing about a keyboard interface is portable across reconnects.
static CHOICES: Mutex<BTreeMap<units::Unit, [NodeId; 2]>> = Mutex::new(BTreeMap::new());

pub fn eligible(unit: units::Unit) -> bool {
    !unit.bluetooth
        && crate::catalog::PRODUCTS
            .get(&unit.pid)
            .is_some_and(|p| matches!(p.family, "Keyboard" | "Laptop") && !p.bluetooth)
}
pub fn forget(unit: units::Unit) {
    if let Ok(mut choices) = CHOICES.lock() {
        choices.remove(&unit);
    }
}
pub fn identified(unit: units::Unit) -> bool {
    CHOICES
        .lock()
        .is_ok_and(|choices| choices.contains_key(&unit))
}
pub(super) fn preference(unit: units::Unit, files: &[(File, bool)]) -> Option<[usize; 2]> {
    preferred(
        unit,
        &files.iter().map(|(f, _)| id(f).ok()).collect::<Vec<_>>(),
    )
}
pub(super) fn preferred(unit: units::Unit, files: &[Option<NodeId>]) -> Option<[usize; 2]> {
    let [active, other] = *CHOICES.lock().ok()?.get(&unit)?;
    let find = |target| files.iter().position(|id| *id == Some(target));
    Some([find(active)?, find(other)?])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detection {
    Single,
    Identified,
    Ambiguous,
}

fn active(down: [bool; 2], again: [bool; 2]) -> Option<usize> {
    match down {
        [true, false] if again == down => Some(0),
        [false, true] if again == down => Some(1),
        _ => None,
    }
}

/// Called on a worker after an explicit click. No grab, event stream or
/// virtual keyboard. EVIOCGKEY reports the current state, including a key
/// which was already held when the user clicked.
pub fn identify(unit: units::Unit) -> Result<Detection> {
    ensure!(
        !crate::TEST_SUPPORT
            && crate::foreground::LINUX_SESSION.wayland
            && !crate::foreground::LINUX_SESSION.inherited_socket
            && eligible(unit),
        "Keyboard identification is unavailable"
    );
    forget(unit);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let stop = tokio::time::timeout(
                Duration::from_secs(1),
                crate::screencast::login_monitor(false, false),
            )
            .await??
            .context("Could not verify an unlocked desktop session.")?;
            ensure!(units::unique_usb(unit.pid)? == unit, "Input device changed");
            let mut nodes = selection::matching(unit, |keys, _| advertised(keys, SHIFT))?;
            nodes.retain(|(_, caps, _)| {
                selection::typing(caps) && caps.rel.is_empty() && caps.abs.is_empty()
            });
            if nodes.len() == 1 {
                return Ok(Detection::Single);
            }
            let [a, b] = nodes.as_slice() else {
                return Ok(Detection::Ambiguous);
            };
            for (file, caps, _) in &nodes {
                ensure!(
                    selection::allowed(caps, &capabilities(file.as_raw_fd(), 0)?),
                    "Unsupported keyboard interface"
                );
            }
            let held = |f: &File| bitmap(f.as_raw_fd(), STATE).map(|s| s.contains(&SHIFT));
            let first = [held(&a.0)?, held(&b.0)?];
            tokio::select! {
                biased;
                _=stop => anyhow::bail!("Desktop session changed"),
                _=tokio::time::sleep(Duration::from_millis(40)) => {}
            }
            let second = [held(&a.0)?, held(&b.0)?];
            let Some(index) = active(first, second) else {
                return Ok(Detection::Ambiguous);
            };
            ensure!(units::unique_usb(unit.pid)? == unit, "Input device changed");
            let pair = [id(&nodes[index].0)?, id(&nodes[1 - index].0)?];
            ensure!(pair[0] != pair[1], "Duplicate keyboard interface");
            let mut choices = CHOICES
                .lock()
                .map_err(|_| anyhow::anyhow!("Cannot select keyboard interface"))?;
            choices.retain(|u, _| u.pid != unit.pid || u.persistent() != unit.persistent());
            choices.insert(unit, pair);
            Ok(Detection::Identified)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_snapshots_must_identify_the_same_single_keyboard() {
        for a in [[true, true], [false, false], [true, false], [false, true]] {
            for b in [[true, true], [false, false], [true, false], [false, true]] {
                let choice = active(a, b);
                assert_eq!(choice.is_some(), a == b && a[0] != a[1]);
                if let Some(i) = choice {
                    assert!(a[i] && !b[1 - i]);
                }
            }
        }
    }
    #[test]
    fn keyboard_identity_is_session_and_connection_specific() {
        let unit = units::Unit::new(0x228, b"test", 1);
        assert!(eligible(unit));
        for pid in [0x99, 0xab, 0xf1, 0xffff] {
            assert!(!eligible(units::Unit::new(pid, b"test", 1)));
        }
        assert!(identify(unit).is_err());
        assert!(!identified(unit));
    }
}
