//! One temporary companion for an explicitly selected Chroma Link stream.
//! No network listener before the desktop requests pairing, no colors before
//! both approvals. The companion alone owns its lights and recovery.
//! Wire contract and simulator in integrations/lighting/README.md.
mod run;
#[cfg(test)]
mod tests;
mod wire;

use super::Feed;
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const PAIR: Duration = Duration::from_secs(120);
const LIVE: Duration = Duration::from_secs(2 * 60 * 60);
const WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Offer {
    pub bridge: String,
    pub zones: Vec<String>,
    pub rate: u8,
}

impl Offer {
    pub fn accepts(&self, channels: &[u8]) -> bool {
        channels.len() == self.zones.len()
            && channels.iter().all(|&channel| channel <= 5)
            && channels.iter().any(|&channel| channel != 0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Stopped,
    Desktop,
    Unavailable,
    Rejected,
    Code,
    Expired,
    Disconnected,
    Conflict,
    Unconfirmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Opening,
    Connecting(u16),
    Code,
    Review,
    Approval,
    Ready,
    Active,
    Restoring,
    Pausing,
    Paused,
    Stopping,
    Ended(End),
}

impl Stage {
    pub fn enabled(self) -> bool {
        matches!(self, Self::Ready | Self::Active | Self::Restoring)
    }

    pub fn ended(self) -> bool {
        matches!(self, Self::Ended(_))
    }
}

#[derive(Clone, Debug)]
pub struct Status {
    pub stage: Stage,
    pub offer: Option<Arc<Offer>>,
    pub remaining: Duration,
    /// Only a matching restore receipt from the companion can set this.
    pub restored: bool,
}

struct Control {
    stage: Stage,
    stop: Option<End>,
    heartbeat: Instant,
    expires: Instant,
    offer: Option<Arc<Offer>>,
    code: Option<Zeroizing<String>>,
    channels: Vec<u8>,
    restored: bool,
}

impl Control {
    fn new(now: Instant) -> Self {
        Self {
            stage: Stage::Opening,
            stop: None,
            heartbeat: now,
            expires: now + PAIR,
            offer: None,
            code: None,
            channels: Vec::new(),
            restored: false,
        }
    }

    fn stop(&mut self, why: End) {
        if !self.stage.ended() {
            self.stage = Stage::Stopping;
            self.stop.get_or_insert(why);
            self.code = None;
        }
    }

    fn check(&mut self, now: Instant, current: bool) {
        if !current {
            self.stop(End::Stopped);
        } else if now >= self.expires || now.saturating_duration_since(self.heartbeat) >= WINDOW {
            self.stop(End::Expired);
        }
    }

    fn status(&self, now: Instant) -> Status {
        Status {
            stage: self.stage,
            offer: self.offer.clone(),
            remaining: self.expires.saturating_duration_since(now),
            restored: self.restored,
        }
    }
}

type Shared = Arc<Mutex<Control>>;

pub struct Session {
    feed: Feed,
    generation: u64,
    shared: Shared,
    worker: thread::Thread,
}

impl Session {
    pub fn start(feed: &Feed) -> Option<Self> {
        if crate::TEST_SUPPORT {
            return None;
        }
        Self::open(feed, || {
            let desktop = crate::desktop::Session::open(crate::wake::Wake::default()).ok()?;
            Some(move || desktop.ended().is_none())
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(feed: &Feed) -> Option<Self> {
        Self::open(feed, || Some(|| true))
    }

    fn open<D>(feed: &Feed, desktop: impl FnOnce() -> Option<D> + Send + 'static) -> Option<Self>
    where
        D: Fn() -> bool,
    {
        // The worker keeps the reservation during a pending restore even
        // if the window or editor has already dropped its Session.
        let lease = Arc::new(());
        let generation = {
            let mut state = feed.state();
            if !state.listening || state.partner.strong_count() != 0 {
                return None;
            }
            state.partner = Arc::downgrade(&lease);
            state.generation
        };
        let shared = Arc::new(Mutex::new(Control::new(Instant::now())));
        let worker = run::Worker::new(feed.clone(), generation, shared.clone(), lease);
        let task = thread::Builder::new()
            .name("local-lighting-bridge".into())
            .spawn(move || worker.serve(desktop))
            .ok()?;
        Some(Self {
            feed: feed.clone(),
            generation,
            shared,
            worker: task.thread().clone(),
        })
    }

    fn access<T>(&self, action: impl FnOnce(&mut Control, Instant) -> T) -> T {
        let current = self.feed.generation() == Some(self.generation);
        let mut control = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let before = control.stage;
        let now = Instant::now();
        control.check(now, current);
        let result = action(&mut control, now);
        if before != control.stage {
            self.worker.unpark();
        }
        result
    }

    pub fn status(&self) -> Status {
        self.access(|c, now| c.status(now))
    }

    pub fn follows(&self, feed: &Feed) -> bool {
        Arc::ptr_eq(&self.feed.0, &feed.0) && feed.generation() == Some(self.generation)
    }

    /// Only the visible desktop can extend this run. A missed heartbeat
    /// revokes it permanently, including across a complete listener restart.
    pub fn update(&self, visible: bool) -> Status {
        self.access(|c, now| {
            if visible {
                c.heartbeat = now;
            } else {
                c.stop(End::Stopped);
            }
            c.status(now)
        })
    }

    /// One attempt from the desktop, no programmatic or network approval.
    pub fn verify(&self, entered: &str) -> bool {
        self.access(|c, _| {
            if c.stage != Stage::Code {
                return false;
            }
            if c.code.take().is_some_and(|code| code.as_str() == entered) {
                c.stage = Stage::Review;
                true
            } else {
                c.stop(End::Code);
                false
            }
        })
    }

    /// Freeze one selection per connection. The companion must show and
    /// acknowledge that same selection before any frame can be sent.
    pub fn approve(&self, channels: &[u8]) -> bool {
        self.access(|c, _| {
            if c.stage != Stage::Review || !c.offer.as_ref().is_some_and(|o| o.accepts(channels)) {
                return false;
            }
            c.channels = channels.to_vec();
            c.stage = Stage::Approval;
            true
        })
    }

    pub fn pause(&self) {
        self.access(|c, _| {
            if c.stage.enabled() {
                c.stage = Stage::Pausing;
            }
        });
    }

    pub fn resume(&self) {
        self.access(|c, _| {
            if c.stage == Stage::Paused {
                c.stage = Stage::Ready;
            }
        });
    }

    pub fn stop(&self) {
        self.access(|c, _| c.stop(End::Stopped));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
