use super::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{HANDLE, RECT},
    Graphics::Gdi::*,
};

#[derive(PartialEq, Eq)]
pub(super) struct Endpoint {
    pub product: u16,
    path: String,
    source: [u16; 32],
    hdr: bool,
}

impl Endpoint {
    #[cfg(test)]
    pub(super) fn sample(product: u16) -> Self {
        let mut source = [0; 32];
        let name = r"\\.\DISPLAY4";
        for (at, ch) in source.iter_mut().zip(name.encode_utf16()) {
            *at = ch;
        }
        Self {
            product,
            source,
            path: "private path".into(),
            hdr: false,
        }
    }
    pub(super) fn output(&self) -> Option<String> {
        let source = String::from_utf16_lossy(&self.source);
        super::session::display_name(source.trim_end_matches('\0'))
    }

    // Obtain EDID for this exact active display path. Never associate a
    // monitor by its ordinal, friendly name, desktop position or GPU.
    pub(super) fn serial(&self) -> Option<PanelId> {
        use windows_sys::Win32::System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW,
        };
        let id = crate::catalog::devnode::instance_id(&self.path).ok()?;
        if !id.to_ascii_uppercase().starts_with("DISPLAY\\RZR") {
            return None;
        }
        let path: Vec<u16> = format!(r"SYSTEM\CurrentControlSet\Enum\{id}\Device Parameters")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut data = [0u8; 4096];
        let mut len = data.len() as u32;
        // SAFETY: strings are terminated, len is the byte capacity of data.
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                windows_sys::w!("EDID"),
                RRF_RT_REG_BINARY,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut len,
            )
        };
        let block = data.get(..128)?;
        if status != 0
            || len < 128
            || block[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
            || block.iter().fold(0u8, |v, n| v.wrapping_add(*n)) != 0
        {
            return None;
        }
        panel_id(block)
    }
}
fn model(path: &str) -> Option<u16> {
    let mut parts = path.split('#');
    if !parts.next()?.eq_ignore_ascii_case(r"\\?\DISPLAY") {
        return None;
    }
    let id = parts.next()?.to_ascii_uppercase();
    let raw = id.strip_prefix("RZR")?;
    if raw.len() != 4 || parts.next()?.is_empty() {
        return None;
    }
    let pid = u16::from_str_radix(raw, 16).ok()?;
    series(pid).map(|_| pid)
}

pub(crate) fn active_paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>> {
    let flags = QDC_ONLY_ACTIVE_PATHS;
    let (mut count, mut num) = (0, 0);
    // SAFETY: both output counts are valid. Query uses arrays of the exact
    // capacities from the first call and refuses a concurrent topology change.
    ensure!(
        unsafe { GetDisplayConfigBufferSizes(flags, &mut count, &mut num) } == 0
            && count <= 256
            && num <= 2048,
        "Cannot enumerate active displays"
    );
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); num as usize];
    // SAFETY: no topology output is requested for active paths.
    ensure!(
        unsafe {
            QueryDisplayConfig(
                flags,
                &mut count,
                paths.as_mut_ptr(),
                &mut num,
                modes.as_mut_ptr(),
                null_mut(),
            )
        } == 0
            && count as usize <= paths.len(),
        "Display configuration changed"
    );
    paths.truncate(count as usize);
    Ok(paths)
}
pub(crate) fn target_name(p: &DISPLAYCONFIG_PATH_INFO) -> Result<DISPLAYCONFIG_TARGET_DEVICE_NAME> {
    let t = p.targetInfo;
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: t.adapterId,
            id: t.id,
        },
        ..Default::default()
    };
    // SAFETY: This matching repr(C) packet starts with its initialized header.
    ensure!(
        unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0,
        "Cannot confirm the monitor path"
    );
    Ok(target)
}

pub(crate) fn monitor_pid(target: &DISPLAYCONFIG_TARGET_DEVICE_NAME) -> Option<u16> {
    let path = String::from_utf16_lossy(&target.monitorDevicePath);
    series(model(path.trim_end_matches('\0'))?)
}

pub(super) fn displays() -> Result<Vec<Endpoint>> {
    let paths = active_paths()?;
    let mut found = vec![];
    for p in &paths {
        let Ok(target) = target_name(p) else { continue };
        let header = target.header;
        let path = String::from_utf16_lossy(&target.monitorDevicePath);
        let path = path.trim_end_matches('\0');
        let Some(product) = model(path) else { continue };
        let source = p.sourceInfo;
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: source.adapterId,
                id: source.id,
            },
            ..Default::default()
        };
        // SAFETY: the source name packet starts with its matching header.
        if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
            continue;
        }
        let mut colors = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                ..header
            },
            ..Default::default()
        };
        // SAFETY: read the flags union only on success. Bit 1 is advancedColorEnabled.
        let hdr = unsafe {
            DisplayConfigGetDeviceInfo(&mut colors.header) == 0 && colors.Anonymous.value & 2 != 0
        };
        found.push(Endpoint {
            product,
            path: path.into(),
            source: name.viewGdiDeviceName,
            hdr,
        });
    }
    Ok(found)
}

struct Lookup {
    source: [u16; 32],
    id: Option<HMONITOR>,
    duplicate: bool,
}
unsafe extern "system" fn collect(id: HMONITOR, _: HDC, _: *mut RECT, user: isize) -> i32 {
    // SAFETY: EnumDisplayMonitors is synchronous. The caller of this
    // callback owns the supplied Lookup until the enumeration returns.
    let data = unsafe { &mut *(user as *mut Lookup) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of_val(&info) as u32;
    // SAFETY: MONITORINFO is the first member of MONITORINFOEXW.
    if unsafe { GetMonitorInfoW(id, &mut info.monitorInfo) } != 0
        && info.szDevice == data.source
        && data.id.replace(id).is_some()
    {
        data.duplicate = true;
    }
    1
}

pub(super) struct Monitor {
    handle: HANDLE,
    hdr: bool,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner of the physical monitor handle.
        unsafe {
            DestroyPhysicalMonitor(self.handle);
        }
    }
}
impl Endpoint {
    pub(super) fn open(&self) -> Result<Monitor> {
        let mut lookup = Lookup {
            source: self.source,
            id: None,
            duplicate: false,
        };
        // SAFETY: the callback only borrows lookup for the synchronous call.
        ensure!(
            unsafe {
                EnumDisplayMonitors(
                    null_mut(),
                    null(),
                    Some(collect),
                    std::ptr::from_mut(&mut lookup) as isize,
                )
            } != 0
                && !lookup.duplicate,
            "Use a single active display path"
        );
        let id = lookup.id.context("Display is no longer active")?;
        let mut n = 0;
        // SAFETY: output count points at initialized storage. Never select a
        // physical panel by order on a mirrored or tiled display.
        ensure!(
            unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(id, &mut n) } != 0 && n == 1,
            "Use an extended desktop with one monitor on this path"
        );
        let mut single = PHYSICAL_MONITOR::default();
        // SAFETY: capacity one, checked above. On success Monitor owns it.
        ensure!(
            unsafe { GetPhysicalMonitorsFromHMONITOR(id, 1, &mut single) } != 0,
            "Cannot open the physical monitor"
        );
        let panel = Monitor {
            handle: single.hPhysicalMonitor,
            hdr: self.hdr,
        };
        ensure!(
            displays()?.contains(self),
            "Display changed while opening the monitor"
        );
        Ok(panel)
    }
}

impl Bus for Monitor {
    fn hdr_active(&self) -> bool {
        self.hdr
    }
    fn get(&mut self, code: u8) -> Result<u8> {
        let (mut ty, mut cur, mut max) = (0, 0, 0);
        // SAFETY: handle remains live and outputs are valid for this call.
        let ok = unsafe {
            GetVCPFeatureAndVCPFeatureReply(self.handle, code, &mut ty, &mut cur, &mut max)
        };
        ensure!(
            ok != 0 && ty == MC_SET_PARAMETER,
            "Cannot read monitor control {code:02X}. Check DDC/CI."
        );
        io::checked(code, cur, max)
    }
    fn set(&mut self, code: u8, value: u8) -> Result<()> {
        // SAFETY: only called for the allowlisted field on the selected display.
        ensure!(
            unsafe { SetVCPFeature(self.handle, code, u32::from(value)) } != 0,
            "Monitor did not accept {code:02X}"
        );
        std::thread::sleep(std::time::Duration::from_millis(70));
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_active_raptor_display_paths_identify_a_panel() {
        assert_eq!(model(r"\\?\DISPLAY#RZR1402#5&a#guid"), Some(0x1402));
        assert_eq!(model(r"\\?\display#rzr1407#5&a#guid"), Some(0x1407));
        for other in [
            r"\\?\DISPLAY#RZR1403#x",
            r"\\?\DISPLAY#ZZZ1402#x",
            r"\\?\USB#RZR1402#x",
            r"\\?\DISPLAY#RZR1402#",
        ] {
            assert_eq!(model(other), None);
        }
    }
}
