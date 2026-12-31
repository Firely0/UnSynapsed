//! One asynchronous MF read at a time. A camera that stops delivering
//! frames cannot keep the preview worker blocked after the user leaves.
use super::*;
use std::{
    ptr,
    sync::mpsc::{self, RecvTimeoutError, SyncSender},
};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{HRESULT, HSTRING, Ref, implement},
};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: balanced with successful initialization on this worker.
        unsafe { CoUninitialize() }
    }
}
struct Media;
impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: last MF object on the worker. No reader is retained by the callback.
        unsafe {
            let _ = MFShutdown();
        }
    }
}
struct Source(IMFMediaSource);
impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: source belongs to this worker.
        unsafe {
            let _ = self.0.Shutdown();
        }
    }
}
struct Lock(IMFMediaBuffer);
impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: one successful Lock per guard. The bytes are already copied.
        unsafe {
            let _ = self.0.Unlock();
        }
    }
}
fn copy(sample: &IMFSample) -> Result<Vec<u8>> {
    // SAFETY: borrow the contiguous buffer only within the successful lock.
    // Bound the slice by the returned lengths, independently of frame metadata.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = ptr::null_mut();
        let (mut capacity, mut used) = (0, 0);
        buffer.Lock(&mut data, Some(&mut capacity), Some(&mut used))?;
        let _lock = Lock(buffer);
        ensure!(
            !data.is_null() && used > 0 && used <= capacity && used as usize <= LIMIT,
            "Invalid camera buffer"
        );
        Ok(std::slice::from_raw_parts(data, used as usize).to_vec())
    }
}
#[implement(IMFSourceReaderCallback)]
struct Callback(SyncSender<Result<Option<Vec<u8>>>>);
impl IMFSourceReaderCallback_Impl for Callback_Impl {
    fn OnReadSample(
        &self,
        status: HRESULT,
        _stream: u32,
        flags: u32,
        _time: i64,
        sample: Ref<IMFSample>,
    ) -> windows::core::Result<()> {
        let result = (|| {
            status.ok()?;
            ensure!(
                flags
                    & ((MF_SOURCE_READERF_ERROR.0
                        | MF_SOURCE_READERF_ENDOFSTREAM.0
                        | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0)
                        as u32)
                    == 0,
                "Camera stopped or changed format"
            );
            sample.as_ref().map(copy).transpose()
        })();
        let _ = self.0.try_send(result);
        Ok(())
    }
    fn OnFlush(&self, _stream: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnEvent(&self, _stream: u32, _event: Ref<IMFMediaEvent>) -> windows::core::Result<()> {
        Ok(())
    }
}
fn attributes(capacity: u32) -> Result<IMFAttributes> {
    let mut attributes = None;
    // SAFETY: fresh writable out parameter.
    unsafe {
        MFCreateAttributes(&mut attributes, capacity)?;
    }
    attributes.context("Cannot create camera attributes")
}
fn mode(t: &IMFMediaType) -> Option<Mode> {
    // SAFETY: queries on a live native video media type. Unsupported types
    // are skipped instead of asking Windows for a default conversion.
    let (size, rate, subtype) = unsafe {
        (
            t.GetUINT64(&MF_MT_FRAME_SIZE).ok()?,
            t.GetUINT64(&MF_MT_FRAME_RATE).ok()?,
            t.GetGUID(&MF_MT_SUBTYPE).ok()?,
        )
    };
    let format = if subtype == MFVideoFormat_MJPG {
        Format::Mjpeg
    } else if subtype == MFVideoFormat_YUY2 {
        Format::Yuy2
    } else {
        return None;
    };
    Mode::new(
        (size >> 32) as u32,
        size as u32,
        (rate >> 32) as u32,
        rate as u32,
        format,
    )
}
pub(super) fn run(device: String, selection: &Selection<'_>, output: &mut Producer) -> Result<()> {
    // SAFETY: create and drop all COM objects in a fresh MTA on this thread.
    // Use the exact symbolic link from KSCATEGORY_VIDEO_CAMERA. There is no
    // default camera, file source, URL or microphone fallback.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Com;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let _media = Media;
        let mut props = attributes(2)?;
        props.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        props.SetString(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            &HSTRING::from(device),
        )?;
        let source = selection.pinned(|| {
            MFCreateDeviceSource(&props)
                .map(Source)
                .context("Cannot open video. Check camera permissions and other applications.")
        })?;
        props = attributes(1)?;
        let (tx, rx) = mpsc::sync_channel(1);
        let callback: IMFSourceReaderCallback = Callback(tx).into();
        props.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source.0, &props)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let mut types = Vec::new();
        for i in 0..512 {
            let Ok(t) = reader.GetNativeMediaType(VIDEO, i) else {
                break;
            };
            if let Some(m) = mode(&t) {
                types.push((m, t));
            }
        }
        output.offer(types.iter().map(|v| v.0).collect())?;
        while let Some(selected) = output.desired() {
            selection.check()?;
            let (_, video) = types
                .iter()
                .find(|v| v.0 == selected)
                .context("Video format disappeared")?;
            reader.SetCurrentMediaType(VIDEO, None, video)?;
            let actual = reader.GetCurrentMediaType(VIDEO)?;
            ensure!(
                mode(&actual) == Some(selected),
                "Video format not available"
            );
            let stride = actual
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .ok()
                .map(|n| n as usize)
                .unwrap_or(selected.bytes() / selected.height as usize);
            let mut last = Instant::now();
            while output.desired() == Some(selected) {
                reader.ReadSample(VIDEO, 0, None, None, None, None)?;
                let frame = loop {
                    if output.desired().is_none() {
                        let _ = reader.Flush(VIDEO);
                        return Ok(());
                    }
                    ensure!(
                        last.elapsed() < Duration::from_secs(6),
                        "No video frames. Close other camera apps and try again."
                    );
                    match rx.recv_timeout(Duration::from_millis(40)) {
                        Ok(v) => break v?,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(_) => bail!("Camera stopped"),
                    }
                };
                if let Some(frame) = frame {
                    output.image(selected, stride, &frame)?;
                    last = Instant::now();
                }
            }
        }
    }
    Ok(())
}
