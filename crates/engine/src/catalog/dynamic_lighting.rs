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
    0x00da, 0x023e, 0x0243, 0x024e, 0x0257, 0x0258, 0x025a, 0x025d, 0x0266, 0x0269, 0x026b, 0x026c,
    0x0282, 0x0287, 0x028d, 0x028f, 0x0292, 0x0293, 0x0295, 0x0298, 0x02a1, 0x02a3, 0x02a5, 0x02a6,
    0x02a7, 0x02b0, 0x02b1, 0x02b3, 0x02b6, 0x02b7, 0x02b8, 0x02b9, 0x02c4, 0x02c5, 0x02c6, 0x02c7,
    0x02cc, 0x02cd, 0x02cf, 0x02d0, 0x02d1, 0x02d4, 0x02d7, 0x02d8, 0x02f0, 0x0a22, 0x0a23, 0x0a24,
    0xb00a,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    App,
    Windows,
    /// A matching lighting controller couldn't be checked. Hold off
    /// on edits until an independent read resolves it.
    Unverified,
}

// Wired Kraken uses an output/input pair. Its 40/84 status query must
// never be sent as a standard 0F/90 feature report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Endpoint {
    Report(u8),
    Kraken,
}

pub(super) fn address(pid: u16) -> Option<Endpoint> {
    let p = PRODUCTS.get(&pid)?;
    if !matches!(p.variant, "Main" | "Receiver") || p.dedicated() || p.bluetooth {
        return None;
    }
    // Device-specific lighting manifests and the Force Chroma readers
    // in SagePC, ValkyrieT3, BillieT3H, BillieT1 and KrystalT3. Several
    // other headsets implement only SET, which cannot verify a handoff.
    match pid {
        0x1013 => return Some(Endpoint::Report(0)), // SagePC owns its transaction counter.
        0x567 | 0x568 | 0x59f | 0x5b6 => return Some(Endpoint::Report(0x1f)),
        0x56d => return Some(Endpoint::Kraken),
        _ if MODELS.binary_search(&p.model).is_err() => return None,
        _ => {}
    }
    let mut tx = p.controls.iter().filter_map(|c| {
        if let Control::Chroma(id) = c {
            Some(*id)
        } else {
            None
        }
    });
    let id = tx.next()?;
    tx.next().is_none().then_some(Endpoint::Report(id))
}

pub(crate) fn receiver_query(l: &Link, tx: u8) -> bool {
    tx == 0x1f
        && l.io.paired_receiver().is_none()
        && address(l.pid) == Some(Endpoint::Report(tx))
        && PRODUCTS[&l.pid].mouse_receiver()
}

fn request(l: &mut Link, tx: u8, write: Option<bool>) -> Result<bool> {
    ensure!(
        l.io.paired_receiver().is_none(),
        "Connect the device directly"
    );
    if let Some(enabled) = write {
        l.request(tx, 15, 0x10, 1, &[u8::from(enabled)])?;
        return Ok(enabled);
    }
    let reply = l.request(tx, 15, 0x90, 1, &[])?;
    match reply.as_slice() {
        [0] => Ok(false),
        [1] => Ok(true),
        // rzDevice25.getForceChromaCtrl reads data[0] on a nonempty
        // success. Accept padding on mouse receivers only after an
        // independent read confirms the entire zero-padded response.
        [value @ 0..=1, padding @ ..]
            if receiver_query(l, tx) && padding.iter().all(|&v| v == 0) =>
        {
            ensure!(
                l.request(crate::link::fresh_transaction(), 15, 0x90, 1, &[])? == reply,
                "Unstable lighting control reply"
            );
            Ok(*value == 1)
        }
        _ => anyhow::bail!("Invalid lighting control reply"),
    }
}

fn owner(enabled: bool) -> Owner {
    if enabled { Owner::App } else { Owner::Windows }
}

// Keep one scoped handle across both reads, the optional stop and the
// single write. A write result alone never establishes the new owner.
#[cfg(windows)]
fn operate(
    pid: u16,
    endpoint: Endpoint,
    expected: Option<Owner>,
    stop: impl FnMut() -> Result<()>,
) -> Result<Owner> {
    let run = |io: &mut dyn FnMut(Option<bool>) -> Result<bool>| {
        if let Some(previous) = expected {
            change(previous, stop, io)
        } else {
            io(None).map(owner)
        }
    };
    match endpoint {
        Endpoint::Report(tx) => {
            let mut link = PRODUCTS[&pid].open_controls()?;
            if expected.is_none() {
                link.io = Box::new(crate::link::ReadOnly(link.io));
            }
            run(&mut |value| request(&mut link, tx, value))
        }
        Endpoint::Kraken => {
            let mut headset = super::sound::wired::open(pid, false)?;
            run(&mut |value| headset.force_chroma(value))
        }
    }
}

fn change(
    expected: Owner,
    mut stop: impl FnMut() -> Result<()>,
    mut io: impl FnMut(Option<bool>) -> Result<bool>,
) -> Result<Owner> {
    let next = match expected {
        Owner::App => Owner::Windows,
        Owner::Windows => Owner::App,
        Owner::Unverified => anyhow::bail!("Refresh the device before switching lighting control."),
    };
    ensure!(
        owner(io(None)?) == expected,
        "Lighting control changed. Refresh before switching."
    );
    if expected == Owner::App {
        stop()?;
        ensure!(
            owner(io(None)?) == expected,
            "Lighting control changed while stopping effects. Refresh and try again."
        );
    }
    let sent = io(Some(next == Owner::App));
    // A transport timeout may follow an accepted command. Never repeat the
    // write or invert an unknown result. Only an independent read confirms it.
    let actual =
        owner(io(None).context("Could not verify the lighting controller. Refresh the device.")?);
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
pub fn blocked(owners: &Owners, pid: u16) -> Option<&'static str> {
    match owners.get(&pid) {
        None | Some(Owner::App) => None,
        Some(Owner::Windows) => Some(
            "Windows Dynamic Lighting is selected. Switch to UnSynapsed in Settings → Lighting → Windows Dynamic Lighting.",
        ),
        Some(Owner::Unverified) => {
            Some("Could not verify the lighting controller. Refresh the device.")
        }
    }
}

#[cfg(windows)]
fn lamps() -> Result<Vec<u16>> {
    let api = hidapi::HidApi::new()?;
    let mut paths = std::collections::BTreeSet::new();
    Ok(api
        .device_list()
        .filter(|d| {
            d.vendor_id() == 0x1532
                && matches!(d.bus_type(), hidapi::BusType::Usb)
                && (d.usage_page(), d.usage()) == (0x59, 1)
                && crate::catalog::units::hid(d)
                && paths.insert(d.path())
        })
        .map(|d| d.product_id())
        .collect())
}

/// Read-only support output. Keep paths, serials and raw reports out.
#[cfg(windows)]
pub fn diagnostic(pid: u16) -> Option<&'static str> {
    let endpoint = address(pid)?;
    if !supported() || crate::TEST_SUPPORT {
        return None;
    }
    let Ok(unit) = super::units::unique_usb(pid) else {
        return Some("No unique USB attachment");
    };
    super::units::Scope::Device(unit).run(|| {
        let Ok(lamps) = lamps() else {
            return Some("Cannot enumerate LampArrays");
        };
        match lamps.iter().filter(|&&id| id == pid).count() {
            0 => Some("No USB LampArray"),
            1 => Some(match operate(pid, endpoint, None, || Ok(())) {
                Ok(Owner::App) => "UnSynapsed",
                Ok(Owner::Windows) => "Windows",
                Err(e) if e.is::<crate::link::DeviceStatus>() => "Device declined control query",
                _ => "No verified control reply",
            }),
            _ => Some("Multiple USB LampArrays"),
        }
    })
}

#[cfg(windows)]
pub fn scan(usb: &[u16], arrivals: &BTreeMap<u16, crate::catalog::units::Unit>) -> Owners {
    let mut out = Owners::default();
    if crate::TEST_SUPPORT || !supported() || !usb.iter().any(|&pid| address(pid).is_some()) {
        return out;
    }
    let Ok(devices) = lamps() else { return out };
    for &pid in usb {
        if let Some(owner) = observe(pid, arrivals.get(&pid).copied(), &devices, |tx| {
            operate(pid, tx, None, || Ok(()))
        }) {
            out.insert(pid, owner);
        }
    }
    out
}

// A known product with a USB LampArray can already be Windows-owned
// on its first appearance. A failed first read cannot grant permission.
#[cfg(any(windows, test))]
fn observe(
    pid: u16,
    arrival: Option<crate::catalog::units::Unit>,
    lamps: &[u16],
    inspect: impl FnOnce(Endpoint) -> Result<Owner>,
) -> Option<Owner> {
    let tx = address(pid)?;
    let mut matches = lamps.iter().filter(|&&id| id == pid);
    matches.next()?;
    let Some(unit) = arrival.filter(|u| u.pid == pid && !u.bluetooth && matches.next().is_none())
    else {
        return Some(Owner::Unverified);
    };
    Some(
        crate::catalog::units::Scope::Device(unit)
            .run(|| inspect(tx))
            .unwrap_or(Owner::Unverified),
    )
}

#[cfg(windows)]
pub fn switch(pid: u16, expected: Owner, stop: impl FnMut() -> Result<()>) -> Result<Owner> {
    ensure!(
        !crate::TEST_SUPPORT
            && crate::catalog::units::selected().is_some_and(|u| u.pid == pid && !u.bluetooth)
            && expected != Owner::Unverified
            && supported()
            && lamps()?.iter().filter(|&&id| id == pid).count() == 1,
        "Reconnect one compatible USB device, then refresh."
    );
    let endpoint = address(pid).context("This connection cannot switch lighting control")?;
    operate(pid, endpoint, Some(expected), stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    #[test]
    fn a_matching_lamp_needs_a_verified_owner_even_on_first_discovery() {
        use crate::catalog::units::{self, Unit};
        let pid = 0x025a;
        let unit = Unit::new(pid, b"keyboard", 1);
        let no_open = |_| -> Result<Owner> { panic!("not an unambiguous direct lamp") };
        assert_eq!(observe(pid, Some(unit), &[], no_open), None);
        assert_eq!(observe(0x011a, None, &[0x011a], no_open), None);
        for (arrival, lamps) in [
            (None, vec![pid]),
            (Some(unit), vec![pid, pid]),
            (Some(unit.endpoint(0x025c)), vec![pid]),
            (Some(Unit::paired(pid, b"keyboard")), vec![pid]),
        ] {
            assert_eq!(
                observe(pid, arrival, &lamps, no_open),
                Some(Owner::Unverified)
            );
        }
        assert_eq!(
            observe(pid, Some(unit), &[pid], |_| anyhow::bail!("no reply")),
            Some(Owner::Unverified)
        );
        for owner in [Owner::Windows, Owner::App] {
            assert_eq!(
                observe(pid, Some(unit), &[pid], |tx| {
                    assert_eq!(tx, Endpoint::Report(0x1f));
                    assert_eq!(units::selected(), Some(unit));
                    Ok(owner)
                }),
                Some(owner)
            );
        }
    }

    #[test]
    fn lighting_handoff_requires_a_direct_supported_chroma_route() {
        assert!(MODELS.windows(2).all(|ids| ids[0] < ids[1]));
        assert!(
            MODELS
                .iter()
                .all(|&model| address(model) == Some(Endpoint::Report(0x1f)))
        );
        assert!(
            PRODUCTS
                .values()
                .filter(|p| p.bluetooth)
                .all(|p| address(p.pid).is_none())
        );
        assert_eq!(address(0x007d), Some(Endpoint::Report(0x1f)));
        assert_eq!(address(0x1013), Some(Endpoint::Report(0)));
        assert_eq!(address(0x56d), Some(Endpoint::Kraken));
        for pid in [0x567, 0x568, 0x59f, 0x5b6] {
            assert_eq!(address(pid), Some(Endpoint::Report(0x1f)));
        }
        for pid in [
            0x56b, 0x56c, 0x574, 0x587, 0x588, 0x5b9, 0x549, 0xa4c, 0xffff,
        ] {
            assert_eq!(address(pid), None, "{pid:04x}");
        }
        assert_eq!(address(0x025d), Some(Endpoint::Report(0x1f)));
        for pid in [0x021e, 0x025e, 0x02e3, 0x02ea] {
            assert_eq!(address(pid), None);
        }
    }
    #[test]
    fn a_wireless_owner_can_retry_a_read_but_never_guess_or_retry_a_write() {
        struct Receiver {
            records: VecDeque<(u8, Vec<u8>)>,
            ids: Rc<RefCell<Vec<u8>>>,
            last: [u8; 90],
            paired: bool,
        }
        impl crate::link::Transport for Receiver {
            fn paired_receiver(&self) -> Option<(u16, bool)> {
                self.paired.then_some((0xa4, false))
            }
            fn send(&mut self, report: &[u8; 90]) -> Result<()> {
                assert!(crate::link::valid_checksum(report));
                assert_eq!(&report[5..8], &[1, 15, 0x90]);
                let (status, data) = self.records.pop_front().unwrap();
                self.ids.borrow_mut().push(report[1]);
                let mut b = *report;
                b[0] = status;
                b[5] = data.len() as u8;
                b[8..8 + data.len()].copy_from_slice(&data);
                b[88] = b[2..88].iter().fold(0, |a, b| a ^ b);
                self.last = b;
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                Ok(self.last)
            }
        }
        let read = |pid, paired, records: Vec<(u8, Vec<u8>)>| {
            let ids = Rc::new(RefCell::new(vec![]));
            let mut l = Link {
                pid,
                io: Box::new(Receiver {
                    ids: ids.clone(),
                    records: records.into(),
                    last: [0; 90],
                    paired,
                }),
            };
            (request(&mut l, 0x1f, None), ids.take())
        };
        for pid in [0xab, 0xcd, 0xd7, 0xb0, 0x7d] {
            for v in 0..=1 {
                let padded = (2, vec![v, 0, 0]);
                let (value, ids) = read(pid, false, vec![padded.clone(), padded.clone()]);
                assert_eq!(value.unwrap(), v == 1);
                assert!(matches!(ids.as_slice(), [31, 0..=30]));
                let (value, ids) = read(pid, false, vec![(4, vec![]), (2, vec![v])]);
                assert_eq!(value.unwrap(), v == 1);
                assert!(matches!(ids.as_slice(), [31, 0..=30]));
                for other in [vec![1 - v, 0, 0], vec![v], vec![v, 1, 0]] {
                    assert!(
                        read(pid, false, vec![padded.clone(), (2, other)])
                            .0
                            .is_err()
                    );
                }
            }
            let (value, ids) = read(pid, false, vec![(4, vec![]); 4]);
            assert!(value.is_err());
            assert_eq!(ids.len(), 4);
            for malformed in [vec![], vec![1, 5], vec![2], vec![2, 0]] {
                assert!(read(pid, false, vec![(2, malformed)]).0.is_err());
            }
            assert!(read(pid, true, vec![]).0.is_err());
        }
        for pid in [0xaa, 0x25a, 0x56d] {
            assert!(read(pid, false, vec![(2, vec![1, 0])]).0.is_err());
        }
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
        run_for(0x75, expected, replies, stop)
    }
    fn run_for(pid: u16, expected: Owner, replies: &[u8], stop: bool) -> (Result<Owner>, Vec<u8>) {
        let writes = Rc::new(RefCell::new(vec![]));
        let mut link = Link {
            pid,
            io: Box::new(Mock {
                replies: replies.iter().copied().collect(),
                writes: writes.clone(),
                header: [0; 90],
            }),
        };
        let result = change(
            expected,
            || {
                ensure!(stop, "Cannot stop");
                Ok(())
            },
            |value| request(&mut link, 0x1f, value),
        );
        (result, writes.take())
    }
    #[test]
    fn ornata_v2_requires_a_lamp_and_a_readable_owner_before_handoff() {
        let pid = 0x025d;
        let unit = crate::catalog::units::Unit::new(pid, b"Ornata", 1);
        assert_eq!(observe(pid, Some(unit), &[], |_| panic!()), None);
        assert_eq!(
            observe(pid, Some(unit), &[pid], |_| anyhow::bail!("unreadable")),
            Some(Owner::Unverified)
        );
        let (failed, writes) = run_for(pid, Owner::Windows, &[1], false);
        assert!(failed.is_err() && writes.is_empty());
        let (owner, writes) = run_for(pid, Owner::Windows, &[0, 1], false);
        assert_eq!(owner.unwrap(), Owner::App);
        assert_eq!(writes, [1]);
    }

    #[test]
    fn handoff_stops_effects_then_resamples_and_checks_independent_readback() {
        use Owner::*;
        let (result, writes) = run(Unverified, &[], true);
        assert!(result.is_err() && writes.is_empty());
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
        for (expected, replies, written) in [(App, &[1, 1, 2][..], 0), (Windows, &[0, 2], 1)] {
            let (result, writes) = run(expected, replies, true);
            assert!(result.unwrap_err().to_string().contains("Could not verify"));
            assert_eq!(writes, [written]);
        }
    }
}
