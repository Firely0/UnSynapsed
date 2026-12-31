//! Endpoints on a selected USB adapter or verified Blade output. This
//! path also permits OS-provided gain, never advertises it as device memory.
mod blade;
mod sidetone;
use super::*;
use crate::catalog::{
    levels::{Change, Channel, Edit, Flow, MicAction, outputs, surround::blade as internal},
    usb_windows,
};
pub(in crate::catalog) use blade::blade_ports;
use windows_sys::Win32::Media::Audio::eRender;

const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

fn title(device: &Com<Device>) -> Option<String> {
    // SAFETY: OpenPropertyStore returns IPropertyStore on this apartment.
    // Always release any storage returned by GetValue.
    unsafe {
        let properties = Com::<Properties>::acquire("Endpoint properties", |out| {
            (device.vtable().methods.open_properties)(device.raw(), 0, out)
        })
        .ok()?;
        let mut value = PROPVARIANT::default();
        let mut text = [0; 512];
        let status =
            (properties.vtable().methods.get_value)(properties.raw(), &FRIENDLY_NAME, &mut value);
        let read = status >= 0
            && value.Anonymous.Anonymous.vt == VT_LPWSTR
            && PropVariantToString(&value, text.as_mut_ptr(), text.len() as u32) >= 0;
        PropVariantClear(&mut value);
        if !read {
            return None;
        }
        let end = text.iter().position(|u| *u == 0)?;
        String::from_utf16(&text[..end])
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
}
fn identity(device: &Com<Device>) -> Result<String> {
    // SAFETY: IMMDevice::GetId returns a COM-task-allocated null-terminated
    // string. Use it as an opaque ID, and release it before returning.
    unsafe {
        let mut p = ptr::null_mut();
        check(
            (device.vtable().methods.get_id)(device.raw(), &mut p),
            "Endpoint ID",
        )?;
        ensure!(!p.is_null(), "Missing audio endpoint ID");
        let mut len = 0;
        while len < 2048 && *p.add(len) != 0 {
            len += 1;
        }
        let id = String::from_utf16(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p.cast());
        ensure!((1..2048).contains(&len), "Invalid endpoint ID");
        Ok(id?)
    }
}
fn single(pid: u16) -> Result<()> {
    ensure!(
        usb_windows::physical(|_| true)?
            .iter()
            .filter(|&&id| id == pid)
            .count()
            == 1,
        "Connect just one USB audio device of this model."
    );
    Ok(())
}
fn volume(device: &Com<Device>) -> Result<Com<Volume>> {
    // SAFETY: IID_VOLUME requests precisely the IAudioEndpointVolume
    // prefix declared in the parent module.
    unsafe {
        Com::acquire("Audio volume", |out| {
            (device.vtable().methods.activate)(
                device.raw(),
                &IID_VOLUME,
                CLSCTX_ALL,
                ptr::null_mut(),
                out,
            )
        })
    }
}
fn sample(device: &Com<Device>, v: &Com<Volume>, instance: &str, flow: Flow) -> Result<Channel> {
    let id = format!("{}|{}", instance, identity(device)?);
    let mut level = f32::NAN;
    let mut mute = 0;
    let mut state = 0;
    // SAFETY: these getters write one DWORD, FLOAT or BOOL to a local.
    unsafe {
        check(
            (device.vtable().methods.get_state)(device.raw(), &mut state),
            "Audio state",
        )?;
        ensure!(state == DEVICE_STATE_ACTIVE, "Audio endpoint is inactive");
        let levels = if (v.vtable().methods.get_scalar)(v.raw(), &mut level) >= 0
            && (0.0..=1.0).contains(&level)
        {
            vec![level]
        } else {
            vec![]
        };
        let muted = ((v.vtable().methods.get_mute)(v.raw(), &mut mute) >= 0).then_some(mute != 0);
        ensure!(!levels.is_empty() || muted.is_some(), "No active levels");
        Ok(Channel {
            usb: Default::default(),
            id,
            label: title(device).unwrap_or_else(|| flow.label().to_owned()),
            levels,
            muted,
        })
    }
}
// IAudioEndpointVolume may expose the very same controls that are
// already in the hardware panel. Suppress duplicates independently,
// both when listing endpoints and immediately before an edit.
fn exclude_usb(channel: &mut Channel, mask: u32) {
    channel.usb.volume = mask & ENDPOINT_HARDWARE_SUPPORT_VOLUME != 0;
    channel.usb.mute = mask & ENDPOINT_HARDWARE_SUPPORT_MUTE != 0;
}

fn system_channel(
    devices: &Com<Enumerator>,
    pid: u16,
    device: &Com<Device>,
    volume: &Com<Volume>,
    path: &str,
    flow: Flow,
) -> Result<Channel> {
    let mut row = sample(device, volume, path, flow)?;
    if flow == Flow::Capture && crate::catalog::levels::separate_mic(pid) {
        let mut mask = 0;
        // SAFETY: the owned volume interface fills one DWORD.
        unsafe {
            check(
                (volume.vtable().methods.hardware_support)(volume.raw(), &mut mask),
                "Microphone capabilities",
            )?;
        }
        exclude_usb(&mut row, mask);
    }
    if flow == Flow::Capture {
        row.usb.sidetone = sidetone::status(devices, pid, device, path, &row.id);
    }
    Ok(row)
}

#[test]
fn software_and_usb_capture_fields_are_disjoint_even_on_partial_hardware() {
    for mask in 0..=7 {
        let mut row = Channel {
            usb: Default::default(),
            id: "capture".into(),
            label: "Input".into(),
            levels: vec![0.75],
            muted: Some(false),
        };
        let old = row.clone();
        exclude_usb(&mut row, mask);
        assert_eq!(row.percent(), (mask & 1 == 0).then_some(75));
        assert_eq!(row.system_mute(), (mask & 2 == 0).then_some(false));
        assert_eq!(row.muted, Some(false));
        for (change, bit) in [(Change::Volume(60), 1), (Change::Mute(true), 2)] {
            assert_eq!(
                Edit {
                    before: row.clone(),
                    change
                }
                .verify(&row)
                .is_ok(),
                mask & bit == 0
            );
            assert_eq!(
                Edit {
                    before: old.clone(),
                    change
                }
                .verify(&row)
                .is_ok(),
                mask & 3 == 0
            );
        }
    }
}

fn channel_path(
    pid: u16,
    device: &Com<Device>,
    path: String,
    ports: Option<&[(outputs::Key, internal::Port)]>,
) -> Option<String> {
    if let Some(ports) = ports {
        // A codec can keep an endpoint ID across a jack change.
        let port = internal::verified(ports, outputs::key(&identity(device).ok()?))?;
        return Some(format!("blade-{port:?}:{path}"));
    }
    (usb_windows::product(&path, |_| true).is_some_and(|(n, _)| n == pid)
        && crate::catalog::units::node(pid, &path))
    .then_some(path)
}

fn adapters(
    pid: u16,
    flow: Flow,
    mut visit: impl FnMut(&Com<Enumerator>, &Com<Device>, &str) -> Result<()>,
) -> Result<()> {
    single(pid)?;
    let ports = internal::playback_ports(pid, flow)?;
    let (_apartment, devices) = enumerator()?;
    let direction = direction(flow);
    // SAFETY: as in the hardware microphone session, only active
    // IMMDevice objects from the requested direction are queried.
    unsafe {
        let list = Com::<Collection>::acquire("System audio channels", |out| {
            (devices.vtable().methods.enumerate)(devices.raw(), direction, DEVICE_STATE_ACTIVE, out)
        })?;
        let mut count = 0;
        check(
            (list.vtable().methods.count)(list.raw(), &mut count),
            "Audio endpoint count",
        )?;
        for index in 0..count {
            let device = Com::<Device>::acquire("Audio channel", |out| {
                (list.vtable().methods.item)(list.raw(), index, out)
            })?;
            if let Ok(path) = adapter_id(&devices, &device)
                && let Some(path) = channel_path(pid, &device, path, ports.as_deref())
            {
                visit(&devices, &device, &path)?;
            }
        }
    }
    Ok(())
}
pub(in crate::catalog) fn list(pid: u16, flow: Flow) -> Result<Vec<Channel>> {
    let mut found = Vec::new();
    adapters(pid, flow, |devices, dev, path| {
        if let Ok(v) = volume(dev)
            && let Ok(row) = system_channel(devices, pid, dev, &v, path, flow)
        {
            found.push(row)
        }
        Ok(())
    })?;
    Ok(found)
}
pub(in crate::catalog) fn write(pid: u16, flow: Flow, edit: &Edit) -> Result<()> {
    let mut changed = false;
    adapters(pid, flow, |devices, dev, path| {
        if edit.before.id != format!("{}|{}", path, identity(dev)?) {
            return Ok(());
        }
        let ports = internal::playback_ports(pid, flow)?;
        ensure!(
            !changed
                && channel_path(pid, dev, adapter_id(devices, dev)?, ports.as_deref()).as_deref()
                    == Some(path),
            "USB audio channel changed"
        );
        let v = volume(dev)?;
        single(pid)?;
        if matches!(edit.change, Change::Sidetone(_)) {
            ensure!(flow == Flow::Capture, "Invalid or unchanged audio setting");
            sidetone::write(devices, pid, dev, path, &v, edit)?;
        } else {
            edit.verify(&system_channel(devices, pid, dev, &v, path, flow)?)?;
            apply(&v, edit.change)?;
        }
        changed = true;
        Ok(())
    })?;
    ensure!(changed, "Audio channel disconnected");
    Ok(())
}

fn apply(v: &Com<Volume>, change: Change) -> Result<()> {
    // SAFETY: same verified active endpoint and interface as the read.
    // Set exactly one scalar or mute. The event context is optional.
    unsafe {
        match change {
            Change::Sidetone(_) => bail!("Invalid or unchanged audio setting"),
            Change::Mute(m) => check(
                (v.vtable().methods.set_mute)(v.raw(), i32::from(m), ptr::null()),
                "Change endpoint mute",
            ),
            Change::Volume(n) => check(
                (v.vtable().methods.set_scalar)(v.raw(), f32::from(n) / 100., ptr::null()),
                "Set endpoint level",
            ),
        }
    }
}

pub(in crate::catalog) fn toggle_both() -> Result<bool> {
    use windows_sys::Win32::Media::Audio::eMultimedia;
    let (_apartment, devices) = enumerator()?;
    let read = |flow| -> Result<_> {
        // SAFETY: a successful default_endpoint returns one owned reference.
        let dev = unsafe {
            Com::<Device>::acquire("Default audio device", |out| {
                (devices.vtable().methods.default_endpoint)(
                    devices.raw(),
                    direction(flow),
                    eMultimedia,
                    out,
                )
            })?
        };
        let v = volume(&dev)?;
        let muted = sample(&dev, &v, "default", flow)?
            .muted
            .context("No mute control")?;
        Ok((dev, v, muted))
    };
    let mic = read(Flow::Capture)?;
    let output = read(Flow::Playback)?;
    crate::catalog::levels::sync_mute(mic.2, output.2, |flow, mute| {
        let (device, v, before) = if flow == Flow::Playback {
            &output
        } else {
            &mic
        };
        ensure!(
            identity(device)? == endpoint_default(flow, &devices, eMultimedia)?
                && sample(device, v, "default", flow)?.muted == Some(*before),
            "Default audio device changed"
        );
        apply(v, Change::Mute(mute))?;
        ensure!(
            sample(device, v, "default", flow)?.muted == Some(mute),
            "Could not confirm mute"
        );
        Ok(())
    })
}
pub(in crate::catalog) fn microphone(action: MicAction) -> Result<Change> {
    use windows_sys::Win32::Media::Audio::eMultimedia;
    let (_apartment, devices) = enumerator()?;
    // SAFETY: IMMDeviceEnumerator returns one reference to the active
    // capture endpoint. No audio client/stream is created.
    let dev = unsafe {
        Com::<Device>::acquire("Default microphone", |out| {
            (devices.vtable().methods.default_endpoint)(devices.raw(), eCapture, eMultimedia, out)
        })?
    };
    let v = volume(&dev)?;
    let before = sample(&dev, &v, "default", Flow::Capture)?;
    let change = action.desired(before.percent(), before.muted)?;
    apply(&v, change)?;
    let after = sample(&dev, &v, "default", Flow::Capture)?;
    ensure!(after.id == before.id, "Default microphone changed");
    match change {
        Change::Sidetone(_) => bail!("Invalid or unchanged audio setting"),
        Change::Mute(m) => ensure!(
            after.muted == Some(m),
            "The microphone did not change mute state"
        ),
        Change::Volume(_) => {
            return after
                .percent()
                .map(Change::Volume)
                .context("Could not confirm microphone volume");
        }
    }
    Ok(change)
}

fn direction(flow: Flow) -> i32 {
    match flow {
        Flow::Playback => eRender,
        Flow::Capture => eCapture,
    }
}
fn endpoint_default(flow: Flow, devices: &Com<Enumerator>, role: i32) -> Result<String> {
    // SAFETY: an IMMDeviceEnumerator with a documented direction and role returns
    // one owned IMMDevice reference on success.
    let device = unsafe {
        Com::<Device>::acquire("Default audio device", |out| {
            (devices.vtable().methods.default_endpoint)(devices.raw(), direction(flow), role, out)
        })?
    };
    identity(&device)
}
fn visit_active(
    devices: &Com<Enumerator>,
    flow: Flow,
    mut visit: impl FnMut(&Com<Device>) -> Result<()>,
) -> Result<()> {
    // SAFETY: enumerate active endpoints for this direction only, with each COM
    // reference bound to the calling thread and released before teardown.
    unsafe {
        let list = Com::<Collection>::acquire("Audio devices", |out| {
            (devices.vtable().methods.enumerate)(
                devices.raw(),
                direction(flow),
                DEVICE_STATE_ACTIVE,
                out,
            )
        })?;
        let mut count = 0;
        check(
            (list.vtable().methods.count)(list.raw(), &mut count),
            "Audio device count",
        )?;
        ensure!(count <= 1024, "Unexpected audio device count.");
        for i in 0..count {
            let d = Com::<Device>::acquire("Audio device", |out| {
                (list.vtable().methods.item)(list.raw(), i, out)
            })?;
            visit(&d)?;
        }
    }
    Ok(())
}

pub(in crate::catalog) fn endpoints(flow: Flow) -> Result<outputs::Endpoints> {
    audio_endpoints(flow, |_, _| {})
}

pub(in crate::catalog) fn automatic_endpoints(
    flow: Flow,
) -> Result<(outputs::Endpoints, outputs::automatic::HeadsetAdapters)> {
    let mut hs80 = Vec::new();
    let endpoints = audio_endpoints(flow, |id, adapter| {
        if let Some(adapter) = adapter
            && outputs::automatic::hs80_adapter(adapter)
        {
            let container = crate::catalog::devnode::Node::locate(adapter)
                .and_then(|node| node.container())
                .ok();
            hs80.push((id.to_owned(), container));
        }
    })?;
    Ok((endpoints, hs80))
}

fn audio_endpoints(
    flow: Flow,
    mut visit: impl FnMut(&str, Option<&str>),
) -> Result<outputs::Endpoints> {
    use windows_sys::Win32::Media::Audio::eMultimedia;
    let (_apartment, devices) = enumerator()?;
    let mut items = Vec::new();
    visit_active(&devices, flow, |d| {
        let adapter = adapter_id(&devices, d).ok();
        let product = adapter
            .as_deref()
            .and_then(|s| usb_windows::product(s, |_| true))
            .map(|p| p.0);
        let id = identity(d)?;
        visit(&id, adapter.as_deref());
        items.push((id, title(d).unwrap_or_default(), product));
        Ok(())
    })?;
    Ok((endpoint_default(flow, &devices, eMultimedia)?, items))
}

fn cable_driver(path: &str, has_id: impl FnOnce() -> bool) -> bool {
    // Hardware ID from the VB-CABLE driver INF, never the user-editable
    // friendly name. A physical adapter or USB child cannot qualify.
    path.to_ascii_uppercase().starts_with("ROOT\\") && has_id()
}

pub(in crate::catalog) fn cable_ports() -> Result<Vec<crate::catalog::levels::surround::cable::Port>>
{
    virtual_ports(true)
}

/// Mixer feedback checks only compare the paired IDs. They never authorize
/// app routes, and need no default role on systems without call devices.
pub(in crate::catalog) fn mixer_cables()
-> Result<Vec<crate::catalog::levels::surround::cable::Port>> {
    virtual_ports(false)
}

fn virtual_ports(roles: bool) -> Result<Vec<crate::catalog::levels::surround::cable::Port>> {
    use crate::catalog::{devnode::Node, levels::surround::cable::Port};
    use windows_sys::Win32::{
        Devices::Properties::{DEVPKEY_Device_HardwareIds, DEVPROP_TYPE_STRING_LIST},
        Media::Audio::{eCommunications, eConsole, eMultimedia},
    };
    let (_apartment, devices) = enumerator()?;
    let defaults = if roles {
        [eConsole, eMultimedia, eCommunications]
            .into_iter()
            .map(|role| endpoint_default(Flow::Playback, &devices, role))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let mut ports = vec![];
    for flow in [Flow::Capture, Flow::Playback] {
        visit_active(&devices, flow, |dev| {
            let Ok(path) = adapter_id(&devices, dev) else {
                return Ok(());
            };
            if cable_driver(&path, || {
                Node::locate(&path)
                    .and_then(|n| {
                        n.contains(
                            &DEVPKEY_Device_HardwareIds,
                            DEVPROP_TYPE_STRING_LIST,
                            "VBAudioVACWDM",
                        )
                    })
                    .unwrap_or(false)
            }) {
                let id = identity(dev)?;
                ports.push(Port {
                    adapter: path,
                    // An unchecked set of roles must never allow app mic activation.
                    default_output: flow == Flow::Playback && (!roles || defaults.contains(&id)),
                    id,
                    label: title(dev).unwrap_or_default(),
                    flow,
                });
            }
            Ok(())
        })?;
    }
    Ok(ports)
}

#[test]
fn only_an_installed_root_cable_driver_can_publish_a_virtual_microphone() {
    assert!(cable_driver(r"Root\Media\0001", || true));
    assert!(!cable_driver(r"Root\Media\0001", || false));
    for id in [
        r"USB\VID_1532&PID_0529\VBAudioVACWDM",
        r"HDAUDIO\FUNC_01",
        r"SWD\MMDEVAPI\CABLE Input",
    ] {
        assert!(!cable_driver(id, || panic!()));
    }
}

// The SDK exposes endpoint enumeration but no setter. Pin the precise
// IPolicyConfig IID and prefix for this optional user-selected action.
// No registry edits, driver installation or alternate vtable fallback.
#[repr(C)]
struct Policy {
    mix: usize,
    get_format: unsafe extern "system" fn(Raw, *const u16, i32, *mut *mut u8) -> HRESULT,
    reset: usize,
    set_format: unsafe extern "system" fn(Raw, *const u16, *mut u8, *mut u8) -> HRESULT,
    periods_modes_and_properties: [usize; 6],
    set_default: unsafe extern "system" fn(Raw, *const u16, i32) -> HRESULT,
}

mod sampling;
pub(in crate::catalog) use sampling::sampling;
fn policy_client() -> Result<Com<Policy>> {
    use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    const CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const POLICY: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    // SAFETY: the policy client provides exactly the requested IID or
    // fails. The outer is null and the reference stays in this apartment.
    unsafe {
        Com::<Policy>::acquire("Windows audio policy is unavailable", |out| {
            CoCreateInstance(&CLIENT, ptr::null_mut(), CLSCTX_INPROC_SERVER, &POLICY, out)
        })
    }
}
mod defaults;
pub(in crate::catalog) use defaults::{DefaultChange, switch_roles};

pub(in crate::catalog) fn switch_endpoint(
    flow: Flow,
    current: &str,
    target: &str,
    roles: crate::catalog::levels::outputs::routing::Roles,
    before_write: impl Fn() -> Result<()>,
) -> Result<crate::catalog::levels::outputs::routing::Roles> {
    Ok(switch_roles(flow, current, target, roles, before_write)?.roles())
}
