//! Resolve a present interface to the physical device that owns it.
//! USB and Bluetooth paths are opaque and are never compared by prefix.
use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_Get_Child, CM_Get_DevNode_PropertyW, CM_Get_Device_IDW,
            CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_Get_Sibling, CM_Locate_DevNodeW,
            CR_NO_SUCH_DEVNODE, CR_NO_SUCH_VALUE, CR_SUCCESS,
        },
        Properties::{
            DEVPKEY_Device_ContainerId, DEVPKEY_Device_InstanceId, DEVPROP_TYPE_GUID,
            DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
        },
    },
    Foundation::DEVPROPKEY,
};

pub(super) fn interface_container(path: &str) -> Result<[u8; 16]> {
    Node::locate(&instance_id(path)?)?.container()
}
pub(super) fn instance_id(path: &str) -> Result<String> {
    ensure!(
        !path.is_empty() && !path.contains('\0'),
        "Invalid interface path"
    );
    let path: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut id = [0u16; 512];
    let mut n = std::mem::size_of_val(&id) as u32;
    let mut kind = 0;
    // SAFETY: terminated system path and a writable, aligned UTF-16 buffer.
    let status = unsafe {
        CM_Get_Device_Interface_PropertyW(
            path.as_ptr(),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            id.as_mut_ptr().cast(),
            &mut n,
            0,
        )
    };
    ensure!(
        status == CR_SUCCESS
            && kind == DEVPROP_TYPE_STRING
            && n.is_multiple_of(2)
            && (4..=1024).contains(&n),
        "Cannot identify this input interface"
    );
    let id = &id[..n as usize / 2];
    ensure!(
        id.last() == Some(&0) && !id[..id.len() - 1].contains(&0),
        "Invalid interface instance ID"
    );
    Ok(String::from_utf16(&id[..id.len() - 1])?)
}

fn property_size(
    status: u32,
    actual: u32,
    expected: u32,
    bytes: usize,
    capacity: usize,
) -> Result<usize> {
    // Only an absent optional filter list proves that no filter is present.
    // An unreadable boot keyboard must not authorize a keypad mode change.
    if status == CR_NO_SUCH_VALUE && expected == DEVPROP_TYPE_STRING_LIST {
        return Ok(0);
    }
    ensure!(
        status == CR_SUCCESS && actual == expected && (1..=capacity).contains(&bytes),
        "Missing device property"
    );
    Ok(bytes)
}

fn matches_service(bytes: &[u8], kind: u32, name: &str) -> Result<bool> {
    if bytes.is_empty() && kind == DEVPROP_TYPE_STRING_LIST {
        return Ok(false);
    }
    const INVALID: &str = "Invalid device property";
    ensure!(bytes.len().is_multiple_of(2), INVALID);
    let words: Vec<_> = bytes
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    let text = String::from_utf16(&words).map_err(|_| anyhow::anyhow!(INVALID))?;
    let value = text.strip_suffix('\0').context(INVALID)?;
    if kind == DEVPROP_TYPE_STRING {
        ensure!(!value.contains('\0'), INVALID);
        return Ok(value.eq_ignore_ascii_case(name));
    }
    // REG_MULTI_SZ terminates every entry and then the entire list.
    ensure!(kind == DEVPROP_TYPE_STRING_LIST, INVALID);
    if value.is_empty() || value == "\0" {
        return Ok(false);
    }
    let list = value.strip_suffix('\0').context(INVALID)?;
    ensure!(!list.split('\0').any(str::is_empty), INVALID);
    Ok(list.split('\0').any(|s| s.eq_ignore_ascii_case(name)))
}

pub(super) struct Node(u32);
impl Node {
    pub(super) fn locate(id: &str) -> Result<Self> {
        let mut node = 0;
        let id: Vec<_> = id.encode_utf16().chain([0]).collect();
        // SAFETY: Only a present devnode, using a terminated instance ID.
        ensure!(
            unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), 0) } == CR_SUCCESS,
            "Device disconnected"
        );
        Ok(Self(node))
    }
    fn property<const N: usize>(&self, key: &DEVPROPKEY, kind: u32) -> Result<([u8; N], usize)> {
        let mut buf = [0; N];
        let mut actual = 0;
        let mut n = N as u32;
        // SAFETY: Size is in bytes, storage lives through this synchronous call.
        let status = unsafe {
            CM_Get_DevNode_PropertyW(self.0, key, &mut actual, buf.as_mut_ptr(), &mut n, 0)
        };
        Ok((buf, property_size(status, actual, kind, n as usize, N)?))
    }
    fn name(&self) -> Result<String> {
        let mut name = [0u16; 512];
        // SAFETY: output is measured in UTF-16 code units.
        let rc = unsafe { CM_Get_Device_IDW(self.0, name.as_mut_ptr(), name.len() as u32, 0) };
        let end = name.iter().position(|&w| w == 0);
        ensure!(
            rc == CR_SUCCESS && end.is_some_and(|v| v > 0),
            "Invalid device instance"
        );
        Ok(String::from_utf16(&name[..end.unwrap_or(0)])?)
    }
    pub(super) fn parent(&self) -> Result<(Self, String)> {
        let mut parent = 0;
        // SAFETY: the configuration manager returns a devnode, not a handle.
        let rc = unsafe { CM_Get_Parent(&mut parent, self.0, 0) };
        ensure!(rc == CR_SUCCESS, "Missing device parent");
        let parent = Self(parent);
        let id = parent.name()?;
        Ok((parent, id))
    }
    /// Enumerate only the immediate children of an already verified HID
    /// collection. An unrelated device publishing the same GUID is ignored.
    pub(super) fn children(&self) -> Result<Vec<String>> {
        let mut result = Vec::new();
        let mut child = 0;
        // SAFETY: the configuration manager returns a devnode, not a handle.
        let mut status = unsafe { CM_Get_Child(&mut child, self.0, 0) };
        while status == CR_SUCCESS {
            ensure!(result.len() < 32, "Unexpected input device tree");
            result.push(Self(child).name()?);
            // SAFETY: first parameter is an output, the second is a copy.
            status = unsafe { CM_Get_Sibling(&mut child, child, 0) };
        }
        ensure!(
            status == CR_NO_SUCH_DEVNODE,
            "Input devices changed during discovery"
        );
        Ok(result)
    }
    /// A USB controller can change PID and container when its input mode
    /// changes. Use only a transient digest of its PnP location paths.
    pub(super) fn usb_location(&self) -> Result<[u8; 16]> {
        use windows_sys::Win32::Devices::Properties::DEVPKEY_Device_LocationPaths;
        let (buf, n) =
            self.property::<8192>(&DEVPKEY_Device_LocationPaths, DEVPROP_TYPE_STRING_LIST)?;
        location_key(&buf[..n])
    }
    pub(super) fn arrival(&self) -> Result<u64> {
        use windows_sys::Win32::Devices::Properties::{
            DEVPKEY_Device_LastArrivalDate, DEVPROP_TYPE_FILETIME,
        };
        let (date, n) =
            self.property::<8>(&DEVPKEY_Device_LastArrivalDate, DEVPROP_TYPE_FILETIME)?;
        ensure!(n == 8, "Missing USB arrival time");
        Ok(u64::from_le_bytes(date))
    }
    pub(super) fn container(&self) -> Result<[u8; 16]> {
        self.device_container()?
            .context("Missing physical device identity")
    }
    /// Windows groups integrated devices in the system container. Only an
    /// exact walk to a known USB parent can disambiguate those nodes.
    pub(super) fn device_container(&self) -> Result<Option<[u8; 16]>> {
        let (id, n) = self.property::<16>(&DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID)?;
        device_container(id, n)
    }
    pub(super) fn contains(&self, key: &DEVPROPKEY, kind: u32, service: &str) -> Result<bool> {
        let (buf, len) = self.property::<2048>(key, kind)?;
        matches_service(&buf[..len], kind, service)
    }
}

fn location_key(bytes: &[u8]) -> Result<[u8; 16]> {
    const INVALID: &str = "Invalid device property";
    ensure!(bytes.len() >= 6 && bytes.len().is_multiple_of(2), INVALID);
    let words: Vec<_> = bytes
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    let paths = String::from_utf16(&words).map_err(|_| anyhow::anyhow!(INVALID))?;
    ensure!(
        paths.strip_suffix("\0\0").is_some_and(|s| s
            .split('\0')
            .all(|p| !p.trim().is_empty() && !p.chars().any(char::is_control))),
        INVALID
    );
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    Ok(digest.as_ref()[..16].try_into()?)
}

fn device_container(id: [u8; 16], n: usize) -> Result<Option<[u8; 16]>> {
    const SYSTEM: [u8; 16] = [
        0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255,
    ];
    ensure!(
        n == 16 && id != [0; 16] && id != [255; 16],
        "Missing physical device identity"
    );
    Ok((id != SYSTEM).then_some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xbox_usb_location_must_be_a_nonempty_multistring() {
        let encode = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let a = encode("PCI(1)#USB(3)\0USBROOT(0)#USB(3)\0\0");
        let b = encode("PCI(1)#USB(4)\0USBROOT(0)#USB(4)\0\0");
        assert_ne!(location_key(&a).unwrap(), location_key(&b).unwrap());
        assert!(location_key(&a[1..]).is_err());
        for bad in [
            "",
            "\0\0",
            " \0\0",
            "USB(3)\0",
            "USB(3)\0\0USB(4)\0\0",
            "USB\n\0\0",
        ] {
            assert!(location_key(&encode(bad)).is_err());
        }
    }

    #[test]
    fn only_the_actual_system_container_can_request_parent_resolution() {
        let mut system = [0; 16];
        system[8..].fill(255);
        assert_eq!(device_container(system, 16).unwrap(), None);
        assert_eq!(device_container([1; 16], 16).unwrap(), Some([1; 16]));
        for (id, len) in [(system, 15), ([0; 16], 16), ([255; 16], 16)] {
            assert!(device_container(id, len).is_err());
        }
    }
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CR_ACCESS_DENIED, CR_BUFFER_SMALL,
    };

    #[test]
    fn only_an_absent_filter_property_is_an_empty_list() -> Result<()> {
        let list = DEVPROP_TYPE_STRING_LIST;
        assert_eq!(property_size(CR_NO_SUCH_VALUE, 0, list, 0, 64)?, 0);
        assert_eq!(property_size(CR_SUCCESS, list, list, 24, 64)?, 24);
        for status in [CR_ACCESS_DENIED, CR_BUFFER_SMALL, CR_NO_SUCH_DEVNODE] {
            assert!(property_size(status, list, list, 24, 64).is_err());
        }
        for size in [0, 65] {
            assert!(property_size(CR_SUCCESS, list, list, size, 64).is_err());
        }
        for required in [DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING] {
            assert!(property_size(CR_NO_SUCH_VALUE, 0, required, 0, 64).is_err());
            assert!(property_size(CR_SUCCESS, required, list, 24, 64).is_err());
        }
        Ok(())
    }

    #[test]
    fn filter_and_service_names_require_complete_well_formed_properties() -> Result<()> {
        let wide = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let filter = |bytes: &[u8]| matches_service(bytes, DEVPROP_TYPE_STRING_LIST, "RzDev_022b");
        assert!(filter(&wide("Other\0RzDev_022B\0\0"))?);
        for absent in ["", "\0", "\0\0", "Other\0RzDev_022ba\0\0"] {
            assert!(!filter(&wide(absent))?);
        }
        for malformed in ["Other", "Other\0", "RzDev_022b\0\0Other\0\0", "\0Other\0\0"] {
            assert!(filter(&wide(malformed)).is_err());
        }
        assert!(filter(&[0x41, 0, 0]).is_err());
        assert!(filter(&[0, 0xd8, 0, 0, 0, 0]).is_err());
        assert!(matches_service(
            &wide("kbdhid\0"),
            DEVPROP_TYPE_STRING,
            "KbdHid"
        )?);
        assert!(matches_service(&wide("kbdhid\0Other\0"), DEVPROP_TYPE_STRING, "kbdhid").is_err());
        Ok(())
    }
}
