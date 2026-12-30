//! Optional, session-only moves and explicit OS mixer edits for live apps.
//! The UI queues one operation at a time. The audio thread never waits for
//! a mixer command during playback and starting a session lists no apps.
use super::*;
use std::sync::mpsc::{self, SyncSender};

const UNAVAILABLE: &str = "Could not list playback streams. Check pactl and PipeWire.";
const MOVE: &str = "Could not move this playback stream. Refresh and try again.";
const ADJUST: &str = "Could not change this playback stream. Refresh and try again.";

/// Valid only for one row in the last completed request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StreamKey(usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppStream {
    pub key: StreamKey,
    pub label: String,
    /// True only for streams this session explicitly redirected.
    pub routed: bool,
    /// Highest channel percent. None disables both volume and mute edits
    /// for boosted streams and ambiguous channel maps.
    pub volume: Option<u8>,
    pub muted: bool,
}

#[derive(Clone, Copy)]
enum Edit {
    Volume(u8),
    Mute(bool),
}

enum Request {
    Refresh,
    Set(StreamKey, bool),
    Adjust(StreamKey, Edit),
}

#[derive(Default)]
struct State {
    sender: Option<SyncSender<Request>>,
    rows: Vec<AppStream>,
    busy: bool,
    error: Option<&'static str>,
}

#[derive(Clone, Default)]
pub struct StreamRoutes(Arc<Mutex<State>>);

impl StreamRoutes {
    /// Only PipeWire exposes the stream serials and owner credentials we
    /// need. Native PulseAudio still supports the session default switch.
    pub fn available(&self) -> bool {
        self.0.lock().is_ok_and(|s| s.sender.is_some())
    }

    /// Request a fresh snapshot. No background polling.
    pub fn refresh(&self) -> bool {
        self.send(Request::Refresh)
    }

    /// Returns true when queued. Check snapshot() for completion.
    pub fn set(&self, key: StreamKey, routed: bool) -> bool {
        self.send(Request::Set(key, routed))
    }

    /// Set the peak to 1–100% without changing mute. Use mute for silence.
    pub fn volume(&self, key: StreamKey, percent: u8) -> bool {
        self.send(Request::Adjust(key, Edit::Volume(percent)))
    }

    /// Queue an absolute OS mute setting for this stream only.
    pub fn mute(&self, key: StreamKey, muted: bool) -> bool {
        self.send(Request::Adjust(key, Edit::Mute(muted)))
    }

    /// Rows, work in progress, and a sanitized error from the last request.
    pub fn snapshot(&self) -> (Vec<AppStream>, bool, Option<String>) {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (
            state.rows.clone(),
            state.busy,
            state.error.map(str::to_owned),
        )
    }

    fn send(&self, request: Request) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        if state.busy {
            return false;
        }
        let valid = match request {
            Request::Refresh => true,
            Request::Set(key, routed) => state
                .rows
                .iter()
                .any(|r| r.key == key && r.routed != routed),
            Request::Adjust(key, edit) => state.rows.iter().any(|r| {
                r.key == key
                    && r.volume.is_some_and(|v| match edit {
                        Edit::Mute(mute) => mute != r.muted,
                        Edit::Volume(p) => (1..=100).contains(&p) && v != p,
                    })
            }),
        };
        if !valid {
            return false;
        }
        if state
            .sender
            .as_ref()
            .is_some_and(|tx| tx.try_send(request).is_ok())
        {
            state.busy = true;
            state.error = None;
            return true;
        }
        false
    }
}

mod gain;
mod mixer;
use gain::Gain;
pub(in crate::catalog::levels::surround) use mixer::playback_clients;
#[cfg(test)]
mod tests;

struct Attached<'a> {
    routes: &'a StreamRoutes,
    bus: &'a Shared,
}
impl Drop for Attached<'_> {
    fn drop(&mut self) {
        self.bus.opened.store(false, Ordering::Release);
        // Dropping the only sender wakes the worker, even on unwind.
        *self.routes.0.lock().unwrap_or_else(|e| e.into_inner()) = State::default();
    }
}

/// Stop accepting moves before handing the default back. Keep the virtual
/// sink alive until we have checked and restored individual routes.
pub(super) fn while_playing(
    server: &Server,
    sink: &Id,
    bus: &Shared,
    play: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // No helper, or a server socket unsuitable for its argument syntax,
    // only disables per-app controls. Playback itself uses our client.
    let (Some(meters), Some(mixer)) = (&bus.meters, mixer::Local::new(server)) else {
        let result = play();
        bus.opened.store(false, Ordering::Release);
        return result;
    };
    let routes = &meters.streams;
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name("playback-routes".into())
            .spawn_scoped(scope, move || {
                let mut session = Routes::new(sink, &mixer);
                while let Ok(request) = rx.recv() {
                    if bus.stopped() || !bus.opened.load(Ordering::Acquire) {
                        break;
                    }
                    let action = match request {
                        Request::Refresh => UNAVAILABLE,
                        Request::Set(..) => MOVE,
                        Request::Adjust(..) => ADJUST,
                    };
                    let result = session.request(request, bus);
                    let mut state = routes.0.lock().unwrap_or_else(|e| e.into_inner());
                    if state.sender.is_none() {
                        break;
                    }
                    state.busy = false;
                    match result {
                        Ok(rows) => state.rows = rows,
                        Err(_) => {
                            state.rows.clear();
                            state.error = Some(action);
                        }
                    }
                }
                session.restore()
            })
            .context(UNAVAILABLE)?;
        routes.0.lock().unwrap_or_else(|e| e.into_inner()).sender = Some(tx);
        let attached = Attached { routes, bus };
        let result = play();
        drop(attached);
        ensure!(
            handle.join().unwrap_or(false),
            crate::catalog::levels::surround::system::RestoreError::STREAMS
        );
        result
    })
}

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    index: u32,
    serial: u64,
    client: u32,
    client_serial: u64,
    pid: u32,
    binary: String,
}

#[derive(Clone)]
struct Entry {
    id: Identity,
    sink: u32,
    gain: Gain,
}

struct Listing {
    graph: Graph,
    entries: Vec<Entry>,
}

#[derive(Clone, Copy)]
enum Action<'a> {
    Move(u32),
    Volume(&'a [u32]),
    Mute(bool),
}

trait Mixer {
    fn list(&self, until: Instant) -> Result<Listing>;
    fn write(&self, until: Instant, index: u32, action: Action<'_>) -> Result<()>;
}

#[derive(Clone)]
struct RouteBack {
    id: Identity,
    original: Id,
}

struct Offer {
    key: StreamKey,
    route: RouteBack,
    routed: bool,
    gain: Gain,
}

struct Routes<'a, M: Mixer> {
    sink: &'a Id,
    mixer: &'a M,
    offered: Vec<Offer>,
    managed: Vec<RouteBack>,
}

impl<'a, M: Mixer> Routes<'a, M> {
    fn new(sink: &'a Id, mixer: &'a M) -> Self {
        Self {
            sink,
            mixer,
            offered: vec![],
            managed: vec![],
        }
    }

    fn list(&self, until: Instant) -> Result<Listing> {
        let list = self.mixer.list(until)?;
        ensure!(
            list.graph
                .source(self.sink)
                .is_some_and(|s| s.driver.as_deref() == Some(c"PipeWire")),
            MOVE
        );
        Ok(list)
    }

    fn current(&mut self, until: Instant) -> Result<Listing> {
        let list = self.list(until)?;
        self.reconcile(list, until)
    }

    fn reconcile(&mut self, list: Listing, until: Instant) -> Result<Listing> {
        // A relinking stream can briefly be absent from a snapshot. Release
        // any observed move or replacement immediately, even if a different
        // stream needs a second look.
        let mut missing = false;
        self.managed.retain(|r| {
            let Some(e) = list.entries.iter().find(|e| e.id.index == r.id.index) else {
                missing = true;
                return true;
            };
            e.id == r.id && e.sink == self.sink.index
        });
        if !missing {
            return Ok(list);
        }
        // One read-only retry under the request's original deadline.
        let delay = Duration::from_millis(20);
        ensure!(Instant::now() + delay < until, MOVE);
        thread::park_timeout(delay);
        let list = self.list(until)?;
        self.managed.retain(|r| {
            list.entries
                .iter()
                .any(|e| e.id == r.id && e.sink == self.sink.index)
        });
        Ok(list)
    }

    fn rows(&mut self, list: Listing) -> Vec<AppStream> {
        use std::sync::atomic::AtomicUsize;
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        self.offered.clear();
        let mut rows = Vec::new();
        let mut labels = std::collections::HashMap::new();
        for entry in list.entries {
            let routed = entry.sink == self.sink.index;
            let original = if routed {
                // Leave streams sent here by default or by another mixer alone.
                let Some(route) = self.managed.iter().find(|r| r.id == entry.id) else {
                    continue;
                };
                route.original.clone()
            } else {
                let Some(sink) = list.graph.sinks.iter().find(|s| s.index == entry.sink) else {
                    continue;
                };
                let Some(id) = Id::read(sink).filter(|_| physical(sink)) else {
                    continue;
                };
                id
            };
            let key = StreamKey(NEXT.fetch_add(1, Ordering::Relaxed));
            let mut label = entry.id.binary.clone();
            let count = labels.entry(label.clone()).or_insert(0usize);
            *count += 1;
            if *count > 1 {
                label = format!("{label} ({count})")
            }
            rows.push(AppStream {
                key,
                label,
                routed,
                volume: entry.gain.percent(),
                muted: entry.gain.muted,
            });
            self.offered.push(Offer {
                key,
                routed,
                gain: entry.gain,
                route: RouteBack {
                    id: entry.id,
                    original,
                },
            });
        }
        rows
    }

    fn request(&mut self, request: Request, bus: &Shared) -> Result<Vec<AppStream>> {
        let until = Instant::now() + TIMEOUT;
        let mut list = self.current(until)?;
        if let Request::Set(key, _) | Request::Adjust(key, _) = request {
            let offered = self.offered.iter().find(|o| o.key == key).context(MOVE)?;
            ensure!(
                self.managed.iter().any(|r| r.id == offered.route.id) == offered.routed,
                MOVE
            );
            ensure!(!bus.stopped() && bus.opened.load(Ordering::Acquire), MOVE);
            list = match request {
                Request::Set(_, routed) => {
                    ensure!(offered.routed != routed, MOVE);
                    let route = offered.route.clone();
                    self.change(list, &route, routed, until)?
                }
                Request::Adjust(_, edit) => self.adjust(&list, offered, edit, until)?,
                Request::Refresh => unreachable!(),
            };
            list = self.reconcile(list, until)?;
        }
        Ok(self.rows(list))
    }

    fn change(
        &mut self,
        list: Listing,
        route: &RouteBack,
        routed: bool,
        until: Instant,
    ) -> Result<Listing> {
        let (from, to) = if routed {
            (route.original.index, self.sink.index)
        } else {
            (self.sink.index, route.original.index)
        };
        list.graph.check(&route.original, self.sink)?;
        ensure!(
            list.entries
                .iter()
                .any(|e| e.id == route.id && e.sink == from),
            MOVE
        );
        if routed {
            // A reply can be lost after the move. Arm cleanup first.
            ensure!(self.managed.len() < 16, MOVE);
            self.managed.push(route.clone());
        }
        // Never retry the write. PipeWire may acknowledge before its graph
        // settles, or the command may fail after the move took effect.
        let _ = self.mixer.write(until, route.id.index, Action::Move(to));
        let settle = (Instant::now() + Duration::from_millis(400)).min(until);
        while Instant::now() < settle {
            // A stream can briefly have no sink while WirePlumber is
            // relinking it. Only wait for the same stream to reappear.
            thread::park_timeout(Duration::from_millis(20));
            let next = self.list(until)?;
            next.graph.check(&route.original, self.sink)?;
            if let Some(current) = next.entries.iter().find(|e| e.id == route.id) {
                if current.sink == to {
                    return Ok(next);
                }
                if current.sink != from {
                    self.managed.retain(|r| r.id != route.id);
                    bail!(MOVE);
                }
            }
        }
        bail!(MOVE)
    }

    fn restore(&mut self) -> bool {
        // All app restores share one deadline, including error paths.
        let until = Instant::now() + TIMEOUT;
        let mut restored = true;
        // Pop in the original move order while pruning externally moved streams.
        self.managed.reverse();
        while !self.managed.is_empty() {
            let Ok(list) = self.current(until) else {
                self.managed.clear();
                return false;
            };
            let Some(route) = self.managed.pop() else {
                break;
            };
            if self.change(list, &route, false, until).is_err() {
                restored = false;
            }
        }
        restored
    }
}
