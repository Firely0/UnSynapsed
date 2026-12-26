//! Optional local game lighting. The HTTP side has no device handles. Each
//! worker samples the newest frame for its own attached devices, at the same
//! bounded rate as Studio. A game can never select a profile or write flash.
mod api;
mod frame;
mod http;
mod server;

pub use frame::{Frame, Kind};
pub use server::DISCOVERY as DISCOVERY_PORT;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
use tokio::sync::oneshot;

#[derive(Clone, Debug)]
pub struct Paint {
    pub owner: u64,
    pub frame: Arc<Frame>,
}

// Addresses sort broadest first. A new class-wide command supersedes
// earlier per-model colors. A later model command narrows just that model.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Address(Kind, Option<u16>);
impl Address {
    fn parse(endpoint: &str) -> Option<Self> {
        if let Some(kind) = Kind::parse(endpoint) {
            return Some(Self(kind, None));
        }
        // RzChromaSDKDefines.h names individual models. A matching family
        // or newer generation is not enough to accept a device GUID.
        let (kind, model) = match endpoint
            .strip_prefix("devid=")?
            .to_ascii_uppercase()
            .as_str()
        {
            "F85E7473-8F03-45B6-A16E-CE26CB8D2441" => (Kind::Keyboard, 0x0227), // Huntsman
            "16BB5ABD-C1CD-4CB3-BDF7-62438748BD98" => (Kind::Keyboard, 0x0228), // BlackWidow Elite
            "45B308F2-CD44-4594-8375-4D5945AD880E" => (Kind::Headset, 0x0517),  // Nommo Chroma
            "3017280B-D7F9-4D7B-930E-7B47181B46B5" => (Kind::Headset, 0x0518),  // Nommo Pro
            _ => return None,
        };
        Some(Self(kind, Some(model)))
    }
    fn publish<T>(self, frames: &mut BTreeMap<Self, T>, value: T) {
        if self.1.is_none() {
            frames.retain(|address, _| address.0 != self.0);
        }
        frames.insert(self, value);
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
    frames: BTreeMap<Address, Arc<Frame>>,
    warning: Option<String>,
}

#[derive(Default)]
struct State {
    next: u64,
    clients: BTreeMap<u64, Client>,
    listening: bool,
    error: Option<String>,
}
impl State {
    fn register(&mut self, title: String, game: bool) -> u64 {
        self.next += 1;
        let id = self.next;
        self.clients.insert(
            id,
            Client {
                title,
                game,
                frames: Default::default(),
                warning: None,
            },
        );
        id
    }

    fn snapshot(&self) -> Snapshot {
        // A game has priority over background utilities. Among equal
        // priorities the newer session wins until it exits or times out.
        // No frame-by-frame fighting between two applications.
        let mut frames = BTreeMap::new();
        for game in [false, true] {
            for (&owner, source) in self.clients.iter().filter(|(_, c)| c.game == game) {
                for (&address, frame) in &source.frames {
                    address.publish(
                        &mut frames,
                        Paint {
                            owner,
                            frame: frame.clone(),
                        },
                    );
                }
            }
        }
        Snapshot(frames, self.clients.keys().copied().collect())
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
    pub fn listening(&self) -> bool {
        self.state().listening
    }
    pub fn warn(&self, owner: u64, reason: String) {
        if let Some(client) = self.state().clients.get_mut(&owner) {
            client.warning.get_or_insert(reason);
        }
    }
    pub fn status(&self) -> String {
        let s = self.state();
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
                let _ = stop.send(());
                let _ = thread.join();
                let mut s = self.feed.state();
                s.listening = false;
                s.clients.clear();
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
                state.listening = false;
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
    Paint {
        owner: 1,
        frame: Arc::new(Frame::parse(kind, &body).unwrap()),
    }
}
