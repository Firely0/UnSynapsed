//! Windows owns mouse collections. Raw Input registration is per process,
//! so use a separate instance of this executable for Raw Input.
//! Replacing winit's registration would break input in the main window.
use super::{PRODUCTS, Route, inputs, wheel};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Stdio},
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND},
    Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
    System::{LibraryLoader::GetModuleHandleW, Pipes::PeekNamedPipe, Threading::CREATE_NO_WINDOW},
    UI::{Input::*, WindowsAndMessaging::*},
};

const START: &[u8; 8] = b"wheel\x01\r\n";
const READY: u8 = 0;

pub(super) fn supported(pid: u16) -> bool {
    inputs::mode_tx(pid).is_some()
        && PRODUCTS.get(&pid).is_some_and(|p| {
            p.layout()
                .buttons
                .iter()
                .any(|b| matches!(inputs::route(p, b), Some(Route::Volume(_))))
        })
}

// Neither endpoint should block waiting for its peer to shut down.
pub fn available(pipe: &impl AsRawHandle) -> Result<u32> {
    let mut n = 0;
    let ok = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut n,
            null_mut(),
        )
    };
    ensure!(ok != 0, "Keyboard wheel disconnected");
    Ok(n)
}

pub(super) struct Wheel(Child);

impl Wheel {
    pub(super) fn open(pid: u16) -> Result<Self> {
        ensure!(supported(pid), "Unsupported keyboard wheel");
        let mut worker = Self(
            unsynapsed_base::launcher::child_command(std::env::current_exe()?)
                .args(["--wheel-input", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        worker
            .0
            .stdin
            .as_mut()
            .context("Missing wheel input pipe")?
            .write_all(START)?;
        let token = crate::catalog::units::selected().map_or([0; 24], |unit| unit.token());
        worker
            .0
            .stdin
            .as_mut()
            .context("Missing wheel input pipe")?
            .write_all(&token)?;
        let start = Instant::now();
        loop {
            if let Some(byte) = worker
                .next_byte()
                .context("Cannot identify one USB keyboard wheel")?
            {
                ensure!(byte == READY, "Unexpected wheel response");
                return Ok(worker);
            }
            ensure!(
                start.elapsed() < Duration::from_secs(4),
                "Keyboard wheel did not respond"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn next_byte(&mut self) -> Result<Option<u8>> {
        let out = self
            .0
            .stdout
            .as_mut()
            .context("Missing wheel output pipe")?;
        if available(out)? == 0 {
            return Ok(None);
        }
        let mut data = [0];
        out.read_exact(&mut data)?;
        Ok(Some(data[0]))
    }

    pub(super) fn read(&mut self) -> Result<Option<i8>> {
        match self.next_byte()? {
            None => Ok(None),
            Some(b'+') => Ok(Some(1)),
            Some(b'-') => Ok(Some(-1)),
            _ => anyhow::bail!("Unexpected wheel input"),
        }
    }
}

impl Drop for Wheel {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        for _ in 0..40 {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn matching_path(path: &str, pid: u16) -> bool {
    // A second mouse paired to a keyboard uses a numbered collection on
    // interface 1. Never match just a vendor/product substring.
    let Some((prefix, rest)) = path.split_once('#') else {
        return false;
    };
    let Some((hardware, instance)) = rest.split_once('#') else {
        return false;
    };
    prefix.eq_ignore_ascii_case(r"\\?\HID")
        && hardware.eq_ignore_ascii_case(&format!("VID_1532&PID_{pid:04X}&MI_02"))
        && !instance.is_empty()
}

pub(crate) fn mouse_paths() -> Result<Vec<(HANDLE, String)>> {
    input_paths(RIM_TYPEMOUSE)
}

pub(crate) fn keyboard_paths() -> Result<Vec<(HANDLE, String)>> {
    input_paths(RIM_TYPEKEYBOARD)
}

fn input_paths(kind: u32) -> Result<Vec<(HANDLE, String)>> {
    let mut count = 0;
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    let rc = unsafe { GetRawInputDeviceList(null_mut(), &mut count, size) };
    ensure!(
        rc == 0 && (1..=16_384).contains(&count),
        "Cannot enumerate raw input"
    );
    let mut devices = vec![RAWINPUTDEVICELIST::default(); count as usize];
    let n = unsafe { GetRawInputDeviceList(devices.as_mut_ptr(), &mut count, size) };
    let devices = devices.get(..n as usize).context("Input devices changed")?;
    let mut paths = Vec::new();
    for item in devices
        .iter()
        .filter(|d| d.dwType == kind && !d.hDevice.is_null())
    {
        if let Some(path) = mouse_path(item.hDevice) {
            paths.push((item.hDevice, path));
        }
    }
    Ok(paths)
}

// Keep the same HID path lookup for enumeration and a live sender check.
pub(crate) fn mouse_path(handle: HANDLE) -> Option<String> {
    let mut path = [0_u16; 512];
    let mut len = path.len() as u32;
    let n = unsafe {
        GetRawInputDeviceInfoW(handle, RIDI_DEVICENAME, path.as_mut_ptr().cast(), &mut len)
    };
    let name = String::from_utf16_lossy(path.get(..n as usize)?);
    let name = name.trim_end_matches('\0');
    (!name.is_empty()).then(|| name.to_owned())
}

fn device(pid: u16, token: [u8; 24]) -> Result<HANDLE> {
    let mut selected = None;
    for (handle, name) in mouse_paths()? {
        if !matching_path(&name, pid) || !crate::catalog::units::matches_input(pid, &name, token) {
            continue;
        }
        ensure!(selected.is_none(), "Ambiguous keyboard wheel");
        // HIDAPI can query the descriptor through a metadata-only handle
        // even when Windows reserves read access for the mouse stack.
        let api = hidapi::HidApi::new()?;
        let info = api
            .device_list()
            .filter(|d| crate::catalog::units::hid(d))
            .find(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == pid
                    && d.interface_number() == 2
                    && matches!(d.bus_type(), hidapi::BusType::Usb)
                    && (d.usage_page(), d.usage()) == (1, 2)
                    && d.path().to_string_lossy().eq_ignore_ascii_case(&name)
            })
            .context("Unknown keyboard wheel path")?;
        let mut desc = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
        let len = info.open_device(&api)?.get_report_descriptor(&mut desc)?;
        ensure!(
            wheel::relative(&desc[..len]).is_some(),
            "Unexpected keyboard wheel layout"
        );
        selected = Some(handle);
    }
    selected.context("No matching USB keyboard wheel")
}

pub struct Receiver(pub HWND, [bool; 2]);

fn register(hwnd: HWND, flags: u32, selected: [bool; 2]) -> bool {
    let inputs = [2, 6].map(|usage| RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: usage,
        dwFlags: flags,
        hwndTarget: hwnd,
    });
    let entries = match selected {
        [true, false] => &inputs[..1],
        [false, true] => &inputs[1..],
        [true, true] => &inputs[..],
        _ => return false,
    };
    // SAFETY: both entries have the size expected by Win32 and are
    // borrowed only for this synchronous call in a dedicated helper.
    unsafe {
        RegisterRawInputDevices(
            entries.as_ptr(),
            entries.len() as u32,
            size_of::<RAWINPUTDEVICE>() as u32,
        ) != 0
    }
}

impl Receiver {
    pub fn new() -> Result<Self> {
        Self::create(false, [true, false])
    }

    pub(crate) fn foreground() -> Result<Self> {
        Self::create(true, [true, false])
    }

    pub(super) fn buttons(pointer: bool, side: bool) -> Result<Self> {
        Self::create(false, [pointer, side])
    }

    fn create(foreground: bool, selected: [bool; 2]) -> Result<Self> {
        let mut count = 0;
        let rc = unsafe {
            GetRegisteredRawInputDevices(null_mut(), &mut count, size_of::<RAWINPUTDEVICE>() as u32)
        };
        ensure!(rc == 0 && count == 0, "Raw input already registered");
        // The polling diagnostic needs foreground delivery. Keep the
        // wheel and calibration helpers on their hidden background window.
        let window = if foreground {
            // STATIC is transparent to hit-testing. Use a normal window
            // for the user to activate, with standard close and move behavior.
            unsafe {
                let class = WNDCLASSW {
                    hInstance: GetModuleHandleW(null()),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    lpszClassName: windows_sys::w!("UnSynapsedPollingTest"),
                    lpfnWndProc: Some(DefWindowProcW),
                    ..Default::default()
                };
                ensure!(
                    RegisterClassW(&class) != 0,
                    "Cannot register the polling window"
                );
                CreateWindowExW(
                    0,
                    class.lpszClassName,
                    windows_sys::w!("UnSynapsed | Mouse polling test"),
                    WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    460,
                    136,
                    null_mut(),
                    null_mut(),
                    class.hInstance,
                    null(),
                )
            }
        } else {
            unsafe {
                CreateWindowExW(
                    0,
                    windows_sys::w!("STATIC"),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    null_mut(),
                    null(),
                )
            }
        };
        ensure!(!window.is_null(), "Cannot create mouse input receiver");
        let receiver = Self(window, selected);
        let flags = if foreground { 0 } else { RIDEV_INPUTSINK };
        ensure!(
            register(window, RIDEV_DEVNOTIFY | flags, selected),
            "Raw mouse input unavailable"
        );
        ensure!(
            unsafe { SetTimer(window, 1, 100, None) } != 0,
            "Cannot schedule mouse input checks"
        );
        Ok(receiver)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        register(null_mut(), RIDEV_REMOVE, self.1);
        unsafe {
            KillTimer(self.0, 1);
            DestroyWindow(self.0);
        }
    }
}

/// Raw Input delivers notifications for every mouse. Read only the
/// header to select a device without requesting movement or button data.
pub(crate) fn mouse_sender(input: HRAWINPUT) -> Option<HANDLE> {
    let mut header = RAWINPUTHEADER::default();
    let hsize = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = hsize;
    let n = unsafe {
        GetRawInputData(
            input,
            RID_HEADER,
            (&raw mut header).cast(),
            &mut size,
            hsize,
        )
    };
    (n == hsize && header.dwType == RIM_TYPEMOUSE).then_some(header.hDevice)
}

pub(crate) fn delta(input: HRAWINPUT, target: HANDLE) -> Option<i16> {
    if mouse_sender(input)? != target {
        return None;
    }
    let mut raw = RAWINPUT::default();
    let hsize = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = size_of::<RAWINPUT>() as u32;
    let n = unsafe { GetRawInputData(input, RID_INPUT, (&raw mut raw).cast(), &mut size, hsize) };
    if n != size_of::<RAWINPUT>() as u32
        || raw.header.dwType != RIM_TYPEMOUSE
        || raw.header.hDevice != target
    {
        return None;
    }
    let buttons = unsafe { raw.data.mouse.Anonymous.Anonymous };
    (buttons.usButtonFlags & RI_MOUSE_WHEEL as u16 != 0).then_some(buttons.usButtonData as i16)
}

fn run(pid: u16) -> Result<()> {
    let mut rx = std::io::stdin();
    let mut tx = std::io::stdout();
    ensure!(
        unsafe {
            GetFileType(rx.as_raw_handle()) == FILE_TYPE_PIPE
                && GetFileType(tx.as_raw_handle()) == FILE_TYPE_PIPE
        },
        "Missing parent pipes"
    );
    // A manually supplied switch with redirected streams must not leave a
    // hidden process waiting indefinitely for input.
    let deadline = Instant::now() + Duration::from_secs(2);
    while available(&rx)? < (START.len() + 24) as u32 {
        ensure!(Instant::now() < deadline, "Missing parent handshake");
        thread::sleep(Duration::from_millis(10));
    }
    let mut start = [0; START.len()];
    rx.read_exact(&mut start)?;
    ensure!(&start == START && supported(pid), "Unknown wheel request");
    let mut token = [0; 24];
    rx.read_exact(&mut token)?;
    let target = device(pid, token)?;
    let receiver = Receiver::new()?;
    tx.write_all(&[READY])?;
    tx.flush()?;
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, receiver.0, 0, 0) } > 0 {
        match msg.message {
            WM_INPUT => {
                let step = delta(msg.lParam as _, target);
                // Windows requires default cleanup for foreground WM_INPUT.
                unsafe {
                    DefWindowProcW(msg.hwnd, msg.message, msg.wParam, msg.lParam);
                }
                if let Some(n) = step.filter(|n| *n != 0) {
                    tx.write_all(if n > 0 { b"+" } else { b"-" })?;
                    tx.flush()?;
                }
            }
            WM_INPUT_DEVICE_CHANGE
                if msg.wParam == GIDC_REMOVAL as usize && msg.lParam as HANDLE == target =>
            {
                break;
            }
            WM_TIMER => {
                if available(&rx)? != 0 {
                    break;
                }
            }
            WM_CLOSE => break,
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
    }
    Ok(())
}

pub fn helper(pid: &str) {
    if let Ok(pid) = pid.parse::<u16>() {
        let _ = run(pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_dedicated_keyboard_mouse_collections() {
        let target = r"\\?\HID#VID_1532&PID_0287&MI_02#7&123#{guid}";
        assert!(supported(0x287));
        assert!(!supported(0x2cd));
        assert!(!supported(0xffff));
        assert!(matching_path(&target.to_lowercase(), 0x287));
        assert!(!matching_path(target, 0x286));
        for wrong in ["MI_01", "MI_020", "MI_02&Col01", "MI_00"] {
            assert!(!matching_path(&target.replace("MI_02", wrong), 0x287));
        }
        assert!(!matching_path(&target.replace("1532", "1533"), 0x287));
    }
}
