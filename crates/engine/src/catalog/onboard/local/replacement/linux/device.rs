//! Isolate the selected Razer USB connection and verify the evdev file
//! against sysfs before any exclusive access. Never grab a whole seat.
pub mod physical;
use super::{ABS, KEY, MEDIA_DOWN, MEDIA_UP, MSC, REL, Virtual, WHEEL, WHEEL_HI};
use crate::catalog::{onboard::keypad, units};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io,
    os::{
        fd::{AsRawFd, RawFd},
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const E: u32 = b'E' as u32;
const U: u32 = b'U' as u32;
const STATE: libc::Ioctl = libc::_IOR::<Bits>(E, 0x18);
const DEVICE: libc::Ioctl = libc::_IOR::<libc::input_id>(E, 0x02);
const GRAB: libc::Ioctl = libc::_IOW::<i32>(E, 0x90);
const ABS_VOLUME: u16 = 32;
const ABS_MISC: u16 = 40;
const HWHEEL: u16 = 6;
const HWHEEL_HI: u16 = 12;
const MIDDLE: u16 = 0x112;
type Bits = [u8; libc::KEY_CNT / 8];

fn check(status: i32) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn bitmap(fd: RawFd, request: libc::Ioctl) -> Result<Vec<u16>> {
    let mut bits: Bits = [0; size_of::<Bits>()];
    // SAFETY: all callers use EVIOCGKEY or EVIOCGBIT with sizeof(Bits).
    check(unsafe { libc::ioctl(fd, request, bits.as_mut_ptr()) })?;
    Ok((0..bits.len() * 8)
        .filter(|i| bits[i / 8] & (1 << (i % 8)) != 0)
        .map(|i| i as u16)
        .collect())
}
fn capabilities(fd: RawFd, ty: u16) -> Result<Vec<u16>> {
    bitmap(fd, libc::_IOR::<Bits>(E, 0x20 + u32::from(ty)))
}

struct Caps {
    interface: Option<u16>,
    tilt_buttons: bool,
    key: Vec<u16>,
    rel: Vec<u16>,
    abs: Vec<u16>,
    msc: Vec<u16>,
}
impl Caps {
    fn read(fd: RawFd) -> Result<Self> {
        Ok(Self {
            interface: None,
            tilt_buttons: false,
            key: capabilities(fd, KEY)?,
            rel: capabilities(fd, REL)?,
            abs: capabilities(fd, ABS)?,
            msc: capabilities(fd, MSC)?,
        })
    }
    fn usable(&self, media: bool) -> Result<bool> {
        let volume = self.key.contains(&MEDIA_UP) && self.key.contains(&MEDIA_DOWN);
        let wheel = self.rel.contains(&WHEEL) || self.rel.contains(&WHEEL_HI);
        if !(if media {
            volume
        } else {
            wheel || volume && self.abs.contains(&ABS_VOLUME)
        }) {
            return Ok(false);
        }
        // Reject typing, gamepad and mixed pointer/consumer nodes. A dedicated
        // USB mouse interface can have motion and buttons alongside the dial.
        ensure!(!self.key.iter().any(|&k| matches!(k, 2..=13 | 16..=27 | 29..=54 | 56..=58 | 97 | 100 | 125 | 126 | 0x130..=0x13f)),
            "Linux combined the wheel with typing or gamepad input. Cannot isolate it safely.");
        ensure!(
            !media || !wheel && !self.rel.iter().any(|&v| matches!(v, 0 | 1)),
            "Volume and a pointer share one Linux input. Cannot isolate the wheel."
        );
        ensure!(
            self.abs.iter().all(|&a| a == ABS_VOLUME),
            "The wheel shares an input with other axes."
        );
        Ok(true)
    }
    fn mirror(&self, source: RawFd, name: &[u8]) -> Result<Virtual> {
        Virtual::create(name, |fd| {
            for (ty, list, nr) in [
                (KEY, &self.key, 101),
                (REL, &self.rel, 102),
                (ABS, &self.abs, 103),
                (MSC, &self.msc, 104),
            ] {
                if list.is_empty() {
                    continue;
                }
                // SAFETY: UI_SET_EVBIT and UI_SET_*BIT take integer arguments
                // for the new virtual device. No writes to the physical fd.
                unsafe {
                    check(libc::ioctl(fd, libc::_IOW::<i32>(U, 100), i32::from(ty)))?;
                    for &code in list {
                        check(libc::ioctl(fd, libc::_IOW::<i32>(U, nr), i32::from(code)))?;
                        if ty == ABS {
                            let mut setup: libc::uinput_abs_setup = std::mem::zeroed();
                            setup.code = code;
                            check(libc::ioctl(
                                source,
                                libc::_IOR::<libc::input_absinfo>(E, 0x40 + u32::from(code)),
                                &raw mut setup.absinfo,
                            ))?;
                            check(libc::ioctl(
                                fd,
                                libc::_IOW::<libc::uinput_abs_setup>(U, 4),
                                &setup,
                            ))?;
                        }
                    }
                }
            }
            Ok(())
        })
    }
}

fn open_input(
    expected_id: (u16, u16, u16),
    name: &std::ffi::OsStr,
    expected: &Path,
) -> Result<(File, Caps)> {
    let path = Path::new("/dev/input").join(name);
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&path)
        .with_context(|| format!("Cannot read the input interface at {}", path.display()))?;
    let meta = file.metadata()?;
    let node = format!(
        "/sys/dev/char/{}:{}",
        libc::major(meta.rdev()),
        libc::minor(meta.rdev())
    );
    ensure!(
        meta.file_type().is_char_device()
            && Path::new(&node).canonicalize()? == expected.canonicalize()?,
        "Input device changed"
    );
    let fd = file.as_raw_fd();
    // SAFETY: EVIOCGID fills one input_id on this open file.
    let id = unsafe {
        let mut id: libc::input_id = std::mem::zeroed();
        check(libc::ioctl(fd, DEVICE, &mut id))?;
        id
    };
    ensure!(
        (id.bustype, id.vendor, id.product) == expected_id,
        "Unexpected input device"
    );
    let caps = Caps::read(fd)?;
    Ok((file, caps))
}

fn numbered(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn inputs(pid: u16, parent: &Path, pad: Option<usize>) -> Result<Vec<(File, Caps)>> {
    let mut found = Vec::new();
    for input in fs::read_dir(parent.join("input")).context("No Linux input node")? {
        let input = input?;
        if !numbered(&input.file_name().to_string_lossy(), "input") {
            continue;
        }
        // A sibling consumer collection may not even grant evdev access.
        // Use sysfs only to exclude nodes. Always verify the opened fd below.
        if let Some(source) = pad
            && let Ok(keys) = fs::read_to_string(input.path().join("capabilities/key"))
            && !pad_candidate(pid, source, |code| advertised(&keys, code))
        {
            continue;
        }
        for entry in fs::read_dir(input.path())? {
            let entry = entry?;
            if !numbered(&entry.file_name().to_string_lossy(), "event") {
                continue;
            }
            let (file, caps) = open_input((3, 0x1532, pid), &entry.file_name(), &entry.path())?;
            found.push((file, caps));
        }
    }
    Ok(found)
}

pub(super) struct Grab {
    pub(super) file: File,
    pub(super) mirror: Virtual,
    pub(super) high_res: bool,
}

impl Grab {
    pub(super) fn open(pid: u16, hidraw: &Path, media: bool) -> Result<Self> {
        let name = hidraw
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid hidraw path")?;
        ensure!(
            hidraw.parent() == Some(Path::new("/dev")) && numbered(name, "hidraw"),
            "Unexpected hidraw path"
        );
        let parent = Path::new("/sys/class/hidraw")
            .join(name)
            .join("device")
            .canonicalize()?;
        let mut candidate = None;
        for (file, caps) in inputs(pid, &parent, None)? {
            let fd = file.as_raw_fd();
            if !caps.usable(media)? {
                continue;
            }
            ensure!(
                candidate.is_none(),
                "Multiple Linux inputs match the same wheel"
            );
            ensure!(
                capabilities(fd, 0)?
                    .iter()
                    .all(|&t| matches!(t, 0 | KEY | REL | ABS | MSC | 20)),
                "Wheel shares an unsupported Linux interface"
            );
            candidate = Some((file, caps));
        }
        let (file, caps) = candidate.context("Linux did not expose an isolated volume wheel")?;
        let fd = file.as_raw_fd();
        let mirror = caps.mirror(fd, b"UnSynapsed wheel passthrough")?;
        exclusive(&file)?;
        Ok(Self {
            file,
            mirror,
            high_res: caps.rel.contains(&WHEEL_HI),
        })
    }
}

fn exclusive(file: &File) -> Result<()> {
    let fd = file.as_raw_fd();
    ensure!(
        bitmap(fd, STATE)?.is_empty(),
        "Release all controls before testing."
    );
    // SAFETY: EVIOCGRAB takes a scalar. Closing this exact file also
    // releases the grab on errors, a disconnect, or process exit.
    check(unsafe { libc::ioctl(fd, GRAB, 1) }).context("This input is already in use")?;
    // evdev starts queueing as soon as the file is opened. A completed
    // frame that predates EVIOCGRAB already reached the desktop. Never
    // forward it again through the virtual device.
    let mut pending = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one live pollfd inspected without waiting.
    let ready = unsafe { libc::poll(&mut pending, 1, 0) };
    check(ready)?;
    ensure!(
        ready == 0 && bitmap(fd, STATE)?.is_empty(),
        "The device was active during setup. Release the controls and try again."
    );

    Ok(())
}

impl Drop for Grab {
    fn drop(&mut self) {
        // SAFETY: the owning fd and virtual output still exist.
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), GRAB, 0);
        }
    }
}

fn usb_number(path: &Path, name: &str) -> Option<u16> {
    u16::from_str_radix(fs::read_to_string(path.join(name)).ok()?.trim(), 16).ok()
}

// A malformed word cannot exclude a candidate. Leave its classification
// to EVIOCGBIT.
fn advertised(keys: &str, code: u16) -> bool {
    units::sysfs::capability(keys, code).unwrap_or(true)
}
fn pad_candidate(pid: u16, source: usize, has: impl Fn(u16) -> bool) -> bool {
    // Menu Up on a Consumer Control node is also KEY_UP. Only a physical
    // key from the fixed grid can identify a possible switch collection.
    match source {
        0 | 1 => keypad::switches(pid).iter().any(|&(_, _, code)| has(code)),
        2 => keypad::supported(pid) && !keypad::side(pid) && has(MIDDLE),
        _ => false,
    }
}

impl Caps {
    fn pad_source(&self, pid: u16, interface: usize) -> Result<bool> {
        let has = |k| self.key.contains(&k);
        if !pad_candidate(pid, interface, has) {
            return Ok(false);
        }
        if interface == 2 {
            return Ok(!pad_candidate(pid, 0, has)
                && self.rel.contains(&WHEEL)
                && self.abs.is_empty());
        }
        // hid-generic can split interface 1 by application. Other HID
        // drivers can expose its keyboard, volume, AC Pan and vendor reports
        // together. Accept only those extra capabilities, never motion axes.
        let combined = interface == 1
            && has(MEDIA_UP)
            && has(MEDIA_DOWN)
            && self.msc.contains(&4)
            && self.abs.iter().all(|&a| matches!(a, ABS_VOLUME | ABS_MISC))
            && self.rel.iter().all(|&r| matches!(r, HWHEEL | HWHEEL_HI));
        ensure!(
            keypad::switches(pid).iter().all(|&(_, _, code)| has(code))
                && (keypad::side(pid) || [103, 108, 105, 106].into_iter().all(has))
                && !self.key.iter().any(|&k| matches!(k, 0x110..=0x14f))
                && (combined || self.abs.is_empty() && self.rel.is_empty()),
            "This is not a separate keypad switch interface."
        );
        Ok(true)
    }
}

/// Only gaming keypads with a known layout and a single physical USB parent.
/// No enumeration of unrelated /dev/input events or global grabs.
pub(super) fn keypad_sources(pid: u16, plan: keypad::Plan) -> Result<Vec<(usize, File)>> {
    ensure!(plan.valid_for(pid), "Unsupported USB keypad");
    let unit = units::unique_usb(pid)?;
    let files = units::Scope::Device(unit).run(|| open_pad(pid, plan))?;
    ensure!(
        units::unique_usb(pid)? == unit,
        "The keypad USB path changed"
    );
    Ok(files)
}

fn open_pad(pid: u16, plan: keypad::Plan) -> Result<Vec<(usize, File)>> {
    let mut device = None;
    for entry in fs::read_dir("/sys/bus/usb/devices")? {
        let path = entry?.path();
        if usb_number(&path, "idVendor") == Some(0x1532)
            && usb_number(&path, "idProduct") == Some(pid)
            && units::usb_parent(pid, &path)
        {
            ensure!(device.is_none(), "Connect just one keypad of this model");
            device = Some(path.canonicalize()?);
        }
    }
    let parent = device.context("Connect this keypad using USB")?;
    let mut files = Vec::new();
    let mut seen = [false; 3];
    for entry in fs::read_dir(&parent)? {
        let interface = entry?.path();
        let Some(n @ 0..=2) = usb_number(&interface, "bInterfaceNumber").map(usize::from) else {
            continue;
        };
        let Some(n) = keypad::source(pid, n) else {
            continue;
        };
        if !(if n == 2 { plan.wheel() } else { plan.keys() })
            || usb_number(&interface, "bInterfaceClass") != Some(3)
        {
            continue;
        }
        let expected = format!("0003:1532:{pid:04X}.");
        for child in fs::read_dir(interface)? {
            let child = child?;
            if !child
                .file_name()
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with(&expected)
            {
                continue;
            }
            let path = child.path().canonicalize()?;
            ensure!(path.starts_with(&parent), "The keypad USB path changed");
            for (file, caps) in inputs(pid, &path, Some(n))? {
                if !caps.pad_source(pid, n)? {
                    continue;
                }
                ensure!(!seen[n], "Ambiguous keypad source");
                seen[n] = true;
                files.push((n, file));
            }
        }
    }
    ensure!(
        (!plan.keys() || (seen[0] && seen[1])) && (!plan.wheel() || seen[2]),
        "Linux did not expose the expected keypad interfaces"
    );
    ensure!(
        units::usb_parent(pid, &parent),
        "The keypad USB path changed"
    );
    for (_, file) in &files {
        exclusive(file)?;
    }
    Ok(files)
}
#[cfg(test)]
mod tests {
    use super::*;

    // Tartarus Pro 1532:0244, interface 1, reports 1 and 2.
    // https://github.com/openrazer/openrazer/issues/2916
    // Linux hid-input maps consumer Menu Up..Right (0x42..0x45)
    // to the very same evdev keys as the keyboard's arrow keys.
    fn consumer() -> Caps {
        Caps {
            interface: None,
            tilt_buttons: false,
            key: vec![103, 105, 106, 108, 113, 114, 115],
            rel: vec![6, 12],
            abs: vec![ABS_VOLUME],
            msc: vec![4],
        }
    }

    #[test]
    fn keypad_skips_consumer_menu_arrows() -> Result<()> {
        // Sysfs emits the low word last. Advertise KEY_UP alone.
        let width = usize::BITS as usize;
        let up = format!("{:x}{}", 1usize << (103 % width), " 0".repeat(103 / width));
        assert!(advertised(&up, 103));
        for pid in [0x244, 0x22b, 0x50, 0x53] {
            assert!(!consumer().pad_source(pid, 1)?);
            assert!(!pad_candidate(pid, 1, |k| advertised(&up, k)));
            assert!(pad_candidate(pid, 1, |k| advertised("0 4\n", k)));
            let mut partial = consumer();
            partial.key.push(2);
            assert!(partial.pad_source(pid, 1).is_err());
        }
        Ok(())
    }

    #[test]
    fn keypad_accepts_the_extended_keyboard_with_consumer_capabilities() -> Result<()> {
        let mut combined = consumer();
        combined.key.extend(1..=110);
        combined.abs.push(ABS_MISC);
        for pid in [0x244, 0x22b, 0x50, 0x53] {
            assert!(combined.pad_source(pid, 1)?);
            assert!(combined.pad_source(pid, 0).is_err());
            assert!(!combined.pad_source(pid, 2)?);
            combined.rel.push(0);
            assert!(combined.pad_source(pid, 1).is_err());
            combined.rel.pop();
            combined.abs.push(1);
            assert!(combined.pad_source(pid, 1).is_err());
            combined.abs.pop();
            combined.key.push(0x130);
            assert!(combined.pad_source(pid, 1).is_err());
            combined.key.pop();
        }
        assert!(!combined.pad_source(0x2eb, 1)?);
        assert!(!combined.pad_source(0x228, 1)?);
        combined.abs.clear();
        combined.rel.clear();
        for pid in [0x244, 0x22b] {
            assert!(combined.pad_source(pid, 0)?);
            assert!(combined.pad_source(pid, 1)?);
        }
        Ok(())
    }

    #[test]
    fn keypad_wheel_is_isolated_from_typing_and_mouse_side_pads() -> Result<()> {
        let mut wheel = Caps {
            interface: None,
            tilt_buttons: false,
            key: (0x110..=0x114).collect(),
            rel: vec![0, 1, WHEEL, WHEEL_HI],
            abs: vec![],
            msc: vec![4],
        };
        for pid in [0x244, 0x22b] {
            assert!(wheel.pad_source(pid, 2)?);
            assert!(!wheel.pad_source(pid, 1)?);
            wheel.key.push(17);
            assert!(!wheel.pad_source(pid, 2)?);
            wheel.key.pop();
        }
        for pid in [0x50, 0x53, 0x228, 0x2eb] {
            assert!(!wheel.pad_source(pid, 2)?);
        }
        Ok(())
    }

    #[test]
    fn reject_combined_typing_and_sibling_mouse_collections() {
        let mut c = Caps {
            interface: None,
            tilt_buttons: false,
            key: vec![113, 114, 115],
            rel: vec![],
            abs: vec![],
            msc: vec![4],
        };
        assert!(c.usable(true).unwrap());
        assert!(!c.usable(false).unwrap());
        c.key.push(30);
        assert!(c.usable(true).is_err());
        c.key.pop();
        c.rel.extend([0, 1, 8, 11]);
        assert!(c.usable(true).is_err());
        assert!(c.usable(false).unwrap());
        c.abs.push(0);
        assert!(c.usable(false).is_err());
        for s in ["event", "event123/other", "eventx", "hidraw0"] {
            assert!(!numbered(s, "event"));
        }
        assert!(numbered("event32", "event"));
    }
}
