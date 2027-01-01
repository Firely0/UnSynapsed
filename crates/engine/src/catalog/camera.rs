//! Camera controls through Windows Kernel Streaming and Linux V4L2.
//! Session reads never start streaming or change an image setting.
use super::{Change, Control, Readings, Value};
use anyhow::{Context, Result, bail, ensure};

#[cfg(target_os = "linux")]
#[path = "camera/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "camera/windows.rs"]
mod platform;

pub mod defaults;
#[cfg(any(windows, target_os = "linux", test))]
mod extension;
pub mod framing;
pub mod shortcut;
pub use framing::{Framing, Views};
mod isp;
#[cfg(any(windows, target_os = "linux"))]
pub mod preview;
pub use isp::Feature;
mod optics;
pub use optics::{Dial, Picture, STYLES, Unit};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Property {
    Brightness,
    Contrast,
    Saturation,
    Balance,
    Focus,
    Exposure,
    Pan,
    Tilt,
    Zoom,
    Sharpness,
    Gain,
    Flicker,
    Isp(Feature),
    LowLight,
    Picture,
    View,
}
impl Property {
    pub(super) fn confirms(self, actual: Dial, request: Dial) -> bool {
        match self {
            Self::Isp(f) => f.confirms(actual, request),
            _ => actual.same(request),
        }
    }

    pub fn label(self) -> &'static str {
        use Property::*;
        match self {
            Brightness => "Brightness",
            Contrast => "Contrast",
            Saturation => "Saturation",
            Balance => "White Balance",
            Focus => "Focus",
            Exposure => "Exposure",
            Pan => "Pan",
            Tilt => "Tilt",
            Zoom => "Zoom",
            Sharpness => "Sharpness",
            Gain => "Gain",
            Flicker => "Anti-Flicker",
            Isp(f) => f.label(),
            LowLight => "Low Light Compensation",
            Picture => "Image Preset",
            View => "View Presets",
        }
    }
    pub fn tab(self) -> &'static str {
        match self {
            Self::Isp(f) => f.tab(),
            Self::LowLight => "Processing",
            Self::Focus | Self::Exposure | Self::Pan | Self::Tilt | Self::Zoom | Self::View => {
                "Camera"
            }
            _ => "Image",
        }
    }
    pub fn group(self) -> &'static str {
        match self {
            Self::Isp(f) => f.group(),
            Self::LowLight => "Processing",
            Self::Focus => "Focus",
            Self::Exposure => "Exposure",
            Self::Pan | Self::Tilt | Self::Zoom | Self::View => "Pan & Tilt",
            _ => "Image",
        }
    }
    pub fn matches(self, group: &str, label: &str) -> bool {
        use Property::*;
        match self {
            Isp(f) => f.matches(group, label),
            Focus => {
                matches!(group, "Camera" | "Focus")
                    && matches!(label, "Auto Focus" | "Manual Focus")
            }
            Exposure => group == "Exposure" && label == "Auto Exposure",
            Balance => group == "Image" && matches!(label, "White Balance" | "Auto White Balance"),
            View => group == "Pan & Tilt" && label == "Preset",
            Picture => group == "Image" && matches!(label, "Image Preset" | "Preset"),
            _ => self.group() == group && self.label() == label,
        }
    }
    pub fn draft(self, pid: u16) -> Option<Value> {
        let d = match self {
            Self::View => return Framing::draft(pid).map(Value::Framing),
            Self::Focus => {
                let (min, max, value) = match pid {
                    0xe03 | 0xe06 => (0, 255, 128),
                    0xe05 => (0, 600, 128),
                    0xe08 | 0xe0a | 0xe0b => (1, 450, 100),
                    0xe0c => (0, 440, 100),
                    _ => return None,
                };
                Dial {
                    min,
                    max,
                    value,
                    step: 1,
                    auto: Some(true),
                    unit: Unit::Native,
                }
            }
            Self::Isp(f) => f.draft(pid)?,
            Self::LowLight | Self::Flicker if pid >= 0xe08 => Dial {
                min: 0,
                max: if self == Self::Flicker { 2 } else { 1 },
                step: 1,
                value: i32::from(self == Self::Flicker),
                auto: None,
                unit: Unit::Native,
            },
            _ => return None,
        };
        Some(self.value(d))
    }
    pub fn automatic(self) -> bool {
        matches!(self, Self::Balance | Self::Focus | Self::Exposure)
    }
    fn legacy(self) -> bool {
        matches!(self, Self::Brightness | Self::Contrast | Self::Saturation)
    }
    pub fn value(self, v: Dial) -> Value {
        if self.legacy() {
            Value::Camera(v.value as u8)
        } else {
            Value::Optics(v)
        }
    }
    pub fn accepts(self, pid: u16, base: Value, saved: Value) -> bool {
        match (base, saved) {
            (Value::Camera(_), Value::Camera(_)) => self.legacy(),
            (Value::Optics(a), Value::Optics(b)) => {
                !self.legacy()
                    && a.same_range(b)
                    && b.valid(self)
                    && match self {
                        Self::Isp(f) => !f.coarse(b) && f.range(pid, b.value) == Some(b),
                        _ => true,
                    }
            }
            (Value::Framing(a), Value::Framing(b)) => {
                self == Self::View && a.same_range(b) && b.valid(pid)
            }
            (Value::Picture(a), Value::Picture(b)) => {
                self == Self::Picture && a.same_range(b) && b.valid(pid)
            }
            _ => false,
        }
    }
}
fn properties(pid: u16) -> impl Iterator<Item = Property> {
    use Property::*;
    let advanced = pid >= 0xe08;
    [
        Brightness, Contrast, Saturation, Balance, Focus, Zoom, Pan, Tilt, Exposure, Sharpness,
        Gain, Flicker, LowLight, Picture, View,
    ]
    .into_iter()
    .filter(move |p| match p {
        Sharpness | Gain => matches!(pid, 0xe0a | 0xe0c),
        Zoom | Pan | Tilt | Exposure | Flicker | LowLight | View => advanced,
        _ => true,
    })
    .chain(isp::fields(pid))
}
pub(super) fn controls(pid: u16) -> Vec<Control> {
    properties(pid).map(Control::Camera).collect()
}

/// Only these camera PIDs expose video. The Stargazer's Razer USB ID
/// belongs to the microphone array.
pub fn known(pid: u16) -> bool {
    matches!(pid, 0x0e03 | 0x0e05 | 0x0e06 | 0x0e08 | 0x0e0a..=0x0e0c)
}

pub(super) fn supported(pid: u16) -> bool {
    cfg!(any(windows, target_os = "linux")) && known(pid)
}

pub(super) fn firmware_supported(pid: u16) -> bool {
    supported(pid) && matches!(pid, 0x0e08 | 0x0e0a..=0x0e0c)
}

// A manual version check only. Never enumerate image settings, open a
// capture session or infer the installed version from USB bcdDevice.
pub(super) fn firmware(pid: u16) -> Result<[u8; 4]> {
    ensure!(firmware_supported(pid), "Camera firmware check unavailable");
    #[cfg(any(windows, target_os = "linux"))]
    {
        let device = unique(pid, platform::devices()?)?;
        extension::firmware(pid, |xu, query| platform::firmware(device, xu, query))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    bail!("Camera firmware checks require Windows or Linux")
}

// Discovery only reads interface metadata. Do not open video devices during
// the periodic inventory scan or keep one open just to identify it.
pub fn connected() -> Vec<u16> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        platform::devices()
            .unwrap_or_default()
            .into_iter()
            .map(|(pid, _)| pid)
            .collect()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    Vec::new()
}

trait Driver {
    fn exchange(&self, _packet: [u8; 8]) -> Result<[u8; 8]> {
        bail!("This camera does not expose advanced controls")
    }

    /// Check availability, range and permissions on every read.
    fn read(&self, property: Property) -> Result<Dial>;
    fn manual_default(&self, _property: Property, _before: Dial) -> Option<i32> {
        None
    }
    fn write(&self, property: Property, value: Dial) -> Result<()>;
}

pub(super) struct Session {
    pid: u16,
    driver: Box<dyn Driver>,
    native_mirror: bool,
    initial: Vec<(Property, Dial)>,
}

#[cfg(any(windows, target_os = "linux", test))]
fn unique<T>(pid: u16, devices: Vec<(u16, T)>) -> Result<T> {
    ensure!(known(pid), "Unknown camera");
    let mut matches = devices.into_iter().filter(|(id, _)| *id == pid);
    let (_, device) = matches.next().context("No matching camera interface")?;
    ensure!(
        matches.next().is_none(),
        "Multiple camera interfaces. Connect only one camera of this model"
    );
    Ok(device)
}

pub(super) fn open(pid: u16) -> Result<(Session, Readings)> {
    ensure!(supported(pid), "Camera controls unavailable");
    #[cfg(any(windows, target_os = "linux"))]
    {
        let device = unique(pid, platform::devices()?)?;
        let driver = platform::open(pid, device).context("Cannot open camera controls")?;
        Ok(Session::read(pid, Box::new(driver)))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    bail!("Camera controls require Windows or Linux")
}

impl Session {
    pub(super) fn pid(&self) -> u16 {
        self.pid
    }

    #[cfg(any(windows, target_os = "linux", test))]
    fn read(pid: u16, driver: Box<dyn Driver>) -> (Self, Readings) {
        let mut session = Self {
            pid,
            #[cfg(target_os = "linux")]
            native_mirror: pid >= 0xe08 && driver.read(Property::Isp(Feature::Mirror)).is_ok(),
            #[cfg(not(target_os = "linux"))]
            native_mirror: false,
            driver,
            initial: Vec::new(),
        };
        let mut rows = Readings::new();
        for p in properties(pid).filter(|p| !matches!(p, Property::Picture | Property::View)) {
            let v = session.get(p).and_then(|v| {
                ensure!(v.valid(p), "Unsupported {} range or mode", p.label());
                session.initial.push((p, v));
                Ok(p.value(v))
            });
            rows.push((Control::Camera(p), v.map_err(|e| format!("{e:#}"))));
        }
        // Group into one gesture when the complete preset is writable.
        // A partial driver still has independent controls for readable fields.
        if let Some(v) = session.frame() {
            rows.retain(|(control, _)| !v.parts().any(|(p, _)| *control == Control::Camera(p)));
            rows.insert(0, (Control::Camera(Property::View), Ok(Value::Framing(v))));
        }
        if let Some(pic) = session.picture() {
            rows.retain(|(control, _)| !pic.parts().any(|(p, _)| *control == Control::Camera(p)));
            rows.insert(
                0,
                (Control::Camera(Property::Picture), Ok(Value::Picture(pic))),
            );
        }
        (session, rows)
    }
    fn initial(&self, p: Property) -> Option<Dial> {
        self.initial
            .iter()
            .find(|(prop, _)| *prop == p)
            .map(|x| x.1)
    }
    fn frame(&self) -> Option<Framing> {
        Some(Framing {
            axes: [
                self.initial(Property::Zoom)?,
                self.initial(Property::Pan)?,
                self.initial(Property::Tilt)?,
            ],
            preset: 0,
        })
    }
    fn picture(&self) -> Option<Picture> {
        use Property as P;
        let level = |p| {
            self.initial(p)
                .filter(|v| v.same_range(Dial::level(0)))
                .map(|v| v.value as u8)
        };
        let pic = Picture {
            levels: [
                level(P::Brightness)?,
                level(P::Contrast)?,
                level(P::Saturation)?,
            ],
            balance: self.initial(P::Balance)?,
            sharpness: level(P::Sharpness),
            gain: level(P::Gain),
        };
        pic.valid(self.pid).then_some(pic)
    }
    fn extension(&self, p: Property) -> Option<Feature> {
        match p {
            Property::Isp(Feature::Mirror) if self.native_mirror => None,
            Property::Isp(f) => Some(f),
            _ => None,
        }
    }
    fn get(&self, p: Property) -> Result<Dial> {
        if let Some(f) = self.extension(p) {
            return f.read(self.pid, &*self.driver);
        }
        self.driver.read(p)
    }
    fn set(&self, p: Property, old: Dial, v: Dial) -> Result<()> {
        if let Some(f) = self.extension(p) {
            return f.write(self.pid, &*self.driver, old, v);
        }
        self.driver.write(p, v)
    }
    fn confirm(&self, p: Property, v: Dial) -> Result<()> {
        let actual = self.get(p)?;
        ensure!(
            p.confirms(actual, v),
            "{} changed or was not confirmed. Read again.",
            p.label()
        );
        Ok(())
    }
    fn update(
        &self,
        changes: &[(Property, Dial, Dial)],
        before_write: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let mut done = Vec::new();
        for &(p, old, new) in changes {
            self.confirm(p, old)?;
            ensure!(
                new.valid(p) && new.same_range(old),
                "Invalid {} range",
                p.label()
            );
        }
        let write = || -> Result<()> {
            before_write()?;
            for &(p, old, new) in changes {
                if new.same(old) {
                    continue;
                }
                self.confirm(p, old)?;
                done.push((p, old, new));
                self.set(p, old, new)
                    .with_context(|| format!("{} write failed", p.label()))?;
                self.confirm(p, new)?;
            }
            // A later image or PTZ adjustment can invalidate an earlier
            // one. Verify the whole preset, including unchanged fields.
            if changes.len() > 1 {
                for &(p, _, new) in changes {
                    self.confirm(p, new)?;
                }
            }
            ensure!(!done.is_empty(), "No camera setting changed");
            Ok(())
        };
        if let Err(e) = write() {
            let mut uncertain = Vec::new();
            for (p, old, new) in done.into_iter().rev() {
                // When the original read was coarse, a failed transition
                // cannot be undone by picking a submode on the user's behalf.
                if matches!(p,Property::Isp(f) if f.coarse(old)) {
                    uncertain.push(p.label());
                    continue;
                }
                if self.confirm(p, old).is_ok() {
                    continue;
                }
                if self.confirm(p, new).is_err()
                    || self.set(p, new, old).is_err()
                    || self.confirm(p, old).is_err()
                {
                    uncertain.push(p.label());
                }
            }
            if !uncertain.is_empty() {
                bail!("{e:#}. Check {} before retrying.", uncertain.join(", "));
            }
            return Err(e);
        }
        Ok(())
    }
    // Only the same device handle, original readings and reviewed range
    // can authorize a write. No saved profile supplies capability data.
    pub(super) fn apply(self, change: Change) -> Result<()> {
        let Control::Camera(p) = change.control else {
            bail!("Expected a camera control")
        };
        ensure!(
            self.pid == change.pid && p.accepts(self.pid, change.previous, change.next),
            "Read the camera before editing"
        );
        if let (Value::Framing(old), Value::Framing(new)) = (change.previous, change.next) {
            return self.move_to(old, new, || Ok(()));
        }
        if let (Value::Picture(old), Value::Picture(new)) = (change.previous, change.next) {
            ensure!(
                self.picture() == Some(old),
                "Image preset changed. Read again."
            );
            let changes = old
                .parts()
                .zip(new.parts())
                .map(|((p, a), (_, b))| (p, a, b))
                .collect::<Vec<_>>();
            return self.update(&changes, || Ok(()));
        }
        let old = self.initial(p).context("Read this camera property first")?;
        ensure!(p.value(old) == change.previous, "Stale camera setting");
        let new = match change.next {
            Value::Camera(v) => Dial::level(v),
            Value::Optics(v) => v,
            _ => bail!("Invalid camera value"),
        };
        self.update(&[(p, old, new)], || Ok(()))
    }

    fn move_to(
        &self,
        old: Framing,
        new: Framing,
        before_write: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        ensure!(
            self.frame() == Some(old)
                && old.valid(self.pid)
                && new.valid(self.pid)
                && old.same_range(new),
            "Camera view changed. Read again."
        );
        let mut changes = old
            .parts()
            .zip(new.parts())
            .map(|((p, a), (_, b))| (p, a, b))
            .collect::<Vec<_>>();
        // Center the camera before zooming out. When zooming in, the
        // wider pan and tilt ranges become available after the zoom.
        if new.axes[0].value < old.axes[0].value {
            changes.rotate_left(1);
        }
        self.update(&changes, before_write)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[derive(Default)]
    struct Simulated {
        contrast: Cell<u8>,
        writes: Cell<usize>,
        ignore: Cell<bool>,
    }

    impl Driver for Rc<Simulated> {
        fn read(&self, property: Property) -> Result<Dial> {
            match property {
                Property::Brightness => Ok(Dial::level(128)),
                Property::Contrast => Ok(Dial::level(self.contrast.get())),
                _ => bail!("Read-only control"),
            }
        }

        fn write(&self, property: Property, value: Dial) -> Result<()> {
            assert_eq!(property, Property::Contrast);
            self.writes.set(self.writes.get() + 1);
            if !self.ignore.get() {
                self.contrast.set(value.value as u8);
            }
            Ok(())
        }
    }

    fn change() -> Change {
        Change {
            pid: 0x0e03,
            control: Control::Camera(Property::Contrast),
            previous: Value::Camera(0),
            next: Value::Camera(255),
        }
    }

    #[test]
    fn only_the_seven_camera_ids_with_a_unique_interface_are_eligible() {
        assert_eq!(
            (0..=u16::MAX).filter(|&id| known(id)).collect::<Vec<_>>(),
            [0x0e03, 0x0e05, 0x0e06, 0x0e08, 0x0e0a, 0x0e0b, 0x0e0c]
        );
        let ids = vec![(0x0e03, 1), (0x0e03, 2), (0x0e06, 3), (0x0d03, 4)];
        assert!(unique(0x0e03, ids.clone()).is_err());
        assert!(unique(0x0e05, ids.clone()).is_err());
        assert!(unique(0x0d03, ids.clone()).is_err());
        assert_eq!(unique(0x0e06, ids).unwrap(), 3);
    }

    #[test]
    fn writes_only_the_requested_field_reversibly_and_requires_readback() {
        let io = Rc::new(Simulated::default());
        let read = || Session::read(0x0e03, Box::new(io.clone()));
        let (session, rows) = read();
        assert_eq!(session.pid(), 0x0e03);
        assert_eq!(rows[1], (change().control, Ok(Value::Camera(0))));
        assert!(rows[2].1.is_err());
        session.apply(change()).unwrap();
        assert_eq!(io.contrast.get(), 255);
        read()
            .0
            .apply(Change {
                previous: Value::Camera(255),
                next: Value::Camera(0),
                ..change()
            })
            .unwrap();
        assert_eq!(io.contrast.get(), 0);
        io.ignore.set(true);
        assert!(read().0.apply(change()).is_err());
        assert_eq!(io.writes.get(), 3);
    }

    #[test]
    fn stale_unavailable_and_malformed_edits_never_write() {
        let io = Rc::new(Simulated::default());
        let read = || Session::read(0x0e03, Box::new(io.clone())).0;
        for invalid in [
            Change {
                pid: 0x0e05,
                ..change()
            },
            Change {
                control: Control::Camera(Property::Saturation),
                ..change()
            },
            Change {
                control: Control::Camera(Property::Brightness),
                ..change()
            },
            Change {
                previous: Value::Camera(7),
                ..change()
            },
            Change {
                next: Value::Camera(0),
                ..change()
            },
            Change {
                next: Value::Brightness(42),
                ..change()
            },
        ] {
            assert!(read().apply(invalid).is_err());
        }
        let session = read();
        io.contrast.set(1);
        assert!(session.apply(change()).is_err());
        assert_eq!(io.writes.get(), 0);
    }
}

#[cfg(test)]
mod presets {
    use super::*;
    use Property::{Brightness, Contrast, Exposure, Saturation};
    use std::{cell::RefCell, rc::Rc};

    #[derive(Clone)]
    struct Hardware {
        fields: Rc<RefCell<Vec<(Property, Dial)>>>,
        log: Rc<RefCell<Vec<Property>>>,
        fail: Option<Property>,
        brightness_after_balance: Option<u8>,
    }
    impl Hardware {
        fn new(image: super::Picture) -> Self {
            Self {
                fields: Rc::new(RefCell::new(image.parts().collect())),
                log: Default::default(),
                fail: None,
                brightness_after_balance: None,
            }
        }
        fn session(&self, pid: u16) -> Session {
            let (s, rows) = Session::read(pid, Box::new(self.clone()));
            assert!(matches!(
                rows[0],
                (Control::Camera(Property::Picture), Ok(Value::Picture(_)))
            ));
            assert!(
                !rows
                    .iter()
                    .any(|(c, _)| *c == Control::Camera(Property::Brightness))
            );
            s
        }
        fn set(&self, p: Property, v: Dial) {
            self.fields
                .borrow_mut()
                .iter_mut()
                .find(|f| f.0 == p)
                .unwrap()
                .1 = v;
        }
    }
    impl Driver for Hardware {
        fn read(&self, p: Property) -> Result<Dial> {
            self.fields
                .borrow()
                .iter()
                .find(|f| f.0 == p)
                .map(|f| f.1)
                .context("Unsupported")
        }
        fn write(&self, p: Property, d: Dial) -> Result<()> {
            self.log.borrow_mut().push(p);
            ensure!(self.fail != Some(p), "test write failed");
            self.set(p, d);
            if p == Property::Balance
                && d.auto == Some(false)
                && let Some(level) = self.brightness_after_balance
            {
                self.set(Brightness, Dial::level(level));
            }
            Ok(())
        }
    }
    #[test]
    fn zoom_in_first_and_undo_partial_positions() {
        let pid = 0xe08;
        let base = Framing::draft(pid).unwrap();
        let mut next = base;
        next.axes[0].value = 180;
        next.axes[1].value = 4;
        next.axes[2].value = -2;
        next.preset = 3;
        for fail in [None, Some(Property::Tilt)] {
            let mut driver = Hardware::new(Picture::draft(pid).unwrap());
            driver.fields.borrow_mut().extend(base.parts());
            driver.fail = fail;
            let s = driver.session(pid);
            assert_eq!(s.frame(), Some(base));
            let res = s.apply(Change {
                pid,
                control: Control::Camera(Property::View),
                previous: Value::Framing(base),
                next: Value::Framing(next),
            });
            assert_eq!(res.is_err(), fail.is_some());
            let applied = driver.session(pid).frame().unwrap();
            assert_eq!(
                applied.axes,
                if fail.is_some() { base.axes } else { next.axes }
            );
            assert_eq!(driver.log.borrow()[0], Property::Zoom);
            if fail.is_none() {
                driver.log.borrow_mut().clear();
                driver
                    .session(pid)
                    .apply(Change {
                        pid,
                        control: Control::Camera(Property::View),
                        previous: Value::Framing(applied),
                        next: Value::Framing(base),
                    })
                    .unwrap();
                assert_eq!(driver.log.borrow().last(), Some(&Property::Zoom));
            }
        }
    }
    fn image(pid: u16, base: super::Picture, next: super::Picture) -> Change {
        Change {
            pid,
            control: Control::Camera(Property::Picture),
            previous: Value::Picture(base),
            next: Value::Picture(next),
        }
    }
    #[test]
    fn four_presets_and_custom_round_trip_on_each_camera() {
        for pid in (0..=u16::MAX).filter(|&id| known(id)) {
            let mut pic = super::Picture::draft(pid).unwrap();
            let io = Hardware::new(pic);
            for n in [1, 2, 3, 4, 0] {
                let next = if n == 4 {
                    super::Picture {
                        levels: [92, 11, 101],
                        ..pic
                    }
                } else {
                    pic.preset(pid, n).unwrap()
                };
                assert_eq!(next.index(pid), n);
                if n == 1 {
                    assert_eq!(next.balance.value, if pid == 0xe06 { 2800 } else { 3950 });
                }
                io.session(pid).apply(image(pid, pic, next)).unwrap();
                pic = io.session(pid).picture().unwrap();
                assert!(pic.same(next));
            }
        }
    }
    #[test]
    fn a_preset_must_confirm_earlier_and_unchanged_fields_after_the_last_write() {
        for pid in [0xe06, 0xe08] {
            let base = Picture::draft(pid).unwrap();
            let next = base.preset(pid, 1).unwrap();
            let mut io = Hardware::new(base);
            io.brightness_after_balance = Some(22);
            let result = io.session(pid).apply(image(pid, base, next));
            assert!(result.is_err());
            let mut expected = base;
            expected.levels[0] = 22;
            assert_eq!(io.session(pid).picture(), Some(expected));
            let brightness_writes = io.log.borrow().iter().filter(|&&p| p == Brightness).count();
            assert_eq!(brightness_writes, usize::from(pid == 0xe06));
        }
    }

    #[test]
    fn failed_preset_undoes_only_fields_confirmed_written() {
        let pid = 0xe06;
        let base = super::Picture::draft(pid).unwrap();
        let mut io = Hardware::new(base);
        let change = image(pid, base, base.preset(pid, 1).unwrap());
        io.fail = Some(Saturation);
        assert!(io.session(pid).apply(change).is_err());
        assert_eq!(
            *io.log.borrow(),
            [Brightness, Contrast, Saturation, Contrast, Brightness]
        );
        assert_eq!(io.session(pid).picture(), Some(base));
        io.log.borrow_mut().clear();
        let s = io.session(pid);
        io.set(Contrast, Dial::level(24));
        assert!(s.apply(change).is_err());
        assert!(io.log.borrow().is_empty());
    }
    #[test]
    fn auto_can_drift_but_mismatched_units_or_ranges_never_write() {
        let pid = 0xe08;
        let pic = super::Picture::draft(pid).unwrap();
        let io = Hardware::new(pic);
        let auto = Dial {
            min: -13,
            max: -1,
            step: 1,
            value: -3,
            auto: Some(true),
            unit: Unit::Stops,
        };
        io.fields.borrow_mut().push((Exposure, auto));
        let next = Dial {
            value: -5,
            auto: Some(false),
            ..auto
        };
        let change = |d| Change {
            pid,
            control: Control::Camera(Exposure),
            previous: Value::Optics(auto),
            next: Value::Optics(d),
        };
        for bad in [
            Dial {
                unit: Unit::Ticks,
                ..next
            },
            Dial { step: 2, ..next },
            Dial { value: 0, ..next },
        ] {
            assert!(io.session(pid).apply(change(bad)).is_err());
        }
        assert!(io.log.borrow().is_empty());
        let s = io.session(pid);
        io.set(Exposure, Dial { value: -8, ..auto });
        s.apply(change(next)).unwrap();
        assert_eq!(io.read(Exposure).unwrap().label(), "1/32 s");
        assert_eq!(*io.log.borrow(), [Exposure]);
    }
}
