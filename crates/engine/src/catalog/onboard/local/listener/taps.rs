//! Seiren V3 notifications are discrete gestures, independent of the mute
//! state. Opening this listener never changes button mode or captures audio.
use super::*;
use crate::catalog::units::{self, Scope, Unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapGesture {
    Single,
    Double,
    Triple,
    Hold,
}

/// Report 05, event 43h on the V3 family's protocol 2.5 event collection.
/// The dispatcher indexes mappings by tap mode, ignoring function number.
struct Layout(usize);

impl Layout {
    fn from_descriptor(desc: &[u8]) -> Option<Self> {
        let mut size = 0;
        reports::private_report(
            desc,
            5,
            |n| {
                size = n as usize;
                (3..=63).contains(&n)
            },
            true,
        )
        .then_some(Self(1 + size))
    }

    fn decode(&self, report: &[u8], windows: bool) -> Option<TapGesture> {
        // Windows can pad to the longest report on the collection.
        let [5, 0x43, mode, _function, padding @ ..] = report else {
            return None;
        };
        if report.len() < self.0
            || report.len() > 64
            || (!windows && report.len() != self.0)
            || padding.iter().any(|&b| b != 0)
        {
            return None;
        }
        match mode {
            0 => Some(TapGesture::Single),
            1 => Some(TapGesture::Double),
            2 => Some(TapGesture::Triple),
            3 => Some(TapGesture::Hold),
            _ => None,
        }
    }
}

pub struct TapInput {
    input: Device,
    layout: Layout,
}
impl TapInput {
    pub fn supported(pid: u16) -> bool {
        reports::tap_interface(pid).is_some()
    }

    pub fn open(unit: Unit) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT
                && Self::supported(unit.pid)
                && !unit.bluetooth
                && units::accepts(unit.pid, || Some(unit)),
            "Select the connected Seiren microphone."
        );
        let accepts = |d: &[u8]| {
            if Layout::from_descriptor(d).is_some() {
                1 << 5
            } else {
                0
            }
        };
        let devices = Scope::Device(unit).run(|| {
            #[cfg(target_os = "macos")]
            let open_taps = Device::open;
            #[cfg(not(target_os = "macos"))]
            let open_taps = open;
            open_taps(unit.pid, accepts)
        })?;
        let [(input, desc)] = <[_; 1]>::try_from(devices)
            .ok()
            .context("No unique Seiren tap input. Check USB and HID permissions.")?;
        let layout = Layout::from_descriptor(&desc).context("Unexpected Seiren tap descriptor.")?;
        let dev = Self { input, layout };
        dev.poll()?; // Drop anything queued before this session.
        Ok(dev)
    }

    /// Return at most one gesture per poll. Never replay a backlog.
    pub fn poll(&self) -> Result<Option<TapGesture>> {
        let mut latest = None;
        let mut buf = [0; 256];
        for _ in 0..64 {
            #[cfg(target_os = "macos")]
            let n = self.input.read(&mut buf)?;
            #[cfg(not(target_os = "macos"))]
            let n = self.input.read_timeout(&mut buf, 0)?;
            if n == 0 {
                return Ok(latest);
            }
            if let Some(gesture) = self.layout.decode(&buf[..n], cfg!(windows)) {
                latest = Some(gesture);
            }
        }
        anyhow::bail!("Seiren tap input is busy. Try again.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: [u8; 17] = [
        5, 1, 9, 0, 0xa1, 1, 0x85, 5, 9, 3, 0x75, 8, 0x95, 15, 0x81, 0, 0xc0,
    ];

    #[test]
    fn seiren_taps_require_the_correct_interface_and_private_report() {
        for &pid in crate::catalog::PRODUCTS.keys() {
            let expected = match pid {
                0x56a => 2,
                0x56f | 0x58e | 0x5a6 => 3,
                _ => {
                    assert!(!TapInput::supported(pid));
                    continue;
                }
            };
            assert!(TapInput::supported(pid));
            for i in -1..=4 {
                assert_eq!(reports::input_interface(pid, i), i == expected);
            }
            assert!(TapInput::open(Unit::new(pid, b"test", 1)).is_err());
        }
        for (index, byte) in [(3, 6), (7, 4), (9, 2), (11, 1), (13, 2), (13, 64)] {
            let mut bad = DESC;
            bad[index] = byte;
            assert!(Layout::from_descriptor(&bad).is_none());
        }
        assert!(Layout::from_descriptor(&[DESC, DESC].concat()).is_none());
    }

    #[test]
    fn seiren_taps_cannot_be_inferred_from_keys_volume_or_mute() {
        use TapGesture::*;
        let layout = Layout::from_descriptor(&DESC).unwrap();
        let mut packet = [0; 16];
        for (mode, gesture) in [Single, Double, Triple, Hold].into_iter().enumerate() {
            packet[..4].copy_from_slice(&[5, 0x43, mode as u8, 7]);
            assert_eq!(layout.decode(&packet, false), Some(gesture));
            assert_eq!(layout.decode(&packet[..15], true), None);
            let padded = [&packet[..], &[0; 48]].concat();
            assert_eq!(layout.decode(&padded, true), Some(gesture));
            assert_eq!(layout.decode(&padded, false), None);
        }
        for (index, byte) in [(0, 4), (0, 9), (1, 0x44), (1, 0), (2, 4), (15, 1)] {
            let mut bad = packet;
            bad[index] = byte;
            assert_eq!(layout.decode(&bad, true), None);
        }
    }
}
