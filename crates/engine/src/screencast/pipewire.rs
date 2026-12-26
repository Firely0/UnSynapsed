//! Read only the portal-provided PipeWire remote. The loop runs on the portal
//! worker so cancelling its future drops the stream, core, context and FD there.
//! Each buffer is returned by RAII before the next poll. Only RGB means escape.
use super::{
    FRAME_TIMEOUT, Shared,
    frame::{FrameView, PixelFormat, Transform},
    portal::StreamTarget,
};
use anyhow::{Context as _, Result, bail, ensure};
use kodecs_pipewire as pw;
use pw::{
    buffer::Buffer,
    loop_::Timeout,
    properties::properties,
    spa::{
        buffer::{ChunkFlags, DataType},
        meta::MetaType,
        param::{
            ParamBuffers, ParamMeta, ParamType,
            format::{FormatProperties as Key, MediaSubtype, MediaType},
            format_utils,
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{Pod, PodBuf, Value, object, property},
        utils::{Direction, Fraction, Rectangle, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
};
use std::{
    cell::Cell,
    os::fd::{BorrowedFd, OwnedFd},
    rc::Rc,
    time::Instant,
};
use tokio::io::unix::AsyncFd;

const DISPATCH_BUDGET: usize = 8;

fn poll_events(fd: BorrowedFd<'_>) -> Result<AsyncFd<BorrowedFd<'_>>> {
    // SAFETY: the borrow keeps the descriptor valid throughout registration.
    // We only poll it and never replace or close it through AsyncFd.
    Ok(unsafe {
        AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE)
            .map_err(std::io::Error::from)?
    })
}

// AsyncFd can report cached readiness immediately. A busy producer must still
// let the outer stop, lock and portal-close futures run on this same thread.
async fn dispatch_ready(
    events: &AsyncFd<BorrowedFd<'_>>,
    mut iterate: impl FnMut() -> Result<usize, pw::Error>,
) -> Result<()> {
    let mut guard = events.readable().await?;
    for _ in 0..DISPATCH_BUDGET {
        if iterate()? == 0 {
            guard.clear_ready();
            return Ok(());
        }
    }
    // Keep edge-triggered readiness until the loop is actually drained.
    guard.retain_ready();
    tokio::task::yield_now().await;
    Ok(())
}

fn format_pod() -> Result<PodBuf> {
    Ok(PodBuf::new(&Value::Object(object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        property!(Key::MediaType, Id, MediaType::Video),
        property!(Key::MediaSubtype, Id, MediaSubtype::Raw),
        property!(
            Key::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        property!(
            Key::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: 1920,
                height: 1080
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        property!(
            Key::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 15, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 240, denom: 1 }
        ),
    )))?)
}

fn buffers_pod() -> Result<PodBuf> {
    // CPU-readable packed pixels only. Never interpret an opaque DMA-BUF as
    // linear pixels or try to map a file descriptor from a frame ourselves.
    let types = (1i32 << DataType::MemFd.as_raw()) | (1i32 << DataType::MemPtr.as_raw());
    Ok(PodBuf::new(&Value::Object(object!(
        SpaTypes::ObjectParamBuffers,
        ParamType::Buffers,
        property!(ParamBuffers::DataType, Choice, Flags, Int, types, types),
    )))?)
}

fn transform_pod() -> Result<PodBuf> {
    Ok(PodBuf::new(&Value::Object(object!(
        SpaTypes::ObjectParamMeta,
        ParamType::Meta,
        property!(ParamMeta::Type, Id, MetaType::VideoTransform),
        property!(ParamMeta::Size, Int, size_of::<u32>() as i32),
    )))?)
}

#[derive(Clone, Copy)]
struct VideoSpec {
    width: u32,
    height: u32,
    format: PixelFormat,
}

impl VideoSpec {
    fn parse(param: &Pod) -> Result<Self> {
        ensure!(
            format_utils::parse_format(param)? == (MediaType::Video, MediaSubtype::Raw),
            "Expected raw video"
        );
        let mut info = VideoInfoRaw::new();
        info.parse(param)?;
        let format = match info.format() {
            VideoFormat::BGRx | VideoFormat::BGRA => PixelFormat::Bgrx,
            VideoFormat::RGBx | VideoFormat::RGBA => PixelFormat::Rgbx,
            _ => bail!("Unsupported pixel format"),
        };
        let size = info.size();
        ensure!(
            (1..=16384).contains(&size.width) && (1..=16384).contains(&size.height),
            "Invalid video dimensions"
        );
        Ok(Self {
            width: size.width,
            height: size.height,
            format,
        })
    }

    fn view<'a>(
        &self,
        data: &'a [u8],
        offset: u32,
        size: u32,
        stride: i32,
        meta: Option<&[u8]>,
    ) -> Result<FrameView<'a>> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|tail| tail.get(..size as usize))
            .context("Invalid PipeWire chunk")?;
        let transform = match meta {
            Some(bytes) => {
                let raw =
                    u32::from_ne_bytes(*bytes.first_chunk().context("Short transform metadata")?);
                ensure!(raw <= 7, "Unknown video transform");
                Transform::from_spa(raw)
            }
            None => Transform::Normal,
        };
        FrameView::new(
            bytes,
            self.width,
            self.height,
            stride.try_into()?,
            self.format,
            transform,
        )
    }

    fn sample(self, buffer: &Buffer<'_>, shared: &Shared) -> Result<bool> {
        let [plane] = buffer.datas() else {
            bail!("Expected one video plane")
        };
        let chunk = plane.chunk().context("Missing video chunk")?;
        if chunk.size() == 0
            || chunk
                .flags()
                .intersects(ChunkFlags::EMPTY | ChunkFlags::CORRUPTED)
        {
            return Ok(false);
        }
        ensure!(
            matches!(plane.type_(), DataType::MemFd | DataType::MemPtr),
            "Unmapped video"
        );
        let view = self.view(
            plane.data().context("Missing pixel data")?,
            chunk.offset(),
            chunk.size(),
            chunk.stride(),
            buffer.metadata(MetaType::VideoTransform),
        )?;
        shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sample(&view)?;
        Ok(true)
    }
}

#[derive(Default)]
struct FrameProgress {
    received: Cell<bool>,
    // Start and most recent arrival in a run of empty or corrupt buffers.
    unusable: Cell<Option<(Instant, Instant)>>,
}

impl FrameProgress {
    fn observe(&self, usable: bool, now: Instant) -> Result<()> {
        if usable {
            self.received.set(true);
            self.unusable.set(None);
            return Ok(());
        }
        // Static monitors can be silent indefinitely. Only fail on continued
        // bad deliveries, never on silence or an isolated bad frame after it.
        let start = self
            .unusable
            .get()
            .filter(|&(_, last)| now.duration_since(last) < FRAME_TIMEOUT)
            .map_or(now, |(start, _)| start);
        self.unusable.set(Some((start, now)));
        ensure!(
            now.duration_since(start) < FRAME_TIMEOUT,
            "No usable PipeWire video frames"
        );
        Ok(())
    }
}

pub(super) async fn stream(fd: OwnedFd, target: StreamTarget, shared: Shared) -> Result<()> {
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_fd_rc(fd, None)?;
    let failed = Rc::new(Cell::new(false));
    let _core_listener = core
        .add_listener_local()
        .error({
            let failed = failed.clone();
            move |id, _, _, _| {
                if id == pw::core::PW_ID_CORE {
                    failed.set(true)
                }
            }
        })
        .register();

    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Video",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
    };
    let target_id = match target {
        StreamTarget::Serial(serial) => {
            props.insert(*pw::keys::TARGET_OBJECT, serial.to_string())?;
            None
        }
        StreamTarget::NodeId(id) => Some(id),
    };

    let stream = StreamRc::new(core, "UnSynapsed Ambient", props)?;
    let format = format_pod()?;
    let buffers = buffers_pod()?;
    let transform = transform_pod()?;
    let progress = Rc::new(FrameProgress::default());
    let _listener = stream
        .add_local_listener_with_user_data(Cell::new(None::<VideoSpec>))
        .state_changed({
            let failed = failed.clone();
            move |_, _, old, new| {
                if matches!(new, StreamState::Unconnected | StreamState::Error(_))
                    || (old == StreamState::Streaming && new == StreamState::Paused)
                {
                    failed.set(true);
                }
            }
        })
        .param_changed({
            let failed = failed.clone();
            move |stream, spec, id, param| {
                if id != ParamType::Format.as_raw() {
                    return;
                }
                let previous = spec.take();
                let Some(param) = param else {
                    if previous.is_some() {
                        failed.set(true);
                    }
                    return;
                };
                let Ok(video) = VideoSpec::parse(param) else {
                    failed.set(true);
                    return;
                };
                spec.set(Some(video));
                if stream.update_params(&mut [&buffers, &transform]).is_err() {
                    failed.set(true);
                }
            }
        })
        .process({
            let failed = failed.clone();
            let progress = progress.clone();
            move |stream, spec| {
                let Some(buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(video) = spec.get() else { return };
                if failed.get() || !shared.lock().is_ok_and(|s| s.requested) {
                    return;
                }
                if video
                    .sample(&buffer, &shared)
                    .and_then(|usable| progress.observe(usable, Instant::now()))
                    .is_err()
                {
                    failed.set(true);
                }
            }
        })
        .register()?;

    stream.connect(
        Direction::Input,
        target_id,
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::DONT_RECONNECT,
        &mut [&format],
    )?;

    let events = poll_events(mainloop.loop_().fd())?;
    let first_frame = tokio::time::sleep(FRAME_TIMEOUT);
    tokio::pin!(first_frame);
    while !failed.get() {
        tokio::select! {
            biased;
            _ = &mut first_frame, if !progress.received.get() => bail!("No PipeWire video frame"),
            step = dispatch_ready(&events, || mainloop.loop_().iterate(Timeout::None)) => step?,
        }
    }
    bail!("PipeWire stream ended")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pw::spa::utils::Id;

    #[test]
    fn sustained_bad_buffers_end_sharing_but_quiet_desktops_and_recovery_do_not() -> Result<()> {
        let frames = FrameProgress::default();
        let start = Instant::now();
        let step = FRAME_TIMEOUT / 2;
        frames.observe(true, start)?;
        assert!(frames.received.get());
        frames.observe(false, start + step)?;
        let resumed = start + 10 * FRAME_TIMEOUT;
        frames.observe(false, resumed)?;
        frames.observe(false, resumed + step)?;
        frames.observe(true, resumed + 2 * step)?;
        frames.observe(false, resumed + 3 * step)?;
        frames.observe(false, resumed + 4 * step)?;
        assert!(frames.observe(false, resumed + 5 * step).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn busy_loop_yields_to_stop_without_losing_the_readiness_edge() -> Result<()> {
        use std::{
            io::{Read, Write},
            os::fd::AsFd,
            os::unix::net::UnixStream,
        };

        let (reader, mut writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        let events = poll_events(reader.as_fd())?;
        writer.write_all(&[1])?;
        // Consume the only real edge. The fake loop keeps reporting work.
        events.readable().await?.retain_ready();
        (&reader).read_exact(&mut [0])?;
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let mut stop = Some(stop);
        let mut calls = 0;
        tokio::select! {
            biased;
            result = dispatch_ready(&events, || {
                calls += 1;
                assert!(calls <= DISPATCH_BUDGET);
                drop(stop.take());
                Ok(1)
            }) => panic!("busy dispatch returned before yielding: {result:?}"),
            _ = stopped => (),
        }
        assert_eq!(calls, DISPATCH_BUDGET);
        let drained = futures_lite::future::poll_once(dispatch_ready(&events, || Ok(0))).await;
        drained.expect("cached readiness was cleared too soon")?;
        assert!(
            futures_lite::future::poll_once(events.readable())
                .await
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn format_negotiation_accepts_only_raw_packed_video() -> Result<()> {
        let offer = format_pod()?;
        assert_eq!(
            format_utils::parse_format(&offer)?,
            (MediaType::Video, MediaSubtype::Raw)
        );
        let buffers = buffers_pod()?;
        assert!(
            buffers
                .as_object()?
                .find_prop(Id(ParamBuffers::DataType.as_raw()))
                .is_some()
        );
        let transform = transform_pod()?;
        assert_eq!(
            transform
                .as_object()?
                .find_prop(Id(ParamMeta::Type.as_raw()))
                .unwrap()
                .value()?,
            Value::Id(Id(MetaType::VideoTransform.as_raw()))
        );
        for (format, expected) in [
            (VideoFormat::BGRx, Some(PixelFormat::Bgrx)),
            (VideoFormat::BGRA, Some(PixelFormat::Bgrx)),
            (VideoFormat::RGBx, Some(PixelFormat::Rgbx)),
            (VideoFormat::RGBA, Some(PixelFormat::Rgbx)),
            (VideoFormat::NV12, None),
        ] {
            let param = PodBuf::new(&Value::Object(object!(
                SpaTypes::ObjectParamFormat,
                ParamType::Format,
                property!(Key::MediaType, Id, MediaType::Video),
                property!(Key::MediaSubtype, Id, MediaSubtype::Raw),
                property!(Key::VideoFormat, Id, format),
                property!(
                    Key::VideoSize,
                    Rectangle,
                    Rectangle {
                        width: 7,
                        height: 5
                    }
                ),
            )))?;
            assert_eq!(VideoSpec::parse(&param).ok().map(|s| s.format), expected);
        }
        Ok(())
    }

    #[test]
    fn chunk_offsets_stride_and_transform_are_checked_before_reading() -> Result<()> {
        let spec = VideoSpec {
            width: 2,
            height: 1,
            format: PixelFormat::Bgrx,
        };
        let data = [99, 99, 3, 2, 1, 0, 6, 5, 4, 0, 99];
        let view = spec.view(&data, 2, 8, 8, None)?;
        assert_eq!(view.rgb_at(0, 0), Some([1, 2, 3]));
        let flipped = spec.view(&data, 2, 8, 8, Some(&4u32.to_ne_bytes()))?;
        assert_eq!(flipped.rgb_at(0, 0), Some([4, 5, 6]));
        for (offset, size, stride) in [
            (2, 7, 8),
            (4, 8, 8),
            (u32::MAX, 8, 8),
            (2, u32::MAX, 8),
            (2, 8, -8),
            (2, 8, 0),
        ] {
            assert!(spec.view(&data, offset, size, stride, None).is_err());
        }
        assert!(spec.view(&data, 2, 8, 8, Some(&[1, 2])).is_err());
        assert!(
            spec.view(&data, 2, 8, 8, Some(&8u32.to_ne_bytes()))
                .is_err()
        );
        Ok(())
    }
}
