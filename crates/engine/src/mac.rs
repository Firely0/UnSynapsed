//! Non-exclusive IOHID access. Unnumbered feature reports omit the zero prefix.
//! Numbered reports include their ID in both the buffer and the IOHID call.
//! <https://github.com/apple-oss-distributions/IOKitUser/blob/main/hid.subproj/IOHIDDevice.h>
//! <https://github.com/libusb/hidapi/blob/master/mac/hid.c>
pub(crate) mod buttons;
pub mod comparison;
pub(crate) mod gamepad;
mod local;
pub mod ports;
pub mod tap;
mod virtual_pad;
pub(crate) mod vitals;
pub use local::LocalInput;
pub use virtual_pad::VirtualPad;

use crate::{
    catalog::kraken::mailbox::{Framing, Inbox},
    link::{
        Transport, collections,
        macos::{self, Operation},
    },
};
use anyhow::{Result, bail, ensure};
use std::{
    cell::{Cell, RefCell, UnsafeCell},
    ffi::{c_char, c_void},
    ptr::{null, null_mut},
    rc::Rc,
};

type Ref = *const c_void;
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(p: Ref);
    fn CFRetain(p: Ref) -> Ref;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(value: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFStringCreateWithCString(a: Ref, s: *const c_char, enc: u32) -> Ref;
    fn CFNumberGetValue(n: Ref, kind: i32, out: *mut i32) -> u8;
    fn CFSetGetCount(set: Ref) -> isize;
    fn CFSetGetValues(set: Ref, v: *mut Ref);
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: Ref) -> isize;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFEqual(a: Ref, b: Ref) -> u8;
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: u8) -> i32;
}
type ReportCallback = unsafe extern "C" fn(*mut c_void, i32, Ref, u32, u32, *mut u8, isize);
type RemovalCallback = unsafe extern "C" fn(*mut c_void, i32, Ref);
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDManagerCreate(allocator: Ref, options: u32) -> Ref;
    fn IOHIDManagerSetDeviceMatching(manager: Ref, dictionary: Ref);
    fn IOHIDManagerCopyDevices(manager: Ref) -> Ref;
    fn IOHIDDeviceGetProperty(device: Ref, key: Ref) -> Ref;
    fn IOHIDDeviceOpen(device: Ref, options: u32) -> i32;
    fn IOHIDDeviceClose(device: Ref, options: u32) -> i32;
    fn IOHIDDeviceGetService(device: Ref) -> u32;
    fn IORegistryEntryGetParentEntry(entry: u32, plane: *const c_char, parent: *mut u32) -> i32;
    fn IORegistryEntryCreateCFProperty(entry: u32, key: Ref, allocator: Ref, options: u32) -> Ref;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOHIDDeviceScheduleWithRunLoop(device: Ref, run_loop: Ref, mode: Ref);
    fn IOHIDDeviceUnscheduleFromRunLoop(device: Ref, run_loop: Ref, mode: Ref);
    fn IOHIDDeviceRegisterInputReportCallback(
        device: Ref,
        buffer: *mut u8,
        size: isize,
        callback: Option<ReportCallback>,
        context: *mut c_void,
    );
    fn IOHIDDeviceRegisterRemovalCallback(
        device: Ref,
        callback: Option<RemovalCallback>,
        context: *mut c_void,
    );
    fn IOHIDDeviceSetReport(device: Ref, kind: u32, id: isize, bytes: *const u8, len: isize)
    -> i32;
    fn IOHIDDeviceGetReport(
        device: Ref,
        kind: u32,
        id: isize,
        bytes: *mut u8,
        len: *mut isize,
    ) -> i32;
}
struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
// Close with the same options as the corresponding IOHIDDeviceOpen.
struct Device(Owned, u32);
impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            IOHIDDeviceClose(self.0.0, self.1);
        }
    }
}
fn devices() -> Result<Vec<Owned>> {
    // SAFETY: Create/Copy return +1. Retain each device before releasing the set.
    unsafe {
        let manager = IOHIDManagerCreate(null(), 0);
        ensure!(!manager.is_null(), "IOHID manager failed");
        let manager = Owned(manager);
        IOHIDManagerSetDeviceMatching(manager.0, null_mut());
        let set = IOHIDManagerCopyDevices(manager.0);
        if set.is_null() {
            return Ok(Vec::new());
        }
        let set = Owned(set);
        let mut values = vec![null(); CFSetGetCount(set.0) as usize];
        if !values.is_empty() {
            CFSetGetValues(set.0, values.as_mut_ptr());
        }
        Ok(values
            .into_iter()
            .map(|p| Owned(CFRetain(p)))
            .filter(|d| {
                prop(d, c"VendorID") != 0x1532
                    || prop(d, c"ProductID") == i32::from(crate::catalog::onboard::pod::PID)
                    || crate::catalog::units::apple(prop(d, c"ProductID") as u16, || {
                        ports::hid_parent(d)
                    })
            })
            .collect())
    }
}
fn prop(d: &Owned, k: &std::ffi::CStr) -> i32 {
    let Ok(key) = cf_string(k) else { return -1 };
    number(unsafe { IOHIDDeviceGetProperty(d.0, key.0) })
}

fn number(value: Ref) -> i32 {
    let mut n = -1;
    if unsafe {
        !value.is_null()
            && CFGetTypeID(value) == CFNumberGetTypeID()
            && CFNumberGetValue(value, 3, &mut n) != 0
    } {
        n
    } else {
        -1
    }
}

fn cf_string(s: &std::ffi::CStr) -> Result<Owned> {
    let raw = unsafe { CFStringCreateWithCString(null(), s.as_ptr(), 0x08000100) };
    ensure!(!raw.is_null(), "Failed to create IOHID property name");
    Ok(Owned(raw))
}

fn is_usb(device: &Owned) -> Result<bool> {
    let key = cf_string(c"Transport")?;
    let usb = cf_string(c"USB")?;
    let transport = unsafe { IOHIDDeviceGetProperty(device.0, key.0) };
    Ok(!transport.is_null() && unsafe { CFEqual(transport, usb.0) } != 0)
}

// kUSBInterfaceNumber is bInterfaceNumber. Newer systems can expose it
// only on a parent in the IOService plane, as in HIDAPI's macOS backend.
fn usb_interface(device: &Owned) -> i32 {
    let direct = prop(device, c"bInterfaceNumber");
    if direct >= 0 {
        return direct;
    }
    let legacy = prop(device, c"USBInterfaceNumber");
    if legacy >= 0 {
        return legacy;
    }
    // A Bluetooth peripheral may have a USB adapter among its ancestors.
    if !is_usb(device).unwrap_or(false) {
        return -1;
    }
    let Ok(key) = cf_string(c"bInterfaceNumber") else {
        return -1;
    };
    // IOHIDDeviceGetService is borrowed. Every successful parent lookup
    // returns an owned Mach port which we release even on early exit.
    unsafe {
        let mut current = IOHIDDeviceGetService(device.0);
        if current == 0 {
            return -1;
        }
        for depth in 0..3 {
            let mut parent = 0;
            let status = IORegistryEntryGetParentEntry(current, c"IOService".as_ptr(), &mut parent);
            if depth != 0 {
                IOObjectRelease(current);
            }
            if status != 0 || parent == 0 {
                return -1;
            }
            current = parent;
            let property = IORegistryEntryCreateCFProperty(current, key.0, null(), 0);
            if !property.is_null() {
                IOObjectRelease(current);
                let value = Owned(property);
                return number(value.0);
            }
        }
        IOObjectRelease(current);
    }
    -1
}
pub fn inventory() -> Result<String> {
    Ok(devices()?
        .iter()
        .filter(|d| prop(d, c"VendorID") == 0x1532)
        .map(|d| {
            let pid = prop(d, c"ProductID");
            let mut row = format!(
                "1532:{pid:04X} interface {} usage {:04X}:{:04X}",
                usb_interface(d),
                prop(d, c"PrimaryUsagePage"),
                prop(d, c"PrimaryUsage")
            );
            if crate::link::needs_usb_identity(pid as u16) && is_usb(d).unwrap_or(false) {
                let name = local::string_property(d, c"Product").ok().flatten();
                let revision = u16::try_from(prop(d, c"VersionNumber")).ok();
                row.push_str(&crate::link::usb_identity(name.as_deref(), revision));
            }
            row.push('\n');
            row
        })
        .collect())
}
pub fn connected() -> Result<Vec<u16>> {
    Ok(devices()?
        .iter()
        .filter(|d| prop(d, c"VendorID") == 0x1532)
        .filter_map(|d| {
            let pid = u16::try_from(prop(d, c"ProductID")).ok()?;
            (!crate::catalog::gamepad::input::supported(pid) || is_usb(d).unwrap_or(false))
                .then_some(pid)
        })
        .collect())
}
pub fn open_interface(
    pid: u16,
    interface: i32,
    fallback: Option<(u16, u16)>,
) -> Result<Box<dyn Transport>> {
    Ok(Box::new(open_matching(pid, interface, fallback, true)?))
}

fn check_io(status: i32, operation: Operation) -> Result<()> {
    // Only check on a relevant access error. This never prompts and
    // does not make Input Monitoring a requirement for vendor controls.
    macos::check(status, operation, || {
        !crate::TEST_SUPPORT && objc2_core_graphics::CGPreflightListenEventAccess()
    })
}

fn open_handle(d: Owned, options: u32) -> Result<Device> {
    let operation = match options {
        0 => Operation::Open,
        1 => Operation::Seize,
        _ => bail!("Cannot open HID device"),
    };
    // SAFETY: d is retained until the matching close with these options.
    check_io(unsafe { IOHIDDeviceOpen(d.0, options) }, operation)?;
    Ok(Device(d, options))
}

fn standard_feature(device: &Owned, usage: Option<(u16, u16)>) -> bool {
    let Ok(key) = cf_string(c"ReportDescriptor") else {
        return false;
    };
    matches!(local::descriptor(device, &key), Ok(Some(desc)) if collections::feature_bytes(&desc, usage) == Some(90))
}

fn open_device(pid: u16, interface: i32, fallback: Option<(u16, u16)>) -> Result<Device> {
    open_matching(pid, interface, fallback, false)
}

fn open_matching(
    pid: u16,
    interface: i32,
    fallback: Option<(u16, u16)>,
    standard: bool,
) -> Result<Device> {
    let mut choices: Vec<_> = devices()?
        .into_iter()
        .filter(|d| {
            if prop(d, c"VendorID") != 0x1532
                || prop(d, c"ProductID") != pid as i32
                || !is_usb(d).unwrap_or(false)
            {
                return false;
            }
            if (matches!(pid, 0xf66 | crate::catalog::emote::PID)
                || crate::catalog::sound::wired::registered(pid))
                && (prop(d, c"PrimaryUsagePage"), prop(d, c"PrimaryUsage")) != (12, 1)
            {
                return false;
            }
            let index = usb_interface(d);
            if let Some(legacy) = crate::catalog::legacy_matrix::find(pid) {
                return legacy.collection(
                    interface,
                    index,
                    (prop(d, c"PrimaryUsagePage"), prop(d, c"PrimaryUsage")),
                );
            }
            if index >= 0 {
                if pid == crate::catalog::emote::PID {
                    return crate::catalog::emote::interface(interface, index);
                }
                return index == interface || (pid == 0xd03 && interface == -1);
            }
            fallback.is_some_and(|(page, usage)| {
                // IOHIDKeys.h: a composite device's primary usage can
                // omit the registered application. Only accept a secondary
                // usage when that application owns this exact feature.
                (prop(d, c"PrimaryUsagePage"), prop(d, c"PrimaryUsage"))
                    == (page as i32, usage as i32)
                    || (standard
                        && prop(d, c"MaxFeatureReportSize") == 90
                        && standard_feature(d, fallback))
            })
        })
        .collect();
    if standard
        && choices.len() > 1
        && interface >= 0
        && choices.iter().all(|d| usb_interface(d) == interface)
        && let Some(index) = collections::unique_feature(
            pid,
            choices
                .iter()
                .map(|d| (ports::hid_parent(d), prop(d, c"MaxFeatureReportSize"))),
        )
        && standard_feature(&choices[index], fallback)
    {
        return open_handle(choices.swap_remove(index), 0);
    }
    if choices.len() != 1 {
        bail!(
            "Expected one matching HID interface, found {}",
            choices.len()
        )
    }
    open_handle(choices.remove(0), 0)
}
impl Transport for Device {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        check_io(
            unsafe { IOHIDDeviceSetReport(self.0.0, 2, 0, b.as_ptr(), 90) },
            Operation::Send,
        )
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut n = 90;
        let mut b = [0; 90];
        check_io(
            unsafe { IOHIDDeviceGetReport(self.0.0, 2, 0, b.as_mut_ptr(), &mut n) },
            Operation::Receive,
        )?;
        ensure!(n == 90, "IOHID feature read failed");
        Ok(b)
    }
}

/// Numbered audio feature reports include the ID as the first byte.
pub struct Audio(Device);
impl Audio {
    pub(crate) fn mixer_output(&self, data: &[u8; 66]) -> Result<()> {
        let id = isize::from(data[0]);
        ensure!(matches!(id, 4 | 19), "Unexpected mixer DSP request");
        // SAFETY: synchronous output, including the report ID.
        ensure!(
            unsafe { IOHIDDeviceSetReport(self.0.0.0, 1, id, data.as_ptr(), 66) } == 0,
            "Mixer output request failed"
        );
        Ok(())
    }
    pub(crate) fn mixer_input(&self, data: &mut [u8; 16]) -> Result<()> {
        let mut len = 16isize;
        // SAFETY: the buffer remains live for this synchronous request.
        ensure!(
            unsafe { IOHIDDeviceGetReport(self.0.0.0, 0, 18, data.as_mut_ptr(), &mut len) } == 0
                && len == 16,
            "Incomplete mixer DSP reply"
        );
        Ok(())
    }
    pub(crate) fn open_usage(pid: u16, interface: i32, usage: (u16, u16)) -> Result<Self> {
        let device = open_device(pid, interface, Some(usage))?;
        ensure!(
            is_usb(&device.0)?
                && (
                    prop(&device.0, c"PrimaryUsagePage"),
                    prop(&device.0, c"PrimaryUsage")
                ) == (i32::from(usage.0), i32::from(usage.1)),
            "Unexpected audio usage"
        );
        Ok(Self(device))
    }
    pub fn open(pid: u16, interface: i32) -> Result<Self> {
        let device = open_device(pid, interface, None)?;
        ensure!(is_usb(&device.0)?, "Expected USB audio transport");
        Ok(Self(device))
    }
    pub fn send(&self, bytes: &[u8]) -> Result<()> {
        ensure!(
            matches!(bytes.len(), 17 | 64 | 65 | 91),
            "Invalid audio request size"
        );
        let id = isize::from(bytes[0]);
        // SAFETY: IOHID uses the slice synchronously, including the ID.
        ensure!(
            unsafe {
                IOHIDDeviceSetReport(self.0.0.0, 2, id, bytes.as_ptr(), bytes.len() as isize)
            } == 0,
            "IOHID audio feature request failed"
        );
        Ok(())
    }
    pub fn recv(&self, bytes: &mut [u8]) -> Result<usize> {
        let n = self.recv_feature(bytes)?;
        ensure!(n == bytes.len(), "Incomplete IOHID audio feature response");
        Ok(n)
    }
    pub(crate) fn recv_feature(&self, bytes: &mut [u8]) -> Result<usize> {
        ensure!(
            matches!(bytes.len(), 17 | 64 | 65 | 91),
            "Invalid audio reply size"
        );
        let id = isize::from(bytes[0]);
        let mut n = bytes.len() as isize;
        // SAFETY: the in/out count is initialized to the full buffer size.
        ensure!(
            unsafe { IOHIDDeviceGetReport(self.0.0.0, 2, id, bytes.as_mut_ptr(), &mut n) } == 0
                && (0..=bytes.len() as isize).contains(&n),
            "Invalid IOHID audio feature response"
        );
        Ok(n as usize)
    }
}

// No dispatch queue and no extra thread. IOHID delivers these callbacks
// only while the owner pumps its private mode on the worker run loop.
// The Rc keeps both the context and report buffer at stable addresses,
// and prevents moving this session between threads.
struct CallbackState {
    inbox: Inbox,
    buffer: UnsafeCell<[u8; 65]>,
}

unsafe extern "C" fn on_input(
    context: *mut c_void,
    result: i32,
    sender: Ref,
    kind: u32,
    id: u32,
    data: *mut u8,
    len: isize,
) {
    // SAFETY: IOHID returns our registered context and provides the report
    // only for this call. Validate length before borrowing, then copy it.
    let state = unsafe { &*context.cast::<CallbackState>() };
    let bytes = if result == 0 && !data.is_null() && (1..=65).contains(&len) {
        unsafe { std::slice::from_raw_parts(data, len as usize) }
    } else {
        &[]
    };
    state.inbox.accept(sender as usize, result, kind, id, bytes);
}

unsafe extern "C" fn on_removal(context: *mut c_void, _: i32, _: Ref) {
    // SAFETY: the owning Headset unregisters this callback before freeing state.
    unsafe { &*context.cast::<CallbackState>() }.inbox.close();
}

pub struct Headset {
    // Fields drop in order. Close the device before releasing callback data.
    device: Device,
    mode: Owned,
    run_loop: Ref,
    state: Rc<CallbackState>,
}

impl Headset {
    pub fn open(pid: u16, interface: i32) -> Result<Self> {
        Self::open_mode(pid, interface, Framing::Legacy)
    }
    fn open_mode(pid: u16, interface: i32, framing: Framing) -> Result<Self> {
        let device = open_device(pid, interface, None)?;
        let handle = device.0.0;
        ensure!(is_usb(&device.0)?, "Expected a USB device");
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        ensure!(!run_loop.is_null(), "Missing IOHID worker run loop");
        let mode = cf_string(c"UnSynapsed.Kraken.Reports")?;
        let state = Rc::new(CallbackState {
            inbox: Inbox::new(handle as usize, framing),
            buffer: UnsafeCell::new([0; 65]),
        });
        let context = Rc::as_ptr(&state).cast_mut().cast();
        // SAFETY: all fallible setup is complete. The retained device, mode,
        // buffer and context remain valid through deregistration in Drop.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                handle,
                state.buffer.get().cast(),
                65,
                Some(on_input),
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(handle, Some(on_removal), context);
            IOHIDDeviceScheduleWithRunLoop(handle, run_loop, mode.0);
        }
        Ok(Self {
            device,
            mode,
            run_loop,
            state,
        })
    }

    pub fn receive(&self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
        self.state.inbox.receive(data, timeout, |seconds| unsafe {
            CFRunLoopRunInMode(self.mode.0, seconds, 1)
        })
    }

    pub fn send(&self, data: &[u8; 37]) -> Result<()> {
        ensure!(
            data[0] == 4 && matches!(data[1], 0 | 0x40),
            "Invalid headset report"
        );
        // Output report, ID 4. Numbered IOHID reports include the ID byte.
        ensure!(
            unsafe { IOHIDDeviceSetReport(self.device.0.0, 1, 4, data.as_ptr(), 37) } == 0,
            "IOHID headset output failed"
        );
        Ok(())
    }
}

/// USB devices with numbered HID output and interrupt input reports.
/// Keep the asynchronous buffer alive through run-loop teardown.
pub struct Interrupt(Headset);
impl Interrupt {
    pub fn descriptor(&self) -> Result<Vec<u8>> {
        let key = cf_string(c"ReportDescriptor")?;
        local::descriptor(&self.0.device.0, &key)?
            .ok_or_else(|| anyhow::anyhow!("Missing USB report descriptor"))
    }
    pub fn open(pid: u16, interface: i32) -> Result<Self> {
        Ok(Self(Headset::open_mode(pid, interface, Framing::Numbered)?))
    }
    pub(crate) fn open_oled(pid: u16, interface: i32) -> Result<Self> {
        Ok(Self(Headset::open_mode(pid, interface, Framing::Oled)?))
    }
    pub(crate) fn write_oled(&self, report: &[u8; 64]) -> Result<()> {
        // SAFETY: Unnumbered IOHID output takes the raw payload. The HIDAPI
        // convention of prepending zero does not apply here.
        ensure!(
            unsafe { IOHIDDeviceSetReport(self.0.device.0.0, 1, 0, report.as_ptr(), 64) } == 0,
            "OLED write failed"
        );
        Ok(())
    }
    pub(crate) fn read_timeout(&self, data: &mut [u8], timeout: i32) -> Result<usize> {
        self.0.state.inbox.receive(data, timeout, |seconds| unsafe {
            CFRunLoopRunInMode(self.0.mode.0, seconds, 1)
        })
    }
    pub(crate) fn mixer_status(&self, data: &mut [u8; 16]) -> Result<usize> {
        let mut n = data.len() as isize;
        ensure!(data[0] == 9, "Unexpected mixer status request");
        // SAFETY: IOHID writes synchronously into the sized buffer on the open device.
        ensure!(
            unsafe { IOHIDDeviceGetReport(self.0.device.0.0, 0, 9, data.as_mut_ptr(), &mut n) }
                == 0
                && (8..=16).contains(&n),
            "Cannot read mixer status"
        );
        Ok(n as usize)
    }
    pub(crate) fn input_status(&self, data: &mut [u8; 64]) -> Result<()> {
        let mut n = data.len() as isize;
        // SAFETY: the open device and report buffer live through this synchronous read.
        ensure!(
            unsafe {
                IOHIDDeviceGetReport(
                    self.0.device.0.0,
                    0,
                    isize::from(data[0]),
                    data.as_mut_ptr(),
                    &mut n,
                )
            } == 0
                && n == 64,
            "Cannot read USB input status"
        );
        Ok(())
    }
    pub fn write(&self, data: &[u8]) -> Result<usize> {
        ensure!(
            (1..=65).contains(&data.len()) && data[0] != 0,
            "Invalid USB output"
        );
        // SAFETY: IOHID consumes the full numbered report synchronously.
        ensure!(
            unsafe {
                IOHIDDeviceSetReport(
                    self.0.device.0.0,
                    1,
                    isize::from(data[0]),
                    data.as_ptr(),
                    data.len() as isize,
                )
            } == 0,
            "IOHID output failed"
        );
        Ok(data.len())
    }
}

impl Drop for Headset {
    fn drop(&mut self) {
        self.state.inbox.close();
        let handle = self.device.0.0;
        let context = Rc::as_ptr(&self.state).cast_mut().cast();
        // SAFETY: deregister using the original context. The sole run loop
        // cannot dispatch concurrently with this same-thread teardown.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                handle,
                self.state.buffer.get().cast(),
                65,
                None,
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(handle, None, context);
            IOHIDDeviceUnscheduleFromRunLoop(handle, self.run_loop, self.mode.0);
        }
    }
}

// Dock input reports use a different interface and framing from the
// feature reports. Store only parsed scan and pairing notifications.
struct DockCallback {
    sender: Ref,
    failed: Cell<bool>,
    events: RefCell<Vec<Result<crate::pairing::Event>>>,
    buffer: UnsafeCell<[u8; 64]>,
}

unsafe extern "C" fn on_dock_input(
    context: *mut c_void,
    result: i32,
    sender: Ref,
    kind: u32,
    id: u32,
    data: *mut u8,
    len: isize,
) {
    // SAFETY: the registered context and buffer are retained by DockEvents
    // for the lifetime of the callback, on this worker's run loop only.
    let state = unsafe { &*context.cast::<DockCallback>() };
    if sender != state.sender || result != 0 || kind != 0 {
        state.failed.set(true);
        return;
    }
    if !matches!(id, 5 | 9) {
        return;
    }
    if data.is_null() || !(2..=64).contains(&len) {
        state.failed.set(true);
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
    if u32::from(bytes[0]) != id {
        state.failed.set(true);
        return;
    }
    if let Some(event) = crate::pairing::parse_event(bytes).transpose() {
        if let Ok(mut queue) = state.events.try_borrow_mut()
            && queue.len() < crate::pairing::EVENT_BUDGET
        {
            queue.push(event);
        } else {
            state.failed.set(true);
        }
    }
}

unsafe extern "C" fn on_dock_removal(context: *mut c_void, _: i32, _: Ref) {
    // SAFETY: DockEvents unregisters this callback before freeing the Rc.
    unsafe { &*context.cast::<DockCallback>() }.failed.set(true);
}

pub struct DockEvents {
    device: Device,
    mode: Owned,
    run_loop: Ref,
    state: Rc<DockCallback>,
}

impl DockEvents {
    pub fn open(receiver: u16) -> Result<Self> {
        let device = open_device(receiver, 1, None)?;
        ensure!(is_usb(&device.0)?, "Expected a USB receiver");
        let key = cf_string(c"ReportDescriptor")?;
        // SAFETY: IOHID owns the borrowed CFData. Validate its type, length
        // and data pointer and parse it before releasing the device.
        unsafe {
            let desc = IOHIDDeviceGetProperty(device.0.0, key.0);
            ensure!(
                !desc.is_null() && CFGetTypeID(desc) == CFDataGetTypeID(),
                "Missing receiver report descriptor"
            );
            let len = CFDataGetLength(desc);
            let ptr = CFDataGetBytePtr(desc);
            ensure!(
                (1..=4096).contains(&len) && !ptr.is_null(),
                "Invalid receiver descriptor"
            );
            let raw = std::slice::from_raw_parts(ptr, len as usize);
            crate::pairing::validate_reports(receiver, crate::pairing::notification_mask(raw)?)?;
        }
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        ensure!(!run_loop.is_null(), "Missing IOHID worker run loop");
        let mode = cf_string(c"UnSynapsed.Dock.Pairing")?;
        let state = Rc::new(DockCallback {
            sender: device.0.0,
            failed: Cell::new(false),
            events: RefCell::new(Vec::with_capacity(crate::pairing::EVENT_BUDGET)),
            buffer: UnsafeCell::new([0; 64]),
        });
        let context = Rc::as_ptr(&state).cast_mut().cast();
        // SAFETY: the Rc provides stable storage through teardown, and only
        // receive() on the same worker pumps this private mode.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                state.sender,
                state.buffer.get().cast(),
                64,
                Some(on_dock_input),
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(state.sender, Some(on_dock_removal), context);
            IOHIDDeviceScheduleWithRunLoop(state.sender, run_loop, mode.0);
        }
        Ok(Self {
            device,
            mode,
            run_loop,
            state,
        })
    }

    pub fn receive(&self) -> Result<Vec<crate::pairing::Event>> {
        // Pump the private loop to idle before accepting a scan result.
        // Non-pairing input consumes work but never occupies an event slot.
        for _ in 0..=crate::pairing::REPORT_BUDGET {
            let result = unsafe { CFRunLoopRunInMode(self.mode.0, 0.0, 1) };
            ensure!(!self.state.failed.get(), "Lost dock notifications");
            match result {
                4 => continue, // kCFRunLoopRunHandledSource
                3 => return self.state.events.borrow_mut().drain(..).collect(),
                _ => bail!("Dock notification listener stopped"),
            }
        }
        bail!("Dock notification queue overflow")
    }
}

impl Drop for DockEvents {
    fn drop(&mut self) {
        let handle = self.device.0.0;
        let context = Rc::as_ptr(&self.state).cast_mut().cast();
        // SAFETY: no concurrent dispatch. Close the device before releasing
        // the callback state and its report buffer.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                handle,
                self.state.buffer.get().cast(),
                64,
                None,
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(handle, None, context);
            IOHIDDeviceUnscheduleFromRunLoop(handle, self.run_loop, self.mode.0);
        }
    }
}

pub struct StripOutput(Device, usize);
impl StripOutput {
    pub fn open(pid: u16) -> Result<Self> {
        let size = match pid {
            0xf1f => 320,
            0xf2c => 380,
            _ => bail!("Unexpected ARGB device"),
        };
        let d = open_device(pid, 1, None)?;
        ensure!(is_usb(&d.0)?, "Expected USB ARGB interface");
        let max = prop(&d.0, c"MaxFeatureReportSize");
        ensure!(
            max <= 0 || max as usize == size,
            "Wrong ARGB feature interface"
        );
        Ok(Self(d, size))
    }
    pub fn send(&self, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() == self.1 + 1 && data[0] == 0 && matches!(data[1], 4 | 132),
            "Invalid ARGB frame"
        );
        // SAFETY: synchronous IOHID write, no report ID prefix on macOS.
        ensure!(
            unsafe { IOHIDDeviceSetReport(self.0.0.0, 2, 0, data[1..].as_ptr(), self.1 as isize) }
                == 0,
            "ARGB frame rejected"
        );
        Ok(())
    }
}

// Hanbo uses unnumbered 64-byte interrupt reports. Keep one outstanding
// read per session, independent of the dock and Kraken run-loop modes.
struct HanboState {
    sender: Ref,
    failed: Cell<bool>,
    expected: Cell<Option<u8>>,
    reply: Cell<Option<[u8; 64]>>,
    buffer: UnsafeCell<[u8; 64]>,
}

unsafe extern "C" fn on_hanbo_input(
    context: *mut c_void,
    result: i32,
    sender: Ref,
    kind: u32,
    id: u32,
    data: *mut u8,
    len: isize,
) {
    // SAFETY: Hanbo owns the context through deregistration, and the
    // report is borrowed only during this callback after validating len.
    let state = unsafe { &*context.cast::<HanboState>() };
    if result != 0 || sender != state.sender {
        state.failed.set(true);
        return;
    }
    if kind != 0 || id != 0 || len != 64 || data.is_null() || state.failed.get() {
        return;
    }
    let report = unsafe { &*data.cast::<[u8; 64]>() };
    if state.expected.get() == Some(report[0]) && report[1] == 2 && state.reply.get().is_none() {
        state.reply.set(Some(*report));
    }
}

unsafe extern "C" fn on_hanbo_removal(context: *mut c_void, _: i32, _: Ref) {
    // SAFETY: the Rc remains live until after all callbacks are removed.
    unsafe { &*context.cast::<HanboState>() }.failed.set(true);
}

pub struct Hanbo {
    device: Device,
    mode: Owned,
    run_loop: Ref,
    state: Rc<HanboState>,
}

impl Hanbo {
    pub fn open() -> Result<Self> {
        let device = open_device(0x0f35, 0, None)?;
        ensure!(is_usb(&device.0)?, "Expected a USB Hanbo");
        let mode = cf_string(c"UnSynapsed.Hanbo.Reports")?;
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        ensure!(!run_loop.is_null(), "Missing IOHID worker run loop");
        let state = Rc::new(HanboState {
            sender: device.0.0,
            failed: Cell::new(false),
            expected: Cell::new(None),
            reply: Cell::new(None),
            buffer: UnsafeCell::new([0; 64]),
        });
        let context = Rc::as_ptr(&state).cast_mut().cast();
        // SAFETY: registration is the last step. The Rc keeps the callback
        // context and report buffer stable and the owner on this thread.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                state.sender,
                state.buffer.get().cast(),
                64,
                Some(on_hanbo_input),
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(state.sender, Some(on_hanbo_removal), context);
            IOHIDDeviceScheduleWithRunLoop(state.sender, run_loop, mode.0);
        }
        Ok(Self {
            device,
            mode,
            run_loop,
            state,
        })
    }

    pub fn frame(&mut self, command: u8, args: &[u8]) -> Result<()> {
        self.output(command, args, false)
    }
    fn output(&mut self, command: u8, args: &[u8], expect: bool) -> Result<()> {
        ensure!(args.len() <= 62, "Invalid cooler report");
        // An unfinished request invalidates this session. A late report
        // cannot be treated as a reply to a subsequent request.
        ensure!(
            !self.state.failed.get() && self.state.expected.get().is_none(),
            "Reopen the Hanbo before retrying"
        );
        let mut request = [0u8; 64];
        request[..2].copy_from_slice(&[command, 1]);
        request[2..2 + args.len()].copy_from_slice(args);
        self.state.expected.set(expect.then_some(command + 1));
        // SAFETY: synchronous output, ID 0. No ID prefix in the payload.
        ensure!(
            unsafe { IOHIDDeviceSetReport(self.device.0.0, 1, 0, request.as_ptr(), 64) } == 0,
            "IOHID Hanbo query failed"
        );
        Ok(())
    }
    pub fn request(&mut self, command: u8, args: &[u8]) -> Result<[u8; 64]> {
        self.output(command, args, true)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            ensure!(
                !self.state.failed.get(),
                "Hanbo disconnected or input failed"
            );
            if let Some(reply) = self.state.reply.take() {
                self.state.expected.set(None);
                return Ok(reply);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            ensure!(!remaining.is_zero(), "Hanbo read timed out");
            // SAFETY: the owned mode and callback state outlive this call.
            match unsafe { CFRunLoopRunInMode(self.mode.0, remaining.as_secs_f64(), 1) } {
                3 | 4 => (), // timeout or handled source
                _ => bail!("Hanbo input listener stopped"),
            }
        }
    }
}

impl Drop for Hanbo {
    fn drop(&mut self) {
        let handle = self.device.0.0;
        let context = Rc::as_ptr(&self.state).cast_mut().cast();
        // SAFETY: no concurrent dispatch. Deregister on the original worker
        // before the device closes and the callback storage is released.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                handle,
                self.state.buffer.get().cast(),
                64,
                None,
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(handle, None, context);
            IOHIDDeviceUnscheduleFromRunLoop(handle, self.run_loop, self.mode.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hanbo_only_accepts_the_pending_unnumbered_reply() {
        let token = 0u8;
        let sender = std::ptr::from_ref(&token).cast::<c_void>();
        let state = HanboState {
            sender,
            failed: Cell::new(false),
            expected: Cell::new(Some(0x13)),
            reply: Cell::new(None),
            buffer: UnsafeCell::new([0; 64]),
        };
        let context = std::ptr::from_ref(&state).cast_mut().cast();
        let mut report = [0u8; 64];
        report[..2].copy_from_slice(&[0x73, 2]);
        // SAFETY: synthetic callbacks use live storage throughout this test.
        unsafe {
            on_hanbo_input(context, 0, sender, 0, 0, report.as_mut_ptr(), 64);
            report[0] = 0x13;
            on_hanbo_input(context, 0, sender, 0, 1, report.as_mut_ptr(), 64);
            on_hanbo_input(context, 0, sender, 0, 0, report.as_mut_ptr(), 63);
            assert!(state.reply.get().is_none());
            on_hanbo_input(context, 0, sender, 0, 0, report.as_mut_ptr(), 64);
            assert_eq!(state.reply.take(), Some(report));
            on_hanbo_removal(context, 0, sender);
            on_hanbo_input(context, 0, sender, 0, 0, report.as_mut_ptr(), 64);
            assert!(state.failed.get() && state.reply.get().is_none());
        }
    }

    #[test]
    fn dock_callbacks_retain_only_parsed_pairing_events() {
        let token = 0u8;
        let sender = std::ptr::from_ref(&token).cast::<c_void>();
        let state = Rc::new(DockCallback {
            sender,
            failed: Cell::new(false),
            events: RefCell::new(Vec::new()),
            buffer: UnsafeCell::new([0; 64]),
        });
        let context = Rc::as_ptr(&state).cast_mut().cast();
        let mut report = [9u8, 0x37, 2, 1, 0, 232, 0, 0];
        // SAFETY: synthetic callbacks borrow live storage for the whole call.
        unsafe {
            for _ in 0..1500 {
                on_dock_input(context, 0, sender, 0, 1, report.as_mut_ptr(), 8);
            }
            on_dock_input(context, 0, sender, 0, 9, report.as_mut_ptr(), 8);
        }
        report.fill(0);
        assert!(!state.failed.get());
        let events = state.events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].as_ref().unwrap(),
            &crate::pairing::Event::Found(vec![crate::model::DONGLE])
        );
        unsafe { on_dock_removal(context, 0, sender) };
        assert!(state.failed.get());
    }

    #[test]
    fn callback_copies_the_packet_and_drops_late_replies_after_removal() {
        // Exercise the ABI adapters without opening a device or a run loop.
        let token = 0u8;
        let sender = std::ptr::from_ref(&token).cast::<c_void>();
        let state = Rc::new(CallbackState {
            inbox: Inbox::new(sender as usize, Framing::Legacy),
            buffer: UnsafeCell::new([5; 65]),
        });
        let context = Rc::as_ptr(&state).cast_mut().cast();
        let data = state.buffer.get().cast::<u8>();
        // SAFETY: the same state and buffer live for all synthetic calls.
        unsafe {
            on_input(context, 0, sender, 0, 5, data, 33);
            *data.add(1) = 77;
        }
        let mut copy = [0; 34];
        let n = state
            .inbox
            .receive(&mut copy, 0, |_| unreachable!())
            .unwrap();
        assert_eq!(n, 33);
        assert_eq!(&copy[..n], &[5; 33]);
        unsafe {
            on_removal(context, 0, sender);
            on_input(context, 0, sender, 0, 5, data, 33);
        }
        assert!(
            state
                .inbox
                .receive(&mut copy, 0, |_| unreachable!())
                .is_err()
        );
    }
}
