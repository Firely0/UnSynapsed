//! The keyboard sends artwork over a dedicated, unnumbered interface.
//! The receiver multiplexes numbered settings and image reports on one
//! endpoint. Keep the USB handle until the final content read-back.
use super::{RECEIVER, supported};
use crate::{catalog::PRODUCTS, link::Link};
use anyhow::{Context, Result, bail, ensure};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
type Device = hidapi::HidDevice;
#[cfg(target_os = "macos")]
type Device = crate::mac::Interrupt;

pub(super) trait Port {
    fn control(&mut self, op: u8, width: u8, args: &[u8]) -> Result<Vec<u8>>;
    fn packet(&mut self, frame: &[u8; 64]) -> Result<()>;
}

pub(super) struct Screen {
    keyboard: Option<Link>,
    storage: Device,
}
impl Screen {
    pub(super) fn open(pid: u16) -> Result<Self> {
        let interface = match pid {
            0x2b3 => 5,
            0x2b4 => 3,
            RECEIVER => 4,
            _ => bail!("No USB display for this device"),
        };
        let keyboard = if pid == RECEIVER {
            None
        } else {
            Some(
                PRODUCTS
                    .get(&pid)
                    .context("Missing OLED product")?
                    .open_controls()?,
            )
        };
        #[cfg(not(target_os = "macos"))]
        let storage = crate::catalog::audio::open_usb(pid, interface)?;
        #[cfg(target_os = "macos")]
        let storage = if pid == RECEIVER {
            Device::open(pid, interface)?
        } else {
            Device::open_oled(pid, interface)?
        };
        drain_display(pid == RECEIVER, |old| {
            let n = storage.read_timeout(old, 0)?;
            Ok(n)
        })?;
        Ok(Self { keyboard, storage })
    }
    fn receive(&self, limit: Duration) -> Result<[u8; 64]> {
        read_display(self.keyboard.is_none(), limit, |buf, ms| {
            let n = self.storage.read_timeout(buf, ms)?;
            Ok(n)
        })
    }
}
// Ignore only the hub's periodic radio notification. Queued replies to
// another controller still make the port busy, even on the hub.
fn drain_display(receiver: bool, mut read: impl FnMut(&mut [u8]) -> Result<usize>) -> Result<()> {
    let mut old = [0u8; 65];
    for _ in 0..8 {
        let size = read(&mut old)?;
        if size == 0 {
            return Ok(());
        }
        if !receiver || size != 64 || !crate::catalog::audio::dock_status(&old[..64]) {
            break;
        }
    }
    bail!("Display is busy. Close other device controllers and retry.")
}

fn read_display(
    receiver: bool,
    limit: Duration,
    mut read: impl FnMut(&mut [u8], i32) -> Result<usize>,
) -> Result<[u8; 64]> {
    let end = Instant::now() + limit;
    for _ in 0..8 {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut result = [0u8; 65];
        let size = read(&mut result, left.as_millis().clamp(1, 10_000) as i32)?;
        ensure!(size == 64, "Expected a 64-byte display reply (got {size})");
        let reply: [u8; 64] = result[..64].try_into()?;
        if !receiver || !crate::catalog::audio::dock_status(&reply) {
            return Ok(reply);
        }
    }
    bail!("Display is still busy")
}

fn receiver_request(op: u8, args: &[u8]) -> Result<[u8; 64]> {
    ensure!(
        args.len() <= 19 || op == 9 && args.len() == 40,
        "Unexpected display selector"
    );
    let mut command = [0u8; 64];
    command[0] = 2;
    command[2] = 96;
    command[6] = args.len() as u8;
    command[7] = 23;
    command[8] = op;
    command[9..9 + args.len()].copy_from_slice(args);
    Ok(command)
}
fn reply(sent: &[u8; 64], received: &[u8; 64]) -> Result<Vec<u8>> {
    ensure!(
        received[..3] == [2, 2, 96] && received[6] <= 53,
        "Unexpected OLED status or response size"
    );
    let n = crate::catalog::audio::validate_display(sent, received)?;
    Ok(received[9..9 + n].to_vec())
}
fn check_packet(receiver: bool, command: u8, received: &[u8; 64]) -> Result<bool> {
    let status = if receiver {
        ensure!(
            received[0] == 10 && received[1] == command,
            "Unexpected display transfer response"
        );
        received[2]
    } else {
        ensure!(received[0] == command, "Unexpected screen command");
        received[1]
    };
    match status {
        2 => Ok(true),
        1 => Ok(false),
        _ => bail!("The display rejected command {command:02X} (status {status})"),
    }
}
impl Port for Screen {
    fn control(&mut self, op: u8, width: u8, args: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            (width <= 22 && args.len() <= usize::from(width))
                || op == 9 && width == 40 && args.len() == 40
                || op == 10 && width == 33 && args.len() == 33 && self.keyboard.is_some(),
            "Invalid display payload"
        );
        if let Some(link) = &mut self.keyboard {
            ensure!(
                supported(link.pid) && link.pid != RECEIVER,
                "Wrong keyboard interface"
            );
            return link.request(31, 23, op, width, args);
        }
        let sent = receiver_request(op, args)?;
        ensure!(
            self.storage.write(&sent)? == 64,
            "Short OLED settings request"
        );
        let response = self.receive(Duration::from_millis(750))?;
        reply(&sent, &response)
    }
    fn packet(&mut self, frame: &[u8; 64]) -> Result<()> {
        let receiver = self.keyboard.is_none();
        if receiver {
            ensure!(frame[63] == 0, "Oversized receiver payload");
            let mut numbered = [0u8; 64];
            numbered[0] = 10;
            numbered[1..].copy_from_slice(&frame[..63]);
            ensure!(
                self.storage.write(&numbered)? == 64,
                "Short receiver image report"
            );
        } else {
            #[cfg(target_os = "macos")]
            self.storage.write_oled(frame)?;
            #[cfg(not(target_os = "macos"))]
            {
                let mut packet = [0u8; 65];
                packet[1..].copy_from_slice(frame);
                ensure!(
                    self.storage.write(&packet)? == 65,
                    "Short keyboard image report"
                );
            }
        }
        let budget = if frame[0].is_multiple_of(2) {
            Duration::from_secs(10)
        } else {
            Duration::from_millis(750)
        };
        let end = Instant::now() + budget;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "Display is still busy");
            let received = self.receive(left)?;
            if check_packet(receiver, frame[0], &received)? {
                return Ok(());
            }
            // A busy read is not permission to replay a flash write.
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_hubs_known_status_event_can_be_skipped() -> Result<()> {
        let mut status = [0; 64];
        status[0] = 2;
        status[8..13].copy_from_slice(&[128, 128, 32, 2, 2]);
        let mut reply = status;
        reply[11] = 1;
        for (hub, frame, ok) in [
            (true, status, true),
            (false, status, false),
            (true, reply, false),
        ] {
            let mut queued = Some(frame);
            assert_eq!(
                drain_display(hub, |buf| {
                    if let Some(f) = queued.take() {
                        buf[..64].copy_from_slice(&f);
                        Ok(64)
                    } else {
                        Ok(0)
                    }
                })
                .is_ok(),
                ok
            );
        }
        let mut queued = [status, reply].into_iter();
        let result = read_display(true, Duration::from_millis(750), |buf, ms| {
            assert!((1..=750).contains(&ms));
            buf[..64].copy_from_slice(&queued.next().unwrap());
            Ok(64)
        })?;
        assert_eq!(result, reply);
        assert!(
            drain_display(true, |buf| {
                buf[..64].copy_from_slice(&status);
                Ok(64)
            })
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn reports_from_other_endpoints_do_not_confirm_display_changes() -> Result<()> {
        let request = receiver_request(143, &[9, 2])?;
        assert_eq!(request[..11], [2, 0, 96, 0, 0, 0, 2, 23, 143, 9, 2]);
        let mut result = request;
        result[1] = 2;
        result[6] = 22;
        assert_eq!(reply(&request, &result)?.len(), 22);
        for index in [0, 1, 2, 7, 8, 63] {
            let mut bad = result;
            bad[index] ^= 1;
            assert!(reply(&request, &bad).is_err());
        }
        result[6] = 255;
        assert!(reply(&request, &result).is_err());
        for (receiver, i) in [(true, 1), (false, 0)] {
            let mut out = [0; 64];
            out[0] = 10;
            out[i] = 19;
            out[i + 1] = 2;
            assert!(check_packet(receiver, 19, &out)?);
            assert!(check_packet(receiver, 18, &out).is_err());
            out[i + 1] = 1;
            assert!(!check_packet(receiver, 19, &out)?);
            out[i + 1] = 5;
            assert!(check_packet(receiver, 19, &out).is_err());
        }
        Ok(())
    }
}
