//! Explicit scoped driver-mode diagnostic. No input suppression or injection.
#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use hidapi::{BusType, HidApi};
    use std::time::{Duration, Instant};
    use unsynapsed_engine::catalog::units::{self, Scope};
    const PID: u16 = 0x02b3;
    let scope = Scope::primary();
    let inventory = scope.run(units::discover)?;
    let mut candidates: Vec<_> = inventory
        .units
        .into_iter()
        .chain(inventory.arrivals.into_values())
        .filter(|u| u.pid == PID && !u.bluetooth)
        .collect();
    candidates.sort();
    candidates.dedup();
    ensure!(
        candidates.len() == 1,
        "Connect exactly one wired 02B3 keyboard"
    );
    let unit = candidates[0];
    let scope = Scope::Device(unit);
    ensure!(
        std::env::args().any(|a| a == "--driver-test"),
        "Explicit --driver-test required. Close Synapse and UnSynapsed first."
    );
    let _console = driver_test::Console::new()?;
    let slot = if unsynapsed_engine::catalog::onboard::spec(PID).is_some_and(|s| s.slots > 1) {
        Some(scope.run(|| -> anyhow::Result<u8> {
            let mut link = unsynapsed_engine::catalog::PRODUCTS[&PID].open_controls()?;
            unsynapsed_engine::catalog::onboard::active(&mut link)
        })?)
    } else {
        None
    };
    let mut led = unsynapsed_engine::catalog::gaming::HybridLed::open(
        unsynapsed_engine::catalog::gaming::hybrid::session::Scope {
            unit,
            profile: "diagnostic".into(),
            slot,
        },
    )?;
    println!("HYBRID-10b: original Gaming Mode={}", led.read()?);
    let worker = driver_test::Worker::new();
    let mut guard = worker
        .host
        .enter_scoped(unit, unsynapsed_engine::input_mode::Mode::Hybrid { slot })?;
    println!(
        "HYBRID-10b: scoped Driver Mode acquired; Gaming Mode={}",
        led.read()?
    );
    let capture = (|| -> anyhow::Result<()> {
        let api = HidApi::new()?;
        let mut sources = Vec::new();
        let mut keyboard_paths = Vec::new();
        println!(
            "HYBRID-10b Driver Mode probe; unit={unit:?}. No LED writes or input injection.\nRelease all keys. Test left/right Windows keys, Win+E, Alt+Tab and Alt+F4 only. Do not type other keys. Capture lasts 30 seconds."
        );
        for (index, info) in api
            .device_list()
            .filter(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == PID
                    && matches!(d.bus_type(), BusType::Usb)
                    && scope.run(|| units::hid(d))
            })
            .enumerate()
        {
            let path = info
                .path()
                .to_str()
                .context("Non-UTF8 HID path")?
                .to_owned();
            println!(
                "collection={index} interface={} usage_page={:04x} usage={:04x} path={path}",
                info.interface_number(),
                info.usage_page(),
                info.usage()
            );
            if info.usage_page() == 1 && info.usage() == 6 {
                keyboard_paths.push(raw_keys::normalize(&path));
            }
            let result = (|| -> anyhow::Result<_> {
                let device = info.open_device(&api)?;
                let actual = device.get_device_info()?;
                ensure!(
                    actual.path() == info.path() && scope.run(|| units::hid(&actual)),
                    "Collection changed"
                );
                let mut descriptor = [0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
                let len = device.get_report_descriptor(&mut descriptor)?;
                println!(
                    "descriptor collection={index} bytes={:02x?}",
                    &descriptor[..len]
                );
                Ok(device)
            })();
            match result {
                Ok(device) => sources.push((index, path, device)),
                Err(e) => println!("collection={index} path={path} unavailable: {e:#}"),
            }
        }
        ensure!(!sources.is_empty(), "No readable collections");
        println!("HYBRID-10b: Raw Input + WH_KEYBOARD_LL diagnostic");
        let raw = raw_keys::Listener::new(keyboard_paths)?;
        let start = Instant::now();
        let hook = ll_keys::Listener::new(start)?;
        println!("HYBRID-10b: hook installed; tap Alt, then left/right Windows keys");
        while start.elapsed() < Duration::from_secs(30) && !driver_test::stopped() {
            guard.check_unit(unit)?;

            hook.poll();
            let mut failed = Vec::new();
            for (index, path, device) in &mut sources {
                let actual = device.get_device_info()?;
                ensure!(
                    actual.path().to_str().ok() == Some(path.as_str())
                        && scope.run(|| units::hid(&actual)),
                    "Device changed; stopping capture"
                );
                let mut data = [0u8; 1024];
                let len = match device.read_timeout(&mut data, 0) {
                    Ok(len) => len,
                    Err(e) => {
                        println!(
                            "collection={index} path={path} read failed; disabling collection: {e}"
                        );
                        failed.push(*index);
                        continue;
                    }
                };
                if len == 0 {
                    continue;
                }
                let elapsed = start.elapsed().as_millis();
                let lower = path.to_ascii_lowercase();
                match (data[0], len) {
                    (4, 22) if lower.contains("&mi_01&col04#") => println!(
                        "{elapsed}ms collection={index} id=04 fn_candidate={}",
                        data[1]
                    ),
                    (5, 22) if lower.contains("&mi_01&col05#") => println!(
                        "{elapsed}ms collection={index} id=05 diagnostic={:02x?}",
                        &data[..len]
                    ),
                    (1, 22) if lower.contains("&mi_01&col01#") => println!(
                        "{elapsed}ms collection={index} id=01 alt={} tab={} f4={}",
                        data[1] & 0x44 != 0,
                        data[7] & 8 != 0,
                        data[9] & 32 != 0
                    ),
                    (id, _) => println!("{elapsed}ms collection={index} id={id:02x} len={len}"),
                }
            }
            raw.poll(start.elapsed().as_millis());
            hook.poll();
            sources.retain(|(index, _, _)| !failed.contains(index));
            ensure!(
                !sources.is_empty(),
                "All collections failed; stopping capture"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        raw.poll(start.elapsed().as_millis());
        hook.poll();
        hook.summary();
        println!("HYBRID-10b capture complete. Candidate fields are not verified capabilities.");
        Ok(())
    })();
    let before_restore = led.read();
    let restored = guard.finish();
    println!("HYBRID-10b: Gaming Mode before restoration: {before_restore:?}");
    println!("HYBRID-10b: Device Mode restoration: {restored:?}");
    println!(
        "HYBRID-10b: Gaming Mode after restoration: {:?}",
        led.read()
    );
    restored?;
    capture
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Hybrid probe is Windows-only");
}

#[cfg(windows)]
mod raw_keys {
    use std::{
        mem::size_of,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::{Input::*, WindowsAndMessaging::*},
    };

    pub fn normalize(path: &str) -> String {
        let path = path.to_ascii_lowercase();
        let path = path.strip_suffix("\\kbd").unwrap_or(&path);
        for suffix in [
            "#{4d1e55b2-f16f-11cf-88cb-001111000030}",
            "#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        ] {
            if let Some(instance) = path.strip_suffix(suffix) {
                return instance.to_owned();
            }
        }
        path.to_owned()
    }

    pub struct Listener {
        hwnd: HWND,
        paths: Vec<String>,
    }

    impl Listener {
        pub fn new(paths: Vec<String>) -> anyhow::Result<Self> {
            anyhow::ensure!(!paths.is_empty(), "No scoped keyboard paths");
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            // A private message-only window; no hooks or input suppression.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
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
            };
            anyhow::ensure!(
                !hwnd.is_null(),
                "Raw Input window: {}",
                std::io::Error::last_os_error()
            );
            let listener = Self { hwnd, paths };
            let registration = RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 6,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            };
            anyhow::ensure!(
                unsafe {
                    RegisterRawInputDevices(&registration, 1, size_of::<RAWINPUTDEVICE>() as u32)
                } != 0,
                "Raw Input registration: {}",
                std::io::Error::last_os_error()
            );
            for path in &listener.paths {
                println!("expected raw keyboard path={path}");
            }
            println!(
                "Raw Input Win/Alt/Tab/F4 diagnostic ready; scoped keyboard paths={}",
                listener.paths.len()
            );
            Ok(listener)
        }

        pub fn poll(&self, elapsed: u128) {
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_INPUT {
                        let mut input: RAWINPUT = std::mem::zeroed();
                        let mut size = size_of::<RAWINPUT>() as u32;
                        let read = GetRawInputData(
                            msg.lParam as HRAWINPUT,
                            RID_INPUT,
                            (&mut input as *mut RAWINPUT).cast(),
                            &mut size,
                            size_of::<RAWINPUTHEADER>() as u32,
                        );
                        if read != u32::MAX
                            && read as usize
                                >= size_of::<RAWINPUTHEADER>() + size_of::<RAWKEYBOARD>()
                            && input.header.dwType == RIM_TYPEKEYBOARD
                        {
                            let key = input.data.keyboard;
                            let target = match key.VKey {
                                0x12 | 0xa4 | 0xa5 => "Alt",
                                0x09 => "Tab",
                                0x73 => "F4",
                                0x5b => "LWin",
                                0x5c => "RWin",
                                _ => "",
                            };
                            if !target.is_empty() && !input.header.hDevice.is_null() {
                                let mut path = [0u16; 1024];
                                let mut count = path.len() as u32;
                                let n = GetRawInputDeviceInfoW(
                                    input.header.hDevice,
                                    RIDI_DEVICENAME,
                                    path.as_mut_ptr().cast(),
                                    &mut count,
                                );
                                if n != u32::MAX && n > 0 && (n as usize) <= path.len() {
                                    let end =
                                        path.iter().position(|&c| c == 0).unwrap_or(n as usize);
                                    let name = normalize(&String::from_utf16_lossy(&path[..end]));
                                    let matched = self.paths.contains(&name);
                                    println!(
                                        "{elapsed}ms {target} candidate matched={matched} path={name}"
                                    );
                                    if matched {
                                        let down = key.Flags & 1 == 0;
                                        println!(
                                            "{elapsed}ms raw_{target} down={down} scan={:02x} flags={:02x}",
                                            key.MakeCode, key.Flags
                                        );
                                    }
                                } else {
                                    println!("{elapsed}ms Target device name lookup failed: {n}");
                                }
                            }
                        } else {
                            println!(
                                "{elapsed}ms WM_INPUT read={read} size={size} type={}",
                                input.header.dwType
                            );
                        }
                    }
                    // Default window processing also releases foreground WM_INPUT resources.
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let registration = RAWINPUTDEVICE {
                usUsagePage: 1,
                usUsage: 6,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: null_mut(),
            };
            unsafe {
                RegisterRawInputDevices(&registration, 1, size_of::<RAWINPUTDEVICE>() as u32);
                DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(windows)]
mod ll_keys {
    use std::{cell::RefCell, collections::VecDeque, ptr::null_mut, time::Instant};
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    };

    struct Event {
        elapsed: u128,
        vk: u32,
        scan: u32,
        flags: u32,
        message: usize,
    }
    struct Capture {
        start: Instant,
        events: VecDeque<Event>,
        dropped: usize,
        callbacks: usize,
        targets: usize,
    }
    thread_local! {
        static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == 0 && lparam != 0 {
            let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            {
                let _ = CAPTURE.try_with(|cell| {
                    if let Ok(mut slot) = cell.try_borrow_mut() {
                        if let Some(capture) = slot.as_mut() {
                            capture.callbacks += 1;
                            if !matches!(key.vkCode, 0x12 | 0xa4 | 0xa5 | 0x09 | 0x73 | 0x5b | 0x5c)
                            {
                                return;
                            }
                            capture.targets += 1;
                            if capture.events.len() < 1024 {
                                capture.events.push_back(Event {
                                    elapsed: capture.start.elapsed().as_millis(),
                                    vk: key.vkCode,
                                    scan: key.scanCode,
                                    flags: key.flags,
                                    message: wparam,
                                });
                            } else {
                                capture.dropped += 1;
                            }
                        }
                    }
                });
            }
        }
        // Always forward, including injected events and unrelated keys.
        unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
    }

    pub struct Listener(HHOOK);
    impl Listener {
        pub fn new(start: Instant) -> anyhow::Result<Self> {
            CAPTURE.with(|cell| {
                *cell.borrow_mut() = Some(Capture {
                    start,
                    events: VecDeque::with_capacity(1024),
                    dropped: 0,
                    callbacks: 0,
                    targets: 0,
                });
            });
            let hook = unsafe {
                SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(callback),
                    GetModuleHandleW(std::ptr::null()),
                    0,
                )
            };
            if hook.is_null() {
                CAPTURE.with(|cell| *cell.borrow_mut() = None);
                anyhow::bail!(
                    "Low-level hook registration: {}",
                    std::io::Error::last_os_error()
                );
            }
            println!(
                "LL diagnostic ready; global, device identity unknown; no suppression or injection"
            );
            Ok(Self(hook))
        }
        pub fn summary(&self) {
            CAPTURE.with(|cell| {
                if let Some(capture) = cell.borrow().as_ref() {
                    println!(
                        "HYBRID-10b LL summary: callbacks={} target_events={}",
                        capture.callbacks, capture.targets
                    );
                }
            });
        }
        pub fn poll(&self) {
            // PeekMessage dispatches pending sent hook callbacks on this thread.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                // Raw Input listener owns queued messages; do not consume them here.
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            }
            CAPTURE.with(|cell| {
                if let Some(capture) = cell.borrow_mut().as_mut() {
                    for event in capture.events.drain(..) {
                        let name = match event.vk { 0x09 => "Tab", 0x73 => "F4", 0x5b => "LWin", 0x5c => "RWin", _ => "Alt" };
                        println!("{}ms ll_{} down={} scan={:02x} flags={:02x} injected={} alt_context={} msg={:04x}",
                            event.elapsed, name, event.flags & 0x80 == 0, event.scan,
                            event.flags, event.flags & 0x10 != 0, event.flags & 0x20 != 0, event.message);
                    }
                    if capture.dropped != 0 {
                        println!("LL dropped={}", capture.dropped);
                        capture.dropped = 0;
                    }
                }
            });
        }
    }
    impl Drop for Listener {
        fn drop(&mut self) {
            unsafe {
                UnhookWindowsHookEx(self.0);
            }
            CAPTURE.with(|cell| *cell.borrow_mut() = None);
        }
    }
}

#[cfg(windows)]
mod driver_test {
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread,
        time::Duration,
    };
    use unsynapsed_engine::input_mode::{Host, Modes};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    static STOP: AtomicBool = AtomicBool::new(false);
    pub fn stopped() -> bool {
        STOP.load(Ordering::Relaxed)
    }
    unsafe extern "system" fn handler(event: u32) -> i32 {
        if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
            STOP.store(true, Ordering::Relaxed);
            1
        } else {
            0
        }
    }
    pub struct Console;
    impl Console {
        pub fn new() -> anyhow::Result<Self> {
            if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Self)
        }
    }
    impl Drop for Console {
        fn drop(&mut self) {
            unsafe {
                SetConsoleCtrlHandler(Some(handler), 0);
            }
        }
    }
    pub struct Worker {
        pub host: Host,
        stop: mpsc::Sender<()>,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Worker {
        pub fn new() -> Self {
            let (tx, rx) = mpsc::channel();
            let (stop, stopped) = mpsc::channel();
            let thread = thread::spawn(move || {
                let mut modes = Modes::default();
                loop {
                    if stopped.try_recv().is_ok() {
                        break;
                    }
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(cmd) => {
                            if let Some(e) = modes.process(cmd, false) {
                                eprintln!("{e}");
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => modes.tick(),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
            Self {
                host: Host::new(move |cmd| tx.send(cmd).is_ok()),
                stop,
                thread: Some(thread),
            }
        }
    }
    impl Drop for Worker {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}
