//! Kraken V3 Pro's NXP controller is a USB serial child. AudioNXPDevice
//! selects the attached headset (2), never the receiver's own memory (4).
//! Only the read and edit operations below can reach the serial port.
use super::{
    Change, Control, Readings, Value, microphone,
    presets::Palette,
    serial,
    sound::{self, Setting::*},
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Write};
mod game;
mod protocol;
pub(super) use game::Dimmer;
pub use game::GameLights;
use protocol::{Board, Query};

pub fn known(pid: u16) -> bool {
    matches!(pid, 0x52c | 0x52d)
}
pub(super) fn controls(pid: u16) -> Vec<Control> {
    if !known(pid) {
        return vec![];
    }
    let mut out = vec![Control::Battery(0), Control::NxpLight];
    out.extend([Light, Haptic, Sidetone, SideLevel, Power, Timeout].map(Control::Sound));
    if microphone::supported(pid) {
        out.extend(microphone::controls());
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Effect {
    Off,
    Static([u8; 3]),
    Breathing(Palette),
    Spectrum,
    Meter(u8),
    Frame([u8; 3], [u8; 3]),
}
impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Static(_) => "Static",
            Self::Breathing(_) => "Breathing",
            Self::Spectrum => "Spectrum Cycling",
            Self::Meter(_) => "Audio Meter",
            Self::Frame(..) => "Left and right",
        }
    }
    pub fn imported(v: Value) -> Option<Self> {
        use super::presets::Preset;
        match v {
            Value::Effect(0, _) => Some(Self::Off),
            Value::Effect(1, c) => Some(Self::Static(c)),
            Value::Effect(2, c) => Some(Self::Breathing(Palette::Single(c))),
            Value::Preset(Preset::Breathing(p)) => Some(Self::Breathing(p)),
            Value::Effect(3, _) => Some(Self::Spectrum),
            _ => None,
        }
    }
    fn payload(self) -> [u8; 9] {
        let mut packet = [0; 9];
        let (op, palette) = match self {
            Self::Off => (0, Palette::Random),
            Self::Static(c) => (1, Palette::Single(c)),
            Self::Breathing(p) => (2, p),
            Self::Spectrum => (3, Palette::Random),
            Self::Meter(n) => {
                packet[8] = n;
                (4, Palette::Random)
            }
            Self::Frame(a, b) => (8, Palette::Pair(a, b)),
        };
        packet[0] = op;
        let (a, b) = palette.colors();
        for (i, color) in a.into_iter().chain(b).enumerate() {
            packet[1] += 1;
            packet[2 + i * 3..5 + i * 3].copy_from_slice(&color);
        }
        packet
    }
    fn decode(data: &[u8]) -> Result<Self> {
        let &[effect, n, r, g, b, x, y, z, meter, ..] = data else {
            bail!("Incomplete lighting response")
        };
        let palette = match n {
            0 => Palette::Random,
            1 => Palette::Single([r, g, b]),
            2 => Palette::Pair([r, g, b], [x, y, z]),
            _ => bail!("Unknown color count"),
        };
        Ok(match (effect, palette) {
            (0, _) => Self::Off,
            (1, Palette::Single(c)) => Self::Static(c),
            (1, Palette::Pair(a, b)) if a == b => Self::Static(a),
            (2, p) => Self::Breathing(p),
            (3, _) => Self::Spectrum,
            (4, _) => Self::Meter(meter),
            (8, Palette::Pair(a, b)) => Self::Frame(a, b),
            _ => bail!("Unknown headset lighting format"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Battery(u8, bool),
    Intensity(bool, u8),
    Monitor(bool, u8),
    Idle(bool, u16),
    Level(u8),
    Color(Effect),
}
impl State {
    fn query(c: Control) -> Result<Query> {
        Ok(match c {
            Control::Battery(0) => Query::Battery,
            Control::Sound(Haptic) => Query::Intensity,
            Control::Sound(Sidetone | SideLevel) => Query::Monitor,
            Control::Sound(Power | Timeout) => Query::Idle,
            Control::Sound(Light) => Query::Level,
            Control::NxpLight => Query::Color,
            _ => bail!("Invalid headset control"),
        })
    }
    fn decode(q: Query, data: &[u8]) -> Result<Self> {
        Ok(match (q, data) {
            (Query::Battery, [s @ 1..=6, _, _, n @ 0..=100, ..]) => Self::Battery(*n, *s == 5),
            (Query::Intensity, [on @ 0..=1, n @ 1..=3, ..]) => Self::Intensity(*on == 1, *n),
            (Query::Monitor, [on @ 0..=1, n @ 0..=4, ..]) => Self::Monitor(*on == 1, *n),
            (Query::Idle, [on @ 0..=1, lo, hi, ..]) => {
                let n = u16::from_le_bytes([*lo, *hi]);
                ensure!(sound::valid_time(n), "Out-of-range silence timer");
                Self::Idle(*on == 1, n)
            }
            (Query::Level, [n, ..]) => Self::Level(*n),
            (Query::Color, _) => Self::Color(Effect::decode(data)?),
            _ => bail!("Unrecognized headset setting"),
        })
    }
    fn show(self, control: Control) -> Result<Value> {
        Ok(match (self, control) {
            (Self::Battery(n, on), Control::Battery(0)) => {
                Value::Battery(n, crate::catalog::Charge::Known(on))
            }
            (Self::Intensity(enabled, level), Control::Sound(Haptic)) => {
                Value::Haptics { enabled, level }
            }
            (Self::Monitor(on, _), Control::Sound(Sidetone))
            | (Self::Idle(on, _), Control::Sound(Power)) => Value::Toggle(on),
            (Self::Monitor(_, n), Control::Sound(SideLevel)) => Value::MonitorLevel(n),
            (Self::Idle(_, sec), Control::Sound(Timeout)) => Value::Sleep(sec),
            (Self::Level(n), Control::Sound(Light)) => Value::Brightness(n),
            (Self::Color(fx), Control::NxpLight) => Value::NxpLight(fx),
            _ => bail!("Wrong headset setting"),
        })
    }
    fn patch(self, c: Change) -> Result<Self> {
        ensure!(
            self.show(c.control)? == c.previous && c.previous != c.next,
            "Refresh the headset first"
        );
        Ok(match (self, c.control, c.next) {
            (
                Self::Intensity(..),
                Control::Sound(Haptic),
                Value::Haptics {
                    enabled,
                    level: level @ 1..=3,
                },
            ) => Self::Intensity(enabled, level),
            (Self::Monitor(_, n), Control::Sound(Sidetone), Value::Toggle(on)) => {
                Self::Monitor(on, n)
            }
            (Self::Monitor(on, _), Control::Sound(SideLevel), Value::MonitorLevel(n @ 0..=4)) => {
                Self::Monitor(on, n)
            }
            (Self::Idle(_, sec), Control::Sound(Power), Value::Toggle(on)) => Self::Idle(on, sec),
            (Self::Idle(on, _), Control::Sound(Timeout), Value::Sleep(n))
                if sound::valid_time(n) =>
            {
                Self::Idle(on, n)
            }
            (Self::Level(_), Control::Sound(Light), Value::Brightness(n)) => Self::Level(n),
            (Self::Color(_), Control::NxpLight, Value::NxpLight(n)) => {
                // Other interval bytes may be present on the device. Only
                // the default 250 ms period is offered for a new write.
                if let Effect::Meter(period) = n {
                    ensure!(period == 1, "Unsupported audio meter interval");
                }
                Self::Color(n)
            }
            _ => bail!("Unsupported headset change"),
        })
    }
    fn payload(self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Battery(..) => bail!("Read-only battery"),
            Self::Intensity(on, n) | Self::Monitor(on, n) => vec![u8::from(on), n],
            Self::Idle(on, n) => {
                let [lo, hi] = n.to_le_bytes();
                vec![u8::from(on), lo, hi]
            }
            Self::Level(n) => vec![n],
            Self::Color(v) => v.payload().into(),
        })
    }
}

struct Headset {
    serial: Vec<u8>,
    values: Vec<(Query, State)>,
}
impl Headset {
    fn inspect(port: &mut (impl Read + Write), pid: u16) -> Result<(Self, Readings)> {
        let mut board = Board(port);
        let serial = board.identify()?;
        let mut values = Vec::new();
        let mut rows = Vec::new();
        for c in controls(pid) {
            let Ok(q) = State::query(c) else {
                continue;
            };
            let value = if let Some(&(_, v)) = values.iter().find(|(k, _)| *k == q) {
                Ok(v)
            } else {
                let v = board.read(q);
                if let Ok(v) = v {
                    values.push((q, v));
                }
                v
            };
            rows.push((
                c,
                value.and_then(|v| v.show(c)).map_err(|e| format!("{e:#}")),
            ));
        }
        Ok((Self { serial, values }, rows))
    }
    fn change(&self, port: &mut (impl Read + Write), c: Change) -> Result<()> {
        let q = State::query(c.control)?;
        let &(_, before) = self
            .values
            .iter()
            .find(|(k, _)| *k == q)
            .context("Read the headset first")?;
        let after = before.patch(c)?;
        let mut board = Board(port);
        ensure!(board.identify()? == self.serial, "The headset changed");
        ensure!(
            board.read(q)? == before,
            "The headset setting changed. Refresh first"
        );
        board.write(q, after)?;
        ensure!(
            board.read(q)? == after,
            "Headset change was not confirmed. Refresh before retrying"
        );
        Ok(())
    }
}

pub(super) struct Session {
    pub(super) pid: u16,
    headset: Option<Headset>,
    mic: Option<microphone::Session>,
}
pub(super) fn open(pid: u16) -> Result<(Session, Readings)> {
    ensure!(known(pid), "Wrong headset");
    let mut session = Session {
        pid,
        headset: None,
        mic: None,
    };
    let mut readings = match serial::with(pid, |p| Headset::inspect(p, pid)) {
        Ok((s, rows)) => {
            session.headset = Some(s);
            rows
        }
        Err(e) => controls(pid)
            .into_iter()
            .filter(|&c| State::query(c).is_ok())
            .map(|c| (c, Err(format!("Headset controls unavailable. {e:#}"))))
            .collect(),
    };
    if microphone::supported(pid) {
        match microphone::open(pid) {
            Ok((s, rows)) => {
                session.mic = Some(s);
                readings.extend(rows);
            }
            Err(e) => readings.extend(microphone::controls().map(|c| (c, Err(format!("{e:#}"))))),
        }
    }
    Ok((session, readings))
}
impl Session {
    pub(super) fn apply(self, c: Change) -> Result<()> {
        ensure!(self.pid == c.pid && known(self.pid), "Wrong headset");
        if microphone::controls().contains(&c.control) {
            return self.mic.context("Read the microphone first")?.apply(c);
        }
        let headset = self.headset.context("Read the headset first")?;
        serial::with(self.pid, |p| headset.change(p, c))
    }
}
pub(super) fn online(pid: u16) -> Result<bool> {
    ensure!(known(pid), "Wrong headset");
    serial::with(pid, |p| Board(p).online())
}
pub(super) fn battery(pid: u16) -> Result<(u8, bool)> {
    ensure!(known(pid), "Wrong headset");
    serial::with(pid, |p| {
        let mut board = Board(p);
        board.connected()?;
        let State::Battery(value, charging) = board.read(Query::Battery)? else {
            bail!("Invalid headset battery")
        };
        Ok((value, charging))
    })
}

#[cfg(test)]
mod tests;
