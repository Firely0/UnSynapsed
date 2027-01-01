//! The system headphone route needs the speaker assignments from the
//! selected render endpoint. CPAL 0.18 requests DIRECTOUT, which has no
//! assignments. Pass the validated GetMixFormat allocation to WASAPI intact.
//! <https://learn.microsoft.com/windows/win32/coreaudio/loopback-recording>
use super::{Endpoints, Mode, Shared, Source, Tap};
use crate::meter::windows::{Apartment, enumerator};
use ::windows::{
    Win32::{
        Media::Audio::{
            DEVICE_STATE_ACTIVE, IAudioClient, IMMDeviceEnumerator, IMMEndpoint, WAVEFORMATEX,
            eRender,
        },
        System::Com::{CLSCTX_ALL, CoTaskMemFree},
    },
    core::{Interface, PCWSTR},
};
use anyhow::{Context, Result, ensure};
use std::{
    ptr::NonNull,
    sync::mpsc::sync_channel,
    thread::{self, JoinHandle},
    time::Duration,
};

mod capture;
mod format;
#[cfg(test)]
mod tests;
use format::Format;

const CHANGED: &str = "Audio devices changed. Refresh and choose the endpoint again.";
const STOPPED: &str = "Playback stopped. Check the selected audio devices.";

struct MixFormat(NonNull<WAVEFORMATEX>);

impl Drop for MixFormat {
    fn drop(&mut self) {
        // SAFETY: GetMixFormat transferred this task allocation to us.
        unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) }
    }
}

struct Endpoint {
    client: IAudioClient,
    mix: MixFormat,
    format: Format,
    // Release the client before uninitializing COM on this same thread.
    _apartment: Apartment,
}

impl Endpoint {
    fn open(id: &str) -> Result<Self> {
        ensure!(!id.is_empty() && !id.contains('\0'), CHANGED);
        let (apartment, devices) = enumerator()?;
        let raw = devices.raw();
        let name = id.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: enumerator() owns this IMMDeviceEnumerator in our apartment.
        // GetDevice borrows the live, NUL-terminated opaque endpoint ID.
        // Never fall back to a new default or accept a capture endpoint.
        let (client, mix, format) = unsafe {
            let devices =
                IMMDeviceEnumerator::from_raw_borrowed(&raw).context("Audio device enumeration")?;
            let device = devices.GetDevice(PCWSTR(name.as_ptr()))?;
            ensure!(
                device.cast::<IMMEndpoint>()?.GetDataFlow()? == eRender,
                "Select an output-only device as the signal source."
            );
            ensure!(device.GetState()? == DEVICE_STATE_ACTIVE, CHANGED);
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix =
                MixFormat(NonNull::new(client.GetMixFormat()?).context("Missing endpoint format")?);
            let format = Format::read(mix.0)?;
            (client, mix, format)
        };
        Ok(Self {
            client,
            mix,
            format,
            _apartment: apartment,
        })
    }
}

// Refresh only inspects capabilities. It never initializes or starts a stream.
pub(super) fn channels(id: &str) -> Result<u16> {
    Ok(Endpoint::open(id)?.format.layout.channels.into())
}

// Recheck after CPAL resolves the selected device, including on Test.
// Its output config carries no mask and the picker can be stale.
pub(super) fn headphone_output(
    id: &str,
    config: &cpal::StreamConfig,
    sample: cpal::SampleFormat,
) -> Result<cpal::SampleFormat> {
    Endpoint::open(id)
        .context(CHANGED)?
        .format
        .headphone_output(config, sample)
}

// Device-page monitoring uses the headphone renderer too. A channel count
// alone would turn 5.1 side speakers into backs and lose dialogue on 3.0.
pub(super) fn headphone_source<'a>(
    devices: &'a Endpoints,
    bus: &Shared,
    mode: Mode,
) -> Result<Option<&'a str>> {
    let Some(Source::Monitor(source)) = &devices.source else {
        return Ok(None);
    };
    if mode != Mode::Live || devices.front.is_some() {
        return Ok(None);
    }
    let mix = bus.mix.lock().map_err(|_| anyhow::anyhow!(CHANGED))?;
    if mix.headphones.is_none() {
        return Ok(None);
    }
    ensure!(source != &devices.rear && mix.mic.is_none(), CHANGED);
    Ok(Some(source))
}

pub(super) struct Listener {
    id: String,
    format: Format,
    tap: Tap,
    bus: Shared,
    worker: Option<JoinHandle<()>>,
}

pub(super) fn listen(id: &str, bus: &Shared) -> Result<(Listener, Tap)> {
    let meters = bus.meters.as_ref().context(CHANGED)?;
    let format = Endpoint::open(id)?.format;
    meters.set_map(format.layout.indices.map(|s| s.is_some()));
    let tap = Tap::new(format.rate);
    let listener = Listener {
        id: id.to_owned(),
        format,
        tap: tap.clone(),
        bus: bus.clone(),
        worker: None,
    };
    Ok((listener, tap))
}

impl Listener {
    pub(super) fn play(&mut self) -> Result<()> {
        ensure!(self.worker.is_none(), STOPPED);
        let (id, format, tap, bus) = (
            self.id.clone(),
            self.format,
            self.tap.clone(),
            self.bus.clone(),
        );
        let (ready, reply) = sync_channel(1);
        // The device, client and every packet stay in one COM apartment.
        // A failed Start must reach the owner before it changes any defaults.
        self.worker = Some(thread::Builder::new().name("audio-loopback".into()).spawn(
            move || {
                if let Err(error) = capture::run(&id, format, &tap, &bus, &ready) {
                    bus.fail();
                    let _ = ready.try_send(Err(error));
                }
            },
        )?);
        reply
            .recv_timeout(Duration::from_secs(2))
            .context(STOPPED)?
    }

    pub(super) fn check(&self) -> Result<()> {
        // Poll on the session worker, outside the capture and render loops.
        ensure!(
            self.worker.as_ref().is_some_and(|h| !h.is_finished()),
            STOPPED
        );
        ensure!(Endpoint::open(&self.id)?.format == self.format, CHANGED);
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.bus.stop();
            let _ = worker.join();
        }
    }
}
