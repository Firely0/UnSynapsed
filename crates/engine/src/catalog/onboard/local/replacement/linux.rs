//! Exclusive evdev delivery for a proven wheel. Forward all other controls
//! on that node through a matching uinput endpoint, including horizontal
//! scrolling. Raw HID remains a passive observer and cannot send a shortcut.
use super::super::Sample;
use super::{Listener, Plan, Result, ensure};
use crate::catalog::onboard::output::linux::Virtual;
use libc::input_event as Event;
use std::{io, os::fd::AsRawFd};
mod device;
pub use device::physical;
mod switches;
pub(super) use switches::Pad;

const KEY: u16 = 1;
const REL: u16 = 2;
const ABS: u16 = 3;
const MSC: u16 = 4;
const MEDIA_DOWN: u16 = 114;
const MEDIA_UP: u16 = 115;
const WHEEL: u16 = 8;
const WHEEL_HI: u16 = 11;

#[derive(Default)]
struct Route {
    fractional: i32,
    scan: Option<Event>,
    forwarded: Vec<Event>,
    turns: Vec<i8>,
}
impl Route {
    fn route(&mut self, plan: Plan, high_res: bool, e: Event) -> Result<bool> {
        ensure!(
            self.forwarded.len() + self.turns.len() < 512,
            "Missing Linux input frame boundary"
        );
        match (e.type_, e.code) {
            (0, 3) => anyhow::bail!("Linux dropped a wheel event. Test the wheel again."),
            (0, 0) => {
                self.scan = None;
                if !self.forwarded.is_empty() {
                    self.forwarded.push(e);
                }
                return Ok(true);
            }
            (MSC, 4) => {
                self.scan = Some(e);
                return Ok(false);
            }
            (REL, WHEEL | WHEEL_HI) if !plan.media => {
                let sign = e.value.signum() as i8;
                if self.fractional.signum() != e.value.signum() {
                    self.fractional = 0;
                }
                if plan.takes(sign) {
                    // Both codes can describe the same movement. Consume both,
                    // but count only the higher-resolution series when present.
                    if (e.code == WHEEL_HI) == high_res {
                        if high_res {
                            self.fractional = self.fractional.saturating_add(e.value);
                            if self.fractional.unsigned_abs() >= 120 {
                                self.fractional %= 120;
                                self.turns.push(sign);
                            }
                        } else {
                            self.turns.push(sign);
                        }
                    }
                    return Ok(false);
                }
            }
            (KEY, MEDIA_UP | MEDIA_DOWN) => {
                let step = if e.code == MEDIA_UP { 1 } else { -1 };
                // A kernel mapping from relative ABS_VOLUME generates a key
                // pulse whose sign is still raw. Consumer usages are logical.
                let raw = if plan.media { plan.convert(step) } else { step };
                if plan.takes(raw) {
                    self.scan = None;
                    if e.value == 1 {
                        self.turns.push(raw);
                    }
                    return Ok(false);
                }
            }
            _ => {}
        }
        if let Some(scan) = self.scan.take() {
            self.forwarded.push(scan);
        }
        self.forwarded.push(e);
        Ok(false)
    }
}

pub(in crate::catalog::onboard::local) struct Capture {
    source: device::Grab,
    plan: Plan,
    router: Route,
}
impl Capture {
    pub(in crate::catalog::onboard::local) fn open(
        pid: u16,
        plan: Plan,
        listener: &mut Listener,
    ) -> Result<Self> {
        let raw = listener.hidraw(plan.media)?;
        let source = device::Grab::open(pid, &raw, plan.media)?;
        Ok(Self {
            source,
            plan,
            router: Route::default(),
        })
    }
    pub(in crate::catalog::onboard::local) fn check(&self, sample: Sample<'_>) -> Result<()> {
        // The same hidraw report remains visible while evdev is grabbed.
        // A different reporting interface would not be covered by this grab.
        ensure!(
            !matches!(
                (self.plan.media, sample),
                (true, Sample::Pulse(_)) | (false, Sample::Media(-1 | 1))
            ),
            "The keyboard changed its wheel interface. Test replacement again."
        );
        Ok(())
    }
    pub(in crate::catalog::onboard::local) fn drain(
        &mut self,
        mut send: impl FnMut(i8) -> Result<()>,
    ) -> Result<()> {
        read_events(self.source.file.as_raw_fd(), |e| {
            if self.router.route(self.plan, self.source.high_res, e)? {
                if !self.router.forwarded.is_empty() {
                    self.source.mirror.send(&self.router.forwarded)?;
                    self.router.forwarded.clear();
                }
                for turn in self.router.turns.drain(..) {
                    send(turn)?;
                }
            }
            Ok(())
        })
    }
}

fn read_events(fd: std::os::fd::RawFd, mut receive: impl FnMut(Event) -> Result<()>) -> Result<()> {
    // SAFETY: input_event has only integer fields and the syscall
    // writes at most the byte length supplied here.
    let mut events: [Event; 64] = unsafe { std::mem::zeroed() };
    for _ in 0..4 {
        let n = unsafe { libc::read(fd, events.as_mut_ptr().cast(), size_of_val(&events)) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock {
                break;
            }
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
        ensure!(
            n > 0 && (n as usize).is_multiple_of(size_of::<Event>()),
            "Incomplete Linux input event"
        );
        for &e in &events[..n as usize / size_of::<Event>()] {
            receive(e)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const UP: Plan = Plan {
        media: false,
        directions: 1,
        reversed: false,
    };
    fn event(ty: u16, code: u16, value: i32) -> Event {
        // SAFETY: zero timestamp, and all the event fields are integers.
        let mut event: Event = unsafe { std::mem::zeroed() };
        event.type_ = ty;
        event.code = code;
        event.value = value;
        event
    }
    #[test]
    fn one_detent_consumes_both_resolutions_and_keeps_the_other_direction() -> Result<()> {
        let mut router = Route::default();
        for (code, value) in [
            (WHEEL, 1),
            (WHEEL_HI, 60),
            (WHEEL_HI, 60),
            (6, 1),
            (WHEEL, -1),
            (WHEEL_HI, -120),
        ] {
            router.route(UP, true, event(REL, code, value))?;
        }
        assert!(router.route(UP, true, event(0, 0, 0))?);
        assert_eq!(router.turns, [1]);
        assert_eq!(
            router
                .forwarded
                .iter()
                .map(|e| (e.code, e.value))
                .collect::<Vec<_>>(),
            [(6, 1), (8, -1), (11, -120), (0, 0)]
        );
        assert!(router.route(UP, true, event(0, 3, 0)).is_err());
        Ok(())
    }
    #[test]
    fn only_selected_media_pulses_and_their_scans_disappear() -> Result<()> {
        let mut router = Route::default();
        let plan = Plan {
            media: true,
            reversed: true,
            ..UP
        };
        for (code, state) in [
            (MEDIA_DOWN, 1),
            (MEDIA_DOWN, 2),
            (MEDIA_DOWN, 0),
            (MEDIA_UP, 1),
            (MEDIA_UP, 0),
            (113, 1),
        ] {
            router.route(plan, false, event(MSC, 4, 55))?;
            router.route(plan, false, event(KEY, code, state))?;
        }
        assert_eq!(router.turns, [1]);
        assert_eq!(
            router.forwarded.iter().map(|e| e.code).collect::<Vec<_>>(),
            [4, 115, 4, 115, 4, 113]
        );
        let mut raw = Route::default();
        for code in [MEDIA_UP, MEDIA_DOWN] {
            raw.route(
                Plan {
                    reversed: true,
                    ..UP
                },
                false,
                event(KEY, code, 1),
            )?;
        }
        assert_eq!(raw.turns, [1]);
        assert_eq!(raw.forwarded[0].code, MEDIA_DOWN);
        Ok(())
    }
}
