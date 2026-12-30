//! Background Bluetooth power queries share one admission window. A slow
//! peer cannot multiply the worker delay by the number of paired devices.
//! Only a scheduling cursor survives the scan, never a reading or a handle.
use super::{
    Channel, Control, KITTY_V3, Result, Unit, accessory, deadline, input_battery, rz40, shared,
};
use crate::catalog::{Battery, PRODUCTS};
use anyhow::ensure;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct BatteryPoll {
    next: Option<u16>,
}

impl BatteryPoll {
    pub fn supports(pid: u16) -> bool {
        PRODUCTS
            .get(&pid)
            .is_some_and(|p| p.bluetooth && p.battery_control() == Some(&Control::BluetoothBattery))
    }

    /// Supply only the direct connections in this worker's current scope.
    /// Finish an already submitted command, but stop before the next one if
    /// foreground work arrives. Never revoke a healthy editor on that path.
    pub fn sample(
        &mut self,
        peers: &[Unit],
        mut waiting: impl FnMut() -> bool,
    ) -> BTreeMap<u16, Battery> {
        let end = Instant::now() + Duration::from_secs(6);
        self.collect(
            peers,
            || Instant::now() < end && !waiting(),
            |unit, proceed| {
                let (io, _access) = {
                    // Opening a fresh service can itself require several waits.
                    // Commands on an existing editor keep their own reply timeout.
                    let _budget = deadline::until(end);
                    deadline::check()?;
                    shared(unit.pid)?
                };
                read(io.as_ref(), unit, proceed)
            },
        )
    }

    fn collect(
        &mut self,
        peers: &[Unit],
        mut proceed: impl FnMut() -> bool,
        mut query: impl FnMut(Unit, &mut dyn FnMut() -> bool) -> Result<Battery>,
    ) -> BTreeMap<u16, Battery> {
        let mut fresh = BTreeMap::new();
        let start = self
            .next
            .take()
            .and_then(|pid| peers.iter().position(|p| p.pid == pid))
            .unwrap_or(0);
        if !peers.is_empty() {
            self.next = Some(peers[(start + 1) % peers.len()].pid);
        }
        for &unit in peers[start..].iter().chain(&peers[..start]) {
            if !unit.bluetooth || !Self::supports(unit.pid) {
                continue;
            }
            if !proceed() {
                self.next = Some(unit.pid);
                break;
            }
            if let Ok(sample) = query(unit, &mut proceed) {
                fresh.insert(unit.pid, sample);
            }
        }
        fresh
    }
}

fn read(io: &dyn Channel, expected: Unit, proceed: &mut dyn FnMut() -> bool) -> Result<Battery> {
    ensure!(
        io.stream().unit.get() == Some(expected),
        "Bluetooth connection changed. Stop playback and scan again."
    );
    match expected.pid {
        KITTY_V3 => rz40::battery_while(io, proceed),
        pid if input_battery(pid) => accessory::input_battery_while(io, pid, proceed),
        _ => anyhow::bail!("Unsupported Bluetooth control"),
    }
}

#[cfg(test)]
mod tests;
