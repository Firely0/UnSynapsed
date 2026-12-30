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
    decline_stripe: bool,
    lose_read_after_write: bool,
    lose_read: bool,
    mode: u8,
}
fn keypad(pid: u16) -> (Link, Rc<RefCell<Device>>) {
    let state = Rc::new(RefCell::new(Device {
        leds: [0, 1, 0],
        stripe: vec![0, 11, 1, 0, 0, 1, 20, 31, 45],
        writes: 0,
        fail_led: 0,
        decline_stripe: false,
        lose_read_after_write: false,
        lose_read: false,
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
                ensure!(!std::mem::take(&mut d.lose_read), "No readback");
                d.stripe.clone()
            }
            (15, 2) => {
                assert!(matches!(req, [0, 11, 1, 0, 0..=1, 1, _, _, _]));
                d.writes += 1;
                ensure!(!std::mem::take(&mut d.decline_stripe), "Unavailable");
                d.stripe = req.to_vec();
                d.lose_read = std::mem::take(&mut d.lose_read_after_write);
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
fn a_failed_map_change_restores_either_observed_color_but_leaves_a_manual_edit_alone() -> Result<()>
{
    for (applied, manual) in [(false, false), (true, false), (false, true), (true, true)] {
        let (link, state) = keypad(0x0244);
        let original = state.borrow().stripe.clone();
        let mut x = Indicator::capture(link)?;
        x.display(1)?;
        state.borrow_mut().decline_stripe = !applied;
        state.borrow_mut().lose_read_after_write = applied;
        assert!(x.display(2).is_err());
        assert_eq!(
            &state.borrow().stripe[6..],
            if applied { &[0, 255, 0] } else { &[255, 0, 0] }
        );
        assert!(x.display(2).is_err());
        assert_eq!(state.borrow().writes, 2);
        if manual {
            state.borrow_mut().stripe[6..].copy_from_slice(&[10, 12, 34]);
        }
        x.restore()?;
        if manual {
            assert_eq!(state.borrow().stripe[6..], [10, 12, 34]);
            assert_eq!(state.borrow().writes, 2);
        } else {
            assert_eq!(state.borrow().stripe, original);
            assert_eq!(state.borrow().writes, 3);
        }
    }
    Ok(())
}

#[test]
fn returning_to_the_same_color_still_restores_the_exact_stripe_payload() -> Result<()> {
    let (link, state) = keypad(0x0244);
    state.borrow_mut().stripe[6..].copy_from_slice(&[255, 0, 0]);
    let original = state.borrow().stripe.clone();
    let mut x = Indicator::capture(link)?;
    x.display(2)?;
    x.display(1)?;
    assert_eq!(state.borrow().stripe[4], 1);
    x.restore()?;
    assert_eq!(state.borrow().stripe, original);
    Ok(())
}

#[test]
fn a_failed_return_to_the_original_led_is_reported_without_a_second_attempt() -> Result<()> {
    let (link, state) = keypad(0x022b);
    let mut x = Indicator::capture(link)?;
    x.display(1)?;
    assert_eq!(state.borrow().leds, [1, 0, 0]);
    state.borrow_mut().fail_led = 12;
    assert!(x.display(2).is_err());
    state.borrow_mut().fail_led = 0;
    assert!(x.restore().is_err());
    assert_eq!(state.borrow().leds, [1, 1, 0]);
    assert_eq!(state.borrow().writes, 4);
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
