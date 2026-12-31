//! Match the controller, input interface and physical USB device by container.
//! No class-wide input subscription and no paths from saved profiles.
use super::super::protocol::{KEYPAD_WHEEL, PORTS, Source};
use crate::catalog::devnode::Node;
use crate::catalog::units::Unit;
use crate::catalog::usb_windows::{nodes, paths_for, product};
use anyhow::{Context, Result, ensure};
use windows_sys::{
    Win32::Devices::Properties::{
        DEVPKEY_Device_LowerFilters, DEVPKEY_Device_Parent, DEVPKEY_Device_Service,
        DEVPKEY_Device_UpperFilters, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
    },
    core::GUID,
};

const CONTROL: GUID = GUID::from_u128(0xe3be005d_d130_4910_88ff_09ae02f680e9);
const ACCESSORY: GUID = GUID::from_u128(0x601d9c3d_bc56_47bb_afcc_bc3809858d98);
const MISSING: &str = "No compatible filter found. This remap needs an installed Razer filter. UnSynapsed Controls is not available for download.";
const NO_CONTROL: &str = "The Razer input filter is installed, but its control interface is missing. Reconnect the device and check again.";

#[derive(Debug)]
struct MissingFilter;
impl std::fmt::Display for MissingFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(MISSING)
    }
}
impl std::error::Error for MissingFilter {}

fn exact(id: &str, bus: &str, pid: u16, ports: &[&str]) -> bool {
    let mut parts = id.split('\\');
    let (Some(b), Some(hw), Some(instance), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !instance.is_empty()
        && b.eq_ignore_ascii_case(bus)
        && ports
            .iter()
            .any(|port| hw.eq_ignore_ascii_case(&format!("VID_1532&PID_{pid:04X}&MI_{port}")))
}

fn single(bus: &str, missing: &'static str, matches: impl Fn(&str) -> bool) -> Result<String> {
    let mut candidates = nodes(bus)?.into_iter().filter(|s| matches(s));
    let id = candidates.next().context(missing)?;
    ensure!(
        candidates.next().is_none(),
        "Connect only one device of this model."
    );
    Ok(id)
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Route {
    Accessory(Vec<(Source, String)>),
    Existing { path: String, keypad: Option<Unit> },
}

fn child(input: &Node) -> Result<Option<String>> {
    let mut channels = vec![];
    for id in input.children()? {
        if id
            .to_ascii_uppercase()
            .starts_with("UNSYNAPSED\\CONTROLS\\")
        {
            channels.extend(paths_for(&ACCESSORY, &id)?);
        }
    }
    ensure!(channels.len() <= 1, "Ambiguous accessory interface");
    Ok(channels.pop())
}

// A receiver can use the wired model's RzDev service. The HID identifiers,
// control path, service and container must still belong to the receiver.
fn filter_ids(pid: u16) -> impl Iterator<Item = u16> {
    let wired = crate::catalog::PRODUCTS.get(&pid).filter(|p| {
        p.variant == "Receiver"
            && p.model != pid
            && Source::new(pid, 2).allowed() != 0
            && Source::new(pid, 2).allowed() == Source::new(p.model, 2).allowed()
    });
    std::iter::once(pid).chain(wired.map(|p| p.model))
}

// Some Tartarus Pro installations put RzDev_0244 below HidUsb on
// MI_01, leaving its first HID collection with just kbdhid. Neither
// the boot keyboard nor the wheel can borrow that filter.
fn extended_parent(
    pid: u16,
    index: usize,
    children: impl FnOnce() -> Result<Vec<String>>,
) -> Result<Option<String>> {
    if (pid, index) != (0x0244, 1) {
        return Ok(None);
    }
    let mut interfaces = children()?
        .into_iter()
        .filter(|id| exact(id, "USB", pid, &["01"]));
    let parent = interfaces.next();
    ensure!(interfaces.next().is_none(), "Ambiguous input interface");
    Ok(parent)
}

/// Only the vendor filter on the extended keyboard can require routing
/// keys away from an unfiltered boot keyboard. An isolated wheel, or an
/// already filtered boot interface, needs no change of device mode.
fn check_filters(pid: u16, present: u8, filtered: u8) -> Result<bool> {
    // The Tartarus V2 exposes a generic MI_00 boot keyboard alongside
    // RzDev_022b on MI_01&Col01. Its wheel is a separate MI_02 filter.
    // This exception applies only to the existing vendor backend.
    // https://us.forums.blizzard.com/en/d2r/t/bottom-half-of-the-screen-darkens-when-moving/129935
    let route_keys = pid == 0x022b && present & 0b011 == 0b011 && filtered & 0b001 == 0;
    let required = if route_keys {
        present & !0b001
    } else {
        present
    };
    let missing = required & !filtered;
    ensure!(required != 0 && filtered != 0, MissingFilter);
    ensure!(
        missing == 0,
        "The Razer filter is missing on USB interface MI_{}. Test the other controls separately.",
        PORTS[missing.trailing_zeros() as usize]
    );
    Ok(route_keys)
}

/// Resolve the whole group before opening it. Prefer the independent
/// driver. An incomplete installation must never mix two backends.
pub(super) fn route(pid: u16, mask: u32) -> Result<Route> {
    let usb = single(
        "USB",
        "Connect the device or its USB receiver and try again.",
        |id| product(id, |_| true) == Some((pid, false)) && crate::catalog::units::node(pid, id),
    )?;
    let device = Node::locate(&usb)?;
    let parent = device.container()?;
    let hids = nodes("HID")?;
    let mut ports = Vec::new();
    let mut inputs = Vec::new();
    let mut primary = 0;
    for (index, port) in PORTS.iter().enumerate() {
        let source = Source::new(pid, index as u16);
        let selected = mask & source.allowed();
        if selected == 0 {
            continue;
        }
        ensure!(source.accepts(selected), "Invalid accessory selection");
        let mut matched = hids
            .iter()
            .filter(|id| exact(id, "HID", pid, &[port]) && crate::catalog::units::node(pid, id));
        let Some(hid) = matched.next() else {
            ensure!(
                index == 1,
                "Missing the device's dedicated USB input interface"
            );
            continue;
        };
        ensure!(matched.next().is_none(), "Ambiguous input interface");
        let input = Node::locate(hid)?;
        let service = if selected & KEYPAD_WHEEL == 0 {
            "kbdhid"
        } else {
            "mouhid"
        };
        ensure!(
            parent == input.container()?
                && input.contains(&DEVPKEY_Device_Service, DEVPROP_TYPE_STRING, service)?,
            "Unexpected input interface. Reconnect this device and retry."
        );
        if index != 1 {
            primary |= selected;
        }
        if let Some(path) = child(&input)? {
            ports.push((source, path));
        }
        inputs.push((index, input));
    }
    ensure!(mask != 0 && primary == mask, "Unsupported input selection");
    if !ports.is_empty() {
        ensure!(
            ports.len() == inputs.len(),
            "UnSynapsed Controls is missing a required interface. Reconnect the device."
        );
        return Ok(Route::Accessory(ports));
    }

    // Compatibility with an already installed vendor filter. Never load,
    // install or start any vendor software, or fall back after a failed test.
    let (mut present, mut filtered) = (0, 0);
    for (index, input) in inputs {
        present |= 1 << index;
        let mut upper = false;
        for id in filter_ids(pid) {
            if input.contains(
                &DEVPKEY_Device_UpperFilters,
                DEVPROP_TYPE_STRING_LIST,
                &format!("RzDev_{id:04x}"),
            )? {
                upper = true;
                break;
            }
        }
        if upper {
            filtered |= 1 << index;
        } else if let Some(id) = extended_parent(pid, index, || device.children())? {
            let interface = Node::locate(&id)?;
            ensure!(
                interface.container()? == parent
                    && input.contains(&DEVPKEY_Device_Parent, DEVPROP_TYPE_STRING, &id)?
                    && interface.contains(
                        &DEVPKEY_Device_Service,
                        DEVPROP_TYPE_STRING,
                        "HidUsb"
                    )?,
                "Unexpected input interface. Reconnect this device and retry."
            );
            if interface.contains(
                &DEVPKEY_Device_LowerFilters,
                DEVPROP_TYPE_STRING_LIST,
                &format!("RzDev_{pid:04x}"),
            )? {
                filtered |= 1 << index;
            }
        }
    }
    let keypad = if check_filters(pid, present, filtered)? {
        Some(Unit::new(pid, &parent, device.arrival()?))
    } else {
        None
    };
    let control = single("RZCONTROL", NO_CONTROL, |id| {
        exact(id, "RZCONTROL", pid, &["00", "01", "02"]) && crate::catalog::units::node(pid, id)
    })?;
    let driver = Node::locate(&control)?;
    ensure!(
        parent == driver.container()?
            && driver.contains(&DEVPKEY_Device_Service, DEVPROP_TYPE_STRING, "RzCommon")?,
        "The Razer control interface does not match this device. Reconnect it and check again."
    );
    let mut paths = paths_for(&CONTROL, &control)?;
    ensure!(
        paths.len() == 1,
        "Expected one Razer control path, found {}. Reconnect the device.",
        paths.len()
    );
    Ok(Route::Existing {
        path: paths.remove(0),
        keypad,
    })
}

/// Read PnP metadata on demand. Do not open a handle or request a mode
/// change. The replacement test always performs its own fresh discovery.
pub fn windows_support(pid: u16) -> WindowsSupport {
    describe_support(pid, route)
}

// This is a read-only eligibility check, never a filter claim. Only an
// explicitly absent filter permits starting the independent key routes.
// In particular a changed device, access error or ambiguous match aborts.
pub(in crate::catalog::onboard::local) fn missing_wheel_filter(
    pid: u16,
) -> Result<Option<&'static str>> {
    wheel_status(route(pid, super::super::protocol::ROTATION))
}

fn wheel_status(result: Result<Route>) -> Result<Option<&'static str>> {
    match result {
        Ok(_) => Ok(None),
        Err(e) if e.is::<MissingFilter>() => Ok(Some(MISSING)),
        Err(e) => Err(e),
    }
}

type Check = Result<&'static str, String>;

/// Results from a single read-only probe. These hold neither a handle
/// nor a device path and never authorize replacing a control.
#[derive(Debug)]
pub enum WindowsSupport {
    Independent,
    Group(&'static str, Check),
    Separate { keypad: Check, wheel: Check },
}

impl WindowsSupport {
    fn result(check: &Check) -> &str {
        match check {
            Ok(text) => text,
            Err(error) => error,
        }
    }

    pub fn for_input(&self, route: crate::catalog::onboard::inputs::Route) -> Option<&str> {
        match self {
            Self::Independent => None,
            Self::Group(_, check) => Some(Self::result(check)),
            Self::Separate { keypad, wheel } => {
                Some(Self::result(if route.pulse() { wheel } else { keypad }))
            }
        }
    }

    pub fn summary(&self) -> String {
        let (mut status, can_test) = match self {
            Self::Independent => {
                return "This device has no local assignments that require a Windows input filter."
                    .into();
            }
            Self::Group(label, check) => {
                (format!("{label}\n{}", Self::result(check)), check.is_ok())
            }
            Self::Separate { keypad, wheel } => {
                let mut status = format!(
                    "Keypad and thumbstick\n{}\n\nWheel\n{}",
                    Self::result(keypad),
                    Self::result(wheel)
                );
                if keypad.is_ok() && wheel.is_ok() {
                    status.push_str("\n\nTest each group separately. They cannot be combined.");
                }
                (status, keypad.is_ok() || wheel.is_ok())
            }
        };
        if can_test {
            status.push_str("\n\nThis check reads device information only. Use Test replacement to verify your selected controls.");
        }
        status
    }
}

fn describe_support(pid: u16, lookup: impl Fn(u16, u32) -> Result<Route>) -> WindowsSupport {
    let keys = Source::new(pid, 0).allowed();
    let wheel = Source::new(pid, 2).allowed();
    let mask = keys | wheel;
    if mask == 0 {
        return WindowsSupport::Independent;
    }
    let check = |mask| match lookup(pid, mask) {
        Ok(Route::Accessory(_)) => Ok("UnSynapsed Controls detected."),
        Ok(Route::Existing { .. }) => Ok("Razer filter detected. Synapse can stay closed."),
        Err(e) => Err(format!("{e:#}")),
    };
    let found = check(mask);
    if keys == 0 {
        let label = if wheel & KEYPAD_WHEEL != 0 {
            "Keyboard wheel"
        } else {
            "Side buttons"
        };
        return WindowsSupport::Group(label, found);
    }
    const ALL: &str = "Keypad, wheel and thumbstick";
    if found.is_ok() {
        return WindowsSupport::Group(ALL, found);
    }
    let keypad = check(keys);
    let wheel = check(wheel);
    if keypad.is_err() && keypad == wheel {
        WindowsSupport::Group(ALL, keypad)
    } else {
        WindowsSupport::Separate { keypad, wheel }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel_preflight_accepts_only_a_confirmed_missing_filter_as_unavailable() -> Result<()> {
        let missing = check_filters(0x0228, 0b100, 0).unwrap_err();
        assert_eq!(wheel_status(Err(missing))?, Some(MISSING));
        assert!(wheel_status(Err(anyhow::anyhow!(MISSING))).is_err());
        assert!(wheel_status(Err(anyhow::anyhow!("Ambiguous input interface"))).is_err());
        assert_eq!(
            wheel_status(Ok(Route::Existing {
                path: "mock".into(),
                keypad: None
            }))?,
            None
        );
        Ok(())
    }

    #[test]
    fn support_check_distinguishes_independent_and_existing_filters() {
        let independent = describe_support(0x0226, |pid, mask| {
            assert_eq!(pid, 0x0226);
            assert_eq!(mask, super::super::super::protocol::ROTATION);
            Ok(Route::Accessory(vec![(
                Source::new(pid, 2),
                "private path".into(),
            )]))
        });
        assert!(
            independent
                .summary()
                .contains("UnSynapsed Controls detected")
        );
        assert!(!independent.summary().contains("private path"));
        let existing = describe_support(0x0053, |_, mask| {
            assert_eq!(mask, 0xfff);
            Ok(Route::Existing {
                path: "private path".into(),
                keypad: None,
            })
        });
        assert!(existing.summary().contains("Razer filter detected"));
        assert!(!existing.summary().contains("private path"));
        let missing = describe_support(0x0244, |_, _| anyhow::bail!(MISSING));
        assert!(missing.summary().contains("No compatible filter"));
        assert!(!missing.summary().contains("Test replacement"));
        assert!(missing.summary().contains("not available for download"));
        assert!(existing.summary().contains("Test replacement"));
        let missing = describe_support(0x0226, |_, _| anyhow::bail!(NO_CONTROL));
        assert!(!missing.summary().contains("Test replacement"));
        assert!(missing.summary().contains("Reconnect"));
        let unrelated = describe_support(0x02eb, |_, _| panic!("unexpected PnP scan"));
        assert!(unrelated.summary().contains("no local assignments"));
    }

    #[test]
    fn tartarus_v2_boot_keyboard_does_not_mask_the_filtered_keypad() {
        assert!(check_filters(0x022b, 0b111, 0b110).unwrap());
        assert!(check_filters(0x022b, 0b011, 0b010).unwrap());
        for mask in [0b001, 0b011, 0b100, 0b111] {
            assert!(!check_filters(0x022b, mask, mask).unwrap());
            assert!(!check_filters(0x0244, mask, mask).unwrap());
        }
        assert!(check_filters(0x022b, 0b011, 0b001).is_err());
        assert!(check_filters(0x022b, 0b111, 0b010).is_err());
        assert!(check_filters(0x022b, 0b100, 0).is_err());
        assert!(check_filters(0x0244, 0b111, 0b110).is_err());
        assert!(check_filters(0x0053, 0b110, 0b010).is_err());
        let message = describe_support(0x022b, |pid, mask| {
            if mask == Source::new(pid, 0).allowed() {
                Ok(Route::Existing {
                    path: "private path".into(),
                    keypad: None,
                })
            } else {
                anyhow::bail!(MISSING)
            }
        });
        use crate::catalog::onboard::inputs::Route as Input;
        assert_eq!(message.for_input(Input::Volume(true)), Some(MISSING));
        assert!(
            message
                .for_input(Input::Stick(false))
                .unwrap()
                .starts_with("Razer filter")
        );
        assert!(
            message
                .summary()
                .contains("Keypad and thumbstick\nRazer filter detected")
        );
        assert!(message.summary().contains("Wheel\nNo compatible filter"));
        assert!(message.summary().contains("Test replacement"));
        assert!(!message.summary().contains("private path"));
    }

    #[test]
    fn tartarus_pro_extended_keyboard_can_have_a_usb_lower_filter() -> Result<()> {
        // Public PnP tree, RzDev_0244 on HID 00, USB 01 and HID 02.
        // https://us.forums.blizzard.com/en/wow/t/langren-game-crashing/1011887
        let extended = r"USB\VID_1532&PID_0244&MI_01\port";
        let interfaces = || {
            Ok(vec![
                extended.replace("MI_01", "MI_00"),
                extended.replace("MI_01", "MI_02"),
                extended.replace("0244", "022B"),
                extended.replace("USB", "HID"),
                extended.into(),
            ])
        };
        assert_eq!(
            extended_parent(0x0244, 1, interfaces)?.as_deref(),
            Some(extended)
        );
        for (pid, index) in [(0x0244, 0), (0x0244, 2), (0x022b, 1), (0x53, 1)] {
            assert!(extended_parent(pid, index, || panic!("wrong source"))?.is_none());
        }
        assert!(extended_parent(0x0244, 1, || Ok(vec![]))?.is_none());
        assert!(extended_parent(0x0244, 1, || Ok(vec![extended.into(), extended.into()])).is_err());
        assert!(check_filters(0x0244, 0b111, 0b101).is_err());
        assert!(check_filters(0x0244, 0b111, 0b011).is_err());
        assert!(!check_filters(0x0244, 0b111, 0b111)?);
        Ok(())
    }

    #[test]
    fn receiver_driver_must_belong_to_the_same_wheel_model() {
        assert_eq!(filter_ids(0x02d2).collect::<Vec<_>>(), [0x02d2, 0x02d4]);
        assert_eq!(filter_ids(0x02d4).collect::<Vec<_>>(), [0x02d4]);
        assert_eq!(filter_ids(0x02d3).collect::<Vec<_>>(), [0x02d3]);
        assert_eq!(filter_ids(0x00e8).collect::<Vec<_>>(), [0x00e8]);
    }

    #[test]
    fn exact_keyboard_interface_excludes_mice_and_related_receivers() {
        let target = r"HID\VID_1532&PID_02c4&MI_02\usb";
        let ok = |s: &str| exact(s, "HID", 0x2c4, &["02"]);
        assert!(ok(target));
        assert!(ok(&target.to_ascii_lowercase()));
        for different in ["01&Col02", "02&Col01", "02A", "00", "01"] {
            assert!(!ok(&target.replace("MI_02", &format!("MI_{different}"))));
        }
        assert!(!ok(&target.replace("1532", "1234")));
        assert!(!ok(&target.replace("02c4", "02c2")));
        assert!(!ok(&target.replace("HID", "USB")));
        assert!(!ok(&format!(r"{target}\extra")));
    }
}
