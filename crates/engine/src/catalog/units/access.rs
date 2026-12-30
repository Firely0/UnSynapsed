//! Optional Linux access to a physical USB control interface. Never grant
//! every hidraw node, a whole USB bus or evdev input. Pairing permissions
//! stay separate from ordinary controls.
use crate::catalog::{PRODUCTS, Product, emote};
use hidapi::{BusType, DeviceInfo, HidError};

fn audio_interface(p: &Product) -> Option<i32> {
    match p.family {
        // Only the display PID needs HID access. The audio adapter is 0524.
        "Microphone" if p.pid == emote::PID => Some(emote::INTERFACE),
        "Audio" | "Audio earphones" | "Earbuds" | "Speaker" | "Mixer" | "Microphone" => p.interface,
        _ => None,
    }
}

pub fn interface(pid: u16) -> Option<i32> {
    let product = PRODUCTS.get(&pid)?;
    if crate::pairing::fixed_children(pid).is_some() {
        return Some(0);
    }
    if product.bluetooth || product.variant == "Shared" {
        return None;
    }
    if product.dedicated() {
        let mut routes = crate::routes::ROUTES.iter().filter(|r| r.pid == pid);
        let i = routes.next()?.interface;
        return routes.all(|r| r.interface == i).then_some(i);
    }
    // Non-HID transports and devices identified by usage alone cannot
    // safely use an interface number from a different product.
    audio_interface(product).or(product.interface)
}

/// Copyable instructions only. Build both the rule and its filename from
/// validated numbers, never device strings, paths or application settings.
pub fn commands(pid: u16) -> Option<String> {
    Some(setup(pid, interface(pid)?, false))
}

#[derive(Clone)]
pub enum Permission {
    WholeUsb(String),
    DpiButtons(String),
}

/// Check the actual USB layout off the UI thread before offering any
/// additional permission. Never replace the mouse's normal control rule.
pub fn permission_check(unit: super::Unit) -> Option<impl FnOnce() -> Option<Permission>> {
    let direct = super::feature::check_usb(unit);
    let buttons = crate::catalog::onboard::local::dpi::permission_check(unit);
    if direct.is_none() && buttons.is_none() {
        return None;
    }
    Some(move || {
        if direct.is_some_and(|check| check()) {
            Some(Permission::WholeUsb(direct_rule(unit.pid)))
        } else if buttons.is_some_and(|check| check()) {
            Some(Permission::DpiButtons(dpi_rule(unit.pid)))
        } else {
            None
        }
    })
}

// The HID driver, USB interface and physical device are three separate
// parents. Do not give desktop apps access to an ordinary keyboard or to
// reports converted to keystrokes by the razermouse driver.
fn dpi_rule(pid: u16) -> String {
    button_rule(pid, 1, [0, 1], false)
}

/// Only construct after identifying a unique private array on this USB unit.
/// Never add input permissions to normal device setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseButtons {
    pid: u16,
    index: u8,
    protocol: [u8; 2],
}
impl MouseButtons {
    pub(crate) fn for_hypershift(
        pid: u16,
        index: i32,
        [class, sub, proto]: [u8; 3],
    ) -> Option<Self> {
        let index = u8::try_from(index).ok()?;
        (index != 0
            && class == 3
            && matches!((sub, proto), (0, 0 | 1) | (1, 1))
            && interface(pid).is_some_and(|ctl| ctl != i32::from(index)))
        .then_some(Self {
            pid,
            index,
            protocol: [sub, proto],
        })
    }
    pub fn command(self) -> String {
        button_rule(self.pid, self.index, self.protocol, true)
    }
}

fn button_rule(pid: u16, index: u8, [subclass, protocol]: [u8; 2], hypershift: bool) -> String {
    let (key, suffix) = if hypershift {
        ("SHIFT", "hypershift")
    } else {
        ("DPI", "dpi")
    };
    format!(
        r#"printf '%s\n' 'ACTION=="add|change", SUBSYSTEM=="hidraw", DRIVERS=="hid-generic", ENV{{.UNSYNAPSED_{key}_{pid:04X}}}="1"' 'SUBSYSTEM=="hidraw", ENV{{.UNSYNAPSED_{key}_{pid:04X}}}=="1", SUBSYSTEMS=="usb", ATTRS{{bInterfaceClass}}=="03", ATTRS{{bInterfaceSubClass}}=="{subclass:02x}", ATTRS{{bInterfaceProtocol}}=="{protocol:02x}", ATTRS{{bInterfaceNumber}}=="{index:02x}", ENV{{.UNSYNAPSED_{key}_{pid:04X}}}="2"' 'SUBSYSTEM=="hidraw", ENV{{.UNSYNAPSED_{key}_{pid:04X}}}=="2", ATTRS{{idVendor}}=="1532", ATTRS{{idProduct}}=="{pid:04x}", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-unsynapsed-{pid:04x}-{suffix}.rules && sudo udevadm control --reload"#
    )
}

fn direct_rule(pid: u16) -> String {
    format!(
        r#"printf '%s\n' 'ACTION=="add|change", SUBSYSTEM=="usb", ENV{{DEVTYPE}}=="usb_device", ATTR{{idVendor}}=="1532", ATTR{{idProduct}}=="{pid:04x}", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-unsynapsed-{pid:04x}-usb.rules && sudo udevadm control --reload"#
    )
}

fn pairing_receiver(pid: u16) -> bool {
    crate::pairing::is_receiver(pid)
}

/// Protocol 2.5 scan notifications are on interface 1. This can carry
/// keyboard input too. Offer the extra rule only for a supported receiver,
/// in a separate file users can remove without breaking normal controls.
pub fn pairing_commands(pid: u16) -> Option<String> {
    pairing_receiver(pid).then(|| setup(pid, crate::pairing::NOTIFICATIONS, true))
}

fn setup(pid: u16, index: i32, pairing: bool) -> String {
    let suffix = if pairing { "-pairing" } else { "" };
    // The interface number and the USB IDs are attributes of two different
    // parents. udev requires all ATTRS predicates in a rule to share a parent.
    format!(
        r#"printf '%s\n' 'ACTION=="add|change", SUBSYSTEM=="hidraw", SUBSYSTEMS=="usb", ATTRS{{bInterfaceClass}}=="03", ATTRS{{bInterfaceNumber}}=="{index:02x}", ENV{{.UNSYNAPSED_{pid:04X}_{index:02x}}}="1"' 'SUBSYSTEM=="hidraw", ENV{{.UNSYNAPSED_{pid:04X}_{index:02x}}}=="1", ATTRS{{idVendor}}=="1532", ATTRS{{idProduct}}=="{pid:04x}", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-unsynapsed-{pid:04x}{suffix}.rules && sudo udevadm control --reload"#
    )
}

fn denied(e: &HidError) -> bool {
    match e {
        HidError::IoError { error } => error.kind() == std::io::ErrorKind::PermissionDenied,
        // hidapi's Linux backend interpolates the OS error into the message
        // on open. Match its localized representation, not English prose.
        HidError::HidApiError { message } => {
            message.ends_with(&std::io::Error::from_raw_os_error(libc::EACCES).to_string())
        }
        _ => false,
    }
}

pub(super) fn explain(d: &DeviceInfo, e: HidError) -> anyhow::Error {
    let pid = d.product_id();
    let index = d.interface_number();
    if d.vendor_id() == 0x1532
        && matches!(d.bus_type(), BusType::Usb)
        && denied(&e)
        && (interface(pid) == Some(index)
            || (index == crate::pairing::NOTIFICATIONS && pairing_receiver(pid)))
    {
        let alternative = if PRODUCTS.get(&pid).and_then(audio_interface) == Some(index) {
            " Or use devices/70-unsynapsed-audio.rules."
        } else {
            ""
        };
        return anyhow::Error::new(e).context(format!(
            "Linux denied access to USB 1532:{pid:04X} interface {index}. Open Settings > Devices > Linux device permissions for setup instructions.{alternative}"
        ));
    }
    e.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn dpi_rules_are_separate_from_the_normal_mouse_control_grant() {
        for pid in [0x0046, 0x005c] {
            let normal = commands(pid).unwrap();
            assert!(normal.contains(r#"ATTRS{bInterfaceNumber}=="00""#));
            assert!(!normal.contains(r#"ATTRS{bInterfaceNumber}=="01""#));
            assert!(!normal.contains("-dpi"));
            let input = dpi_rule(pid);
            for required in [
                r#"DRIVERS=="hid-generic""#,
                r#"ATTRS{bInterfaceNumber}=="01""#,
                r#"ATTRS{bInterfaceClass}=="03""#,
                r#"ATTRS{bInterfaceSubClass}=="00""#,
                r#"ATTRS{bInterfaceProtocol}=="01""#,
                r#"ATTRS{idVendor}=="1532""#,
            ] {
                assert!(input.contains(required));
            }
            assert!(input.contains(&format!(r#"ATTRS{{idProduct}}=="{pid:04x}""#)));
            assert!(input.contains(&format!("70-unsynapsed-{pid:04x}-dpi.rules")));
            assert_eq!(input.matches(r#"SUBSYSTEM=="hidraw""#).count(), 3);
            assert_eq!(input.matches(r#"TAG+="uaccess""#).count(), 1);
            assert!(!input.contains("MODE=") && !input.contains("evdev"));
        }
    }

    #[test]
    fn direct_rule_only_grants_active_users_one_keyboard_model() {
        let rule = direct_rule(0x02a7);
        assert!(rule.contains(r#"SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="1532", ATTR{idProduct}=="02a7", TAG+="uaccess""#));
        assert!(rule.contains("70-unsynapsed-02a7-usb.rules"));
        assert!(!rule.contains("MODE=") && !rule.contains("hidraw"));
        assert!(!commands(0x02a7).unwrap().contains("usb_device"));
    }

    #[test]
    fn distinguish_access_denied_from_a_device_that_was_unplugged() {
        let open_error = |code| HidError::HidApiError {
            message: format!(
                "failed to open device with path /dev/hidraw3: {}",
                std::io::Error::from_raw_os_error(code)
            ),
        };
        assert!(denied(&open_error(libc::EACCES)));
        assert!(!denied(&open_error(libc::ENOENT)));
        assert!(denied(
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied).into()
        ));
    }

    #[test]
    fn audio_rule_matches_only_registered_usb_command_interfaces() {
        let rules = include_str!("../../../../../devices/70-unsynapsed-audio.rules");
        let mut granted = BTreeMap::new();
        assert!(rules.contains(r#"SUBSYSTEM!="hidraw", GOTO="unsynapsed_audio_end""#));
        for rule in rules.lines().filter(|s| s.contains("uaccess")) {
            let (ids, idx) = rule
                .strip_prefix(r#"ATTRS{idVendor}=="1532", ATTRS{idProduct}==""#)
                .unwrap()
                .strip_suffix(r#"", TAG+="uaccess""#)
                .unwrap()
                .split_once(r#"", ENV{.UNSYNAPSED_AUDIO_IFACE}==""#)
                .unwrap();
            for id in ids.split('|') {
                let pid = u16::from_str_radix(id, 16).unwrap();
                assert_eq!(id, format!("{pid:04x}"));
                assert!(granted.insert(pid, idx).is_none());
            }
        }
        for p in PRODUCTS.values() {
            if let Some(i) = audio_interface(p) {
                assert_eq!(
                    granted
                        .remove(&p.pid)
                        .unwrap_or_else(|| panic!("No audio access rule for {:04X}", p.pid)),
                    format!("{i:02x}"),
                    "{:04X}",
                    p.pid
                );
            }
        }
        assert!(granted.is_empty());
    }

    #[test]
    fn pairing_access_is_explicit_and_separate_from_the_control_interface() {
        let example = include_str!("../../../../../devices/71-unsynapsed-pairing.rules");
        assert!(example.contains(r#"SUBSYSTEMS=="usb", ATTRS{bInterfaceClass}=="03""#));
        assert!(!example.contains("ID_USB_INTERFACE_NUM"));
        let mut found = std::collections::BTreeSet::new();
        for line in example.lines().filter(|line| line.contains("uaccess")) {
            assert!(line.starts_with(r#"ATTRS{idVendor}=="1532""#));
            let ids = line
                .split(r#"ATTRS{idProduct}==""#)
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            let indexes = line
                .split(r#"ENV{.UNSYNAPSED_PAIR_IFACE}==""#)
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            for id in ids.split('|') {
                let pid = u16::from_str_radix(id, 16).unwrap();
                assert!(pairing_receiver(pid) && found.insert(pid));
                assert_eq!(
                    indexes,
                    if interface(pid) == Some(3) {
                        "01|03"
                    } else {
                        "00|01"
                    }
                );
            }
        }
        for &pid in PRODUCTS.keys() {
            let Some(pairing) = pairing_commands(pid) else {
                assert!(!pairing_receiver(pid));
                continue;
            };
            let normal = commands(pid).unwrap();
            // The optional bulk rule is intentionally limited to accessories.
            // Bundled receivers get an individual command for the selected ID.
            assert_eq!(found.contains(&pid), !crate::pairing::original::host(pid));
            assert!(pairing.contains(&format!(r#"ATTRS{{idProduct}}=="{pid:04x}""#)));
            assert!(pairing.contains(r#"ATTRS{bInterfaceNumber}=="01""#));
            assert!(pairing.contains(&format!("70-unsynapsed-{pid:04x}-pairing.rules")));
            assert!(
                !normal.contains("-pairing")
                    && !normal.contains(r#"ATTRS{bInterfaceNumber}=="01""#)
            );
            assert!(pairing.contains("uaccess") && !pairing.contains("MODE="));
        }
        assert_eq!(found.len(), crate::pairing::RECEIVERS.len());
        assert!(pairing_commands(0xffff).is_none());
    }

    #[test]
    fn commands_only_target_registered_physical_hid_interfaces() {
        for (pid, expected) in [
            (0x00be, 0),
            (0x00bf, 0),
            (0x00ef, 3),
            (0x00f0, 3),
            (0x0567, 5),
            (0x0568, 4),
            (0x00e8, 3),
            (0x00f1, 3),
            (0x0904, 0),
            (0x0a21, 0),
        ] {
            assert_eq!(interface(pid), Some(expected));
        }
        for pid in [0x0572, 0x0116, 0x0a65, 0xffff] {
            assert!(commands(pid).is_none());
        }
        for p in PRODUCTS.values() {
            let Some(rule) = commands(p.pid) else {
                assert!(p.interface.is_none() && !p.dedicated());
                continue;
            };
            assert!(!p.bluetooth && (p.variant != "Shared" || matches!(p.pid, 0x0904 | 0x0a21)));
            let index = interface(p.pid).unwrap();
            assert!((0..=6).contains(&index));
            assert!(rule.contains(&format!(r#"ATTRS{{bInterfaceNumber}}=="{index:02x}""#)));
            assert!(rule.contains(&format!(r#"ATTRS{{idProduct}}=="{:04x}""#, p.pid)));
            assert!(rule.contains(r#"ATTRS{idVendor}=="1532""#));
            assert_eq!(rule.matches(r#"TAG+="uaccess""#).count(), 1);
            assert!(!rule.contains("MODE=") && !rule.contains("evdev"));
        }
    }
}
