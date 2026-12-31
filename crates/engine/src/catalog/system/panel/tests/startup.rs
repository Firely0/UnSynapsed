use super::*;

#[derive(Default)]
struct Controller {
    firmware: Vec<u8>,
    state: Vec<u8>,
    reads: u32,
    writes: Vec<[u8; 2]>,
    reject: bool,
    ignore: bool,
    asleep: bool,
    sleep_after_write: bool,
}

struct Port(Rc<RefCell<Controller>>, [u8; 90]);
impl Transport for Port {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut d = self.0.borrow_mut();
        ensure!(!d.asleep, "Suspended");
        let mut r = *b;
        r[0] = 2;
        assert_eq!(b[1], 31);
        match (b[6], b[7], b[5]) {
            (0, 0x87, 4) => {
                r[5] = d.firmware.len() as u8;
                r[8..8 + d.firmware.len()].copy_from_slice(&d.firmware);
            }
            (15, 0x98, 1) => {
                d.reads += 1;
                assert_eq!(b[8], 0);
                r[5] = d.state.len() as u8;
                r[8..8 + d.state.len()].copy_from_slice(&d.state);
            }
            (15, 0x18, 2) => {
                d.writes.push([b[8], b[9]]);
                assert_eq!(b[8], 0);
                assert!(b[9] <= 1);
                if d.reject {
                    r[0] = 3;
                } else if !d.ignore {
                    *d.state.last_mut().unwrap() = b[9];
                }
                d.asleep = d.sleep_after_write;
            }
            other => panic!("Unexpected request {other:?}"),
        }
        r[88] = r[2..88].iter().fold(0, |n, u| n ^ u);
        self.1 = r;
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}
fn open(pid: u16, d: &Rc<RefCell<Controller>>) -> Link {
    Link {
        pid,
        io: Box::new(Port(d.clone(), [0; 90])),
    }
}
fn device(firmware: &[u8], state: &[u8]) -> Rc<RefCell<Controller>> {
    Rc::new(RefCell::new(Controller {
        firmware: firmware.to_vec(),
        state: state.to_vec(),
        ..Controller::default()
    }))
}
fn ac() -> Supply {
    Supply {
        source: Some(Source::Plugged),
        percent: None,
    }
}
const FIELD: Field = Field::Startup;
fn flip(value: &Value) -> Value {
    let Value::Laptop(setting) = value else {
        panic!()
    };
    Value::Laptop(
        setting
            .choices()
            .unwrap()
            .into_iter()
            .find(|v| v != setting)
            .unwrap(),
    )
}
#[test]
fn controller_floor_and_independent_capability_are_both_required() -> Result<()> {
    for pid in [0x029f, 0x02b7, 0x02b8, 0x02c4, 0x02c8, 0x02e2] {
        let d = device(&[2, 1, 0, 0], &[0]);
        assert!(FIELD.read(&mut open(pid, &d)).is_err());
        assert_eq!(d.borrow().reads, 0);
    }
    for (pid, minor) in [
        (0x02c5, 3),
        (0x02c6, 8),
        (0x02c7, 6),
        (0x02e0, 0),
        (0x02e1, 0),
    ] {
        for version in [
            &[][..],
            &[1, 8, 0],
            &[1, 8, 0, 0, 0],
            &[1, 255, 0, 0],
            &[0; 4],
        ] {
            let d = device(version, &[0]);
            assert!(FIELD.read(&mut open(pid, &d)).is_err());
            assert_eq!(d.borrow().reads, 0);
        }
        if minor > 0 {
            let d = device(&[1, minor - 1, 9, 9], &[0]);
            assert_eq!(
                FIELD.read(&mut open(pid, &d))?,
                Value::Laptop(Setting::StartupUnavailable)
            );
            assert_eq!(d.borrow().reads, 0);
            assert_eq!(Setting::StartupUnavailable.choices(), None);
        }
        let version = if minor == 0 {
            [0, 1, 0, 0]
        } else {
            [1, minor, 0, 0]
        };
        for state in [&[][..], &[2], &[0, 2], &[1, 0], &[0, 0, 0]] {
            let d = device(&version, state);
            assert!(FIELD.read(&mut open(pid, &d)).is_err());
            assert_eq!(d.borrow().reads, 1);
            assert!(d.borrow().writes.is_empty());
        }
        for state in [&[0][..], &[1], &[0, 0], &[0, 1]] {
            let d = device(&version, state);
            let mut l = open(pid, &d);
            let old = FIELD.read(&mut l)?;
            let new = flip(&old);
            let enabled = state.last() == Some(&0);
            assert_eq!(
                old,
                Value::Laptop(Setting::Startup {
                    firmware: version,
                    selector: state.len() == 2,
                    enabled
                })
            );
            FIELD.change_with(&mut l, old, new, ac)?;
            assert_eq!(d.borrow().writes, [[0, u8::from(enabled)]]);
            drop(l);
            assert_eq!(FIELD.read(&mut open(pid, &d))?, new);
            assert_eq!(d.borrow().writes.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn a_rejected_or_interrupted_change_is_never_replayed() -> Result<()> {
    for scenario in 0..9 {
        let d = device(&[1, 8, 0, 0], &[0, 1]);
        let mut l = open(0x02c6, &d);
        let old = FIELD.read(&mut l)?;
        let new = flip(&old);
        match scenario {
            0 => d.borrow_mut().firmware[1] = 9,
            1 => d.borrow_mut().state = vec![1],
            2 => d.borrow_mut().state = vec![0, 0],
            3 => d.borrow_mut().asleep = true,
            4 | 5 => (),
            6 => d.borrow_mut().reject = true,
            7 => d.borrow_mut().ignore = true,
            _ => d.borrow_mut().sleep_after_write = true,
        }
        let power = || match scenario {
            4 => Supply::default(),
            5 => Supply {
                source: Some(Source::Battery),
                percent: Some(99),
            },
            _ => ac(),
        };
        assert!(FIELD.change_with(&mut l, old, new, power).is_err());
        d.borrow_mut().asleep = false;
        let observed = FIELD.read(&mut open(0x02c6, &d))?;
        assert_eq!(d.borrow().writes.len(), usize::from(scenario >= 6));
        if scenario >= 6 {
            assert_eq!(observed == new, scenario == 8);
        }
    }
    Ok(())
}
