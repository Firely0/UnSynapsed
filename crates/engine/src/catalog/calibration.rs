//! Smart Tracking panels use two independent protocols. The Smart PixArt
//! engine disables preset calibration and encodes three valid hysteresis pairs
//! in the lift setting. Orca 5 and Plus enable the sensor and use a separate
//! configuration report. Unknown modes, extra sensors and custom mat data
//! must not be reinterpreted as editable distances.
use crate::link::Link;
use anyhow::{Context, Result, bail, ensure};
pub mod focus;
pub mod surfaces;
const PROXIMITY: u8 = 11;
const SENSOR: [u8; 2] = [0, 4];
const COMPACT: [(u8, u8); 3] = [(2, 1), (3, 1), (3, 2)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Pixart,
    PixartHeight,
    Orca,
    LowHigh,
    Standard,
}
impl Family {
    pub fn model(id: u16) -> Option<Self> {
        // The identifiers below are model IDs, not receiver product IDs.
        match id {
            122 | 124 | 132 | 133 | 134 | 141 | 143 | 145 | 148 | 153 => Some(Self::Pixart),
            158 | 165 | 167 | 170 | 175 | 178 | 180 | 182 | 184 | 190 | 192 | 194 | 203 | 204
            | 214 | 221 | 222 | 226 | 229 | 235 | 239 | 45066 => Some(Self::Orca),
            // Class-zero Smart PixArt handles fixed lift heights, with no
            // independent landing-distance control on this UI.
            131 => Some(Self::PixartHeight),
            196 | 218 => Some(Self::LowHigh),
            45061 | 45063 => Some(Self::Standard),
            _ => None,
        }
    }
    pub fn for_pid(pid: u16) -> Option<Self> {
        let p = super::PRODUCTS.get(&pid)?;
        if !p.controls.contains(&super::Control::Tracking) {
            return None;
        }
        Self::model(p.model)
    }
    pub fn levels(self) -> &'static [(u8, &'static str)] {
        if self == Self::LowHigh {
            &[(1, "Low"), (3, "High")]
        } else {
            &[(1, "Low"), (2, "Medium"), (3, "High")]
        }
    }
    pub fn maximum(self) -> Option<u8> {
        match self {
            Self::Orca => Some(26),
            Self::Pixart => Some(3),
            _ => None,
        }
    }
    pub fn fallback(self, asymmetric: bool) -> Distances {
        if asymmetric && let Some(lift) = self.maximum() {
            if lift == 3 {
                return Distances::Asymmetric { lift: 3, land: 1 };
            }
            return Distances::Asymmetric { lift: 13, land: 12 };
        }
        Distances::Standard(if self == Self::LowHigh { 1 } else { 2 })
    }
    pub fn supports(self, v: Distances) -> bool {
        v.validate().is_ok()
            && match v {
                Distances::Standard(n) => self.levels().iter().any(|&(id, _)| id == n),
                Distances::Asymmetric { lift, .. } => self.maximum().is_some_and(|max| lift <= max),
                Distances::Surface(v) => {
                    matches!(self, Self::Pixart | Self::PixartHeight)
                        && v.fits(self == Self::Pixart, self == Self::Pixart)
                }
            }
    }
    fn encode(self, v: Distances) -> Result<[u8; 2]> {
        ensure!(
            self.supports(v),
            "Unsupported tracking distance for this mouse"
        );
        Ok(match v {
            Distances::Standard(n) => [
                1,
                self.levels()
                    .iter()
                    .position(|&(k, _)| k == n)
                    .context("Unknown distance")? as u8,
            ],
            Distances::Asymmetric { lift, land } if self == Self::Pixart => [
                2,
                COMPACT
                    .iter()
                    .position(|&p| p == (lift, land))
                    .context("Unknown distance pair")? as u8,
            ],
            Distances::Asymmetric { .. } => [4, 0],
            Distances::Surface(v) => [v.mode(), 0],
        })
    }
}

/// Synapse display values. These are one-based, not DPI or percentages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Distances {
    Standard(u8),
    Asymmetric { lift: u8, land: u8 },
    Surface(focus::Profile),
}

impl Distances {
    pub fn accepts(self, pid: u16) -> bool {
        let Some(family) = Family::for_pid(pid) else {
            return false;
        };
        family.supports(self)
            && match self {
                Self::Surface(v) => surfaces::Setting::Focus(v).accepts(pid),
                _ => true,
            }
    }
    pub fn label(self) -> String {
        match self {
            Self::Standard(1) => "Low".into(),
            Self::Standard(2) => "Medium".into(),
            Self::Standard(3) => "High".into(),
            Self::Standard(_) => "Invalid tracking distance".into(),
            Self::Asymmetric { lift, land } => format!("Lift-off {lift} · Landing {land}"),
            Self::Surface(_) => "Calibrated surface".into(),
        }
    }

    pub fn validate(self) -> Result<()> {
        match self {
            Self::Standard(1..=3) => Ok(()),
            Self::Surface(v) if v.valid() => Ok(()),
            Self::Asymmetric {
                lift: lift @ 2..=26,
                land: land @ 1..=25,
            } if land < lift => Ok(()),
            _ => bail!("Choose Low, Medium or High, or set landing below lift-off"),
        }
    }
}

#[derive(Clone, Copy)]
struct SensorLink {
    family: Family,
    tx: u8,
}
impl SensorLink {
    fn new(l: &Link) -> Result<Self> {
        let family = Family::for_pid(l.pid).context("Unsupported calibration route")?;
        let tx = super::PRODUCTS[&l.pid]
            .controls
            .iter()
            .find_map(|c| match c {
                super::Control::Dpi { tx, .. } => Some(*tx),
                _ => None,
            })
            .context("Unknown sensor address")?;
        Ok(Self { family, tx })
    }
    fn identify(self, l: &mut Link) -> Result<()> {
        ensure!(
            l.request(self.tx, PROXIMITY, 0x80, 2, &[])? == [1, 4],
            "Expected exactly one compatible proximity sensor"
        );
        Ok(())
    }
    fn enabled(self, l: &mut Link) -> Result<bool> {
        match l.request(self.tx, PROXIMITY, 0x83, 3, &SENSOR)?.as_slice() {
            [0, 4, n @ 0..=1] => Ok(*n == 1),
            _ => bail!("Unrecognized proximity sensor state"),
        }
    }
    fn pair(self, l: &mut Link) -> Result<Distances> {
        ensure!(
            self.family == Family::Orca,
            "Unsupported distance configuration"
        );
        let data = l.request(self.tx, PROXIMITY, 0x85, 10, &SENSOR)?;
        let [0, 4, 1, lift @ 1..=25, land @ 0..=24, 0, 0, 0, 0, 0] = data[..] else {
            bail!("Unrecognized asymmetric configuration")
        };
        let v = Distances::Asymmetric {
            lift: lift + 1,
            land: land + 1,
        };
        v.validate()?;
        Ok(v)
    }
    fn mode(self, l: &mut Link) -> Result<[u8; 2]> {
        match l.request(self.tx, PROXIMITY, 0x8b, 4, &SENSOR)?.as_slice() {
            [0, 4, mode, n] => Ok([*mode, *n]),
            _ => bail!("Unrecognized lift mode"),
        }
    }
    fn inspect(self, l: &mut Link) -> Result<(bool, Distances)> {
        self.identify(l)?;
        let active = self.enabled(l)?;
        let distance = match self.mode(l)? {
            [1, n] => Distances::Standard(
                self.family
                    .levels()
                    .get(usize::from(n))
                    .context("Unknown tracking step")?
                    .0,
            ),
            [2, n] if self.family == Family::Pixart => {
                let &(lift, land) = COMPACT
                    .get(usize::from(n))
                    .context("Unknown asymmetric pair")?;
                Distances::Asymmetric { lift, land }
            }
            [4, 0] if self.family == Family::Orca => self.pair(l)?,
            [mode @ 3..=6, 0]
                if active && matches!(self.family, Family::Pixart | Family::PixartHeight) =>
            {
                let value = Distances::Surface(self.read_surface(l, mode)?);
                ensure!(value.accepts(l.pid), "Unsupported calibration mode");
                value
            }
            _ => bail!("Custom or unknown lift mode. Smart Tracking was left unchanged."),
        };
        Ok((active, distance))
    }
}

pub fn read(l: &mut Link) -> Result<Distances> {
    Ok(SensorLink::new(l)?.inspect(l)?.1)
}
pub fn change(l: &mut Link, old: Distances, new: Distances) -> Result<()> {
    let s = SensorLink::new(l)?;
    if matches!(old, Distances::Surface(_)) || matches!(new, Distances::Surface(_)) {
        return s.change_surface(l, old, new);
    }
    let [mode, height] = s.family.encode(new)?;
    ensure!(
        old != new && s.family.supports(old),
        "No valid tracking change"
    );
    ensure!(read(l)? == old, "Tracking changed. Read controls again");
    let original_pair = if mode == 4 && matches!(old, Distances::Standard(_)) {
        s.pair(l)?
    } else {
        old
    };
    let activate = !matches!(s.family, Family::Pixart | Family::PixartHeight);
    let mut apply = || -> Result<()> {
        l.request(s.tx, PROXIMITY, 3, 3, &[0, 4, u8::from(activate)])?;
        ensure!(
            s.inspect(l)? == (activate, old),
            "The original sensor setting changed"
        );
        l.request(s.tx, PROXIMITY, 11, 4, &[0, 4, mode, height])?;
        if mode == 4
            && let Distances::Asymmetric { lift, land } = new
        {
            s.identify(l)?;
            ensure!(
                s.enabled(l)? && s.mode(l)? == [4, 0],
                "The mouse did not enter asymmetric mode"
            );
            ensure!(
                s.pair(l)? == original_pair,
                "The original sensor setting changed"
            );
            l.request(s.tx, PROXIMITY, 5, 10, &[0, 4, lift - 1, land - 1])?;
        }
        ensure!(
            s.inspect(l)? == (activate, new),
            "Tracking readback mismatch"
        );
        Ok(())
    };
    apply().context("Tracking may have changed. Read controls again before retrying")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use std::{cell::RefCell, rc::Rc};

    type Log = Rc<RefCell<Vec<Vec<u8>>>>;
    struct Sensor {
        tx: u8,
        id: Vec<u8>,
        state: Vec<u8>,
        setting: Vec<u8>,
        config: Vec<u8>,
        external_pair: bool,
        ignore: u8,
        log: Log,
        reply: [u8; 90],
    }
    impl Default for Sensor {
        fn default() -> Self {
            Self {
                tx: 0x1f,
                id: vec![1, 4],
                state: vec![0, 4, 0],
                setting: vec![0, 4, 1, 1],
                config: vec![0, 4, 1, 12, 11, 0, 0, 0, 0, 0],
                external_pair: false,
                ignore: 0,
                log: Log::default(),
                reply: [0; 90],
            }
        }
    }
    impl Sensor {
        fn open(self, pid: u16) -> (Link, Log) {
            let log = self.log.clone();
            (
                Link {
                    pid,
                    io: Box::new(self),
                },
                log,
            )
        }
    }
    impl Transport for Sensor {
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            assert_eq!((b[1], b[6]), (self.tx, 11));
            let op = b[7];
            let args = &b[8..8 + b[5] as usize];
            if op >= 128 {
                if op == 128 {
                    assert_eq!(args, [0, 0]);
                } else {
                    assert_eq!(args[..2], [0, 4]);
                    assert!(args[2..].iter().all(|v| *v == 0));
                }
            } else {
                self.log.borrow_mut().push(b[5..8 + args.len()].to_vec());
            }
            let data = match (op, b[5]) {
                (128, 2) => &self.id[..],
                (131, 3) => &self.state,
                (139, 4) => &self.setting,
                (133, 10) => &self.config,
                (3, 3) | (11, 4) | (5, 10) => {
                    if self.ignore != op {
                        match op {
                            3 => self.state.copy_from_slice(args),
                            11 => {
                                self.setting.copy_from_slice(args);
                                if self.external_pair {
                                    self.config[3..5].copy_from_slice(&[17, 16]);
                                }
                            }
                            _ => self.config[3..5].copy_from_slice(&args[2..4]),
                        }
                    }
                    args
                }
                _ => panic!("Unexpected proximity request"),
            };
            self.reply = *b;
            self.reply[0] = 2;
            self.reply[5] = data.len() as u8;
            self.reply[8..8 + data.len()].copy_from_slice(data);
            self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }
    const MEDIUM: Distances = Distances::Standard(2);
    const ASYM: Distances = Distances::Asymmetric { lift: 26, land: 25 };

    #[test]
    fn v2_tracking_uses_exact_reports_on_both_routes() {
        for pid in [0xa7, 0xa8] {
            let (mut l, log) = Sensor::default().open(pid);
            assert_eq!(read(&mut l).unwrap(), MEDIUM);
            change(&mut l, MEDIUM, ASYM).unwrap();
            change(&mut l, ASYM, Distances::Standard(1)).unwrap();
            assert_eq!(
                *log.borrow(),
                [
                    vec![3, 11, 3, 0, 4, 1],
                    vec![4, 11, 11, 0, 4, 4, 0],
                    vec![10, 11, 5, 0, 4, 25, 24, 0, 0, 0, 0, 0, 0],
                    vec![3, 11, 3, 0, 4, 1],
                    vec![4, 11, 11, 0, 4, 1, 0],
                ]
            );
        }
    }

    #[test]
    fn a_changed_asymmetric_pair_is_never_overwritten_after_selecting_the_mode() -> Result<()> {
        for pid in [0xa7, 0xa8] {
            let (mut l, log) = Sensor {
                external_pair: true,
                ..Sensor::default()
            }
            .open(pid);
            assert!(change(&mut l, MEDIUM, ASYM).is_err());
            assert_eq!(read(&mut l)?, Distances::Asymmetric { lift: 18, land: 17 });
            assert_eq!(log.borrow().len(), 2);
        }
        Ok(())
    }

    #[test]
    fn v2_tracking_rejects_unknown_or_stale_values_before_any_set() {
        for sensor in [
            Sensor {
                id: vec![1, 5],
                ..Sensor::default()
            },
            Sensor {
                state: vec![0, 4, 2],
                ..Sensor::default()
            },
            Sensor {
                setting: vec![0, 4, 1, 0],
                ..Sensor::default()
            },
            Sensor {
                setting: vec![0, 4, 4, 1],
                ..Sensor::default()
            },
            Sensor {
                config: vec![0, 4, 1, 2, 1],
                ..Sensor::default()
            },
            Sensor {
                config: vec![0, 4, 1, 3, 3, 0, 0, 0, 0, 0],
                ..Sensor::default()
            },
            Sensor {
                config: vec![0, 4, 1, 3, 2, 0, 0, 0, 0, 1],
                ..Sensor::default()
            },
        ] {
            let (mut l, log) = sensor.open(0xa8);
            assert!(change(&mut l, MEDIUM, ASYM).is_err());
            assert!(log.borrow().is_empty());
        }
        let (mut l, log) = Sensor::default().open(0xa9);
        assert!(read(&mut l).is_err());
        assert!(change(&mut l, MEDIUM, ASYM).is_err());
        assert!(log.borrow().is_empty());
    }

    #[test]
    fn v2_tracking_stops_on_first_ignored_write_and_never_retries() {
        for (ignore, count) in [(3, 1), (11, 2), (5, 3)] {
            let (mut l, log) = Sensor {
                ignore,
                ..Sensor::default()
            }
            .open(0xa7);
            assert!(change(&mut l, MEDIUM, ASYM).is_err());
            assert_eq!(log.borrow().len(), count);
        }
    }

    #[test]
    fn v2_tracking_validates_display_values_without_clamping() {
        for n in 0..=5 {
            assert_eq!(
                Distances::Standard(n).validate().is_ok(),
                (1..=3).contains(&n)
            );
        }
        for lift in 0..=27 {
            for land in 0..=27 {
                assert_eq!(
                    Distances::Asymmetric { lift, land }.validate().is_ok(),
                    lift <= 26 && land > 0 && land < lift
                );
            }
        }
    }

    #[test]
    fn every_registered_sensor_route_uses_its_own_transaction_and_limits() -> Result<()> {
        let mut counts = (std::collections::BTreeSet::new(), 0);
        for p in super::super::PRODUCTS
            .values()
            .filter(|p| p.controls.contains(&super::super::Control::Tracking))
        {
            counts.0.insert(p.model);
            counts.1 += 1;
            let family = Family::for_pid(p.pid).unwrap();
            let tx = match p.model {
                122 | 131 | 145 => 0xff,
                124 | 132 => 0x3f,
                _ => 0x1f,
            };
            let (mut l, log) = Sensor {
                tx,
                setting: vec![0, 4, 1, 0],
                ..Sensor::default()
            }
            .open(p.pid);
            let low = Distances::Standard(1);
            let high = Distances::Standard(3);
            assert_eq!(read(&mut l)?, low);
            change(&mut l, low, high)?;
            assert_eq!(read(&mut l)?, high);
            assert_eq!(
                &log.borrow()[0][3..],
                &[
                    0,
                    4,
                    u8::from(!matches!(family, Family::Pixart | Family::PixartHeight))
                ]
            );
            assert_eq!(
                &log.borrow()[1][3..],
                &[0, 4, 1, if family == Family::LowHigh { 1 } else { 2 }]
            );
            log.borrow_mut().clear();
            if family == Family::Pixart {
                let mut previous = high;
                for (i, (lift, land)) in COMPACT.into_iter().enumerate() {
                    let next = Distances::Asymmetric { lift, land };
                    change(&mut l, previous, next)?;
                    assert_eq!(&log.borrow()[1][3..], &[0, 4, 2, i as u8]);
                    assert_eq!(log.borrow().len(), 2);
                    previous = next;
                    log.borrow_mut().clear();
                }
            } else if family == Family::Orca {
                change(&mut l, high, ASYM)?;
                continue;
            }
            let previous = read(&mut l)?;
            assert!(change(&mut l, previous, ASYM).is_err());
            assert!(log.borrow().is_empty());
        }
        assert_eq!((counts.0.len(), counts.1), (37, 60));
        Ok(())
    }
    #[test]
    fn legacy_cutoff_never_overwrites_an_active_surface_calibration() {
        for (pid, mode) in [(122, 3), (145, 4), (133, 5), (141, 6), (196, 2)] {
            let (mut l, log) = Sensor {
                tx: if matches!(pid, 122 | 145) { 0xff } else { 0x1f },
                setting: vec![0, 4, mode, 0],
                ..Sensor::default()
            }
            .open(pid);
            assert!(read(&mut l).is_err());
            assert!(change(&mut l, MEDIUM, Distances::Standard(3)).is_err());
            assert!(log.borrow().is_empty());
        }
    }
}
