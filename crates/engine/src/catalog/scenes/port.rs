//! The long ARGB frame reports use interface 1. Only one complete batch
//! commits the image. Ordinary controls keep using interface 0.
use super::*;
use crate::catalog::strips::Ports;

#[cfg(not(target_os = "macos"))]
type Device = hidapi::HidDevice;
#[cfg(target_os = "macos")]
type Device = crate::mac::StripOutput;

pub(super) struct OutputPort {
    device: Device,
    pid: u16,
}
impl OutputPort {
    pub(super) fn open(pid: u16) -> Result<Self> {
        ensure!(
            strips::spec(pid).is_some(),
            "No long LED report on this device"
        );
        #[cfg(not(target_os = "macos"))]
        let device = {
            let hid = hidapi::HidApi::new()?;
            let mut frames = hid
                .device_list()
                .filter(|d| crate::catalog::units::hid(d))
                .filter(|d| {
                    d.vendor_id() == 0x1532
                        && d.product_id() == pid
                        && d.interface_number() == 1
                        && matches!(d.bus_type(), hidapi::BusType::Usb)
                });
            let one = frames.next().context("Missing the ARGB frame interface")?;
            ensure!(
                frames.all(|d| d.path() == one.path()),
                "Multiple ARGB controllers. Connect one at a time."
            );
            crate::catalog::units::open_hid(one, &hid)?
        };
        #[cfg(target_os = "macos")]
        let device = Device::open(pid)?;
        Ok(Self { device, pid })
    }
    pub(super) fn send(&self, p: &Ports, frame: &[u8]) -> Result<()> {
        batch(self.pid, p, frame, |bytes| {
            #[cfg(not(target_os = "macos"))]
            self.device.send_feature_report(bytes)?;
            #[cfg(target_os = "macos")]
            self.device.send(bytes)?;
            Ok(())
        })
    }
}
fn batch(
    pid: u16,
    p: &Ports,
    frame: &[u8],
    mut send: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    p.limits(pid)?;
    let (_, rows, max) = strips::spec(pid).context("Unknown lighting output")?;
    let stride = usize::from(max) * 3;
    ensure!(
        p.total() > 0 && frame.len() == usize::from(rows) * stride,
        "Invalid port frame"
    );
    let mut report = vec![0; if pid == strips::USB { 321 } else { 381 }];
    for i in 0..rows {
        // Unnumbered report. The final row latches even when that port is
        // physically empty. Always zero unused pixels before sending.
        report.fill(0);
        report[1..6].copy_from_slice(&[if i + 1 == rows { 132 } else { 4 }, i, i, 0, max - 1]);
        let start = usize::from(i) * stride;
        let length = usize::from(p.length(usize::from(i))) * 3;
        report[6..6 + length].copy_from_slice(&frame[start..start + length]);
        require_management()?;
        send(&report)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_out_before_the_second_row_never_latches_the_batch() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let blocked = Arc::new(AtomicBool::new(false));
        let ports = Ports {
            physical: [1; 6],
            configured: [0; 6],
        };
        let mut sent = vec![];
        let result = with_management(&blocked, || {
            batch(strips::USB, &ports, &[33; 6 * 80 * 3], |row| {
                sent.push(row[1]);
                blocked.store(true, Ordering::Release);
                Ok(())
            })
        });
        assert!(result.is_err());
        assert_eq!(sent, [4]);
    }

    #[test]
    fn both_sizes_clear_spare_pixels_and_latch_with_the_last_row() -> Result<()> {
        let p = Ports {
            physical: [1, 8, 0, 0, 0, 0],
            configured: [0; 6],
        };
        for (pid, rows, limit, size) in [(strips::USB, 6, 80, 321), (strips::WIRELESS, 3, 120, 381)]
        {
            let mut output = vec![];
            let data = vec![33; rows * limit * 3];
            batch(pid, &p, &data, |x| {
                output.push(x.to_vec());
                Ok(())
            })?;
            assert_eq!(output.len(), rows);
            for (i, r) in output.iter().enumerate() {
                assert_eq!(r.len(), size);
                assert_eq!(
                    r[..6],
                    [
                        0,
                        if i + 1 == rows { 132 } else { 4 },
                        i as u8,
                        i as u8,
                        0,
                        limit as u8 - 1
                    ]
                );
                let n = usize::from(p.physical[i]) * 3;
                assert!(r[6..6 + n].iter().all(|&v| v == 33));
                assert!(r[6 + n..].iter().all(|&v| v == 0));
            }
            assert!(
                batch(pid, &p, &data[..data.len() - 3], |_| panic!(
                    "invalid batch"
                ))
                .is_err()
            );
        }
        Ok(())
    }
}
