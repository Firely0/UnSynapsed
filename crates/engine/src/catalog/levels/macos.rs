//! Core Audio USB channels. Require both USB transport and an exact
//! vendor/product suffix on the model UID. Device names are display-only.
use super::*;
use std::{
    ffi::{c_char, c_void},
    ptr::null,
};
type Ref = *const c_void;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        id: u32,
        address: *const Address,
        qual_len: u32,
        qual: Ref,
        len: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        id: u32,
        address: *const Address,
        qual_len: u32,
        qual: Ref,
        len: *mut u32,
        out: *mut c_void,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        id: u32,
        address: *const Address,
        qual_len: u32,
        qual: Ref,
        len: u32,
        data: Ref,
    ) -> i32;
    fn AudioObjectHasProperty(id: u32, address: *const Address) -> u8;
    fn AudioObjectIsPropertySettable(id: u32, address: *const Address, yes: *mut u8) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Ref);
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetCString(value: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
}

fn address(key: &[u8; 4], flow: Option<Flow>) -> Address {
    let scope = match flow {
        None => b"glob",
        Some(Flow::Capture) => b"inpt",
        Some(Flow::Playback) => b"outp",
    };
    Address {
        selector: u32::from_be_bytes(*key),
        scope: u32::from_be_bytes(*scope),
        element: 0,
    }
}
fn devices() -> Result<Vec<u32>> {
    objects(1, address(b"dev#", None))
}
fn objects(id: u32, key: Address) -> Result<Vec<u32>> {
    let mut size = 0;
    // SAFETY: all selectors here return arrays of AudioObjectIDs. Bound
    // allocation, supply that capacity and discard an inconsistent read.
    unsafe {
        ensure!(
            AudioObjectGetPropertyDataSize(id, &key, 0, null(), &mut size) == 0
                && size <= 32768
                && size.is_multiple_of(4),
            "Invalid Core Audio device list"
        );
        if size == 0 {
            return Ok(vec![]);
        }
        let initial = size;
        let mut ids = vec![0u32; size as usize / 4];
        ensure!(
            AudioObjectGetPropertyData(id, &key, 0, null(), &mut size, ids.as_mut_ptr().cast())
                == 0
                && size == initial,
            "Core Audio devices changed"
        );
        Ok(ids)
    }
}
fn number(id: u32, key: &Address) -> Option<u32> {
    let mut len = 4;
    let mut data = 0u32;
    // SAFETY: all callers request a four-byte UInt32, fourcc or Float32.
    let result =
        unsafe { AudioObjectGetPropertyData(id, key, 0, null(), &mut len, (&raw mut data).cast()) };
    (result == 0 && len == 4).then_some(data)
}
fn text(id: u32, selector: &[u8; 4]) -> Option<String> {
    let mut cf: Ref = null();
    let mut len = size_of::<Ref>() as u32;
    let mut buf = [0u8; 2048];
    // SAFETY: selectors used here return a retained CFStringRef. Do not
    // interpret failed reads. Release once on every successful path.
    unsafe {
        if AudioObjectGetPropertyData(
            id,
            &address(selector, None),
            0,
            null(),
            &mut len,
            (&raw mut cf).cast(),
        ) != 0
            || len != size_of::<Ref>() as u32
            || cf.is_null()
        {
            return None;
        }
        let ok = CFGetTypeID(cf) == CFStringGetTypeID()
            && CFStringGetCString(cf, buf.as_mut_ptr().cast(), buf.len() as isize, 0x08000100) != 0;
        CFRelease(cf);
        if !ok {
            return None;
        }
    }
    String::from_utf8(buf[..buf.iter().position(|b| *b == 0)?].to_vec()).ok()
}
fn can_write(id: u32, key: &Address) -> bool {
    let mut can = 0;
    // SAFETY: Core Audio Boolean is one byte.
    unsafe { AudioObjectIsPropertySettable(id, key, &mut can) == 0 && can != 0 }
}
fn sample(id: u32, pid: u16, flow: Flow) -> Option<Channel> {
    if number(id, &address(b"tran", None))? != u32::from_be_bytes(*b"usb ")
        || number(id, &address(b"livn", None))? != 1
    {
        return None;
    }
    let model = text(id, b"muid")?;
    if !model
        .to_ascii_uppercase()
        .ends_with(&format!(":1532:{pid:04X}"))
    {
        return None;
    }
    let uid = text(id, b"uid ")?;
    if uid.is_empty()
        || !crate::catalog::units::accepts(pid, || crate::mac::ports::audio_parent(&uid))
    {
        return None;
    }
    let volume = address(b"volm", Some(flow));
    let mute = address(b"mute", Some(flow));
    let mut levels = vec![];
    if can_write(id, &volume)
        && let Some(v) = number(id, &volume).map(f32::from_bits)
        && (0.0..=1.0).contains(&v)
    {
        levels.push(v);
    }
    let muted = if can_write(id, &mute) {
        number(id, &mute).filter(|&n| n <= 1).map(|n| n != 0)
    } else {
        None
    };
    if levels.is_empty() && muted.is_none() {
        return None;
    }
    Some(Channel {
        usb: Default::default(),
        id: format!("{id}:{uid}"),
        label: text(id, b"lnam")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| flow.label().into()),
        levels,
        muted,
    })
}
pub(super) fn list(pid: u16, flow: Flow) -> Result<Vec<Channel>> {
    Ok(devices()?
        .into_iter()
        .filter_map(|id| sample(id, pid, flow))
        .collect())
}
pub(super) fn write(pid: u16, flow: Flow, edit: &Edit) -> Result<()> {
    let (id, channel) = devices()?
        .into_iter()
        .find_map(|id| {
            sample(id, pid, flow)
                .filter(|r| r.id == edit.before.id)
                .map(|r| (id, r))
        })
        .context("Core Audio channel changed")?;
    edit.verify(&channel)?;
    apply(id, flow, edit.change)
}

fn apply(id: u32, flow: Flow, change: Change) -> Result<()> {
    let (key, data) = match change {
        Change::Mute(m) => (b"mute", u32::from(m)),
        Change::Volume(n) => (b"volm", (f32::from(n) / 100.).to_bits()),
    };
    let a = address(key, Some(flow));
    // SAFETY: the scope and main element match the settable property we
    // just read. UInt32 and Float32 have the same size and alignment.
    let result =
        unsafe { AudioObjectSetPropertyData(id, &a, 0, null(), 4, (&raw const data).cast()) };
    ensure!(result == 0, "Could not change Core Audio level ({result})");
    Ok(())
}

pub(super) fn toggle_both() -> Result<bool> {
    let read = |flow: Flow| -> Result<(u32, bool)> {
        let prop = if flow == Flow::Playback {
            b"dOut"
        } else {
            b"dIn "
        };
        let id = number(1, &address(prop, None))
            .filter(|&id| id != 0)
            .context("No default audio device")?;
        let control = address(b"mute", Some(flow));
        ensure!(can_write(id, &control), "No writable mute control");
        let value = number(id, &control)
            .filter(|&m| m <= 1)
            .context("Cannot read mute")?;
        Ok((id, value != 0))
    };
    let mic = read(Flow::Capture)?;
    let output = read(Flow::Playback)?;
    super::sync_mute(mic.1, output.1, |flow, mute| {
        let before = if flow == Flow::Playback { output } else { mic };
        ensure!(read(flow)? == before, "Default audio device changed");
        apply(before.0, flow, Change::Mute(mute))?;
        ensure!(read(flow)? == (before.0, mute), "Could not confirm mute");
        Ok(())
    })
}
pub(super) fn microphone(action: MicAction) -> Result<Change> {
    // kAudioHardwarePropertyDefaultInputDevice. Access the input controls
    // only, without creating an audio unit or opening an input stream.
    let id = number(1, &address(b"dIn ", None))
        .filter(|&id| id != 0)
        .context("No default microphone")?;
    let flow = Flow::Capture;
    let key = if action == MicAction::Toggle {
        b"mute"
    } else {
        b"volm"
    };
    let control = address(key, Some(flow));
    ensure!(
        can_write(id, &control),
        "The default microphone does not have this control"
    );
    let read = || number(id, &control).context("Cannot read the microphone setting");
    let before = read()?;
    let percent = |v: u32| {
        let level = f32::from_bits(v);
        (0.0..=1.0)
            .contains(&level)
            .then(|| (level * 100.).round() as u8)
    };
    let change = if action == MicAction::Toggle {
        action.desired(None, (before <= 1).then_some(before != 0))?
    } else {
        action.desired(percent(before), None)?
    };
    apply(id, flow, change)?;
    let after = read()?;
    match change {
        Change::Mute(m) => ensure!(
            after == u32::from(m),
            "The microphone did not change mute state"
        ),
        Change::Volume(_) => {
            return percent(after)
                .map(Change::Volume)
                .context("Could not confirm microphone volume");
        }
    }
    Ok(change)
}

fn endpoint_id(id: u32, flow: Flow) -> Option<String> {
    if number(id, &address(b"livn", None))? != 1 || number(id, &address(b"dflt", Some(flow)))? != 1
    {
        return None;
    }
    text(id, b"uid ").filter(|s| !s.is_empty())
}
fn default_selector(flow: Flow) -> &'static [u8; 4] {
    match flow {
        Flow::Playback => b"dOut",
        Flow::Capture => b"dIn ",
    }
}
fn current_endpoint(flow: Flow) -> Result<String> {
    number(1, &address(default_selector(flow), None))
        .and_then(|id| endpoint_id(id, flow))
        .context("No default audio device")
}
pub(super) fn endpoints(flow: Flow) -> Result<outputs::Endpoints> {
    endpoints_with_receivers(flow, false).map(|(endpoints, _)| endpoints)
}

pub(super) fn automatic_endpoints(flow: Flow) -> Result<outputs::UnverifiedEndpoints> {
    endpoints_with_receivers(flow, true)
}

fn endpoints_with_receivers(
    flow: Flow,
    check_receivers: bool,
) -> Result<outputs::UnverifiedEndpoints> {
    let mut receivers = std::collections::BTreeSet::new();
    let list = devices()?
        .into_iter()
        .filter_map(|id| {
            let uid = endpoint_id(id, flow)?;
            let pid = if number(id, &address(b"tran", None)) == Some(u32::from_be_bytes(*b"usb ")) {
                text(id, b"muid").and_then(|s| {
                    let model = s.to_ascii_uppercase();
                    if check_receivers && model.ends_with(":1B1C:0A97") {
                        receivers.insert(uid.clone());
                    }
                    outputs::core_audio_pid(&s, &uid, crate::mac::ports::audio_parent)
                })
            } else {
                None
            };
            Some((uid, text(id, b"lnam").unwrap_or_default(), pid))
        })
        .collect();
    Ok(((current_endpoint(flow)?, list), receivers))
}
pub(super) fn cable_ports() -> Result<Vec<surround::cable::Port>> {
    use surround::cable::Port;
    // Core Audio virtual transport plus the duplex ID and model UID
    // published by the two-channel BlackHole driver. Ignore aggregates.
    let default = current_endpoint(Flow::Playback)?;
    let alerts = number(1, &address(b"sOut", None)).context("No default audio device")?;
    let mut ports = vec![];
    for device in devices()? {
        if number(device, &address(b"tran", None)) != Some(u32::from_be_bytes(*b"virt"))
            || text(device, b"muid").as_deref() != Some("BlackHole2ch_ModelUID")
        {
            continue;
        }
        for flow in [Flow::Capture, Flow::Playback] {
            if let Some(id) = endpoint_id(device, flow).filter(|id| id == "BlackHole2ch_UID") {
                ports.push(Port {
                    adapter: device.to_string(),
                    default_output: flow == Flow::Playback && (id == default || device == alerts),
                    id,
                    label: text(device, b"lnam").unwrap_or_default(),
                    flow,
                });
            }
        }
    }
    Ok(ports)
}

/// kAudioHardwarePropertyProcessObjectList is absent on older systems.
/// Only inspect the given direction of kAudioProcessPropertyDevices.
/// https://developer.apple.com/documentation/coreaudio/kaudioprocesspropertydevices
pub(super) fn clients(uid: &str, flow: Flow) -> Result<Vec<String>> {
    let mut matches = devices()?
        .into_iter()
        .filter(|&id| endpoint_id(id, flow).as_deref() == Some(uid));
    let device = matches
        .next()
        .filter(|_| matches.next().is_none())
        .context("Core Audio devices changed")?;
    let running = address(
        if flow == Flow::Playback {
            b"piro"
        } else {
            b"piri"
        },
        None,
    );
    let clients = objects(1, address(b"prs#", None))?;
    Ok(clients
        .into_iter()
        .filter_map(|app| {
            let pid = number(app, &address(b"ppid", None))?;
            if pid == 0 || pid == std::process::id() || number(app, &running)? != 1 {
                return None;
            }
            if !objects(app, address(b"pdv#", Some(flow)))
                .ok()?
                .contains(&device)
            {
                return None;
            }
            text(app, b"pbid")
        })
        .collect())
}

pub(super) fn switch_endpoint(flow: Flow, current: &str, target: &str) -> Result<()> {
    // A stopped session must still be able to restore its previous output.
    request_endpoint(flow, current, target, || Ok(()))?;
    confirm_endpoint(flow, current, target)
}

// An accepted HAL request can take effect even if reading it back fails.
// Temporary playback sessions arm rollback between request and confirmation.
pub(super) fn request_endpoint(
    flow: Flow,
    current: &str,
    target: &str,
    before_write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut ids = devices()?
        .into_iter()
        .filter(|&id| endpoint_id(id, flow).as_deref() == Some(target));
    let id = ids
        .next()
        .filter(|_| ids.next().is_none())
        .context("Audio device changed")?;
    let property = address(default_selector(flow), None);
    apply_endpoint(
        || {
            Ok(can_write(1, &property)
                && current_endpoint(flow)? == current
                && endpoint_id(id, flow).as_deref() == Some(target))
        },
        before_write,
        // SAFETY: Both default device properties take a single
        // AudioObjectID on the system object. Leave system alert output alone.
        || unsafe {
            AudioObjectSetPropertyData(1, &property, 0, null(), 4, (&raw const id).cast())
        },
    )
}

fn apply_endpoint(
    verify: impl FnOnce() -> Result<bool>,
    before_write: impl FnOnce() -> Result<()>,
    write: impl FnOnce() -> i32,
) -> Result<()> {
    ensure!(verify()?, "Audio devices changed.");
    // HAL queries can block while the user presses Stop. Check the
    // session after the last query, immediately before the setter.
    before_write()?;
    ensure!(write() == 0, "Core Audio did not accept that audio device.");
    Ok(())
}

#[test]
fn stopping_during_hal_validation_skips_the_write_but_allows_restore() {
    let stopped = std::cell::Cell::new(false);
    let result = apply_endpoint(
        || {
            stopped.set(true);
            Ok(true)
        },
        || {
            ensure!(!stopped.get(), "stopped");
            Ok(())
        },
        || panic!("changed the default after Stop"),
    );
    assert_eq!(result.unwrap_err().to_string(), "stopped");
    assert!(apply_endpoint(|| Ok(false), || unreachable!(), || unreachable!()).is_err());
    let mut restored = false;
    apply_endpoint(
        || Ok(true),
        || Ok(()),
        || {
            restored = true;
            0
        },
    )
    .unwrap();
    assert!(restored);
}

pub(super) fn confirm_endpoint(flow: Flow, current: &str, target: &str) -> Result<()> {
    await_endpoint(
        current,
        target,
        || current_endpoint(flow),
        || std::thread::sleep(std::time::Duration::from_millis(10)),
    )
}

fn await_endpoint(
    current: &str,
    target: &str,
    mut read: impl FnMut() -> Result<String>,
    mut wait: impl FnMut(),
) -> Result<()> {
    for _ in 0..100 {
        if let Ok(active) = read() {
            if active == target {
                return Ok(());
            }
            ensure!(active == current, "Default audio device changed.");
        }
        wait();
    }
    ensure!(
        read()? == target,
        "The system did not confirm the new audio device."
    );
    Ok(())
}

#[test]
fn hal_confirmation_tolerates_late_readback_but_stops_on_another_selection() {
    let mut reads = 0;
    await_endpoint(
        "old",
        "new",
        || {
            reads += 1;
            match reads {
                1..=30 => Ok("old".into()),
                31..=39 => anyhow::bail!("temporary device list change"),
                _ => Ok("new".into()),
            }
        },
        || {},
    )
    .unwrap();
    assert_eq!(reads, 40);
    assert!(await_endpoint("old", "new", || Ok("manual".into()), || panic!()).is_err());
    assert!(await_endpoint("old", "new", || Ok("old".into()), || {}).is_err());
}

fn microphone_rate(pid: u16) -> Result<(u32, rates::Format)> {
    let mut item = None;
    for id in devices()? {
        if number(id, &address(b"tran", None)) != Some(u32::from_be_bytes(*b"usb "))
            || number(id, &address(b"livn", None)) != Some(1)
            || !crate::catalog::units::accepts(pid, || {
                crate::mac::ports::audio_parent(&text(id, b"uid ")?)
            })
            || !text(id, b"muid").is_some_and(|t| {
                t.to_ascii_uppercase()
                    .ends_with(&format!(":1532:{pid:04X}"))
            })
        {
            continue;
        }
        let mut bytes = 0;
        // SAFETY: input streams may be absent on a matching output-only device.
        if unsafe {
            AudioObjectGetPropertyDataSize(
                id,
                &address(b"stm#", Some(Flow::Capture)),
                0,
                null(),
                &mut bytes,
            )
        } != 0
            || bytes < 4
        {
            continue;
        }
        ensure!(item.is_none(), "Connect one microphone of this model.");
        let key = address(b"nsrt", None);
        let mut hz = 0f64;
        bytes = 8;
        ensure!(
            unsafe {
                AudioObjectGetPropertyData(id, &key, 0, null(), &mut bytes, (&raw mut hz).cast())
            } == 0
                && bytes == 8
                && hz.is_finite()
                && hz.fract() == 0.,
            "Invalid nominal rate"
        );
        let list = address(b"nsr#", None);
        bytes = 0;
        ensure!(
            unsafe { AudioObjectGetPropertyDataSize(id, &list, 0, null(), &mut bytes) } == 0
                && bytes.is_multiple_of(16)
                && (16..=8192).contains(&bytes),
            "Expected a bounded list of nominal rates"
        );
        let mut ranges = vec![[0f64; 2]; bytes as usize / 16];
        let size = bytes;
        ensure!(
            unsafe {
                AudioObjectGetPropertyData(
                    id,
                    &list,
                    0,
                    null(),
                    &mut bytes,
                    ranges.as_mut_ptr().cast(),
                )
            } == 0
                && bytes == size,
            "Rate list changed"
        );
        let can = can_write(id, &key);
        let supported = rates::rates(pid)
            .iter()
            .copied()
            .filter(|r| {
                can && ranges
                    .iter()
                    .any(|[lo, hi]| (*lo..=*hi).contains(&f64::from(*r)))
            })
            .collect();
        let uid = text(id, b"uid ")
            .filter(|s| !s.is_empty())
            .context("Unknown USB microphone")?;
        item = Some((
            id,
            rates::Format {
                id: format!("{id}:{uid}"),
                name: text(id, b"lnam").unwrap_or_else(|| "Microphone".into()),
                hz: hz as u32,
                supported,
                signature: hz.to_le_bytes().to_vec(),
            },
        ));
    }
    item.context("Connect a USB microphone with an active input.")
}
pub(super) fn sampling(pid: u16, edit: Option<&rates::Edit>) -> Result<rates::Format> {
    let (id, current) = microphone_rate(pid)?;
    let Some(edit) = edit else { return Ok(current) };
    ensure!(
        edit.before == current && current.supported.contains(&edit.next),
        "Microphone changed"
    );
    // DeviceIsRunningSomewhere covers playback as well. The nominal
    // device rate is shared. Never take hog mode from an exclusive user.
    let hog = address(b"oink", None);
    // SAFETY: id and property address were obtained on this same worker.
    let hog_supported = unsafe { AudioObjectHasProperty(id, &hog) != 0 };
    ensure!(
        number(id, &address(b"gone", None)) == Some(0)
            && (!hog_supported || number(id, &hog) == Some(u32::MAX)),
        "Stop applications using this microphone before changing the sampling rate."
    );
    let rate = f64::from(edit.next);
    // SAFETY: kAudioDevicePropertyNominalSampleRate is a global Float64.
    ensure!(
        unsafe {
            AudioObjectSetPropertyData(
                id,
                &address(b"nsrt", None),
                0,
                null(),
                8,
                (&raw const rate).cast(),
            )
        } == 0,
        "Core Audio could not set the nominal rate"
    );
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(65));
        if let Ok((now, s)) = microphone_rate(pid)
            && id == now
            && current.id == s.id
            && s.hz == edit.next
        {
            return Ok(s);
        }
    }
    anyhow::bail!("Check the sampling rate after Core Audio restarts.")
}
