//! Linux hid-razer can turn F13–F17 into KEY_MACRO1–5. Those codes
//! exceed X11's keycode range. Subscribe only to the assigned switches
//! on this USB keyboard, for the lifetime of the focused window.
use super::{State, Target};
use crate::input_mode::legacy;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const MACRO1: usize = 0x290;
const F13: u8 = 0x68;
const ALL: u8 = 0b11111;
const KEY: u16 = 1;
const SET_MASK: libc::Ioctl = libc::_IOW::<libc::input_mask>(b'E' as u32, 0x93);
const WORD: usize = usize::BITS as usize;

// Both boot and rollover interfaces can advertise the same five keys.
struct Source {
    file: File,
    held: u8,
}
#[derive(Default)]
pub(super) struct Keys {
    sources: Vec<Source>,
    selected: u8,
    pub(super) driver_enabled: bool,
}

fn remapped(mask: &str) -> u8 {
    // sysfs capabilities/key prints high words first, without zero padding.
    let bits = mask
        .split_ascii_whitespace()
        .rev()
        .nth(MACRO1 / WORD)
        .and_then(|s| usize::from_str_radix(s, 16).ok())
        .unwrap_or(0);
    (bits >> (MACRO1 % WORD)) as u8 & ALL
}

fn filter(file: &File, selected: u8) -> Result<()> {
    let set = |kind, bits: &[usize]| -> io::Result<()> {
        let mask = libc::input_mask {
            type_: kind,
            codes_size: size_of_val(bits) as u32,
            codes_ptr: bits.as_ptr() as u64,
        };
        // SAFETY: EVIOCSMASK copies this slice into a per-open-file filter.
        // No grab, keycode remap or change to other evdev clients.
        if unsafe { libc::ioctl(file.as_raw_fd(), SET_MASK, &mask) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };
    let mut keys = [0usize; MACRO1 / WORD + 1];
    keys[MACRO1 / WORD] = usize::from(selected) << (MACRO1 % WORD);
    set(u32::from(KEY), &keys)?;
    // Type zero masks whole event types, including MSC_SCAN.
    set(0, &[1 << KEY])?;
    let mut pending = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one initialized descriptor. Never consume events which
    // might have been queued before the per-file filters took effect.
    ensure!(
        unsafe { libc::poll(&mut pending, 1, 0) } == 0,
        "Release the BlackWidow keys and focus the program again."
    );
    Ok(())
}

impl Keys {
    pub(super) fn open(request: Option<(u16, u8)>) -> Result<Self> {
        let Some((pid, selected)) = request else {
            return Ok(Self::default());
        };
        ensure!(
            legacy::supports(pid) && (1..=ALL).contains(&selected),
            "Unsupported BlackWidow macro keys"
        );
        let prefix = format!("0003:1532:{pid:04X}.");
        let mut keys = Self::default();
        let mut parent = None;
        for entry in fs::read_dir("/sys/class/input")? {
            let entry = entry?;
            let name = entry.file_name();
            if name
                .to_str()
                .and_then(|s| s.strip_prefix("event"))
                .and_then(|n| n.parse::<u32>().ok())
                .is_none()
            {
                continue;
            }
            let Ok(node) = entry.path().canonicalize() else {
                continue;
            };
            let Some(hid) = node.ancestors().find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|s| s.starts_with(&prefix))
            }) else {
                continue;
            };
            let usb = hid
                .parent()
                .and_then(Path::parent)
                .context("Missing USB parent")?;
            if !crate::catalog::units::usb_parent(pid, usb) {
                continue;
            }
            ensure!(
                parent.get_or_insert_with(|| usb.to_owned()).as_path() == usb,
                "Select one BlackWidow before starting macro playback."
            );
            let input = node.parent().context("Missing keyboard input")?;
            let caps = fs::read_to_string(input.join("capabilities/key"))?;
            let routed = selected & remapped(&caps);
            if routed == 0 {
                continue;
            }
            let path = Path::new("/dev/input").join(name);
            let file = File::options()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(&path)
                .with_context(|| {
                    format!(
                        "BlackWidow macro keys need read access to {}",
                        path.display()
                    )
                })?;
            let meta = file.metadata()?;
            let current = format!(
                "/sys/dev/char/{}:{}",
                libc::major(meta.rdev()),
                libc::minor(meta.rdev())
            );
            ensure!(
                meta.file_type().is_char_device() && Path::new(&current).canonicalize()? == node,
                "BlackWidow input changed"
            );
            filter(&file, routed).context("Could not isolate the BlackWidow macro keys")?;
            // The upstream hid-razer driver also sends the enable command
            // at USB probe. Avoid changing modes on a kernel-managed board.
            keys.driver_enabled |= pid == 0x011b
                && hid
                    .join("driver")
                    .canonicalize()
                    .is_ok_and(|d| d.file_name().is_some_and(|name| name == "razer"));
            keys.sources.push(Source { file, held: 0 });
            keys.selected |= routed;
        }
        ensure!(
            parent.is_some(),
            "Connect the selected BlackWidow to use M1–M5."
        );
        // Without kernel remapping the existing F13–17 window grabs apply.
        Ok(keys)
    }

    pub(super) fn handles(&self, usage: u8) -> bool {
        (F13..F13 + 5).contains(&usage) && self.selected & (1 << (usage - F13)) != 0
    }

    pub(super) fn drain(&mut self, target: &Target, keys: &mut State) -> Result<bool> {
        const SIZE: usize = size_of::<libc::input_event>();
        let mut held = self.sources.iter().fold(0u8, |bits, s| bits | s.held);
        for i in 0..self.sources.len() {
            let mut buf = [0; SIZE * 32];
            let count = match self.sources[i].file.read(&mut buf) {
                Ok(n) => n,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            ensure!(
                count > 0 && count.is_multiple_of(SIZE),
                "Incomplete macro key event"
            );
            if !target.focused() {
                return Ok(false);
            }
            for event in buf[..count].chunks_exact(SIZE) {
                // Only the timestamp size depends on the input_event ABI.
                let data = &event[SIZE - 8..];
                let kind = u16::from_ne_bytes([data[0], data[1]]);
                let code = u16::from_ne_bytes([data[2], data[3]]);
                let value = i32::from_ne_bytes(data[4..].try_into()?);
                if let Some((usage, down)) =
                    edge(&mut self.sources[i].held, self.selected, kind, code, value)?
                {
                    let now = self.sources.iter().fold(0u8, |bits, s| bits | s.held);
                    if held != now {
                        keys.change(usage, down);
                        held = now;
                    }
                }
            }
        }
        Ok(true)
    }
}

fn edge(
    held: &mut u8,
    selected: u8,
    kind: u16,
    code: u16,
    value: i32,
) -> Result<Option<(u8, bool)>> {
    ensure!(
        (kind, code) != (0, 3),
        "Linux dropped a BlackWidow macro key event."
    );
    if kind != KEY || !(MACRO1..MACRO1 + 5).contains(&usize::from(code)) || !matches!(value, 0 | 1)
    {
        return Ok(None);
    }
    let index = (usize::from(code) - MACRO1) as u8;
    let bit = 1 << index;
    let down = value == 1;
    if selected & bit == 0 || (*held & bit != 0) == down {
        return Ok(None);
    }
    *held ^= bit;
    Ok(Some((F13 + index, down)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kernel_macro_codes_are_distinct_from_x11_function_keys() {
        let mask = format!("1f0000{}", " 0".repeat(MACRO1 / WORD));
        assert_eq!(remapped(&mask), ALL);
        assert_eq!(remapped("ffff ffffffff ffff ffff"), 0);
        let partial = Keys {
            selected: remapped(&mask.replacen("1f", "9", 1)),
            ..Default::default()
        };
        for i in 0..5 {
            assert_eq!(super::super::scan(F13 + i), Some(191 + i));
            assert_eq!(partial.handles(F13 + i), matches!(i, 0 | 3));
            assert!(!Keys::default().handles(F13 + i));
        }
        assert!(!partial.handles(4));
    }
    #[test]
    fn only_assigned_macro_edges_are_routed() -> Result<()> {
        let mut held = 0;
        for n in 0..5 {
            let code = 0x290 + n;
            assert_eq!(
                edge(&mut held, 1 << n, KEY, code, 1)?,
                Some((legacy::FIRST + n as u8, true))
            );
            assert_eq!(edge(&mut held, 31, KEY, code, 2)?, None);
            assert_eq!(edge(&mut held, 31, KEY, code, 1)?, None);
            assert_eq!(
                edge(&mut held, 31, KEY, code, 0)?,
                Some((legacy::FIRST + n as u8, false))
            );
        }
        for code in [30, 183, 187, 0x291, 0x295] {
            assert_eq!(edge(&mut held, 1, KEY, code, 1)?, None);
        }
        assert!(edge(&mut held, 1, 0, 3, 0).is_err());
        assert_eq!(held, 0);
        Ok(())
    }
}
