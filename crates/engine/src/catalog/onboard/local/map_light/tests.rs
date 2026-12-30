use super::*;
use crate::link::Transport;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

struct Device {
    leds: [u8; 3],
    stripe: Vec<u8>,
    writes: usize,
    fail_led: u8,
    mode: u8,
}
fn keypad(pid: u16) -> (Link, Rc<RefCell<Device>>) {
    let state = Rc::new(RefCell::new(Device {
        leds: [0, 1, 0],
        stripe: vec![0, 11, 1, 0, 0, 1, 20, 31, 45],
        writes: 0,
        fail_led: 0,
        mode: 3,
    }));
    (
        Link {
            pid,
            io: Box::new(Mock(state.clone(), [0; 90])),
        },
        state,
    )
}
struct Mock(Rc<RefCell<Device>>, [u8; 90]);
impl Transport for Mock {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        let d = &mut *self.0.borrow_mut();
        let req = &packet[8..8 + usize::from(packet[5])];
        self.1 = *packet;
        self.1[0] = 2;
        assert_eq!(packet[1], TX);
        let data = match (packet[6], packet[7]) {
            (0, 0x84) => vec![d.mode, 0],
            (3, 0x80) => {
                assert!(matches!(req, [0, 12..=14, 0]));
                vec![0, req[1], d.leds[usize::from(req[1] - 12)]]
            }
            (3, 0) => {
                assert!(matches!(req, [0, 12..=14, 0..=1]));
                d.writes += 1;
                ensure!(req[1] != d.fail_led, "LED unavailable");
                d.leds[usize::from(req[1] - 12)] = req[2];
                req.to_vec()
            }
            (15, 0x80) => vec![11, 0, 1, 1, 1],
            (15, 0x81) => {
                assert_eq!(req[0], 11);
                vec![11, 0, 1]
            }
            (15, 0x82) => {
                assert_eq!(&req[..2], &[0, 11]);
                d.stripe.clone()
            }
            (15, 2) => {
                assert!(matches!(req, [0, 11, 1, 0, 0..=1, 1, _, _, _]));
                d.writes += 1;
                d.stripe = req.to_vec();
                req.to_vec()
            }
            other => panic!("unexpected {other:?}"),
        };
        self.1[5] = data.len() as u8;
        self.1[8..88].fill(0);
        self.1[8..8 + data.len()].copy_from_slice(&data);
        self.1[88] = self.1[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}

#[test]
fn both_keypads_follow_all_maps_on_live_outputs_only() -> Result<()> {
    for pid in [0x022b, 0x0244] {
        let (link, state) = keypad(pid);
        let original = state.borrow().stripe.clone();
        let mut x = Indicator::capture(link)?;
        for (idx, bits) in [
            [1, 0, 0],
            [0, 1, 0],
            [0, 0, 1],
            [1, 1, 0],
            [1, 0, 1],
            [0, 1, 1],
            [1, 1, 1],
            [0, 0, 0],
        ]
        .into_iter()
        .enumerate()
        {
            let id = 1 + idx as u8;
            x.display(id)?;
            let count = state.borrow().writes;
            x.display(id)?;
            let s = state.borrow();
            assert_eq!(s.writes, count);
            if pid == 0x022b {
                assert_eq!(s.leds, bits);
                assert_eq!(s.stripe, original);
            } else {
                assert_eq!(s.stripe[6..], bits.map(|b| b * 255));
                assert_eq!(s.leds, [0, 1, 0]);
            }
        }
        assert!(x.display(0).is_err() && x.display(9).is_err());
        x.restore()?;
        let s = state.borrow();
        assert_eq!(s.leds, [0, 1, 0]);
        assert_eq!(s.stripe, original);
    }
    Ok(())
}
#[test]
fn partial_write_restores_only_the_leds_we_changed() -> Result<()> {
    let (link, state) = keypad(0x022b);
    let mut x = Indicator::capture(link)?;
    state.borrow_mut().fail_led = 13;
    assert!(x.display(1).is_err());
    assert_eq!(state.borrow().leds, [1, 1, 0]);
    x.restore()?;
    assert_eq!(state.borrow().leds, [0, 1, 0]);
    let (link, state) = keypad(0x022b);
    let mut x = Indicator::capture(link)?;
    x.display(1)?;
    state.borrow_mut().leds[2] = 1;
    assert!(x.display(2).is_err());
    x.restore()?;
    assert_eq!(state.borrow().leds, [0, 1, 1]);
    Ok(())
}
#[test]
fn custom_unreadable_or_stored_stripe_is_untouched() {
    for stripe in [
        vec![0, 11, 8],
        vec![0, 11, 1, 0],
        vec![1, 11, 1, 0, 0, 1, 1, 2, 3],
        vec![0, 11, 1, 0, 0, 1, 1, 2, 3, 1],
    ] {
        let (link, state) = keypad(0x0244);
        state.borrow_mut().stripe = stripe;
        assert!(Indicator::capture(link).is_err());
        assert_eq!(state.borrow().writes, 0);
    }
}
#[test]
fn ownership_or_mode_change_cannot_be_overwritten() -> Result<()> {
    for pid in [0x022b, 0x0244] {
        let (link, state) = keypad(pid);
        let mut x = Indicator::capture(link)?;
        scenes::with_management(&Arc::new(AtomicBool::new(true)), || {
            assert!(x.display(1).is_err())
        });
        assert_eq!(state.borrow().writes, 0);
        x.display(4)?;
        let count = state.borrow().writes;
        state.borrow_mut().mode = 0;
        assert!(x.display(2).is_err());
        assert!(x.restore().is_err());
        assert_eq!(state.borrow().writes, count);
    }
    Ok(())
}
