//! Confirm a real HD Audio endpoint and its adapter connector. Form
//! factor alone can describe a shared headphone/speaker jack.
//! <https://learn.microsoft.com/windows/win32/api/devicetopology/nn-devicetopology-iksjackdescription>
use super::*;
use crate::catalog::levels::{
    outputs::{Key, key},
    surround::blade::Port,
};
use windows::Win32::{
    Media::{
        Audio::{IDeviceTopology, IMMDevice, IPart},
        KernelStreaming::{
            IKsJackDescription, KSJACK_DESCRIPTION, ePortConnIntegratedDevice, ePortConnJack,
        },
    },
    System::Com::CLSCTX_INPROC_SERVER,
};
use windows_core::Interface;
use windows_sys::Win32::{
    Media::Audio::{Headphones, Headset, PKEY_AudioEndpoint_FormFactor, Speakers},
    System::Variant::VT_UI4,
};

pub(super) fn form_factor(device: &Com<Device>) -> Option<i32> {
    // SAFETY: query the documented VT_UI4 property and clear its storage
    // before returning, including malformed values.
    unsafe {
        let properties = Com::<Properties>::acquire("Endpoint properties", |out| {
            (device.vtable().methods.open_properties)(device.raw(), 0, out)
        })
        .ok()?;
        let mut value = PROPVARIANT::default();
        let status = (properties.vtable().methods.get_value)(
            properties.raw(),
            &PKEY_AudioEndpoint_FormFactor,
            &mut value,
        );
        let result = if status >= 0 && value.Anonymous.Anonymous.vt == VT_UI4 {
            Some(value.Anonymous.Anonymous.Anonymous.uintVal as i32)
        } else {
            None
        };
        PropVariantClear(&mut value);
        result
    }
}

fn physical(adapter: &str, form: i32, jack: KSJACK_DESCRIPTION) -> Option<Port> {
    let id = adapter.to_ascii_uppercase();
    if ![r"HDAUDIO\FUNC_01&VEN_", r"INTELAUDIO\FUNC_01&VEN_"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
        || !jack.IsConnected.as_bool()
    {
        return None;
    }
    if form == Speakers && jack.PortConnection == ePortConnIntegratedDevice {
        Some(Port::Speakers)
    } else if (form == Headphones || form == Headset) && jack.PortConnection == ePortConnJack {
        Some(Port::Headphones)
    } else {
        None
    }
}

fn jack(device: &Com<Device>) -> Option<KSJACK_DESCRIPTION> {
    // SAFETY: device owns the IMMDevice on this apartment. Borrow it
    // only for this call. The connector and IPart references are owned.
    unsafe {
        let raw = device.raw();
        let endpoint = IMMDevice::from_raw_borrowed(&raw)?;
        let topology: IDeviceTopology = endpoint.Activate(CLSCTX_INPROC_SERVER, None).ok()?;
        if topology.GetConnectorCount().ok()? != 1 {
            return None;
        }
        let connector = topology.GetConnector(0).ok()?.GetConnectedTo().ok()?;
        let part: IPart = connector.cast().ok()?;
        let mut out = ptr::null_mut();
        part.Activate(
            CLSCTX_INPROC_SERVER.0,
            &IKsJackDescription::IID,
            Some(&mut out),
        )
        .ok()?;
        if out.is_null() {
            return None;
        }
        let jack = IKsJackDescription::from_raw(out);
        if jack.GetJackCount().ok()? != 1 {
            return None;
        }
        let mut info = KSJACK_DESCRIPTION::default();
        jack.GetJackDescription(0, &mut info).ok()?;
        Some(info)
    }
}

pub(in crate::catalog) fn blade_ports() -> Result<Vec<(Key, Port)>> {
    let (_apartment, devices) = enumerator()?;
    let mut ports = vec![];
    // SAFETY: active render endpoints only. All typed interfaces are
    // released on the current apartment before its guard is dropped.
    unsafe {
        let list = Com::<Collection>::acquire("Audio devices", |out| {
            (devices.vtable().methods.enumerate)(devices.raw(), eRender, DEVICE_STATE_ACTIVE, out)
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
            if let Ok(adapter) = adapter_id(&devices, &d)
                && let Some(form) = form_factor(&d)
                && let Some(info) = jack(&d)
                && let Some(port) = physical(&adapter, form, info)
            {
                ports.push((key(&identity(&d)?), port));
            }
        }
    }
    Ok(ports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::KernelStreaming::ePortConnBothIntegratedAndJack;
    #[test]
    fn built_in_requires_matching_codec_form_factor_and_connected_jack() {
        let mut info = KSJACK_DESCRIPTION {
            PortConnection: ePortConnIntegratedDevice,
            IsConnected: true.into(),
            ..Default::default()
        };
        let id = r"HDAUDIO\FUNC_01&VEN_10EC&DEV_298";
        assert_eq!(physical(id, Speakers, info), Some(Port::Speakers));
        assert_eq!(physical(r"USB\VID_1532", Speakers, info), None);
        assert_eq!(physical(r"SWD\MMDEVAPI", Speakers, info), None);
        assert_eq!(physical(id, Headphones, info), None);
        info.PortConnection = ePortConnBothIntegratedAndJack;
        assert_eq!(physical(id, Speakers, info), None);
        info.PortConnection = ePortConnJack;
        assert_eq!(physical(id, Speakers, info), None);
        assert_eq!(physical(id, Headphones, info), Some(Port::Headphones));
        info.IsConnected = false.into();
        assert_eq!(physical(id, Headphones, info), None);
    }
}
