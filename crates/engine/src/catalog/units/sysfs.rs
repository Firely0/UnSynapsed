//! Match input sysnames to the selected device before asking a compositor
//! about a pointer or opening one of the selected input nodes.
use super::{Unit, linux_usb};
use crate::catalog::ble::InputPeer;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn hid(unit: Unit, path: &Path) -> Option<&Path> {
    if unit.bluetooth {
        return None;
    }
    let prefix = format!("0003:1532:{:04X}.", unit.pid);
    let hid = path.ancestors().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| s.starts_with(&prefix))
    })?;
    (linux_usb(hid.parent()?.parent()?) == Some(unit)).then_some(hid)
}

/// Only sysfs metadata. Never open /dev/input to display mouse preferences.
pub(crate) fn events(unit: Unit) -> anyhow::Result<BTreeMap<String, PathBuf>> {
    Input::usb(unit)?.events()
}

/// Resolve the two Bluetooth addresses once per check, never on the event path.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Input {
    unit: Unit,
    peer: Option<InputPeer>,
}

impl Input {
    pub(crate) fn usb(unit: Unit) -> anyhow::Result<Self> {
        anyhow::ensure!(!unit.bluetooth, "Expected a USB device");
        Ok(Self { unit, peer: None })
    }

    pub(crate) fn mapping(unit: Unit) -> anyhow::Result<Self> {
        let peer = unit
            .bluetooth
            .then(|| InputPeer::verified(unit))
            .transpose()?;
        Ok(Self { unit, peer })
    }

    pub(crate) fn unit(self) -> Unit {
        self.unit
    }

    pub(crate) fn evdev_id(self) -> (u16, u16, u16) {
        match self.peer {
            Some(peer) => (5, peer.vendor, self.unit.pid),
            None => (3, 0x1532, self.unit.pid),
        }
    }

    pub(crate) fn hid(self, path: &Path) -> Option<&Path> {
        let Some(peer) = self.peer else {
            return hid(self.unit, path);
        };
        peer.hid(path)
    }

    pub(crate) fn events(self) -> anyhow::Result<BTreeMap<String, PathBuf>> {
        anyhow::ensure!(!crate::TEST_SUPPORT);
        let mut found = BTreeMap::new();
        for entry in fs::read_dir("/sys/class/input")? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name
                .strip_prefix("event")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                continue;
            }
            if let Ok(path) = entry.path().canonicalize()
                && self.hid(&path).is_some()
            {
                found.insert(name, path);
            }
        }
        Ok(found)
    }
}

/// A sysfs capability bitmap prints native words most significant first.
/// Distinguish an omitted leading zero from a malformed word.
pub(crate) fn capability(keys: &str, code: u16) -> Option<bool> {
    let bit = usize::from(code);
    let width = usize::BITS as usize;
    match keys.split_ascii_whitespace().rev().nth(bit / width) {
        None => Some(false),
        Some(word) => usize::from_str_radix(word, 16)
            .ok()
            .map(|v| v & (1 << (bit % width)) != 0),
    }
}
