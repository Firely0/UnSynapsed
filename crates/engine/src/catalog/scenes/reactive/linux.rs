//! Sample the selected USB keyboard while a Reactive layer is playing.
//! Never read an event stream or use another keyboard's state.
use super::Indicators;
use crate::catalog::{PRODUCTS, onboard::output, units};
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

const WORD: usize = usize::BITS as usize;
type Keys = [usize; 256 / WORD];
const GET_KEYS: libc::Ioctl = libc::_IOR::<Keys>(b'E' as u32, 0x18);
// Linux UAPI input.h, EVIOCGBIT(EV_LED) and EVIOCGLED. The first three
// bits are LED_NUML, LED_CAPSL and LED_SCROLLL in the same order as LOCKS.
const LED_CAPS: libc::Ioctl = libc::_IOR::<usize>(b'E' as u32, 0x20 + 0x11);
const GET_LEDS: libc::Ioctl = libc::_IOR::<usize>(b'E' as u32, 0x19);
const GET_ID: libc::Ioctl = libc::_IOR::<libc::input_id>(b'E' as u32, 2);
const MASK: libc::Ioctl = libc::_IOW::<libc::input_mask>(b'E' as u32, 0x93);

pub(crate) struct Keyboard {
    files: Vec<File>,
    denied: Vec<PathBuf>,
    devices: Vec<u8>,
}

fn selected(node: &Path, pid: u16) -> bool {
    let prefix = format!("0003:1532:{pid:04X}.");
    let Some(hid) = node.ancestors().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(&prefix))
    }) else {
        return false;
    };
    if !hid
        .parent()
        .and_then(Path::parent)
        .is_some_and(|usb| units::usb_parent(pid, usb))
    {
        return false;
    }
    // Exclude consumer controls, pointer and gamepad collections. Linux
    // lists capability words high to low. Keypads have W, A and Space
    // but may lack Enter.
    let Some(input) = node.parent() else {
        return false;
    };
    fs::read_to_string(input.join("capabilities/key")).is_ok_and(|mask| {
        let keypad = PRODUCTS.get(&pid).is_some_and(|p| p.family == "Keypad");
        [if keypad { 17 } else { 28 }, 30, 57]
            .into_iter()
            .all(|code| {
                mask.split_ascii_whitespace()
                    .rev()
                    .nth(code / WORD)
                    .and_then(|s| usize::from_str_radix(s, 16).ok())
                    .is_some_and(|word| word & (1 << (code % WORD)) != 0)
            })
    })
}

fn verify(file: &File, node: &Path, pid: u16) -> Result<()> {
    let meta = file.metadata()?;
    let path = format!(
        "/sys/dev/char/{}:{}",
        libc::major(meta.rdev()),
        libc::minor(meta.rdev())
    );
    ensure!(
        meta.file_type().is_char_device() && Path::new(&path).canonicalize()? == node,
        "The Linux keyboard input changed"
    );
    let fd = file.as_raw_fd();
    let empty = [0usize];
    let mask = libc::input_mask {
        type_: 0,
        codes_size: size_of_val(&empty) as u32,
        codes_ptr: empty.as_ptr() as u64,
    };
    // SAFETY: EVIOCGID fills one input_id. EVIOCSMASK copies the empty
    // event mask for this descriptor only. No grab or device changes.
    unsafe {
        let mut id: libc::input_id = std::mem::zeroed();
        if libc::ioctl(fd, GET_ID, &mut id) < 0 || libc::ioctl(fd, MASK, &mask) < 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            (id.bustype, id.vendor, id.product) == (3, 0x1532, pid),
            "Unexpected keyboard input"
        );
    }
    Ok(())
}

impl Keyboard {
    pub(crate) fn open(pid: u16, keys: &[u8]) -> Result<Self> {
        ensure!(
            PRODUCTS
                .get(&pid)
                .is_some_and(|p| matches!(p.family, "Keyboard" | "Keypad")
                    && !p.bluetooth
                    && p.interface.is_some())
                && keys.iter().any(|&k| output::supports(k)),
            "Select keys on a USB keyboard"
        );
        let unit = units::unique_usb(pid)?;
        let mut keyboard = Self {
            files: vec![],
            denied: vec![],
            devices: vec![],
        };
        units::Scope::Device(unit).run(|| -> Result<()> {
            for entry in fs::read_dir("/sys/class/input")? {
                let entry = entry?;
                let name = entry.file_name();
                if !name
                    .to_str()
                    .and_then(|n| n.strip_prefix("event"))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                {
                    continue;
                }
                let Ok(node) = entry.path().canonicalize() else {
                    continue;
                };
                if !selected(&node, pid) {
                    continue;
                }
                match File::options()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(Path::new("/dev/input").join(name))
                {
                    Ok(file) => {
                        verify(&file, &node, pid)?;
                        keyboard.files.push(file);
                    }
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        keyboard.denied.push(node)
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(())
        })?;
        ensure!(
            units::unique_usb(pid)? == unit,
            "Keyboard changed during setup"
        );
        if keyboard.files.is_empty() {
            ensure!(
                !keyboard.denied.is_empty(),
                "No Linux typing interface for the selected keyboard"
            );
            ensure!(
                !crate::foreground::LINUX_SESSION.wayland,
                "On Wayland, layered Reactive needs read access to the selected keyboard's input"
            );
        }
        Ok(keyboard)
    }

    pub(crate) fn down(&mut self, keys: &[u8], state: &mut [bool; 256]) -> Result<()> {
        if self.files.is_empty() {
            return x11(&self.denied, &mut self.devices, keys, state);
        }
        for file in &self.files {
            let mut bits: Keys = [0; 256 / WORD];
            // SAFETY: EVIOCGKEY copies only the requested key bitmap.
            let n = unsafe { libc::ioctl(file.as_raw_fd(), GET_KEYS, bits.as_mut_ptr()) };
            ensure!(
                n == size_of::<Keys>() as i32,
                "Could not read the selected keyboard"
            );
            project(keys, state, |code| {
                bits[code / WORD] & (1 << (code % WORD)) != 0
            });
        }
        Ok(())
    }

    pub(super) fn indicators(&self, requested: u8) -> Indicators {
        selected_leds(
            requested,
            self.files.iter().map(|file| {
                let read = |request| {
                    let mut word = 0usize;
                    // SAFETY: one native word on this already verified, masked
                    // evdev descriptor. Neither query consumes input events.
                    let n = unsafe { libc::ioctl(file.as_raw_fd(), request, &raw mut word) };
                    (n == size_of::<usize>() as i32).then_some(word as u8)
                };
                let bits = read(LED_CAPS)? & requested;
                Some((bits, if bits == 0 { 0 } else { read(GET_LEDS)? }))
            }),
        )
    }
}

fn selected_leds(requested: u8, samples: impl Iterator<Item = Option<(u8, u8)>>) -> Indicators {
    let mut yes = 0;
    let mut no = 0;
    for sample in samples {
        let Some((caps, on)) = sample else {
            return Indicators::default();
        };
        yes |= requested & caps & on;
        no |= requested & caps & !on;
    }
    // A read failure, X11-only input or conflicting interfaces provide
    // no authority to force a layer on or off.
    Indicators {
        known: yes ^ no,
        on: yes & !no,
    }
}

fn project(keys: &[u8], state: &mut [bool; 256], held: impl Fn(usize) -> bool) {
    for &usage in keys {
        if let Some(code @ 0..248) = crate::keycodes::code(usage) {
            state[usage as usize] |= held(usize::from(code));
        }
    }
}

// The core X11 keymap combines keyboards. Match the XInput slave to an
// exact, still-present event node before querying that device alone.
fn x11(
    nodes: &[PathBuf],
    devices: &mut Vec<u8>,
    keys: &[u8],
    state: &mut [bool; 256],
) -> Result<()> {
    use x11rb::protocol::{
        xinput::*,
        xproto::{AtomEnum, ConnectionExt as _},
    };
    crate::foreground::x11::query(|d| {
        let prop = d.conn.intern_atom(true, b"Device Node")?.reply()?.atom;
        if prop == 0 {
            return Ok(None);
        }
        let selected = |id: u8| -> Result<bool, x11rb::errors::ReplyError> {
            let path = d
                .conn
                .xinput_xi_get_property(u16::from(id), false, prop, AtomEnum::STRING.into(), 0, 64)?
                .reply()?;
            let XIGetPropertyItems::Data8(name) = path.items else {
                return Ok(false);
            };
            Ok(path.bytes_after == 0 && nodes.iter().any(|node| matches_node(node, &name)))
        };
        // Discover once. Recheck each ID before sampling because X11 can
        // reuse an input ID after the original device has disconnected.
        let discover = devices.is_empty();
        if discover {
            d.conn.xinput_xi_query_version(2, 0)?.reply()?;
            for device in d.conn.xinput_xi_query_device(0u16)?.reply()?.infos {
                if device.enabled
                    && device.type_ == DeviceType::SLAVE_KEYBOARD
                    && let Ok(id) = u8::try_from(device.deviceid)
                    && selected(id)?
                {
                    devices.push(id);
                }
            }
        }
        let mut found = false;
        for &id in devices.iter() {
            if !discover && !selected(id)? {
                return Ok(None);
            }
            for class in d.conn.xinput_query_device_state(id)?.reply()?.classes {
                if let InputStateData::Key(k) = class.data {
                    project(keys, state, |code| {
                        k.keys[(code + 8) / 8] & (1 << (code % 8)) != 0
                    });
                    found = true;
                }
            }
        }
        Ok(found.then_some(()))
    })
    .context("Reactive needs read access to the selected keyboard or its local X11 input")
}

fn matches_node(node: &Path, name: &[u8]) -> bool {
    node.file_name().is_some_and(|n| {
        name.strip_suffix(&[0])
            .unwrap_or(name)
            .strip_prefix(b"/dev/input/")
            == Some(n.as_encoded_bytes())
    }) && node.is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_indicators_with_known_state_control_singleton_locks() {
        let lights = |values: &[Option<(u8, u8)>]| selected_leds(6, values.iter().copied());
        assert_eq!(lights(&[]), Indicators::default());
        assert_eq!(lights(&[Some((0, 7))]), Indicators::default());
        assert_eq!(lights(&[Some((7, 3))]), Indicators { known: 6, on: 2 });
        assert_eq!(lights(&[Some((7, 3)), None]), Indicators::default());
        assert_eq!(
            lights(&[Some((7, 3)), Some((2, 0))]),
            Indicators { known: 4, on: 0 }
        );
    }

    #[test]
    fn only_requested_hid_keys_are_combined_across_interfaces() {
        let mut state = [false; 256];
        project(&[4, 5, 0xe0, 0xff], &mut state, |n| matches!(n, 30 | 46));
        project(&[4, 5, 0xe0, 0xff], &mut state, |n| n == 29);
        assert!(state[4] && state[0xe0]);
        assert_eq!(state.into_iter().filter(|v| *v).count(), 2);
    }

    #[test]
    fn scope_rejects_other_units_replugs_and_media_collections() -> Result<()> {
        let root = tempfile::tempdir()?;
        let usb = root.path().join("1-3");
        let input = usb.join("1-3:1.0/0003:1532:0295.0001/input/input9");
        let node = input.join("event5");
        fs::create_dir_all(&node)?;
        fs::create_dir_all(input.join("capabilities"))?;
        for (name, value) in [("idVendor", "1532"), ("idProduct", "0295"), ("devnum", "7")] {
            fs::write(usb.join(name), value)?;
        }
        let pid = 0x295;
        let arrival = usb.metadata()?.ino() << 8 | 7;
        let scope = units::Scope::Device(units::Unit::new(pid, b"1-3", arrival));
        let other = units::Scope::Device(units::Unit::new(pid, b"1-4", arrival));
        let caps = input.join("capabilities/key");
        fs::write(&caps, "e000000000000 0")?;
        assert!(!scope.run(|| selected(&node, pid)));
        fs::write(&caps, format!("{0:x} {0:x}", usize::MAX))?;
        assert!(scope.run(|| selected(&node, pid)));
        assert!(!other.run(|| selected(&node, pid)));
        assert!(!scope.run(|| selected(&node, 0x292)));
        assert!(matches_node(&node, b"/dev/input/event5\0"));
        assert!(!matches_node(&node, b"/dev/input/event50"));
        assert!(!matches_node(&node, b"/tmp/event5"));
        fs::write(usb.join("devnum"), "8")?;
        assert!(!scope.run(|| selected(&node, pid)));
        Ok(())
    }
}
