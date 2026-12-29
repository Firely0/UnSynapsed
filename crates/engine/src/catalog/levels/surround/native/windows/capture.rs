//! Drain an exact-format, shared-mode WASAPI loopback stream on its own
//! worker. No device enumeration, UI locks or file I/O in the packet loop.
use super::{CHANGED, Endpoint, Format, STOPPED, Shared, Tap};
use ::windows::Win32::{
    Foundation::HANDLE,
    Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient,
    },
};
use anyhow::{Result, ensure};
use std::{
    io, mem,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr, slice,
    sync::{atomic::Ordering, mpsc::SyncSender},
};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{CreateEventW, WaitForSingleObject},
};

fn event() -> io::Result<OwnedHandle> {
    // SAFETY: unnamed non-inheritable auto-reset event, initially unsignaled.
    let event = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful CreateEventW transfers one handle to us.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

struct Running<'a>(&'a IAudioClient);
impl Drop for Running<'_> {
    fn drop(&mut self) {
        // SAFETY: only armed after Start. All packets have been released.
        let _ = unsafe { self.0.Stop() };
    }
}

pub(super) fn run(
    id: &str,
    format: Format,
    tap: &Tap,
    bus: &Shared,
    ready: &SyncSender<Result<()>>,
) -> Result<()> {
    // Drop the event last, after the client that registered it.
    let event = event()?;
    let endpoint = Endpoint::open(id)?;
    ensure!(endpoint.format == format, CHANGED);
    if bus.stopped() {
        let _ = ready.try_send(Ok(()));
        return Ok(());
    }
    let client = &endpoint.client;
    // SAFETY: this is the selected render client's own GetMixFormat
    // allocation. Shared event-driven streams use zero period and duration.
    // No format conversion, automatic routing or endpoint volume changes.
    let (source, capacity) = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            0,
            0,
            endpoint.mix.0.as_ptr(),
            None,
        )?;
        client.SetEventHandle(HANDLE(event.as_raw_handle()))?;
        let source: IAudioCaptureClient = client.GetService()?;
        (source, client.GetBufferSize()?)
    };
    ensure!(capacity != 0, STOPPED);
    // Release each packet before conversion. A disconnected source can
    // fail during ReleaseBuffer, in which case nothing may reach the tap.
    let mut scratch = vec![0; format.byte_len(capacity)?];
    if bus.stopped() {
        let _ = ready.try_send(Ok(()));
        return Ok(());
    }
    ensure!(crate::foreground::on_console(), STOPPED);
    // SAFETY: the initialized client has a live event and capture interface.
    unsafe { client.Start()? };
    let _running = Running(client);
    if ready.try_send(Ok(())).is_err() {
        return Ok(());
    }
    while !bus.stopped() {
        // A silent source may never signal. Limit stop latency and also
        // drain after a timeout so device invalidation cannot go unnoticed.
        // SAFETY: the owned event is live throughout this call.
        match unsafe { WaitForSingleObject(event.as_raw_handle(), 20) } {
            WAIT_OBJECT_0 | WAIT_TIMEOUT => {}
            _ => return Err(io::Error::last_os_error().into()),
        }
        // SAFETY: source belongs to the exact-format client above. The
        // scratch capacity is the maximum frame count from that client.
        while !bus.stopped()
            && unsafe {
                read(
                    &source,
                    &mut scratch,
                    format,
                    tap,
                    bus,
                    crate::foreground::on_console,
                )?
            }
        {}
    }
    Ok(())
}

// Every nonempty GetBuffer has exactly one matching ReleaseBuffer on the
// acquiring thread, including malformed packets, cancellation and unwinding.
// https://learn.microsoft.com/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer
struct Packet<'a> {
    source: &'a IAudioCaptureClient,
    frames: u32,
}
impl Packet<'_> {
    fn release(&mut self) -> ::windows::core::Result<()> {
        let frames = mem::take(&mut self.frames);
        if frames != 0 {
            // SAFETY: consume the whole acquired packet exactly once.
            unsafe { self.source.ReleaseBuffer(frames)? };
        }
        Ok(())
    }
}
impl Drop for Packet<'_> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// # Safety
/// The capture client must supply packets in `format`. For each nonempty
/// nonsilent packet, any non-null pointer must refer to all reported
/// frames until ReleaseBuffer. The caller owns the stream on this thread.
pub(super) unsafe fn read(
    source: &IAudioCaptureClient,
    scratch: &mut [u8],
    format: Format,
    tap: &Tap,
    bus: &Shared,
    on_console: impl Fn() -> bool,
) -> Result<bool> {
    // Loopback spans user sessions. A busy queue can keep us in the drain
    // loop across a console handoff without ever returning to the wait.
    ensure!(on_console(), STOPPED);
    let mut data = ptr::null_mut();
    let (mut frames, mut flags) = (0, 0);
    // SAFETY: the capture interface is confined to this thread. Required
    // out-parameters are valid, and no timestamp is needed for the queue.
    unsafe { source.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
    if frames == 0 {
        // AUDCLNT_S_BUFFER_EMPTY leaves the data pointer unspecified.
        return Ok(false);
    }
    let mut packet = Packet { source, frames };
    let bytes = format.byte_len(frames)?;
    ensure!(bytes <= scratch.len(), STOPPED);
    let active = || !bus.stopped() && bus.opened.load(Ordering::Acquire);
    if !active() {
        packet.release()?;
        return Ok(true);
    }
    let pcm = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
        // The driver need not supply readable bytes for silent frames.
        None
    } else {
        ensure!(!data.is_null(), STOPPED);
        // SAFETY: the entire packet is live until release. We copy only
        // the validated frame span, without assuming sample alignment.
        scratch[..bytes].copy_from_slice(unsafe { slice::from_raw_parts(data, bytes) });
        Some(&scratch[..bytes])
    };
    packet.release()?;
    // Also reject packets acquired during a handoff.
    ensure!(on_console(), STOPPED);
    format.feed(tap, frames, pcm, active)?;
    Ok(true)
}
