//! Route through the user's own PulseAudio/PipeWire server. Capture only
//! verified playback monitors, explicit inputs or our own virtual sink.
//! Never request the default input.
mod apps;
mod auth;
pub(super) mod check_mic;
mod layout;
mod routed;
use super::{
    dsp::{Sink, Tap},
    *,
};
use pulseaudio::{
    AsPlaybackSource, Client, PlaybackStream, RecordStream,
    protocol::{
        self as p,
        stream::{BufferAttr, StreamFlags},
    },
};
pub(super) use routed::streams::playback_clients;
pub use routed::streams::{AppStream, StreamKey, StreamRoutes};
use std::ffi::CString;
const RATE: u32 = 48000;
const TIMEOUT: Duration = Duration::from_secs(2);
const CHECK_AUDIO: &str = "Check the selected audio device and levels.";

// Do not expose Tokio's bare "deadline has elapsed" when the audio
// server stops responding, either during setup or while monitoring.
async fn audio_request<T, E: Into<anyhow::Error>>(
    limit: Duration,
    request: impl Future<Output = Result<T, E>>,
) -> Result<T> {
    tokio::time::timeout(limit, request)
        .await
        .map_err(|_| anyhow::Error::msg(CHECK_AUDIO))?
        .map_err(Into::into)
}

fn spec(channels: u8) -> p::SampleSpec {
    p::SampleSpec {
        format: p::SampleFormat::Float32Le,
        channels,
        sample_rate: RATE,
    }
}
fn flags() -> StreamFlags {
    StreamFlags {
        no_move: true,
        adjust_latency: true,
        ..Default::default()
    }
}
fn buffers(channels: u8, sidetone: bool) -> BufferAttr {
    let ms = RATE / 1000 * 4 * u32::from(channels);
    BufferAttr {
        max_length: ms * if sidetone { 40 } else { 120 },
        target_length: ms * if sidetone { 12 } else { 30 },
        minimum_request_length: ms * if sidetone { 3 } else { 5 },
        fragment_size: ms * if sidetone { 4 } else { 10 },
        ..Default::default()
    }
}
fn surround_map() -> p::ChannelMap {
    use p::ChannelPosition::*;
    p::ChannelMap::new([
        FrontLeft,
        FrontRight,
        FrontCenter,
        Lfe,
        RearLeft,
        RearRight,
        SideLeft,
        SideRight,
    ])
}

// The Pulse bridge can reuse the same ALSA node name on a fresh USB
// arrival. The native PipeWire object serial must still identify this
// exact input when the asynchronous lookup finishes.
fn check_microphone(mic: &voice::Input, source: &p::SourceInfo, bus: &Shared) -> Result<()> {
    ensure!(!bus.stopped(), "Canceled");
    let same = match mic.identity {
        voice::Identity::PulseIndex(index) => source.index == index,
        voice::Identity::PipeWireSerial(serial) => {
            routed::prop(&source.props, c"object.serial").and_then(|s| s.parse::<u64>().ok())
                == Some(serial)
        }
    };
    ensure!(
        same && source.name.as_bytes() == mic.name.as_bytes()
            && source.monitor_of_sink_index.is_none(),
        "The microphone changed."
    );
    Ok(())
}

async fn microphone(client: &Client, mic: &voice::Input, bus: &Shared) -> Result<p::SourceInfo> {
    let source = match mic.identity {
        voice::Identity::PulseIndex(index) => client.source_info(index).await?,
        voice::Identity::PipeWireSerial(_) => {
            client
                .source_info_by_name(CString::new(mic.name.as_str())?)
                .await?
        }
    };
    check_microphone(mic, &source, bus)?;
    Ok(source)
}

async fn capture(
    client: &Client,
    input: &Source,
    bus: &Shared,
    taps: Vec<Tap>,
) -> Result<RecordStream> {
    let source = match input {
        Source::SelectedInput(name) => {
            let s = client
                .source_info_by_name(CString::new(name.as_str())?)
                .await?;
            ensure!(
                s.monitor_of_sink_index.is_none() && s.name.as_bytes() == name.as_bytes(),
                "The selected audio input changed."
            );
            s
        }
        Source::Microphone(mic) => microphone(client, mic, bus).await?,
        Source::Monitor(id) => {
            let output = client.sink_info_by_name(CString::new(id.as_str())?).await?;
            let index = output
                .monitor_source_index
                .context("No monitor on this output")?;
            let source = client.source_info(index).await?;
            ensure!(
                source.monitor_of_sink_index == Some(output.index)
                    && source.monitor_of_sink_name.as_ref() == Some(&output.name)
                    && output.monitor_source_name.as_ref() == Some(&source.name)
                    && output.name.as_bytes() == id.as_bytes(),
                "The playback monitor changed."
            );
            source
        }
    };
    let index = source.index;
    let layout = layout::Layout::select(input, bus, &source.channel_map)?;
    let n = layout.map.num_channels();
    ensure!(
        !layout.discrete() || n == source.sample_spec.channels,
        "Monitor format changed"
    );
    record(client, index, layout, bus, taps, p::Props::new()).await
}

async fn record(
    client: &Client,
    index: u32,
    layout: layout::Layout,
    bus: &Shared,
    taps: Vec<Tap>,
    props: p::Props,
) -> Result<RecordStream> {
    let n = layout.map.num_channels();
    let params = p::RecordStreamParams {
        sample_spec: spec(n),
        channel_map: layout.map,
        source_index: Some(index),
        flags: StreamFlags {
            no_remix_channels: layout.discrete(),
            ..flags()
        },
        buffer_attr: buffers(n, bus.sidetone.is_some()),
        props,
        ..Default::default()
    };
    let shared = bus.clone();
    let s = client
        .create_record_stream(params, move |data: &[u8]| {
            if shared.stopped() || !shared.opened.load(Ordering::Acquire) {
                return;
            }
            if !layout.feed(data, &taps) {
                shared.fail();
            }
        })
        .await?;
    ensure!(
        s.sink() == index
            && s.sample_spec() == &spec(n)
            && (!layout.discrete() || s.channel_map() == &layout.map),
        "Monitor format changed"
    );
    Ok(s)
}
#[derive(Default)]
struct PlaybackState {
    primed: std::sync::atomic::AtomicUsize,
    rendered: AtomicBool,
    system: Option<Shared>,
}
type Ready = Arc<PlaybackState>;
impl PlaybackState {
    fn for_system(bus: &Shared) -> Ready {
        Arc::new(Self {
            system: Some(bus.clone()),
            ..Self::default()
        })
    }
}
async fn output(
    client: &Client,
    id: &str,
    ready: Ready,
    sink: impl Render,
) -> Result<PlaybackStream> {
    let device = client.sink_info_by_name(CString::new(id)?).await?;
    ensure!(
        device.name.as_bytes() == id.as_bytes(),
        "The output was replaced"
    );
    playback(client, device.index, ready, sink, p::Props::new()).await
}
async fn playback(
    client: &Client,
    index: u32,
    ready: Ready,
    sink: impl Render,
    props: p::Props,
) -> Result<PlaybackStream> {
    let params = p::PlaybackStreamParams {
        sample_spec: spec(2),
        channel_map: p::ChannelMap::stereo(),
        sink_index: Some(index),
        // PulseAudio groups streams with equal IDs onto a single sink.
        // The speaker pair is clocked by two independent devices.
        sync_id: index,
        flags: flags(),
        buffer_attr: buffers(
            2,
            ready
                .system
                .as_ref()
                .is_some_and(|bus| bus.sidetone.is_some()),
        ),
        props,
        ..Default::default()
    };
    let cb = playback_callback(ready, sink);
    let stream = client
        .create_playback_stream(params, cb.as_playback_source())
        .await?;
    ensure!(
        stream.sink() == index && stream.sample_spec() == &spec(2),
        "Speakers changed"
    );
    Ok(stream)
}
fn playback_callback(ready: Ready, mut sink: impl Render) -> impl FnMut(&mut [u8]) -> usize {
    // The server can accept an initial fill before it clocks samples.
    // Publish readiness only after writing the final silent buffer.
    let mut remaining = RATE as usize / 20;
    move |bytes| {
        let len = bytes.len() / 8 * 8;
        sink.render(len / 4, 2, |i, v| {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes())
        });
        // Stop or route loss can race a whole render block. Recheck before
        // returning these float samples to the pinned playback stream.
        if let Some(bus) = &ready.system
            && (bus.stopped() || !bus.opened.load(Ordering::Acquire))
        {
            bytes[..len].fill(0);
        }
        if remaining > 0 {
            remaining = remaining.saturating_sub(len / 8);
            if remaining == 0 {
                ready.primed.fetch_add(1, Ordering::Release);
            }
        } else if len > 0 {
            // A server can answer timing queries while the speaker is
            // suspended. Only count complete frames after the initial fill.
            ready.rendered.store(true, Ordering::Release);
        }
        len
    }
}
struct Streams {
    ready: Ready,
    outputs: Vec<PlaybackStream>,
    inputs: Vec<RecordStream>,
}
impl Streams {
    async fn open(client: &Client, devices: Endpoints, bus: &Shared, mode: Mode) -> Result<Self> {
        if bus.meters.is_some() {
            ensure!(
                mode == Mode::Test && devices.front.is_none() && devices.source.is_none(),
                CHECK_AUDIO
            );
            return routed::existing::preview(client, &devices.rear, bus).await;
        }
        let taps = |enabled| {
            if devices.source.is_some() && enabled {
                Some(Tap::new(RATE))
            } else {
                None
            }
        };
        let ready = if mode == Mode::Sidetone {
            PlaybackState::for_system(bus)
        } else {
            Ready::default()
        };
        let front = taps(devices.front.is_some());
        let rear = taps(true);
        let a = if let Some(id) = devices.front {
            Some(
                output(
                    client,
                    &id,
                    ready.clone(),
                    Sink::new(bus.clone(), mode, RATE, false, front.clone()),
                )
                .await?,
            )
        } else {
            None
        };
        let b = output(
            client,
            &devices.rear,
            ready.clone(),
            Sink::new(bus.clone(), mode, RATE, true, rear.clone()),
        )
        .await?;
        let input = if let Some(id) = devices.source {
            if let Some(tap) = rear.as_ref() {
                tap.offer(&id, bus);
            }
            Some(
                capture(
                    client,
                    &id,
                    bus,
                    [front, rear].into_iter().flatten().collect(),
                )
                .await?,
            )
        } else {
            None
        };
        Ok(Self {
            outputs: a.into_iter().chain([b]).collect(),
            inputs: input.into_iter().collect(),
            ready,
        })
    }
    async fn broadcast(
        client: &Client,
        wires: broadcast::Wiring,
        live: &broadcast::Live,
    ) -> Result<Self> {
        let ready = Ready::default();
        let mut inputs = vec![];
        let mut outputs = vec![];
        let mut sources = vec![Vec::new(); wires.outputs.len()];
        for (index, id) in &wires.inputs {
            let mut taps = vec![];
            for (dest, queue) in wires.outputs.iter().zip(&mut sources) {
                if dest.is_some() {
                    let tap = Tap::new(RATE);
                    taps.push(tap.clone());
                    queue.push((*index, tap));
                }
            }
            if let Some(first) = taps.first() {
                first.offer(id, &live.bus);
            }
            inputs.push(capture(client, id, &live.bus, taps).await?);
        }
        for (bus, (id, taps)) in wires.outputs.iter().zip(sources).enumerate() {
            if let Some(id) = id {
                outputs.push(
                    output(
                        client,
                        id,
                        ready.clone(),
                        broadcast::Mixdown::new(bus, live.clone(), taps, RATE),
                    )
                    .await?,
                );
            }
        }
        Ok(Self {
            outputs,
            inputs,
            ready,
        })
    }
    async fn check(&self) -> Result<()> {
        for s in &self.outputs {
            s.timing_info().await?;
        }
        for s in &self.inputs {
            s.timing_info().await?;
        }
        Ok(())
    }
}
pub(in crate::catalog) fn connect() -> Result<Client> {
    let path = backend::socket()?;
    let (socket, _) =
        unsynapsed_base::local::socket(std::path::Path::new(&path)).context(CHECK_AUDIO)?;
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(TIMEOUT))?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    Ok(Client::new_unix(
        c"UnSynapsed",
        socket,
        Some(auth::cookie()),
    )?)
}
pub(super) fn spectrum(id: String, bus: &Shared, worker: &mut spectrum::Worker) -> Result<()> {
    let client = connect()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let tap = Tap::new(RATE);
    let stream = runtime.block_on(audio_request(
        TIMEOUT,
        capture(&client, &Source::Monitor(id), bus, vec![tap.clone()]),
    ))?;
    worker.follow(&tap, || {
        runtime.block_on(audio_request(TIMEOUT, stream.timing_info()))?;
        Ok(())
    })
}
pub(super) fn play(devices: Endpoints, bus: Shared, mode: Mode) -> Result<()> {
    let client = connect()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?
        .block_on(async {
            let streams =
                audio_request(TIMEOUT, Streams::open(&client, devices, &bus, mode)).await?;
            run(&client, streams, bus, mode).await
        })
}

pub(super) fn system(
    output: String,
    bus: Shared,
    take_default: Option<outputs::Key>,
) -> Result<()> {
    routed::start(output, bus, take_default)
}

pub(super) struct Devices {
    pub(super) endpoints: outputs::Endpoints,
    pub(super) sources: Vec<(Key, u16)>,
    pub(super) redirect_targets: Vec<Key>,
    pub(super) pipewire: bool,
}

pub(super) fn devices() -> Result<Devices> {
    routed::existing::devices()
}

fn tool_available(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub(super) fn temporary_output(pipewire: bool) -> system::TemporaryOutput {
    use system::TemporaryOutput;
    if !pipewire {
        TemporaryOutput::Unsupported
    } else if backend::local_socket("pipewire-0").is_err() {
        TemporaryOutput::MissingSocket
    } else if !tool_available(apps::TOOL) {
        TemporaryOutput::MissingTool
    } else {
        TemporaryOutput::Available
    }
}

pub(super) fn existing(
    source: String,
    output: String,
    bus: Shared,
    take_default: Option<outputs::Key>,
) -> Result<()> {
    routed::existing::start(source, output, bus, take_default)
}

pub(super) fn broadcast(wires: broadcast::Wiring, live: broadcast::Live) -> Result<()> {
    let client = connect()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?
        .block_on(async {
            let streams = audio_request(
                Duration::from_secs(6),
                Streams::broadcast(&client, wires, &live),
            )
            .await?;
            run(&client, streams, live.bus, Mode::Live).await
        })
}

fn wait_ready(ready: &Ready, count: usize, bus: &Shared) -> Result<()> {
    let priming = Instant::now();
    while !bus.stopped() && ready.primed.load(Ordering::Acquire) < count {
        ensure!(
            priming.elapsed() < Duration::from_secs(5),
            "The selected audio outputs did not start."
        );
        thread::park_timeout(Duration::from_millis(5));
    }
    Ok(())
}

pub(super) fn blade_ports() -> Result<Vec<(Key, blade::Port)>> {
    let client = connect()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?
        .block_on(scan_ports(&client))
}

async fn scan_ports(client: &Client) -> Result<Vec<(Key, blade::Port)>> {
    let sinks = audio_request(TIMEOUT, client.list_sinks()).await?;
    Ok(routed::blade_ports(&sinks))
}

async fn run(client: &Client, streams: Streams, bus: Shared, mode: Mode) -> Result<()> {
    wait_ready(&streams.ready, streams.outputs.len(), &bus)?;
    if mode == Mode::Test && bus.meters.is_some() {
        let mut checked = Instant::now();
        let mut preview = Preview::begin(&bus, checked)?;
        while preview.running(Instant::now())? {
            if checked.elapsed() >= Duration::from_secs(1) {
                audio_request(TIMEOUT, streams.check()).await?;
                checked = Instant::now();
            }
            thread::park_timeout(Duration::from_millis(20));
        }
        if !bus.preview_stopped()? {
            audio_request(TIMEOUT, streams.check()).await?;
        }
        return bus.preview_stopped().map(|_| ());
    }
    if bus.stopped() {
        return Ok(());
    }
    if let Some(guard) = bus.blade {
        guard.check(&scan_ports(client).await?)?;
    }
    bus.opened.store(true, Ordering::Release);
    let start = Instant::now();
    let mut checked = start;
    let mut port_check = start;
    while !bus.stopped() && bus.duration(mode).is_none_or(|end| start.elapsed() < end) {
        if let Some(guard) = bus.blade
            && port_check.elapsed() >= Duration::from_millis(250)
        {
            guard.check(&scan_ports(client).await?)?;
            port_check = Instant::now();
        }
        if checked.elapsed() >= Duration::from_secs(1) {
            audio_request(TIMEOUT, streams.check()).await?;
            checked = Instant::now();
        }
        thread::park_timeout(Duration::from_millis(20));
    }
    ensure!(
        !bus.failed.load(Ordering::Acquire),
        "Audio server returned an invalid block."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_lookup_preserves_pipewire_identity_and_obeys_a_pending_stop() -> Result<()> {
        let bus = Shared::new(Mix::default());
        let input = voice::input("pipewire:usb:2:3:7254893010:alsa_input.device:mono")?;
        let pulse = voice::input("usb:2:15:alsa_input.device:mono")?;
        let mut live = p::SourceInfo {
            index: 15,
            name: c"alsa_input.device".into(),
            ..Default::default()
        };
        check_microphone(&pulse, &live, &bus)?;
        assert!(check_microphone(&input, &live, &bus).is_err());
        live.props.set_bytes(c"object.serial", b"7254893011\0");
        assert!(check_microphone(&input, &live, &bus).is_err());
        live.props.set_bytes(c"object.serial", b"7254893010\0");
        check_microphone(&input, &live, &bus)?;
        live.index += 1;
        assert!(check_microphone(&pulse, &live, &bus).is_err());
        live.monitor_of_sink_index = Some(9);
        assert!(check_microphone(&input, &live, &bus).is_err());
        live.monitor_of_sink_index = None;
        bus.stop();
        assert!(check_microphone(&input, &live, &bus).is_err());
        Ok(())
    }

    #[test]
    fn sidetone_keeps_short_requests_without_changing_other_buffers() {
        assert!(flags().no_move);
        for n in [1, 2] {
            let ms = RATE / 1000 * 4 * u32::from(n);
            let active = buffers(n, true);
            assert_eq!(active.target_length, 12 * ms);
            assert_eq!(active.fragment_size, 4 * ms);
            assert_eq!(buffers(n, false).target_length, 30 * ms);
        }
    }

    #[test]
    fn a_system_output_stopped_during_render_hands_back_only_silence() {
        struct Probe {
            bus: Shared,
            halt: fn(&Shared),
        }
        impl Render for Probe {
            fn render(&mut self, samples: usize, _: usize, mut set: impl FnMut(usize, f32)) {
                for i in 0..samples {
                    set(i, 0.5);
                }
                (self.halt)(&self.bus);
            }
        }
        for (halt, expected) in [
            (Shared::stop as fn(&Shared), 0_f32),
            (Shared::fail, 0.),
            (|bus| bus.opened.store(false, Ordering::Release), 0.),
            (|_| {}, 0.5),
        ] {
            let bus = Shared::new(Mix::default());
            bus.opened.store(true, Ordering::Release);
            let mut callback =
                playback_callback(PlaybackState::for_system(&bus), Probe { bus, halt });
            let mut data = [0xff; 17];
            assert_eq!(callback(&mut data), 16);
            for sample in data[..16].chunks_exact(4) {
                assert_eq!(sample, expected.to_le_bytes());
            }
            assert_eq!(data[16], 0xff);
        }
    }

    #[test]
    fn output_only_reports_ready_once_the_whole_silent_fill_has_rendered() {
        const FRAMES: usize = RATE as usize / 20;
        struct Probe {
            ready: Ready,
            frames: usize,
        }
        impl Render for Probe {
            fn render(&mut self, samples: usize, n: usize, mut set: impl FnMut(usize, f32)) {
                assert_eq!(
                    self.ready.primed.load(Ordering::Acquire),
                    usize::from(self.frames >= FRAMES)
                );
                self.frames += samples / n;
                for i in 0..samples {
                    set(i, 0.);
                }
            }
        }
        for sizes in [[7, FRAMES * 8 - 1, 8, 8], [FRAMES * 16, 8, 0, 8]] {
            let ready = Ready::default();
            let mut callback = playback_callback(
                ready.clone(),
                Probe {
                    ready: ready.clone(),
                    frames: 0,
                },
            );
            let mut written = 0;
            for size in sizes {
                let mut data = vec![0xff; size];
                let len = callback(&mut data);
                assert_eq!(len, size / 8 * 8);
                assert!(data[..len].iter().all(|&v| v == 0));
                assert!(data[len..].iter().all(|&v| v == 0xff));
                written += len;
                assert_eq!(
                    ready.primed.load(Ordering::Acquire),
                    usize::from(written >= FRAMES * 8)
                );
            }
        }
    }
}
