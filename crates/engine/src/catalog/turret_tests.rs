use super::*;
use crate::link::Transport;
use crate::pairing::{self, Inventory, turret::attach as attach_fixed};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Kit {
    awake: [bool; 2],
    stale: bool,
    timers: [u16; 2],
    writes: Vec<usize>,
}

struct Endpoint(Rc<RefCell<Kit>>, [u8; 90]);

impl Transport for Endpoint {
    fn send(&mut self, report: &[u8; 90]) -> Result<()> {
        let id = match report[1] {
            0..=30 => 0,
            0xf0..=0xff => 1,
            tx => panic!("wrong address {tx:02x}"),
        };
        let mut kit = self.0.borrow_mut();
        self.1 = *report;
        self.1[0] = 2;
        match report[5..8] {
            [3, 0, 0x86] => {
                if !kit.awake[id] {
                    self.1[0] = 4;
                }
                if kit.stale {
                    self.1[1] ^= 0xf0;
                }
                self.1[8..11].copy_from_slice(&[1, 0, 0]);
            }
            [2, 7, 0x84] => self.1[9] = id as u8,
            [2, 7, 0x80] => self.1[9] = [127, 255][id],
            [2, 7, 0x83] => self.1[8..10].copy_from_slice(&kit.timers[id].to_be_bytes()),
            [2, 7, 3] => {
                assert!(kit.awake[id]);
                kit.writes.push(id);
                kit.timers[id] = u16::from_be_bytes([report[8], report[9]]);
            }
            [1, 7, 0x81] if id == 0 => self.1[8] = 38,
            _ => panic!("unexpected command {:?}", &report[1..10]),
        }
        self.1[88] = self.1[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}

#[test]
fn turret_channels_keep_distinct_power_battery_settings_and_write_guards() -> Result<()> {
    for (rx, mouse, keys) in [(0x0904, 0x0075, 0x023e), (0x0a21, 0x0a22, 0x0a23)] {
        let state = Rc::new(RefCell::new(Kit {
            awake: [true, true],
            timers: [300, 600],
            ..Default::default()
        }));
        let open = || Link {
            pid: rx,
            io: Box::new(Endpoint(state.clone(), [0; 90])),
        };
        let mut a = attach_fixed(open(), mouse)?;
        let mut b = attach_fixed(open(), keys)?;
        let scan = Inventory::read_for_scan(&mut open())?;
        let routes = |usb: &[u16]| pairing::radio::resolve(usb, [scan].into_iter());
        assert_eq!(routes(&[rx]), [(mouse, rx), (keys, rx)].into());
        assert_eq!(routes(&[rx, mouse]), [(keys, rx)].into());
        assert_eq!(routes(&[rx, keys]), [(mouse, rx)].into());
        assert!(routes(&[rx, mouse, keys]).is_empty());
        assert!(routes(&[]).is_empty());
        assert_eq!(pairing::fixed_receiver(mouse), Some(rx));
        assert_eq!(pairing::fixed_receiver(keys), Some(rx));
        for _ in 0..18 {
            assert_eq!(
                Control::Battery(0).read(&mut a)?,
                Value::Battery(49, Charge::Known(false))
            );
            assert_eq!(
                Control::Battery(0).read(&mut b)?,
                Value::Battery(100, Charge::Known(true))
            );
        }
        assert!(Control::Threshold(0).read(&mut a).is_ok());
        assert!(Control::Threshold(0).read(&mut b).is_err());
        let timer = |pid| {
            PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .find(|c| matches!(c, Control::Timer(timers::Field::SleepTime(_), _)))
                .unwrap()
        };
        timer(keys).change(&mut b, Value::Sleep(600), Value::Sleep(900))?;
        timer(mouse).change(&mut a, Value::Sleep(300), Value::Sleep(600))?;
        assert_eq!(state.borrow().timers, [600, 900]);
        for (idx, pid, other) in [(0, mouse, keys), (1, keys, mouse)] {
            state.borrow_mut().awake[idx] = false;
            let snapshot = Inventory::read_for_scan(&mut open())?;
            assert!(snapshot.known());
            assert_eq!(
                snapshot.devices().map(|d| d.pid).collect::<Vec<_>>(),
                [other]
            );
            assert!(attach_fixed(open(), pid).is_err());
            assert!(attach_fixed(open(), other).is_ok());
            assert!(
                timer(pid)
                    .change(
                        if idx == 0 { &mut a } else { &mut b },
                        Value::Sleep([600, 900][idx]),
                        Value::Sleep(300)
                    )
                    .is_err()
            );
            state.borrow_mut().awake[idx] = true;
        }
        assert_eq!(state.borrow().writes, [1, 0]);
        state.borrow_mut().stale = true;
        assert!(
            Inventory::read_for_scan(&mut open())?
                .devices()
                .next()
                .is_none()
        );
        assert!(attach_fixed(open(), mouse).is_err());
        assert!(attach_fixed(open(), keys).is_err());
        assert!(b.request(0, 0, 0x41, 1, &[1]).is_err());
        assert!(b.request(0, 7, 3, 2, &[1, 44]).is_err());
        state.borrow_mut().stale = false;
        assert!(attach_fixed(open(), 0x0a65).is_err());
        assert_eq!(Inventory::read_for_scan(&mut open())?.devices().count(), 2);
        assert_eq!(state.borrow().writes, [1, 0]);
        assert!(!pairing::is_receiver(rx));
        assert!(!pairing::supports(rx, mouse) && !pairing::supports(rx, keys));
    }
    Ok(())
}
