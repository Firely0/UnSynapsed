//! Kraken lighting and the Tournament Edition USB controller use paired
//! output and input reports. Lighting register references:
//! <https://github.com/openrazer/openrazer/blob/master/driver/razerkraken_driver.h>
//! <https://github.com/openrazer/openrazer/blob/master/driver/razerkraken_driver.c>
//! For 1532:0520, Synapse product 1312 selects AudioKrakenTE (interface 5).
//! Its get/setSidetoneVolume use a single RAM byte at 0x1277. The physical
//! controller's THX indicator is separate from decorative headset lighting.
//! <https://apps.razer.com/synapse/products/1312/mw/AudioKrakenTE.ff11f2fdb12390a3ddd9.js>
//! <https://github.com/openrazer/openrazer/issues/2472> (USB and HID descriptors)
//! <https://github.com/openrazer/openrazer/issues/836#issuecomment-877762693> (interface 5)
//! <https://github.com/openrazer/openrazer/issues/836#issuecomment-887771574> (0..=16)
use super::{Change, Control, Value};
use anyhow::{Context, Result, bail, ensure};
mod game;
pub(super) use game::Dimmer;
pub use game::{GameLights, game_candidate};

pub const INLINE: u16 = 0x0520;
const MONITOR: Control = Control::Sidetone(super::sidetone::Field::Inline);
const MIC_LEVEL: u16 = 0x1277;

pub(super) fn route(pid: u16) -> Option<(i32, Control)> {
    if pid == INLINE {
        return Some((5, MONITOR));
    }
    let rgb = layout(pid)?.rgb.is_some();
    Some((3, Control::Kraken { rgb }))
}

#[derive(Clone, Copy)]
struct Layout {
    mode: u16,
    rgb: Option<u16>,
}

fn layout(pid: u16) -> Option<Layout> {
    let (mode, rgb) = match pid {
        0x0501 | 0x0506 => (0x1008, None),
        0x0504 => (0x1008, Some(0x15de)),
        0x0510 | 0x0527 | 0x0560 => (0x172d, Some(0x1741)),
        _ => return None,
    };
    Some(Layout { mode, rgb })
}

trait Reports {
    fn output(&mut self, data: &[u8; 37]) -> Result<()>;
    fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize>;
}

fn settle(data: &[u8; 37]) {
    // The device needs 15 ms per written byte. Give a GET 25 ms
    // before taking its asynchronous response from the input queue.
    let delay = if data[1] == 0 {
        25
    } else {
        15 * u64::from(data[2])
    };
    std::thread::sleep(std::time::Duration::from_millis(delay));
}

#[cfg(not(target_os = "macos"))]
impl Reports for hidapi::HidDevice {
    fn output(&mut self, data: &[u8; 37]) -> Result<()> {
        let sent = self.send_output_report(data);
        settle(data);
        sent?;
        Ok(())
    }
    fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
        Ok(self.read_timeout(data, timeout)?)
    }
}

#[cfg(target_os = "macos")]
impl Reports for crate::mac::Headset {
    fn output(&mut self, data: &[u8; 37]) -> Result<()> {
        let sent = self.send(data);
        settle(data);
        sent
    }
    fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
        self.receive(data, timeout)
    }
}

// IOHID input reports are asynchronous. Keep exactly one pending reply:
// extra reports cannot be associated with a request and invalidate the session.
#[cfg(any(target_os = "macos", test))]
pub(crate) mod mailbox {
    use anyhow::{Result, bail};
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy)]
    enum State {
        Empty,
        Reply([u8; 65], usize),
        Invalid,
        Closed,
    }
    #[derive(Clone, Copy)]
    pub(crate) enum Framing {
        Legacy,
        Numbered,
        Oled,
    }
    pub(crate) struct Inbox {
        sender: usize,
        framing: Framing,
        state: Cell<State>,
    }
    impl Inbox {
        pub(crate) fn new(sender: usize, framing: Framing) -> Self {
            Self {
                sender,
                framing,
                state: Cell::new(State::Empty),
            }
        }
        pub(crate) fn close(&self) {
            self.state.set(State::Closed);
        }
        pub(crate) fn accept(&self, sender: usize, result: i32, kind: u32, id: u32, bytes: &[u8]) {
            if matches!(self.state.get(), State::Closed) {
                return;
            }
            let next = if matches!(self.state.get(), State::Empty)
                && sender == self.sender
                && result == 0
                && kind == 0
                && (1..=65).contains(&bytes.len())
                && match self.framing {
                    Framing::Legacy => id == 5 && bytes.len() == 33 && bytes[0] == 5,
                    Framing::Numbered => id == u32::from(bytes[0]),
                    Framing::Oled => id == 0 && bytes.len() == 64,
                } {
                let mut data = [0; 65];
                data[..bytes.len()].copy_from_slice(bytes);
                State::Reply(data, bytes.len())
            } else {
                State::Invalid
            };
            self.state.set(next);
        }

        pub(crate) fn receive(
            &self,
            data: &mut [u8],
            timeout: i32,
            mut pump: impl FnMut(f64) -> i32,
        ) -> Result<usize> {
            let budget = Duration::from_millis(timeout.clamp(0, 150) as u64);
            let start = Instant::now();
            let mut pumped = false;
            loop {
                match self.state.get() {
                    State::Invalid => bail!("Unexpected or duplicate headset input"),
                    State::Closed => bail!("Headset disconnected"),
                    State::Reply(reply, n) => {
                        if n > data.len() {
                            self.state.set(State::Invalid);
                            bail!("Oversized input report");
                        }
                        self.state.set(State::Empty);
                        data[..n].copy_from_slice(&reply[..n]);
                        return Ok(n);
                    }
                    State::Empty => (),
                }
                let remaining = budget.saturating_sub(start.elapsed());
                if pumped && remaining.is_zero() {
                    return Ok(0);
                }
                // Pump once even for a zero timeout to detect stale input.
                // The private run-loop mode has exactly one HID device.
                match pump(remaining.as_secs_f64()) {
                    3 => {
                        // kCFRunLoopRunTimedOut
                        if matches!(self.state.get(), State::Empty) {
                            return Ok(0);
                        }
                    }
                    4 => (), // kCFRunLoopRunHandledSource
                    _ => {
                        self.close();
                        bail!("Headset input source stopped");
                    }
                }
                pumped = true;
            }
        }
    }
}

fn request(address: u16, length: u8) -> [u8; 37] {
    let mut report = [0; 37];
    let [hi, lo] = address.to_be_bytes();
    report[..5].copy_from_slice(&[4, 0, length, hi, lo]);
    report
}

fn idle(io: &mut dyn Reports) -> Result<()> {
    ensure!(
        io.input(&mut [0; 34], 0)? == 0,
        "Unexpected headset input. Close other controllers and read again"
    );
    Ok(())
}

fn read<const N: usize>(io: &mut dyn Reports, address: u16) -> Result<[u8; N]> {
    idle(io)?;
    io.output(&request(address, N as u8))?;
    // One extra byte lets us distinguish a truncated oversized packet.
    let mut data = [0; 34];
    ensure!(
        io.input(&mut data, 150)? == 33 && data[0] == 5,
        "Missing or malformed headset reply"
    );
    Ok(data[1..=N].try_into()?)
}

fn write_request(address: u16, bytes: &[u8]) -> [u8; 37] {
    let mut report = request(address, bytes.len() as u8);
    report[1] = 0x40;
    report[5..5 + bytes.len()].copy_from_slice(bytes);
    report
}

fn write(io: &mut dyn Reports, address: u16, bytes: &[u8]) -> Result<()> {
    idle(io)?;
    crate::catalog::scenes::require_management()?;
    io.output(&write_request(address, bytes))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    mode: u8,
    colour: [u8; 4],
}

impl Layout {
    fn snapshot(self, io: &mut dyn Reports) -> Result<State> {
        // Replies have no selector or transaction ID. Require two complete,
        // identical snapshots including the hidden colour and intensity.
        let mut sample = || -> Result<State> {
            let [mode] = read(io, self.mode)?;
            let colour = match self.rgb {
                Some(address) => read(io, address)?,
                None => [0; 4],
            };
            Ok(State { mode, colour })
        };
        let state = sample()?;
        ensure!(
            state == sample()?,
            "Headset lighting is changing. Read again"
        );
        Ok(state)
    }
    fn value(self, state: State) -> Result<Value> {
        if self.rgb.is_none() {
            ensure!(state.mode <= 1, "Unknown logo mode");
            return Ok(Value::Toggle(state.mode == 1));
        }
        let [r, g, b, _] = state.colour;
        Ok(match state.mode {
            0 => Value::Effect(0, [0; 3]),
            1 => Value::Effect(1, [r, g, b]),
            0x0b => Value::Effect(2, [r, g, b]),
            5 => Value::Effect(3, [0; 3]),
            _ => bail!("Current headset effect cannot be edited safely"),
        })
    }
}

pub(super) struct Session {
    pub(super) pid: u16,
    io: Option<Box<dyn Reports>>,
    unit: Option<super::units::Unit>,
    initial: Option<Reading>,
}

#[derive(Clone, Copy)]
enum Reading {
    Lighting(State),
    Monitor(u8),
}

// Volume zero turns off monitoring without muting the microphone.
fn sidetone(io: &mut dyn Reports) -> Result<u8> {
    let [level] = read(io, MIC_LEVEL)?;
    ensure!(
        level <= 16 && read::<1>(io, MIC_LEVEL)? == [level],
        "Unexpected or changing microphone monitor level"
    );
    idle(io)?;
    Ok(level)
}
pub(super) fn open(pid: u16) -> Result<(Session, super::Readings)> {
    game::check_idle(pid, super::units::selected())?;
    snapshot(pid, open_device(pid)?)
}

fn open_device(pid: u16) -> Result<Box<dyn Reports>> {
    let (interface, _) = route(pid).context("Unknown Kraken interface")?;
    #[cfg(not(target_os = "macos"))]
    let io = Box::new(super::audio::open_usb(pid, interface)?);
    #[cfg(target_os = "macos")]
    let io = Box::new(crate::mac::Headset::open(pid, interface)?);
    Ok(io)
}
fn snapshot(pid: u16, mut io: Box<dyn Reports>) -> Result<(Session, super::Readings)> {
    let (_, control) = route(pid).context("Unknown Kraken interface")?;
    let (initial, value) = if pid == INLINE {
        let level = sidetone(&mut *io).context("Read the USB audio controller's sidetone")?;
        (
            Some(Reading::Monitor(level)),
            Ok(Value::MonitorLevel(level)),
        )
    } else {
        let layout = layout(pid).context("No headset lighting on this connection")?;
        let light = layout.snapshot(&mut *io);
        (
            light.as_ref().ok().copied().map(Reading::Lighting),
            light.and_then(|v| layout.value(v)),
        )
    };
    Ok((
        Session {
            pid,
            io: Some(io),
            unit: super::units::selected(),
            initial,
        },
        vec![(control, value.map_err(|e| format!("{e:#}")))],
    ))
}

impl Session {
    fn change_monitor(mut self, start: u8, change: Change) -> Result<()> {
        let Value::MonitorLevel(next @ 0..=16) = change.next else {
            bail!("Unsupported sidetone level")
        };
        let io = self
            .io
            .as_deref_mut()
            .context("Read headset controls again")?;
        ensure!(
            self.pid == INLINE
                && change.pid == self.pid
                && change.control == MONITOR
                && change.previous == Value::MonitorLevel(start)
                && start != next
                && sidetone(io)? == start,
            "Microphone monitoring changed. Refresh the device."
        );
        // A failed transfer may have reached the controller. Read back on
        // the same handle before reporting success or failure. Never resend.
        let sent = io.output(&write_request(MIC_LEVEL, &[next]));
        let actual = sidetone(io).context("Sidetone may have changed. Refresh the controller.")?;
        if actual != next {
            sent.context("Sidetone write failed. Refresh the controller.")?;
            bail!("The controller did not confirm the requested sidetone.");
        }
        Ok(())
    }
    pub(super) fn apply(mut self, change: Change) -> Result<()> {
        let initial = match self.initial.context("Read headset controls again")? {
            Reading::Monitor(level) => return self.change_monitor(level, change),
            Reading::Lighting(state) => state,
        };
        let layout = layout(self.pid).context("No headset lighting on this connection")?;
        let control = Control::Kraken {
            rgb: layout.rgb.is_some(),
        };
        ensure!(
            self.pid == change.pid
                && change.control == control
                && change.previous == layout.value(initial)?
                && change.previous != change.next,
            "Read headset lighting again"
        );
        let mut expected = initial;
        expected.mode = match (layout.rgb, change.next) {
            (None, Value::Toggle(on)) => u8::from(on),
            (Some(_), Value::Effect(0, [0, 0, 0])) => 0,
            (Some(_), Value::Effect(3, [0, 0, 0])) => 5,
            (Some(_), Value::Effect(id @ (1 | 2), rgb)) => {
                expected.colour[..3].copy_from_slice(&rgb);
                if id == 1 { 1 } else { 0x0b }
            }
            _ => bail!("Unsupported headset effect"),
        };
        game::check_idle(self.pid, self.unit)?;
        // Interrupt reports carry no transaction ID. An editor displaying
        // a game's original color must drop its handle during playback to
        // avoid holding a queue of replies to the other handle's requests.
        if self.io.is_none() {
            let unit = self.unit.context("Read headset lighting again")?;
            ensure!(
                super::units::selected() == Some(unit)
                    && super::scenes::same_arrival(self.pid, Some(unit)),
                "The headset changed"
            );
            self.io = Some(game::open_selected(unit)?);
        }
        let io = self
            .io
            .as_deref_mut()
            .context("Read headset lighting again")?;
        ensure!(
            layout.snapshot(io)? == initial,
            "Headset lighting changed. Read again"
        );
        if let Some(address) = layout.rgb
            && expected.colour != initial.colour
        {
            // Only RGB is written. The fourth byte belongs to the firmware.
            write(io, address, &expected.colour[..3])?;
            let after = layout
                .snapshot(io)
                .context("Colour may have changed. Read again")?;
            ensure!(
                after.colour == expected.colour && after.mode == initial.mode,
                "Colour verification failed. Stopped before changing mode"
            );
        }
        // The device applies the selected effect after the RGB transfer,
        // including when only the colour of the current effect changed.
        write(io, layout.mode, &[expected.mode])
            .context("Lighting may have changed. Read again")?;
        ensure!(
            layout.snapshot(io)? == expected,
            "Headset lighting verification failed"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::mailbox::{Framing, Inbox};
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    #[test]
    fn unnumbered_oled_input_does_not_relax_the_numbered_report_checks() {
        for (mode, id, ok) in [
            (Framing::Oled, 0, true),
            (Framing::Oled, 4, false),
            (Framing::Numbered, 0, false),
            (Framing::Numbered, 4, true),
        ] {
            let inbox = Inbox::new(12, mode);
            let mut data = [0; 64];
            let mut packet = [0; 64];
            packet[0] = 4;
            inbox.accept(12, 0, 0, id, &packet);
            let received = inbox.receive(&mut data, 0, |_| 3);
            assert_eq!(received.is_ok(), ok);
            if ok {
                assert_eq!(data, packet);
            }
        }
    }

    #[test]
    fn input_mailbox_pumps_even_when_checking_for_stale_replies() {
        let inbox = Inbox::new(123, Framing::Legacy);
        let mut data = [0; 34];
        let mut packet = [5; 33];
        packet[1] = 0x0b;
        let n = inbox
            .receive(&mut data, 0, |seconds| {
                assert_eq!(seconds, 0.);
                inbox.accept(123, 0, 0, 5, &packet);
                4
            })
            .unwrap();
        assert_eq!(n, 33);
        assert_eq!(&data[..n], &packet);
        assert_eq!(inbox.receive(&mut data, 0, |_| 4).unwrap(), 0);
        assert_eq!(
            inbox
                .receive(&mut data, 900, |seconds| {
                    assert!((0.0..=0.150).contains(&seconds));
                    3
                })
                .unwrap(),
            0
        );
        let n = inbox
            .receive(&mut data, 150, |_| {
                inbox.accept(123, 0, 0, 5, &packet);
                3
            })
            .unwrap();
        assert_eq!(n, 33);
    }

    #[test]
    fn input_mailbox_rejects_foreign_malformed_or_duplicate_replies() {
        for i in 0..8 {
            let inbox = Inbox::new(123, Framing::Legacy);
            match i {
                0 => inbox.accept(999, 0, 0, 5, &[5; 33]),
                1 => inbox.accept(123, -1, 0, 5, &[5; 33]),
                2 => inbox.accept(123, 0, 1, 5, &[5; 33]),
                3 => inbox.accept(123, 0, 0, 4, &[5; 33]),
                4 => inbox.accept(123, 0, 0, 5, &[4; 33]),
                5 => inbox.accept(123, 0, 0, 5, &[5; 32]),
                6 => inbox.accept(123, 0, 0, 5, &[5; 34]),
                _ => {
                    inbox.accept(123, 0, 0, 5, &[5; 33]);
                    inbox.accept(123, 0, 0, 5, &[5; 33]);
                }
            }
            assert!(inbox.receive(&mut [0; 34], 0, |_| unreachable!()).is_err());
            inbox.accept(123, 0, 0, 5, &[5; 33]);
            assert!(inbox.receive(&mut [0; 34], 0, |_| unreachable!()).is_err());
        }
    }

    #[test]
    fn disconnect_and_run_loop_shutdown_discard_pending_input() {
        for reason in [1, 2, 4] {
            let inbox = Inbox::new(123, Framing::Legacy);
            let result = inbox.receive(&mut [0; 34], 150, |_| {
                inbox.accept(123, 0, 0, 5, &[5; 33]);
                if reason == 4 {
                    inbox.close();
                }
                reason
            });
            assert!(result.is_err());
            inbox.close();
            inbox.accept(123, 0, 0, 5, &[5; 33]);
            assert!(inbox.receive(&mut [0; 34], 0, |_| unreachable!()).is_err());
        }
    }

    type Writes = Rc<RefCell<Vec<Vec<u8>>>>;
    struct Device {
        mode: u16,
        rgb: Option<u16>,
        current: State,
        writes: Writes,
        pending: Option<[u8; 33]>,
        ignore_writes: bool,
        handoff: Option<(usize, Arc<AtomicBool>)>,
    }

    impl Reports for Device {
        fn output(&mut self, data: &[u8; 37]) -> Result<()> {
            let address = u16::from_be_bytes([data[3], data[4]]);
            let length = usize::from(data[2]);
            assert_eq!(data[0], 4);
            assert!(data[5 + length..].iter().all(|v| *v == 0));
            let is_mode = address == self.mode;
            assert!(is_mode || Some(address) == self.rgb);
            match data[1] {
                0 => {
                    assert_eq!(length, if is_mode { 1 } else { 4 });
                    let mut reply = [0; 33];
                    reply[0] = 5;
                    if is_mode {
                        reply[1] = self.current.mode;
                    } else {
                        reply[1..5].copy_from_slice(&self.current.colour);
                    }
                    self.pending = Some(reply);
                }
                0x40 => {
                    assert_eq!(length, if is_mode { 1 } else { 3 });
                    self.writes.borrow_mut().push(data[..5 + length].to_vec());
                    if !self.ignore_writes {
                        if is_mode {
                            self.current.mode = data[5];
                        } else {
                            self.current.colour[..3].copy_from_slice(&data[5..8]);
                        }
                    }
                }
                _ => panic!("unexpected memory destination"),
            }
            Ok(())
        }
        fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
            if let Some(reply) = self.pending.take() {
                if let Some((after, flag)) = &self.handoff
                    && self.writes.borrow().len() == *after
                {
                    flag.store(true, Ordering::Release);
                }
                data[..33].copy_from_slice(&reply);
                return Ok(33);
            }
            assert_eq!(timeout, 0);
            Ok(0)
        }
    }

    fn setup(pid: u16) -> Device {
        let (mode, rgb) = match pid {
            0x501 | 0x506 => (0x1008, None),
            0x504 => (0x1008, Some(0x15de)),
            0x510 | 0x527 | 0x560 => (0x172d, Some(0x1741)),
            _ => panic!("No lighting on this model"),
        };
        Device {
            mode,
            rgb,
            current: State {
                mode: 0,
                colour: if rgb.is_some() {
                    [11, 12, 13, 99]
                } else {
                    [0; 4]
                },
            },
            writes: Writes::default(),
            pending: None,
            ignore_writes: false,
            handoff: None,
        }
    }

    fn apply(pid: u16, device: Device, next: Value) -> Result<()> {
        let initial = setup(pid).current;
        let control = Control::Kraken {
            rgb: device.rgb.is_some(),
        };
        assert_eq!(super::super::PRODUCTS[&pid].controls[0], control);
        let previous = layout(pid).unwrap().value(initial)?;
        Session {
            pid,
            io: Some(Box::new(device)),
            unit: Some(crate::catalog::units::Unit::new(pid, b"editor", 1)),
            initial: Some(Reading::Lighting(initial)),
        }
        .apply(Change {
            pid,
            control,
            previous,
            next,
        })
    }

    #[test]
    fn lighting_handoff_cancels_the_next_kraken_register_write() {
        for done in [0, 1] {
            let blocked = Arc::<AtomicBool>::default();
            let mut device = setup(0x504);
            let writes = device.writes.clone();
            device.handoff = Some((done, blocked.clone()));
            let result = crate::catalog::scenes::with_management(&blocked, || {
                apply(0x504, device, Value::Effect(1, [42; 3]))
            });
            assert!(blocked.load(Ordering::Acquire));
            assert_eq!(writes.borrow().len(), done);
            assert!(result.is_err());
        }
    }

    #[derive(Default, Clone)]
    struct Inline {
        level: Rc<Cell<u8>>,
        writes: Writes,
        reads: Rc<Cell<usize>>,
        pending: Option<u8>,
        ignore: bool,
        lost_ack: bool,
    }
    impl Reports for Inline {
        fn output(&mut self, data: &[u8; 37]) -> Result<()> {
            assert!(self.pending.is_none());
            assert!(data[6..].iter().all(|&v| v == 0));
            match data[..6] {
                [4, 0, 1, 0x12, 0x77, 0] => {
                    self.reads.set(self.reads.get() + 1);
                    self.pending = Some(self.level.get());
                }
                [4, 0x40, 1, 0x12, 0x77, level @ 0..=16] => {
                    self.writes.borrow_mut().push(data[..6].to_vec());
                    if !self.ignore {
                        self.level.set(level);
                    }
                    ensure!(!self.lost_ack, "USB timeout");
                }
                _ => panic!("Unexpected TE request {data:?}"),
            }
            Ok(())
        }
        fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
            if let Some(level) = self.pending.take() {
                data[..2].copy_from_slice(&[5, level]);
                return Ok(33);
            }
            assert_eq!(timeout, 0);
            Ok(0)
        }
    }

    #[test]
    fn tournament_edition_routes_only_the_usb_controller_monitor() {
        let p = &super::super::PRODUCTS[&INLINE];
        assert_eq!(p.connection_id(), "USB 1532:0520");
        assert!(p.name.contains("Kraken Tournament Edition 2019"));
        assert!(p.name.contains("USB Audio Controller"));
        for alias in [
            "kraken te",
            "razer usb audio controller",
            "rz04-0205",
            "game/chat balance",
        ] {
            assert!(p.matches_setting(alias));
        }
        assert_eq!(p.interface, Some(5));
        assert_eq!(p.controls, [MONITOR]);
        assert!(layout(INLINE).is_none());
        assert!(!p.tabs().contains(&"Lighting"));
        assert!(p.tabs().contains(&"Mic"));
        assert_eq!(MONITOR.tab_for(INLINE), "Mic");
        assert_eq!(p.model, INLINE);
        for raw in 0..=16 {
            use super::super::sidetone::{display, raw as level};
            assert_eq!(level(INLINE, display(INLINE, raw)), Some(raw));
        }
    }

    #[test]
    fn inline_monitor_only_writes_one_verified_ram_byte() -> Result<()> {
        for (old, requested, ignored, ok) in [
            (8, 0, false, true),
            (0, 16, false, true),
            (8, 17, false, false),
            (7, 10, false, false),
            (8, 8, false, false),
            (8, 10, true, false),
        ] {
            let device = Inline {
                ignore: ignored,
                ..Default::default()
            };
            let before = if old == 0 { 0 } else { 8 };
            device.level.set(before);
            let (session, rows) = snapshot(INLINE, Box::new(device.clone()))?;
            assert_eq!(rows, [(MONITOR, Ok(Value::MonitorLevel(before)))]);
            assert!(device.writes.borrow().is_empty());
            let change = Change {
                pid: INLINE,
                control: MONITOR,
                previous: Value::MonitorLevel(old),
                next: Value::MonitorLevel(requested),
            };
            assert_eq!(session.apply(change).is_ok(), ok);
            if ok || ignored {
                assert_eq!(*device.writes.borrow(), [[4, 64, 1, 0x12, 0x77, requested]]);
                assert_eq!(device.reads.get(), 6);
            } else {
                assert!(device.writes.borrow().is_empty());
            }
        }
        let dev = Inline::default();
        dev.level.set(17);
        assert!(snapshot(INLINE, Box::new(dev)).is_err());
        Ok(())
    }

    #[test]
    fn inline_monitor_rechecks_identity_control_and_live_baseline() -> Result<()> {
        let change = Change {
            pid: INLINE,
            control: MONITOR,
            previous: Value::MonitorLevel(0),
            next: Value::MonitorLevel(8),
        };
        let device = Inline::default();
        for invalid in [
            Change {
                pid: 0x527,
                ..change
            },
            Change {
                control: Control::Kraken { rgb: true },
                ..change
            },
            Change {
                next: Value::Toggle(true),
                ..change
            },
        ] {
            let (session, _) = snapshot(INLINE, Box::new(device.clone()))?;
            assert!(session.apply(invalid).is_err());
        }
        let (session, _) = snapshot(INLINE, Box::new(device.clone()))?;
        device.level.set(9);
        assert!(session.apply(change).is_err());
        assert!(device.writes.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn inline_monitor_rejects_malformed_changing_and_pending_input() {
        struct Reply {
            requests: usize,
            length: usize,
            id: u8,
            level: u8,
        }
        impl Reports for Reply {
            fn output(&mut self, data: &[u8; 37]) -> Result<()> {
                assert_eq!(data[..5], [4, 0, 1, 0x12, 0x77]);
                self.requests += 1;
                Ok(())
            }
            fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
                if timeout == 0 {
                    return Ok(0);
                }
                if self.requests == 1 {
                    data[..2].copy_from_slice(&[5, 8]);
                    return Ok(33);
                }
                data[..2].copy_from_slice(&[self.id, self.level]);
                Ok(self.length)
            }
        }
        for (length, id, level) in [(33, 8, 8), (0, 5, 8), (32, 5, 8), (34, 5, 8), (33, 5, 9)] {
            let reply = Reply {
                requests: 0,
                length,
                id,
                level,
            };
            assert!(snapshot(INLINE, Box::new(reply)).is_err());
        }
        let stale = Inline {
            pending: Some(8),
            ..Default::default()
        };
        assert!(snapshot(INLINE, Box::new(stale.clone())).is_err());
        assert_eq!(stale.reads.get(), 0);
        assert!(stale.writes.borrow().is_empty());
    }

    #[test]
    fn lost_monitor_ack_requires_a_fresh_read_and_never_repeats_the_write() -> Result<()> {
        for ignore in [true, false] {
            let device = Inline {
                ignore,
                lost_ack: true,
                ..Default::default()
            };
            device.level.set(12);
            let (session, _) = snapshot(INLINE, Box::new(device.clone()))?;
            let change = Change {
                pid: INLINE,
                control: MONITOR,
                previous: Value::MonitorLevel(12),
                next: Value::MonitorLevel(5),
            };
            assert_eq!(session.apply(change).is_ok(), !ignore);
            assert_eq!(device.writes.borrow().len(), 1);
            assert_eq!(device.reads.get(), 6);
            if !ignore {
                let (fresh, _) = snapshot(INLINE, Box::new(device.clone()))?;
                fresh.apply(Change {
                    previous: change.next,
                    next: change.previous,
                    ..change
                })?;
                assert_eq!(device.level.get(), 12);
                assert_eq!(device.writes.borrow().len(), 2);
                assert_eq!(device.reads.get(), 12);
            }
        }
        Ok(())
    }

    #[test]
    fn headset_protocol_uses_only_the_listed_led_addresses() {
        assert!(layout(0x519).is_none());
        for pid in [0x501, 0x506] {
            let dev = setup(pid);
            let writes = dev.writes.clone();
            apply(pid, dev, Value::Toggle(true)).unwrap();
            assert_eq!(*writes.borrow(), [[4, 0x40, 1, 0x10, 8, 1]]);
            assert!(apply(pid, setup(pid), Value::Effect(1, [12; 3])).is_err());
        }
        for pid in [0x504, 0x510, 0x527, 0x560] {
            for (id, bits) in [(1, 1), (2, 0x0b), (3, 5)] {
                let dev = setup(pid);
                let writes = dev.writes.clone();
                let rgb = if id == 3 { [0; 3] } else { [44, 55, 66] };
                apply(pid, dev, Value::Effect(id, rgb)).unwrap();
                let writes = writes.borrow();
                if id != 3 {
                    assert_eq!(writes[0][5..], rgb);
                }
                assert_eq!(writes.len(), if id == 3 { 1 } else { 2 });
                assert_eq!(writes.last().unwrap()[5], bits);
            }
        }
    }

    #[test]
    fn colour_edits_preserve_intensity_and_reselect_the_existing_effect() {
        let pid = 0x504;
        let mut dev = setup(pid);
        dev.current.mode = 1;
        let writes = dev.writes.clone();
        let initial = dev.current;
        let mut session = super::super::Session(
            None,
            Some(super::super::SpecialSession::Kraken(Session {
                pid,
                io: Some(Box::new(dev)),
                unit: Some(crate::catalog::units::Unit::new(pid, b"editor", 1)),
                initial: Some(Reading::Lighting(initial)),
            })),
            None,
            None,
        );
        let change = Change {
            pid,
            control: Control::Kraken { rgb: true },
            previous: Value::Effect(1, [11, 12, 13]),
            next: Value::Effect(1, [55, 77, 99]),
        };
        session.apply(change).unwrap();
        assert!(session.apply(change).is_err());
        assert_eq!(
            *writes.borrow(),
            [
                vec![4, 0x40, 3, 0x15, 0xde, 55, 77, 99],
                vec![4, 0x40, 1, 0x10, 8, 1],
            ]
        );
    }

    #[test]
    fn reject_short_oversized_and_unrelated_input_reports() {
        struct Broken(u8, usize);
        impl Reports for Broken {
            fn output(&mut self, data: &[u8; 37]) -> Result<()> {
                assert_eq!(data[..5], [4, 0, 1, 0x17, 0x2d]);
                Ok(())
            }
            fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
                data[0] = self.0;
                Ok(if timeout == 0 { 0 } else { self.1 })
            }
        }
        for mut io in [Broken(4, 33), Broken(5, 0), Broken(5, 32), Broken(5, 34)] {
            assert!(layout(0x527).unwrap().snapshot(&mut io).is_err());
        }
    }

    #[test]
    fn headset_rejects_stale_or_unsupported_states_and_stops_after_failed_write() {
        let pid = 0x527;
        let next = Value::Effect(2, [52; 3]);
        for i in 0..5 {
            let mut dev = setup(pid);
            let writes = dev.writes.clone();
            let mut value = next;
            match i {
                0 => dev.pending = Some([0; 33]),
                1 => dev.current.colour[3] += 1,
                2 => dev.current.mode = 0x19,
                3 => value = Value::Effect(8, [0; 3]),
                _ => dev.ignore_writes = true,
            }
            assert!(apply(pid, dev, value).is_err());
            assert_eq!(writes.borrow().len(), usize::from(i == 4));
        }
    }
}
