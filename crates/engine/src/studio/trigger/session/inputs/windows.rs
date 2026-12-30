//! Reuse the foreground Raw Input that winit already receives. Never install
//! a keyboard hook, change registration or accept background input. Messages
//! remain untouched for normal window handling.
use super::*;
use crate::catalog::onboard::local::raw_wheel;
use std::sync::Weak;
use windows_sys::Win32::UI::{Input::*, WindowsAndMessaging::*};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static READERS: Mutex<Vec<Weak<Mutex<Filter>>>> = Mutex::new(Vec::new());

fn foreground() -> Option<usize> {
    // SAFETY: GetForegroundWindow returns a borrowed identity. Check the
    // process without opening it or reading its window title.
    unsafe {
        let window = GetForegroundWindow();
        let mut pid = 0;
        if window.is_null()
            || GetWindowThreadProcessId(window, &mut pid) == 0
            || pid != std::process::id()
        {
            return None;
        }
        Some(window as usize)
    }
}

fn registered(usage: u16) -> bool {
    let mut entries = [RAWINPUTDEVICE::default(); 32];
    let mut n = entries.len() as u32;
    // SAFETY: n advertises the writable capacity in RAWINPUTDEVICE entries.
    let received = unsafe {
        GetRegisteredRawInputDevices(
            entries.as_mut_ptr(),
            &mut n,
            size_of::<RAWINPUTDEVICE>() as u32,
        )
    };
    entries.get(..received as usize).is_some_and(|list| {
        list.iter().any(|entry| {
            entry.usUsagePage == 1
                && entry.usUsage == usage
                && entry.dwFlags == RIDEV_DEVNOTIFY
                && !entry.hwndTarget.is_null()
        })
    })
}

fn candidate(path: &str, pid: u16) -> bool {
    let mut segments = path.split('#');
    let (Some(bus), Some(hardware), Some(instance)) =
        (segments.next(), segments.next(), segments.next())
    else {
        return false;
    };
    if !bus.eq_ignore_ascii_case(r"\\?\HID") || instance.is_empty() {
        return false;
    }
    let mut fields = hardware.split('&');
    fields
        .next()
        .is_some_and(|v| v.eq_ignore_ascii_case("VID_1532"))
        && fields
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case(&format!("PID_{pid:04X}")))
        && fields.next().is_some_and(|mi| {
            mi.len() == 5
                && mi.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("MI_"))
                && mi
                    .get(3..)
                    .is_some_and(|n| u8::from_str_radix(n, 16).is_ok())
        })
}

fn button_count(handle: usize) -> Option<u32> {
    let size = size_of::<RID_DEVICE_INFO>() as u32;
    let mut capacity = size;
    let mut info = RID_DEVICE_INFO {
        cbSize: size,
        ..Default::default()
    };
    // SAFETY: the writable destination has the advertised size. Only
    // access mouse metadata after verifying the returned variant.
    unsafe {
        let n = GetRawInputDeviceInfoW(
            handle as _,
            RIDI_DEVICEINFO,
            (&raw mut info).cast(),
            &mut capacity,
        );
        if n != size || info.dwType != RIM_TYPEMOUSE {
            return None;
        }
        Some(info.Anonymous.mouse.dwNumberOfButtons)
    }
}

enum Change {
    Key(RAWKEYBOARD),
    Buttons(u16),
}

struct Filter {
    kind: u32,
    window: usize,
    guard: Arc<Guard>,
    handles: BTreeMap<usize, String>,
    codes: BTreeMap<u16, u8>,
    state: State,
}
impl Filter {
    fn ready(&self, current: Option<usize>) -> bool {
        if current != Some(self.window) || self.guard.check(false).is_err() {
            self.guard.cancel();
            return false;
        }
        true
    }
    fn changed(&self, handle: usize) {
        if self.handles.contains_key(&handle) {
            self.guard.cancel();
        }
    }
    fn route(&mut self, (kind, handle): (u32, usize), read: impl FnOnce() -> Option<Change>) {
        if self.kind != kind
            || !self.handles.contains_key(&handle)
            || !self.guard.active.load(Ordering::Acquire)
        {
            return;
        }
        let Some(event) = read() else {
            self.guard.cancel();
            return;
        };
        match event {
            Change::Key(event) if kind == RIM_TYPEKEYBOARD => self.key(event),
            Change::Buttons(flags) if kind == RIM_TYPEMOUSE => {
                for (&mask, &button) in &self.codes {
                    if flags & mask != 0 {
                        self.state.set(button, true);
                    }
                    if flags & (mask << 1) != 0 {
                        self.state.set(button, false);
                    }
                }
            }
            _ => self.guard.cancel(),
        }
    }
    fn key(&mut self, event: RAWKEYBOARD) {
        let flags = u32::from(event.Flags);
        if event.VKey == 0xff
            || event.MakeCode == 0
            || event.MakeCode > 0x7f
            || flags & !(RI_KEY_BREAK | RI_KEY_E0) != 0
        {
            return;
        }
        let mut code = event.MakeCode;
        if flags & RI_KEY_E0 != 0 || code == 0x45 && event.VKey == 0x90 {
            code |= 0xe000;
        }
        // The Pause prefix has its own message, which we ignore above.
        if code == 0x45 && event.VKey != 0x13 {
            return;
        }
        if let Some(&usage) = self.codes.get(&code) {
            self.state.set(usage, flags & RI_KEY_BREAK == 0);
        }
    }
}

pub(in crate::studio::trigger::session) struct Selected(Arc<Mutex<Filter>>);
impl Selected {
    pub(in crate::studio::trigger::session) fn open(
        unit: Unit,
        keys: &[u8],
        guard: &Arc<Guard>,
    ) -> Result<Self> {
        let window = foreground().context(INPUT_REVIEW)?;
        let mouse = mouse_model(unit.pid).is_some();
        ensure!(
            registered(if mouse { 2 } else { 6 }) && unit.token() != [0; 24],
            INPUT_REVIEW
        );
        let devices = if mouse {
            raw_wheel::mouse_paths()?
        } else {
            raw_wheel::keyboard_paths()?
        };
        let handles: BTreeMap<_, _> = devices
            .into_iter()
            .filter(|(_, path)| {
                candidate(path, unit.pid) && units::matches_input(unit.pid, path, unit.token())
            })
            .map(|(handle, path)| (handle as usize, path))
            .collect();
        ensure!(!handles.is_empty(), INPUT_REVIEW);
        let mut codes = BTreeMap::new();
        let mut held = [false; 256];
        guard.check(false)?;
        if mouse {
            ensure!(handles.len() == 1, INPUT_REVIEW);
            let count =
                button_count(*handles.first_key_value().unwrap().0).context(INPUT_REVIEW)?;
            // WM_INPUT sends transitions only. A release without a press
            // after Start is ignored, even if the UI click used this mouse.
            for &button in keys {
                ensure!(
                    (1..=5).contains(&button) && u32::from(button) <= count,
                    INPUT_REVIEW
                );
                codes.insert(1 << (2 * (button - 1)), button);
            }
        } else {
            // One desktop snapshot is used only to suppress a possible repeat at
            // startup. It can never raise an edge or select a different device.
            for group in keys.chunks(16) {
                let bits = crate::controls::read(group, false)?.keys;
                for (index, &usage) in group.iter().enumerate() {
                    let code = crate::keycodes::code(usage).context(INPUT_REVIEW)?;
                    ensure!(codes.insert(code, usage).is_none(), INPUT_REVIEW);
                    held[usize::from(usage)] = bits & (1 << index) != 0;
                }
            }
        }
        ensure!(foreground() == Some(window), STOPPED);
        let filter = Arc::new(Mutex::new(Filter {
            kind: if mouse {
                RIM_TYPEMOUSE
            } else {
                RIM_TYPEKEYBOARD
            },
            window,
            guard: guard.clone(),
            handles,
            codes,
            state: State::new(held),
        }));
        let mut readers = READERS.lock().ok().context(STOPPED)?;
        readers.push(Arc::downgrade(&filter));
        ACTIVE.store(true, Ordering::Release);
        Ok(Self(filter))
    }

    pub(in crate::studio::trigger::session) fn sample(&mut self) -> Result<State> {
        let mut filter = self.0.lock().ok().context(STOPPED)?;
        ensure!(
            filter.ready(foreground())
                && filter.handles.iter().all(|(&handle, path)| {
                    raw_wheel::mouse_path(handle as _).as_ref() == Some(path)
                }),
            STOPPED
        );
        Ok(filter.state.take())
    }
}
impl Drop for Selected {
    fn drop(&mut self) {
        if let Ok(mut readers) = READERS.lock() {
            readers.retain(|r| !std::ptr::eq(r.as_ptr(), Arc::as_ptr(&self.0)));
            ACTIVE.store(!readers.is_empty(), Ordering::Release);
        }
    }
}

const HEADER: u32 = size_of::<RAWINPUTHEADER>() as u32;
fn packet_size(kind: u32) -> Option<u32> {
    Some(
        HEADER
            + match kind {
                RIM_TYPEKEYBOARD => size_of::<RAWKEYBOARD>(),
                RIM_TYPEMOUSE => size_of::<RAWMOUSE>(),
                _ => return None,
            } as u32,
    )
}

fn selected_sender(input: HRAWINPUT) -> Option<(u32, usize)> {
    let mut header = RAWINPUTHEADER::default();
    let mut size = HEADER;
    // SAFETY: ask for the fixed header only. The opaque HRAWINPUT is
    // supplied by the current message and never retained.
    let n = unsafe {
        GetRawInputData(
            input,
            RID_HEADER,
            (&raw mut header).cast(),
            &mut size,
            HEADER,
        )
    };
    (n == HEADER
        && packet_size(header.dwType) == Some(header.dwSize)
        && header.wParam == RIM_INPUT as usize
        && !header.hDevice.is_null())
    .then_some((header.dwType, header.hDevice as usize))
}

fn change(input: HRAWINPUT, (kind, handle): (u32, usize)) -> Option<Change> {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: the output buffer has the advertised capacity. Require the
    // same sender and a complete foreground payload before use.
    let n = unsafe { GetRawInputData(input, RID_INPUT, (&raw mut raw).cast(), &mut size, HEADER) };
    if packet_size(kind) == Some(n)
        && raw.header.dwType == kind
        && raw.header.dwSize == n
        && raw.header.wParam == RIM_INPUT as usize
        && raw.header.hDevice as usize == handle
    {
        // SAFETY: packet_size and the header establish the union arm.
        // Read only the button flags, never coordinates or wheel deltas.
        Some(unsafe {
            match kind {
                RIM_TYPEKEYBOARD => Change::Key(raw.data.keyboard),
                RIM_TYPEMOUSE => Change::Buttons(raw.data.mouse.Anonymous.Anonymous.usButtonFlags),
                _ => return None,
            }
        })
    } else {
        None
    }
}

pub fn foreground_message(message: u32, source: usize, data: isize) {
    if !ACTIVE.load(Ordering::Acquire)
        || (message != WM_INPUT_DEVICE_CHANGE
            && (message != WM_INPUT || source != RIM_INPUT as usize))
    {
        return;
    }
    let Ok(readers) = READERS.lock() else { return };
    let window = foreground();
    let mut sender = None;
    for reader in readers.iter().filter_map(Weak::upgrade) {
        let Ok(mut filter) = reader.lock() else {
            continue;
        };
        if message == WM_INPUT_DEVICE_CHANGE {
            filter.changed(data as usize);
        } else if filter.ready(window)
            && let Some(handle) = *sender.get_or_insert_with(|| selected_sender(data as HRAWINPUT))
        {
            filter.route(handle, || change(data as HRAWINPUT, handle));
        }
    }
}

#[cfg(test)]
mod tests;
