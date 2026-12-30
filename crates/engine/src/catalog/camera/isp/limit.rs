//! Scripted 0E0A shutter-limit responses. Any standard control write,
//! frame request or unexpected command fails the fixture.
use super::super::{Change, Control, Session, Value};
use super::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const PID: u16 = 0x0e0a;
const LIMIT: Property = Property::Isp(ExposureLimit);
const VERSION: [u8; 8] = [0xa0, 3, 0, 0, 0, 0, 0, 0];
const GET: [u8; 8] = [0xa0, 0x1c, 0, 0, 0, 0, 0, 0];

struct Camera {
    automatic: Cell<Option<bool>>,
    version: Cell<[u8; 4]>,
    raw: Cell<u8>,
    rejected: Cell<bool>,
    ignore: Cell<bool>,
    queries: RefCell<Vec<[u8; 8]>>,
}
impl Camera {
    fn new(raw: u8) -> Rc<Self> {
        Rc::new(Self {
            automatic: Cell::new(Some(true)),
            version: Cell::new([1, 2, 3, 4]),
            raw: Cell::new(raw),
            rejected: Cell::new(false),
            ignore: Cell::new(false),
            queries: RefCell::default(),
        })
    }
    fn edit(self: &Rc<Self>) -> Result<(Session, Change)> {
        let read = ExposureLimit.read(PID, self)?;
        let pid = PID;
        Ok((
            Session {
                pid,
                driver: Box::new(self.clone()),
                native_mirror: false,
                initial: vec![(LIMIT, read)],
            },
            Change {
                pid,
                control: Control::Camera(LIMIT),
                previous: Value::Optics(read),
                next: Value::Optics(Dial {
                    value: 1 - read.value,
                    ..read
                }),
            },
        ))
    }
    fn writes(&self) -> Vec<[u8; 8]> {
        self.queries
            .borrow()
            .iter()
            .filter(|q| **q != VERSION && **q != GET)
            .copied()
            .collect()
    }
}
impl Driver for Rc<Camera> {
    fn read(&self, p: Property) -> Result<Dial> {
        assert_eq!(p, Property::Exposure);
        Ok(Dial {
            value: -4,
            min: -10,
            max: 0,
            step: 1,
            unit: Unit::Stops,
            auto: self.automatic.get(),
        })
    }
    fn write(&self, _: Property, _: Dial) -> Result<()> {
        panic!("exposure mode must remain unchanged")
    }
    fn exchange(&self, q: [u8; 8]) -> Result<[u8; 8]> {
        self.queries.borrow_mut().push(q);
        match q {
            VERSION => {
                let [a, b, c, d] = self.version.get();
                Ok([0, 0, a, b, c, d, 0, 0])
            }
            GET => Ok([
                u8::from(self.rejected.get()),
                0,
                0,
                self.raw.get(),
                0,
                0,
                0,
                0,
            ]),
            [0xa0, 0x1c, 1, mode @ 0..=1, 0, 0, 0, 0] => {
                if !self.ignore.get() {
                    self.raw.set(mode);
                }
                Ok([0, 0, 0, mode, 0, 0, 0, 0])
            }
            _ => panic!("unexpected packet {q:?}"),
        }
    }
}

#[test]
fn only_verified_v2_pro_auto_exposure_can_change_the_limit() {
    for raw in [0, 1] {
        let camera = Camera::new(raw);
        let (session, change) = camera.edit().unwrap();
        let Value::Optics(d) = change.previous else {
            unreachable!()
        };
        assert_eq!(d.value, i32::from(raw ^ 1));
        session.apply(change).unwrap();
        assert_eq!(camera.writes(), [[0xa0, 0x1c, 1, raw ^ 1, 0, 0, 0, 0]]);
        assert_eq!(camera.queries.borrow().last(), Some(&GET));
        assert_eq!(camera.raw.get(), raw ^ 1);
    }
    for pid in [0xe03, 0xe05, 0xe06, 0xe08, 0xe0b, 0xe0c, 0xffff] {
        let camera = Camera::new(0);
        assert!(ExposureLimit.read(pid, &camera).is_err());
        assert!(camera.queries.borrow().is_empty());
        assert!(LIMIT.draft(pid).is_none());
    }
}

#[test]
fn no_write_with_unknown_firmware_manual_exposure_or_an_unavailable_camera() {
    for fault in 0..6 {
        let camera = Camera::new(1);
        let (session, change) = camera.edit().unwrap();
        match fault {
            0 => camera.version.set([0; 4]),
            1 => camera.version.set([255; 4]),
            2 => camera.rejected.set(true),
            3 => camera.automatic.set(Some(false)),
            4 => camera.automatic.set(None),
            _ => camera.raw.set(2),
        }
        assert!(session.apply(change).is_err());
        assert!(camera.writes().is_empty());
    }
    let camera = Camera::new(0);
    let (session, change) = camera.edit().unwrap();
    camera.raw.set(1);
    assert!(session.apply(change).is_err());
    assert!(camera.writes().is_empty());
    camera.ignore.set(true);
    let (session, change) = camera.edit().unwrap();
    assert!(session.apply(change).is_err());
    assert_eq!(camera.writes().len(), 1);
}
