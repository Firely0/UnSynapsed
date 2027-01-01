//! Named local IDs come from each product's own simple-service config.
//! Require a real Windows monitor branch as independent confirmation.
//! <https://learn.microsoft.com/windows/win32/coreaudio/device-topologies>
//! <https://learn.microsoft.com/windows/win32/api/devicetopology/nf-devicetopology-idevicetopology-getsignalpath>
mod graph;

use super::*;
use crate::catalog::{
    levels::{
        monitor::{self, Level, Reading, Status},
        outputs::{Key, key},
    },
    units::{self, Unit},
};
use graph::{Graph, Kind, Part};
use windows::Win32::{
    Foundation::{E_NOTIMPL, ERROR_NOT_FOUND},
    Media::{
        Audio::{
            IAudioMute, IAudioVolumeLevel, IDeviceTopology, IMMDevice, IPart, IPartsList, In as IN,
            Out as OUT,
        },
        KernelStreaming::{
            KSNODETYPE_ANALOG_CONNECTOR, KSNODETYPE_HEADPHONES, KSNODETYPE_HEADSET,
            KSNODETYPE_MICROPHONE, KSNODETYPE_MUTE, KSNODETYPE_PERSONAL_MICROPHONE, KSNODETYPE_SUM,
            KSNODETYPE_VOLUME,
        },
    },
    System::Com::CLSCTX_INPROC_SERVER,
};
use windows_core::{HRESULT, Interface};
use windows_sys::Win32::Media::Audio::{
    Headphones as HEADPHONES, Headset as HEADSET, Microphone as MICROPHONE,
};

const NO_LINK: HRESULT = HRESULT::from_win32(ERROR_NOT_FOUND.0);
const CHANGED: &str = "Audio endpoint changed. Refresh before editing.";

fn ids(list: windows_core::Result<IPartsList>) -> Result<Vec<u32>> {
    let parts = match list {
        Err(e) if e.code() == NO_LINK => return Ok(vec![]),
        other => other?,
    };
    // SAFETY: indices are bounded by this local, owned list.
    unsafe {
        let count = parts.GetCount()?;
        ensure!(count <= 64, CHANGED);
        (0..count)
            .map(|i| Ok(parts.GetPart(i)?.GetLocalId()?))
            .collect()
    }
}

fn topology(device: &IDeviceTopology) -> Result<Graph> {
    // SAFETY: the topology and every enumerated reference remain on the
    // active COM thread. Never trust counts, duplicate IDs or one-way links.
    unsafe {
        let pins = device.GetConnectorCount()?;
        let controls = device.GetSubunitCount()?;
        ensure!((4..=64).contains(&pins) && controls <= 64 - pins, CHANGED);
        let mut graph = Graph::new();
        let mut links = Vec::new();
        for n in 0..pins + controls {
            let (part, kind) = if n < pins {
                let pin = device.GetConnector(n)?;
                let kind = match pin.GetDataFlow()? {
                    IN => Kind::Input,
                    OUT => Kind::Output,
                    _ => bail!(CHANGED),
                };
                (pin.cast::<IPart>()?, kind)
            } else {
                let part = device.GetSubunit(n - pins)?.cast::<IPart>()?;
                let kind = match part.GetSubType()? {
                    KSNODETYPE_VOLUME => Kind::Volume,
                    KSNODETYPE_MUTE => Kind::Mute,
                    KSNODETYPE_SUM => Kind::Sum,
                    _ => Kind::Other,
                };
                (part, kind)
            };
            let id = part.GetLocalId()?;
            let outgoing = ids(part.EnumPartsOutgoing())?;
            links.push((id, ids(part.EnumPartsIncoming())?));
            ensure!(graph.insert(id, Part { kind, outgoing }).is_none(), CHANGED);
        }
        for (to, mut inputs) in links {
            inputs.sort_unstable();
            ensure!(
                graph
                    .iter()
                    .filter_map(|(&from, p)| p.outgoing.contains(&to).then_some(from))
                    .eq(inputs),
                CHANGED
            );
        }
        Ok(graph)
    }
}

fn adapter_key(adapter: &IDeviceTopology) -> Result<Key> {
    // SAFETY: GetDeviceId returns a task-allocated NUL-terminated
    // string. Compare only opaque IDs, free the copy on every path.
    unsafe {
        let p = adapter.GetDeviceId()?;
        ensure!(!p.is_null(), CHANGED);
        let mut n = 0;
        while n < 2048 && *p.0.add(n) != 0 {
            n += 1
        }
        let id = String::from_utf16(std::slice::from_raw_parts(p.0, n));
        CoTaskMemFree(p.0.cast());
        ensure!((1..2048).contains(&n), CHANGED);
        Ok(key(&id?))
    }
}

fn connector(device: &Com<Device>, flow: Flow) -> Result<IPart> {
    // SAFETY: borrow the IMMDevice owned by this visit. Follow its
    // single connector to an owned adapter part on this apartment.
    unsafe {
        let raw = device.raw();
        let endpoint = IMMDevice::from_raw_borrowed(&raw).context(CHANGED)?;
        let d: IDeviceTopology = endpoint.Activate(CLSCTX_INPROC_SERVER, None)?;
        ensure!(d.GetConnectorCount()? == 1, CHANGED);
        let pin = d.GetConnector(0)?.GetConnectedTo()?;
        let expected = match flow {
            Flow::Capture => IN,
            Flow::Playback => OUT,
        };
        ensure!(pin.GetDataFlow()? == expected, CHANGED);
        Ok(pin.cast()?)
    }
}

fn physical(input: &Com<Device>, output: &Com<Device>, mic: &IPart, phones: &IPart) -> Result<()> {
    // SAFETY: both parts belong to the matched USB audio filter.
    unsafe {
        let source = mic.GetSubType()?;
        let sink = phones.GetSubType()?;
        ensure!(
            matches!(
                source,
                KSNODETYPE_MICROPHONE | KSNODETYPE_PERSONAL_MICROPHONE | KSNODETYPE_HEADSET
            ) || (source == KSNODETYPE_ANALOG_CONNECTOR
                && matches!(blade::form_factor(input), Some(MICROPHONE | HEADSET))),
            CHANGED
        );
        ensure!(
            matches!(sink, KSNODETYPE_HEADPHONES | KSNODETYPE_HEADSET)
                || (sink == KSNODETYPE_ANALOG_CONNECTOR
                    && matches!(blade::form_factor(output), Some(HEADPHONES | HEADSET))),
            CHANGED
        );
    }
    Ok(())
}

fn activate<I: Interface>(adapter: &IDeviceTopology, id: u32) -> Result<I> {
    // SAFETY: bound to a previously verified part and requesting only
    // the typed interface's own IID. Take ownership of its reference.
    unsafe {
        let part = adapter.GetPartById(id)?;
        ensure!(part.GetLocalId()? == id, CHANGED);
        let mut out = ptr::null_mut();
        part.Activate(CLSCTX_INPROC_SERVER.0, &I::IID, Some(&mut out))?;
        ensure!(!out.is_null(), CHANGED);
        Ok(I::from_raw(out))
    }
}

fn levels(volume: &IAudioVolumeLevel) -> Result<Level> {
    // SAFETY: channel indices are checked against GetChannelCount.
    // dB ranges and values are read independently for each channel.
    unsafe {
        Level::read(volume.GetChannelCount()?, |i| {
            let (mut min, mut max, mut step) = (0., 0., 0.);
            volume
                .GetLevelRange(i, &mut min, &mut max, &mut step)
                .ok()?;
            Some([volume.GetLevel(i).ok()?, min, max, step])
        })
        .context(CHANGED)
    }
}

struct Branch {
    reading: Reading,
    mute: IAudioMute,
    volume: IAudioVolumeLevel,
}

fn branch(
    arrival: Unit,
    input: &Com<Device>,
    output: &Com<Device>,
    capture: Key,
) -> Result<Option<Branch>> {
    let selectors = monitor::controls(arrival.pid).context(CHANGED)?;
    let mic = connector(input, Flow::Capture)?;
    let phones = connector(output, Flow::Playback)?;
    // SAFETY: use the documented from and to parts in one adapter only.
    // GetSignalPath returns the parts in reverse signal order.
    unsafe {
        let adapter = mic.GetTopologyObject()?;
        ensure!(
            adapter_key(&adapter)? == adapter_key(&phones.GetTopologyObject()?)?,
            CHANGED
        );
        let mut path = match adapter.GetSignalPath(&mic, &phones, false) {
            Err(e) if matches!(e.code(), NO_LINK | E_NOTIMPL) => {
                return Ok(None);
            }
            result => ids(result)?,
        };
        path.reverse();
        physical(input, output, &mic, &phones)?;
        let connectors = (mic.GetLocalId()?, phones.GetLocalId()?);
        ensure!(
            graph::isolated(&topology(&adapter)?, &path, connectors, selectors),
            CHANGED
        );
        let mute = activate::<IAudioMute>(&adapter, selectors.0)?;
        let volume = activate::<IAudioVolumeLevel>(&adapter, selectors.1)?;
        Ok(Some(Branch {
            reading: Reading {
                arrival,
                input: capture,
                output: key(&identity(output)?),
                connectors,
                muted: mute.GetMute()?.as_bool(),
                level: levels(&volume)?,
            },
            mute,
            volume,
        }))
    }
}

fn inspect(
    devices: &Com<Enumerator>,
    pid: u16,
    input: &Com<Device>,
    path: &str,
    capture: Key,
) -> Result<Option<Branch>> {
    let arrival = units::unique_usb(pid)?;
    let mut found = None;
    visit_active(devices, Flow::Playback, |dev| {
        if adapter_id(devices, dev).as_deref().ok() == Some(path) {
            ensure!(found.is_none(), CHANGED);
            found = Some(branch(arrival, input, dev, capture)?);
        }
        Ok(())
    })?;
    ensure!(units::sole_usb(arrival)?, CHANGED);
    found.context(CHANGED)
}

pub(super) fn status(
    devices: &Com<Enumerator>,
    pid: u16,
    input: &Com<Device>,
    path: &str,
    channel: &str,
) -> Option<Status> {
    monitor::controls(pid)?;
    if crate::TEST_SUPPORT {
        return Some(Status::Ambiguous);
    }
    Some(match inspect(devices, pid, input, path, key(channel)) {
        Ok(Some(branch)) => Status::Verified(branch.reading),
        Ok(None) => Status::Unavailable,
        Err(_) => Status::Ambiguous,
    })
}

const UNCERTAIN: &str = "Audio setting may have changed. Refresh to check.";

#[derive(Debug, PartialEq)]
enum Command {
    MonitorMute(bool),
    MonitorDb(f32, usize),
}

// One explicit control only. Re-read even after an API error. Never
// retry, restore a higher level or send a second enable on a lost reply.
fn issue(
    edit: &Edit,
    mut read: impl FnMut() -> Option<Channel>,
    send: impl FnOnce(Command) -> bool,
) -> Result<()> {
    let current = read().context(CHANGED)?;
    edit.verify(&current)?;
    let (Change::Sidetone(target), Some(Status::Verified(original))) =
        (edit.change, current.usb.sidetone)
    else {
        bail!(CHANGED);
    };
    let next = target.project(&current).context(CHANGED)?;
    let command = if next.muted() != original.muted() {
        Command::MonitorMute(next.muted())
    } else {
        Command::MonitorDb(next.db(), next.channels())
    };
    let acknowledged = send(command);
    let after = read().context(UNCERTAIN)?;
    ensure!(
        acknowledged && target.confirmed(&current, &after),
        UNCERTAIN
    );
    Ok(())
}

pub(super) fn write(
    devices: &Com<Enumerator>,
    pid: u16,
    input: &Com<Device>,
    path: &str,
    endpoint: &Com<Volume>,
    edit: &Edit,
) -> Result<()> {
    ensure!(
        !crate::TEST_SUPPORT && monitor::controls(pid).is_some(),
        CHANGED
    );
    // Complete enumeration before the first SET. A second monitor or
    // replacement arriving after the original UI reading cancels it.
    let branch = inspect(devices, pid, input, path, key(&edit.before.id))
        .ok()
        .flatten()
        .context(CHANGED)?;
    let read = || {
        let mut current = sample(input, endpoint, path, Flow::Capture).ok()?;
        if adapter_id(devices, input).ok()? != path
            || !units::sole_usb(branch.reading.arrival).ok()?
        {
            return None;
        }
        // SAFETY: these are the isolated subunit interfaces held on
        // the same COM apartment. The endpoint is read-only here.
        current.usb.sidetone = Some(Status::Verified(Reading {
            muted: unsafe { branch.mute.GetMute().ok()?.as_bool() },
            level: levels(&branch.volume).ok()?,
            ..branch.reading
        }));
        Some(current)
    };
    issue(edit, read, |command| {
        // SAFETY: only the proven monitor pair can reach this branch.
        // The count, common grid and target dB are checked for each channel.
        unsafe {
            match command {
                Command::MonitorMute(muted) => branch.mute.SetMute(muted, None),
                Command::MonitorDb(db, n) => branch.volume.SetLevelAllChannels(&[db; 2][..n], None),
            }
            .is_ok()
        }
    })
}

#[cfg(test)]
mod tests;
