//! Explicit, single-use recall. The persisted shortcut describes a saved
//! position, never driver limits, a camera handle or a startup action.
use super::{Framing, Views};
use crate::catalog::units::Unit;
use crate::hotkeys::PressTime;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Action {
    pub pid: u16,
    pub profile: String,
    pub slot: u8,
    connection: [u8; 16],
    position: [i32; 3],
}

impl Action {
    pub fn new(unit: Unit, profile: &str, bank: Views, slot: u8) -> Option<Self> {
        if unit.bluetooth || unit == unit.persistent() || !bank.validate(unit.pid) {
            return None;
        }
        let action = Self {
            pid: unit.pid,
            profile: profile.into(),
            slot,
            connection: unit.connection_key(),
            position: bank.saved(slot)?,
        };
        action.valid().then_some(action)
    }
    pub fn valid(&self) -> bool {
        Framing::draft(self.pid).is_some()
            && !self.profile.trim().is_empty()
            && self.profile.len() <= 512
            && !self.profile.contains(char::is_control)
            && (1..=5).contains(&self.slot)
            && Views::valid_position(&self.position)
    }
    /// A newly edited view replaces the old shortcut only when reassigned.
    pub fn same_slot(&self, other: &Self) -> bool {
        self.pid == other.pid
            && self.profile == other.profile
            && self.connection == other.connection
            && self.slot == other.slot
    }
    pub fn current(&self, unit: Unit, profile: &str, bank: Views) -> bool {
        Self::new(unit, profile, bank, self.slot).as_ref() == Some(self)
    }
    pub fn request(&self, unit: Unit, profile: &str, bank: Views) -> Option<Request> {
        self.current(unit, profile, bank).then(|| Request {
            unit,
            slot: self.slot,
            bank,
            at: PressTime::now(),
        })
    }
}

pub struct Request {
    unit: Unit,
    slot: u8,
    bank: Views,
    at: PressTime,
}

impl Request {
    pub fn unit(&self) -> Unit {
        self.unit
    }
    fn check(&self, unit: Unit) -> Result<()> {
        ensure!(unit == self.unit, "Camera disconnected");
        ensure!(
            self.bank.validate(unit.pid) && self.bank.saved(self.slot).is_some(),
            "Camera view changed. Read again."
        );
        ensure!(
            self.at.elapsed() < Duration::from_secs(1),
            "Camera shortcut expired"
        );
        Ok(())
    }

    pub fn run(self, editor: &mut crate::catalog::Session) -> Result<Framing> {
        let pid = self.unit.pid;
        self.check(self.unit)?;
        ensure!(
            !crate::TEST_SUPPORT && super::supported(pid),
            "Camera controls unavailable"
        );
        #[cfg(any(windows, target_os = "linux"))]
        {
            use crate::catalog::{
                SpecialSession,
                units::{Scope, unique_usb},
            };
            use anyhow::Context;

            self.check(unique_usb(pid)?)?;
            if matches!(&editor.1, Some(SpecialSession::Camera(c)) if c.pid() == pid) {
                editor.1.take();
            }
            let driver = Scope::Device(self.unit).run(|| {
                let device = super::unique(pid, super::platform::devices()?)?;
                super::platform::open(pid, device).context("Cannot open camera controls")
            })?;
            self.recall(Box::new(driver), || unique_usb(pid))
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (self, editor);
            anyhow::bail!("Camera controls require Windows or Linux")
        }
    }

    #[cfg(any(windows, target_os = "linux", test))]
    fn recall(
        &self,
        driver: Box<dyn super::Driver>,
        arrival: impl Fn() -> Result<Unit>,
    ) -> Result<Framing> {
        use anyhow::Context;
        self.check(arrival()?)?;
        // No frame capture, extension queries or changes to image settings.
        let mut initial = Vec::with_capacity(3);
        for p in super::framing::AXES {
            initial.push((p, driver.read(p)?));
        }
        let controls = super::Session {
            pid: self.unit.pid,
            driver,
            initial,
            native_mirror: false,
        };
        let old = controls.frame().context("Camera range unavailable")?;
        ensure!(old.valid(self.unit.pid), "Camera view changed. Read again.");
        let new = self
            .bank
            .recall(old, self.slot)
            .context("Camera view changed. Read again.")?;
        if old.axes == new.axes {
            self.check(arrival()?)?;
        } else {
            controls.move_to(old, new, || self.check(arrival()?))?;
        }
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::camera::{Dial, Driver, Property, framing::AXES},
        product::Preferences,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    #[derive(Clone)]
    struct Camera {
        axes: Rc<RefCell<[Dial; 3]>>,
        writes: Rc<Cell<u8>>,
        coupled: bool,
    }
    impl Camera {
        fn new(frame: Framing) -> Self {
            Self {
                axes: Rc::new(RefCell::new(frame.axes)),
                writes: Default::default(),
                coupled: false,
            }
        }
        fn index(p: Property) -> usize {
            AXES.iter().position(|a| *a == p).expect("PTZ only")
        }
    }
    impl Driver for Camera {
        fn read(&self, p: Property) -> Result<Dial> {
            Ok(self.axes.borrow()[Self::index(p)])
        }
        fn write(&self, p: Property, d: Dial) -> Result<()> {
            let i = Self::index(p);
            self.axes.borrow_mut()[i] = d;
            if self.coupled && i == 2 {
                self.axes.borrow_mut()[1].value = 2;
            }
            self.writes.set(self.writes.get() + 1);
            Ok(())
        }
    }
    fn saved(pid: u16) -> (Unit, Framing, Views) {
        let unit = Unit::new(pid, b"desk", 3);
        let mut frame = Framing::draft(pid).unwrap();
        frame.preset = 3;
        frame.axes[0].value = 120;
        frame.axes[1].value = 1;
        frame.axes[2].value = -1;
        let mut prefs = Preferences::new();
        Views::save(pid, &mut prefs, frame);
        (unit, frame, Views::get(pid, Some(&prefs)))
    }
    #[test]
    fn one_saved_slot_on_one_camera_and_profile() {
        for pid in [0xe08, 0xe0a, 0xe0b, 0xe0c] {
            let (unit, _, bank) = saved(pid);
            let a = Action::new(unit, "Desk", bank, 3).unwrap();
            let wire = serde_json::to_vec(&a).unwrap();
            assert_eq!(serde_json::from_slice::<Action>(&wire).unwrap(), a);
            for slot in [0, 1, 2, 4, 5, 6] {
                assert!(Action::new(unit, "Desk", bank, slot).is_none());
            }
            for wrong in [
                unit.persistent(),
                Unit::new(pid, b"elsewhere", 3),
                Unit::new(0xe03, b"desk", 3),
                Unit::paired(pid, b"desk"),
            ] {
                assert!(a.request(wrong, "Desk", bank).is_none());
            }
            assert!(a.request(unit, "Other", bank).is_none());
            assert!(a.request(unit, "Desk", Views::default()).is_none());
            let mut stale = a.clone();
            stale.position[0] += 1;
            assert!(stale.same_slot(&a));
            assert!(stale.request(unit, "Desk", bank).is_none());
            let request = a.request(unit, "Desk", bank).unwrap();
            assert!(request.run(&mut Default::default()).is_err());
        }
    }

    #[test]
    fn recheck_arrival_deadline_and_live_axis_ranges_before_any_writes() {
        let (unit, frame, bank) = saved(0xe08);
        let mut r = Action::new(unit, "Local", bank, 3)
            .unwrap()
            .request(unit, "Local", bank)
            .unwrap();
        let base = Framing::draft(unit.pid).unwrap();
        let c = Camera::new(base);
        let changed = Cell::new(false);
        assert!(
            r.recall(Box::new(c.clone()), || Ok(if changed.replace(true) {
                Unit::new(unit.pid, b"desk", 4)
            } else {
                unit
            }))
            .is_err()
        );
        c.axes.borrow_mut()[1].step = 2;
        assert!(r.recall(Box::new(c.clone()), || Ok(unit)).is_err());
        *c.axes.borrow_mut() = base.axes;
        assert_eq!(c.writes.get(), 0);
        assert_eq!(r.recall(Box::new(c.clone()), || Ok(unit)).unwrap(), frame);
        assert_eq!(r.recall(Box::new(c.clone()), || Ok(unit)).unwrap(), frame);
        assert_eq!(c.writes.get(), 3);
        r.at = (r.at.instant() - Duration::from_secs(2)).into();
        *c.axes.borrow_mut() = base.axes;
        assert!(r.recall(Box::new(c.clone()), || Ok(unit)).is_err());
        assert_eq!(c.writes.get(), 3);
    }

    #[test]
    fn detect_late_axis_drift_and_only_undo_known_writes() {
        let (unit, _, bank) = saved(0xe0b);
        let r = Action::new(unit, "Local", bank, 3)
            .unwrap()
            .request(unit, "Local", bank)
            .unwrap();
        let base = Framing::draft(unit.pid).unwrap();
        let mut c = Camera::new(base);
        c.coupled = true;
        assert!(r.recall(Box::new(c.clone()), || Ok(unit)).is_err());
        assert_eq!(c.axes.borrow()[0], base.axes[0]);
        assert_eq!(c.axes.borrow()[1].value, 2);
        assert_eq!(c.axes.borrow()[2], base.axes[2]);
    }
}
