//! Windows audio sessions, enumerated only after an explicit request.
//! Capture sessions are read-only and limited to a verified virtual cable.
use super::{Key, outputs};
pub use outputs::reservation::OutputReserved;
mod policy;
const CHANGED: &str = "This app or its output changed. Refresh the app list.";

use crate::catalog::levels::{Flow, backend};
use anyhow::{Context, Result, ensure};
use policy::Policy;
pub(in crate::catalog::levels::surround) use policy::require_system_route;
use std::{collections::HashSet, ptr};
use windows::{
    Win32::{
        Media::Audio::{
            AudioSessionStateActive, IAudioSessionControl2, IAudioSessionEnumerator,
            IAudioSessionManager2, IMMDeviceEnumerator, IMMEndpoint, ISimpleAudioVolume, eCapture,
            eRender,
        },
        System::Com::{CLSCTX_ALL, CoTaskMemFree},
    },
    core::{Interface, PCWSTR},
};
const FAILED: &str = "Could not change this playback stream. Refresh and try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Default,
    Output(Key),
}
impl Destination {
    /// A displayed choice can predate the current microphone session.
    /// The worker takes the reservation again immediately before writing.
    pub fn blocked(self) -> Option<&'static str> {
        self.key()
            .is_some_and(outputs::reservation::app_mic)
            .then_some(outputs::reservation::BUSY)
    }
    fn id(self, devices: &outputs::Endpoints) -> Result<Option<&str>> {
        match self {
            Self::Default => Ok(None),
            Self::Output(key) => Ok(Some(
                devices
                    .1
                    .iter()
                    .find(|(id, _, _)| outputs::key(id) == key)
                    .map(|(id, _, _)| id.as_str())
                    .context(CHANGED)?,
            )),
        }
    }
    fn key(self) -> Option<Key> {
        if let Self::Output(key) = self {
            Some(key)
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub struct Row {
    pub label: String,
    pub output: Key,
    pub volume: u8,
    pub muted: bool,
    /// Missing if access failed or Windows keeps different app-specific
    /// multimedia/console routes. Never equate an error to a default.
    pub destination: Option<Destination>,
    key: Key,
    level: f32,
    pid: u32,
}
impl Row {
    pub fn key(&self) -> Key {
        self.key
    }
    fn check(&self, current: &Self, change: Change) -> Result<()> {
        ensure!(
            self.key == current.key && self.pid == current.pid && self.output == current.output,
            CHANGED
        );
        match change {
            Change::Volume(value) => ensure!(value <= 100 && self.level == current.level, CHANGED),
            Change::Mute(_) => ensure!(self.muted == current.muted, CHANGED),
            Change::Route(_) => ensure!(
                self.destination.is_some() && self.destination == current.destination,
                CHANGED
            ),
        }
        Ok(())
    }
}

pub struct Mixer {
    pub devices: outputs::List,
    pub rows: Vec<Row>,
}
#[derive(Debug, Clone, Copy)]
pub enum Change {
    Volume(u8),
    Mute(bool),
    Route(Destination),
}

struct Session {
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    output: Key,
}

fn owner(control: &IAudioSessionControl2) -> Result<u32> {
    let mut pid = 0;
    // SAFETY: use the COM result to distinguish S_OK from
    // AUDCLNT_S_NO_SINGLE_PROCESS (which also carries a PID).
    // System sounds and shared-process sessions aren't editable.
    unsafe {
        ensure!(
            control.GetState()? == AudioSessionStateActive
                && control.IsSystemSoundsSession().0 == 1,
            CHANGED
        );
        let code = (control.vtable().GetProcessId)(control.as_raw(), &mut pid);
        ensure!(code.0 == 0 && pid > 0 && pid != std::process::id(), CHANGED);
    }
    Ok(pid)
}
fn name(path: &std::path::Path) -> Option<&str> {
    path.file_name()?.to_str().filter(|name| {
        !name.trim().is_empty()
            && name.len() <= 300
            && !name.chars().any(|ch| {
                ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    })
}
fn sessions(
    devices: &IMMDeviceEnumerator,
    id: &str,
    flow: Flow,
) -> Result<IAudioSessionEnumerator> {
    let wide = id.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: id is one active MMDevice ID, and the requested interfaces
    // stay confined to a single MTA worker. No audio stream is opened.
    unsafe {
        let device = devices.GetDevice(PCWSTR(wide.as_ptr()))?;
        ensure!(
            device.cast::<IMMEndpoint>()?.GetDataFlow()?
                == match flow {
                    Flow::Playback => eRender,
                    Flow::Capture => eCapture,
                },
            CHANGED
        );
        let audio: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        Ok(audio.GetSessionEnumerator()?)
    }
}
pub(in crate::catalog::levels::surround) fn clients(id: &str, flow: Flow) -> Result<Vec<String>> {
    let _runtime = crate::catalog::winrt::Runtime::enter()?;
    let (_apartment, owned) = crate::meter::windows::enumerator()?;
    let raw = owned.raw();
    // SAFETY: the enumerator and its owning apartment outlive all sessions.
    let devices = unsafe { IMMDeviceEnumerator::from_raw_borrowed(&raw) }.context(CHANGED)?;
    let items = sessions(devices, id, flow)?;
    // SAFETY: all control interfaces are confined to this MTA.
    let n = unsafe { items.GetCount() }?;
    ensure!((0..=1024).contains(&n), CHANGED);
    Ok((0..n)
        .filter_map(|index| {
            // SAFETY: index is in the range returned by this enumerator.
            let control = unsafe { items.GetSession(index) }.ok()?.cast().ok()?;
            let pid = owner(&control).ok()?;
            name(&unsynapsed_base::programs::process_path(pid)?).map(String::from)
        })
        .collect())
}

impl Session {
    fn open(items: &IAudioSessionEnumerator, index: i32, output: Key) -> Result<Self> {
        // SAFETY: this index came from GetCount(). A disappearing session
        // is an ordinary error. Both interfaces belong to this exact row.
        let control: IAudioSessionControl2 = unsafe { items.GetSession(index)? }.cast()?;
        let volume = control.cast::<ISimpleAudioVolume>()?;
        Ok(Self {
            control,
            volume,
            output,
        })
    }
    fn row(&self, policy: Option<&Policy>, devices: &outputs::List) -> Result<Row> {
        let pid = owner(&self.control)?;
        let file = unsynapsed_base::programs::process_path(pid).context(CHANGED)?;
        let label = name(&file).context(CHANGED)?.to_owned();
        // SAFETY: GetSessionInstanceIdentifier returns a null-terminated
        // COM allocation. Copy and free it on every path before propagating
        // conversion errors. Never publish or persist the identifier.
        let (instance, level, muted) = unsafe {
            let text = self.control.GetSessionInstanceIdentifier()?;
            ensure!(!text.is_null(), CHANGED);
            let instance = text.to_string();
            CoTaskMemFree(Some(text.0.cast()));
            (
                instance?,
                self.volume.GetMasterVolume()?,
                self.volume.GetMute()?.as_bool(),
            )
        };
        ensure!(
            !instance.is_empty() && (0.0..=1.0).contains(&level),
            CHANGED
        );
        let key = outputs::key(&format!("{pid}\0{}\0{instance}", file.to_string_lossy()));
        let destination = policy.and_then(|p| match p.selected(pid).ok()? {
            Some(k) if devices.available.iter().any(|d| d.key == k) => Some(Destination::Output(k)),
            Some(_) => None,
            None => Some(Destination::Default),
        });
        Ok(Row {
            key,
            pid,
            label,
            output: self.output,
            level,
            volume: (level * 100.).round() as u8,
            muted,
            destination,
        })
    }
    fn set(
        &self,
        row: &Row,
        change: Change,
        policy: Option<&Policy>,
        devices: &outputs::Endpoints,
    ) -> Result<()> {
        ensure!(owner(&self.control)? == row.pid, CHANGED);
        // SAFETY: each operation rechecks the selected session's previous
        // value. The event context is optional. Never touch endpoint volume
        // or mute, and do not unmute a stream by adjusting its level.
        match change {
            Change::Volume(n) => unsafe {
                let level = f32::from(n) / 100.0;
                ensure!(
                    n <= 100 && row.level == self.volume.GetMasterVolume()?,
                    CHANGED
                );
                self.volume.SetMasterVolume(level, ptr::null())?;
                ensure!(
                    (self.volume.GetMasterVolume()? - level).abs() <= 0.005,
                    FAILED
                );
            },
            Change::Mute(m) => unsafe {
                ensure!(row.muted == self.volume.GetMute()?.as_bool(), CHANGED);
                self.volume.SetMute(m, ptr::null())?;
                ensure!(self.volume.GetMute()?.as_bool() == m, FAILED);
            },
            Change::Route(dest) => {
                let target = dest.id(devices)?;
                let previous = row.destination.context(CHANGED)?;
                hold_process(row.pid, || {
                    ensure!(owner(&self.control)? == row.pid, CHANGED);
                    policy
                        .context(CHANGED)?
                        .change(row.pid, previous.key(), target)
                })?;
            }
        }
        Ok(())
    }
}

// Keep a query-only handle alive while policy resolves the process ID.
// Session routing uses a PID, whereas ISimpleAudioVolume holds a COM object.
fn hold_process(pid: u32, apply: impl FnOnce() -> Result<()>) -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_TIMEOUT},
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    };
    // SAFETY: the handle is not inherited and is closed on all exits.
    let process = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    ensure!(!process.is_null(), CHANGED);
    let result = if unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT {
        apply()
    } else {
        Err(anyhow::anyhow!(CHANGED))
    };
    unsafe {
        CloseHandle(process);
    }
    result
}

/// Re-enumerate inside the worker. A snapshot is display data only, never
/// a handle. The selected instance and its expected setting must still match.
fn query(request: Option<(&Row, Change)>) -> Result<Mixer> {
    let _runtime = crate::catalog::winrt::Runtime::enter()?;
    let current = backend::endpoints(Flow::Playback)?;
    let list = outputs::describe(&current)?;
    let policy = Policy::local();
    let (_apartment, owner) = crate::meter::windows::enumerator()?;
    let raw = owner.raw();
    // SAFETY: owner holds the IMMDeviceEnumerator and its apartment for
    // all calls to sessions(). No COM reference escapes this function.
    let devices = unsafe { IMMDeviceEnumerator::from_raw_borrowed(&raw) }.context(CHANGED)?;
    let mut rows = vec![];
    let mut count = 0;
    let mut seen = HashSet::new();
    let mut selected = None;
    for (id, _, _) in &current.1 {
        let endpoint = outputs::key(id);
        if request.is_some_and(|(row, _)| row.output != endpoint) {
            continue;
        }
        let Ok(items) = sessions(devices, id, Flow::Playback) else {
            continue;
        };
        // SAFETY: items is a live session enumerator on this same thread.
        let n = unsafe { items.GetCount() }?;
        ensure!((0..=1024).contains(&n), CHANGED);
        count += n;
        ensure!(count <= 4096, CHANGED);
        for i in 0..n {
            if let Ok(item) = Session::open(&items, i, endpoint)
                && let Ok(row) = item.row(policy.as_ref(), &list)
            {
                ensure!(seen.insert(row.key), CHANGED);
                if let Some((previous, change)) = request
                    && row.key == previous.key
                {
                    previous.check(&row, change)?;
                    selected = Some(item);
                }
                rows.push(row);
            }
        }
    }
    if let Some((row, change)) = request {
        selected
            .context(CHANGED)?
            .set(row, change, policy.as_ref(), &current)?;
    }
    prepare_rows(&mut rows);
    Ok(Mixer {
        devices: list,
        rows,
    })
}

// One player can have several independent sessions on the same endpoint.
// Number the display names without exposing paths, PIDs or session IDs.
fn prepare_rows(rows: &mut [Row]) {
    rows.sort_by_cached_key(|r| (r.label.to_lowercase(), r.key));
    outputs::distinguish_labels(rows.iter_mut().map(|r| (r.key, &mut r.label)));
}

pub fn snapshot() -> Result<Mixer> {
    query(None)
}
pub fn edit(row: &Row, change: Change) -> Result<()> {
    query(Some((row, change))).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Row {
        Row {
            label: "Player".into(),
            pid: 451,
            key: [1; 32],
            output: [2; 32],
            level: 0.42,
            volume: 42,
            muted: false,
            destination: Some(Destination::Default),
        }
    }
    #[test]
    fn duplicate_picker_labels_distinguish_sessions_without_private_details() {
        let session = |key, path: &str| Row {
            key: [key; 32],
            label: name(std::path::Path::new(path)).unwrap().to_owned(),
            ..row()
        };
        let rows = [
            session(3, r"C:\Other\player.exe"),
            session(1, r"C:\Example\Player.exe"),
            session(2, r"C:\Example\Player.exe"),
        ];
        for reverse in [false, true] {
            let mut snapshot = rows.clone();
            if reverse {
                snapshot.reverse();
            }
            prepare_rows(&mut snapshot);
            for (item, label, original) in [
                (&snapshot[0], "Player.exe", &rows[1]),
                (&snapshot[1], "Player.exe (2)", &rows[2]),
                (&snapshot[2], "player.exe (3)", &rows[0]),
            ] {
                assert_eq!(item.label, label);
                assert!(item.check(original, Change::Mute(true)).is_ok());
            }
        }
    }

    #[test]
    fn stale_app_and_unknown_routes_are_never_defaults() {
        let expected = row();
        let route = Change::Route(Destination::Output([4; 32]));
        let volume = Change::Volume(40);
        for next in [
            Row { pid: 602, ..row() },
            Row {
                key: [11; 32],
                ..row()
            },
            Row {
                output: [10; 32],
                ..row()
            },
        ] {
            for edit in [route, volume, Change::Mute(true)] {
                assert!(expected.check(&next, edit).is_err());
            }
        }
        let changed = Row {
            level: 0.421,
            ..row()
        };
        assert!(expected.check(&changed, volume).is_err());
        assert!(expected.check(&changed, Change::Mute(true)).is_ok());
        let disabled = Row {
            destination: None,
            ..row()
        };
        assert!(expected.check(&disabled, route).is_err());
        assert!(disabled.check(&disabled, route).is_err());
        assert!(disabled.check(&disabled, volume).is_ok());
        assert!(expected.check(&expected, Change::Volume(101)).is_err());
        assert!(
            expected
                .check(
                    &Row {
                        muted: true,
                        ..row()
                    },
                    Change::Mute(true)
                )
                .is_err()
        );
    }

    #[test]
    fn rendering_uses_device_ids_and_rejects_unknown_destinations() {
        let outputs = (
            "first".into(),
            vec![
                ("first".into(), "Speakers".into(), None),
                ("second".into(), "Speakers".into(), None),
            ],
        );
        assert_eq!(Destination::Default.id(&outputs).unwrap(), None);
        assert_eq!(
            Destination::Output(outputs::key("second"))
                .id(&outputs)
                .unwrap(),
            Some("second")
        );
        assert!(
            Destination::Output(outputs::key("absent"))
                .id(&outputs)
                .is_err()
        );
    }
}
