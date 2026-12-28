use super::{code, media_code, scroll_step};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, RawFd},
};

pub struct Output {
    keyboard: Virtual,
    pointer: Option<Virtual>,
}
pub(in crate::catalog::onboard) struct Virtual(File);

// linux/uinput.h. UI_SET_* takes the integer itself, UI_DEV_SETUP a pointer.
const U: u32 = b'U' as u32;
const UI_SET_EVBIT: libc::Ioctl = libc::_IOW::<libc::c_int>(U, 100);
const UI_SET_KEYBIT: libc::Ioctl = libc::_IOW::<libc::c_int>(U, 101);
const UI_SET_RELBIT: libc::Ioctl = libc::_IOW::<libc::c_int>(U, 102);
const UI_SET_ABSBIT: libc::Ioctl = libc::_IOW::<libc::c_int>(U, 103);
const UI_ABS_SETUP: libc::Ioctl = libc::_IOW::<libc::uinput_abs_setup>(U, 4);
const UI_DEV_SETUP: libc::Ioctl = libc::_IOW::<libc::uinput_setup>(U, 3);
const UI_DEV_CREATE: libc::Ioctl = libc::_IO(U, 1);
const UI_DEV_DESTROY: libc::Ioctl = libc::_IO(U, 2);
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const HWHEEL: u16 = 6;
const WHEEL: u16 = 8;

fn check(status: libc::c_int) -> io::Result<()> {
    if status < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Virtual {
    pub(in crate::catalog::onboard) fn create(
        name: &[u8],
        configure: impl FnOnce(RawFd) -> Result<()>,
    ) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT,
            "Local input is unavailable in test builds"
        );
        let file = File::options()
            .write(true)
            .open("/dev/uinput")
            .context("Local shortcuts require write access to /dev/uinput")?;
        let fd = file.as_raw_fd();
        let mut setup = libc::uinput_setup {
            id: libc::input_id {
                bustype: 0x06,
                vendor: 0,
                product: 0,
                version: 1,
            }, // BUS_VIRTUAL
            name: [0; libc::UINPUT_MAX_NAME_SIZE],
            ff_effects_max: 0,
        };
        for (dest, byte) in setup.name.iter_mut().zip(name) {
            *dest = *byte as libc::c_char;
        }
        configure(fd)?;
        // SAFETY: File owns fd for every operation. The setup structure
        // matches the uinput ABI and stays alive until the ioctl returns.
        unsafe {
            check(libc::ioctl(fd, UI_DEV_SETUP, &setup))?;
            check(libc::ioctl(fd, UI_DEV_CREATE))?;
        }
        Ok(Self(file))
    }

    pub(in crate::catalog::onboard) fn send(&self, events: &[libc::input_event]) -> Result<()> {
        let len = size_of_val(events);
        // SAFETY: events is contiguous and readable for exactly len bytes.
        let n = unsafe { libc::write(self.0.as_raw_fd(), events.as_ptr().cast(), len) };
        if n < 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(n as usize == len, "Linux accepted a partial input event");
        Ok(())
    }
}

impl Output {
    pub fn open(needs_pointer: bool, absolute: bool) -> Result<Self> {
        let keyboard = Virtual::create(b"UnSynapsed shortcuts", |fd| {
            // SAFETY: The device is being configured, and both ioctls take integers.
            unsafe {
                check(libc::ioctl(fd, UI_SET_EVBIT, i32::from(EV_KEY)))?;
                let media = crate::bindings::MEDIA
                    .iter()
                    .filter_map(|&(id, _)| media_code(id));
                for key in (0..=u8::MAX).filter_map(code).chain(media) {
                    check(libc::ioctl(fd, UI_SET_KEYBIT, i32::from(key)))?;
                }
            }
            Ok(())
        })?;
        // Keep the pointer separate so libinput still recognizes a
        // keyboard, and never expose mouse capabilities for a key-only map.
        let pointer = needs_pointer
            .then(|| {
                Virtual::create(b"UnSynapsed buttons", |fd| {
                    // SAFETY: configure only the new uinput device with integer ioctls.
                    unsafe {
                        check(libc::ioctl(fd, UI_SET_EVBIT, i32::from(EV_KEY)))?;
                        for button in 0x110..=0x115 {
                            check(libc::ioctl(fd, UI_SET_KEYBIT, button))?;
                        }
                        check(libc::ioctl(fd, UI_SET_EVBIT, i32::from(EV_REL)))?;
                        for axis in [HWHEEL, WHEEL] {
                            check(libc::ioctl(fd, UI_SET_RELBIT, i32::from(axis)))?;
                        }
                        if absolute {
                            check(libc::ioctl(fd, UI_SET_EVBIT, i32::from(EV_ABS)))?;
                            for axis in 0..=1 {
                                check(libc::ioctl(fd, UI_SET_ABSBIT, i32::from(axis)))?;
                                let mut setup: libc::uinput_abs_setup = std::mem::zeroed();
                                setup.code = axis;
                                setup.absinfo.maximum = i32::from(u16::MAX);
                                check(libc::ioctl(fd, UI_ABS_SETUP, &setup))?;
                            }
                        } else {
                            for axis in 0..=1 {
                                check(libc::ioctl(fd, UI_SET_RELBIT, axis))?;
                            }
                        }
                    }
                    Ok(())
                })
            })
            .transpose()?;
        Ok(Self { keyboard, pointer })
    }

    pub fn key(&mut self, usage: u8, pressed: bool) -> Result<()> {
        let key = code(usage).context("Unsupported Linux keyboard usage")?;
        self.keyboard.event(EV_KEY, key, i32::from(pressed))
    }

    /// A reviewed shortcut output already uses an evdev code. Only keys
    /// from the same compiled table were enabled when creating this node.
    pub(crate) fn shortcut(&mut self, key: u16, pressed: bool) -> Result<()> {
        self.keyboard.event(EV_KEY, key, i32::from(pressed))
    }

    pub fn media(&mut self, usage: u16, pressed: bool) -> Result<()> {
        let key = media_code(usage).context("Unsupported media control")?;
        self.keyboard.event(EV_KEY, key, i32::from(pressed))
    }

    pub fn cursor(&mut self, x: u16, y: u16) -> Result<()> {
        self.pointer
            .as_ref()
            .context("No absolute pointer was prepared")?
            .send(&position(x, y))
    }

    pub fn mouse(&mut self, button: u8, pressed: bool) -> Result<()> {
        let pointer = self
            .pointer
            .as_ref()
            .context("Mouse output is unavailable")?;
        if (1..=6).contains(&button) {
            pointer.event(EV_KEY, 0x110 + u16::from(button - 1), i32::from(pressed))
        } else {
            let (y, x) = scroll_step(button)
                .filter(|_| pressed)
                .context("Unsupported mouse event")?;
            pointer.event(
                EV_REL,
                if y != 0 { WHEEL } else { HWHEEL },
                i32::from(x + y),
            )
        }
    }
}

impl Virtual {
    fn event(&self, kind: u16, code: u16, value: i32) -> Result<()> {
        // SAFETY: All fields are integers. Zero timestamps ask the kernel
        // to timestamp both events. The second event is EV_SYN/SYN_REPORT.
        let mut events: [libc::input_event; 2] = unsafe { std::mem::zeroed() };
        events[0].type_ = kind;
        events[0].code = code;
        events[0].value = value;
        self.send(&events)
    }
}

fn position(x: u16, y: u16) -> [libc::input_event; 4] {
    // The kernel filters unchanged axes, even if a physical mouse moved
    // since our last macro. Change X by one unit within this same frame.
    // Only the final absolute position is committed at SYN_REPORT.
    // SAFETY: All input_event fields are integers. The last zeroed event is SYN_REPORT.
    let mut frame: [libc::input_event; 4] = unsafe { std::mem::zeroed() };
    for (e, (code, value)) in frame.iter_mut().zip([(0, x ^ 1), (0, x), (1, y)]) {
        e.type_ = EV_ABS;
        e.code = code;
        e.value = i32::from(value);
    }
    frame
}

#[test]
fn absolute_endpoints_are_reported_as_one_frame() {
    for (x, y) in [(0, 65535), (65535, 0), (32768, 32768)] {
        let events = position(x, y);
        assert_eq!(
            events.map(|e| (e.type_, e.code, e.value)),
            [
                (3, 0, i32::from(x ^ 1)),
                (3, 0, i32::from(x)),
                (3, 1, i32::from(y)),
                (0, 0, 0)
            ]
        );
    }
}

impl Drop for Virtual {
    fn drop(&mut self) {
        // SAFETY: This fd still refers to our own virtual device.
        unsafe {
            libc::ioctl(self.0.as_raw_fd(), UI_DEV_DESTROY);
        }
    }
}
