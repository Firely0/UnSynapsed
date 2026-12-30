//! Linux hidraw discovery shared by opt-in mouse button listeners.
//! Inspect the selected physical unit in sysfs before opening anything.
//! Reject ambiguous matches and recheck the descriptor and access after open.
use crate::catalog::units;
use anyhow::{Result, ensure};
use hidapi::{BusType, DeviceInfo, HidApi, HidDevice};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(PartialEq, Eq)]
pub(super) struct Input<T> {
    pub(super) descriptor: Vec<u8>,
    pub(super) access: T,
    // The same hidraw number and descriptor can reappear after a replug.
    node: PathBuf,
    driver: Option<PathBuf>,
    layout: Option<[u8; 3]>,
}

impl<T: PartialEq> Input<T> {
    pub(super) fn verify(&self, descriptor: &[u8], current: Option<&Self>) -> Result<()> {
        ensure!(
            descriptor == self.descriptor && current == Some(self),
            "Input connection changed"
        );
        Ok(())
    }
}

type Classify<T> = fn(u16, &[u8], i32, Option<[u8; 3]>, Option<&str>, bool) -> Option<T>;

fn inspect<T>(d: &DeviceInfo, classify: Classify<T>) -> Option<Input<T>> {
    let name = d.path().to_str().ok()?.strip_prefix("/dev/hidraw")?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let node = Path::new("/sys/class/hidraw")
        .join(format!("hidraw{name}"))
        .join("device")
        .canonicalize()
        .ok()?;
    let descriptor = fs::read(node.join("report_descriptor")).ok()?;
    let field = |key: &str| {
        let hex = fs::read_to_string(node.parent()?.join(key)).ok()?;
        u8::from_str_radix(hex.trim(), 16).ok()
    };
    let layout = match (
        field("bInterfaceClass"),
        field("bInterfaceSubClass"),
        field("bInterfaceProtocol"),
    ) {
        (Some(class), Some(sub), Some(protocol))
            if field("bInterfaceNumber").map(i32::from) == Some(d.interface_number()) =>
        {
            Some([class, sub, protocol])
        }
        _ => None,
    };
    let driver = fs::read_link(node.join("driver")).ok();
    // hidapi's Linux backend opens hidraw read/write. This metadata check
    // is only for guidance. Never open a key stream to render Settings.
    // SAFETY: path() is a live NUL-terminated CStr owned by d.
    let denied = unsafe { libc::access(d.path().as_ptr(), libc::R_OK | libc::W_OK) } < 0
        && std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied;
    let access = classify(
        d.product_id(),
        &descriptor,
        d.interface_number(),
        layout,
        driver
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str()),
        denied,
    )?;
    units::hid(d).then_some(Input {
        descriptor,
        access,
        node,
        driver,
        layout,
    })
}

pub(super) fn source<T>(
    api: &HidApi,
    pid: u16,
    classify: Classify<T>,
) -> Result<Option<(&DeviceInfo, Input<T>)>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut inputs = api.device_list().filter_map(|d| {
        if d.vendor_id() != 0x1532
            || d.product_id() != pid
            || !matches!(d.bus_type(), BusType::Usb)
            || !units::hid(d)
            || !seen.insert(d.path())
        {
            return None;
        }
        Some((d, inspect(d, classify)?))
    });
    let found = inputs.next();
    ensure!(
        inputs.next().is_none(),
        "Multiple matching input interfaces. Connect a single device of this model."
    );
    Ok(found)
}

pub(super) fn open<T: PartialEq>(
    api: &HidApi,
    d: &DeviceInfo,
    input: &Input<T>,
    classify: Classify<T>,
) -> Result<HidDevice> {
    let device = units::open_hid(d, api)?;
    let mut desc = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
    let len = device.get_report_descriptor(&mut desc)?;
    input.verify(&desc[..len], inspect(d, classify).as_ref())?;
    Ok(device)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recheck_rejects_recycled_hidraw_nodes_and_driver_changes() {
        let make = || Input {
            descriptor: vec![1, 2, 3],
            access: true,
            node: "device.0001".into(),
            driver: Some("hid-generic".into()),
            layout: Some([3, 0, 1]),
        };
        let input = make();
        let buf = &input.descriptor;
        assert!(input.verify(buf, Some(&make())).is_ok());
        assert!(input.verify(&buf[..2], Some(&input)).is_err());
        assert!(input.verify(buf, None).is_err());
        for changed in [
            Input {
                access: false,
                ..make()
            },
            Input {
                node: "device.0002".into(),
                ..make()
            },
            Input {
                driver: None,
                ..make()
            },
            Input {
                layout: Some([3, 1, 1]),
                ..make()
            },
            Input {
                descriptor: vec![1, 2, 4],
                ..make()
            },
        ] {
            assert!(input.verify(buf, Some(&changed)).is_err());
        }
    }
}
