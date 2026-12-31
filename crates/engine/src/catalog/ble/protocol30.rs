//! RzDevice30 input devices and lighting. Commands have an eight-byte
//! header and separate payload writes of at most 20 bytes. The caller opens
//! a serialized, PnP-checked connection and verifies each setting by reading it
//! again. This framing is separate from the pod, head cushion and audio paths.

use super::Channel;
use super::accessory::{header as response_header, transaction};
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicUsize, Ordering};

const HEADER: usize = 8;
const FRAME: usize = 20;
const BASILISK_V3_X: u16 = 0x00ba;
const NAGA_V2: u16 = 0x00a9;

// These radios send a single unsolicited status when notifications are
// enabled. It may arrive on either side of the first request. Ignore only
// that exact first header and never use its transaction ID on these radios.
fn startup_width(pid: u16) -> usize {
    match pid {
        0x0092 | NAGA_V2 | BASILISK_V3_X => FRAME,
        0x00ac | 0x00d5 | 0x00d8 | 0x00e9 => HEADER,
        _ => 0,
    }
}

#[derive(Default)]
pub(super) struct StartupStatus(AtomicUsize);

impl StartupStatus {
    pub fn subscribe(&self, pid: u16) {
        self.0.store(startup_width(pid), Ordering::Release);
    }

    pub fn consume(&self, data: &[u8]) -> bool {
        let width = self.0.swap(0, Ordering::AcqRel);
        width == data.len() && data.starts_with(&[1, 0, 0, 0, 0, 0, 0, 3])
    }
}

#[derive(Clone, Copy)]
pub(super) struct Protocol<'a> {
    pub io: &'a dyn Channel,
    pub pid: u16,
}

impl Protocol<'_> {
    fn next_id(self) -> u8 {
        loop {
            let tx = transaction();
            if tx != 1 || startup_width(self.pid) == 0 {
                return tx;
            }
        }
    }

    fn body(self, tx: u8, max: usize) -> Result<Vec<u8>> {
        let header = response_header(self.io, tx, startup_width(self.pid))?;
        let len = usize::from(header[1]);
        ensure!(
            header[2..4] == [0, 0] && len <= max,
            "Invalid Bluetooth response length"
        );
        // On these two radios a partial notification can end with zeros
        // or the unused tail of the preceding notification. Never consume
        // those bytes as data, including any beyond the eight-byte header.
        let padded = matches!(self.pid, NAGA_V2 | BASILISK_V3_X) && header.len() == FRAME;
        if !padded && header.len() != HEADER {
            ensure!(
                header.len() == HEADER + len,
                "Invalid Bluetooth response length"
            );
            return Ok(header[HEADER..].to_vec());
        }
        let mut body = Vec::with_capacity(len);
        let mut previous = header;
        for _ in 0..len.div_ceil(FRAME) {
            let part = self.io.receive()?;
            let n = (len - body.len()).min(FRAME);
            ensure!(
                part.len() == n
                    || padded
                        && part.len() == FRAME
                        && (part[n..].iter().all(|&b| b == 0) || part[n..] == previous[n..]),
                "Invalid Bluetooth response length"
            );
            body.extend_from_slice(&part[..n]);
            previous = part;
        }
        Ok(body)
    }

    pub fn get(self, key: [u8; 4], max: usize) -> Result<Vec<u8>> {
        let [class, op, profile, field] = key;
        ensure!(
            op >= 0x80 && (1..=63).contains(&max),
            "Invalid Bluetooth setting"
        );
        let tx = self.next_id();
        let body = self.io.stream().request(|| {
            self.io.send(&[tx, 0, 0, 0, class, op, profile, field])?;
            self.body(tx, max)
        })?;
        ensure!(!body.is_empty(), "Invalid Bluetooth response length");
        Ok(body)
    }

    /// Check ownership before the header and again before every fragment.
    /// A missing acknowledgement is never a reason to replay a command.
    pub fn set(self, key: [u8; 4], body: &[u8], check: impl Fn() -> Result<()>) -> Result<()> {
        let [class, op, profile, field] = key;
        ensure!(
            op < 0x80 && (1..=38).contains(&body.len()),
            "Invalid Bluetooth setting"
        );
        check()?;
        let tx = self.next_id();
        let ack = self.io.stream().request(|| {
            self.io
                .send(&[tx, body.len() as u8, 0, 0, class, op, profile, field])?;
            for part in body.chunks(FRAME) {
                check()?;
                self.io.send(part)?;
            }
            self.body(tx, body.len())
        })?;
        ensure!(
            ack.is_empty() || ack == body,
            "Unexpected Bluetooth response"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
