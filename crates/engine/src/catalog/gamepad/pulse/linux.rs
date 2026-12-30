//! Upload just one duration-limited FF_RUMBLE effect. A fresh ID and the
//! original file descriptor keep stop and erase scoped to this preview.
//! <https://docs.kernel.org/input/ff.html>
//! <https://github.com/torvalds/linux/blob/v6.12/include/uapi/linux/input.h>
use super::{Driver, EXPIRED, LENGTH_MS, Strength, UNAVAILABLE, Unit};
use crate::catalog::gamepad::input::linux::{EV_FF, FF_RUMBLE, rumble};
use anyhow::{Context, Result, anyhow, ensure};
use std::{fs::File, os::fd::AsRawFd};

const E: u32 = b'E' as u32;
const FF_GAIN: i16 = 0x60;
struct Output {
    file: File,
    effect: Option<u16>,
    played: bool,
}

fn effect(strength: Strength) -> libc::ff_effect {
    let magnitude = (u32::from(strength.percent()) * u32::from(u16::MAX) / 100) as u16;
    // SAFETY: ff_effect consists entirely of integers. libc exposes its
    // payload union as aligned integer storage. Write the native C layout
    // of ff_rumble_effect into the beginning of that storage.
    unsafe {
        let mut effect: libc::ff_effect = std::mem::zeroed();
        effect.type_ = FF_RUMBLE;
        effect.id = -1;
        effect.replay.length = LENGTH_MS;
        effect
            .u
            .as_mut_ptr()
            .cast::<libc::ff_rumble_effect>()
            .write(libc::ff_rumble_effect {
                strong_magnitude: magnitude,
                weak_magnitude: magnitude,
            });
        effect
    }
}

pub(super) fn open(unit: Unit, strength: Strength) -> Result<Box<dyn Driver>> {
    let file = rumble(unit).map_err(|_| anyhow!(UNAVAILABLE))?;
    let mut effect = effect(strength);
    let upload = libc::_IOW::<libc::ff_effect>(E, 0x80);
    // SAFETY: EVIOCSFF reads this effect and writes back an allocated ID.
    let rc = unsafe { libc::ioctl(file.as_raw_fd(), upload, &mut effect) };
    ensure!(rc == 0 && (0..FF_GAIN).contains(&effect.id), UNAVAILABLE);
    Ok(Box::new(Output {
        file,
        effect: Some(effect.id as u16),
        played: false,
    }))
}

fn event(id: u16, start: bool) -> libc::input_event {
    // SAFETY: integer fields only, and zero is the unused timestamp.
    let mut event: libc::input_event = unsafe { std::mem::zeroed() };
    event.type_ = EV_FF;
    event.code = id;
    event.value = i32::from(start);
    event
}
fn send(file: &File, id: u16, start: bool) -> Result<()> {
    ensure!(id < FF_GAIN as u16, UNAVAILABLE);
    let command = event(id, start);
    let len = std::mem::size_of_val(&command);
    // SAFETY: send one native input_event on the original evdev handle.
    let sent = unsafe { libc::write(file.as_raw_fd(), std::ptr::from_ref(&command).cast(), len) };
    ensure!(sent == len as isize, UNAVAILABLE);
    Ok(())
}
impl Driver for Output {
    fn pulse(&mut self, allowed: &dyn Fn() -> bool) -> Result<()> {
        let id = self.effect.context(UNAVAILABLE)?;
        ensure!(allowed(), EXPIRED);
        self.played = true;
        send(&self.file, id, true)
    }
    fn stop(&mut self) -> Result<()> {
        let Some(id) = self.effect.take() else {
            return Ok(());
        };
        let stopped = !self.played || send(&self.file, id, false).is_ok();
        let erase = libc::_IOW::<libc::c_int>(E, 0x81);
        // SAFETY: EVIOCRMFF takes the integer ID itself, not a pointer.
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), erase, libc::c_int::from(id)) };
        ensure!(rc == 0 && stopped, UNAVAILABLE);
        Ok(())
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_feedback_upload_is_an_untriggered_bounded_one_shot() {
        for (strength, magnitude) in Strength::ALL.into_iter().zip([3276, 6553, 9830]) {
            let e = effect(strength);
            assert_eq!(
                (e.type_, e.id, e.replay.length, e.replay.delay),
                (FF_RUMBLE, -1, 65, 0)
            );
            assert_eq!(
                (e.direction, e.trigger.button, e.trigger.interval),
                (0, 0, 0)
            );
            // SAFETY: the test reads the ff_rumble_effect written by effect().
            let r = unsafe { &*e.u.as_ptr().cast::<libc::ff_rumble_effect>() };
            assert_eq!(
                (r.strong_magnitude, r.weak_magnitude),
                (magnitude, magnitude)
            );
        }
        for start in [false, true] {
            let ev = event(23, start);
            assert_eq!((ev.type_, ev.code, ev.value), (0x15, 23, i32::from(start)));
        }
    }
}
