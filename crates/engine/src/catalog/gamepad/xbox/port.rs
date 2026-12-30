//! Observe physical parent nodes only. A mode switch can replace the OS
//! device identity, so correlate the old and new arrivals by USB port.
//! Never open the Xbox interface or keep a path, serial or port on disk.
use super::{Plug, Route};
use anyhow::Result;

#[cfg(windows)]
pub(super) fn find(pair: Route) -> Result<Vec<Plug>> {
    use crate::catalog::{devnode::Node, units::Unit, usb_windows};
    let mut found = Vec::new();
    for id in usb_windows::nodes("USB")? {
        let Some((pid, false)) = usb_windows::product(&id, |_| true) else {
            continue;
        };
        if [pair.pc, pair.xbox].contains(&pid) {
            let node = Node::locate(&id)?;
            found.push(Plug {
                unit: Unit::new(pid, &node.container()?, node.arrival()?),
                port: node.usb_location()?,
            });
        }
    }
    Ok(found)
}

#[cfg(target_os = "linux")]
pub(super) fn find(pair: Route) -> Result<Vec<Plug>> {
    use crate::catalog::units::linux_usb;
    use std::{fs, os::unix::ffi::OsStrExt};
    let mut found = Vec::new();
    for entry in fs::read_dir("/sys/bus/usb/devices")? {
        let path = entry?.path();
        if let Some(unit) = linux_usb(&path)
            && [pair.pc, pair.xbox].contains(&unit.pid)
            && let Some(port) = path.file_name()
        {
            let digest = ring::digest::digest(&ring::digest::SHA256, port.as_bytes());
            found.push(Plug {
                unit,
                port: digest.as_ref()[..16].try_into()?,
            });
        }
    }
    Ok(found)
}

#[cfg(target_os = "macos")]
pub(super) fn find(pair: Route) -> Result<Vec<Plug>> {
    // IOUSBHostDevice locationID already identifies the physical port.
    Ok(crate::mac::ports::physical()?
        .into_iter()
        .filter(|u| [pair.pc, pair.xbox].contains(&u.pid))
        .map(|unit| Plug {
            unit,
            port: unit.connection_key(),
        })
        .collect())
}
