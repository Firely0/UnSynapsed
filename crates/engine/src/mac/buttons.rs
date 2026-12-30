//! Non-exclusive immediate state reads from the selected USB device.
//! Never register for text or events, and never request a new permission.
use super::{Device, Owned, Ref, devices, is_usb, null, open_handle, ports, prop};
use crate::{
    catalog::units::Unit,
    studio::trigger::{INPUT_REVIEW, STOPPED},
};
use anyhow::{Result, ensure};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(a: Ref) -> isize;
    fn CFArrayGetValueAtIndex(a: Ref, index: isize) -> Ref;
}
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDDeviceCopyMatchingElements(device: Ref, matching: Ref, options: u32) -> Ref;
    fn IOHIDElementGetType(element: Ref) -> u32;
    fn IOHIDElementGetUsagePage(element: Ref) -> u32;
    fn IOHIDElementGetUsage(element: Ref) -> u32;
    fn IOHIDElementIsRelative(element: Ref) -> u8;
    fn IOHIDElementGetLogicalMin(element: Ref) -> isize;
    fn IOHIDElementGetLogicalMax(element: Ref) -> isize;
    fn IOHIDDeviceGetValue(device: Ref, element: Ref, value: *mut Ref) -> i32;
    fn IOHIDValueGetIntegerValue(value: Ref) -> isize;
}

pub(crate) struct Controls {
    keys: Vec<(u8, Ref)>,
    _elements: Owned,
    device: Device,
    unit: Unit,
}
impl Controls {
    pub(crate) fn open(unit: Unit, keys: &[u8]) -> Result<Self> {
        ensure!(
            objc2_core_graphics::CGPreflightListenEventAccess(),
            "macOS denied device access. Run without sudo and check Input Monitoring in Settings → Devices."
        );
        let mouse = crate::studio::trigger::mouse_model(unit.pid).is_some();
        let mut candidates = Vec::new();
        for candidate in devices()?.into_iter().filter(|d| {
            prop(d, c"VendorID") == 0x1532
                && prop(d, c"ProductID") == i32::from(unit.pid)
                && prop(d, c"PrimaryUsagePage") == 1
                && if mouse {
                    prop(d, c"PrimaryUsage") == 2
                } else {
                    matches!(prop(d, c"PrimaryUsage"), 6 | 7)
                }
                && is_usb(d).unwrap_or(false)
                && ports::hid_parent(d) == Some(unit)
        }) {
            // Some devices have a second keyboard collection for system
            // controls. Do not merge collections or fall back to CGEvent.
            let mut controls = Vec::new();
            // SAFETY: the retained array owns its borrowed elements. It
            // outlives all reads on this same worker thread.
            let elements = unsafe {
                let raw = IOHIDDeviceCopyMatchingElements(candidate.0, null(), 0);
                ensure!(!raw.is_null(), INPUT_REVIEW);
                let elements = Owned(raw);
                let count = CFArrayGetCount(raw);
                ensure!((1..=4096).contains(&count), INPUT_REVIEW);
                for i in 0..count {
                    let e = CFArrayGetValueAtIndex(raw, i);
                    ensure!(!e.is_null(), INPUT_REVIEW);
                    // Input button or scan code. Exclude relative controls,
                    // arrays, vendor reports, feature and output elements.
                    if matches!(IOHIDElementGetType(e), 2 | 4)
                        && IOHIDElementGetUsagePage(e) == if mouse { 9 } else { 7 }
                        && IOHIDElementIsRelative(e) == 0
                        && IOHIDElementGetLogicalMin(e) == 0
                        && IOHIDElementGetLogicalMax(e) == 1
                        && let Ok(key) = u8::try_from(IOHIDElementGetUsage(e))
                        && keys.contains(&key)
                    {
                        controls.push((key, e));
                    }
                }
                elements
            };
            if keys
                .iter()
                .all(|key| controls.iter().any(|(k, _)| k == key))
            {
                candidates.push((candidate, elements, controls));
            }
        }
        ensure!(candidates.len() == 1, INPUT_REVIEW);
        let (candidate, elements, keys) = candidates.pop().unwrap();
        let device = open_handle(candidate, 0)?;
        Ok(Self {
            keys,
            _elements: elements,
            device,
            unit,
        })
    }

    pub(crate) fn down(&mut self, keys: &[u8], state: &mut [bool; 256]) -> Result<()> {
        ensure!(
            ports::hid_parent(&self.device.0) == Some(self.unit)
                && objc2_core_graphics::CGPreflightListenEventAccess(),
            STOPPED
        );
        for &(key, e) in &self.keys {
            ensure!(keys.contains(&key), STOPPED);
            // SAFETY: read only a selected input bit from the retained
            // device. Consume the borrowed value before the next read.
            let pressed = unsafe {
                let mut value = null();
                ensure!(
                    IOHIDDeviceGetValue(self.device.0.0, e, &mut value) == 0 && !value.is_null(),
                    STOPPED
                );
                IOHIDValueGetIntegerValue(value)
            };
            ensure!(matches!(pressed, 0 | 1), STOPPED);
            state[usize::from(key)] |= pressed == 1;
        }
        Ok(())
    }
}
