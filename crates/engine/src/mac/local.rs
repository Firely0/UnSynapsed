//! Initially passive HID input for opt-in local bindings. An interface may
//! contain several numbered collections. Subscribe just once per handle.
use super::*;
use anyhow::Context;
use std::collections::VecDeque;

const MAX_REPORT: usize = 256;
const QUEUE_LIMIT: usize = 64;
const ALLOWED: u16 = 1 | (1 << 2) | (1 << 4) | (1 << 5) | (1 << 11);
type UsbDescriptor = (Owned, i32, Vec<u8>);

struct State {
    sender: Ref,
    mask: u16,
    failed: Cell<bool>,
    buffer: UnsafeCell<[u8; MAX_REPORT]>,
    queue: RefCell<VecDeque<([u8; MAX_REPORT], usize)>>,
}

unsafe extern "C" fn on_report(
    context: *mut c_void,
    result: i32,
    sender: Ref,
    kind: u32,
    id: u32,
    data: *mut u8,
    len: isize,
) {
    // SAFETY: the worker owns the Rc until both callbacks are unregistered.
    let state = unsafe { &*context.cast::<State>() };
    if state.failed.get() || sender != state.sender || result != 0 {
        state.failed.set(true);
        return;
    }
    if kind != 0 || id >= u16::BITS || state.mask & (1 << id) == 0 {
        return;
    }
    if data.is_null() || !(1..=MAX_REPORT as isize).contains(&len) {
        state.failed.set(true);
        return;
    }
    // SAFETY: IOHID supplies the input bytes for the lifetime of this call.
    let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
    // The unnumbered wheel has no leading zero in IOHID.
    if id != 0 && u32::from(bytes[0]) != id {
        state.failed.set(true);
        return;
    }
    if let Ok(mut queue) = state.queue.try_borrow_mut()
        && queue.len() < QUEUE_LIMIT
    {
        let mut copy = [0; MAX_REPORT];
        copy[..bytes.len()].copy_from_slice(bytes);
        queue.push_back((copy, bytes.len()));
    } else {
        // Losing a release could leave a binding held.
        state.failed.set(true);
    }
}

unsafe extern "C" fn on_remove(context: *mut c_void, _: i32, _: Ref) {
    // SAFETY: same context and lifetime as on_report.
    unsafe { &*context.cast::<State>() }.failed.set(true);
}

pub struct LocalInput {
    // Close the device before freeing callback storage.
    device: Device,
    run_loop: Ref,
    mode: Owned,
    state: Rc<State>,
    exclusive: Option<macos::Exclusive>,
}

fn grants() -> macos::Grants {
    macos::Grants {
        listen: objc2_core_graphics::CGPreflightListenEventAccess(),
        post: objc2_core_graphics::CGPreflightPostEventAccess(),
    }
}

pub(super) fn descriptor(d: &Owned, key: &Owned) -> Result<Option<Vec<u8>>> {
    // SAFETY: copy the borrowed CFData before releasing its owner.
    unsafe {
        let raw = IOHIDDeviceGetProperty(d.0, key.0);
        if raw.is_null() || CFGetTypeID(raw) != CFDataGetTypeID() {
            return Ok(None);
        }
        let len = CFDataGetLength(raw);
        let ptr = CFDataGetBytePtr(raw);
        ensure!(
            (1..=4096).contains(&len) && !ptr.is_null(),
            "Invalid HID descriptor"
        );
        Ok(Some(std::slice::from_raw_parts(ptr, len as usize).to_vec()))
    }
}

impl LocalInput {
    /// Acquire only the requested interfaces of one physical gaming keypad.
    /// This path cannot be used for a typing keyboard or a paired device.
    pub(crate) fn seize_keypad(
        pid: u16,
        keys: bool,
        wheel: bool,
        packet_len: impl Fn(u16, usize, &[u8]) -> Option<usize>,
    ) -> Result<Vec<(usize, usize, Self)>> {
        const SEIZE: u32 = 1;
        ensure!(
            crate::catalog::onboard::keypad::supported(pid)
                && (keys || wheel)
                && !(wheel && crate::catalog::onboard::keypad::side(pid)),
            "Unsupported USB keypad"
        );
        let key = cf_string(c"ReportDescriptor")?;
        let mut location = None;
        let mut selected = Vec::new();
        let mut seen = [false; 3];
        for d in devices()? {
            if prop(&d, c"VendorID") != 0x1532
                || prop(&d, c"ProductID") != i32::from(pid)
                || !is_usb(&d)?
            {
                continue;
            }
            let n = usb_interface(&d);
            ensure!((0..=2).contains(&n), "Unexpected USB keypad interface");
            let Some(index) = crate::catalog::onboard::keypad::source(pid, n as usize) else {
                continue;
            };
            if !(if index == 2 { wheel } else { keys }) {
                continue;
            }
            let port = prop(&d, c"LocationID");
            ensure!(
                port != -1 && port != 0 && location.is_none_or(|v| v == port) && !seen[index],
                "Ambiguous USB keypad input"
            );
            let desc = descriptor(&d, &key)?.context("No keypad report descriptor")?;
            let len =
                packet_len(pid, index, &desc).context("Unrecognized keypad report descriptor")?;
            location = Some(port);
            seen[index] = true;
            selected.push((index, len, d));
        }
        ensure!(seen == [keys, keys, wheel], "Missing USB keypad input");
        selected
            .into_iter()
            .map(|(n, len, d)| {
                Ok((
                    n,
                    len,
                    Self::listen(d, pid, if n == 1 { 2 } else { 1 }, SEIZE)?,
                ))
            })
            .collect()
    }

    pub fn controller(pid: u16) -> Result<Self> {
        ensure!(
            crate::catalog::gamepad::calibration::spec(pid).is_some(),
            "Unknown controller"
        );
        let mut pad = None;
        for dev in devices()? {
            if prop(&dev, c"VendorID") == 0x1532
                && prop(&dev, c"ProductID") == i32::from(pid)
                && prop(&dev, c"PrimaryUsagePage") == 1
                && matches!(prop(&dev, c"PrimaryUsage"), 4 | 5)
                && is_usb(&dev)?
            {
                ensure!(pad.is_none(), "More than one controller");
                pad = Some(dev);
            }
        }
        Self::listen(pad.context("Missing controller")?, pid, 1, 0)
    }

    pub(crate) fn pod_identity(&self) -> Result<crate::catalog::ble::pod::InputId> {
        let serial = string_property(&self.device.0, c"SerialNumber")?
            .context("The Pod does not report a HID serial number")?;
        crate::catalog::ble::pod::InputId::serial(&serial)
    }

    fn open_pod(pid: u16, accepts: impl Fn(&[u8]) -> u16) -> Result<Vec<(Self, Vec<u8>)>> {
        let key = cf_string(c"ReportDescriptor")?;
        let mut sources = Vec::new();
        let mut seen = 0;
        for d in devices()? {
            if !matches!(prop(&d, c"VendorID"), 0x1532 | 0x068e)
                || prop(&d, c"ProductID") != i32::from(pid)
                || !matches!(
                    string_property(&d, c"Transport")?.as_deref(),
                    Some("Bluetooth" | "Bluetooth Low Energy")
                )
            {
                continue;
            }
            let Some(desc) = descriptor(&d, &key)? else {
                continue;
            };
            let mask = accepts(&desc);
            if mask == 0 {
                continue;
            }
            if !crate::catalog::units::accepts(pid, || {
                let serial = string_property(&d, c"SerialNumber").ok()??;
                crate::catalog::ble::pod::InputId::serial(&serial)
                    .ok()
                    .map(|id| id.unit())
            }) {
                continue;
            }
            // The Pod only has report 1 (private gestures) and consumer usages.
            // Never seize a Bluetooth interface or subscribe to keyboard reports.
            ensure!(
                mask & !((1 << 1) | (1 << 2)) == 0 && seen & mask == 0,
                "Ambiguous Bluetooth Pod input"
            );
            seen |= mask;
            sources.push((Self::listen(d, pid, mask, 0)?, desc));
        }
        ensure!(
            !sources.is_empty(),
            "Check the Control Pod connection and Input Monitoring"
        );
        Ok(sources)
    }

    fn usb_descriptors(pid: u16) -> Result<Vec<UsbDescriptor>> {
        let key = cf_string(c"ReportDescriptor")?;
        let mut descriptors = Vec::new();
        for d in devices()? {
            if prop(&d, c"VendorID") != 0x1532
                || prop(&d, c"ProductID") != i32::from(pid)
                || !is_usb(&d)?
            {
                continue;
            }
            let interface = usb_interface(&d);
            if !crate::catalog::onboard::reports::input_interface(pid, interface) {
                continue;
            }
            let Some(desc) = descriptor(&d, &key)? else {
                continue;
            };
            descriptors.push((d, interface, desc));
        }
        Ok(descriptors)
    }

    pub(crate) fn descriptors(pid: u16) -> Result<Vec<Vec<u8>>> {
        Ok(Self::usb_descriptors(pid)?
            .into_iter()
            .map(|(_, _, desc)| desc)
            .collect())
    }

    pub fn open(pid: u16, accepts: impl Fn(&[u8]) -> u16) -> Result<Vec<(Self, Vec<u8>)>> {
        if pid == crate::catalog::onboard::pod::PID {
            return Self::open_pod(pid, accepts);
        }
        let mut selected = Vec::new();
        let mut location = None;
        let mut interfaces = Vec::new();
        let mut seen = 0;
        for (d, interface, desc) in Self::usb_descriptors(pid)? {
            let mask = accepts(&desc);
            if mask == 0 {
                continue;
            }
            ensure!(
                mask & !ALLOWED == 0 && (mask == 1 || mask & 1 == 0),
                "Unexpected input reports"
            );
            let port = prop(&d, c"LocationID");
            ensure!(
                location.is_none_or(|previous| port != -1 && port != 0 && previous == port)
                    && !interfaces.contains(&interface)
                    && seen & mask == 0,
                "Ambiguous USB inputs for 1532:{pid:04X}"
            );
            location = Some(port);
            interfaces.push(interface);
            seen |= mask;
            selected.push((d, desc, mask));
        }
        ensure!(!selected.is_empty(), "No matching local input interface");
        selected
            .into_iter()
            .map(|(d, desc, mask)| Ok((Self::listen(d, pid, mask, 0)?, desc)))
            .collect()
    }

    pub(crate) fn seize_wheel(self, pid: u16) -> Result<Self> {
        const SEIZE: u32 = 1; // kIOHIDOptionsTypeSeizeDevice
        let d = &self.device.0;
        ensure!(
            self.state.mask == 1
                && !self.state.failed.get()
                && self.device.1 == 0
                && prop(d, c"VendorID") == 0x1532
                && prop(d, c"ProductID") == i32::from(pid)
                && prop(d, c"PrimaryUsagePage") == 1
                && prop(d, c"PrimaryUsage") == 2
                && usb_interface(d) == 2
                && is_usb(d)?,
            "No dedicated USB wheel interface on this keyboard."
        );
        // SAFETY: retain this exact object through the close/reopen. Never
        // re-enumerate by product ID or seize a different attached device.
        let same = Owned(unsafe { CFRetain(d.0) });
        drop(self);
        Self::listen(same, pid, 1, SEIZE)
    }

    fn listen(d: Owned, pid: u16, mask: u16, options: u32) -> Result<Self> {
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        ensure!(!run_loop.is_null(), "Missing IOHID worker run loop");
        // Each read pumps only this listener's sources on the worker.
        let name = std::ffi::CString::new(format!("UnSynapsed.Local.{pid}.{mask}"))?;
        let mode = cf_string(&name)?;
        let exclusive =
            (options == 1).then(|| macos::Exclusive::new(grants(), std::time::Instant::now()));
        let device = open_handle(d, options)?;
        let state = Rc::new(State {
            sender: device.0.0,
            mask,
            failed: Cell::new(false),
            buffer: UnsafeCell::new([0; MAX_REPORT]),
            queue: RefCell::new(VecDeque::with_capacity(QUEUE_LIMIT)),
        });
        let context = Rc::as_ptr(&state).cast_mut().cast();
        // SAFETY: no dispatch queue. The Rc keeps callback storage stable
        // and prevents this listener from moving between threads.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                state.sender,
                state.buffer.get().cast(),
                MAX_REPORT as isize,
                Some(on_report),
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(state.sender, Some(on_remove), context);
            IOHIDDeviceScheduleWithRunLoop(state.sender, run_loop, mode.0);
        }
        Ok(Self {
            device,
            run_loop,
            mode,
            state,
            exclusive,
        })
    }

    pub(crate) fn mouse_report(&self, data: &mut [u8; 16]) -> Result<usize> {
        ensure!(
            self.state.mask == 1 << 4
                && data[0] == 4
                && self.exclusive.is_none()
                && !self.state.failed.get(),
            "No compatible mouse key report"
        );
        // Service pending disconnects on this worker's private run loop.
        // An interrupt must never supply evidence for a direct check.
        self.pump(true)?;
        let mut len = 16isize;
        // SAFETY: the device and fixed-size buffer outlive this synchronous
        // input request. Only the descriptor-checked report 4 is requested.
        ensure!(
            unsafe { IOHIDDeviceGetReport(self.device.0.0, 0, 4, data.as_mut_ptr(), &mut len) }
                == 0,
            "Unexpected special-key report"
        );
        Ok(len.try_into()?)
    }

    pub fn read(&self, buf: &mut [u8; MAX_REPORT]) -> Result<usize> {
        if let Some(lease) = &self.exclusive {
            lease.check(std::time::Instant::now(), grants)?;
        }
        self.pump(false)?;
        let Some((bytes, len)) = self.state.queue.borrow_mut().pop_front() else {
            return Ok(0);
        };
        *buf = bytes;
        Ok(len)
    }

    fn pump(&self, discard_reports: bool) -> Result<()> {
        // Unrelated reports on the same interface must not starve the
        // requested collection. Bound work and never wait for new input.
        for _ in 0..QUEUE_LIMIT {
            if self.state.failed.get() || !discard_reports && !self.state.queue.borrow().is_empty()
            {
                break;
            }
            let result = unsafe { CFRunLoopRunInMode(self.mode.0, 0.0, 1) };
            if discard_reports {
                self.state.queue.borrow_mut().clear();
            }
            match result {
                3 => break,    // timed out
                4 => continue, // handled a source
                _ => bail!("Local input listener stopped"),
            }
        }
        ensure!(!self.state.failed.get(), "Lost USB input notifications");
        Ok(())
    }
}

impl Drop for LocalInput {
    fn drop(&mut self) {
        let context = Rc::as_ptr(&self.state).cast_mut().cast();
        let handle = self.device.0.0;
        // SAFETY: callbacks only run on this worker's private run loop.
        // Unregister and unschedule before releasing the device and buffer.
        unsafe {
            IOHIDDeviceRegisterInputReportCallback(
                handle,
                self.state.buffer.get().cast(),
                MAX_REPORT as isize,
                None,
                context,
            );
            IOHIDDeviceRegisterRemovalCallback(handle, None, context);
            IOHIDDeviceUnscheduleFromRunLoop(handle, self.run_loop, self.mode.0);
        }
    }
}

pub(super) fn string_property(d: &Owned, name: &std::ffi::CStr) -> Result<Option<String>> {
    let key = cf_string(name)?;
    let mut buf = [0i8; 128];
    // SAFETY: the property belongs to the retained HID object. Verify
    // its type and copy at most buf.len() bytes including the trailing NUL.
    unsafe {
        let prop = IOHIDDeviceGetProperty(d.0, key.0);
        if prop.is_null()
            || CFGetTypeID(prop) != CFStringGetTypeID()
            || CFStringGetCString(prop, buf.as_mut_ptr(), buf.len() as isize, 0x08000100) == 0
        {
            return Ok(None);
        }
        Ok(Some(
            std::ffi::CStr::from_ptr(buf.as_ptr()).to_str()?.to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listener(mask: u16) -> State {
        State {
            sender: null(),
            mask,
            failed: Cell::new(false),
            buffer: UnsafeCell::new([0; MAX_REPORT]),
            queue: RefCell::new(VecDeque::new()),
        }
    }

    fn input(state: &State, id: u32, bytes: &mut [u8]) {
        let ctx = std::ptr::from_ref(state).cast_mut().cast();
        // SAFETY: the state and packet live for this entire synthetic callback.
        unsafe {
            on_report(
                ctx,
                0,
                state.sender,
                0,
                id,
                bytes.as_mut_ptr(),
                bytes.len() as isize,
            );
        }
    }

    #[test]
    fn switchblade_subscription_delivers_report_four_only() {
        let mask = 1 << 4;
        assert_eq!(mask & !ALLOWED, 0);
        let state = listener(mask);
        for id in [1, 2, 4, 6] {
            let mut report = [0; 16];
            report[0] = id;
            report[1] = 0x50;
            input(&state, id.into(), &mut report);
        }
        assert!(!state.failed.get());
        let queue = state.queue.borrow();
        assert_eq!(queue.len(), 1);
        let (data, len) = &queue[0];
        assert_eq!(*len, 16);
        assert_eq!(data[..2], [4, 0x50]);
    }

    #[test]
    fn callbacks_filter_by_id_and_stop_on_removal() {
        let state = listener(1 << 11);
        for id in [0, 1, 2, 4, 16, u32::MAX] {
            input(&state, id, &mut [11, 0xfb, 0xff, 0xff]);
        }
        let mut report = [11, 0xfc, 0x50, 0];
        input(&state, 11, &mut report);
        report.fill(0);
        assert!(!state.failed.get());
        let ctx = std::ptr::from_ref(&state).cast_mut().cast();
        // SAFETY: the state is still live.
        unsafe { on_remove(ctx, 0, state.sender) };
        input(&state, 11, &mut [11, 0, 0, 0]);
        let queue = state.queue.borrow();
        assert!(state.failed.get());
        assert_eq!(queue.len(), 1);
        let (packet, n) = &queue[0];
        assert_eq!(&packet[..*n], &[11, 0xfc, 0x50, 0]);
    }

    #[test]
    fn unnumbered_wheel_has_no_prefix_and_overflow_is_fatal() {
        let state = listener(1);
        for _ in 0..QUEUE_LIMIT {
            input(&state, 0, &mut [3, 0, 0, 1]);
        }
        assert!(!state.failed.get());
        assert_eq!(state.queue.borrow()[0].0[0], 3);
        input(&state, 0, &mut [0; 4]);
        assert!(state.failed.get());
    }
}
