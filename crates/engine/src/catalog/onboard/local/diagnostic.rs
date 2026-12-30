//! Descriptor-only evidence for --read-controls. No subscriptions, input
//! reads, driver mode changes or paths/serials in the diagnostic.
use super::{PRODUCTS, Result, Route, inputs, reports};
use crate::catalog::units;

fn special_keys(pid: u16) -> bool {
    let Some(p) = PRODUCTS.get(&pid) else {
        return false;
    };
    inputs::mode_tx(pid).is_some()
        && p.layout().buttons.iter().any(|b| {
            b.assignment_allowed(p) && matches!(inputs::route(p, b), Some(Route::Special(_)))
        })
}

pub fn special_input_diagnostic(pid: u16) -> Option<String> {
    if !special_keys(pid) {
        return None;
    }
    let unavailable = || {
        "Special keys  descriptor unavailable. Check USB access and connect only one device of this model.".into()
    };
    let Ok(unit) = units::unique_usb(pid) else {
        return Some(unavailable());
    };
    let result = units::Scope::Device(unit).run(|| descriptors(pid));
    let Ok(desc) = result else {
        return Some(unavailable());
    };
    #[cfg(target_os = "linux")]
    let warning = super::dpi::warning(unit);
    if desc.is_empty() || units::unique_usb(pid).ok() != Some(unit) {
        return Some(unavailable());
    }
    #[cfg(target_os = "linux")]
    if let Some(reason) = warning {
        return Some(format!("{} · {reason}", summary(pid, &desc)));
    }
    Some(summary(pid, &desc))
}

fn summary(pid: u16, descriptors: &[Vec<u8>]) -> String {
    let mut widths = descriptors
        .iter()
        .filter_map(|d| reports::special_width(pid, d));
    match (widths.next(), widths.next()) {
        (None, _) => "Special keys  no compatible report 04 in the available descriptors".into(),
        (Some(n), None) => format!("Special keys  report 04 descriptor, {n}-byte payload"),
        _ => "Special keys  multiple report 04 descriptors, cannot select one safely".into(),
    }
}

#[cfg(target_os = "macos")]
fn descriptors(pid: u16) -> Result<Vec<Vec<u8>>> {
    crate::mac::LocalInput::descriptors(pid)
}

#[cfg(not(target_os = "macos"))]
fn descriptors(pid: u16) -> Result<Vec<Vec<u8>>> {
    use hidapi::{BusType, HidApi};
    let api = HidApi::new()?;
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for d in api.device_list() {
        if d.product_id() != pid
            || d.vendor_id() != 0x1532
            || !matches!(d.bus_type(), BusType::Usb)
            || !reports::input_interface(pid, d.interface_number())
            || !units::hid(d)
            || !seen.insert(d.path())
        {
            continue;
        }
        #[cfg(windows)]
        {
            // Windows exposes each top-level collection separately. Open
            // only Razer's Generic Desktop / Undefined collection.
            if (d.usage_page(), d.usage()) != (1, 0) {
                continue;
            }
            let device = units::open_hid(d, &api)?;
            let mut desc = vec![0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
            let len = device.get_report_descriptor(&mut desc)?;
            desc.truncate(len);
            out.push(desc);
        }
        #[cfg(target_os = "linux")]
        {
            // Linux collections can share one keyboard node. Read only its
            // static descriptor from sysfs without opening the input device.
            let Some(name) = d
                .path()
                .to_str()
                .ok()
                .and_then(|p| p.strip_prefix("/dev/hidraw"))
            else {
                continue;
            };
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let desc = std::fs::read(format!(
                "/sys/class/hidraw/hidraw{name}/device/report_descriptor"
            ))?;
            anyhow::ensure!(units::hid(d), "USB interface changed");
            out.push(desc);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_is_for_special_keys_only_and_never_prints_reports() {
        for pid in [0x0046, 0x005c, 0x0228] {
            assert!(special_keys(pid), "{pid:04X}");
        }
        for pid in [0x0099, 0x008f, 0x025b, 0xffff] {
            assert!(!special_keys(pid), "{pid:04X}");
        }
        let mut keys = vec![
            5, 1, 9, 0, 0xa1, 1, 0x85, 4, 9, 3, 0x75, 8, 0x95, 7, 0x81, 0, 0xc0,
        ];
        assert!(summary(0x005c, &[keys.clone(), keys.clone()]).contains("multiple"));
        assert!(summary(0x005c, std::slice::from_ref(&keys)).contains("7-byte payload"));
        assert!(summary(0x0228, std::slice::from_ref(&keys)).contains("no compatible"));
        keys[13] = 15;
        assert!(summary(0x0228, std::slice::from_ref(&keys)).contains("15-byte payload"));
        keys[3] = 6;
        assert!(summary(0x005c, &[keys]).contains("no compatible"));
    }
}
