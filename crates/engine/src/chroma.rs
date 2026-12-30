//! Optional local game lighting. The HTTP side has no device handles. Each
//! worker samples the newest frame for its own attached devices, at the same
//! bounded rate as Studio. A game can never select a profile or write flash.
mod address;
pub mod animation;
mod api;
mod control;
pub mod editor;
pub mod events;
mod frame;
pub mod haptics;
mod http;
pub mod partner;
pub mod reactive;
mod server;
mod stream;
mod transport;
mod websocket;

use address::Address;
pub use address::{Inventory, model_guid};
pub use control::{AppInfo, MAX_RULES, Policy, Rules, valid_rules};
pub use frame::{Frame, Kind};
pub use server::{DISCOVERY as DISCOVERY_PORT, Ports, SECURE_PORT, WS_PORT, WSS_PORT};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
pub use stream::GameLink;
use tokio::sync::oneshot;

/// Protect fixed game listeners from a competing user-configured API port.
/// The optional HTTPS port stays available without a TLS configuration.
pub fn reserved_port(port: u16) -> bool {
    let tls = std::env::var_os(transport::TLS_DIR).is_some();
    reserves(port, tls)
}

fn reserves(port: u16, tls: bool) -> bool {
    matches!(port, DISCOVERY_PORT | WS_PORT) || (tls && matches!(port, SECURE_PORT | WSS_PORT))
}

#[derive(Clone, Debug)]
pub struct Paint {
    pub owner: u64,
    pub frame: Arc<Frame>,
    underlay: Vec<u64>,
    reactive: Option<reactive::Marker>,
}

impl Paint {
    fn new(owner: u64, frame: Arc<Frame>) -> Self {
        Self {
            owner,
            frame,
            underlay: Vec::new(),
            reactive: None,
        }
    }

    // A key overlay replaces only part of the picture. Retain all the
    // contributors until a full frame replaces it or this snapshot expires.
    fn overlay(&mut self, owner: u64, frame: Frame) {
        if self.owner != owner {
            self.underlay.push(self.owner);
            self.owner = owner;
        }
        self.frame = Arc::new(frame);
    }

    pub fn owners(&self) -> impl Iterator<Item = u64> + '_ {
        std::iter::once(self.owner).chain(self.underlay.iter().copied())
    }
}

#[derive(Clone, Default)]
pub struct Snapshot(BTreeMap<Address, Paint>, std::collections::BTreeSet<u64>);
impl Snapshot {
    pub fn get(&self, kind: Kind) -> Option<&Paint> {
        self.0.get(&Address(kind, None))
    }
    pub fn product(&self, device: &crate::catalog::Product) -> Option<&Paint> {
        let kind = Kind::for_product(device);
        self.0
            .get(&Address(kind, Some(device.model)))
            .or_else(|| self.get(kind))
    }
    pub fn active(&self) -> bool {
        !self.0.is_empty()
    }
    pub fn connected(&self, owner: u64) -> bool {
        self.1.contains(&owner)
    }
}

struct Client {
    title: String,
    game: bool,
    registered: u8,
    foreground: bool,
    focus_reported: bool,
    last_frame: Option<std::time::Instant>,
    editor_source: bool,
    haptic_source: bool,
    reactive: reactive::Slot,
    last_focus: Option<std::time::Instant>,
    events: events::Events,
    frames: BTreeMap<Address, frame::legacy::Canvas>,
    warning: Option<String>,
}

#[derive(Default)]
struct State {
    next: u64,
    clients: BTreeMap<u64, Client>,
    rules: Rules,
    editor: std::sync::Weak<editor::Transfer>,
    partner: std::sync::Weak<()>,
    haptics: Option<haptics::Grant>,
    library: Arc<events::Library>,
    preview: Option<events::Audition>,
    inventory: Inventory,
    listening: bool,
    generation: u64,
    ports: Ports,
    error: Option<String>,
}
impl State {
    fn register(&mut self, title: String, game: bool, registered: u8) -> u64 {
        self.revoke_editor(&title);
        self.next += 1;
        let id = self.next;
        self.clients.insert(
            id,
            Client {
                title,
                game,
                registered,
                foreground: false,
                focus_reported: false,
                last_frame: None,
                editor_source: false,
                haptic_source: false,
                reactive: reactive::Slot::default(),
                last_focus: None,
                events: events::Events::default(),
                frames: Default::default(),
                warning: None,
            },
        );
        id
    }

    fn snapshot(&mut self) -> Snapshot {
        // Compose in priority order. A client that never painted the mouse
        // does not hide another client's mouse while it paints the keyboard.
        let now = std::time::Instant::now();
        self.settle_wheels(now, 0);
        let mut frames = BTreeMap::new();
        for (owner, source, allowed) in self.ordered() {
            for (&address, frame) in &source.frames {
                if allowed & address.0.bit() == 0 {
                    continue;
                }
                address.publish(&mut frames, Paint::new(owner, frame.sample(now)));
            }
            source.reactive_frame(owner, allowed, &mut frames, now);
            source
                .events
                .overlay(&self.library, now, owner, allowed, &mut frames);
        }
        let mut owners: std::collections::BTreeSet<_> = self.clients.keys().copied().collect();
        if let Some(test) = &self.preview
            && let Some(paint) = test.sample(now)
        {
            owners.insert(paint.owner);
            Address(test.kind(), None).publish(&mut frames, paint);
        }
        Snapshot(frames, owners)
    }
}

#[derive(Clone, Default)]
pub struct Feed(Arc<Mutex<State>>);
impl Feed {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn snapshot(&self) -> Snapshot {
        self.state().snapshot()
    }
    pub fn ports(&self) -> Ports {
        self.state().ports
    }
    /// A stream can opt in for one run of the local lighting service.
    pub fn generation(&self) -> Option<u64> {
        let state = self.state();
        state.listening.then_some(state.generation)
    }
    pub fn snapshot_for(&self, generation: u64) -> Option<Snapshot> {
        let mut s = self.state();
        (s.listening && s.generation == generation).then(|| s.snapshot())
    }
    pub fn listening(&self) -> bool {
        self.state().listening
    }
    pub fn warn(&self, owner: u64, reason: String) {
        let mut state = self.state();
        if let Some(client) = state.clients.get_mut(&owner) {
            client.warning.get_or_insert(reason);
        } else if let Some(test) = &mut state.preview
            && test.owner == owner
        {
            test.warning.get_or_insert(reason);
        }
    }
    pub fn status(&self) -> String {
        let mut s = self.state();
        if let Some(error) = &s.error {
            return error.clone();
        }
        if !s.listening {
            return "Starting game lighting…".into();
        }
        if s.clients.is_empty() {
            return "Waiting for a compatible game on this computer.".into();
        }
        let active = s.snapshot();
        let titles = s
            .clients
            .iter()
            .map(|(id, c)| {
                if active.0.values().any(|v| v.owner == *id) {
                    format!("{} (sending colors)", c.title)
                } else {
                    c.title.clone()
                }
            })
            .collect::<Vec<_>>();
        let mut status = format!("Connected · {}", titles.join(", "));
        if let Some(warning) = s.clients.values().find_map(|c| c.warning.as_ref()) {
            status.push('\n');
            status.push_str(warning);
        }
        status
    }
}

// One listener for the whole window, including independently scoped devices.
// Stop the listener before re-enabling to avoid overlap on the discovery port.
#[derive(Default)]
pub struct Host {
    feed: Feed,
    task: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}
impl Host {
    pub fn feed(&self) -> Feed {
        self.feed.clone()
    }
    pub fn set(&mut self, enabled: bool) {
        if !enabled {
            if let Some((stop, thread)) = self.task.take() {
                self.feed.state().haptics = None;
                let _ = stop.send(());
                let _ = thread.join();
                let mut s = self.feed.state();
                s.listening = false;
                s.ports = Ports::default();
                s.clients.clear();
                s.haptics = None;
                s.disconnect_editor();
                s.preview = None;
                s.error = None;
            }
            return;
        }
        if self.task.is_some() {
            return;
        }
        let feed = self.feed.clone();
        let (tx, rx) = oneshot::channel();
        match std::thread::Builder::new()
            .name("game-lighting".into())
            .spawn(move || {
                let result = server::serve(feed.clone(), rx);
                let mut state = feed.state();
                state.clients.clear();
                state.haptics = None;
                state.preview = None;
                state.listening = false;
                state.ports = Ports::default();
                state.error = result.err().map(|e| format!("Game lighting stopped. {e}"));
            }) {
            Ok(thread) => self.task = Some((tx, thread)),
            Err(e) => self.feed.state().error = Some(format!("Could not start game lighting. {e}")),
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod testing;
#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-support"))]
pub fn fixture(kind: Kind, body: serde_json::Value) -> Paint {
    Paint::new(1, Arc::new(Frame::parse(kind, &body).unwrap()))
}
