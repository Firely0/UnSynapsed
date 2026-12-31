//! Simulated seat. A single recognized preview is the only allowed write.
use super::{PID, Zone, transaction};
use crate::{
    catalog::units::{self, Unit},
    link::Transport,
};
use anyhow::Result;
use std::{cell::Cell, rc::Rc};

type Inspect = Box<dyn FnMut(&mut [u8; 90])>;

pub(super) struct Seat {
    zone: Zone,
    pub(super) inspect: Option<Inspect>,
    unit: Unit,
    level: u8,
    region: u8,
    waiting: Option<[u8; 90]>,
    sent: Rc<Cell<usize>>,
}

impl Seat {
    pub(super) fn new(
        unit: Unit,
        zone: Zone,
        level: u8,
        region: u8,
        sent: Rc<Cell<usize>>,
    ) -> Self {
        Self {
            unit,
            zone,
            level,
            region,
            sent,
            inspect: None,
            waiting: None,
        }
    }
}

impl Transport for Seat {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        assert_eq!(units::selected(), Some(self.unit));
        assert_eq!(packet[1], transaction(self.unit.pid)?);
        assert_eq!(packet[6], 22);
        assert!(self.waiting.is_none());
        match packet[7] {
            0x88 if self.unit.pid == PID => assert_eq!(packet[5], 3),
            0xa5 if self.unit.pid != PID => assert_eq!(packet[5], 0),
            0x89 => {
                assert_eq!(packet[5], 3);
                assert_eq!(packet[9..11], self.zone.region_id().to_be_bytes());
            }
            0x0e => {
                assert_eq!(packet[5], 51);
                assert_eq!(packet[8..59], self.zone.frame(self.unit.pid)?);
                self.sent.set(self.sent.get() + 1);
                return Ok(());
            }
            _ => panic!("Unexpected gain, zone or other write"),
        }
        self.waiting = Some(*packet);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.waiting.take().unwrap();
        reply[0] = 2;
        reply[5] = 5;
        match reply[7] {
            0x88 => reply[12] = [0, 17, 33, 50, 67, 83, 100][usize::from(self.level)],
            0xa5 => {
                reply[5] = 2;
                reply[8] = u8::from(self.level != 0);
                reply[9] = self.level.max(1);
            }
            0x89 => reply[12] = self.region,
            _ => unreachable!(),
        }
        if let Some(check) = &mut self.inspect {
            check(&mut reply)
        }
        reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(reply)
    }
}
