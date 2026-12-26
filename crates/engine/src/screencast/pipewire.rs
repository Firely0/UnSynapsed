//! Read only the portal-provided PipeWire remote. The loop runs on the portal
//! worker so cancelling its future drops the stream, core, context and FD there.
//! Each buffer is returned by RAII before the next poll. Only RGB means escape.
use super::{
    FRAME_TIMEOUT, Refresh, Shared,
    formats::{Depth, VideoSpec, offer},
    frame::{Damage, FrameView, Rect, Transform},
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
        meta::{MetaType, MetaVideoCrop, video_damage},
        param::{ParamBuffers, ParamMeta, ParamType},
        pod::{PodBuf, Value, object, property},
        utils::{Direction, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
};
use std::{
    cell::Cell,
    os::fd::{BorrowedFd, OwnedFd},
    rc::Rc,
    time::{Duration, Instant},
};
use tokio::io::unix::AsyncFd;

const DISPATCH_BUDGET: usize = 8;
// Allow for a millisecond of source jitter and timer rounding without
// holding up graph control events for a frame interval (at least 100 ms).
const NEAR_DEADLINE: Duration = Duration::from_millis(4);

fn dispatch_deadline(requested: Option<Instant>, now: Instant) -> Option<Instant> {
    requested.filter(|&at| at > now && at - now <= NEAR_DEADLINE)
}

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
async fn wait_for_sample(shared: &Shared) {
    // At a matching source and sample rate, a notification just before the
    // deadline can otherwise cost an entire frame. Wait once, before taking
    // a buffer or touching pixels. Stop and lock can still cancel this wait.
    // The callback rechecks demand and the actual sampling deadline.
    let requested = shared.try_lock().ok().and_then(|s| s.requested);
    if let Some(at) = dispatch_deadline(requested, Instant::now()) {
        tokio::time::sleep_until(at.into()).await;
    }
}

async fn dispatch_ready(
    events: &AsyncFd<BorrowedFd<'_>>,
    delay: impl Future<Output = ()>,
    mut iterate: impl FnMut() -> Result<usize, pw::Error>,
) -> Result<()> {
    let mut guard = events.readable().await?;
    delay.await;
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

fn meta_pod(kind: MetaType, size: usize) -> Result<PodBuf> {
    Ok(PodBuf::new(&Value::Object(object!(
        SpaTypes::ObjectParamMeta,
        ParamType::Meta,
        property!(ParamMeta::Type, Id, kind),
        property!(ParamMeta::Size, Int, size as i32),
    )))?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    stride: i32,
    transform: Transform,
    crop: Rect,
}

// Bound the parser even if a producer sends more records than requested.
const DAMAGE_RECTS: usize = 16;

impl VideoSpec {
    #[cfg(test)]
    fn layout(self, stride: i32, meta: Option<&[u8]>, crop: Option<&[u8]>) -> Result<Layout> {
        self.checked_layout(stride, meta, crop, None)
    }

    fn checked_layout(
        self,
        stride: i32,
        meta: Option<&[u8]>,
        crop: Option<&[u8]>,
        previous: Option<Layout>,
    ) -> Result<Layout> {
        let transform = match meta {
            Some(bytes) => {
                let raw =
                    u32::from_ne_bytes(*bytes.first_chunk().context("Short transform metadata")?);
                ensure!(raw <= 7, "Unknown video transform");
                Transform::from_spa(raw)
            }
            None => {
                ensure!(
                    previous.is_none_or(|p| p.transform == Transform::Normal),
                    "Missing video transform"
                );
                Transform::Normal
            }
        };
        let full = Rect {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        };
        let visible = match crop {
            Some(bytes) if bytes.len() != size_of::<MetaVideoCrop>() => {
                bail!("Invalid PipeWire chunk")
            }
            Some(bytes) if bytes.iter().any(|&b| b != 0) => {
                self.region(bytes).context("Invalid PipeWire chunk")?
            }
            _ => {
                // A producer can omit crop from the outset. Once it
                // restricts visibility, an empty slot cannot expand it.
                ensure!(
                    previous.is_none_or(|p| p.crop == full),
                    "Missing video crop"
                );
                full
            }
        };
        Ok(Layout {
            stride,
            transform,
            crop: visible,
        })
    }

    fn region(self, bytes: &[u8]) -> Option<Rect> {
        let r = video_damage(bytes).next()?.region;
        let x = u32::try_from(r.position.x).ok()?;
        let y = u32::try_from(r.position.y).ok()?;
        let (w, h) = (r.size.width, r.size.height);
        (x < self.width
            && y < self.height
            && w > 0
            && h > 0
            && w <= self.width - x
            && h <= self.height - y)
            .then_some(Rect { x, y, w, h })
    }

    fn damage(self, crop: Rect, meta: Option<&[u8]>) -> Damage {
        let size = size_of::<MetaVideoCrop>();
        let Some(bytes) = meta.filter(|b| {
            !b.is_empty() && b.len().is_multiple_of(size) && b.len() / size <= DAMAGE_RECTS
        }) else {
            return Damage::Full;
        };
        let mut damage = Damage::Still;
        for bytes in bytes.chunks_exact(size) {
            // SPA ends the list at the first empty region. A malformed
            // terminator cannot prove that the desktop was unchanged.
            if bytes.iter().all(|&b| b == 0) {
                break;
            }
            let Some(rect) = self.region(bytes) else {
                return Damage::Full;
            };
            if let Some(mut rect) = rect.intersect(crop) {
                rect.x -= crop.x;
                rect.y -= crop.y;
                damage = damage.merge(Damage::Changed(rect));
            }
        }
        damage
    }

    fn frame<'a>(
        self,
        data: &'a [u8],
        offset: u32,
        size: u32,
        layout: Layout,
    ) -> Result<FrameView<'a>> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|tail| tail.get(..size as usize))
            .context("Invalid PipeWire chunk")?;
        FrameView::new(
            bytes,
            self.width,
            self.height,
            layout.stride.try_into()?,
            self.format,
            layout.transform,
        )?
        .cropped(layout.crop)
    }

    #[cfg(test)]
    fn view<'a>(
        self,
        data: &'a [u8],
        offset: u32,
        size: u32,
        stride: i32,
        meta: Option<&[u8]>,
        crop: Option<&[u8]>,
    ) -> Result<FrameView<'a>> {
        self.frame(data, offset, size, self.layout(stride, meta, crop)?)
    }

    fn sample(self, buffer: &Buffer<'_>, shared: &Shared, progress: &FrameProgress) -> Result<()> {
        let [plane] = buffer.datas() else {
            bail!("Expected one video plane")
        };
        let chunk = plane.chunk().context("Missing video chunk")?;
        let now = Instant::now();
        if !progress.readable(buffer.metadata(MetaType::Header))
            || chunk.size() == 0
            || chunk
                .flags()
                .intersects(ChunkFlags::EMPTY | ChunkFlags::CORRUPTED)
        {
            // A missing buffer breaks damage continuity even between reads.
            progress.discontinuous.set(true);
            if shared.lock().is_ok_and(|s| s.due(now)) {
                progress.observe(false, now)?;
            }
            return Ok(());
        }
        let layout = self.checked_layout(
            chunk.stride(),
            buffer.metadata(MetaType::VideoTransform),
            buffer.metadata(MetaType::VideoCrop),
            progress.layout.get(),
        )?;
        let damage = progress.changes(self, layout, buffer.metadata(MetaType::VideoDamage));
        let read = shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read_if_due(now, damage, || {
                ensure!(
                    matches!(plane.type_(), DataType::MemFd | DataType::MemPtr),
                    "Unmapped video"
                );
                self.frame(
                    plane.data().context("Missing pixel data")?,
                    chunk.offset(),
                    chunk.size(),
                    layout,
                )
            })?;
        if read {
            progress.observe(true, now)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct FrameProgress {
    layout: Cell<Option<Layout>>,
    discontinuous: Cell<bool>,
    sequence: Cell<Option<u64>>,
    received: Cell<bool>,
    // Start and most recent arrival in a run of empty or corrupt buffers.
    unusable: Cell<Option<(Instant, Instant)>>,
}

impl FrameProgress {
    fn negotiate(&self, previous: Option<VideoSpec>, video: VideoSpec) {
        self.discontinuous.set(true);
        // A repeated format event or a sequence gap invalidates damage,
        // but only a new buffer size replaces the coordinate space.
        if previous.is_none_or(|p| p.width != video.width || p.height != video.height) {
            self.layout.set(None);
        }
    }

    // Some producers already include SPA's optional spa_meta_header. Observe
    // continuity when available without requesting timestamps or retaining
    // a buffer. A gap invalidates the next use of incremental damage.
    fn readable(&self, header: Option<&[u8]>) -> bool {
        let Some(bytes) = header else {
            if self.sequence.take().is_some() {
                self.discontinuous.set(true);
            }
            return true;
        };
        // spa/buffer/meta.h defines a native-endian 32-byte prefix with
        // u32 flags at offset 0 and a u64 sequence number at offset 24.
        const DISCONT: u32 = 1 << 0;
        const CORRUPTED: u32 = 1 << 1;
        const HEADER: u32 = 1 << 3;
        const GAP: u32 = 1 << 4;
        const DELTA_UNIT: u32 = 1 << 5;
        let Some(prefix) = bytes.first_chunk::<32>() else {
            return false;
        };
        let flags = u32::from_ne_bytes(*prefix.first_chunk().unwrap());
        if flags & (CORRUPTED | HEADER | GAP | DELTA_UNIT) != 0 {
            return false;
        }
        let seq = u64::from_ne_bytes(*prefix.last_chunk().unwrap());
        let previous = self.sequence.replace(Some(seq));
        if flags & DISCONT != 0 || previous.is_none_or(|old| seq != old.wrapping_add(1)) {
            self.discontinuous.set(true);
        }
        true
    }

    fn changes(&self, spec: VideoSpec, layout: Layout, metadata: Option<&[u8]>) -> Damage {
        // An identically sized crop can move to show a different source.
        // Invalidate every cached region after any geometry or format change.
        let discontinuous = self.discontinuous.replace(false);
        if self.layout.replace(Some(layout)) == Some(layout) && !discontinuous {
            spec.damage(layout.crop, metadata)
        } else {
            Damage::Full
        }
    }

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
    let preferred = offer(Depth::Eight, true)?;
    let fallback = offer(Depth::Eight, false)?;
    let packed = offer(Depth::Ten, true)?;
    let packed_fallback = offer(Depth::Ten, false)?;
    let buffers = buffers_pod()?;
    let transform = meta_pod(MetaType::VideoTransform, size_of::<u32>())?;
    let crop = meta_pod(MetaType::VideoCrop, size_of::<MetaVideoCrop>())?;
    let damage = meta_pod(
        MetaType::VideoDamage,
        DAMAGE_RECTS * size_of::<MetaVideoCrop>(),
    )?;
    let changed = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .changed
        .clone();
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
            let progress = progress.clone();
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
                progress.negotiate(previous, video);
                spec.set(Some(video));
                if stream
                    .update_params(&mut [&buffers, &transform, &crop, &damage])
                    .is_err()
                {
                    failed.set(true);
                }
            }
        })
        .process({
            let failed = failed.clone();
            let shared = shared.clone();
            let progress = progress.clone();
            move |stream, spec| {
                let Some(buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(video) = spec.get() else { return };
                if failed.get() {
                    return;
                }
                if video.sample(&buffer, &shared, &progress).is_err() {
                    failed.set(true);
                }
            }
        })
        .register()?;

    stream.connect(
        Direction::Input,
        target_id,
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::DONT_RECONNECT,
        &mut [&preferred, &fallback, &packed, &packed_fallback],
    )?;

    let events = poll_events(mainloop.loop_().fd())?;
    let first_frame = tokio::time::sleep(FRAME_TIMEOUT);
    tokio::pin!(first_frame);
    while !failed.get() {
        let refresh = shared.lock().unwrap_or_else(|e| e.into_inner()).refresh;
        tokio::select! {
            biased;
            _ = &mut first_frame, if !progress.received.get() => bail!("No PipeWire video frame"),
            step = dispatch_ready(
                &events,
                wait_for_sample(&shared),
                || mainloop.loop_().iterate(Timeout::None),
            ) => step?,
            _ = changed.notified() => (),
            _ = async {
                match refresh {
                    Refresh::Waiting(at) => tokio::time::sleep_until(at.into()).await,
                    _ => std::future::pending().await,
                }
            } => {
                if !failed.get() && shared.lock().is_ok_and(|mut s| s.hint_due(Instant::now())) {
                    // Non-driving streams can suggest one graph cycle to a
                    // lazy driver. Never restart a share or retry a refusal.
                    let _ = stream.trigger_process();
                }
            }
        }
    }
    bail!("PipeWire stream ended")
}

#[cfg(test)]
mod tests {
    use super::super::frame::PixelFormat;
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

    #[test]
    fn near_deadline_signals_keep_the_rate_and_check_for_stop() -> Result<()> {
        use crate::screencast::{Area, Rate, Simulated};
        let area = Area([0, 0, 100, 100]);
        let (user, worker) = Simulated::start_with(area, Some(Rate::Ten));
        let period = Rate::Ten.interval();
        let jitter = Duration::from_millis(1);
        worker.frame([20; 3]);
        let next = || {
            assert!(user.grid().unwrap().is_some());
            worker.samples.lock().unwrap().requested.unwrap()
        };
        let first = next();
        let start = first - period;
        for n in 1..=60 {
            let expected = start + n * period;
            let now = if n % 2 == 0 {
                expected
            } else {
                expected - jitter
            };
            let due = next();
            assert_eq!(due, expected);
            let read = dispatch_deadline(Some(due), now).unwrap_or(now);
            assert_eq!(read, expected);
            // The simulated worker samples at the exact outstanding deadline.
            worker.frame([n as u8; 3]);
        }
        let at = start + period;
        assert_eq!(dispatch_deadline(None, start), None);
        assert_eq!(dispatch_deadline(Some(at), start), None);
        assert_eq!(dispatch_deadline(Some(at), at - NEAR_DEADLINE), Some(at));
        assert_eq!(
            dispatch_deadline(Some(at), at - NEAR_DEADLINE - jitter),
            None
        );
        assert_eq!(dispatch_deadline(Some(at), at), None);
        assert_eq!(dispatch_deadline(Some(at), at + jitter), None);

        // Stop during a pending wait. Dispatch must check demand again
        // before looking at any pixels, including after a long overrun.
        let due = next();
        assert_eq!(dispatch_deadline(Some(due), due - jitter), Some(due));
        drop(user);
        let mut samples = worker.samples.lock().unwrap();
        let read = samples.read_if_due(due + period, Damage::Full, || panic!("read after stop"))?;
        assert!(!read);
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
        // Cancellation during the deadline wait must neither consume the
        // edge nor enter the graph loop.
        let waiting = dispatch_ready(&events, std::future::pending(), || {
            panic!("dispatch before sample deadline")
        });
        assert!(futures_lite::future::poll_once(waiting).await.is_none());
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let mut stop = Some(stop);
        let mut calls = 0;
        tokio::select! {
            biased;
            result = dispatch_ready(&events, std::future::ready(()), || {
                calls += 1;
                assert!(calls <= DISPATCH_BUDGET);
                drop(stop.take());
                Ok(1)
            }) => panic!("busy dispatch returned before yielding: {result:?}"),
            _ = stopped => (),
        }
        assert_eq!(calls, DISPATCH_BUDGET);
        let drained = futures_lite::future::poll_once(dispatch_ready(
            &events,
            std::future::ready(()),
            || Ok(0),
        ))
        .await;
        drained.expect("cached readiness was cleared too soon")?;
        assert!(
            futures_lite::future::poll_once(events.readable())
                .await
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn buffer_request_includes_transform_crop_and_bounded_damage() -> Result<()> {
        let buffers = buffers_pod()?;
        assert!(
            buffers
                .as_object()?
                .find_prop(Id(ParamBuffers::DataType.as_raw()))
                .is_some()
        );
        for (kind, size) in [
            (MetaType::VideoTransform, size_of::<u32>()),
            (MetaType::VideoCrop, size_of::<MetaVideoCrop>()),
            (
                MetaType::VideoDamage,
                DAMAGE_RECTS * size_of::<MetaVideoCrop>(),
            ),
        ] {
            let metadata = meta_pod(kind, size)?;
            let object = metadata.as_object()?;
            assert_eq!(
                object
                    .find_prop(Id(ParamMeta::Type.as_raw()))
                    .unwrap()
                    .value()?,
                Value::Id(Id(kind.as_raw()))
            );
            assert_eq!(
                object
                    .find_prop(Id(ParamMeta::Size.as_raw()))
                    .unwrap()
                    .value()?,
                Value::Int(size as i32)
            );
        }
        Ok(())
    }

    #[test]
    fn optional_header_rejects_unusable_pixels_and_detects_missing_deliveries() -> Result<()> {
        let progress = FrameProgress::default();
        let spec = VideoSpec {
            width: 2,
            height: 1,
            format: PixelFormat::Bgrx,
        };
        let layout = spec.layout(8, None, None)?;
        let header = |flags: u32, seq: u64| {
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&flags.to_ne_bytes());
            bytes[24..].copy_from_slice(&seq.to_ne_bytes());
            bytes
        };
        let check = |meta: Option<&[u8]>| {
            assert!(progress.readable(meta));
            progress.changes(spec, layout, Some(&[0; 16]))
        };
        assert_eq!(check(None), Damage::Full);
        assert_eq!(check(None), Damage::Still);
        assert_eq!(check(Some(&header(0, 42))), Damage::Full);
        assert_eq!(check(Some(&header(0, 43))), Damage::Still);
        assert_eq!(check(Some(&header(0, 45))), Damage::Full);
        assert_eq!(check(Some(&header(1, 46))), Damage::Full);
        assert_eq!(check(Some(&header(0, u64::MAX))), Damage::Full);
        assert_eq!(check(Some(&header(0, 0))), Damage::Still);
        assert_eq!(check(None), Damage::Full);
        assert!(!progress.readable(Some(&[0; 31])));
        for flag in [1 << 1, 1 << 3, 1 << 4, 1 << 5] {
            assert!(!progress.readable(Some(&header(flag, 0))));
        }
        Ok(())
    }

    #[test]
    fn missing_or_untrustworthy_damage_invalidates_every_area() -> Result<()> {
        let spec = VideoSpec {
            width: 9,
            height: 8,
            format: PixelFormat::Rgbx,
        };
        let crop = spec.layout(36, None, None)?.crop;
        let rect = |v: [i32; 4]| v.map(i32::to_ne_bytes).concat();
        let changed = rect([3, 1, 1, 1]);
        let empty = rect([0; 4]);
        assert_eq!(spec.damage(crop, None), Damage::Full);
        assert_eq!(spec.damage(crop, Some(&empty)), Damage::Still);
        assert_eq!(
            spec.damage(crop, Some(&[empty, changed.clone()].concat())),
            Damage::Still
        );
        for bytes in [
            Vec::new(),
            vec![0; 15],
            vec![0; 17],
            vec![0; (DAMAGE_RECTS + 1) * size_of::<MetaVideoCrop>()],
            rect([1, 0, 1, 0]),
            rect([0, 0, 0, 1]),
            rect([-1, 0, 1, 1]),
            rect([0, -1, 1, 1]),
            rect([2, 0, -1, 1]),
            rect([0, 1, 1, -1]),
            rect([8, 0, 2, 1]),
            rect([0, 7, 1, 2]),
            [changed, rect([0, 0, 0, 1])].concat(),
        ] {
            assert_eq!(spec.damage(crop, Some(&bytes)), Damage::Full);
        }
        Ok(())
    }

    #[test]
    fn damage_is_clipped_to_the_crop_before_mapping_all_eight_transforms() -> Result<()> {
        let spec = VideoSpec {
            width: 9,
            height: 8,
            format: PixelFormat::Rgbx,
        };
        let raw = |v: [i32; 4]| v.map(i32::to_ne_bytes).concat();
        let crop = raw([1, 2, 5, 4]);
        let mut data = [0; 288];
        data[36 * 4 + 4 * 2] = 1;
        for transform in 0..=7u32 {
            let layout = spec.layout(36, Some(&transform.to_ne_bytes()), Some(&crop))?;
            let frame = spec.frame(&data, 0, data.len() as u32, layout)?;
            assert_eq!(
                spec.damage(layout.crop, Some(&raw([6, 3, 1, 1]))),
                Damage::Still
            );
            let both = [raw([0, 0, 2, 3]), raw([3, 3, 1, 2])].concat();
            assert_eq!(
                spec.damage(layout.crop, Some(&both)),
                Damage::Changed(Rect {
                    x: 0,
                    y: 0,
                    w: 3,
                    h: 3
                })
            );
            let damage = spec.damage(layout.crop, Some(&raw([2, 4, 1, 1])));
            let [w, h] = frame.logical_size();
            for y in 0..h {
                for x in 0..w {
                    let region = Rect { x, y, w: 1, h: 1 };
                    assert_eq!(
                        damage.logical(&frame).affects(region),
                        frame.rgb_at(x, y) == Some([1, 0, 0])
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn lost_crop_or_rotation_never_expands_the_last_visible_region() -> Result<()> {
        let spec = VideoSpec {
            width: 1280,
            height: 720,
            format: PixelFormat::Rgbx,
        };
        let progress = FrameProgress::default();
        let zero = [0; 16];
        let full = [0i32, 0, 1280, 720].map(i32::to_ne_bytes).concat();
        let crop = [400i32, 300, 300, 200].map(i32::to_ne_bytes).concat();
        let rotated = 1u32.to_ne_bytes();
        let normal = 0u32.to_ne_bytes();
        let layout = |transform: Option<&[u8]>, crop: Option<&[u8]>| {
            spec.checked_layout(5120, transform, crop, progress.layout.get())
        };
        let accept = |next| progress.changes(spec, next, Some(&zero));
        assert_eq!(accept(layout(None, None)?), Damage::Full);
        assert_eq!(accept(layout(None, Some(&zero))?), Damage::Still);
        assert_eq!(accept(layout(Some(&rotated), Some(&crop))?), Damage::Full);
        assert!(layout(None, Some(&crop)).is_err());
        assert!(layout(Some(&rotated), None).is_err());
        assert!(layout(Some(&rotated), Some(&zero)).is_err());
        // Invalid deliveries, header gaps, stride changes and repeated
        // format notifications cannot silently reset these requirements.
        progress.discontinuous.set(true);
        assert!(progress.readable(Some(&[0; 32])));
        assert!(progress.readable(None));
        assert!(layout(None, None).is_err());
        progress.negotiate(Some(spec), spec);
        assert!(
            spec.checked_layout(5128, None, None, progress.layout.get())
                .is_err()
        );
        assert_eq!(accept(layout(Some(&rotated), Some(&crop))?), Damage::Full);
        // The producer may explicitly publish a new full, unrotated area.
        assert_eq!(accept(layout(Some(&normal), Some(&full))?), Damage::Full);
        assert_eq!(accept(layout(None, None)?), Damage::Still);
        assert_eq!(accept(layout(Some(&rotated), Some(&crop))?), Damage::Full);
        let resized = VideoSpec {
            width: 300,
            height: 200,
            ..spec
        };
        progress.negotiate(Some(spec), resized);
        let next = resized.checked_layout(1200, None, None, progress.layout.get())?;
        assert_eq!(
            next.crop,
            Rect {
                x: 0,
                y: 0,
                w: 300,
                h: 200
            }
        );
        assert_eq!(progress.changes(resized, next, Some(&zero)), Damage::Full);
        Ok(())
    }

    #[test]
    fn geometry_changes_override_an_unchanged_damage_report() -> Result<()> {
        let spec = VideoSpec {
            width: 9,
            height: 8,
            format: PixelFormat::Rgbx,
        };
        let progress = FrameProgress::default();
        let crop = [1i32, 2, 5, 4].map(i32::to_ne_bytes).concat();
        let shifted = [2i32, 2, 5, 4].map(i32::to_ne_bytes).concat();
        let rotated = 1u32.to_ne_bytes();
        for layout in [
            spec.layout(36, None, None)?,
            spec.layout(36, None, Some(&crop))?,
            spec.layout(36, None, Some(&shifted))?,
            spec.layout(36, Some(&rotated), Some(&shifted))?,
            spec.layout(40, Some(&rotated), Some(&shifted))?,
        ] {
            let on_frame = || progress.changes(spec, layout, Some(&[0; 16]));
            assert_eq!(on_frame(), Damage::Full);
            assert_eq!(on_frame(), Damage::Still);
            // Re-negotiation and missing buffers also break continuity.
            progress.discontinuous.set(true);
            assert_eq!(on_frame(), Damage::Full);
        }
        Ok(())
    }

    #[test]
    fn changing_fractional_scaled_and_rotated_sources_refreshes_the_next_eligible_grid()
    -> Result<()> {
        use crate::screencast::{Area, Rate, Simulated};
        use std::time::Duration;
        let area = Area([25, 50, 75, 100]);
        let (user, worker) = Simulated::start_with(area, Some(Rate::Ten));
        let progress = FrameProgress::default();
        let mut at = Instant::now();
        // Physical and fractional-scale stream dimensions. The portal's
        // advertised desktop coordinates are deliberately irrelevant here.
        for (index, (width, height, turn, [x, y, w, h])) in [
            (5120u32, 2160u32, 0u32, [1280u32, 1080, 2560, 1080]),
            (5120, 2160, 1, [540, 2560, 1080, 2560]),
            (3413, 1440, 1, [360, 1706, 720, 1707]),
            (3413, 1440, 0, [853, 720, 1707, 720]),
        ]
        .into_iter()
        .enumerate()
        {
            let spec = VideoSpec {
                width: width + 5,
                height: height + 7,
                format: PixelFormat::Rgbx,
            };
            let crop = [5, 7, width, height].map(u32::to_ne_bytes).concat();
            let stride = spec.width * 4 + 12;
            let layout = spec.layout(stride as i32, Some(&turn.to_ne_bytes()), Some(&crop))?;
            let len = stride * (spec.height - 1) + spec.width * 4;
            let mut data = vec![0; len as usize + 3];
            let color = [11 + index as u8, 22, 33];
            // Mark the four points of the expected top left tile directly
            // in the padded source. A stale rotation or scale misses them.
            let tw = w.div_ceil(40);
            let th = h.div_ceil(24);
            for lx in [x + tw / 4, x + 3 * tw / 4] {
                for ly in [y + th / 4, y + 3 * th / 4] {
                    let (bx, by) = if turn == 0 {
                        (lx, ly)
                    } else {
                        (ly, height - 1 - lx)
                    };
                    let offset = 3 + ((7 + by) * stride + (5 + bx) * 4) as usize;
                    data[offset..offset + 3].copy_from_slice(&color);
                }
            }
            assert!(spec.frame(&data, 3, len - 1, layout).is_err());
            let view = spec.frame(&data, 3, len, layout)?;
            let [lw, lh] = view.logical_size();
            assert_eq!(area.rect(lw, lh)?, [x, y, w, h]);
            at += Rate::Ten.interval();
            let mut damage = progress.changes(spec, layout, Some(&[0; 16]));
            assert_eq!(damage, Damage::Full);
            if index > 0 {
                let before = at - Duration::from_millis(1);
                assert!(
                    !worker
                        .samples
                        .lock()
                        .unwrap()
                        .read_if_due(before, damage, || panic!("early pixel read"))?
                );
                damage = progress.changes(spec, layout, Some(&[0; 16]));
                assert_eq!(damage, Damage::Still);
            }
            let reads = Cell::new(0);
            assert!(
                worker
                    .samples
                    .lock()
                    .unwrap()
                    .read_if_due(at, damage, || Ok(view.counted(&reads)))?
            );
            assert_eq!(reads.get(), 2 * crate::studio::ambient::TILES);
            let grid = user.grid().unwrap().unwrap();
            assert_eq!(grid.0[0], color);
            assert_eq!(grid.0.last(), Some(&[0; 3]));
        }
        Ok(())
    }

    #[test]
    fn all_rotations_use_only_the_visible_crop_inside_the_mapped_chunk() -> Result<()> {
        let spec = VideoSpec {
            width: 5,
            height: 4,
            format: PixelFormat::Rgbx,
        };
        let mut data = [255; 3 + 24 * 4];
        let start = 3 + 24 + 2 * 4;
        data[start..start + 8].copy_from_slice(&[11, 22, 33, 0, 11, 22, 33, 0]);
        let crop = [2i32, 1, 2, 1].map(i32::to_ne_bytes).concat();
        for transform in 0u32..=7 {
            let view = spec.view(
                &data,
                3,
                96,
                24,
                Some(&transform.to_ne_bytes()),
                Some(&crop),
            )?;
            let [w, h] = view.logical_size();
            assert_eq!(w * h, 2);
            let full = Rect { x: 0, y: 0, w, h };
            assert_eq!(view.mean_rect(full)?, [11, 22, 33]);
            assert!(
                view.grid(full)?
                    .0
                    .iter()
                    .all(|&pixel| pixel == [11, 22, 33])
            );
            assert_eq!(view.rgb_at(w, 0), None);
        }
        let view = |crop: &[u8]| spec.view(&data, 3, 96, 24, None, Some(crop));
        assert_eq!(view(&[0; 16])?.logical_size(), [5, 4]);
        assert!(view(&crop[..15]).is_err());
        assert!(view(&[0; 32]).is_err());
        for invalid in [
            [-1, 0, 1, 1],
            [0, -1, 1, 1],
            [4, 1, 2, 2],
            [0, 3, 1, 2],
            [0, 0, 1, 0],
            [1, 0, -1, 2],
        ] {
            assert!(view(&invalid.map(i32::to_ne_bytes).concat()).is_err());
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
        let view = spec.view(&data, 2, 8, 8, None, None)?;
        assert_eq!(view.rgb_at(0, 0), Some([1, 2, 3]));
        let flipped = spec.view(&data, 2, 8, 8, Some(&4u32.to_ne_bytes()), None)?;
        assert_eq!(flipped.rgb_at(0, 0), Some([4, 5, 6]));
        for (offset, size, stride) in [
            (2, 7, 8),
            (4, 8, 8),
            (u32::MAX, 8, 8),
            (2, u32::MAX, 8),
            (2, 8, -8),
            (2, 8, 0),
        ] {
            assert!(spec.view(&data, offset, size, stride, None, None).is_err());
        }
        assert!(spec.view(&data, 2, 8, 8, Some(&[1, 2]), None).is_err());
        assert!(
            spec.view(&data, 2, 8, 8, Some(&8u32.to_ne_bytes()), None)
                .is_err()
        );
        Ok(())
    }
}
