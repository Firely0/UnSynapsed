//! Linux UVC controls via the V4L2 UAPI. These ioctls never allocate buffers
//! for video frames or start capture.
use super::{Dial, Driver, Property, Unit, extension::Extension, known};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub(super) struct Device {
    node: PathBuf,
    sysfs: PathBuf,
    pid: u16,
}

fn usb_id(node: &Path) -> Option<u16> {
    // The UVC metadata node can share the camera's VID and PID. Use only
    // the primary video node of a USB interface.
    let interface = node.join("device").canonicalize().ok()?;
    let usb = interface.parent()?;
    if fs::read_to_string(node.join("index")).ok()?.trim() != "0"
        || fs::read_to_string(usb.join("idVendor")).ok()?.trim() != "1532"
    {
        return None;
    }
    let id = fs::read_to_string(usb.join("idProduct")).ok()?;
    let pid = u16::from_str_radix(id.trim(), 16).ok()?;
    (known(pid) && crate::catalog::units::usb_parent(pid, usb)).then_some(pid)
}

pub(super) fn devices() -> Result<Vec<(u16, Device)>> {
    let mut devices = Vec::new();
    for entry in fs::read_dir("/sys/class/video4linux")? {
        let entry = entry?;
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|s| s.strip_prefix("video"))
            .and_then(|s| s.parse::<u32>().ok())
            .is_none()
        {
            continue;
        }
        let sysfs = entry.path().canonicalize()?;
        if let Some(pid) = usb_id(&sysfs) {
            devices.push((
                pid,
                Device {
                    node: Path::new("/dev").join(name),
                    sysfs,
                    pid,
                },
            ));
        }
    }
    Ok(devices)
}

// The unit ID depends on the USB descriptor graph. Never assume a fixed
// number or use a property belonging to a second extension unit.
fn extension(descriptors: &[u8], interface: u8, xu: Extension) -> Option<u8> {
    let (set, get) = xu.selectors();
    let required = (1u8 << (set - 1)) | (1u8 << (get - 1));
    let mut in_vc = false;
    let mut found = None;
    let mut data = descriptors;
    while data.len() >= 2 {
        let n = usize::from(data[0]);
        if n < 2 || n > data.len() {
            return None;
        }
        let (d, tail) = data.split_at(n);
        data = tail;
        if d[1] == 4 {
            in_vc = n >= 9 && d[2] == interface && d[3] == 0 && d[5..7] == [14, 1];
        }
        if in_vc && n >= 25 && d[1..3] == [0x24, 6] && d[4..20] == xu.bytes() {
            let size = 22 + usize::from(d[21]);
            let bytes = usize::from(*d.get(size)?);
            if found.is_some()
                || d[3] == 0
                || d[20] < set.max(get)
                || bytes == 0
                || size + bytes + 2 > n
                || d[size + 1] & required != required
            {
                return None;
            }
            found = Some(d[3]);
        }
    }
    if data.is_empty() { found } else { None }
}
fn extension_id(device: &Device, xu: Extension) -> Option<u8> {
    let interface = device.sysfs.join("device").canonicalize().ok()?;
    let index = fs::read_to_string(interface.join("bInterfaceNumber")).ok()?;
    let records = fs::read(interface.parent()?.join("descriptors")).ok()?;
    extension(&records, u8::from_str_radix(index.trim(), 16).ok()?, xu)
}
#[repr(C)]
struct XuQuery {
    unit: u8,
    selector: u8,
    request: u8,
    length: u16,
    data: *mut u8,
}
impl Camera {
    fn xu_query(&self, selector: u8, request: u8, buf: &mut [u8]) -> Result<()> {
        const QUERY: libc::Ioctl = libc::_IOWR::<XuQuery>(b'u' as u32, 0x21);
        let unit = self
            .1
            .context("Camera does not expose the expected extension")?;
        let mut q = XuQuery {
            unit,
            selector,
            request,
            length: buf.len().try_into()?,
            data: buf.as_mut_ptr(),
        };
        // SAFETY: XuQuery has the UVCIOC_CTRL_QUERY layout and points to a
        // mutable, non-overlapping buffer valid until the ioctl returns.
        if unsafe { libc::ioctl(self.0.as_raw_fd(), QUERY, &mut q) } != 0 {
            return Err(io::Error::last_os_error()).context("Camera extension request failed");
        }
        ensure!(
            q.unit == unit
                && q.selector == selector
                && q.request == request
                && usize::from(q.length) == buf.len(),
            "Invalid camera extension reply"
        );
        Ok(())
    }
}

struct Camera(File, Option<u8>, Extension);

pub(super) fn open(pid: u16, device: Device) -> Result<impl Driver> {
    ensure!(pid == device.pid, "Camera changed during discovery");
    let xu = Extension::for_pid(pid)?;
    Ok(Camera(
        verified_file(&device)?,
        extension_id(&device, xu),
        xu,
    ))
}

pub(super) fn firmware(device: Device, xu: Extension, query: [u8; 8]) -> Result<[u8; 8]> {
    ensure!(
        Extension::for_pid(device.pid)? == xu,
        "Camera changed during discovery"
    );
    open(device.pid, device)?.exchange(query)
}

pub(super) fn verified_file(device: &Device) -> Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&device.node)?;
    let metadata = file.metadata()?;
    let dev = metadata.rdev();
    let path = PathBuf::from(format!(
        "/sys/dev/char/{}:{}",
        libc::major(dev),
        libc::minor(dev)
    ));
    ensure!(
        metadata.file_type().is_char_device()
            && path.canonicalize()? == device.sysfs
            && usb_id(&device.sysfs) == Some(device.pid),
        "Camera changed during discovery"
    );
    Ok(file)
}

// linux/v4l2-controls.h and linux/videodev2.h
fn control_id(property: Property) -> u32 {
    match property {
        Property::Brightness => 0x0098_0900,
        Property::Contrast => 0x0098_0901,
        Property::Saturation => 0x0098_0902,
        Property::Balance => 0x0098_091a,
        Property::Sharpness => 0x0098_091b,
        Property::Gain => 0x0098_0913,
        Property::Flicker => 0x0098_0918,
        Property::Isp(super::Feature::Mirror) => 0x0098_0914,
        Property::LowLight => 0x009a_0903,
        Property::Exposure => 0x009a_0902,
        Property::Pan => 0x009a_0908,
        Property::Tilt => 0x009a_0909,
        Property::Focus => 0x009a_090a,
        Property::Zoom => 0x009a_090d,
        Property::Picture | Property::View | Property::Isp(_) => {
            unreachable!("not a standard V4L2 selector")
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct Query {
    id: u32,
    kind: u32,
    name: [u8; 32],
    min: i32,
    max: i32,
    step: i32,
    default_value: i32,
    flags: u32,
    reserved: [u32; 2],
}

impl Query {
    fn validate(&self, id: u32, kind: u32, automatic: bool) -> Result<()> {
        let hints = 0x0008 | 0x0020 | 0x1000;
        // The companion value can be inactive while the automatic switch
        // is on. It is never changed before manual mode is confirmed.
        let allowed = if automatic { hints | 0x0010 } else { hints };
        ensure!(
            self.id == id && self.kind == kind && self.flags & !allowed == 0,
            "Camera field unavailable or not writable"
        );
        Ok(())
    }
    fn manual_default(&self, p: Property, before: Dial) -> Option<i32> {
        let range = self.range(p, before.auto).ok()?;
        (before.auto != Some(true) && range.same_range(before) && range.accepts(self.default_value))
            .then_some(self.default_value)
    }
    fn range(&self, p: Property, auto: Option<bool>) -> Result<Dial> {
        let (kind, unit) = match p {
            Property::Flicker => (3, Unit::Native),
            Property::Isp(super::Feature::Mirror) | Property::LowLight => (2, Unit::Native),
            Property::Pan | Property::Tilt => (1, Unit::ArcSeconds),
            Property::Exposure => (1, Unit::Ticks),
            _ => (1, Unit::Native),
        };
        self.validate(control_id(p), kind, auto == Some(true))?;
        let range = Dial {
            min: self.min,
            max: self.max,
            step: self.step,
            value: self.min,
            auto,
            unit,
        };
        ensure!(range.valid(p), "Unexpected camera range");
        Ok(range)
    }
}

#[repr(C)]
struct Setting {
    id: u32,
    value: i32,
}

const VIDIOC_QUERYCTRL: libc::Ioctl = libc::_IOWR::<Query>(b'V' as u32, 36);
const VIDIOC_G_CTRL: libc::Ioctl = libc::_IOWR::<Setting>(b'V' as u32, 27);
const VIDIOC_S_CTRL: libc::Ioctl = libc::_IOWR::<Setting>(b'V' as u32, 28);

impl Camera {
    fn query(&self, id: u32) -> Result<Query> {
        let mut query = Query {
            id,
            ..Default::default()
        };
        // SAFETY: initialized v4l2_queryctrl with the corresponding ioctl size.
        if unsafe { libc::ioctl(self.0.as_raw_fd(), VIDIOC_QUERYCTRL, &mut query) } < 0 {
            return Err(io::Error::last_os_error()).context("Camera range unavailable");
        }
        Ok(query)
    }
    fn get(&self, id: u32) -> Result<i32> {
        let mut data = Setting { id, value: 0 };
        // SAFETY: synchronous request with a writable v4l2_control.
        if unsafe { libc::ioctl(self.0.as_raw_fd(), VIDIOC_G_CTRL, &mut data) } < 0 {
            return Err(io::Error::last_os_error()).context("Camera value unavailable");
        }
        ensure!(data.id == id, "Mismatched camera field");
        Ok(data.value)
    }
    fn set(&self, id: u32, value: i32) -> Result<()> {
        let mut data = Setting { id, value };
        // SAFETY: the mutable v4l2_control lives until the ioctl returns.
        if unsafe { libc::ioctl(self.0.as_raw_fd(), VIDIOC_S_CTRL, &mut data) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            data.id == id && data.value == value,
            "Camera adjusted the requested value"
        );
        Ok(())
    }
    fn automatic(&self, p: Property) -> Result<Option<Switch>> {
        let id = match p {
            Property::Balance => 0x0098_090c,
            Property::Exposure => 0x009a_0901,
            Property::Focus => 0x009a_090c,
            _ => return Ok(None),
        };
        let q = self.query(id)?;
        let value = self.get(id)?;
        let (manual, auto) = if p == Property::Exposure {
            q.validate(id, 3, false)?;
            // Exposure menu controls can skip enum values. Confirm that
            // manual and the selected automatic mode both exist.
            let supported = |index: u32| {
                let mut item = [0u32; 11]; // packed v4l2_querymenu, 44 bytes
                item[0] = id;
                item[1] = index;
                const MENU: libc::Ioctl = libc::_IOWR::<[u32; 11]>(b'V' as u32, 37);
                // SAFETY: exact packed size, aligned storage, no borrowed fields.
                let result = unsafe { libc::ioctl(self.0.as_raw_fd(), MENU, &mut item) };
                result == 0 && item[0] == id && item[1] == index
            };
            ensure!(supported(1), "Manual exposure unavailable");
            let automatic = [value, 3, 0]
                .into_iter()
                .find(|n| matches!(n, 0 | 3) && supported(*n as u32))
                .context("No automatic exposure mode")?;
            (1, automatic)
        } else {
            q.validate(id, 2, false)?;
            ensure!(
                q.min == 0 && q.max == 1 && q.step == 1,
                "Invalid automatic mode range"
            );
            (0, 1)
        };
        ensure!(
            value == manual || value == auto,
            "Unsupported automatic camera mode"
        );
        Ok(Some(Switch {
            id,
            value,
            manual,
            auto,
        }))
    }
}
struct Switch {
    id: u32,
    value: i32,
    manual: i32,
    auto: i32,
}
impl Switch {
    // V4L2 exposes the automatic switch and manual value as separate
    // controls. Confirm the switch before using a newly active field.
    fn apply(
        &self,
        automatic: bool,
        mut read: impl FnMut() -> Result<i32>,
        mut select: impl FnMut(i32) -> Result<()>,
        write_manual: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        // A successful mode write can be followed by a lost read.
        // Retry only the read, never the SET or a conflicting value.
        let mut current = || read().or_else(|_| read());
        let next = if automatic { self.auto } else { self.manual };
        let switched = next != self.value;
        if switched {
            select(next)?;
            ensure!(current()? == next, "The camera did not switch mode");
        }
        if automatic {
            return Ok(());
        }
        if let Err(error) = write_manual() {
            if switched && current()? == self.manual {
                select(self.value).context("Could not restore the original mode")?;
                ensure!(
                    current()? == self.value,
                    "Could not restore the original mode"
                );
            }
            return Err(error);
        }
        Ok(())
    }
}

impl Camera {
    fn exchange_xu(&self, mut packet: [u8; 8]) -> Result<[u8; 8]> {
        let xu = self.2;
        let (set, get) = xu.selectors();
        for (selector, access) in [(set, 2), (get, 1)] {
            let mut len = [0; 2];
            let mut info = [0];
            self.xu_query(selector, 0x85, &mut len)?;
            self.xu_query(selector, 0x86, &mut info)?;
            ensure!(
                u16::from_le_bytes(len) == 8 && info[0] & access == access,
                "Unexpected camera extension type"
            );
        }
        self.xu_query(set, 1, &mut packet)?;
        std::thread::sleep(std::time::Duration::from_millis(10));
        let mut reply = [0xff; 8];
        self.xu_query(get, 0x81, &mut reply)?;
        Ok(reply)
    }
}

impl Driver for Camera {
    fn exchange(&self, packet: [u8; 8]) -> Result<[u8; 8]> {
        self.exchange_xu(packet)
    }

    fn manual_default(&self, p: Property, before: Dial) -> Option<i32> {
        self.query(control_id(p)).ok()?.manual_default(p, before)
    }
    fn read(&self, p: Property) -> Result<Dial> {
        let id = control_id(p);
        let mode = self.automatic(p)?;
        let mut dial = self.query(id)?.range(p, mode.map(|s| s.auto == s.value))?;
        dial.value = self.get(id)?;
        ensure!(dial.valid(p), "Invalid camera value");
        Ok(dial)
    }
    fn write(&self, p: Property, v: Dial) -> Result<()> {
        let mode = self.automatic(p)?;
        let id = control_id(p);
        let change = || -> Result<()> {
            let range = self.query(id)?.range(p, v.auto)?;
            ensure!(
                v.same_range(range),
                "Camera limits changed after switching modes"
            );
            self.set(id, v.value)
        };
        match (mode, v.auto) {
            (Some(mode), Some(auto)) => {
                mode.apply(auto, || self.get(mode.id), |n| self.set(mode.id, n), change)
            }
            (None, None) => change(),
            _ => anyhow::bail!("Camera mode changed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4l2_mode_checks_retry_only_a_lost_read_and_respect_external_changes() {
        let run = |replies: &[Option<i32>], accept: bool| {
            let mode = Switch {
                id: 0x009a_0901,
                value: 3,
                manual: 1,
                auto: 3,
            };
            let mut writes = Vec::new();
            let mut attempts = 0;
            let mut reads = replies.iter();
            let result = mode.apply(
                false,
                || {
                    reads
                        .next()
                        .expect("unexpected mode read")
                        .context("No mode reply")
                },
                |value| {
                    writes.push(value);
                    Ok(())
                },
                || {
                    attempts += 1;
                    ensure!(accept, "Rejected");
                    Ok(())
                },
            );
            (result.is_ok(), writes, attempts)
        };
        assert_eq!(run(&[None, Some(1)], true), (true, vec![1], 1));
        assert_eq!(run(&[None, None, Some(1)], true), (false, vec![1], 0));
        assert_eq!(run(&[Some(0), Some(1)], true), (false, vec![1], 0));
        assert_eq!(
            run(&[Some(1), Some(1), Some(3)], false),
            (false, vec![1, 3], 1)
        );
        assert_eq!(run(&[Some(1), Some(0)], false), (false, vec![1], 1));
    }

    #[test]
    fn camera_defaults_use_the_live_v4l2_step_and_property_id() {
        let p = Property::Focus;
        let mut q = Query {
            id: control_id(p),
            kind: 1,
            min: 0,
            max: 400,
            step: 5,
            default_value: 135,
            ..Default::default()
        };
        let before = q.range(p, Some(false)).unwrap();
        assert_eq!(q.manual_default(p, before), Some(135));
        assert_eq!(
            q.manual_default(
                p,
                Dial {
                    auto: Some(true),
                    ..before
                }
            ),
            None
        );
        assert_eq!(q.manual_default(Property::Exposure, before), None);
        q.default_value = 137;
        assert_eq!(q.manual_default(p, before), None);
        q.default_value = 135;
        q.max = 500;
        assert_eq!(q.manual_default(p, before), None);
        q.max = 400;
        q.flags = 1;
        assert_eq!(q.manual_default(p, before), None);
    }

    #[test]
    fn v4l2_only_accepts_the_requested_manual_image_range() {
        assert_eq!(size_of::<Query>(), 68);
        assert_eq!(size_of::<Setting>(), 8);
        let id = control_id(Property::Saturation);
        let mut query = Query {
            id,
            kind: 1,
            max: 255,
            step: 1,
            ..Default::default()
        };
        query.range(Property::Saturation, None).unwrap();
        assert!(query.range(Property::Contrast, None).is_err());
        for flag in [1, 2, 4, 16, 64, 128, 256, 512, 1024] {
            query.flags = flag;
            assert!(query.range(Property::Saturation, None).is_err());
        }
        query.flags = 32;
        query.range(Property::Saturation, None).unwrap();
        query.min = -128;
        assert!(query.range(Property::Saturation, None).is_err());
        query.min = 0;
        query.step = 2;
        assert!(query.range(Property::Saturation, None).is_err());
    }
}

#[test]
fn extension_requires_one_matching_control_interface_and_both_selectors() {
    let mut d = vec![9, 4, 2, 0, 1, 14, 1, 0, 0, 26, 0x24, 6, 11];
    let xu = Extension::Image;
    d.extend_from_slice(&xu.bytes());
    d.extend_from_slice(&[2, 1, 4, 1, 3, 0]);
    assert_eq!(extension(&d, 2, xu), Some(11));
    assert_eq!(extension(&d, 3, xu), None);
    assert_eq!(extension(&d[..d.len() - 1], 2, xu), None);
    let mut dupe = d.clone();
    dupe.extend_from_slice(&d[9..]);
    assert_eq!(extension(&dupe, 2, xu), None);
    d[33] = 1;
    assert_eq!(extension(&d, 2, xu), None);
    d[33] = 3;
    d[13] ^= 1;
    assert_eq!(extension(&d, 2, xu), None);
}

#[test]
fn v2_pro_uses_only_its_own_single_selector_extension() {
    let xu = Extension::V2Pro;
    let mut d = vec![9, 4, 2, 0, 1, 14, 1, 0, 0, 26, 0x24, 6, 9];
    d.extend_from_slice(b"RAZER_USBCAM_EXT");
    d.extend_from_slice(&[1, 1, 4, 1, 1, 0]);
    assert_eq!(extension(&d, 2, xu), Some(9));
    assert_eq!(extension(&d, 2, Extension::Image), None);
    assert_eq!(extension(&d, 2, Extension::V2X), None);
    d[33] = 2;
    assert_eq!(extension(&d, 2, xu), None);
}

#[test]
fn v2x_version_requires_its_own_extension_and_selector_five() {
    let xu = Extension::V2X;
    let mut d = vec![9, 4, 2, 0, 1, 14, 1, 0, 0, 26, 0x24, 6, 9];
    d.extend_from_slice(&xu.bytes());
    d.extend_from_slice(&[5, 1, 4, 1, 0x10, 0]);
    assert_eq!(extension(&d, 2, xu), Some(9));
    assert_eq!(extension(&d, 2, Extension::Image), None);
    d[33] = 3;
    assert_eq!(extension(&d, 2, xu), None);
    d[33] = 0x10;
    d[29] = 4;
    assert_eq!(extension(&d, 2, xu), None);
    d[29] = 5;
    d[13..29].copy_from_slice(&Extension::Image.bytes());
    assert_eq!(extension(&d, 2, xu), None);
}
