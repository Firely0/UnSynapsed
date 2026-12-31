//! ON_SET_MIC_SIDE_TONE, the combined event sent by the 14 legacy editors.
//! The individual value/enable handlers in the same bundle take other
//! paths. Only Avnera and Krystal T2 dispatch this event directly to USB.
//! Do not touch default devices or open capture to set a sidetone level.
use super::{Reports, Setting, Value, avnera, avnera_online, idle};
use crate::catalog::sidetone::{avnera_steps, krystal};
use anyhow::{Context, Result, bail, ensure};
use std::{thread, time::Duration};

pub(super) fn handles(pid: u16, field: Setting) -> bool {
    match field {
        Setting::SideLevel => krystal(pid) || avnera_steps(pid).is_some(),
        Setting::Sidetone => krystal(pid),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    enabled: Option<bool>,
    level: u8,
}
impl Snapshot {
    pub(super) fn field(self, field: Setting) -> Result<Value> {
        match (field, self.enabled) {
            (Setting::Sidetone, Some(on)) => Ok(Value::Toggle(on)),
            (Setting::SideLevel, _) => Ok(Value::MonitorLevel(self.level)),
            _ => bail!("Unavailable sidetone control"),
        }
    }

    pub(super) fn record(self, baseline: &mut Vec<(Setting, Value)>) {
        if let Some(on) = self.enabled {
            baseline.push((Setting::Sidetone, Value::Toggle(on)));
        }
        baseline.push((Setting::SideLevel, Value::MonitorLevel(self.level)));
    }

    fn write(self, pid: u16, io: &mut dyn Reports) -> Result<()> {
        if let Some(max) = avnera_steps(pid) {
            ensure!(
                self.enabled.is_none() && self.level <= max,
                "Invalid sidetone control or value"
            );
            // AudioAvneraDevice and AudioAvneraDeviceOdessaT1 send a
            // signed gain after the eight-byte Set Side Tone selector.
            let raw = self.level.wrapping_sub(64);
            avnera(io, &[255, 4, 14, 241, 5, 1, 4, 0, raw], &[], 0)?;
        } else {
            ensure!(
                krystal(pid) && self.level <= 100,
                "Invalid sidetone control or value"
            );
            let on = self.enabled.context("Unavailable sidetone control")?;
            let mut command = [0; 37];
            command[..5].copy_from_slice(&[112, 1, 1, u8::from(on), self.level]);
            idle(io)?;
            io.output(&command)?;
            thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    }
}

pub(super) fn read(pid: u16, io: &mut dyn Reports) -> Result<Snapshot> {
    if let Some(max) = avnera_steps(pid) {
        ensure!(avnera_online(io)?, "No active headset on this receiver");
        let gain = avnera(
            io,
            &[253, 4, 0, 241, 5, 129, 96, 180, 1],
            &[254, 0, 4, 31, 5, 129, 96, 180],
            1,
        )?[0];
        let level = gain.wrapping_add(64);
        ensure!(level <= max, "Invalid sidetone channel, profile or value");
        ensure!(avnera_online(io)?, "No active headset on this receiver");
        return Ok(Snapshot {
            enabled: None,
            level,
        });
    }
    // AudioKrystalT2 inherits modules 48093 and 23851 in chunks 8093
    // and 911. T3 reuses this base but selects the host service instead.
    ensure!(krystal(pid), "Unavailable sidetone control");
    idle(io)?;
    let mut command = [0; 37];
    command[..2].copy_from_slice(&[112, 129]);
    io.output(&command)?;
    let reply = io.input(150)?;
    let [113, 129, _, on @ 0..=1, level @ 0..=100, ..] = reply[..] else {
        bail!("Invalid sidetone channel, profile or value");
    };
    idle(io)?;
    Ok(Snapshot {
        enabled: Some(on != 0),
        level,
    })
}

pub(super) fn apply(
    pid: u16,
    io: &mut dyn Reports,
    baseline: &[(Setting, Value)],
    field: Setting,
    next: Value,
) -> Result<()> {
    ensure!(handles(pid, field), "Unavailable sidetone control");
    let mut target = read(pid, io)?;
    ensure!(
        baseline.contains(&(Setting::SideLevel, Value::MonitorLevel(target.level)))
            && target
                .enabled
                .is_none_or(|v| baseline.contains(&(Setting::Sidetone, Value::Toggle(v)))),
        "Sound setting changed. Read again"
    );
    match (field, next) {
        (Setting::Sidetone, Value::Toggle(on)) => target.enabled = Some(on),
        (Setting::SideLevel, Value::MonitorLevel(n)) if n <= avnera_steps(pid).unwrap_or(100) => {
            target.level = n
        }
        _ => bail!("Invalid sidetone control or value"),
    }
    // Both transports send Set without an acknowledgement. Resolve a
    // timeout with one fresh Get. Never replay Set or rewrite a sibling.
    let sent = target.write(pid, io);
    let actual = read(pid, io).context("Sidetone may have changed. Refresh the controller.")?;
    if actual != target {
        sent.context("Sidetone write failed. Refresh the controller.")?;
        bail!("Device did not confirm the sound setting");
    }
    Ok(())
}
