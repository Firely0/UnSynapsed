//! Hints for a status refresh. Neither this listener nor its consumer
//! synthesizes a shortcut. Firmware and user assignments own the keys.
use super::{Device, Result, reports};

fn mapped(pid: u16) -> impl Iterator<Item = u8> {
    ["DKM_03", "DKM_D3", "DKM_D4", "DKM_DD"]
        .into_iter()
        .filter_map(move |key| reports::code(pid, key))
}

struct Filter {
    pid: u16,
    width: usize,
    held: u8,
}
impl Filter {
    fn released(&mut self, report: &[u8]) -> bool {
        let Some(keys) = reports::decode(report).filter(|v| v.len() == self.width) else {
            return false;
        };
        let next = mapped(self.pid).enumerate().fold(0, |bits, (i, code)| {
            bits | (u8::from(keys.contains(&code)) << i)
        });
        let released = self.held & !next != 0;
        self.held = next;
        released
    }
}

pub(in crate::catalog) struct BladeInput(Device, Filter);
impl BladeInput {
    pub(in crate::catalog) fn open(pid: u16) -> Option<Self> {
        if !matches!(pid, 0x02c6 | 0x02c7 | 0x02e0 | 0x02e1) {
            return None;
        }
        let check = |desc: &[u8]| {
            if reports::accepts_descriptor(desc) {
                super::SPECIAL
            } else {
                0
            }
        };
        #[cfg(target_os = "macos")]
        let mut devices = Device::open(pid, check).ok()?;
        #[cfg(not(target_os = "macos"))]
        let mut devices = super::open(pid, check).ok()?;
        if devices.len() != 1 {
            return None;
        }
        let (device, desc) = devices.pop()?;
        Some(Self(
            device,
            Filter {
                pid,
                width: reports::special_width(pid, &desc)?,
                held: 0,
            },
        ))
    }
    pub(in crate::catalog) fn changed(&mut self) -> Result<bool> {
        let mut report = [0; 256];
        let mut changed = false;
        for _ in 0..32 {
            #[cfg(target_os = "macos")]
            let n = self.0.read(&mut report)?;
            #[cfg(not(target_os = "macos"))]
            let n = self.0.read_timeout(&mut report, 0)?;
            if n == 0 {
                break;
            }
            changed |= self.1.released(&report[..n]);
        }
        Ok(changed)
    }
}
#[test]
fn blade_hints_consume_one_release_on_the_registered_collection_only() {
    for pid in [0x02c6, 0x02c7, 0x02e0, 0x02e1] {
        for code in [0x03, 0xd3, 0xd4, 0xdd, 0xd2, 0x11] {
            let mut f = Filter {
                pid,
                width: 15,
                held: 0,
            };
            let mut down = [0; 16];
            down[0] = 4;
            down[1] = code;
            assert!(!f.released(&down));
            assert!(!f.released(&down));
            assert!(!f.released(&[0; 16]));
            assert!(!f.released(&[4; 22]));
            down[1] = 0;
            assert_eq!(
                f.released(&down),
                matches!(code, 3 | 0xd3 | 0xd4) || (code == 0xdd && matches!(pid, 0x02c7 | 0x02e1))
            );
            assert!(!f.released(&down));
        }
    }
}
