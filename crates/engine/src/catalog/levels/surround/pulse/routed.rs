//! A private PipeWire sink or the selected playback monitor feeds a pinned
//! stereo stream. Keep the source alive until optional routes are restored.
use super::{
    apps::{Device, Node, Pcm},
    *,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::ffi::CStr;
use tokio::runtime::Runtime;
pub(super) mod existing;
pub(super) mod streams;

const DEVICE: &str = "Choose a physical stereo playback device.";
const FORMAT: &str = "PipeWire did not expose the expected 7.1 output.";
const CHANGED: &str = "The default audio device changed. Refresh the device list.";
const STOPPED: &str = "Playback stopped. Check the selected audio devices.";
const RESTORE: super::super::system::RestoreError = super::super::system::RestoreError::OUTPUT;

// Each system route has exactly one playback stream. Its callback keeps
// supplying silence even when no app is playing or the monitor is idle.
struct OutputWatch<'a> {
    rendered: &'a AtomicBool,
    last: Instant,
}

impl<'a> OutputWatch<'a> {
    fn new(ready: &'a PlaybackState, now: Instant) -> Self {
        ready.rendered.store(false, Ordering::Release);
        Self {
            rendered: &ready.rendered,
            last: now,
        }
    }

    fn check(&mut self, now: Instant) -> Result<bool> {
        let advanced = self.rendered.swap(false, Ordering::AcqRel);
        if advanced {
            self.last = now;
        }
        ensure!(now.duration_since(self.last) < TIMEOUT, STOPPED);
        Ok(advanced)
    }

    // Starting a node or priming a null monitor can take seconds. Require a
    // fresh callback before allowing a default change, even after a good fill.
    fn confirm(ready: &'a PlaybackState, bus: &Shared) -> Result<bool> {
        let mut watch = Self::new(ready, Instant::now());
        while !bus.stopped() {
            if watch.check(Instant::now())? {
                return Ok(true);
            }
            thread::park_timeout(Duration::from_millis(5));
        }
        ensure!(!bus.failed.load(Ordering::Acquire), STOPPED);
        Ok(false)
    }
}

fn prop<'a>(props: &'a p::Props, key: &CStr) -> Option<&'a str> {
    CStr::from_bytes_with_nul(props.get_bytes(key)?)
        .ok()?
        .to_str()
        .ok()
}

// PipeWire's Pulse server marks *every* non-virtual sink as HARDWARE.
// Require the backing card or BlueZ endpoint too. These values remain
// private to this live session and are never logged or saved.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hardware {
    Alsa(u32),
    Bluez([u8; 6]),
}

fn hardware(s: &p::SinkInfo) -> Option<Hardware> {
    let name = s.name.as_bytes();
    let props = &s.props;
    let api = match props.get_bytes(c"device.api") {
        None => None,
        Some(_) => Some(prop(props, c"device.api")?),
    };
    if name.starts_with(b"alsa_output.")
        && matches!(api, None | Some("alsa" | "alsa:pcm" | "alsa:acp"))
        && matches!(
            props.get_bytes(c"api.alsa.pcm.stream"),
            None | Some(b"playback\0")
        )
        && props.get_bytes(c"api.bluez5.address").is_none()
        && !matches!(
            prop(props, c"api.alsa.path"),
            Some("null" | "pulse" | "pipewire")
        )
        && !matches!(
            prop(props, c"alsa.driver_name"),
            Some("snd_aloop" | "snd_dummy" | "snd-aloop" | "snd-dummy")
        )
    {
        // Direct PCM, ACP and UCM nodes may expose different subsets.
        // The Pulse card index is a separate server-side namespace.
        let mut cards = [c"api.alsa.pcm.card", c"api.alsa.card", c"alsa.card"]
            .into_iter()
            .filter(|key| props.get_bytes(key).is_some())
            .map(|key| prop(props, key)?.parse::<u32>().ok());
        let card = cards.next()??;
        return (card != u32::MAX && cards.all(|n| n == Some(card)))
            .then_some(Hardware::Alsa(card));
    }
    if (name.starts_with(b"bluez_output.") || name.starts_with(b"bluez_sink."))
        && matches!(api, None | Some("bluez5" | "bluez"))
    {
        let key = if s.driver.as_deref() == Some(c"module-bluez5-device.c") {
            c"device.string"
        } else {
            c"api.bluez5.address"
        };
        let mut octets = prop(props, key)?.split(':');
        let mut address = [0; 6];
        for value in &mut address {
            let part = octets.next()?;
            if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            *value = u8::from_str_radix(part, 16).ok()?;
        }
        return (octets.next().is_none() && address != [0; 6] && address != [255; 6])
            .then_some(Hardware::Bluez(address));
    }
    None
}

fn blade_port(s: &p::SinkInfo, pci: impl FnOnce(u32) -> bool) -> Option<blade::Port> {
    use p::port_info::{PortAvailable, PortType};
    let Hardware::Alsa(card) = hardware(s)? else {
        return None;
    };
    if !s.name.as_bytes().starts_with(b"alsa_output.pci-")
        || !s.flags.contains(p::SinkFlags::HARDWARE)
        || s.flags.contains(p::SinkFlags::NETWORK)
        || !matches!(s.props.get_bytes(c"node.virtual"), None | Some(b"false\0"))
        || !pci(card)
    {
        return None;
    }
    let port = s.ports.get(s.active_port)?;
    // Pulse's decoder also reports index 0 for a missing active port.
    // Accept that index only if all alternative ports are unavailable.
    if port.available == PortAvailable::No
        || (s.active_port == 0
            && s.ports[1..]
                .iter()
                .any(|p| p.available != PortAvailable::No))
    {
        return None;
    }
    let name = port.name.as_bytes();
    match (port.port_type, name) {
        (PortType::Speaker, b"analog-output-speaker" | b"[Out] Speaker") => {
            Some(blade::Port::Speakers)
        }
        (
            PortType::Headphones | PortType::Headset,
            b"analog-output-headphones"
            | b"analog-output-headset"
            | b"[Out] Headphones"
            | b"[Out] Headset",
        ) if port.available == PortAvailable::Yes => Some(blade::Port::Headphones),
        _ => None,
    }
}

pub(super) fn blade_ports(sinks: &[p::SinkInfo]) -> Vec<(Key, blade::Port)> {
    let pci = |card| {
        std::path::Path::new("/sys/class/sound")
            .join(format!("card{card}/device/subsystem"))
            .canonicalize()
            .is_ok_and(|p| p == std::path::Path::new("/sys/bus/pci"))
    };
    sinks
        .iter()
        .filter_map(|s| Some((outputs::key(s.name.to_str().ok()?), blade_port(s, pci)?)))
        .collect()
}

fn physical(s: &p::SinkInfo) -> bool {
    use p::ChannelPosition::{FrontLeft, FrontRight};
    s.driver.as_deref() == Some(c"PipeWire")
        && hardware(s).is_some()
        && !s.name.as_bytes().ends_with(b".monitor")
        && s.flags.contains(p::SinkFlags::HARDWARE)
        && !s.flags.contains(p::SinkFlags::NETWORK)
        && matches!(s.props.get_bytes(c"node.virtual"), None | Some(b"false\0"))
        && prop(&s.props, c"media.class") == Some("Audio/Sink")
        && s.sample_spec.channels == s.channel_map.num_channels()
        && [FrontLeft, FrontRight]
            .into_iter()
            .all(|ch| s.channel_map.into_iter().filter(|p| *p == ch).count() == 1)
}

fn virtual_sink(s: &p::SinkInfo) -> bool {
    // layout() would reorder a monitor stream for us. The raw pw-cat
    // pipe has no such negotiation. Its actual order must already match.
    s.sample_spec == spec(8)
        && s.channel_map == surround_map()
        && !s
            .flags
            .intersects(p::SinkFlags::HARDWARE | p::SinkFlags::NETWORK)
        && prop(&s.props, c"node.virtual") == Some("true")
        && prop(&s.props, c"node.link-group").is_some_and(|g| g.as_bytes() == s.name.as_bytes())
}

#[derive(Clone, PartialEq, Eq)]
struct Id {
    name: CString,
    index: u32,
    stamp: Stamp,
}

// Only the PipeWire bridge exposes object.serial. A monitor used on
// either backend is pinned to its complete, checked endpoint instead.
#[derive(Clone, PartialEq, Eq)]
enum Stamp {
    Monitor(Box<existing::Endpoint>),
    PipeWire {
        serial: u64,
        card: Option<u32>,
        hardware: Option<Hardware>,
    },
}

impl Id {
    fn read(s: &p::SinkInfo) -> Option<Self> {
        let name = s.name.to_str().ok()?;
        if s.index == u32::MAX
            || name.is_empty()
            || name.starts_with(['@', '-'])
            || name.chars().any(char::is_control)
        {
            return None;
        }
        let stamp = if let Some(endpoint) = existing::Endpoint::read(s) {
            Stamp::Monitor(Box::new(endpoint))
        } else {
            if s.driver.as_deref() != Some(c"PipeWire") {
                return None;
            }
            Stamp::PipeWire {
                serial: prop(&s.props, c"object.serial")?.parse().ok()?,
                card: s.card_index,
                hardware: hardware(s),
            }
        };
        Some(Self {
            name: s.name.clone(),
            index: s.index,
            stamp,
        })
    }
}

struct Graph {
    sinks: Vec<p::SinkInfo>,
    default: Option<CString>,
}
impl Graph {
    fn get(&self, name: &CStr) -> Option<&p::SinkInfo> {
        let mut found = self.sinks.iter().filter(|s| s.name.as_c_str() == name);
        let sink = found.next()?;
        found.next().is_none().then_some(sink)
    }

    fn exact(&self, id: &Id) -> Option<&p::SinkInfo> {
        self.get(&id.name)
            .filter(|s| Id::read(s).as_ref() == Some(id))
    }

    fn source(&self, id: &Id) -> Option<&p::SinkInfo> {
        self.exact(id)
            .filter(|s| matches!(id.stamp, Stamp::Monitor(_)) || virtual_sink(s))
    }

    fn check(&self, output: &Id, sink: &Id) -> Result<()> {
        let target = self.exact(output).context(DEVICE)?;
        ensure!(
            physical(target) || matches!(&output.stamp, Stamp::Monitor(e) if e.is_hardware()),
            DEVICE
        );
        let changed = match sink.stamp {
            Stamp::Monitor(_) => CHANGED,
            Stamp::PipeWire { .. } => FORMAT,
        };
        ensure!(
            self.source(sink).is_some() && output.index != sink.index,
            changed
        );
        Ok(())
    }

    fn selected(&self, id: &Id) -> bool {
        self.default.as_ref() == Some(&id.name) && self.exact(id).is_some()
    }

    fn previous(&self, expected: Option<outputs::Key>) -> Result<Option<Id>> {
        let Some(key) = expected else { return Ok(None) };
        let name = self.default.as_deref().context(CHANGED)?;
        ensure!(name.to_str().is_ok_and(|n| outputs::key(n) == key), CHANGED);
        Ok(Some(self.get(name).and_then(Id::read).context(CHANGED)?))
    }
}

trait Defaults {
    fn graph(&self) -> Result<Graph>;
    fn select(&self, target: &Id) -> Result<()>;
}

struct Server {
    client: Client,
    runtime: Runtime,
}

impl Server {
    fn connect() -> Result<Self> {
        Ok(Self {
            client: connect()?,
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()?,
        })
    }

    fn request<T, E: Into<anyhow::Error>>(
        &self,
        request: impl Future<Output = Result<T, E>>,
    ) -> Result<T> {
        self.runtime.block_on(audio_request(TIMEOUT, request))
    }
}

impl Defaults for Server {
    fn graph(&self) -> Result<Graph> {
        self.request(async {
            let sinks = self.client.list_sinks().await?;
            ensure!((1..=1024).contains(&sinks.len()), "No audio devices found.");
            // Read the default last, immediately before a conditional switch.
            let default = self.client.server_info().await?.default_sink_name;
            Ok::<_, anyhow::Error>(Graph { sinks, default })
        })
    }

    fn select(&self, target: &Id) -> Result<()> {
        self.request(async {
            self.client.set_default_sink(target.name.clone()).await?;
            // WirePlumber may apply the change after the Pulse reply.
            loop {
                let name = self.client.server_info().await?.default_sink_name;
                if name.as_ref() == Some(&target.name) {
                    let sink = self.client.sink_info(target.index).await?;
                    ensure!(Id::read(&sink).as_ref() == Some(target), CHANGED);
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .context("The selected device did not become the default audio output.")
    }
}

struct DefaultGuard<'a, T: Defaults> {
    server: &'a T,
    sink: &'a Id,
    previous: Option<Id>,
}
impl<'a, T: Defaults> DefaultGuard<'a, T> {
    fn new(server: &'a T, sink: &'a Id) -> Self {
        Self {
            server,
            sink,
            previous: None,
        }
    }

    fn take(&mut self, previous: Option<Id>, output: &Id, bus: &Shared) -> Result<()> {
        let graph = self.server.graph()?;
        graph.check(output, self.sink)?;
        if let Some(old) = previous {
            ensure!(graph.selected(&old), CHANGED);
            if old != *self.sink && !bus.stopped() {
                // Arm before sending. A lost acknowledgement can still leave
                // the new default in effect. Cleanup reads back before acting.
                self.previous = Some(old);
                self.server.select(self.sink)?;
            }
        }
        Ok(())
    }

    fn check(&mut self, output: &Id) -> Result<()> {
        let graph = self.server.graph()?;
        if !graph.selected(self.sink) {
            // A manual switch ends our claim, even if the user later
            // selects the virtual sink again while this session runs.
            self.previous = None;
        }
        graph.check(output, self.sink)
    }

    fn restore(&mut self) -> Result<()> {
        let Some(old) = self.previous.take() else {
            return Ok(());
        };
        let graph = self.server.graph().context(RESTORE)?;
        if graph.selected(self.sink) {
            ensure!(graph.exact(&old).is_some(), RESTORE);
            self.server.select(&old).context(RESTORE)?;
        }
        Ok(())
    }
}
impl<T: Defaults> Drop for DefaultGuard<'_, T> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn playback_props(group: &CStr) -> p::Props {
    // PipeWire's node.link-group prevents the session manager from linking
    // the renderer back into its own input when the default changes.
    let mut props = p::Props::new();
    props.set_bytes(c"node.link-group", group.to_bytes_with_nul());
    for key in [
        c"node.dont-fallback",
        c"node.dont-reconnect",
        c"node.dont-move",
    ] {
        props.set_bytes(key, b"true\0");
    }
    props
}

fn group_name() -> Result<String> {
    let mut nonce = [0; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| anyhow::Error::msg(FORMAT))?;
    Ok(format!(
        "unsynapsed.surround.{:032x}",
        u128::from_le_bytes(nonce)
    ))
}

pub(super) fn start(output: String, bus: Shared, take_default: Option<outputs::Key>) -> Result<()> {
    ensure!(
        bus.mix
            .lock()
            .is_ok_and(|m| m.valid() && m.headphones.is_some() && m.mic.is_none()),
        CHECK_AUDIO
    );
    if bus.stopped() {
        return Ok(());
    }
    let server = Server::connect()?;
    let graph = server.graph()?;
    let output = graph
        .get(&CString::new(output)?)
        .filter(|s| physical(s))
        .and_then(Id::read)
        .context(DEVICE)?;
    let previous = graph.previous(take_default)?;

    // Match our new node and link group without inspecting any running
    // apps. The name is unique to this session, including after a crash.
    let name = group_name()?;
    let group = CString::new(name.as_str())?;
    ensure!(!graph.sinks.iter().any(|s| s.name == group), FORMAT);
    let ready = PlaybackState::for_system(&bus);
    let tap = Tap::new(RATE);
    let stream = server.request(playback(
        &server.client,
        output.index,
        ready.clone(),
        Sink::new(bus.clone(), Mode::Live, RATE, true, Some(tap.clone())),
        playback_props(&group),
    ))?;
    ensure!(stream.channel_map() == &p::ChannelMap::stereo(), DEVICE);
    wait_ready(&ready, 1, &bus)?;
    if bus.stopped() {
        return Ok(());
    }
    let mut node = Node::start(Device::Surround, &name)?;
    let start = Instant::now();
    let sink = loop {
        if bus.stopped() {
            return Ok(());
        }
        node.check()?;
        let graph = server.graph()?;
        if let Some(sink) = graph.get(&group) {
            ensure!(virtual_sink(sink) && sink.index != output.index, FORMAT);
            break Id::read(sink).context(FORMAT)?;
        }
        ensure!(start.elapsed() < TIMEOUT, FORMAT);
        thread::park_timeout(Duration::from_millis(20));
    };
    node.check()?;
    if !OutputWatch::confirm(&ready, &bus)? {
        return Ok(());
    }
    let mut guard = DefaultGuard::new(&server, &sink);
    let result = guard.take(previous, &output, &bus).and_then(|()| {
        streams::while_playing(&server, &sink, &bus, || {
            let mut pcm = Pcm::<8>::new();
            let mut checked = Instant::now();
            let mut watch = OutputWatch::new(&ready, checked);
            bus.opened.store(true, Ordering::Release);
            while !bus.stopped() {
                if checked.elapsed() >= Duration::from_secs(1) {
                    watch.check(Instant::now())?;
                    node.check()?;
                    server.request(stream.timing_info())?;
                    guard.check(&output)?;
                    checked = Instant::now();
                }
                pcm.read(&mut node, &tap)?;
            }
            ensure!(
                !bus.failed.load(Ordering::Acquire),
                "The audio server returned an invalid block."
            );
            Ok(())
        })
    });
    drop(stream);
    guard.restore()?;
    result
}

#[cfg(test)]
mod tests;
