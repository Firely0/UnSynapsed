//! One native desktop observer shared by Linked Games, fullscreen rules
//! and approved foreground input. An output link only needs a verified
//! executable. Input additionally requires a stable window ID and an
//! active, unlocked login. No title or app-ID matching.
use super::{Games, Path, PathBuf, Wake};
use crate::foreground::wayland::{Use, Window};
use crate::wayland::{Peer, connect, display};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::UnixStream,
    sync::{Notify, watch},
    time::timeout,
};
mod foreign;
mod geometry;
mod hypr;
mod ipc;
mod mouse;
pub use mouse::mouse_status;
mod shell;
pub use shell::export;
#[cfg(test)]
mod tests;

const REQUEST_TIMEOUT: Duration = Duration::from_millis(750);
const REFRESH: Duration = Duration::from_secs(3);
const INPUT_REFRESH: Duration = Duration::from_millis(250);
const LIFETIME: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    pid: i32,
    id: Option<u64>,
    fullscreen: Option<bool>,
}
type Snapshot = (Option<View>, Option<[i32; 10]>);
#[derive(Default)]
struct Sample {
    at: Option<Instant>,
    view: Option<View>,
    window: Window,
    pointer: Option<crate::pointer::Geometry>,
}
#[derive(Default)]
struct Requests {
    login: Notify,
    sample: Notify,
}
#[derive(Clone, Default)]
struct Demand {
    requests: Arc<Requests>,
    last: Option<Instant>,
    input: Option<Instant>,
    pointer: Option<(u64, Instant)>,
    wake: Wake,
}
impl Demand {
    fn request_input(&mut self, now: Instant) {
        // A settings check may have started an output-only observer. Do
        // not wait for the idle refresh (up to 3 s), or poll faster just
        // because a shortcut is held. A new sample must still pass login.
        if !self.wants_input() {
            self.requests.login.notify_one();
            self.requests.sample.notify_one();
        }
        self.input = Some(now);
    }
    fn wants_input(&self) -> bool {
        self.input.is_some_and(|t| t.elapsed() < LIFETIME)
    }
}

#[derive(Default)]
struct Focus {
    updates: Option<watch::Receiver<Sample>>,
    retry: Option<Instant>,
    demand: Arc<Mutex<Demand>>,
}

static DESKTOP: LazyLock<Mutex<Focus>> = LazyLock::new(Mutex::default);
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

/// Register the provider without starting any desktop activity.
pub fn install() {
    if !crate::TEST_SUPPORT && !crate::foreground::LINUX_SESSION.inherited_socket {
        crate::pointer::install_wayland(geometry::sample);
        crate::foreground::wayland::install(|purpose| {
            DESKTOP.lock().ok()?.sample(purpose == Use::Input, None)
        });
    }
}

pub fn available() -> bool {
    !crate::foreground::LINUX_SESSION.inherited_socket && Backend::detect(false).is_some()
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FocusInfo {
    pub program: bool,
    pub window: bool,
    pub fullscreen: bool,
}

/// Output-only metadata. A compositor window ID can be available even
/// though no application has requested or been granted an input token.
pub(crate) fn focus_info() -> Option<FocusInfo> {
    DESKTOP.lock().ok()?.info()
}

/// A different program and a compositor between two windows both end
/// input consent immediately. Only the latter may defer output restoration.
pub struct LinkSample {
    pub active: Vec<String>,
    pub input: Option<PathBuf>,
    pub has_program: bool,
}

pub fn links(wake: &Wake, games: &Games, running: &[String]) -> LinkSample {
    let need_input = games
        .values()
        .any(|g| !g.removed && g.local_inputs().next().is_some());
    let observation = DESKTOP
        .lock()
        .ok()
        .and_then(|mut s| s.sample(need_input, Some(wake)));
    let (active, input) = effective(games, running, observation.as_ref());
    LinkSample {
        active,
        input,
        has_program: observation.is_some_and(|window| window.program.is_some()),
    }
}

fn effective(
    games: &Games,
    running: &[String],
    window: Option<&Window>,
) -> (Vec<String>, Option<PathBuf>) {
    let path = window
        .and_then(|w| w.program.as_deref())
        .map(PathBuf::as_path);
    let mut active = super::effective(games, running, path);
    active.retain(|name| !games[name].while_focused || games[name].has_outputs());
    let focus = path
        .filter(|p| {
            window.is_some_and(|w| w.id.is_some())
                && games
                    .iter()
                    .any(|(name, g)| g.local_inputs().next().is_some() && g.matches_focus(name, p))
        })
        .map(Path::to_path_buf);
    (active, focus)
}

impl Focus {
    fn info(&mut self) -> Option<FocusInfo> {
        let sample = self.observation(false, None)?;
        Some(FocusInfo {
            program: sample.window.program.is_some(),
            window: sample.view.is_some_and(|v| v.id.is_some()),
            fullscreen: sample.window.fullscreen.is_some(),
        })
    }
    fn sample(&mut self, input: bool, wake: Option<&Wake>) -> Option<Window> {
        let sample = self.observation(input, wake)?;
        let mut window = sample.window.clone();
        if !input || sample.at?.elapsed() >= INPUT_REFRESH * 2 {
            window.id = None;
        }
        Some(window)
    }
    fn observation(&mut self, input: bool, wake: Option<&Wake>) -> Option<watch::Ref<'_, Sample>> {
        let now = Instant::now();
        {
            let mut demand = self.demand.lock().ok()?;
            demand.last = Some(now);
            if input {
                demand.request_input(now);
            }
            if let Some(wake) = wake {
                demand.wake = wake.clone();
            }
        }
        if self
            .updates
            .as_ref()
            .is_some_and(|rx| rx.has_changed().is_err())
        {
            self.updates = None;
        }
        if self.updates.is_none()
            && self.retry.is_none_or(|t| t <= now)
            && !crate::TEST_SUPPORT
            && !crate::foreground::LINUX_SESSION.inherited_socket
            && let Some(backend) = Backend::detect(!input && wake.is_none())
        {
            self.retry = Some(now + REFRESH);
            self.updates = backend.watch(self.demand.clone());
        }
        let rx = self.updates.as_ref()?;
        let sample = rx.borrow();
        let elapsed = sample.at?.elapsed();
        if elapsed >= REFRESH + REQUEST_TIMEOUT * 2 || rx.has_changed().is_err() {
            return None;
        }
        Some(sample)
    }
}

struct Publisher {
    requests: Arc<Requests>,
    tx: watch::Sender<Sample>,
    demand: Arc<Mutex<Demand>>,
    unlocked: std::sync::atomic::AtomicBool,
}
impl Publisher {
    fn wake(&self) {
        let wake = self.demand.lock().ok().map(|d| d.wake.clone());
        if let Some(wake) = wake {
            wake.now();
        }
    }
    fn input(&self) -> bool {
        self.demand.lock().is_ok_and(|d| d.wants_input())
    }
    fn refresh(&self) -> Duration {
        if self.input() { INPUT_REFRESH } else { REFRESH }
    }
    fn revoke(&self) {
        self.tx.send_modify(|s| {
            s.window.id = None;
            s.pointer = None;
        });
    }
    fn publish(&self, view: Option<View>, uid: u32) {
        self.report(view, uid, None);
    }
    fn report(&self, view: Option<View>, uid: u32, geometry: Option<[i32; 10]>) {
        // Don't expose a new focus token with the previous window's coordinates.
        let target = geometry.and_then(|g| Some((self.pointer_token()?, geometry::bounds(g)?)));
        let program = view.and_then(|v| process(v.pid, uid)).map(Arc::new);
        let eligible = self.input()
            && self.unlocked.load(Ordering::Acquire)
            && program.is_some()
            && view.is_some_and(|v| v.id.is_some() && v.pid != std::process::id() as i32);
        let changed = self.tx.send_if_modified(|s| {
            let previous = s.window.id.filter(|_| {
                s.view.map(|v| (v.pid, v.id)) == view.map(|v| (v.pid, v.id))
                    && s.window.program == program
                    && s.at.is_some_and(|t| t.elapsed() < INPUT_REFRESH * 2)
            });
            let window = Window {
                program,
                id: eligible.then(|| {
                    previous.unwrap_or_else(|| NEXT_TOKEN.fetch_add(1, Ordering::Relaxed))
                }),
                fullscreen: view.and_then(|v| v.fullscreen),
            };
            let changed = s.window != window || s.at.is_none();
            *s = Sample {
                at: Some(Instant::now()),
                view,
                pointer: target
                    .filter(|(id, _)| window.id == Some(*id))
                    .map(|(_, g)| g),
                window,
            };
            changed
        });
        if changed {
            self.wake();
        }
    }

    async fn login(&self) {
        loop {
            if !self.input() {
                self.requests.login.notified().await;
                continue;
            }
            if let Ok(Ok(Some(stop))) = timeout(
                Duration::from_secs(5),
                crate::screencast::login_monitor(false, false),
            )
            .await
            {
                self.unlocked.store(true, Ordering::Release);
                self.requests.sample.notify_one();
                stop.await;
                self.unlocked.store(false, Ordering::Release);
                self.revoke();
                self.wake();
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    async fn unused(&self) {
        loop {
            tokio::time::sleep(REFRESH).await;
            if !self
                .demand
                .lock()
                .is_ok_and(|d| d.last.is_some_and(|t| t.elapsed() < LIFETIME))
            {
                return;
            }
        }
    }
}

enum Backend {
    Socket(Endpoint),
    Shell(shell::Desktop, PathBuf),
    Fullscreen(PathBuf),
}
impl Backend {
    fn detect(fullscreen: bool) -> Option<Self> {
        if let Some(endpoint) = Endpoint::from_env(|key| std::env::var_os(key)) {
            return Some(Self::Socket(endpoint));
        }
        let display = display()?;
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        if let Some(shell) = shell::Desktop::detect(&desktop) {
            return crate::screencast::available().then_some(Self::Shell(shell, display));
        }
        fullscreen.then_some(Self::Fullscreen(display))
    }
    fn watch(self, demand: Arc<Mutex<Demand>>) -> Option<watch::Receiver<Sample>> {
        let requests = demand.lock().ok()?.requests.clone();
        let (tx, rx) = watch::channel(Sample::default());
        std::thread::Builder::new()
            .name("Wayland focus".into())
            .spawn(move || {
                let source = Publisher {
                    requests,
                    tx,
                    demand,
                    unlocked: false.into(),
                };
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(async {
                        let listen = async {
                            match self {
                                Self::Socket(endpoint) => endpoint.listen(&source).await,
                                Self::Fullscreen(display) => {
                                    foreign::listen(&display, &source).await
                                }
                                Self::Shell(shell, display) => {
                                    shell.listen(&display, &source).await
                                }
                            }
                        };
                        tokio::select! {
                            biased;
                            _ = source.tx.closed() => {}
                            _ = source.unused() => {}
                            _ = source.login() => {}
                            _ = listen => {}
                        }
                    });
                }
                let wake = source.demand.lock().ok().map(|d| d.wake.clone());
                drop(source);
                if let Some(wake) = wake {
                    wake.now();
                }
            })
            .ok()?;
        Some(rx)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Desktop {
    Sway,
    Hyprland,
    Niri,
}
struct Endpoint {
    desktop: Desktop,
    display: PathBuf,
    events: PathBuf,
    command: PathBuf,
}

impl Endpoint {
    fn from_env(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<Self> {
        let root = PathBuf::from(get("XDG_RUNTIME_DIR")?);
        let display = root.join(get("WAYLAND_DISPLAY")?);
        let mut candidates = Vec::new();
        for (desktop, name) in [(Desktop::Sway, "SWAYSOCK"), (Desktop::Niri, "NIRI_SOCKET")] {
            if let Some(socket) = get(name) {
                let socket = PathBuf::from(socket);
                candidates.push((desktop, socket.clone(), socket));
            }
        }
        if let Some(instance) = get("HYPRLAND_INSTANCE_SIGNATURE")
            && Path::new(&instance).file_name() == Some(instance.as_os_str())
        {
            let dir = root.join("hypr").join(instance);
            candidates.push((
                Desktop::Hyprland,
                dir.join(".socket2.sock"),
                dir.join(".socket.sock"),
            ));
        }
        // Nested sessions may inherit an unrelated compositor's socket.
        if candidates.len() != 1 || !root.is_absolute() || root.parent().is_none() {
            return None;
        }
        let (desktop, events, command) = candidates.pop()?;
        if [&events, &command, &display].iter().any(|path| {
            path.strip_prefix(&root).is_err()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
        }) || display == events
            || display == command
        {
            return None;
        }
        Some(Self {
            desktop,
            display,
            events,
            command,
        })
    }

    async fn listen(&self, source: &Publisher) -> Result<()> {
        let (peer, mut events) = timeout(REQUEST_TIMEOUT, async {
            // The display connection is only used to check the server's
            // kernel credentials. Never consume an inherited WAYLAND_SOCKET.
            let (_, peer) = connect(&self.display).await?;
            let stream = peer.connect(&self.events).await?;
            let reader = self.desktop.subscribe(stream).await?;
            Ok::<_, anyhow::Error>((peer, reader))
        })
        .await??;
        loop {
            let (view, position) = timeout(REQUEST_TIMEOUT, async {
                let stream = peer.connect(&self.command).await?;
                self.desktop
                    .focused(stream, source.pointer_token().is_some())
                    .await
            })
            .await??;
            source.report(view, peer.uid, position);
            // Avoid continuous synchronous IPC. Only the active recorder
            // or a relative movement step can request short-lived samples.
            let refresh = if self.desktop == Desktop::Hyprland && source.pointer_token().is_some() {
                geometry::INTERVAL
            } else {
                source.refresh()
            };
            if self
                .desktop
                .wait_for_focus(&mut events, refresh, view, &source.requests.sample)
                .await?
            {
                // A focus change can be followed immediately by a return
                // to the same window. Cancel the old gesture either way.
                source.revoke();
                self.desktop.drain(&mut events).await?;
            }
        }
    }
}

fn process(pid: i32, uid: u32) -> Option<PathBuf> {
    let pid = u32::try_from(pid).ok().filter(|&id| id > 0)?;
    let dir = format!("/proc/{pid}");
    let before = fs::metadata(&dir).ok()?;
    if before.uid() != uid {
        return None;
    }
    let path = crate::programs::process_path(pid)?;
    let after = fs::metadata(&dir).ok()?;
    (path.is_absolute() && after.uid() == uid && before.ino() == after.ino()).then_some(path)
}
