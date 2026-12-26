use super::super::{
    Sample, Signal, keypad,
    pad::{Native, hid},
};
use crate::mac::LocalInput;
use anyhow::Result;

pub(in crate::catalog::onboard::local::replacement) struct Pad {
    board: Native,
    pid: u16,
    inputs: Vec<(usize, usize, LocalInput)>,
}
impl Pad {
    pub(in crate::catalog::onboard::local::replacement) fn open(
        pid: u16,
        plan: keypad::Plan,
    ) -> Result<Self> {
        let board = Native::open(plan)?;
        let inputs = LocalInput::seize_keypad(pid, plan.keys(), plan.wheel(), hid::packet_len)?;
        Ok(Self { board, pid, inputs })
    }
    pub(in crate::catalog::onboard::local::replacement) fn drain(
        &mut self,
        mut send: impl FnMut(Signal, Sample<'static>) -> Result<()>,
    ) -> Result<()> {
        hid::drain(self.pid, &self.inputs, LocalInput::read, |source, state| {
            self.board.update(source, state, &mut send)
        })
    }
}
