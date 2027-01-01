//! Shared device protocol commands. Each pair is (class, operation).
//! The high bit is reserved for reads. The transport retries reads only.
use super::Link;
use anyhow::{Context, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Command(u8, u8);

impl Command {
    fn default_transaction(self, l: &Link) -> u8 {
        if self.0 == 6
            && let Some(spec) = crate::catalog::onboard::spec(l.pid)
        {
            return spec.tx;
        }
        crate::model::MOUSE
    }
    pub fn read(self, l: &mut Link, len: u8, args: &[u8]) -> Result<Vec<u8>> {
        self.read_on(l, self.default_transaction(l), len, args)
    }
    pub fn write(self, l: &mut Link, len: u8, args: &[u8]) -> Result<()> {
        self.write_on(l, self.default_transaction(l), len, args)
    }
    pub(crate) fn write_tracked(
        self,
        l: &mut Link,
        args: &[u8],
        record: impl FnOnce(),
    ) -> Result<()> {
        l.set_tracked(self.default_transaction(l), (self.0, self.1), args, record)
    }
    pub fn read_on(self, l: &mut Link, tx: u8, len: u8, args: &[u8]) -> Result<Vec<u8>> {
        l.request(tx, self.0, self.1 | 0x80, len, args)
    }
    pub fn write_on(self, l: &mut Link, tx: u8, len: u8, args: &[u8]) -> Result<()> {
        l.request(tx, self.0, self.1, len, args)?;
        Ok(())
    }
    pub(crate) fn write_tracked_on(
        self,
        l: &mut Link,
        tx: u8,
        args: &[u8],
        may_have_changed: &mut bool,
    ) -> Result<()> {
        *may_have_changed = false;
        l.set_tracked(tx, (self.0, self.1), args, || *may_have_changed = true)
    }
    pub fn byte(self, l: &mut Link, len: u8, args: &[u8], at: usize) -> Result<u8> {
        self.read(l, len, args)?
            .get(at)
            .copied()
            .context("Missing field")
    }
    pub fn operation(self) -> u8 {
        self.1
    }
}

pub const PAIRED_DEVICES: Command = Command(0x00, 0x3f);
pub const ON_DOCK: Command = Command(0x00, 0x3b);
pub const POLL_RATE: Command = Command(0x00, 0x0e);
pub const DOCK_POLL_RATE: Command = Command(0x00, 0x40);
pub const BUTTONS: Command = Command(0x02, 0x04);
pub const ASSIGNMENT: Command = Command(0x02, 0x0c);
pub const WHEEL_MODE: Command = Command(0x02, 0x30);
pub const WHEEL_SENSITIVITY: Command = Command(0x02, 0x23);
pub const WHEEL_SPEED: Command = Command(0x02, 0x22);
pub const SMART_REEL: Command = Command(0x02, 0x17);
pub const WHEEL_ACCELERATION: Command = Command(0x02, 0x16);
pub(crate) const WHEEL_BROWSER: Command = Command(0x15, 0x08);
pub const WHEEL_STAGES: Command = Command(0x15, 0x0b);
pub const DPI: Command = Command(0x04, 0x05);
pub const DPI_STAGES: Command = Command(0x04, 0x06);
pub const ACTIVE_SLOT: Command = Command(0x05, 0x04);
pub const MACRO_COUNT: Command = Command(0x06, 0x00);
pub const ERASE_MACRO: Command = Command(0x06, 0x03);
pub const MACRO_SIZE: Command = Command(0x06, 0x08);
pub const MACRO_DATA: Command = Command(0x06, 0x09);
pub const MACRO_IDS: Command = Command(0x06, 0x0b);
pub const MACRO_HEADER: Command = Command(0x06, 0x0c);
pub const FLASH_SPACE: Command = Command(0x06, 0x0e);
pub const BATTERY: Command = Command(0x07, 0x00);
pub const LOW_POWER: Command = Command(0x07, 0x01);
pub const SLEEP: Command = Command(0x07, 0x03);
pub const CHARGING: Command = Command(0x07, 0x04);
pub const SMART_DIMMING: Command = Command(0x07, 0x13);
pub(crate) const FAN_TARGET: Command = Command(0x0d, 0x01);
pub(crate) const FAN_MODE: Command = Command(0x0d, 0x02);
pub const EFFECT: Command = Command(0x0f, 0x02);
pub const BRIGHTNESS: Command = Command(0x0f, 0x04);
