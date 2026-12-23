//! Linux usbhid skips interfaces without an interrupt IN endpoint. Some
//! keyboards put their 90-byte feature report on just such an interface.
//! USB descriptors: github.com/openrazer/openrazer/issues/{2229,2432,2592}.
//! Only claim the registered, unbound interface. Never detach a driver.
use super::{Unit, linux_usb, unique_usb};
use crate::{
    catalog::{PRODUCTS, onboard},
    link::Transport,
};
use anyhow::{Context, Result, ensure};
use nusb::{
    DeviceInfo, MaybeFuture,
    descriptors::{ConfigurationDescriptor, DeviceDescriptor, TransferType},
    transfer::{ControlIn, ControlOut, ControlType, Recipient},
};
use std::{fs, time::Duration};

const CONTROL: u8 = 3;
const TIMEOUT: Duration = Duration::from_millis(500);

fn eligible(pid: u16, index: i32) -> bool {
    index == i32::from(CONTROL)
        && PRODUCTS.get(&pid).is_some_and(|p| {
            p.interface == Some(index) && p.family == "Keyboard" && p.variant == "Main"
        })
        && onboard::spec(pid).is_some_and(|s| s.protocol == "rz25")
}

fn compatible(config: ConfigurationDescriptor<'_>) -> bool {
    let mut interfaces = config
        .interface_alt_settings()
        .filter(|i| i.interface_number() == CONTROL);
    let Some(i) = interfaces.next() else {
        return false;
    };
    if config.configuration_value() != 1
        || interfaces.next().is_some()
        || (
            i.alternate_setting(),
            i.class(),
            i.subclass(),
            i.protocol(),
            i.num_endpoints(),
        ) != (0, 3, 0, 0, 1)
    {
        return false;
    }
    let mut endpoints = i.endpoints();
    let hid = i.descriptors().filter(|d| d.descriptor_type() == 0x21);
    hid.map(|d| d.as_bytes())
        .eq([&[9, 0x21, 0, 1, 0, 1, 0x22, 22, 0][..]])
        && endpoints.next().is_some_and(|ep| {
            ep.address() == CONTROL
                && ep.transfer_type() == TransferType::Interrupt
                && ep.max_packet_size_raw() == 8
        })
        && endpoints.next().is_none()
}

fn cached_layout(pid: u16, buf: &[u8]) -> bool {
    DeviceDescriptor::new(buf).is_some_and(|d| {
        (d.vendor_id(), d.product_id(), d.num_configurations()) == (0x1532, pid, 1)
            && ConfigurationDescriptor::new(&buf[18..]).is_some_and(compatible)
    })
}

fn find(unit: Unit) -> Option<DeviceInfo> {
    let info = nusb::list_devices().wait().ok()?.find(|d| {
        d.vendor_id() == 0x1532
            && d.product_id() == unit.pid
            && linux_usb(d.sysfs_path()) == Some(unit)
    })?;
    let path = info.sysfs_path();
    let interface = path.join(format!("{}:1.{CONTROL}", path.file_name()?.to_str()?));
    if !interface.is_dir()
        || interface.join("driver").try_exists().ok()?
        || !cached_layout(unit.pid, &fs::read(path.join("descriptors")).ok()?)
    {
        return None;
    }
    Some(info)
}

/// Only uses the kernel's cached USB descriptors. No opening the keyboard
/// or probing live controls to render the permissions page.
pub(super) fn check_usb(unit: Unit) -> Option<impl FnOnce() -> bool> {
    (!crate::TEST_SUPPORT && !unit.bluetooth && eligible(unit.pid, CONTROL.into()))
        .then_some(move || find(unit).is_some())
}

struct Feature(nusb::Interface);

fn report_descriptor(bytes: &[u8]) -> bool {
    // Consumer collection, vendor usage 2, no report ID, one 90-byte feature.
    const HEADER: [u8; 20] = [
        5, 12, 9, 1, 0xa1, 1, 6, 0, 0xff, 9, 2, 0x15, 0, 0x25, 1, 0x75, 8, 0x95, 90, 0xb1,
    ];
    matches!(bytes.strip_prefix(&HEADER), Some([0 | 1, 0xc0]))
}

pub(crate) fn open(pid: u16, index: i32) -> Result<Option<Box<dyn Transport>>> {
    if crate::TEST_SUPPORT || !eligible(pid, index) {
        return Ok(None);
    }
    let unit = unique_usb(pid)?;
    let Some(info) = find(unit) else {
        return Ok(None);
    };
    let device = info.open().wait().map_err(|e| {
        if e.kind() != nusb::ErrorKind::PermissionDenied {
            return anyhow::Error::new(e);
        }
        anyhow::Error::new(e).context(format!(
            "Linux denied access to USB 1532:{pid:04X} interface {index}. Open Settings > General > Linux device permissions for setup instructions."
        ))
    })?;
    let d = device.device_descriptor();
    ensure!(
        (d.vendor_id(), d.product_id(), d.num_configurations()) == (0x1532, pid, 1)
            && compatible(device.active_configuration()?),
        "Invalid HID descriptor"
    );
    let interface = device
        .claim_interface(CONTROL)
        .wait()
        .context("Cannot open USB control interface")?;
    ensure!(
        unique_usb(pid)? == unit && linux_usb(info.sysfs_path()) == Some(unit),
        "USB device disconnected. Refresh the device list."
    );
    // Standard GET_DESCRIPTOR, not a Razer command. Refuse to send even
    // a read request until the actual feature collection is identified.
    let hid = interface
        .control_in(
            ControlIn {
                control_type: ControlType::Standard,
                recipient: Recipient::Interface,
                request: 6,
                value: 0x2200,
                index: CONTROL.into(),
                length: 22,
            },
            TIMEOUT,
        )
        .wait()?;
    ensure!(report_descriptor(&hid), "Invalid HID descriptor");
    Ok(Some(Box::new(Feature(interface))))
}

// USB wValue selects Feature, report ID 0. That ID is *not* a leading
// data byte here. Link owns validation, delays and the read-only guard.
fn set_report(data: &[u8; 90]) -> ControlOut<'_> {
    ControlOut {
        control_type: ControlType::Class,
        recipient: Recipient::Interface,
        request: 9,
        value: 0x0300,
        index: CONTROL.into(),
        data,
    }
}
fn get_report() -> ControlIn {
    ControlIn {
        control_type: ControlType::Class,
        recipient: Recipient::Interface,
        request: 1,
        value: 0x0300,
        index: CONTROL.into(),
        length: 90,
    }
}

impl Transport for Feature {
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        Ok(self.0.control_out(set_report(data), TIMEOUT).wait()?)
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let reply = self.0.control_in(get_report(), TIMEOUT).wait()?;
        reply
            .as_slice()
            .try_into()
            .with_context(|| format!("Short HID response ({})", reply.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_wired_keyboard_control_collections_can_use_usb() {
        for pid in [0x02a6, 0x02a7, 0x02b0] {
            assert!(eligible(pid, 3));
            assert!(onboard::actuation::supported(pid));
            assert!(onboard::actuation::rapid(pid));
            for i in [-1, 0, 1, 2, 4, 5] {
                assert!(!eligible(pid, i));
            }
        }
        for pid in [0xffff, 0x00ef, 0x00e8, 0x0568, 0x02ba, 0x02b1] {
            assert!(!eligible(pid, 3));
        }
    }

    #[test]
    fn reject_input_endpoints_other_devices_and_unknown_or_numbered_reports() {
        let usb = [
            18, 1, 0, 2, 0, 0, 0, 64, 0x32, 0x15, 0xa7, 2, 0, 1, 0, 0, 0, 1, 9, 2, 34, 0, 1, 1, 0,
            0x80, 50, 9, 4, 3, 0, 1, 3, 0, 0, 0, 9, 0x21, 0, 1, 0, 1, 0x22, 22, 0, 7, 5, 3, 3, 8,
            0, 1,
        ];
        assert!(cached_layout(0x02a7, &usb));
        assert!(!cached_layout(0x02a6, &usb));
        for (i, value) in [
            (8, 0),
            (17, 2),
            (29, 1),
            (30, 1),
            (31, 2),
            (32, 0xff),
            (33, 1),
            (34, 2),
            (43, 23),
            (47, 0x83),
            (48, 2),
            (49, 64),
        ] {
            let mut other = usb;
            other[i] = value;
            assert!(!cached_layout(0x02a7, &other), "byte {i}");
        }
        for i in 0..usb.len() {
            assert!(!cached_layout(0x02a7, &usb[..i]));
        }
        let mut descriptor = [
            5, 12, 9, 1, 0xa1, 1, 6, 0, 0xff, 9, 2, 0x15, 0, 0x25, 1, 0x75, 8, 0x95, 90, 0xb1, 1,
            0xc0,
        ];
        assert!(report_descriptor(&descriptor));
        assert!(!report_descriptor(&[&[0x85, 1][..], &descriptor].concat()));
        descriptor[18] = 89;
        assert!(!report_descriptor(&descriptor));
        descriptor[18] = 90;
        descriptor[19] = 0x81;
        assert!(!report_descriptor(&descriptor));
    }

    #[test]
    fn unnumbered_usb_features_send_exactly_ninety_bytes_on_the_command_interface() {
        let data = [0x44; 90];
        let w = set_report(&data);
        let r = get_report();
        assert_eq!(
            (
                w.control_type,
                w.recipient,
                w.index,
                w.value,
                w.request,
                w.data
            ),
            (
                ControlType::Class,
                Recipient::Interface,
                3,
                0x300,
                9,
                &data[..]
            )
        );
        assert_eq!(
            (
                r.control_type,
                r.recipient,
                r.index,
                r.value,
                r.request,
                r.length
            ),
            (ControlType::Class, Recipient::Interface, 3, 0x300, 1, 90)
        );
    }
}
