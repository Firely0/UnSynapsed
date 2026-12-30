use super::*;
use crate::{link::Transport, simulation};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const EMPTY: [u8; 7] = [2, 0, 255, 255, 0, 255, 255];
const V2: [u8; 7] = [2, 1, 0, 0xa8, 1, 2, 0x5c];
const V3: [u8; 7] = [2, 0, 0, 0xe8, 0, 255, 255];

#[derive(Clone, Copy)]
enum Fault {
    Lost,
    ChangedSlots,
    ChangedStored,
    ChangedLive,
    ChangedLevel(u8),
    External(u8),
    WrongSelector,
    WrongZone,
}

#[derive(Default)]
struct Rig {
    writes: RefCell<Vec<Vec<u8>>>,
    fault: Cell<Option<Fault>>,
}
struct Dock {
    mock: Box<dyn Transport>,
    rig: Rc<Rig>,
    stored: bool,
}
impl Transport for Dock {
    fn send(&mut self, d: &[u8; 90]) -> Result<()> {
        assert_eq!(d[1], BASE);
        self.stored = false;
        match (d[6], d[7]) {
            (0, 0xbf) => (),
            (15, 0x82 | 0x84) => {
                assert_eq!(d[9], DOCK_ZONE);
                assert!(d[8] <= 1);
                self.stored = d[8] == 1;
            }
            (15, 2) => {
                assert_eq!(d[8..10], [0, DOCK_ZONE]);
                self.rig
                    .writes
                    .borrow_mut()
                    .push(d[8..8 + usize::from(d[5])].to_vec());
            }
            _ => panic!("unexpected request {:?}", &d[..12]),
        }
        self.mock.send(d)?;
        if d[7] == 2 && matches!(self.rig.fault.get(), Some(Fault::Lost)) {
            bail!("lost acknowledgement");
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.mock.recv()?;
        let Some(fault) = self.rig.fault.get() else {
            return Ok(reply);
        };
        match (reply[7], self.stored, fault) {
            (0xbf, _, Fault::ChangedSlots) => reply[8..15].copy_from_slice(&V2),
            (0x82, true, Fault::ChangedStored) => reply[12] = 41,
            (0x82, false, Fault::ChangedLive) => reply[14] ^= 1,
            (0x84, false, Fault::ChangedLevel(v)) => reply[10] = v,
            (0x82, false, Fault::External(id)) => reply[10] = id,
            (0x82, false, Fault::WrongSelector) => reply[8] = 1,
            (0x84, false, Fault::WrongZone) => reply[9] = 4,
            _ => return Ok(reply),
        }
        reply[88] = reply[2..88].iter().fold(0, |sum, byte| sum ^ byte);
        Ok(reply)
    }
}

fn exercise(
    slots: [u8; 7],
    fault: Option<Fault>,
    run: impl FnOnce(Result<DockGame>, &Rig) -> Result<()>,
) -> Result<()> {
    let unit = Unit::new(DOCK, b"dock", 1);
    let mut link = simulation::dock(slots);
    let inv = Inventory::read(&mut link)?;
    cmd::EFFECT.write_on(&mut link, BASE, 6, &[1, DOCK_ZONE, 4, 1, 40, 0])?;
    cmd::EFFECT.write_on(&mut link, BASE, 6, &[0, DOCK_ZONE, 4, 2, 75, 0])?;
    let rig = Rc::new(Rig::default());
    rig.fault.set(fault);
    link.io = Box::new(Dock {
        mock: link.io,
        rig: rig.clone(),
        stored: false,
    });
    units::Scope::Device(unit).run(|| {
        scenes::with_device_lighting(Default::default(), || {
            scenes::device_lighting_routes([(DOCK, unit)].into());
            simulation::with_control_links(vec![link], || run(DockGame::open(unit, inv), &rig))
        })
    })
}

#[test]
fn a_dock_alone_or_with_either_naga_uses_only_the_live_base_and_restores_exactly() -> Result<()> {
    for slots in [EMPTY, V2, V3] {
        exercise(slots, None, |player, rig| {
            let mut player = player?;
            player.advance(1, [9, 8, 7])?;
            player.advance(1, [9, 8, 7])?;
            assert_eq!(rig.writes.borrow().len(), 1);
            rig.fault.set(Some(Fault::Lost));
            player.advance(2, [7, 6, 5])?;
            rig.fault.set(None);
            player.finish()?;
            assert_eq!(
                *rig.writes.borrow(),
                [
                    vec![0, 15, 1, 0, 0, 1, 9, 8, 7],
                    vec![0, 15, 1, 0, 0, 1, 7, 6, 5],
                    vec![0, 15, 4, 2, 75, 0],
                ]
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn external_modes_unknown_slots_and_zero_brightness_cannot_take_a_frame() -> Result<()> {
    for fault in [
        Fault::ChangedSlots,
        Fault::ChangedLevel(0),
        Fault::External(8),
        Fault::WrongSelector,
        Fault::WrongZone,
    ] {
        exercise(EMPTY, Some(fault), |player, rig| {
            assert!(player.is_err());
            assert!(rig.writes.borrow().is_empty());
            Ok(())
        })?;
    }
    let mut short = simulation::dock([1, 1, 0, 0xe8, 0, 0, 0]);
    assert!(!Inventory::read_for_scan(&mut short)?.complete_dock());
    Ok(())
}

#[test]
fn replacing_the_dock_changing_a_slot_or_touching_either_register_blocks_restoration() -> Result<()>
{
    for fault in [
        Fault::ChangedSlots,
        Fault::ChangedLevel(99),
        Fault::External(8),
        Fault::ChangedLive,
        Fault::ChangedStored,
        Fault::WrongSelector,
    ] {
        exercise(EMPTY, None, |player, rig| {
            let mut player = player?;
            player.advance(1, [9, 8, 7])?;
            rig.fault.set(Some(fault));
            assert!(player.finish().is_err());
            assert_eq!(rig.writes.borrow().len(), 1);
            Ok(())
        })?;
    }
    exercise(EMPTY, None, |player, rig| {
        let mut player = player?;
        player.advance(1, [9, 8, 7])?;
        scenes::device_lighting_routes([(DOCK, Unit::new(DOCK, b"dock", 2))].into());
        assert!(player.advance(2, [1, 2, 3]).is_err());
        assert!(player.finish().is_err());
        assert_eq!(rig.writes.borrow().len(), 1);
        Ok(())
    })
}
