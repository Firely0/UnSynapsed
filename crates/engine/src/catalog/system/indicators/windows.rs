//! Mute notifications from the two multimedia defaults. No capture,
//! session enumeration, level changes or storage of endpoint identities.
//! Callbacks only wake the owner. Even on a mute event, query GetMute
//! again on the worker before deriving a keyboard indicator.
use super::Mutes;
use crate::meter::windows::{Apartment, enumerator};
use anyhow::{Context, Result};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            AUDIO_VOLUME_NOTIFICATION_DATA, DEVICE_STATE, DEVICE_STATE_ACTIVE, EDataFlow, ERole,
            Endpoints::{
                IAudioEndpointVolume, IAudioEndpointVolumeCallback,
                IAudioEndpointVolumeCallback_Impl,
            },
            IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
            eCapture, eMultimedia, eRender,
        },
        System::Com::CLSCTX_INPROC_SERVER,
    },
    core::{Interface, PCWSTR, implement},
};

const LEVEL: u8 = 1;
const ROUTE: u8 = 2;

#[implement(IMMNotificationClient, IAudioEndpointVolumeCallback)]
struct Changed(Arc<AtomicU8>);

impl IAudioEndpointVolumeCallback_Impl for Changed_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        self.0.fetch_or(LEVEL, Ordering::Release);
        Ok(())
    }
}
impl IMMNotificationClient_Impl for Changed_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.0.fetch_or(ROUTE, Ordering::Release);
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.0.fetch_or(ROUTE, Ordering::Release);
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if role == eMultimedia && (flow == eCapture || flow == eRender) {
            self.0.fetch_or(ROUTE, Ordering::Release);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

struct Endpoint {
    device: IMMDevice,
    volume: IAudioEndpointVolume,
    callback: IAudioEndpointVolumeCallback,
}
impl Endpoint {
    fn watch(
        devices: &IMMDeviceEnumerator,
        flow: EDataFlow,
        changed: &IMMNotificationClient,
    ) -> Result<Self> {
        let callback = changed.cast()?;
        // SAFETY: worker-owned enumerator and its MTA outlive the device
        // and both callback registrations. Only the mute bit is queried.
        unsafe {
            let device = devices.GetDefaultAudioEndpoint(flow, eMultimedia)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_INPROC_SERVER, None)?;
            volume.RegisterControlChangeNotify(&callback)?;
            Ok(Self {
                device,
                volume,
                callback,
            })
        }
    }
    fn muted(&self) -> Option<bool> {
        // SAFETY: the device and endpoint are owned by this same MTA.
        unsafe {
            if self.device.GetState().ok()? != DEVICE_STATE_ACTIVE {
                return None;
            }
            Some(self.volume.GetMute().ok()?.as_bool())
        }
    }
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        // SAFETY: balance a successful registration before either
        // interface is released. Never run unregister from the callback.
        let _ = unsafe { self.volume.UnregisterControlChangeNotify(&self.callback) };
    }
}

pub(super) struct Audio {
    defaults: [Option<Endpoint>; 2],
    devices: IMMDeviceEnumerator,
    callback: IMMNotificationClient,
    dirty: Arc<AtomicU8>,
    _apartment: Apartment,
}
impl Audio {
    pub(super) fn new() -> Result<Self> {
        let (apartment, owner) = enumerator()?;
        let raw = owner.raw();
        // SAFETY: owner holds a live IMMDeviceEnumerator. Clone its COM
        // reference and release it before leaving the original apartment.
        let devices = unsafe { IMMDeviceEnumerator::from_raw_borrowed(&raw) }
            .context(super::AUDIO_UNAVAILABLE)?
            .clone();
        let dirty = Arc::new(AtomicU8::new(ROUTE));
        let callback = Changed(dirty.clone()).into();
        // SAFETY: the callback is retained until unregistration in drop.
        unsafe {
            devices.RegisterEndpointNotificationCallback(&callback)?;
        }
        Ok(Self {
            defaults: [None, None],
            devices,
            callback,
            dirty,
            _apartment: apartment,
        })
    }
    pub(super) fn changed(&self) -> bool {
        self.dirty.load(Ordering::Acquire) != 0
    }
    pub(super) fn read(&mut self) -> Mutes {
        if self.dirty.swap(0, Ordering::AcqRel) & ROUTE != 0 {
            self.defaults = [None, None];
        }
        let values = std::array::from_fn(|i| {
            if self.defaults[i].is_none() {
                self.defaults[i] =
                    Endpoint::watch(&self.devices, [eRender, eCapture][i], &self.callback).ok();
            }
            let value = self.defaults[i].as_ref().and_then(Endpoint::muted);
            if value.is_none() {
                self.defaults[i] = None;
            }
            value
        });
        if self.dirty.load(Ordering::Acquire) & ROUTE == 0 {
            let [speaker, mic] = values;
            Mutes { speaker, mic }
        } else {
            Mutes::default()
        }
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        // SAFETY: unregister on the worker before dropping the enumerator,
        // callback and apartment. Concurrent callbacks contain no handles.
        let _ = unsafe {
            self.devices
                .UnregisterEndpointNotificationCallback(&self.callback)
        };
    }
}

#[test]
fn callbacks_are_coalesced_hints_and_never_read_endpoint_or_key_data() -> windows::core::Result<()>
{
    use windows::Win32::Media::Audio::eCommunications;
    let dirty = Arc::new(AtomicU8::new(0));
    let signals: windows::core::ComObject<Changed> =
        windows::core::ComObject::new(Changed(dirty.clone()));
    let listener: IMMNotificationClient = signals.to_interface();
    let changed: IAudioEndpointVolumeCallback = signals.into_interface();
    // SAFETY: these are our own in-memory callbacks with no endpoint.
    // No function accesses the Windows audio service.
    unsafe {
        listener.OnDefaultDeviceChanged(eCapture, eCommunications, PCWSTR::null())?;
        assert_eq!(dirty.load(Ordering::Acquire), 0);
        let mut event = AUDIO_VOLUME_NOTIFICATION_DATA::default();
        for _ in 0..3 {
            changed.OnNotify(&mut event)?;
        }
        assert_eq!(dirty.load(Ordering::Acquire), LEVEL);
        listener.OnDefaultDeviceChanged(eRender, eMultimedia, PCWSTR::null())?;
        assert_eq!(dirty.swap(0, Ordering::AcqRel), LEVEL | ROUTE);
        listener.OnDefaultDeviceChanged(eCapture, eMultimedia, PCWSTR::null())?;
    }
    assert_eq!(dirty.load(Ordering::Acquire), ROUTE);
    Ok(())
}
