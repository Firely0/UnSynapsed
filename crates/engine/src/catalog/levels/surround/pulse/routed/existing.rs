//! Listen to the monitor of an explicitly selected existing sink. A Pulse
//! module outlives its client, so never create or remove one for a session.
//! Default and per-app routing use the same consent and ownership guards as
//! the temporary PipeWire sink.
use super::*;
use std::collections::HashSet;

#[cfg(test)]
pub(super) mod tests;

const ROUTE: &str = "Choose a different playback source and a physical stereo output.";
const MONITOR: &str = "The playback monitor changed.";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Endpoint {
    name: CString,
    index: u32,
    driver: CString,
    owner: Option<u32>,
    card: Option<u32>,
    hardware: Option<Hardware>,
    serial: Option<u64>,
    monitor: u32,
    monitor_name: CString,
    map: p::ChannelMap,
}

fn native_device(s: &p::SinkInfo) -> Option<Hardware> {
    if s.owner_module_index.is_none()
        || !s.flags.contains(p::SinkFlags::HARDWARE)
        || prop(&s.props, c"device.class") != Some("sound")
        || matches!(
            prop(&s.props, c"device.string"),
            Some("null" | "pulse" | "pipewire")
        )
    {
        return None;
    }
    let driver = s.driver.as_deref()?.to_str().ok()?;
    let api = prop(&s.props, c"device.api")?;
    let id = hardware(s)?;
    match (driver, api, id) {
        ("module-alsa-card.c" | "module-alsa-sink.c", "alsa", Hardware::Alsa(_)) => Some(id),
        ("module-bluez5-device.c", "bluez", Hardware::Bluez(_))
            if prop(&s.props, c"device.bus") == Some("bluetooth") =>
        {
            Some(id)
        }
        _ => None,
    }
}

fn sink_name(s: &p::SinkInfo) -> Option<&str> {
    let name = s.name.to_str().ok()?;
    (!name.is_empty()
        && !name.starts_with(['-', '@'])
        && !name.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then_some(name)
}

impl Endpoint {
    pub(super) fn read(s: &p::SinkInfo) -> Option<Self> {
        let name = sink_name(s)?;
        let monitor_name = s.monitor_source_name.as_ref()?;
        if name.starts_with("unsynapsed.")
            || name.ends_with(".monitor")
            || monitor_name.to_str().ok()?.strip_suffix(".monitor") != Some(name)
            || s.flags.contains(p::SinkFlags::NETWORK)
            || s.index == u32::MAX
            || s.sample_spec.channels != s.channel_map.num_channels()
            || !layout::Layout::supported(&s.channel_map)
        {
            return None;
        }
        let props = &s.props;
        let driver = s.driver.as_ref()?;
        let (serial, hardware) = if driver.as_c_str() == c"PipeWire" {
            let serial = prop(props, c"object.serial")?.parse().ok()?;
            if physical(s) {
                (Some(serial), Some(hardware(s)?))
            } else {
                // Existing null sinks can receive a player's output without
                // also sounding through speakers. Exclude adapters that
                // forward or link audio elsewhere.
                if prop(props, c"factory.name") != Some("support.null-audio-sink")
                    || prop(props, c"media.class") != Some("Audio/Sink")
                    || [c"device.api", c"target.object", c"node.link-group"]
                        .iter()
                        .any(|key| props.get_bytes(key).is_some())
                {
                    return None;
                }
                (Some(serial), None)
            }
        } else if driver.as_c_str() == c"module-null-sink.c"
            && s.owner_module_index.is_some()
            && !s.flags.contains(p::SinkFlags::HARDWARE)
            && prop(props, c"device.class") == Some("abstract")
        {
            (None, None)
        } else {
            (None, Some(native_device(s)?))
        };
        Some(Self {
            name: s.name.clone(),
            index: s.index,
            driver: driver.clone(),
            owner: s.owner_module_index,
            card: s.card_index,
            hardware,
            serial,
            monitor: s.monitor_source_index.filter(|&i| i != u32::MAX)?,
            monitor_name: monitor_name.clone(),
            map: s.channel_map,
        })
    }

    pub(super) fn is_hardware(&self) -> bool {
        self.hardware.is_some()
    }

    fn independent(&self, output: &Self) -> bool {
        output.hardware.is_some()
            && self.serial.is_some() == output.serial.is_some()
            && self.name != output.name
            && self.index != output.index
            && self.monitor != output.monitor
            && self.monitor_name != output.monitor_name
            && self.hardware != output.hardware
            && (self.card.is_none() || self.card != output.card)
            && (self.serial.is_none() || self.serial != output.serial)
            && (self.owner.is_none() || self.owner != output.owner)
    }

    // Sinks and sources use separate index spaces. Pulse gives a monitor
    // the owning module and card of its sink. PipeWire describes the same
    // node twice, including its serial. Check both directions every time.
    fn owns(&self, s: &p::SourceInfo) -> bool {
        s.index == self.monitor
            && s.name == self.monitor_name
            && s.monitor_of_sink_index == Some(self.index)
            && s.monitor_of_sink_name.as_ref() == Some(&self.name)
            && s.driver.as_ref() == Some(&self.driver)
            && s.owner_module_index == self.owner
            && s.card_index == self.card
            && !s.flags.contains(p::SourceFlags::NETWORK)
            && prop(&s.props, c"device.class") == Some("monitor")
            && self.serial.is_none_or(|id| {
                prop(&s.props, c"object.serial").and_then(|v| v.parse().ok()) == Some(id)
            })
            // Hardware may renegotiate the rate on wake. Both client
            // streams still negotiate and verify 48 kHz float samples.
            && s.channel_map == self.map
            && s.sample_spec.channels == self.map.num_channels()
    }
}

fn unique(rows: &[p::SinkInfo]) -> Result<()> {
    ensure!(rows.len() <= 1024, ROUTE);
    let mut indices = HashSet::new();
    let mut names = HashSet::new();
    ensure!(
        rows.iter()
            .all(|s| indices.insert(s.index) && names.insert(&s.name)),
        ROUTE
    );
    Ok(())
}

// The temporary PipeWire route only needs a pinned playback device. Do
// not require a matching monitor or a supported capture map for it. On
// native PulseAudio, use the same hardware checks as the existing route.
#[derive(PartialEq, Eq)]
enum Destination {
    PipeWire(Id),
    Pulse(Endpoint),
}
impl Destination {
    fn read(s: &p::SinkInfo) -> Option<Self> {
        if s.index == u32::MAX {
            return None;
        }
        if physical(s) {
            return Some(Self::PipeWire(Id::read(s)?));
        }
        let endpoint = Endpoint::read(s)?;
        endpoint.hardware.map(|_| Self::Pulse(endpoint))
    }

    fn resolve(rows: &[p::SinkInfo], name: &str) -> Result<(u32, Self)> {
        unique(rows)?;
        let sink = rows
            .iter()
            .find(|s| s.name.as_bytes() == name.as_bytes())
            .context(DEVICE)?;
        Ok((sink.index, Self::read(sink).context(DEVICE)?))
    }
}

// Resolve the labels, default and capabilities together. That keeps the
// same Pulse sink names at Refresh, Start and Test, even without pactl.
fn capabilities(graph: &Graph, product: impl Fn(u32) -> Option<u16>) -> Result<Devices> {
    unique(&graph.sinks)?;
    let active = graph
        .default
        .as_deref()
        .and_then(|s| s.to_str().ok())
        .context(CHANGED)?;
    let mut devices = Vec::new();
    let mut sources = Vec::new();
    let mut redirect_targets = Vec::new();
    for sink in &graph.sinks {
        let Some(name) = sink_name(sink) else {
            continue;
        };
        let label = sink
            .description
            .as_deref()
            .and_then(|s| s.to_str().ok())
            .unwrap_or(name);
        let pid = match hardware(sink) {
            Some(Hardware::Alsa(card)) => product(card),
            _ => None,
        };
        devices.push((name.to_owned(), label.to_owned(), pid));
        let key = outputs::key(name);
        if let Some(endpoint) = Endpoint::read(sink) {
            sources.push((key, u16::from(endpoint.map.num_channels())));
        }
        if Destination::read(sink).is_some() {
            redirect_targets.push(key);
        }
    }
    Ok(Devices {
        endpoints: (active.to_owned(), devices),
        sources,
        redirect_targets,
        pipewire: graph.sinks.iter().any(physical),
    })
}

pub(in super::super) fn devices() -> Result<Devices> {
    // Refresh only lists playback sinks. Resolve the one selected monitor
    // at Start rather than enumerating recording devices.
    let server = Server::connect().context("No local pipewire-pulse or PulseAudio service")?;
    let graph = server.graph().context(ROUTE)?;
    capabilities(&graph, |card| backend::adapter(card).map(|(pid, _)| pid))
}

// A preview can start long after the device picker was populated. Pin the
// current hardware by index and recheck it while the stream is still silent.
pub(in super::super) async fn preview(
    client: &Client,
    name: &str,
    bus: &Shared,
) -> Result<Streams> {
    let (index, target) = Destination::resolve(&client.list_sinks().await?, name)?;
    let ready = PlaybackState::for_system(bus);
    let group = CString::new(group_name()?)?;
    let speaker = playback(
        client,
        index,
        ready.clone(),
        Sink::new(bus.clone(), Mode::Test, RATE, true, None),
        playback_props(&group),
    )
    .await?;
    ensure!(
        speaker.channel_map() == &p::ChannelMap::stereo()
            && Destination::read(&client.sink_info(index).await?).as_ref() == Some(&target),
        DEVICE
    );
    Ok(Streams {
        ready,
        outputs: vec![speaker],
        inputs: vec![],
    })
}

struct RouteCheck<'a> {
    source: &'a Endpoint,
    output: &'a Endpoint,
}
impl RouteCheck<'_> {
    async fn check(&self, client: &Client) -> Result<()> {
        let source = client.sink_info(self.source.index).await?;
        let output = client.sink_info(self.output.index).await?;
        ensure!(
            Endpoint::read(&source).as_ref() == Some(self.source)
                && Endpoint::read(&output).as_ref() == Some(self.output),
            ROUTE
        );
        let monitor = client.source_info(self.source.monitor).await?;
        ensure!(self.source.owns(&monitor), MONITOR);
        Ok(())
    }
}

pub(in super::super) fn start(
    source: String,
    output: String,
    bus: Shared,
    take_default: Option<outputs::Key>,
) -> Result<()> {
    ensure!(
        bus.mix
            .lock()
            .is_ok_and(|m| m.valid() && m.headphones.is_some() && m.mic.is_none()),
        CHECK_AUDIO
    );
    if bus.stopped() {
        return Ok(());
    }
    let server = Server::connect().context(ROUTE)?;
    let client = &server.client;
    let graph = server.graph().context(ROUTE)?;
    unique(&graph.sinks)?;
    let previous = graph.previous(take_default)?;
    let find = |name: &str| graph.get(&CString::new(name).ok()?).and_then(Id::read);
    let sink = find(&source).context(ROUTE)?;
    let headphones = find(&output).context(ROUTE)?;
    let (Stamp::Monitor(input), Stamp::Monitor(output)) = (&sink.stamp, &headphones.stamp) else {
        anyhow::bail!(ROUTE);
    };
    ensure!(input.independent(output), ROUTE);
    let info = server
        .request(client.source_info(input.monitor))
        .context(MONITOR)?;
    ensure!(input.owns(&info), MONITOR);
    let route = RouteCheck {
        source: input,
        output,
    };
    let source = Source::Monitor(source);
    let layout = layout::Layout::select(&source, &bus, &input.map)?;
    ensure!(layout.map == input.map, MONITOR);

    let ready = PlaybackState::for_system(&bus);
    let tap = Tap::new(RATE);
    tap.offer(&source, &bus);
    let group = CString::new(group_name()?)?;
    let speaker = server
        .request(playback(
            client,
            output.index,
            ready.clone(),
            Sink::new(bus.clone(), Mode::Live, RATE, true, Some(tap.clone())),
            playback_props(&group),
        ))
        .context(ROUTE)?;
    ensure!(speaker.channel_map() == &p::ChannelMap::stereo(), ROUTE);
    wait_ready(&ready, 1, &bus)?;
    if bus.stopped() {
        return Ok(());
    }
    server.request(route.check(client)).context(MONITOR)?;
    let monitor = server
        .request(record(
            client,
            input.monitor,
            layout,
            &bus,
            vec![tap],
            playback_props(&group),
        ))
        .context(MONITOR)?;
    ensure!(monitor.channel_map() == &input.map, MONITOR);
    if input.driver.as_c_str() == c"module-null-sink.c" {
        // PulseAudio's default null-sink block is two seconds. Its first
        // rewind can discard the beginning of a movie that starts before
        // the monitor clocks. Wait for the first block before opening.
        let priming = Instant::now();
        while !bus.stopped() {
            let started = server.runtime.block_on(async {
                tokio::time::timeout(Duration::from_millis(20), monitor.started()).await
            });
            if let Ok(result) = started {
                result.context(MONITOR)?;
                break;
            }
            ensure!(priming.elapsed() < Duration::from_secs(4), MONITOR);
        }
    }
    if bus.stopped() {
        return Ok(());
    }
    server.request(route.check(client)).context(MONITOR)?;
    if !OutputWatch::confirm(&ready, &bus)? {
        return Ok(());
    }
    if let Some(meters) = &bus.meters {
        meters.set_map(layout::Layout::present(&input.map).context(MONITOR)?);
    }
    let mut guard = DefaultGuard::new(&server, &sink);
    let result = guard.take(previous, &headphones, &bus).and_then(|()| {
        let mut play = || {
            let mut checked = Instant::now();
            let mut watch = OutputWatch::new(&ready, checked);
            bus.opened.store(true, Ordering::Release);
            while !bus.stopped() {
                if checked.elapsed() >= Duration::from_secs(1) {
                    watch.check(Instant::now())?;
                    server
                        .request(async {
                            speaker.timing_info().await?;
                            monitor.timing_info().await?;
                            route.check(client).await
                        })
                        .context(MONITOR)?;
                    if guard.previous.is_some() {
                        guard.check(&headphones)?;
                    }
                    checked = Instant::now();
                }
                thread::park_timeout(Duration::from_millis(20));
            }
            ensure!(!bus.failed.load(Ordering::Acquire), MONITOR);
            Ok(())
        };
        if input.serial.is_some() {
            streams::while_playing(&server, &sink, &bus, play)
        } else {
            play()
        }
    });
    bus.opened.store(false, Ordering::Release);
    drop(monitor);
    drop(speaker);
    guard.restore()?;
    result
}
