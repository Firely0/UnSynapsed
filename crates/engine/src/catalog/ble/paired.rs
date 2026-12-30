//! Connected peripherals only. No discovery, bonding, or background access
//! to Bluetooth before the user chooses Scan. A worker session pins the
//! OS device identity and shares one notification subscription per route.
use super::{transport::Target, *};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Weak,
    time::{Duration, Instant},
};

struct Entry {
    target: Target,
    live: Weak<Connection>,
}
thread_local! {static DEVICES:RefCell<BTreeMap<Unit,Entry>>=const{RefCell::new(BTreeMap::new())};}

pub(crate) fn known_units() -> Vec<Unit> {
    DEVICES.with_borrow_mut(|all| {
        // Entries are always replaced as a set on one BlueZ bus. With
        // several devices use a single snapshot instead of a separate
        // synchronous D-Bus timeout for each. Only test already known paths.
        #[cfg(target_os = "linux")]
        let snapshot = (all.len() > 1).then(|| {
            all.values()
                .next()
                .and_then(|entry| entry.target.snapshot().ok())
        });
        all.retain(|&unit, d| {
            #[cfg(target_os = "macos")]
            let active = d.target.active();
            #[cfg(target_os = "linux")]
            let active = match &snapshot {
                Some(tree) => tree
                    .as_ref()
                    .is_some_and(|t| t.active(&d.target.key, d.target.family)),
                None => d.target.active(),
            };
            let active = active && d.live.upgrade().is_none_or(|io| io.unbroken());
            if !active {
                numbered::disconnected(unit, d.target.key.as_str());
            }
            active
        });
        all.keys().copied().collect()
    })
}

pub(super) fn current(io: &Rc<Connection>) -> Result<()> {
    DEVICES.with_borrow(|all| {
        let unit = unique(io.pid, all.keys())?;
        let entry = &all[&unit];
        ensure!(
            entry.target.active() && entry.live.ptr_eq(&Rc::downgrade(io)) && io.unbroken(),
            "Bluetooth connection changed. Stop playback and scan again."
        );
        Ok(())
    })
}

pub(super) fn shared(pid: u16) -> Result<Shared> {
    let _limit = deadline::operation();
    DEVICES.with_borrow_mut(|all| {
        let unit = unique(pid, all.keys())?;
        let entry = all
            .get_mut(&unit)
            .context("Scan paired Bluetooth devices first")?;
        let access = service::Service::path(entry.target.key.as_str()).enter()?;
        ensure!(
            entry.target.active(),
            "Bluetooth device disconnected. Check the connection and scan again."
        );
        if let Some(io) = entry.live.upgrade() {
            ensure!(io.unbroken(), "Bluetooth disconnected");
            return Ok((io, access));
        }
        let mut io = Connection::connect(&entry.target)?;
        ensure!(io.pid == pid, "Bluetooth product changed. Scan again.");
        ensure!(io.unbroken(), "Bluetooth disconnected");
        io.stream().bind(unit)?;
        if units::selected() == Some(unit) {
            io.register(unit, entry.target.key.as_str())?;
        }
        let io = Rc::new(io);
        entry.live = Rc::downgrade(&io);
        Ok((io, access))
    })
}

fn identity(pid: u16, key: &str) -> Unit {
    if pid == crate::catalog::onboard::pod::PID {
        #[cfg(target_os = "linux")]
        if let Some(addr) = key.rsplit_once("/dev_").map(|(_, s)| s.replace('_', ":"))
            && let Ok(id) = pod::InputId::address(&addr)
        {
            return id.unit();
        }
        #[cfg(target_os = "macos")]
        if let Ok(id) = pod::InputId::serial(key) {
            return id.unit();
        }
    }
    Unit::paired(pid, key.as_bytes())
}

pub fn scan_for(target: Option<u16>) -> Result<()> {
    let _limit = deadline::operation();
    let wanted = target
        .map(|pid| Family::of(pid).context("Unsupported Bluetooth device"))
        .transpose()?;
    let candidates = transport::candidates(wanted)?;
    ensure!(
        candidates.len() <= 32,
        "Too many Bluetooth devices. Connect one at a time."
    );
    let mut found = BTreeMap::new();

    let mut error = None;
    let deadline = Instant::now() + Duration::from_secs(15);
    for device in candidates {
        ensure!(
            Instant::now() < deadline,
            "Bluetooth scan took too long. Scan again."
        );
        if units::selected().is_some_and(|u| identity(u.pid, device.key.as_str()) != u) {
            continue;
        }
        let _access = service::Service::path(device.key.as_str()).enter()?;
        // Reusing a subscription avoids stealing it from an open editor.
        let previous = DEVICES.with_borrow(|all| {
            all.iter()
                .find(|(_, e)| e.target.key == device.key && e.target.family == device.family)
                .map(|(&unit, e)| (unit, e.live.upgrade()))
        });
        if let Some((unit, _)) = &previous
            && target.is_none_or(|pid| pid == unit.pid)
            && identity(unit.pid, device.key.as_str()) == *unit
            && let Some(checked) = device.numbered(*unit)
        {
            if let Err(e) = checked {
                error = Some(e);
                continue;
            }
            ensure!(
                found
                    .insert(
                        *unit,
                        Entry {
                            target: device,
                            live: Weak::new()
                        }
                    )
                    .is_none(),
                "Ambiguous Bluetooth service"
            );
            continue;
        }
        let current = previous.and_then(|(_, io)| io);
        let result = if let Some(io) = current {
            io.recheck(device.family).map(|_| io)
        } else {
            Connection::connect(&device).map(Rc::new)
        };
        let io = match result {
            Ok(io) if io.unbroken() => io,
            Ok(_) => {
                error = Some(anyhow::anyhow!("Bluetooth disconnected"));
                continue;
            }
            Err(e) => {
                error = Some(e);
                continue;
            }
        };
        let pid = io.pid;
        if target.is_some_and(|t| t != pid) {
            continue;
        }
        ensure!(
            Family::of(pid) == Some(device.family),
            "Inconsistent Bluetooth identity"
        );
        let unit = identity(pid, device.key.as_str());
        ensure!(
            found
                .insert(
                    unit,
                    Entry {
                        target: device,
                        live: Rc::downgrade(&io)
                    }
                )
                .is_none(),
            "Ambiguous Bluetooth service"
        );
    }
    deadline::check()?;
    let empty = found.is_empty();
    DEVICES.with_borrow_mut(|all| {
        for (&unit, entry) in all.iter() {
            if found
                .get(&unit)
                .is_none_or(|next| next.target.key != entry.target.key)
            {
                numbered::disconnected(unit, entry.target.key.as_str());
            }
        }
        *all = found;
    });
    if empty {
        if let Some(e) = error {
            return Err(e.context("No supported paired device responded"));
        }
        bail!(
            "No supported paired Bluetooth device found. Connect it in system settings and scan again."
        )
    }
    Ok(())
}

pub(super) const INFO: u128 = 0x0000180a_0000_1000_8000_00805f9b34fb;
pub(super) const PNP: u128 = 0x00002a50_0000_1000_8000_00805f9b34fb;
pub(super) fn uuid(id: u128) -> String {
    let s = format!("{id:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..]
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uuids_follow_wire_order() {
        assert_eq!(uuid(PNP), "00002a50-0000-1000-8000-00805f9b34fb");
        assert_eq!(
            uuid(Family::Rz30.ids()[1]),
            "52401524-f97c-7f90-0e7f-6c6f4e36db1c"
        );
    }
    #[test]
    fn untouched_worker_does_not_probe_the_radio() {
        assert!(connected().is_empty());
        assert!(shared(0x566).is_err());
        assert!(scan_for(Some(0)).is_err());
    }
}
