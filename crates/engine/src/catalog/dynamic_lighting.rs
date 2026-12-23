//! Windows Dynamic Lighting. A manifest flag alone is not enough. Only
//! offer handoff on a direct USB route with its own HID LampArray and a
//! readable, reversible Force Chroma Control command.
use super::{Control, Link, PRODUCTS};
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use std::collections::BTreeMap;

// isWDLSupported in the lighting manifests, keyed by base model, not PID.
// The Chroma transaction for each physical route comes from the catalog.
const MODELS: &[u16] = &[
    0x0075, 0x007c, 0x0084, 0x008d, 0x008f, 0x00aa, 0x00af, 0x00c7, 0x00cc, 0x00d0, 0x00d3, 0x00d6,
    0x00da, 0x023e, 0x0243, 0x024e, 0x0257, 0x0258, 0x025a, 0x0266, 0x0269, 0x026b, 0x026c, 0x0282,
    0x0287, 0x028d, 0x028f, 0x0292, 0x0293, 0x0295, 0x0298, 0x02a1, 0x02a3, 0x02a5, 0x02a6, 0x02a7,
    0x02b0, 0x02b1, 0x02b3, 0x02b6, 0x02b7, 0x02b8, 0x02b9, 0x02c4, 0x02c5, 0x02c6, 0x02c7, 0x02cc,
    0x02cd, 0x02cf, 0x02d0, 0x02d1, 0x02d4, 0x02d7, 0x02d8, 0x02f0, 0x0a22, 0x0a23, 0x0a24, 0xb00a,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    App,
    Windows,
}

pub(super) fn address(pid: u16) -> Option<u8> {
    let p = PRODUCTS.get(&pid)?;
    if !matches!(p.variant, "Main" | "Receiver")
        || p.dedicated()
        || MODELS.binary_search(&p.model).is_err()
    {
        return None;
    }
    let mut tx = p.controls.iter().filter_map(|c| {
        if let Control::Chroma(id) = c {
            Some(*id)
        } else {
            None
        }
    });
    let id = tx.next()?;
    tx.next().is_none().then_some(id)
}
fn read(l: &mut Link, tx: u8) -> Result<Owner> {
    match l.request(tx, 15, 0x90, 1, &[])?.as_slice() {
        [0] => Ok(Owner::Windows),
        [1] => Ok(Owner::App),
        _ => anyhow::bail!("Invalid lighting control reply"),
    }
}

fn change(l: &mut Link, expected: Owner, mut stop: impl FnMut() -> Result<()>) -> Result<Owner> {
    let tx = address(l.pid).context("This connection cannot switch lighting control")?;
    ensure!(
        l.io.paired_receiver().is_none(),
        "Connect the device directly"
    );
    ensure!(
        read(l, tx)? == expected,
        "Lighting control changed. Refresh before switching."
    );
    if expected == Owner::App {
        stop()?;
        ensure!(
            read(l, tx)? == expected,
            "Lighting control changed while stopping effects. Refresh and try again."
        );
    }
    let next = if expected == Owner::App {
        Owner::Windows
    } else {
        Owner::App
    };
    let sent = l.request(tx, 15, 0x10, 1, &[u8::from(next == Owner::App)]);
    // A transport timeout may follow an accepted command. Never repeat the
    // write or invert an unknown result. Only an independent read confirms it.
    let actual =
        read(l, tx).context("Could not verify the lighting controller. Refresh the device.")?;
    if actual != next {
        sent?;
        anyhow::bail!("The lighting controller did not change. Refresh the device and try again.");
    }
    Ok(actual)
}

#[cfg(windows)]
pub fn supported() -> bool {
    static SUPPORTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        use windows_sys::{Win32::System::Registry::*, core::w};
        let sub = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        let mut build = [0u16; 16];
        let mut size = std::mem::size_of_val(&build) as u32;
        // Both values are read into fixed buffers and the returned types
        // are constrained to REG_SZ and REG_DWORD respectively.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                sub,
                w!("CurrentBuildNumber"),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                build.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc != 0 {
            return false;
        }
        let build = String::from_utf16_lossy(&build)
            .trim_end_matches('\0')
            .parse::<u32>()
            .unwrap_or(0);
        if build != 22621 {
            return build >= 22631;
        }
        let mut rev = 0u32;
        size = 4;
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                sub,
                w!("UBR"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut rev as *mut u32).cast(),
                &mut size,
            )
        };
        rc == 0 && rev >= 2506
    });
    *SUPPORTED
}

#[cfg(windows)]
pub type Owners = BTreeMap<u16, Owner>;

#[cfg(windows)]
fn lamps() -> Result<Vec<u16>> {
    let api = hidapi::HidApi::new()?;
    Ok(api
        .device_list()
        .filter(|d| crate::catalog::units::hid(d))
        .filter(|d| {
            d.vendor_id() == 0x1532
                && matches!(d.bus_type(), hidapi::BusType::Usb)
                && (d.usage_page(), d.usage()) == (0x59, 1)
        })
        .map(|d| d.product_id())
        .collect())
}

#[cfg(windows)]
pub fn scan(usb: &[u16]) -> Owners {
    let mut out = Owners::default();
    if !supported() || !usb.iter().any(|&pid| address(pid).is_some()) {
        return out;
    }
    let Ok(devices) = lamps() else { return out };
    for &pid in usb {
        let Some(tx) = address(pid) else { continue };
        if devices.iter().filter(|&&id| id == pid).count() == 1
            && let Ok(mut link) = PRODUCTS[&pid].open_controls()
            && let Ok(owner) = read(&mut link, tx)
        {
            out.insert(pid, owner);
        }
    }
    out
}

#[cfg(windows)]
pub fn switch(pid: u16, expected: Owner, stop: impl FnMut() -> Result<()>) -> Result<Owner> {
    ensure!(
        supported()
            && address(pid).is_some()
            && lamps()?.iter().filter(|&&id| id == pid).count() == 1,
        "Reconnect one compatible USB device, then refresh."
    );
    change(&mut PRODUCTS[&pid].open_controls()?, expected, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    #[test]
    fn lighting_handoff_requires_a_direct_supported_chroma_route() {
        assert!(MODELS.windows(2).all(|ids| ids[0] < ids[1]));
        assert!(MODELS.iter().all(|&model| address(model) == Some(0x1f)));
        assert!(
            PRODUCTS
                .values()
                .filter(|p| p.bluetooth)
                .all(|p| address(p.pid).is_none())
        );
        assert_eq!(address(0x007d), Some(0x1f));
        assert_eq!(address(0xffff), None);
    }
    struct Mock {
        replies: VecDeque<u8>,
        writes: Rc<RefCell<Vec<u8>>>,
        header: [u8; 90],
    }
    impl crate::link::Transport for Mock {
        fn send(&mut self, report: &[u8; 90]) -> Result<()> {
            assert_eq!(report[1], 0x1f);
            assert_eq!(&report[5..7], &[1, 15]);
            self.header = *report;
            if report[7] == 0x10 {
                self.writes.borrow_mut().push(report[8]);
            } else {
                assert_eq!(report[7], 0x90);
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut b = self.header;
            b[0] = 2;
            if b[7] == 0x90 {
                b[8] = self.replies.pop_front().unwrap();
            }
            b[88] = b[2..88].iter().fold(0, |acc, v| acc ^ v);
            Ok(b)
        }
    }
    fn run(expected: Owner, replies: &[u8], stop: bool) -> (Result<Owner>, Vec<u8>) {
        let writes = Rc::new(RefCell::new(vec![]));
        let mut link = Link {
            pid: 0x75,
            io: Box::new(Mock {
                replies: replies.iter().copied().collect(),
                writes: writes.clone(),
                header: [0; 90],
            }),
        };
        let result = change(&mut link, expected, || {
            ensure!(stop, "Cannot stop");
            Ok(())
        });
        (result, writes.take())
    }
    #[test]
    fn handoff_stops_effects_then_resamples_and_checks_independent_readback() {
        use Owner::*;
        let (result, writes) = run(App, &[1, 1, 0], true);
        assert_eq!(result.unwrap(), Windows);
        assert_eq!(writes, [0]);
        let (result, writes) = run(Windows, &[0, 1], false);
        assert_eq!(result.unwrap(), App);
        assert_eq!(writes, [1]);
        for (replies, stop) in [
            (&[0][..], true),
            (&[2], true),
            (&[1, 0], true),
            (&[1], false),
        ] {
            let (result, writes) = run(App, replies, stop);
            assert!(result.is_err() && writes.is_empty());
        }
        let (result, writes) = run(App, &[1, 1, 1], true);
        assert!(result.is_err());
        assert_eq!(writes, [0]);
    }
}
