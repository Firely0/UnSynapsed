//! Passive evdev snapshots for one controller below the selected USB parent.
//! <https://docs.kernel.org/input/gamepad.html>
use super::{Failure, Reading, Result, Unit, normalize, units};
use std::{
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const E: u32 = b'E' as u32;
type Bits = [u8; libc::KEY_CNT / 8];

fn bitmap(file: &File, nr: u32) -> Result<Bits> {
    let mut bits = [0; size_of::<Bits>()];
    let request = libc::_IOR::<Bits>(E, nr);
    // SAFETY: EVIOCGBIT and EVIOCGKEY fill at most sizeof(Bits).
    if unsafe { libc::ioctl(file.as_raw_fd(), request, bits.as_mut_ptr()) } < 0 {
        return Err(Failure::Changed);
    }
    Ok(bits)
}

fn axis(file: &File, code: u8) -> Result<libc::input_absinfo> {
    let request = libc::_IOR::<libc::input_absinfo>(E, 0x40 + u32::from(code));
    // SAFETY: EVIOCGABS writes one input_absinfo to this local buffer.
    unsafe {
        let mut info: libc::input_absinfo = std::mem::zeroed();
        if libc::ioctl(file.as_raw_fd(), request, &mut info) < 0 {
            return Err(Failure::Changed);
        }
        Ok(info)
    }
}

fn has(bits: &Bits, code: usize) -> bool {
    bits[code / 8] & (1 << (code % 8)) != 0
}

// BTN_JOYSTICK or BTN_GAMEPAD. Reject typing, pointers and mixed input.
// xpad may also publish KEY_RECORD for Share. Don't display that key.
fn buttons(has: impl Fn(usize) -> bool) -> Result<Vec<usize>> {
    let mut result = vec![];
    for code in (0..libc::KEY_CNT).filter(|&code| has(code)) {
        match code {
            0x100..=0x109 | 0x120..=0x13f | 0x220..=0x227 | 0x2c0..=0x2e7 => result.push(code),
            167 => (),
            _ => return Err(Failure::Unavailable),
        }
    }
    if !result.iter().any(|n| (0x120..=0x13f).contains(n)) {
        return Err(Failure::Unavailable);
    }
    Ok(result)
}

fn candidate(path: &Path, unit: Unit) -> bool {
    let Some(parent) = path.ancestors().find(|p| p.join("idVendor").is_file()) else {
        return false;
    };
    if units::linux_usb(parent) != Some(unit) {
        return false;
    }
    // Avoid even opening the keyboard or touchpad sibling of a composite
    // controller. sysfs prints native words most significant first.
    let Ok(keys) = fs::read_to_string(path.join("device/capabilities/key")) else {
        return false;
    };
    let Some(words) = keys
        .split_ascii_whitespace()
        .rev()
        .map(|s| usize::from_str_radix(s, 16).ok())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let width = usize::BITS as usize;
    buttons(|k| {
        words
            .get(k / width)
            .is_some_and(|v| v & (1 << (k % width)) != 0)
    })
    .is_ok()
}

// Input tests always pass false. The separate timed rumble preview
// uses the same USB ancestry and device-number checks before any write.
fn event(unit: Unit, feedback: bool) -> Result<(File, bool)> {
    let mut selected = None;
    for entry in fs::read_dir("/sys/class/input")
        .map_err(|_| Failure::Unavailable)?
        .flatten()
    {
        let name = entry.file_name();
        if !name
            .to_string_lossy()
            .strip_prefix("event")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let Ok(path) = entry.path().canonicalize() else {
            continue;
        };
        if candidate(&path, unit) && selected.replace((name, path)).is_some() {
            return Err(Failure::Unavailable);
        }
    }
    let (name, expected) = selected.ok_or(Failure::Unavailable)?;
    let file = File::options()
        .read(true)
        .write(feedback)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(Path::new("/dev/input").join(name))
        .map_err(|e| match e.kind() {
            io::ErrorKind::PermissionDenied => Failure::Access,
            _ => Failure::Changed,
        })?;
    let meta = file.metadata().map_err(|_| Failure::Changed)?;
    let node = format!(
        "/sys/dev/char/{}:{}",
        libc::major(meta.rdev()),
        libc::minor(meta.rdev())
    );
    if !meta.file_type().is_char_device()
        || Path::new(&node).canonicalize().ok().as_ref() != Some(&expected)
        || !candidate(&expected, unit)
    {
        return Err(Failure::Changed);
    }
    let request = libc::_IOR::<libc::input_id>(E, 0x02);
    // SAFETY: EVIOCGID fills one input_id on this open file.
    unsafe {
        let mut id: libc::input_id = std::mem::zeroed();
        if libc::ioctl(file.as_raw_fd(), request, &mut id) < 0
            || (id.bustype, id.vendor, id.product) != (3, 0x1532, unit.pid)
        {
            return Err(Failure::Changed);
        }
    }
    // Require the actual bound driver below this USB parent. Its name
    // string or the VID/PID alone cannot establish axis semantics.
    let xpad = !feedback
        && expected
            .ancestors()
            .take_while(|p| !p.join("idVendor").is_file())
            .find_map(|p| p.join("driver").canonicalize().ok())
            .is_some_and(|path| path == Path::new("/sys/bus/usb/drivers/xpad"));
    Ok((file, xpad))
}

pub(in crate::catalog::gamepad) const EV_FF: u16 = 0x15;
pub(in crate::catalog::gamepad) const FF_RUMBLE: u16 = 0x50;
pub(in crate::catalog::gamepad) fn rumble(unit: Unit) -> Result<File> {
    let (file, _) = event(unit, true)?;
    if !has(
        &bitmap(&file, 0x20 + u32::from(EV_FF))?,
        usize::from(FF_RUMBLE),
    ) {
        return Err(Failure::Unavailable);
    }
    Ok(file)
}

pub(super) struct Controller {
    file: File,
    pid: u16,
    xpad: bool,
    buttons: Vec<usize>,
    axes: Vec<(u8, i32, i32)>,
    hats: Vec<u8>,
}

fn direction(x: i32, y: i32) -> Result<u8> {
    match (x, y) {
        (0, 0) => Ok(0),
        (0, -1) => Ok(1),
        (1, -1) => Ok(2),
        (1, 0) => Ok(3),
        (1, 1) => Ok(4),
        (0, 1) => Ok(5),
        (-1, 1) => Ok(6),
        (-1, 0) => Ok(7),
        (-1, -1) => Ok(8),
        _ => Err(Failure::Unavailable),
    }
}

impl Controller {
    pub(super) fn open(unit: Unit) -> Result<Self> {
        let (file, xpad) = event(unit, false)?;
        let keys = bitmap(&file, 0x21)?; // EV_KEY
        let buttons = buttons(|k| has(&keys, k))?;
        let abs = bitmap(&file, 0x23)?; // EV_ABS
        // Reject relative pointer axes (EV_REL) and touch (ABS_MT_*).
        if bitmap(&file, 0x22)?.iter().any(|&n| n != 0) || (0x2f..0x40).any(|n| has(&abs, n)) {
            return Err(Failure::Unavailable);
        }
        let mut axes = vec![];
        let mut hats = vec![];
        for code in (0..=10)
            .chain(16..=23)
            .filter(|&c| has(&abs, usize::from(c)))
        {
            let info = axis(&file, code)?;
            if info.minimum == info.maximum {
                continue;
            }
            // HAT0X..HAT3Y can also be independent analog triggers.
            if code >= 16 && info.minimum == -1 && info.maximum == 1 {
                if code % 2 == 0 && has(&abs, usize::from(code + 1)) {
                    let y = axis(&file, code + 1)?;
                    if (y.minimum, y.maximum) == (-1, 1) {
                        hats.push(code);
                        continue;
                    }
                } else if hats.contains(&(code - 1)) {
                    continue;
                }
            }
            axes.push((code, info.minimum, info.maximum));
        }
        Ok(Self {
            file,
            pid: unit.pid,
            xpad,
            buttons,
            axes,
            hats,
        })
    }

    pub(super) fn read(&mut self) -> Result<Reading> {
        let mut result = Reading::empty(self.buttons.len(), self.axes.len(), self.hats.len())?;
        let state = bitmap(&self.file, 0x18)?; // EVIOCGKEY
        for (value, &code) in result.buttons.iter_mut().zip(&self.buttons) {
            *value = has(&state, code);
        }
        for (value, &(code, min, max)) in result.axes.iter_mut().zip(&self.axes) {
            let a = axis(&self.file, code)?;
            if (a.minimum, a.maximum) != (min, max) {
                return Err(Failure::Changed);
            }
            *value = normalize(a.value.into(), a.minimum.into(), a.maximum.into())?;
        }
        for (value, &code) in result.hats.iter_mut().zip(&self.hats) {
            *value = direction(
                axis(&self.file, code)?.value,
                axis(&self.file, code + 1)?.value,
            )?;
        }
        result.mapped = super::xpad::mapped(
            self.pid,
            self.xpad,
            &self.axes,
            &self.hats,
            &self.buttons,
            &result,
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_controller_buttons_and_decline_mixed_collections() {
        let supported = |codes: &[usize]| buttons(|code| codes.contains(&code));
        assert_eq!(
            supported(&[167, 0x130, 0x132, 0x224]),
            Ok(vec![0x130, 0x132, 0x224])
        );
        assert!(supported(&[0x120, 0x2c1]).is_ok());
        for codes in [[0x110, 0x130], [30, 0x130], [0x220, 0x221]] {
            assert!(supported(&codes).is_err());
        }
        assert_eq!(direction(0, 0), Ok(0));
        assert_eq!(direction(-1, -1), Ok(8));
        assert!(direction(2, 0).is_err());
    }
}
