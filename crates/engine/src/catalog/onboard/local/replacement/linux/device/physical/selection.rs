//! Scope by physical source and by the capabilities of the opened event
//! node. Never guess between a boot and a second keyboard collection.
use super::*;
use crate::{game_keys::mouse_ports, keycodes::code};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Key(u16),
    Wheel { horizontal: bool, precise: bool },
}
const MACRO1: u16 = 0x290;
const POWER: u16 = 116;
fn keyboard_macro(pid: u16, u: u8) -> Option<u16> {
    if matches!(pid, 0x011a | 0x011b) && (104..=108).contains(&u) {
        Some(MACRO1 + u16::from(u - 104))
    } else {
        None
    }
}
fn source(pid: u16, u: u8, key: impl Fn(u16) -> bool, rel: impl Fn(u16) -> bool) -> Option<Source> {
    if let Some(k) = keyboard_macro(pid, u).filter(|&k| key(k)) {
        return Some(Source::Key(k));
    }
    let k = match u {
        k if k == Button::Right as u8 => 0x111,
        k if k == Button::Middle as u8 => MIDDLE,
        k if k == Button::Back as u8 => 0x113,
        k if k == Button::Forward as u8 => 0x114,
        k if Button::pulse(k) => {
            let horizontal = k == Button::LeftTilt as u8 || k == Button::RightTilt as u8;
            let (low, high) = if horizontal {
                (HWHEEL, HWHEEL_HI)
            } else {
                (WHEEL, WHEEL_HI)
            };
            return (rel(low) || rel(high)).then(|| Source::Wheel {
                horizontal,
                precise: rel(high),
            });
        }
        SLEEP => 142,
        _ => code(u)?,
    };
    (k != POWER && key(k)).then_some(Source::Key(k))
}

// A sibling interface can advertise ordinary typing keys too.
// Require the exact interface both before opening and for each control if
// the same profile requests a mix of pointer and thumb-pad inputs.
pub(super) fn interface(unit: units::Unit, path: &Path) -> Option<u16> {
    if !mouse_ports::wayland(unit.pid) {
        return None;
    }
    let parent = units::sysfs::hid(unit, path)?.parent()?;
    if usb_number(parent, "bInterfaceClass") != Some(3) {
        return None;
    }
    usb_number(parent, "bInterfaceNumber")
}

fn matches_port(pid: u16, u: u8, port: Option<u16>) -> bool {
    mouse_ports::interface(pid, u)
        .is_none_or(|required| mouse_ports::wayland(pid) && port == Some(required.into()))
}

// The razermouse driver advertises both event types at once. Only use
// the two button codes when the driver explicitly reports button mode.
// Other drivers may map 6 and 7 in the opposite order.
pub(super) fn tilt_buttons(unit: units::Unit, path: &Path) -> bool {
    if !mouse_ports::tilt(unit.pid) {
        return false;
    }
    let Some(hid) = units::sysfs::hid(unit, path) else {
        return false;
    };
    hid.join("driver")
        .canonicalize()
        .is_ok_and(|d| d.file_name().is_some_and(|n| n == "razermouse"))
        && fs::read_to_string(hid.join("tilt_hwheel")).is_ok_and(|v| v.trim() == "0")
}

pub(super) fn candidate(caps: &Caps, pid: u16, u: u8) -> Option<Source> {
    if !matches_port(pid, u, caps.interface) {
        return None;
    }
    if caps.tilt_buttons && mouse_ports::tilt(pid) {
        let k = match u {
            k if k == Button::LeftTilt as u8 => Some(0x116), // BTN_BACK
            k if k == Button::RightTilt as u8 => Some(0x115), // BTN_FORWARD
            _ => None,
        };
        if let Some(code) = k {
            return caps.key.contains(&code).then_some(Source::Key(code));
        }
    }
    source(pid, u, |v| caps.key.contains(&v), |v| caps.rel.contains(&v))
}

pub(super) fn choose(
    candidates: &[Caps],
    pid: u16,
    u: u8,
    preference: Option<[usize; 2]>,
) -> Result<(usize, Source)> {
    let matches = |caps: &Caps| candidate(caps, pid, u);
    let mapped = keyboard_macro(pid, u).map(Source::Key);
    let kernel = mapped.is_some() && candidates.iter().any(|c| matches(c) == mapped);
    let mut options = candidates.iter().enumerate().filter_map(|(i, c)| {
        let source = matches(c)?;
        (!kernel || Some(source) == mapped).then_some((i, source))
    });
    let first = options
        .next()
        .context("Linux did not expose all selected controls on this device.")?;
    let Some(second) = options.next() else {
        return Ok(first);
    };
    // No preference for a wheel, a macro collection or an ambiguous
    // receiver. Both candidates must still be the same typing pair.
    if options.next().is_none()
        && first.1 == second.1
        && matches!(first.1, Source::Key(k) if k < MACRO1)
        && !mouse_ports::eligible(pid, u)
        && !Button::source(u)
        && u != SLEEP
        && typing(&candidates[first.0])
        && typing(&candidates[second.0])
    {
        match preference {
            Some([a, b]) if (a, b) == (first.0, second.0) => return Ok(first),
            Some([a, b]) if (a, b) == (second.0, first.0) => return Ok(second),
            _ => anyhow::bail!(
                "More than one keyboard interface matches. Identify the keyboard in Settings > Devices > Linux device permissions."
            ),
        }
    }
    anyhow::bail!("More than one Linux input interface matches this control.")
}

pub(super) struct Group {
    pub(super) nodes: Vec<Node>,
    pub(super) native_macros: bool,
}

pub(super) fn typing(caps: &Caps) -> bool {
    (4..=29)
        .chain([40, 44, 0xe0, 0xe1])
        .all(|u| code(u).is_some_and(|k| caps.key.contains(&k)))
}
pub(super) fn allowed(caps: &Caps, types: &[u16]) -> bool {
    // An ordinary keyboard with a broad HID array (07:00..FF) advertises
    // KEY_POWER even without a physical power button. Require a full typing
    // row set before allowing that bit. A separate power/consumer interface
    // stays out, and POWER is never a mapping source. EV_LED and EV_REP
    // are keyboard output/settings only.
    caps.abs.is_empty()
        && (!caps.key.contains(&POWER) || (caps.rel.is_empty() && typing(caps)))
        && types
            .iter()
            .all(|t| matches!(*t, 0 | KEY | REL | MSC | 17 | 20))
        && !caps
            .key
            .iter()
            .any(|&k| matches!(k, 0x120..=0x14f | 0x220..=0x223))
        && caps
            .rel
            .iter()
            .all(|r| matches!(*r, 0 | 1 | HWHEEL | WHEEL | WHEEL_HI | HWHEEL_HI))
}

/// Verify both the device identity and the opened file. The predicate is only
/// a filter on advertised capabilities, never evidence of device identity.
pub(super) fn matching(
    unit: units::Unit,
    wanted: impl Fn(&str, &str) -> bool,
) -> Result<Vec<(File, Caps, bool)>> {
    matching_source(units::sysfs::Input::usb(unit)?, |_, keys, rel| {
        wanted(keys, rel)
    })
}

fn matching_source(
    device: units::sysfs::Input,
    wanted: impl Fn(Option<u16>, &str, &str) -> bool,
) -> Result<Vec<(File, Caps, bool)>> {
    ensure!(
        !crate::TEST_SUPPORT,
        "Linux input is unavailable during tests"
    );
    let mut candidates = Vec::new();
    for (name, path) in device.events()? {
        let capabilities = path
            .parent()
            .context("No Linux input node")?
            .join("capabilities");
        let keys = fs::read_to_string(capabilities.join("key"))?;
        let rel = fs::read_to_string(capabilities.join("rel"))?;
        let port = interface(device.unit(), &path);
        if !wanted(port, &keys, &rel) {
            continue;
        }
        let (file, mut c) = open_input(device.evdev_id(), name.as_ref(), &path)?;
        c.interface = port;
        c.tilt_buttons = port == Some(0) && tilt_buttons(device.unit(), &path);
        let hid = device.hid(&path).context("Input device changed")?;
        let kernel = hid
            .join("driver")
            .canonicalize()
            .is_ok_and(|d| d.file_name().is_some_and(|n| n == "razer"));
        candidates.push((file, c, kernel));
    }
    Ok(candidates)
}

pub(super) fn nodes(device: units::sysfs::Input, requested: &[u8]) -> Result<Group> {
    let unit = device.unit();
    let pid = unit.pid;
    let mut files = Vec::new();
    let mut caps = Vec::new();
    for (file, c, kernel) in matching_source(device, |port, keys, rel| {
        requested.iter().any(|&u| {
            matches_port(pid, u, port)
                && source(pid, u, |c| advertised(keys, c), |c| advertised(rel, c)).is_some()
        })
    })? {
        files.push((file, kernel));
        caps.push(c);
    }
    let mut frames = BTreeMap::<usize, Frame>::new();
    let mut native_macros = false;
    let preference = keyboard::preference(unit, &files);
    for &u in requested {
        let (index, kind) = choose(&caps, pid, u, preference)?;
        if matches!(kind, Source::Key(k) if k>=MACRO1) && files[index].1 {
            native_macros = true;
        }
        frames.entry(index).or_default().configure(kind, u)?;
    }
    let mut nodes = Vec::new();
    for (i, (file, _)) in files.into_iter().enumerate() {
        let Some(frame) = frames.remove(&i) else {
            continue;
        };
        let fd = file.as_raw_fd();
        ensure!(
            allowed(&caps[i], &capabilities(fd, 0)?),
            "This Linux input also controls an unsupported device."
        );
        let mirror = caps[i].mirror(fd, b"UnSynapsed local controls")?;
        nodes.push(Node {
            identity: identity::Identity::checked_source(device, &file)?,
            file,
            mirror,
            frame,
            grabbed: false,
        });
    }
    Ok(Group {
        nodes,
        native_macros,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn keys(k: &[u16]) -> Caps {
        Caps {
            interface: None,
            tilt_buttons: false,
            key: k.into(),
            abs: vec![],
            rel: vec![],
            msc: vec![],
        }
    }
    #[test]
    fn mouse_button_sessions_require_the_exact_pointer_and_thumb_usb_interfaces() {
        let node = |interface| Caps {
            interface,
            rel: vec![WHEEL],
            ..keys(&[code(30).unwrap(), 0x111])
        };
        let all = [node(Some(2)), node(None), node(Some(1)), node(Some(0))];
        let pick = |count, pid, usage| choose(&all[..count], pid, usage, None).map(|(i, _)| i);
        for pid in [0x15, 0x1f, mouse_ports::EPIC_WIRED, mouse_ports::EPIC_DOCK] {
            assert!(pick(2, pid, 30).is_err());
            assert_eq!(pick(4, pid, 30).unwrap(), 2);
            assert!(choose(&[node(Some(1)), node(Some(1))], pid, 30, None).is_err());
        }
        assert_eq!(pick(4, 0x40, 30).unwrap(), 0);
        for pid in [0x2e, 0x36] {
            assert!(pick(4, pid, 30).is_err());
        }
        for u in [Button::Right as u8, Button::Up as u8] {
            for pid in [0x25, mouse_ports::EPIC_DOCK, 0x45] {
                assert!(pick(3, pid, u).is_err());
                assert_eq!(pick(4, pid, u).unwrap(), 3);
            }
            assert_eq!(pick(1, mouse_ports::EPIC_WIRED, u).unwrap(), 0);
        }
        assert_eq!(pick(1, 0x0228, 30).unwrap(), 0);
    }

    #[test]
    fn legacy_tilt_needs_a_distinct_signal_on_the_mouse_interface() {
        for pid in [0x3e, 0x3f, 0x40, 0x44, 0x45] {
            for (tilt, code) in [(Button::LeftTilt, 0x116), (Button::RightTilt, 0x115)] {
                let u = tilt as u8;
                let mut c = Caps {
                    interface: Some(0),
                    rel: vec![WHEEL],
                    ..keys(&[0x115, 0x116])
                };
                assert_eq!(candidate(&c, pid, u), None);
                c.rel.extend([HWHEEL, HWHEEL_HI]);
                assert_eq!(
                    candidate(&c, pid, u),
                    Some(Source::Wheel {
                        horizontal: true,
                        precise: true
                    })
                );
                c.tilt_buttons = true;
                assert_eq!(candidate(&c, pid, u), Some(Source::Key(code)));
                c.interface = Some(1);
                assert_eq!(candidate(&c, pid, u), None);
                c.interface = Some(0);
                c.key.retain(|&k| k != code);
                assert_eq!(candidate(&c, pid, u), None);
            }
        }
    }

    #[test]
    fn require_a_unique_switch_on_one_safe_device() {
        let a = code(4).unwrap();
        let plain = keys(&[a]);
        assert!(allowed(&plain, &[0, 1, 4, 17, 20]));
        assert!(!allowed(&plain, &[0, 1, 4, 21]));
        assert!(!allowed(&keys(&[a, 0x130]), &[0, 1]));
        assert!(!allowed(&keys(&[a, 116]), &[0, 1]));
        assert!(choose(&[keys(&[a]), plain], 0x0228, 4, None).is_err());
        assert!(choose(&[keys(&[a])], 0x0228, 5, None).is_err());
        assert_eq!(
            choose(&[keys(&[a])], 0x0228, 4, None).unwrap(),
            (0, Source::Key(a))
        );
        let mac = [keys(&[code(104).unwrap()]), keys(&[MACRO1])];
        assert_eq!(
            choose(&mac, 0x011b, 104, None).unwrap(),
            (1, Source::Key(MACRO1))
        );
        assert_eq!(choose(&mac, 0x0228, 104, None).unwrap().0, 0);
    }
    #[test]
    fn a_typing_choice_only_resolves_the_two_confirmed_nodes() {
        let codes = (4..=29)
            .chain([40, 44, 0xe0, 0xe1])
            .map(|k| code(k).unwrap())
            .collect::<Vec<_>>();
        let both = [keys(&codes), keys(&codes), keys(&codes)];
        let pick = |count, choice| choose(&both[..count], 0x0228, 4, choice).map(|(i, _)| i);
        assert!(pick(2, None).is_err());
        assert_eq!(pick(2, Some([1, 0])).unwrap(), 1);
        assert_eq!(pick(2, Some([0, 1])).unwrap(), 0);
        assert!(pick(3, Some([0, 1])).is_err());
        assert!(pick(2, Some([0, 2])).is_err());
        assert!(
            choose(
                &[keys(&codes), keys(&[code(4).unwrap()])],
                0x0228,
                4,
                Some([0, 1])
            )
            .is_err()
        );
    }
    #[test]
    fn a_full_hid_keyboard_array_is_not_a_dedicated_power_switch() {
        // EVIOCGBIT from Linux 6.8 hid-generic for an eight-byte keyboard
        // report with modifiers and six usages in the 0x00..0xff range.
        let mask = "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe";
        let mut c = keys(
            &(0..=255)
                .filter(|&k| advertised(mask, k))
                .collect::<Vec<_>>(),
        );
        let types = [0, 1, 4, 17, 20];
        assert!(c.key.contains(&POWER));
        assert!(allowed(&c, &types));
        assert!(
            !(0..=255).any(|u| source(0x0228, u, |_| true, |_| false) == Some(Source::Key(POWER)))
        );
        assert!(!allowed(&keys(&[POWER, 142]), &[0, 1, 4]));
        c.rel.push(0);
        assert!(!allowed(&c, &types));
        c.rel.clear();
        c.key.retain(|&k| k != code(4).unwrap());
        assert!(!allowed(&c, &types));
    }

    #[test]
    fn wheel_buttons_and_typing_collections_stay_separate() {
        let mut pointer = keys(&[0x110, 0x111, 0x112, 0x113, 0x114]);
        pointer.rel = vec![0, 1, WHEEL, HWHEEL, WHEEL_HI];
        let caps = [pointer, keys(&[code(4).unwrap()])];
        assert_eq!(
            choose(&caps, 1, Button::Back as u8, None).unwrap(),
            (0, Source::Key(0x113))
        );
        assert_eq!(
            choose(&caps, 1, Button::Up as u8, None).unwrap(),
            (
                0,
                Source::Wheel {
                    horizontal: false,
                    precise: true
                }
            )
        );
        assert_eq!(
            choose(&caps, 1, Button::LeftTilt as u8, None).unwrap(),
            (
                0,
                Source::Wheel {
                    horizontal: true,
                    precise: false
                }
            )
        );
        assert_eq!(choose(&caps, 1, 4, None).unwrap().0, 1);
    }
}
