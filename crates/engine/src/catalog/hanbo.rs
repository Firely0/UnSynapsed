//! Hanbo AIO 240 mm (Elsa, 0F35) uses unnumbered USB interrupt reports.
//! A single handle serializes monitoring, user requests and temperature
//! delivery. Only a reviewed advanced radiator curve starts a live feed.
use super::{
    Change, Control, Readings, Value,
    system::cooling::{
        profile::{Sensor, Temperatures},
        sensors::Reader,
    },
};
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const PID: u16 = 0xf35;
mod control;
pub use control::{Mode, Part, Setting};

mod leds;
mod levels;
pub(super) use leds::{Lights, ZONES};
pub(super) use levels::Levels;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

/// The cooler can run a radiator curve and a Studio effect together.
/// The hardware worker owns both, and only opens the interrupt pipe once.
/// A late reply must invalidate *all* users until the connection is reopened.
type Channel = RefCell<Option<Hanbo>>;
thread_local! {
    static ACTIVE: RefCell<Weak<Channel>>=const{RefCell::new(Weak::new())};
}
#[derive(Clone)]
pub(super) struct Pipe(Rc<Channel>);
impl Pipe {
    fn open() -> Result<Self> {
        ACTIVE.with(|slot| {
            if let Some(chan) = slot.borrow().upgrade()
                && chan.borrow().is_some()
            {
                return Ok(Self(chan));
            }
            let chan = Rc::new(RefCell::new(Some(Hanbo::open()?)));
            slot.replace(Rc::downgrade(&chan));
            Ok(Self(chan))
        })
    }
    fn use_once<R>(&self, f: impl FnOnce(&mut Hanbo) -> Result<R>) -> Result<R> {
        let mut channel = self.0.try_borrow_mut()?;
        let result = f(channel.as_mut().context("Check the cooler connection")?);
        if result.is_err() {
            *channel = None
        }
        result
    }
}
impl Wire for Pipe {
    fn exchange(&mut self, command: u8, args: &[u8]) -> Result<[u8; 64]> {
        self.use_once(|h| h.exchange(command, args))
    }
    fn frame(&mut self, cmd: u8, args: &[u8; 62]) -> Result<()> {
        self.use_once(|h| h.frame(cmd, args))
    }
}
pub(super) trait Wire {
    fn frame(&mut self, _cmd: u8, _args: &[u8; 62]) -> Result<()> {
        bail!("No live lighting transport")
    }
    fn exchange(&mut self, command: u8, args: &[u8]) -> Result<[u8; 64]>;
}
impl Wire for Hanbo {
    fn exchange(&mut self, cmd: u8, args: &[u8]) -> Result<[u8; 64]> {
        // The transport has no sequence counter. Keep a single request
        // outstanding and discard this handle after a timeout.
        ensure!(
            matches!(
                (cmd, args),
                (1 | 0x12 | 0x20 | 0x72 | 0x16 | 0x82, [])
                    | (0x80, [0..=1, 0..=1, 0])
                    | (0xc6, [0, 0])
                    | (0x70, [0..=1, 0..=100])
                    | (0x14 | 0x22, [1, 20] | [2, 50] | [3, 80])
                    | (0xc0, [1..=125, 0, 0..=125, 0])
            ) || matches!(cmd, 0xc8 | 0x18)
                && args.len() == 11
                && args[0] == u8::from(cmd == 0x18)
                && args[1] == 0
                && args[2..].iter().all(|n| (20..=100).contains(n))
                && args[2..].windows(2).all(|a| a[0] <= a[1]),
            "Unsupported cooler request"
        );
        self.request(cmd, args)
    }
}

use anyhow::{Result, ensure};

#[cfg(target_os = "macos")]
use crate::mac::Hanbo;
#[cfg(not(target_os = "macos"))]
pub(super) struct Hanbo(hidapi::HidDevice);

#[cfg(not(target_os = "macos"))]
impl Hanbo {
    fn open() -> Result<Self> {
        let api = crate::catalog::units::usb_hid_api()?;
        let mut matches = api
            .device_list()
            .filter(|d| crate::catalog::units::hid(d))
            .filter(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == 0xf35
                    && d.interface_number() == 0
                    && matches!(d.bus_type(), hidapi::BusType::Usb)
            });
        let d = matches.next().context("Missing Hanbo control interface")?;
        ensure!(
            matches.all(|other| other.path() == d.path()),
            "Multiple Hanbo interfaces"
        );
        Ok(Self(crate::catalog::units::open_usb_hid(d, &api)?))
    }
    fn frame(&mut self, command: u8, args: &[u8]) -> Result<()> {
        ensure!(args.len() <= 62, "Invalid cooler report");
        let mut output = [0; 65];
        output[1..3].copy_from_slice(&[command, 1]);
        output[3..3 + args.len()].copy_from_slice(args);
        ensure!(
            self.0.write(&output)? == output.len(),
            "Incomplete Hanbo request"
        );
        Ok(())
    }
    fn request(&mut self, command: u8, args: &[u8]) -> Result<[u8; 64]> {
        self.frame(command, args)?;
        let mut reply = [0; 65];
        for _ in 0..5 {
            let n = self.0.read_timeout(&mut reply, 200)?;
            if n == 64 && reply[..2] == [command + 1, 2] {
                return Ok(reply[..64].try_into()?);
            }
        }
        anyhow::bail!("No matching Hanbo response")
    }
}
pub(super) fn firmware() -> Result<[u8; 4]> {
    device_version(&mut Pipe::open()?)
}

// Elsa getExtendedFirmwareVersion reads Device Info, not the separate
// pump MCU or Intretech reports. Split the packed minor and internal fields.
fn device_version(pipe: &mut impl Wire) -> Result<[u8; 4]> {
    let reply = pipe.exchange(1, &[])?;
    ensure!(
        reply[..2] == [2, 2] && reply[29..31] != [255, 255],
        "Invalid cooler firmware response"
    );
    Ok([reply[29], reply[30] >> 4, reply[30] & 15, 0])
}

fn parse(cmd: u8, reply: &[u8; 64]) -> Result<Value> {
    ensure!(
        matches!(cmd, 0x12 | 0x72) && reply[..2] == [cmd + 1, 2],
        "Wrong Hanbo response"
    );
    if cmd == 0x12 {
        ensure!(reply[2] == 1, "Pump not connected");
        ensure!(reply[5] != 255 && reply[6] < 10, "Temperature unavailable");
        let tenths = u16::from(reply[5]) * 10 + u16::from(reply[6]);
        let rpm = u16::from_be_bytes([reply[7], reply[8]]);
        ensure!(rpm != u16::MAX, "Pump tachometer unavailable");
        Ok(Value::Pump(tenths, rpm))
    } else {
        ensure!(
            reply[2] <= 100 && reply[3] <= 100,
            "Unknown Hanbo brightness scale"
        );
        Ok(Value::CoolingLights(reply[2], reply[3]))
    }
}

struct Tracking {
    saved: Setting,
    current: Setting,
    sensor: Reader,
    updated: Instant,
}
pub(super) struct Controller<T: Wire = Pipe> {
    device: T,
    allowed: Vec<(Control, Value)>,
    feed: Option<Tracking>,
    healthy: bool,
}
impl<T: Wire> Drop for Controller<T> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
impl Controller {
    pub(super) fn open() -> Result<Self> {
        Ok(Self::new(Pipe::open()?))
    }
}
impl<T: Wire> Controller<T> {
    fn new(device: T) -> Self {
        Self {
            device,
            allowed: vec![],
            feed: None,
            healthy: true,
        }
    }
    fn ask(&mut self, cmd: u8, args: &[u8]) -> Result<[u8; 64]> {
        ensure!(self.healthy, "Reopen the cooler and check its settings");
        // Brightness changes and their rollback share this command. A
        // handoff must leave the independent radiator feed usable.
        if cmd == 0x70 {
            crate::link::start_shortcut_write(PID)?;
            crate::catalog::scenes::require_device_management(PID)?;
        }
        let reply = self.device.exchange(cmd, args);
        self.healthy = reply.as_ref().is_ok_and(|r| r[..2] == [cmd + 1, 2]);
        let response = reply?;
        ensure!(self.healthy, "Wrong cooler response");
        Ok(response)
    }
    fn preset(&mut self, which: Part) -> Result<Setting> {
        let data = self.ask(which.info(), &[])?;
        let mode = which.state(&data)?;
        if mode > 0 {
            return Setting::preset(mode);
        }
        // A zero mode alone does not identify a curve. Require a complete
        // matching curve from its individual controller first.
        let (op, args) = which.curve_request();
        let curve = self.ask(op, args)?;
        which.parse(&curve)
    }
    fn read(&mut self, c: Control) -> Result<Value> {
        match c {
            Control::Pump => parse(0x12, &self.ask(0x12, &[])?),
            Control::CoolingLights => parse(0x72, &self.ask(0x72, &[])?),
            Control::Radiator => {
                let b = self.ask(0x20, &[])?;
                ensure!(b[3] == 1, "No radiator fan detected");
                let rpm = u16::from_be_bytes([b[6], b[7]]);
                ensure!(rpm < u16::MAX, "Fan tachometer unavailable");
                Ok(Value::FanSpeed(rpm))
            }
            Control::Cooler(s) => self.preset(s).map(Value::Cooler),
            _ => bail!("Wrong cooler control"),
        }
    }
    pub(super) fn readings(&mut self) -> Readings {
        self.allowed.clear();
        controls()
            .into_iter()
            .map(|c| {
                let result = self.read(c);
                if let Ok(v) = result {
                    self.allowed.push((c, v))
                }
                (c, result.map_err(|e| e.to_string()))
            })
            .collect()
    }
    fn brightness(&mut self, before: [u8; 2], next: [u8; 2]) -> Result<()> {
        ensure!(next.iter().all(|n| *n <= 100), "Invalid brightness");
        let mut expected = before;
        for i in 0..=1 {
            if before[i] == next[i] {
                continue;
            }
            expected[i] = next[i];
            let r = self.ask(0x70, &[i as u8, next[i]])?;
            if r[2..4] != expected
                || self.read(Control::CoolingLights)?
                    != Value::CoolingLights(expected[0], expected[1])
            {
                if i == 1
                    && before[0] != next[0]
                    && self.read(Control::CoolingLights)?
                        == Value::CoolingLights(next[0], before[1])
                {
                    self.ask(0x70, &[0, before[0]])?;
                    ensure!(
                        self.read(Control::CoolingLights)?
                            == Value::CoolingLights(before[0], before[1]),
                        "Read both brightness levels again"
                    );
                }
                bail!(
                    "The cooler did not confirm both brightness levels. Refresh to verify the current values."
                )
            }
        }
        Ok(())
    }
    fn send_preset(&mut self, s: Part, previous: Setting, value: Setting) -> Result<()> {
        let (op, args) = value.report(s)?;
        let r = self.ask(op, &args)?;
        ensure!(r[2] == 1, "The cooler declined this {} setting", s.label());
        let mut reported = self.preset(s)?;
        if reported == previous && previous != value {
            if !crate::TEST_SUPPORT {
                std::thread::sleep(Duration::from_millis(200));
            }
            reported = self.preset(s)?;
        }
        ensure!(
            reported == value,
            "Check the current {} setting. The cooler did not confirm the change.",
            s.label()
        );
        Ok(())
    }
    fn temperature(&mut self, expected: Setting, t: Temperatures) -> Result<()> {
        let cpu = t
            .cpu
            .context("A live CPU temperature is required for a radiator curve")?
            / 10;
        let gpu = t.gpu.unwrap_or(0) / 10;
        ensure!(
            (1..=125).contains(&cpu) && gpu <= 125,
            "Invalid system temperatures"
        );
        // Sampling can take longer than the feed interval. Check the
        // complete preset after that wait, including its custom curve.
        ensure!(
            self.preset(Part::Fan)? == expected,
            "The radiator mode changed externally"
        );
        let v = self.ask(0xc0, &[cpu as u8, 0, gpu as u8, 0])?;
        ensure!(v[2] == 1, "The cooler did not confirm system temperatures");
        Ok(())
    }
    pub(super) fn reusable(&self) -> bool {
        self.healthy && self.feed.is_some()
    }
    pub(super) fn stop(&mut self) -> Result<()> {
        if let Some(t) = self.feed.take()
            && self.preset(Part::Fan)? == t.current
        {
            self.send_preset(Part::Fan, t.current, t.saved)?;
        }
        Ok(())
    }
    pub(super) fn tick(&mut self) -> Result<()> {
        if self
            .feed
            .as_ref()
            .is_some_and(|r| r.updated.elapsed() >= Duration::from_secs(1))
        {
            let mut t = self.feed.take().unwrap();
            let sample = t.sensor.read();
            if let Err(e) = sample.and_then(|v| self.temperature(t.current, v)) {
                self.feed = Some(t);
                self.stop()
                    .context("Check radiator control. Could not restore the previous profile")?;
                return Err(e);
            }
            t.updated = Instant::now();
            self.feed = Some(t);
        }
        Ok(())
    }
    pub(super) fn apply(&mut self, c: Change) -> Result<()> {
        ensure!(
            c.pid == PID
                && c.next != c.previous
                && self.allowed.contains(&(c.control, c.previous))
                && self.read(c.control)? == c.previous,
            "Read the cooler again"
        );
        self.allowed.clear();
        match (c.control, c.previous, c.next) {
            (Control::CoolingLights, Value::CoolingLights(a, b), Value::CoolingLights(x, y)) => {
                self.brightness([a, b], [x, y])
            }
            (Control::Cooler(part), Value::Cooler(old), Value::Cooler(next)) => {
                ensure!(next.valid(part), "Invalid fan or pump profile");
                let tracking = if part == Part::Fan && next.mode == Mode::Advanced {
                    // Do not replace an unknown application's temperature feed.
                    let previous = self.feed.as_ref().filter(|t| t.current == old);
                    ensure!(
                        previous.is_some() || old.mode != Mode::Advanced,
                        "Select a built-in fan mode before starting a local curve."
                    );
                    let saved = previous.map_or(old, |t| t.saved);
                    let mut sensor = Reader::new(Sensor::Both)?;
                    self.temperature(old, sensor.read()?)?;
                    ensure!(
                        self.preset(part)? == old,
                        "The radiator mode changed externally"
                    );
                    Some(Tracking {
                        sensor,
                        updated: Instant::now(),
                        current: next,
                        saved,
                    })
                } else {
                    None
                };
                if let Err(e) = self.send_preset(part, old, next) {
                    if self.healthy && self.preset(part).ok() == Some(next) {
                        self.send_preset(part, next, old)
                            .context("Check the cooler. Could not restore the prior setting")?
                    }
                    return Err(e);
                }
                if part == Part::Fan {
                    self.feed = tracking
                }
                Ok(())
            }
            _ => bail!("This control is read only"),
        }
    }
}

pub(super) fn controls() -> [Control; 5] {
    [
        Control::Pump,
        Control::CoolingLights,
        Control::Radiator,
        Control::Cooler(Part::Fan),
        Control::Cooler(Part::Pump),
    ]
}

#[cfg(test)]
mod protocol;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cooler_version_comes_from_device_info_only() {
        struct Info([u8; 64]);
        impl Wire for Info {
            fn exchange(&mut self, cmd: u8, args: &[u8]) -> Result<[u8; 64]> {
                assert_eq!(cmd, 1);
                assert!(args.is_empty());
                Ok(self.0)
            }
        }
        let mut info = Info([0; 64]);
        info.0[..2].copy_from_slice(&[2, 2]);
        info.0[29..31].copy_from_slice(&[1, 0x23]);
        assert_eq!(device_version(&mut info).unwrap(), [1, 2, 3, 0]);
        info.0[0] = 8;
        assert!(device_version(&mut info).is_err());
    }

    #[test]
    fn interrupt_headers_and_measurements_are_checked() {
        let mut reply = [0; 64];
        reply[..9].copy_from_slice(&[0x13, 2, 1, 0, 0, 34, 7, 8, 0]);
        assert_eq!(parse(0x12, &reply).unwrap(), Value::Pump(347, 2048));
        assert!(parse(0x72, &reply).is_err());
        reply[2] = 0;
        assert!(parse(0x12, &reply).is_err());
        reply[2] = 1;
        reply[5] = 255;
        assert!(parse(0x12, &reply).is_err());
        reply[..4].copy_from_slice(&[0x73, 2, 45, 74]);
        assert_eq!(parse(0x72, &reply).unwrap(), Value::CoolingLights(45, 74));
        reply[3] = 255;
        assert!(parse(0x72, &reply).is_err());
    }
}
