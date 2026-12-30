//! Kiyo UVC extension. Field IDs have different meanings across generations.
//! Validate each layout separately, including the companion bits in packed
//! commands. No stream, firmware, reset, privacy shutter or EEPROM requests.
use super::{Dial, Driver, Property, Unit};
use anyhow::{Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Hdr,
    HdrMode,
    Lens,
    Mirror,
    Watermark,
    WatermarkPosition,
    Noise2,
    Noise3,
    Meter,
    Compensation,
    ExposureLimit,
    FocusMode,
    Lighting,
    Tracking,
    AdaptiveNoise,
    Voice,
    ViewAngle,
    Compression,
}
use Feature::*;

pub(super) fn fields(pid: u16) -> impl Iterator<Item = Property> {
    [
        FocusMode,
        Tracking,
        Lighting,
        Meter,
        Compensation,
        ExposureLimit,
        Mirror,
        Watermark,
        WatermarkPosition,
        ViewAngle,
        Compression,
        Hdr,
        HdrMode,
        Lens,
        Noise2,
        Noise3,
        AdaptiveNoise,
        Voice,
    ]
    .into_iter()
    .filter(move |f| f.available(pid))
    .map(Property::Isp)
}

impl Feature {
    fn available(self, pid: u16) -> bool {
        // This command is only implemented by the V2 Pro override.
        // Never inherit it through another model's default feature set.
        if self == ExposureLimit {
            return pid == 0xe0a;
        }
        match pid {
            0xe05 => matches!(self, Hdr | ViewAngle),
            0xe08 => !matches!(self, AdaptiveNoise | Voice | ViewAngle),
            0xe0a => matches!(
                self,
                Hdr | HdrMode | Mirror | Noise3 | Meter | Compensation | Tracking
            ),
            0xe0b => !matches!(self, Lens | ViewAngle | Watermark | WatermarkPosition),
            0xe0c => matches!(self, Mirror | Noise2 | Noise3 | Meter | FocusMode),
            _ => false,
        }
    }
    pub(super) fn draft(self, pid: u16) -> Option<Dial> {
        let n = match self {
            Compression => 5,
            FocusMode | Noise2 | Noise3 | Lens => 1,
            Hdr if pid == 0xe0b => 1,
            Tracking if pid != 0xe08 => 1,
            Meter if pid != 0xe08 => 2,
            _ => 0,
        };
        self.range(pid, n)
    }
    pub fn label(self) -> &'static str {
        match self {
            ViewAngle => "Field of View",
            Compression => "MJPEG Quality",
            Hdr => "HDR",
            HdrMode => "HDR Mode",
            Lens => "Lens Distortion Compensation",
            Mirror => "Mirror Video",
            Watermark => "Watermark",
            WatermarkPosition => "Watermark Position",
            Noise2 => "2D Noise Reduction",
            Noise3 => "3D Noise Reduction",
            Meter => "Metering",
            Compensation => "Compensation",
            ExposureLimit => "Auto exposure limit",
            FocusMode => "Focus Mode",
            Lighting => "Focus Lighting",
            Tracking => "Tracking",
            AdaptiveNoise => "Adaptive Noise Reduction",
            Voice => "Crystal Clear Voice",
        }
    }
    pub fn tab(self) -> &'static str {
        match self {
            ViewAngle => "Customize",
            Mirror | Watermark | WatermarkPosition => "Image",
            Meter | Compensation | ExposureLimit | FocusMode | Lighting | Tracking => "Camera",
            AdaptiveNoise | Voice => "Mic",
            _ => "Processing",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            ViewAngle => "Camera",
            Compression => "MJPEG Quality",
            Mirror | Watermark | WatermarkPosition => "Image",
            Hdr | HdrMode => "HDR",
            Meter | Compensation | ExposureLimit => "Exposure",
            FocusMode | Lighting | Tracking => "Focus",
            AdaptiveNoise | Voice => "Microphone",
            _ => "Processing",
        }
    }
    pub fn matches(self, g: &str, label: &str) -> bool {
        if (self == ExposureLimit && matches!(g, "Exposure" | "Camera") && label == "Shutter Guard")
            || (self == Hdr && g == "Camera" && label == "HDR")
            || (self.group() == g && self.label() == label)
        {
            return true;
        }
        self.group() == g
            && match self {
                Hdr => label == "Enabled",
                Compression => matches!(label, "Mode" | "Auto" | "Quality"),
                HdrMode | FocusMode => label == "Mode",
                Lighting => label == "Lighting",
                _ => false,
            }
    }
    pub fn toggle(self) -> bool {
        matches!(
            self,
            Hdr | Lens
                | Mirror
                | Watermark
                | Noise2
                | Noise3
                | AdaptiveNoise
                | Voice
                | ExposureLimit
        )
    }
    pub fn display(self, d: Dial) -> String {
        let options: &[&str] = match self {
            ViewAngle if d.value == -1 => return "Medium or Narrow".into(),
            ViewAngle => &["Wide", "Medium", "Narrow"],
            WatermarkPosition => &[
                "Bottom Right",
                "Top Left",
                "Top Right",
                "Bottom Left",
                "Top Center",
                "Bottom Center",
            ],
            Compression => {
                return match d.value {
                    -1 => "Auto".into(),
                    5 => "Performance".into(),
                    7 => "Quality".into(),
                    n => n.to_string(),
                };
            }
            HdrMode => &["Dark Room", "Bright Room"],
            FocusMode => &["Standard", "Face"],
            Lighting => &["Standard", "Stylized"],
            Tracking => &["Responsive", "Passive"],
            Meter => &["Average", "Center", "Face"],
            Compensation => {
                return format!("{:+.1} EV", f64::from(d.value) / 10.);
            }
            _ => &["Off", "On"],
        };
        options
            .get(d.value as usize)
            .copied()
            .unwrap_or("Unknown")
            .into()
    }
    pub fn options(self, d: Dial) -> Vec<i32> {
        if self == WatermarkPosition {
            return vec![1, 4, 2, 3, 5, 0];
        }
        if self == ViewAngle {
            return vec![2, 1, 0];
        }
        if self == Compression {
            return vec![5, 7];
        }
        if self == Compensation && d.unit == Unit::IndexedEv {
            return STOPS.iter().rev().copied().collect();
        }
        (d.min..=d.max).step_by(d.step as usize).collect()
    }
    pub fn normalize(self, d: &mut Dial) {
        if d.unit == Unit::IndexedEv && self == Compensation {
            d.value = *STOPS
                .iter()
                .min_by_key(|stop| d.value.abs_diff(**stop))
                .unwrap();
        }
    }
    pub(super) fn range(self, pid: u16, value: i32) -> Option<Dial> {
        if !self.available(pid) {
            return None;
        }
        let (min, max, step) = match self {
            // -1 is read-only. The firmware exposes the active group but
            // does not always return the precise setting within it.
            ViewAngle => (-1, 2, 1),
            Compression => (-1, 90, 1),
            Meter => (0, 2, 1),
            WatermarkPosition => (0, 5, 1),
            Compensation => match pid {
                0xe08 => (-10, 30, 1),
                _ => (-30, 30, 1),
            },
            _ => (0, 1, 1),
        };
        Some(Dial {
            min,
            max,
            step,
            value,
            auto: None,
            unit: if self == Compensation && pid == 0xe0a {
                Unit::IndexedEv
            } else {
                Unit::Native
            },
        })
    }
    pub(super) fn accepts(self, d: Dial) -> bool {
        [0xe05, 0xe08, 0xe0a, 0xe0b, 0xe0c]
            .into_iter()
            .any(|p| self.range(p, d.value) == Some(d))
            && (self != Compression || matches!(d.value, -1 | 5 | 7 | 10..=90))
            && (d.unit != Unit::IndexedEv || STOPS.contains(&d.value))
    }
    pub fn coarse(self, d: Dial) -> bool {
        matches!(self, Compression | ViewAngle) && d.value == -1
    }
    pub(super) fn confirms(self, reading: Dial, request: Dial) -> bool {
        reading.same(request)
            || (reading.same_range(request)
                && self.coarse(reading)
                && matches!(
                    (self, request.value),
                    (ViewAngle, 1 | 2) | (Compression, 5 | 7)
                ))
    }
}
const STOPS: [i32; 19] = [
    30, 27, 23, 20, 17, 13, 10, 7, 3, 0, -3, -7, -10, -13, -17, -20, -23, -27, -30,
];

fn transfer(driver: &dyn Driver, request: [u8; 8]) -> Result<[u8; 8]> {
    let reply = driver.exchange(request)?;
    ensure!(reply[0] == 0, "Camera rejected this setting ({})", reply[0]);
    Ok(reply)
}
fn bits(a: u8, b: u8) -> Result<(u8, u8)> {
    ensure!(a <= 1 && b <= 1, "Unknown paired camera values");
    Ok((a, b))
}

impl Feature {
    fn query(self, pid: u16) -> Result<([u8; 8], usize)> {
        ensure!(self.available(pid), "Unsupported camera property");
        let (q, i) = match (self, pid) {
            (Watermark | WatermarkPosition, 0xe08) => (
                [0xc0, 8, 0, 0, 0, 0, 0, 0],
                if self == Watermark { 2 } else { 3 },
            ),
            (Compression, _) => ([0xc0, 14, 0xa, 0, 0, 0, 0, 0], 3),
            (ViewAngle | Lens | Hdr | HdrMode | Tracking, _) => (
                [0xc0, 3, 0x11, 0, 0, 0, 0, 0],
                match self {
                    ViewAngle | Lens => 2,
                    Hdr => 3,
                    HdrMode => 4,
                    _ => 5,
                },
            ),
            (FocusMode, 0xe0c) => ([14, 0, 0, 0, 0, 0, 0, 0], 2),
            (FocusMode | Lighting, _) => (
                [0xc0, 10, 0, 0, 0, 0, 0, 0],
                if self == FocusMode { 2 } else { 7 },
            ),
            (AdaptiveNoise | Voice, _) => (
                [0xc0, 14, 0xa1, 0, 0, 0, 0, 0],
                if self == AdaptiveNoise { 3 } else { 4 },
            ),
            (Noise2 | Noise3, 0xe0c) => {
                ([8, 0, 0, 0, 0, 0, 0, 0], if self == Noise2 { 2 } else { 3 })
            }
            (Meter, 0xe0c) => ([5, 0, 0, 0, 0, 0, 0, 0], 2),
            (Mirror, 0xe0c) => ([9, 0, 0, 0, 0, 0, 0, 0], 2),
            (f, 0xe0a) => {
                let (id, mode) = match f {
                    Mirror => (7, 2),
                    Noise3 => (6, 2),
                    Meter => (8, 15),
                    Compensation => (0x14, 0),
                    ExposureLimit => (0x1c, 0),
                    _ => bail!("Unsupported camera property"),
                };
                ([0xa0, id, mode, 0, 0, 0, 0, 0], 3)
            }
            (f, 0xe08 | 0xe0b) => {
                let (id, mode) = match f {
                    Noise3 => (1, 2),
                    Noise2 => (2, 2),
                    Mirror => (3, 2),
                    Meter => (4, 16),
                    Compensation => (6, 0),
                    _ => bail!("Unsupported camera property"),
                };
                ([0xc0, 14, id, mode, 0, 0, 0, 0], 3)
            }
            _ => bail!("Unsupported camera property"),
        };
        Ok((q, i))
    }
    fn meter_codes(pid: u16) -> [u8; 3] {
        if pid == 0xe0c { [2, 1, 3] } else { [0, 1, 5] }
    }
    fn decode(self, pid: u16, raw: u8) -> Result<Dial> {
        let value = match (self, pid) {
            (ViewAngle, _) => match raw {
                0 => Some(0),
                1 => Some(-1),
                _ => None,
            },
            (Meter, _) => Self::meter_codes(pid)
                .iter()
                .position(|&n| n == raw)
                .map(|n| n as i32),
            // 0E0A bright-light limit is 0 (enabled), normal is 1.
            (FocusMode, 0xe0c) | (ExposureLimit, 0xe0a) => (raw <= 1).then_some(i32::from(raw ^ 1)),
            (Compensation, 0xe0a) => STOPS.get(raw as usize).copied(),
            (Compensation, _) => Some(i32::from(raw) - 30),
            _ => Some(i32::from(raw)),
        };
        if let Some(d) = value
            .and_then(|n| self.range(pid, n))
            .filter(|d| d.valid(Property::Isp(self)))
        {
            return Ok(d);
        }
        bail!("Unknown {} value. Read the camera again.", self.label())
    }
    // 3594 enables this feature only for auto exposure. The dispatch
    // has no numeric firmware cutoff. Require a valid installed version,
    // a writable auto/manual control and an exact, successful live GET.
    fn ready_for_limit(pid: u16, driver: &dyn Driver) -> Result<()> {
        ensure!(pid == 0xe0a, "Unsupported camera property");
        #[cfg(any(windows, target_os = "linux", test))]
        super::extension::firmware(pid, |_, q| driver.exchange(q))?;
        let exposure = driver.read(Property::Exposure)?;
        ensure!(
            exposure.valid(Property::Exposure) && exposure.auto == Some(true),
            "Enable Auto Exposure and read the camera again."
        );
        Ok(())
    }
    pub(super) fn read(self, pid: u16, driver: &dyn Driver) -> Result<Dial> {
        let (q, i) = self.query(pid)?;
        if self == ExposureLimit {
            Self::ready_for_limit(pid, driver)?;
        }
        let response = transfer(driver, q)?;
        if matches!(self, Watermark | WatermarkPosition) {
            Watermark.decode(pid, response[2])?;
            WatermarkPosition.decode(pid, response[3])?;
        }
        let raw = response[i];
        if self == Compression {
            let n = match raw {
                1 => -1,
                0 => {
                    let fixed = transfer(driver, [0xc0, 14, 0x0c, 0, 0, 0, 0, 0])?[3];
                    ensure!((10..=90).contains(&fixed), "Unknown fixed MJPEG quality");
                    i32::from(fixed)
                }
                _ => bail!("Unknown MJPEG quality mode"),
            };
            return self
                .range(pid, n)
                .ok_or_else(|| anyhow::anyhow!("Unknown camera model"));
        }
        self.decode(pid, raw)
    }
    pub(super) fn write(self, pid: u16, driver: &dyn Driver, old: Dial, new: Dial) -> Result<()> {
        let (q, i) = self.query(pid)?;
        ensure!(
            self.range(pid, new.value) == Some(new)
                && new.valid(Property::Isp(self))
                && !self.coarse(new),
            "Invalid camera value"
        );
        let v = match (self, pid) {
            (Meter, _) => Self::meter_codes(pid)[new.value as usize],
            (FocusMode, 0xe0c) | (ExposureLimit, 0xe0a) => 1 - new.value as u8,
            (Compensation, 0xe0a) => STOPS
                .iter()
                .position(|n| *n == new.value)
                .ok_or_else(|| anyhow::anyhow!("Unknown exposure stop"))?
                as u8,
            (Compensation, _) => (new.value + 30) as u8,
            _ => new.value as u8,
        };
        // Keep the other field as it is now, not as it was in a profile.
        let mut companion = None;
        let mut pair = |a, b| -> Result<(u8, u8)> {
            let mut reply = transfer(driver, q)?;
            ensure!(
                self.decode(pid, reply[i])? == old,
                "Camera setting changed. Read again."
            );
            let j = if i == a { b } else { a };
            companion = Some((j, reply[j]));
            reply[i] = v;
            if matches!(self, Watermark | WatermarkPosition) {
                Watermark.decode(pid, reply[a])?;
                WatermarkPosition.decode(pid, reply[b])?;
                Ok((reply[a], reply[b]))
            } else {
                bits(reply[a], reply[b])
            }
        };
        if self == ViewAngle {
            transfer(driver, [0xff, 1, 0, 3, v, 0, 0, 0])?;
            if v != 0 {
                transfer(driver, [0xff, 1, 1, 3, v, 0, 0, 0])?;
            }
            return Ok(());
        }
        if self == Compression {
            if matches!(v, 5 | 7) {
                transfer(driver, [0xc0, 14, 9, 1, 0, 0, v, 0])?;
            } else {
                if old.value < 10 {
                    transfer(driver, [0xc0, 14, 9, 0, 0, 0, 0, 0])?;
                }
                transfer(driver, [0xc0, 14, 11, v, 0, 0, 0, 0])?;
            }
            return Ok(());
        }
        let cmd = match (self, pid) {
            // A shared UVC extension register holds visibility and position.
            // Each write keeps the sibling as just read from the camera.
            (Watermark | WatermarkPosition, 0xe08) => {
                let (on, position) = pair(2, 3)?;
                [0xc0, 8, 1, on, position, 0, 0, 0]
            }
            (Hdr, 0xe0a) => [0xa0, 1, v, 0, 0, 0, 0, 0],
            (HdrMode, 0xe0a) => [0xa0, 0x15, 1, v, 0, 0, 0, 0],
            (Tracking, 0xe0a) => [0xa0, 0x18, v, 0, 0, 0, 0, 0],
            (Hdr, _) => [0xff, 2, v, 0, 0, 0, 0, 0],
            (HdrMode, _) => [0xff, 7, v, 0, 0, 0, 0, 0],
            (Lens, _) => [0xff, 1, v, 3, 0, 0, 0, 0],
            (Tracking, _) => [0xff, 6, v, 0, 0, 0, 0, 0],
            (FocusMode, 0xe0c) => [0x2e, 0, v, 0, 0, 0, 0, 0],
            (FocusMode | Lighting, _) => {
                let (mode, light) = pair(2, 7)?;
                [0xc0, 10, 1, mode, 0, 0, 0, light]
            }
            (AdaptiveNoise | Voice, _) => {
                let (noise, voice) = pair(3, 4)?;
                [0xc0, 14, 0xa0, noise, voice, 0, 0, 0]
            }
            (Noise2 | Noise3, 0xe0c) => {
                let (flat, depth) = pair(2, 3)?;
                [0x28, 0, flat, depth, 0, 0, 0, 0]
            }
            (Meter, 0xe0c) => [0x25, 0, v, 0, 0, 0, 0, 0],
            (Mirror, 0xe0c) => [0x29, 0, v, 0, 0, 0, 0, 0],
            // RzNative_GenericCamera 1.0.36.1 0E0A methods at 52710
            // and 52790. SET carries a single mode byte. Confirm on GET,
            // never treat a transport failure as bright-light mode.
            (ExposureLimit, 0xe0a) => {
                ensure!(
                    self.read(pid, driver)? == old,
                    "Camera setting changed. Read again."
                );
                [0xa0, 0x1c, 1, v, 0, 0, 0, 0]
            }
            (Compensation, 0xe0a) => [0xa0, 0x14, 1, v, 0, 0, 0, 0],
            (Compensation, _) => [0xc0, 14, 5, v, 0, 0, 0, 0],
            (_, 0xe0a) => [0xa0, q[1], v, 0, 0, 0, 0, 0],
            (_, 0xe08 | 0xe0b) => [0xc0, 14, q[2], v, 0, 0, 0, 0],
            _ => bail!("Unsupported camera property"),
        };
        transfer(driver, cmd)?;
        if let Some((j, expected)) = companion {
            let reply = transfer(driver, q)?;
            ensure!(
                reply[j] == expected && reply[i] == v,
                "Paired camera setting changed. Read again."
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod limit;

#[cfg(test)]
mod tests {
    use super::super::{Change, Control, Session, Value};
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<State>>);
    #[derive(Default)]
    struct State {
        values: [u8; 8],
        sets: Vec<[u8; 8]>,
        ignore: bool,
    }
    impl Driver for Fake {
        fn read(&self, _: Property) -> Result<Dial> {
            bail!("No legacy field")
        }
        fn write(&self, _: Property, _: Dial) -> Result<()> {
            panic!("Unexpected basic camera command")
        }
        fn exchange(&self, p: [u8; 8]) -> Result<[u8; 8]> {
            let mut s = self.0.borrow_mut();
            match p {
                [8, 0, 0, 0, 0, 0, 0, 0]
                | [0xc0, 3, 0x11, 0, 0, 0, 0, 0]
                | [0xc0, 8, 0, 0, 0, 0, 0, 0]
                | [0xc0, 14, 10, 0, 0, 0, 0, 0] => Ok(s.values),
                [0xc0, 14, 12, 0, 0, 0, 0, 0] => Ok([0, 0, 0, s.values[6], 0, 0, 0, 0]),
                [0xff, 1, v, 3, _, 0, 0, 0] => {
                    s.sets.push(p);
                    if !s.ignore {
                        s.values[2] = v;
                    }
                    Ok([0; 8])
                }
                [0xc0, 14, op @ (9 | 11), v, 0, 0, _, 0] => {
                    s.sets.push(p);
                    if !s.ignore {
                        s.values[if op == 9 { 3 } else { 6 }] = v;
                    }
                    Ok([0; 8])
                }
                [0xc0, 8, 1, a, b, 0, 0, 0] | [0x28, 0, a, b, 0, 0, 0, 0] => {
                    s.sets.push(p);
                    if !s.ignore {
                        s.values[2] = a;
                        s.values[3] = b;
                    }
                    Ok([0; 8])
                }
                _ => bail!("No other camera fields"),
            }
        }
    }
    fn edit(f: &Fake) -> (Session, Change) {
        f.0.borrow_mut().values[3] = 1;
        let (session, _) = Session::read(0xe0c, Box::new(f.clone()));
        let p = Property::Isp(Noise2);
        let v = session.initial(p).unwrap();
        (
            session,
            Change {
                pid: 0xe0c,
                control: Control::Camera(p),
                previous: Value::Optics(v),
                next: Value::Optics(Dial { value: 1, ..v }),
            },
        )
    }
    #[test]
    fn packed_noise_uses_live_companion_and_checks_readback() {
        for ignore in [true, false] {
            let f = Fake::default();
            f.0.borrow_mut().ignore = ignore;
            let (session, c) = edit(&f);
            assert_eq!(session.apply(c).is_err(), ignore);
            assert_eq!(f.0.borrow().sets, [[0x28, 0, 1, 1, 0, 0, 0, 0]]);
        }
    }
    #[test]
    fn watermark_changes_keep_the_companion_and_reject_bad_firmware_replies() -> Result<()> {
        let pid = 0xe08;
        for other in [0xe05, 0xe0a, 0xe0b, 0xe0c] {
            assert!(Watermark.query(other).is_err());
            assert!(WatermarkPosition.query(other).is_err());
        }
        for n in 0..=5u8 {
            let f = Fake::default();
            f.0.borrow_mut().values[3] = n;
            apply_image(&f, pid, Watermark, 1)?;
            let next = (n + 1) % 6;
            apply_image(&f, pid, WatermarkPosition, next.into())?;
            apply_image(&f, pid, Watermark, 0)?;
            assert_eq!(
                f.0.borrow().sets,
                [
                    [0xc0, 8, 1, 1, n, 0, 0, 0],
                    [0xc0, 8, 1, 1, next, 0, 0, 0],
                    [0xc0, 8, 1, 0, next, 0, 0, 0]
                ]
            );
        }
        for (idx, v) in [(0, 1), (2, 2), (3, 6)] {
            let f = Fake::default();
            let old = Watermark.read(pid, &f)?;
            f.0.borrow_mut().values[idx] = v;
            assert!(WatermarkPosition.read(pid, &f).is_err());
            assert!(
                Watermark
                    .write(pid, &f, old, Dial { value: 1, ..old })
                    .is_err()
            );
            assert!(f.0.borrow().sets.is_empty());
        }
        let f = Fake::default();
        f.0.borrow_mut().ignore = true;
        assert!(apply_image(&f, pid, WatermarkPosition, 4).is_err());
        Ok(())
    }
    #[test]
    fn status_stale_or_unrecognized_companion_never_writes() {
        for (i, v) in [(2, 1), (3, 2), (0, 1)] {
            let f = Fake::default();
            let (session, c) = edit(&f);
            f.0.borrow_mut().values[i] = v;
            assert!(session.apply(c).is_err());
            assert!(f.0.borrow().sets.is_empty());
        }
    }
    fn apply_image(f: &Fake, pid: u16, feature: Feature, n: i32) -> Result<()> {
        let (session, _) = Session::read(pid, Box::new(f.clone()));
        let p = Property::Isp(feature);
        let old = session.initial(p).unwrap();
        session.apply(Change {
            pid,
            control: Control::Camera(p),
            previous: Value::Optics(old),
            next: Value::Optics(Dial { value: n, ..old }),
        })
    }
    #[test]
    fn field_of_view_only_reports_crop_state_and_never_invents_a_preset() {
        let f = Fake::default();
        apply_image(&f, 0xe05, ViewAngle, 2).unwrap();
        assert_eq!(
            f.0.borrow().sets,
            [[0xff, 1, 0, 3, 2, 0, 0, 0], [0xff, 1, 1, 3, 2, 0, 0, 0]]
        );
        assert_eq!(ViewAngle.read(0xe05, &f).unwrap().value, -1);
        assert!(apply_image(&f, 0xe05, ViewAngle, -1).is_err());
        assert_eq!(f.0.borrow().sets.len(), 2);
        apply_image(&f, 0xe05, ViewAngle, 1).unwrap();
        apply_image(&f, 0xe05, ViewAngle, 0).unwrap();
        assert_eq!(f.0.borrow().sets.len(), 5);
        f.0.borrow_mut().ignore = true;
        assert!(apply_image(&f, 0xe05, ViewAngle, 2).is_err());
    }
    #[test]
    fn mjpeg_switches_group_and_only_compares_what_the_camera_returns() {
        for pid in [0xe08, 0xe0b] {
            let f = Fake::default();
            f.0.borrow_mut().values[3] = 1;
            assert_eq!(Compression.read(pid, &f).unwrap().value, -1);
            for n in [-1, 0, 6, 9, 91] {
                assert!(apply_image(&f, pid, Compression, n).is_err());
            }
            assert!(f.0.borrow().sets.is_empty());
            apply_image(&f, pid, Compression, 73).unwrap();
            apply_image(&f, pid, Compression, 90).unwrap();
            apply_image(&f, pid, Compression, 7).unwrap();
            assert_eq!(
                f.0.borrow().sets,
                [
                    [0xc0, 14, 9, 0, 0, 0, 0, 0],
                    [0xc0, 14, 11, 73, 0, 0, 0, 0],
                    [0xc0, 14, 11, 90, 0, 0, 0, 0],
                    [0xc0, 14, 9, 1, 0, 0, 7, 0]
                ]
            );
            assert_eq!(Compression.read(pid, &f).unwrap().value, -1);
            f.0.borrow_mut().ignore = true;
            assert!(apply_image(&f, pid, Compression, 10).is_err());
            f.0.borrow_mut().values[3] = 2;
            assert!(Compression.read(pid, &f).is_err());
        }
    }
    #[test]
    fn v2_pro_and_x_commands_match_their_own_extension_layouts() {
        // RzNative_GenericCamera 1.0.36.1 (0E0A) and 1.0.35.0 (0E0C).
        // Both models differ from the shared 0E0B image transport.
        struct Check([u8; 8]);
        impl Driver for Check {
            fn read(&self, _: Property) -> Result<Dial> {
                unreachable!()
            }
            fn write(&self, _: Property, _: Dial) -> Result<()> {
                unreachable!()
            }
            fn exchange(&self, command: [u8; 8]) -> Result<[u8; 8]> {
                assert_eq!(self.0, command);
                Ok([0; 8])
            }
        }
        for (pid, feature, query, index, next, set) in [
            (0xe0a, Hdr, [0xc0, 3, 17], 3, 1, [0xa0, 1, 1, 0]),
            (0xe0a, HdrMode, [0xc0, 3, 17], 4, 1, [0xa0, 0x15, 1, 1]),
            // AFMode is low focus sensitivity, independent of auto framing.
            (0xe0a, Tracking, [0xc0, 3, 17], 5, 1, [0xa0, 0x18, 1, 0]),
            (0xe0a, Noise3, [0xa0, 6, 2], 3, 1, [0xa0, 6, 1, 0]),
            (0xe0a, Mirror, [0xa0, 7, 2], 3, 1, [0xa0, 7, 1, 0]),
            (0xe0a, Meter, [0xa0, 8, 15], 3, 2, [0xa0, 8, 5, 0]),
            (
                0xe0a,
                Compensation,
                [0xa0, 0x14, 0],
                3,
                -17,
                [0xa0, 0x14, 1, 14],
            ),
            (0xe0c, FocusMode, [14, 0, 0], 2, 1, [0x2e, 0, 0, 0]),
            (0xe0c, Meter, [5, 0, 0], 2, 2, [0x25, 0, 3, 0]),
            (0xe0c, Mirror, [9, 0, 0], 2, 1, [0x29, 0, 1, 0]),
        ] {
            let [a, b, c] = query;
            assert_eq!(
                feature.query(pid).unwrap(),
                ([a, b, c, 0, 0, 0, 0, 0], index)
            );
            let [a, b, c, d] = set;
            let check = Check([a, b, c, d, 0, 0, 0, 0]);
            feature
                .write(
                    pid,
                    &check,
                    feature.range(pid, 0).unwrap(),
                    feature.range(pid, next).unwrap(),
                )
                .unwrap();
        }
    }

    #[test]
    fn ranges_are_model_specific_and_encoded_values_are_unambiguous() {
        assert_eq!(fields(0xe03).count(), 0);
        assert_eq!(
            fields(0xe05).collect::<Vec<_>>(),
            [Property::Isp(ViewAngle), Property::Isp(Hdr)]
        );
        assert_eq!(Meter.decode(0xe0b, 5).unwrap().value, 2);
        assert_eq!(Meter.decode(0xe0c, 2).unwrap().value, 0);
        assert_eq!(FocusMode.decode(0xe0c, 0).unwrap().value, 1);
        assert!(FocusMode.decode(0xe0a, 0).is_err());
        assert!(Compensation.decode(0xe08, 10).is_err());
        assert_eq!(Compensation.decode(0xe0b, 10).unwrap().value, -20);
        assert_eq!(Compensation.decode(0xe0a, 1).unwrap().value, 27);
        assert!(Compensation.decode(0xe0a, 19).is_err());
        for pid in [0xe05, 0xe08, 0xe0a, 0xe0b, 0xe0c] {
            for p in fields(pid) {
                let Property::Isp(f) = p else { unreachable!() };
                let Value::Optics(default) = p.draft(pid).unwrap() else {
                    unreachable!()
                };
                let values = f.options(default);
                assert!(values.contains(&default.value));
                assert!(f.query(pid).is_ok());
                for value in values {
                    let d = Dial { value, ..default };
                    assert!(p.accepts(pid, Value::Optics(default), Value::Optics(d)));
                    assert_ne!(f.display(d), "Unknown");
                    if matches!(f, ViewAngle | Compression) {
                        let read = f.range(pid, if value == 0 { 0 } else { -1 }).unwrap();
                        assert!(f.confirms(read, d));
                        continue;
                    }
                    assert_eq!(
                        (0..=u8::MAX)
                            .filter(|raw| f.decode(pid, *raw).ok() == Some(d))
                            .count(),
                        1
                    );
                }
            }
        }
    }
}
