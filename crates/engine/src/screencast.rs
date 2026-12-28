//! One live Wayland ScreenCast session shared by active Ambient players.
//! Only the players own the session. A worker holds its own sample table and
//! cancellation receiver, so an old worker can never update a new session.
pub(crate) mod consent;
mod desktop;
mod detail;
pub(crate) use desktop::{X11Session, monitor as login_monitor};
mod formats;
mod frame;
mod pipewire;
mod portal;
mod samples;

#[cfg(test)]
use crate::studio::ambient::Projection;
use frame::{Damage, MAX_POINTS};
use samples::{Feed, Region};
#[cfg(test)]
use std::collections::BTreeSet;

use crate::studio::{
    Rgb, Timeline,
    ambient::{Detail, Grid, Rate, Tile},
    quick::Area,
};
use crate::thumbnail::Thumbnail;
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, oneshot};

pub(crate) fn available() -> bool {
    std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok_and(|s| portal::local_bus(&s))
        && std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS")
            .is_none_or(|s| s.to_str().is_some_and(portal::local_bus))
}

const CLOSED: &str = "The desktop closed the session.";
const PERMISSION_SETTING: &str =
    "Stop Ambient on the other devices before changing the display permission.";
const IDLE_SETTING: &str = "Stop Ambient on the other devices before changing the idle setting.";
pub(crate) const REGION: &str = "Could not read the selected screen region.";
const PORTAL: &str = "This desktop needs the ScreenCast portal";
const PIPEWIRE: &str = "Wayland Ambient requires PipeWire 0.3.50 or later.";
const DESKTOP: &str = "Wayland Ambient needs an unlocked, active desktop session with logind.";
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);
// Yield to cancellation even if a D-Bus stream never exhausts its backlog.
const SIGNAL_BATCH: usize = 64;

type Outcome<T> = Result<T, &'static str>;
#[cfg(test)]
type Colors = BTreeMap<Area, Rgb>;

// A monitor can become silent while a changed frame is too early to read,
// or while a new area joins a static share. A single hint is best effort.
#[derive(Clone, Copy, Default)]
enum Refresh {
    #[default]
    Idle,
    Waiting(Instant),
    AwaitingDemand,
    Requested,
}

struct Samples {
    areas: BTreeMap<Area, Region>,
    requested: Option<Instant>,
    damage: Damage,
    refresh: Refresh,
    changed: Arc<Notify>,
    received: bool,
    last_poll: Instant,
    failure: Option<&'static str>,
}

type Shared = Arc<Mutex<Samples>>;

impl Samples {
    fn new() -> Self {
        Self {
            areas: BTreeMap::new(),
            requested: None,
            damage: Damage::Still,
            refresh: Refresh::Idle,
            changed: Arc::new(Notify::new()),
            received: false,
            last_poll: Instant::now(),
            failure: None,
        }
    }

    fn fail(&mut self, reason: &'static str) {
        self.failure.get_or_insert(reason);
        self.areas.clear();
        self.requested = None;
        self.refresh = Refresh::Idle;
        self.damage = Damage::Still;
    }

    fn due(&self, now: Instant) -> bool {
        self.requested.is_some_and(|at| now >= at)
    }

    fn release(&mut self, requests: &[Request]) {
        for r in requests {
            if self
                .areas
                .get_mut(&r.area)
                .is_some_and(|region| region.release(r.feed, r.tiles()))
            {
                self.areas.remove(&r.area);
            }
        }
    }

    fn measurements(&self) -> usize {
        self.areas.values().map(Region::measurements).sum()
    }

    fn defer(&mut self, now: Instant, outstanding: bool) {
        // Give every supported lighting rate one interval. A reply to our
        // own hint cannot start another round of requests.
        self.refresh = if outstanding && !matches!(self.refresh, Refresh::Requested) {
            Refresh::Waiting(now + Rate::FIVE.interval())
        } else {
            Refresh::Idle
        };
    }

    fn hint_due(&mut self, now: Instant) -> bool {
        // A delivery dispatched before this timer may have superseded it.
        if !matches!(self.refresh, Refresh::Waiting(at) if now >= at) {
            return false;
        }
        if self.damage == Damage::Still && !self.areas.values().any(Region::pending) {
            self.refresh = Refresh::Idle;
            return false;
        }
        // A slow device transfer can delay the very next consumer poll.
        // Sleep until demand, never ask the compositor to produce idle frames.
        self.refresh = match self.requested {
            None => Refresh::AwaitingDemand,
            Some(at) if at > now => Refresh::Waiting(at),
            Some(_) => Refresh::Requested,
        };
        matches!(self.refresh, Refresh::Requested)
    }

    fn read_if_due<'a>(
        &mut self,
        now: Instant,
        damage: Damage,
        view: impl FnOnce() -> Result<frame::FrameView<'a>>,
    ) -> Result<bool> {
        if self.failure.is_some() || self.areas.is_empty() {
            return Ok(false);
        }
        self.damage = self.damage.merge(damage);
        if !self.due(now) {
            self.defer(
                now,
                self.damage != Damage::Still
                    || matches!(self.refresh, Refresh::Waiting(_) | Refresh::AwaitingDemand),
            );
            return Ok(false);
        }

        // Only borrow mapped pixels when a consumer is actually due.
        let view = view()?;
        let damage = self.damage.logical(&view);
        self.requested = None;
        let mut outstanding = false;
        for (&area, region) in &mut self.areas {
            region.sample(area, &view, damage, now)?;
            outstanding |= region.pending();
            if let Some(at) = region.deadline() {
                self.requested = Some(self.requested.map_or(at, |prev| at.min(prev)));
            }
        }
        self.damage = Damage::Still;
        self.received = true;
        self.defer(now, outstanding);
        Ok(true)
    }

    #[cfg(test)]
    fn sample(&mut self, view: frame::FrameView<'_>) -> Result<()> {
        // Drive fixtures to their next eligible delivery without sleeping.
        let at = self
            .areas
            .values()
            .filter_map(Region::last_deadline)
            .max()
            .unwrap_or_else(Instant::now);
        self.read_if_due(at, Damage::Full, || Ok(view))?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Policy {
    remember: bool,
    stop_on_idle: bool,
}

#[cfg(test)]
const PRIVATE: Policy = Policy {
    remember: false,
    stop_on_idle: true,
};

struct Session {
    samples: Shared,
    policy: Policy,
    // Dropping the last player or clearing its final region wakes the worker,
    // even if another reference to this empty session still exists.
    cancel: Mutex<Option<oneshot::Sender<()>>>,
}

impl Session {
    fn unavailable(&self) -> Option<&'static str> {
        let samples = self.samples.lock().unwrap();
        samples
            .failure
            .or_else(|| (self.stopped() || samples.areas.is_empty()).then_some(CLOSED))
    }

    fn stopped(&self) -> bool {
        self.cancel
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(oneshot::Sender::is_closed)
    }

    fn preview_only(&self) -> bool {
        self.samples.lock().unwrap().measurements() == 0
    }

    fn close(&self) {
        self.samples.lock().unwrap().fail(CLOSED);
        self.cancel.lock().unwrap().take();
    }
}

static CURRENT: Mutex<Weak<Session>> = Mutex::new(Weak::new());

/// One Start can install several players, separated by slow restores. Once
/// a player has tried to share, the rest may only join that specific session.
/// A ticket never keeps a share alive after its final subscriber leaves.
#[derive(Default)]
pub(crate) struct StartTicket(Option<Weak<Session>>);

pub(crate) struct Subscription {
    session: Arc<Session>,
    requests: Vec<Request>,
    changed: Instant,
    preview: bool,
    preview_gen: u64,
}

pub(crate) struct SpatialColors {
    pub grid: Arc<Grid>,
    pub detail: Option<Arc<Detail>>,
}

pub(crate) enum Reading {
    Mean(Rgb),
    Grid(SpatialColors),
}

/// Each enabled screen layer owns just its own LED footprints. An ARGB
/// controller can mix several projections with independent area means.
#[derive(Clone, PartialEq, Eq)]
struct Request {
    area: Area,
    feed: Feed,
    cells: Option<Arc<[Tile]>>,
}
impl Request {
    fn tiles(&self) -> &[Tile] {
        self.cells.as_deref().unwrap_or_default()
    }
    fn read(&self, region: &Region) -> Option<Reading> {
        Some(match self.feed {
            Feed::Mean(_) => Reading::Mean(region.color?),
            Feed::Grid(_) => Reading::Grid(SpatialColors {
                grid: region.grid.clone()?,
                detail: region.detail.colors.clone(),
            }),
            Feed::Preview => return None,
        })
    }
}
// A whole-panel projection is exclusive. Only verified, addressable
// ports may combine spatial samples with other regions on one controller.
fn valid(requests: &[Request]) -> bool {
    (1..=MAX_POINTS).contains(&requests.len())
        && (requests.len() == 1
            || requests
                .iter()
                .all(|r| matches!(r.feed, Feed::Mean(_)) || !r.tiles().is_empty()))
}
fn requests(t: &Timeline) -> impl Iterator<Item = Request> {
    t.layers.iter().filter_map(|layer| {
        let (area, rate) = layer.screen()?;
        let cells = layer.projection.as_ref().map(|p| Arc::clone(&p.footprints));
        let feed = if cells.is_some() {
            Feed::Grid(rate)
        } else {
            Feed::Mean(rate)
        };
        Some(Request { area, feed, cells })
    })
}

#[cfg(test)]
fn test_requests(areas: BTreeSet<Area>, rate: Option<Rate>, tiles: &[Tile]) -> Vec<Request> {
    let feed = rate.map_or(Feed::Mean(Rate::default()), Feed::Grid);
    areas
        .into_iter()
        .map(|area| Request {
            area,
            feed,
            cells: rate.map(|_| Arc::from(tiles)),
        })
        .collect()
}

impl Subscription {
    pub(crate) fn start(
        timeline: &Timeline,
        remember: bool,
        stop_on_idle: bool,
        ticket: &mut StartTicket,
    ) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && crate::foreground::LINUX_SESSION.wayland,
            "{PORTAL}"
        );
        // Joining an existing share must not change its original grant.
        let policy = Policy {
            remember,
            stop_on_idle,
        };
        Self::open(
            &CURRENT,
            ticket,
            requests(timeline).collect(),
            policy,
            false,
            |samples, stopped| start_worker(samples, stopped, policy),
        )
    }

    /// Open a preview of one area for the Studio editor pane. On the shared
    /// ScreenCast session it attaches without changing the player's policy;
    /// when only previews are open, the session still closes with the last one.
    pub(crate) fn preview(area: Area) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && crate::foreground::LINUX_SESSION.wayland,
            "{PORTAL}"
        );
        let policy = Policy {
            remember: false,
            stop_on_idle: true,
        };
        Self::open(
            &CURRENT,
            &mut StartTicket::default(),
            vec![Request {
                area,
                feed: Feed::Preview,
                cells: None,
            }],
            policy,
            true,
            |samples, stopped| start_worker(samples, stopped, policy),
        )
    }

    #[cfg(test)]
    fn subscribe(
        current: &Mutex<Weak<Session>>,
        areas: BTreeSet<Area>,
        rate: Option<Rate>,
        policy: Policy,
        start: impl FnOnce(Shared, oneshot::Receiver<()>) -> Result<()>,
    ) -> Result<Self> {
        Self::subscribe_in(
            current,
            &mut StartTicket::default(),
            areas,
            rate,
            &[],
            policy,
            start,
        )
    }

    #[cfg(test)]
    fn subscribe_in(
        current: &Mutex<Weak<Session>>,
        ticket: &mut StartTicket,
        areas: BTreeSet<Area>,
        rate: Option<Rate>,
        tiles: &[Tile],
        policy: Policy,
        start: impl FnOnce(Shared, oneshot::Receiver<()>) -> Result<()>,
    ) -> Result<Self> {
        Self::open(
            current,
            ticket,
            test_requests(areas, rate, tiles),
            policy,
            false,
            start,
        )
    }

    fn open(
        current: &Mutex<Weak<Session>>,
        ticket: &mut StartTicket,
        requests: Vec<Request>,
        policy: Policy,
        preview: bool,
        start: impl FnOnce(Shared, oneshot::Receiver<()>) -> Result<()>,
    ) -> Result<Self> {
        ensure!(valid(&requests), "{REGION}");
        let mut current = current.lock().unwrap();
        // An unsuccessful first attempt also consumes this ticket.
        let existing = if let Some(first) = ticket.0.replace(Weak::new()) {
            let original = first.upgrade().ok_or_else(|| anyhow::anyhow!("{CLOSED}"))?;
            if let Some(reason) = original.unavailable() {
                anyhow::bail!("{reason}");
            }
            Some(original)
        } else if preview {
            // A preview attaches to any live share without changing it.
            current.upgrade().filter(|s| s.unavailable().is_none())
        } else {
            match current.upgrade().filter(|s| s.unavailable().is_none()) {
                // A share with no player belongs to a preview. Its policy is
                // not the player's, so start the player's own share instead.
                Some(session) if session.preview_only() => {
                    session.close();
                    None
                }
                other => other,
            }
        };
        let mut launch = None;
        let session = existing.unwrap_or_else(|| {
            let (cancel, stopped) = oneshot::channel();
            launch = Some(stopped);
            Arc::new(Session {
                samples: Arc::new(Mutex::new(Samples::new())),
                policy,
                cancel: Mutex::new(Some(cancel)),
            })
        });
        if !preview {
            // A shared worker can be stricter than this request. Never weaken
            // the guard of an existing user or join a less protected session.
            ensure!(
                policy.remember || !session.policy.remember,
                "{PERMISSION_SETTING}"
            );
            ensure!(
                !policy.stop_on_idle || session.policy.stop_on_idle,
                "{IDLE_SETTING}"
            );
        }
        let mut user = Self {
            session,
            requests: Vec::new(),
            changed: Instant::now(),
            preview,
            preview_gen: 0,
        };
        user.set_plan(requests);
        if user.requests.is_empty() {
            drop(current);
            return Err(anyhow::anyhow!("{REGION}"));
        }
        // A concurrent stop can win between finding the session and
        // registering the first region. Never return an already closed share.
        if launch.is_none() {
            user.status().map_err(anyhow::Error::msg)?;
        }
        if let Some(stopped) = launch {
            start(Arc::clone(&user.session.samples), stopped)?;
            *current = Arc::downgrade(&user.session);
        }
        ticket.0 = Some(Arc::downgrade(&user.session));
        Ok(user)
    }

    pub(crate) fn status(&self) -> Outcome<()> {
        self.session.unavailable().map_or(Ok(()), Err)
    }

    pub(crate) fn update(&mut self, t: &Timeline) -> bool {
        if requests(t).eq(self.requests.iter().cloned()) {
            return false;
        }
        self.set_plan(requests(t).collect());
        true
    }

    #[cfg(test)]
    fn set_projection(&mut self, areas: BTreeSet<Area>, projection: Option<&Projection>) {
        self.set_plan(test_requests(
            areas,
            projection.map(|p| p.rate),
            projection.map_or(&[], |p| &p.footprints),
        ));
    }

    #[cfg(test)]
    fn set_areas(&mut self, areas: BTreeSet<Area>, rate: Option<Rate>) {
        self.set_plan(test_requests(areas, rate, &[]));
    }

    fn set_plan(&mut self, mut requests: Vec<Request>) {
        if !valid(&requests) {
            requests.clear();
        }
        if self.requests == requests {
            return;
        }
        let mut samples = self.session.samples.lock().unwrap();
        let now = Instant::now();
        if samples.failure.is_none() {
            // Register the final mode and its demand together before the
            // first possible delivery. Keep the cache for common areas.
            for r in &requests {
                samples
                    .areas
                    .entry(r.area)
                    .or_default()
                    .register(r.feed, r.tiles(), now);
            }
            samples.release(&self.requests);
            let mut count = samples.measurements();
            if count > MAX_POINTS {
                // Every measurement needs at least one point inside its own
                // area. Reject this edit before releasing the worker lock.
                samples.release(&requests);
                requests.clear();
                count = samples.measurements();
            }
            if !requests.is_empty() {
                samples.last_poll = now;
            }
            // Update subscriptions and lifetime under the same lock. Even
            // with a preview attached, clearing the last playing region must
            // release the player's original portal grant immediately.
            let last_player_left = !self.preview && !self.requests.is_empty() && count == 0;
            if samples.areas.is_empty() || last_player_left {
                samples.fail(CLOSED);
                self.session.cancel.lock().unwrap().take();
            } else {
                // Rebalance only when registrations change. Which monitor
                // regions were damaged or due never affects spatial detail.
                for region in samples.areas.values_mut() {
                    region.resize(MAX_POINTS / count.max(1));
                }
                samples.requested = samples.areas.values().filter_map(Region::deadline).min();
                if samples.received && samples.areas.values().any(Region::pending) {
                    samples.refresh = Refresh::Waiting(now + Rate::FIVE.interval());
                    samples.changed.notify_one();
                }
            }
        }
        self.requests = requests;
        self.changed = now;
    }

    /// Read all the active layers from one instant. Never block the capture
    /// thread on filtering colors or sending them to the device.
    pub(crate) fn readings<const N: usize>(&self) -> Outcome<Option<[Option<Reading>; N]>> {
        if self.requests.len() > N {
            return Err(REGION);
        }
        self.latest(|regions| {
            let mut out = std::array::from_fn(|_| None);
            for (r, dest) in self.requests.iter().zip(&mut out) {
                *dest = Some(r.read(regions.get(&r.area)?)?);
            }
            Some(out)
        })
    }

    /// Change the sampled rectangle without reopening the portal or
    /// altering an active player's own region, sampling rate or policy.
    pub(crate) fn preview_area(&mut self, area: Area) -> Result<()> {
        ensure!(self.preview && self.requests.len() == 1, "{REGION}");
        area.rect(100, 100)?;
        self.set_plan(vec![Request {
            area,
            feed: Feed::Preview,
            cells: None,
        }]);
        self.preview_gen = 0;
        self.status().map_err(anyhow::Error::msg)
    }

    /// The latest preview image once per generation while a preview is open.
    pub(crate) fn take_preview(&mut self) -> Outcome<Option<Arc<Thumbnail>>> {
        if self.requests.len() != 1 || !matches!(self.requests[0].feed, Feed::Preview) {
            return Err(REGION);
        }
        let found = self.latest(|regions| {
            let region = regions.get(&self.requests[0].area)?;
            let (generation, image) = region.preview.as_ref()?;
            Some((*generation, Arc::clone(image)))
        })?;
        Ok(found.and_then(|(generation, image)| {
            if generation == self.preview_gen {
                None
            } else {
                self.preview_gen = generation;
                Some(image)
            }
        }))
    }

    #[cfg(test)]
    fn means<const N: usize>(&self) -> Outcome<Option<[Rgb; N]>> {
        if self
            .requests
            .iter()
            .any(|r| !matches!(r.feed, Feed::Mean(_)))
        {
            return Err(REGION);
        }
        Ok(self.readings::<N>()?.map(|values| {
            values.map(|v| match v {
                Some(Reading::Mean(c)) => c,
                _ => [0; 3],
            })
        }))
    }

    #[cfg(test)]
    pub(crate) fn read(&self) -> Outcome<Option<Colors>> {
        self.means::<MAX_POINTS>()
            .map(|v| v.map(|colors| self.requests.iter().map(|r| r.area).zip(colors).collect()))
    }

    #[cfg(test)]
    fn grid(&self) -> Outcome<Option<Arc<Grid>>> {
        Ok(self.spatial()?.map(|s| s.grid))
    }

    #[cfg(test)]
    fn spatial(&self) -> Outcome<Option<SpatialColors>> {
        if self.requests.len() != 1 {
            return Err(REGION);
        }
        match self.readings::<1>()? {
            Some([Some(Reading::Grid(c))]) => Ok(Some(c)),
            None => Ok(None),
            _ => Err(REGION),
        }
    }

    fn latest<T>(
        &self,
        value: impl FnOnce(&BTreeMap<Area, Region>) -> Option<T>,
    ) -> Outcome<Option<T>> {
        let mut samples = self.session.samples.lock().unwrap();
        if self.session.stopped() {
            samples.fail(CLOSED);
        }
        if let Some(reason) = samples.failure {
            return Err(reason);
        }
        if self.requests.is_empty() {
            return Err(CLOSED);
        }
        let now = Instant::now();
        samples.last_poll = now;
        for r in &self.requests {
            let at = samples
                .areas
                .get_mut(&r.area)
                .ok_or(REGION)?
                .request(r.feed, now);
            samples.requested = Some(samples.requested.map_or(at, |prev| at.min(prev)));
        }
        if matches!(samples.refresh, Refresh::AwaitingDemand)
            && let Some(at) = samples.requested
        {
            samples.refresh = Refresh::Waiting(at.max(now));
            samples.changed.notify_one();
        }
        let colors = value(&samples.areas);
        // Static desktops can stop producing frames. If a new region can't
        // be sampled, end only this request. Keep existing colors usable.
        if colors.is_none() && samples.received && self.changed.elapsed() >= FRAME_TIMEOUT {
            return Err(REGION);
        }
        Ok(colors)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.set_plan(Vec::new());
    }
}

fn start_worker(samples: Shared, mut stopped: oneshot::Receiver<()>, policy: Policy) -> Result<()> {
    std::thread::Builder::new()
        .name("Wayland Ambient".into())
        .spawn(move || {
            let outcome = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| REGION)
                .and_then(|rt| rt.block_on(capture(&samples, &mut stopped, policy)));
            if let Err(reason) = outcome {
                samples.lock().unwrap().fail(reason);
            }
        })
        .map_err(|_| anyhow::anyhow!("{REGION}"))?;
    Ok(())
}

async fn capture(
    samples: &Shared,
    stopped: &mut oneshot::Receiver<()>,
    policy: Policy,
) -> Outcome<()> {
    kodecs_pipewire::load().map_err(|_| PIPEWIRE)?;
    let mut portal = None;
    let result = tokio::select! {
        biased;
        _ = stopped => Ok(()),
        _ = abandoned(samples) => Err(CLOSED),
        result = desktop::while_unlocked(policy.stop_on_idle, async {
            let opened = tokio::time::timeout(Duration::from_secs(5), portal::Portal::open())
                .await.ok().and_then(Result::ok).ok_or(PORTAL)?;
            let active = portal.insert(opened);
            let (target, fd) = active.start_session(policy.remember).await?;
            tokio::select! {
                biased;
                _ = active.wait_closed() => Err(CLOSED),
                _ = pipewire::stream(fd, target, Arc::clone(samples)) => Err(REGION),
            }
        }) => result,
    };
    // Stop accepting samples before waiting for any D-Bus cleanup.
    if let Err(reason) = result {
        samples.lock().unwrap().fail(reason);
    }
    if let Some(portal) = portal {
        portal.close().await;
    }
    result
}

// The device worker may be tied up in a pairing operation or a slow transport.
// Don't leave a screen share running indefinitely just because a player exists.
async fn abandoned(samples: &Shared) {
    loop {
        let deadline = {
            let samples = samples.lock().unwrap();
            let at = samples.last_poll + Duration::from_secs(3);
            if Instant::now() >= at {
                return;
            }
            at
        };
        tokio::time::sleep_until(deadline.into()).await;
    }
}

#[cfg(test)]
pub(crate) struct Simulated {
    samples: Shared,
    stopped: oneshot::Receiver<()>,
}

#[cfg(test)]
impl Simulated {
    pub(crate) fn start(area: Area) -> (Subscription, Self) {
        Self::start_with(area, None)
    }

    fn start_with(area: Area, rate: Option<Rate>) -> (Subscription, Self) {
        let (user, worker) = Self::start_in(&mut StartTicket::default(), area, rate).unwrap();
        (user, worker.unwrap())
    }

    pub(crate) fn start_in(
        ticket: &mut StartTicket,
        area: Area,
        rate: Option<Rate>,
    ) -> Result<(Subscription, Option<Self>)> {
        let mut worker = None;
        let user = Subscription::subscribe_in(
            &Mutex::new(Weak::new()),
            ticket,
            [area].into(),
            rate,
            &[],
            PRIVATE,
            |samples, stopped| {
                worker = Some(Self { samples, stopped });
                Ok(())
            },
        )?;
        Ok((user, worker))
    }

    pub(crate) fn frame(&self, rgb: Rgb) {
        self.row(&[rgb]);
    }

    pub(crate) fn row(&self, pixels: &[Rgb]) {
        let data = pixels
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect::<Vec<_>>();
        let frame = frame::FrameView::new(
            &data,
            pixels.len() as u32,
            1,
            data.len() as u32,
            frame::PixelFormat::Rgbx,
            frame::Transform::Normal,
        )
        .unwrap();
        self.samples.lock().unwrap().sample(frame).unwrap();
    }

    pub(crate) fn fail(&self, reason: &'static str) {
        self.samples.lock().unwrap().fail(reason);
    }

    pub(crate) fn stopped(&mut self) -> bool {
        self.stopped.try_recv() == Err(oneshot::error::TryRecvError::Closed)
    }

    pub(crate) fn preview(area: Area) -> (Subscription, Self) {
        let mut worker = None;
        let user = Subscription::open(
            &Mutex::new(Weak::new()),
            &mut StartTicket::default(),
            vec![Request {
                area,
                feed: Feed::Preview,
                cells: None,
            }],
            PRIVATE,
            true,
            |samples, stopped| {
                worker = Some(Self { samples, stopped });
                Ok(())
            },
        )
        .unwrap();
        (user, worker.unwrap())
    }

    pub(crate) fn preview_users(&self, area: Area) -> usize {
        self.samples
            .lock()
            .unwrap()
            .areas
            .get(&area)
            .map_or(0, |region| region.preview_users())
    }

    pub(crate) fn regions(&self) -> usize {
        self.samples.lock().unwrap().areas.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FULL: Area = Area([0, 0, 100, 100]);
    const LEFT: Area = Area([0, 0, 50, 100]);
    const RIGHT: Area = Area([50, 0, 100, 100]);

    #[test]
    fn spatial_and_average_consumers_share_the_portal_and_release_tiles_separately() -> Result<()> {
        let (spatial, mut worker) = Simulated::start_with(FULL, Some(Rate::FIVE));
        let current = Mutex::new(Arc::downgrade(&spatial.session));
        let plain = Subscription::subscribe(&current, [FULL].into(), None, PRIVATE, |_, _| {
            panic!("second portal")
        })?;
        assert!(spatial.grid().unwrap().is_none());
        let other = Subscription::subscribe(
            &current,
            [FULL].into(),
            Some(Rate::FIVE),
            PRIVATE,
            |_, _| panic!("second portal"),
        )?;
        assert!(other.grid().unwrap().is_none());
        let pixels = [5, 10, 15, 0, 95, 90, 85, 0];
        let frame = frame::FrameView::new(
            &pixels,
            2,
            1,
            8,
            frame::PixelFormat::Rgbx,
            frame::Transform::Normal,
        )?;
        worker.samples.lock().unwrap().sample(frame)?;
        assert_eq!(plain.read().unwrap().unwrap()[&FULL], [50, 50, 50]);
        let grid = spatial.grid().unwrap().unwrap();
        assert!(Arc::ptr_eq(&grid, &other.grid().unwrap().unwrap()));
        assert_eq!(grid.0[0], [5, 10, 15]);
        assert_eq!(grid.0.last(), Some(&[95, 90, 85]));
        drop(grid);
        drop(spatial);
        assert!(worker.samples.lock().unwrap().areas[&FULL].grid.is_some());
        drop(other);
        assert!(worker.samples.lock().unwrap().areas[&FULL].grid.is_none());
        assert!(!worker.stopped());
        drop(plain);
        assert!(worker.stopped());
        Ok(())
    }

    #[test]
    fn faster_readers_do_not_refresh_unrequested_areas_or_grids() -> Result<()> {
        let (slow, worker) = Simulated::start_with(LEFT, Some(Rate::TWO));
        let current = Mutex::new(Arc::downgrade(&slow.session));
        let fast = Subscription::subscribe(
            &current,
            [RIGHT].into(),
            Some(Rate::TEN),
            PRIVATE,
            |_, _| panic!("second portal"),
        )?;
        let plain = Subscription::subscribe(&current, [LEFT].into(), None, PRIVATE, |_, _| {
            panic!("second portal")
        })?;
        assert!(slow.grid().unwrap().is_none() && fast.grid().unwrap().is_none());
        worker.frame([10, 20, 30]);
        assert_eq!(fast.grid().unwrap().unwrap().0[0], [10, 20, 30]);
        worker.frame([40, 50, 60]);
        assert_eq!(fast.grid().unwrap().unwrap().0[0], [40, 50, 60]);
        // A subsequent average-only request must leave LEFT's grid alone.
        assert_eq!(plain.read().unwrap().unwrap()[&LEFT], [10, 20, 30]);
        worker.frame([70, 80, 90]);
        assert_eq!(plain.read().unwrap().unwrap()[&LEFT], [70, 80, 90]);
        drop(plain);
        assert!(worker.samples.lock().unwrap().areas[&LEFT].color.is_none());
        assert_eq!(slow.grid().unwrap().unwrap().0[0], [10, 20, 30]);
        worker.frame([100, 110, 120]);
        assert_eq!(slow.grid().unwrap().unwrap().0[0], [100, 110, 120]);
        Ok(())
    }

    #[test]
    fn overlapping_consumers_share_a_single_session_and_only_keep_live_areas() -> Result<()> {
        let (mut first, mut worker) = Simulated::start(FULL);
        let current = Mutex::new(Arc::downgrade(&first.session));
        first.set_areas([FULL, LEFT].into(), None);
        let second =
            Subscription::subscribe(&current, [FULL, RIGHT].into(), None, PRIVATE, |_, _| {
                panic!("second portal")
            })?;
        assert_eq!(first.read(), Ok(None));
        let frame = frame::FrameView::new(
            &[4, 5, 6, 0, 80, 85, 90, 0],
            2,
            1,
            8,
            frame::PixelFormat::Rgbx,
            frame::Transform::Normal,
        )?;
        worker.samples.lock().unwrap().sample(frame)?;
        let colors = first.read().unwrap().unwrap();
        assert_eq!(colors, [(FULL, [42, 45, 48]), (LEFT, [4, 5, 6])].into());
        assert_eq!(second.read().unwrap().unwrap()[&RIGHT], [80, 85, 90]);
        first.set_areas([LEFT].into(), None);
        drop(first);
        assert!(!worker.stopped());
        {
            let samples = worker.samples.lock().unwrap();
            assert_eq!(samples.areas.len(), 2);
            assert!(!samples.areas.contains_key(&LEFT));
            assert_eq!(samples.areas[&FULL].users(), 1);
        }
        drop(second);
        assert!(worker.stopped());
        assert!(worker.samples.lock().unwrap().areas.is_empty());
        assert!(current.lock().unwrap().upgrade().is_none());
        Ok(())
    }

    #[test]
    fn changing_regions_does_not_retain_colors_or_starve_later_areas() {
        let (mut user, worker) = Simulated::start(FULL);
        for x in 0..100 {
            let area = Area([x, 0, x + 1, 100]);
            user.set_areas([area].into(), None);
            assert_eq!(user.read(), Ok(None));
            worker.frame([x, 2, 3]);
            assert_eq!(user.read(), Ok(Some([(area, [x, 2, 3])].into())));
            assert_eq!(worker.samples.lock().unwrap().areas.len(), 1);
        }
        user.set_areas((0..100).map(|x| Area([x, 0, x + 1, 100])).collect(), None);
        worker.frame([1, 2, 3]);
        assert_eq!(user.means::<32>(), Err(REGION));
        assert_eq!(user.read().unwrap().unwrap().len(), 100);
    }

    #[test]
    fn removing_the_last_requested_area_cancels_even_with_a_lingering_reference() -> Result<()> {
        let (mut first, mut worker) = Simulated::start(FULL);
        let current = Mutex::new(Arc::downgrade(&first.session));
        worker.frame([11, 22, 33]);
        let mut pending =
            Subscription::subscribe(&current, [RIGHT].into(), None, PRIVATE, |_, _| {
                panic!("second portal")
            })?;
        assert!(worker.samples.lock().unwrap().requested.is_some());
        pending.set_areas(BTreeSet::new(), None);
        assert!(!worker.stopped());
        assert_eq!(pending.read(), Err(CLOSED));
        assert!(worker.samples.lock().unwrap().requested.is_none());
        assert_eq!(first.read(), Ok(Some([(FULL, [11, 22, 33])].into())));
        first.set_areas(BTreeSet::new(), None);
        assert!(worker.stopped());
        assert!(worker.samples.lock().unwrap().areas.is_empty());
        first.set_areas([FULL].into(), None);
        worker.frame([100; 3]);
        assert_eq!(first.read(), Err(CLOSED));
        assert!(worker.samples.lock().unwrap().requested.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn stalled_new_region_wakes_once_and_keeps_another_players_static_frame() -> Result<()> {
        use futures_lite::future::poll_once;
        let (mut first, old) = Simulated::start(FULL);
        first.changed -= FRAME_TIMEOUT;
        assert_eq!(first.read(), Ok(None)); // Still choosing a monitor.
        old.frame([5, 6, 7]);
        let changed = old.samples.lock().unwrap().changed.clone();
        assert!(poll_once(changed.notified()).await.is_none());
        let current = Mutex::new(Arc::downgrade(&first.session));
        let mut second =
            Subscription::subscribe(&current, [LEFT].into(), None, PRIVATE, |_, _| {
                panic!("second portal")
            })?;
        assert_eq!(second.read(), Ok(None));
        // No more compositor deliveries. Only a registration wakeup can
        // arm the hint timer. Repeated lighting polls must not rearm it.
        assert!(poll_once(changed.notified()).await.is_some());
        let at = Instant::now() + Rate::FIVE.interval();
        assert!(old.samples.lock().unwrap().hint_due(at));
        assert_eq!(second.read(), Ok(None));
        assert!(poll_once(changed.notified()).await.is_none());
        assert!(!old.samples.lock().unwrap().hint_due(at + FRAME_TIMEOUT));
        second.changed -= FRAME_TIMEOUT;
        assert_eq!(second.read(), Err(REGION));
        drop(second);
        assert_eq!(first.read().unwrap().unwrap()[&FULL], [5, 6, 7]);
        drop(old);
        assert_eq!(first.read(), Err(CLOSED)); // Unexpected worker exit.
        Ok(())
    }

    #[test]
    fn failure_is_terminal_for_existing_players_and_explicit_retry_is_isolated() -> Result<()> {
        let (first, old) = Simulated::start(FULL);
        let current = Mutex::new(Arc::downgrade(&first.session));
        old.frame([1, 2, 3]);
        old.fail(CLOSED);
        old.fail(REGION);
        for _ in 0..3 {
            assert_eq!(first.read(), Err(CLOSED));
        }
        assert!(old.samples.lock().unwrap().areas.is_empty());
        let mut new = None;
        let retry = Subscription::subscribe(
            &current,
            [FULL].into(),
            None,
            PRIVATE,
            |samples, stopped| {
                new = Some(Simulated { samples, stopped });
                Ok(())
            },
        )?;
        let mut new = new.unwrap();
        old.frame([200, 200, 200]);
        assert_eq!(retry.read(), Ok(None));
        drop(first);
        assert!(!new.stopped());
        new.frame([4, 5, 6]);
        assert_eq!(retry.read(), Ok(Some([(FULL, [4, 5, 6])].into())));
        drop(retry);
        assert!(new.stopped());
        Ok(())
    }

    #[tokio::test]
    async fn fresh_demand_updates_the_watchdog_but_unchanged_registration_does_not() {
        let (mut user, worker) = Simulated::start(FULL);
        let old = Instant::now() - Duration::from_secs(4);
        worker.samples.lock().unwrap().last_poll = old;
        user.set_areas([FULL].into(), None);
        assert_eq!(worker.samples.lock().unwrap().last_poll, old);
        user.set_areas([LEFT].into(), Some(Rate::TWO));
        assert!(
            futures_lite::future::poll_once(abandoned(&worker.samples))
                .await
                .is_none()
        );
        worker.samples.lock().unwrap().last_poll = old;
        assert!(user.grid().unwrap().is_none());
        assert!(
            futures_lite::future::poll_once(abandoned(&worker.samples))
                .await
                .is_none()
        );
    }

    #[test]
    fn invalid_spatial_edits_release_old_pixels_without_registering_a_wider_area() {
        let (mut user, mut worker) = Simulated::start_with(LEFT, Some(Rate::TWO));
        user.set_areas([LEFT, FULL].into(), Some(Rate::TWO));
        assert!(matches!(user.grid(), Err(REGION)));
        assert!(worker.samples.lock().unwrap().areas.is_empty());
        assert!(worker.stopped());
    }

    #[tokio::test]
    async fn abandoned_player_and_last_drop_cancel_even_before_the_first_sample() {
        let (user, worker) = Simulated::start(FULL);
        worker.samples.lock().unwrap().last_poll = Instant::now() - Duration::from_secs(4);
        tokio::time::timeout(Duration::from_millis(100), abandoned(&worker.samples))
            .await
            .unwrap();
        drop(user);
        assert!(worker.stopped.await.is_err());
    }

    #[test]
    fn shared_sessions_keep_the_strictest_compatible_policy_even_during_a_prompt() -> Result<()> {
        let options = [
            PRIVATE,
            Policy {
                remember: true,
                ..PRIVATE
            },
            Policy {
                stop_on_idle: false,
                ..PRIVATE
            },
            Policy {
                remember: true,
                stop_on_idle: false,
            },
        ];
        for original in options {
            for joining in options {
                let current = Mutex::new(Weak::new());
                let mut stop = None;
                let first = Subscription::subscribe(
                    &current,
                    [LEFT].into(),
                    None,
                    original,
                    |_, stopped| {
                        stop = Some(stopped);
                        Ok(())
                    },
                )?;
                let second =
                    Subscription::subscribe(&current, [FULL].into(), None, joining, |_, _| {
                        panic!("must not start a second share")
                    });
                let rejection = if original.remember && !joining.remember {
                    Some(PERMISSION_SETTING)
                } else if !original.stop_on_idle && joining.stop_on_idle {
                    Some(IDLE_SETTING)
                } else {
                    None
                };
                if let Some(reason) = rejection {
                    assert_eq!(second.err().unwrap().to_string(), reason);
                    assert!(
                        !first
                            .session
                            .samples
                            .lock()
                            .unwrap()
                            .areas
                            .contains_key(&FULL)
                    );
                } else {
                    let joined = second?;
                    assert!(Arc::ptr_eq(&first.session, &joined.session));
                    assert_eq!(joined.session.policy.remember, original.remember);
                    assert_eq!(joined.session.policy.stop_on_idle, original.stop_on_idle);
                }
                assert!(first.read().unwrap().is_none());
                drop(first);
                assert_eq!(
                    stop.unwrap().try_recv(),
                    Err(oneshot::error::TryRecvError::Closed)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn worker_can_deliver_its_only_frame_before_subscribe_returns() -> Result<()> {
        for rate in [None, Some(Rate::FIVE)] {
            let current = Mutex::new(Weak::new());
            let mut live = None;
            let user = Subscription::subscribe(
                &current,
                [FULL].into(),
                rate,
                PRIVATE,
                |samples, stopped| {
                    let worker = Simulated { samples, stopped };
                    worker.frame([17, 35, 91]);
                    live = Some(worker);
                    Ok(())
                },
            )?;
            if rate.is_some() {
                assert!(
                    user.grid()
                        .unwrap()
                        .unwrap()
                        .0
                        .iter()
                        .all(|&rgb| rgb == [17, 35, 91])
                );
            } else {
                assert_eq!(user.read().unwrap().unwrap()[&FULL], [17, 35, 91]);
            }
            drop(user);
            assert!(live.unwrap().stopped());
        }
        Ok(())
    }

    #[test]
    fn a_spent_ticket_cannot_join_an_unrelated_retry_or_relaunch_a_failed_worker() -> Result<()> {
        let (first, mut worker) = Simulated::start(FULL);
        let current = Mutex::new(Arc::downgrade(&first.session));
        let mut ticket = StartTicket::default();
        let joined = Subscription::subscribe_in(
            &current,
            &mut ticket,
            [LEFT].into(),
            None,
            &[],
            PRIVATE,
            |_, _| panic!("second worker"),
        )?;
        drop(first);
        drop(joined);
        assert!(worker.stopped());
        let mut retry = None;
        let active = Subscription::subscribe(
            &current,
            [FULL].into(),
            None,
            PRIVATE,
            |samples, stopped| {
                retry = Some(Simulated { samples, stopped });
                Ok(())
            },
        )?;
        assert!(
            Subscription::subscribe_in(
                &current,
                &mut ticket,
                [RIGHT].into(),
                None,
                &[],
                PRIVATE,
                |_, _| panic!("retry")
            )
            .is_err()
        );
        assert_eq!(active.session.samples.lock().unwrap().areas.len(), 1);
        assert!(!retry.unwrap().stopped());

        let mut failed = StartTicket::default();
        let empty = Mutex::new(Weak::new());
        assert!(
            Subscription::subscribe_in(
                &empty,
                &mut failed,
                [LEFT].into(),
                None,
                &[],
                PRIVATE,
                |_, _| anyhow::bail!("spawn failed")
            )
            .is_err()
        );
        assert!(
            Subscription::subscribe_in(
                &empty,
                &mut failed,
                [RIGHT].into(),
                None,
                &[],
                PRIVATE,
                |_, _| panic!("unexpected launch")
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn simulations_never_open_a_portal_or_use_a_real_screen() {
        assert!(
            Subscription::start(
                &Timeline::default(),
                false,
                true,
                &mut StartTicket::default()
            )
            .is_err()
        );
        let current = Mutex::new(Weak::new());
        assert!(
            Subscription::subscribe(&current, BTreeSet::new(), None, PRIVATE, |_, _| panic!(
                "empty capture"
            ))
            .is_err()
        );
        assert!(
            Subscription::subscribe(
                &current,
                [LEFT].into(),
                None,
                PRIVATE,
                |_, _| anyhow::bail!("spawn failed")
            )
            .is_err()
        );
        assert!(current.lock().unwrap().upgrade().is_none());
    }

    fn preview_request(area: Area) -> Vec<Request> {
        vec![Request {
            area,
            feed: Feed::Preview,
            cells: None,
        }]
    }

    #[test]
    fn a_preview_alone_opens_and_closes_its_own_session() -> Result<()> {
        let (mut preview, mut worker) = Simulated::preview(FULL);
        assert_eq!(worker.preview_users(FULL), 1);
        worker.frame([9, 8, 7]);
        assert_eq!(preview.take_preview().unwrap().unwrap().rgb, vec![9, 8, 7]);
        assert!(preview.take_preview().unwrap().is_none());
        drop(preview);
        assert_eq!(worker.regions(), 0);
        assert!(worker.stopped());
        Ok(())
    }

    #[test]
    fn a_preview_shares_a_player_session_but_never_keeps_it_open() -> Result<()> {
        let current = Mutex::new(Weak::new());
        let mut worker = None;
        let player = Subscription::open(
            &current,
            &mut StartTicket::default(),
            test_requests([FULL].into(), None, &[]),
            PRIVATE,
            false,
            |samples, stopped| {
                worker = Some(Simulated { samples, stopped });
                Ok(())
            },
        )?;
        let mut worker = worker.unwrap();
        let mut preview = Subscription::open(
            &current,
            &mut StartTicket::default(),
            preview_request(FULL),
            PRIVATE,
            true,
            |_, _| panic!("a preview must reuse the player's share"),
        )?;
        assert_eq!(worker.preview_users(FULL), 1);
        worker.frame([4, 5, 6]);
        assert_eq!(preview.take_preview().unwrap().unwrap().rgb, vec![4, 5, 6]);
        drop(player);
        assert!(worker.stopped(), "the share closes with its last player");
        assert!(preview.take_preview().is_err());
        drop(preview);
        Ok(())
    }

    #[test]
    fn preview_does_not_steal_samples_or_hold_a_share_after_the_last_region_is_removed()
    -> Result<()> {
        let (mut player, mut worker) = Simulated::start_with(FULL, Some(Rate::FIVE));
        let current = Mutex::new(Arc::downgrade(&player.session));
        let mut preview = Subscription::open(
            &current,
            &mut StartTicket::default(),
            preview_request(LEFT),
            PRIVATE,
            true,
            |_, _| panic!("player already granted a share"),
        )?;
        assert_eq!(worker.samples.lock().unwrap().measurements(), 1);
        preview.preview_area(FULL)?;
        assert_eq!(worker.samples.lock().unwrap().measurements(), 1);
        worker.frame([12, 31, 73]);
        assert!(preview.take_preview().unwrap().is_some());
        player.set_areas(BTreeSet::new(), None);
        assert!(worker.stopped());
        assert_eq!(worker.regions(), 0);
        assert_eq!(preview.take_preview().unwrap_err(), CLOSED);
        Ok(())
    }

    #[test]
    fn a_player_closes_a_preview_only_share_and_starts_its_own() -> Result<()> {
        let current = Mutex::new(Weak::new());
        let mut first = None;
        let mut preview = Subscription::open(
            &current,
            &mut StartTicket::default(),
            preview_request(FULL),
            PRIVATE,
            true,
            |samples, stopped| {
                first = Some(Simulated { samples, stopped });
                Ok(())
            },
        )?;
        let mut worker = first.unwrap();
        let mut launched = false;
        let player = Subscription::open(
            &current,
            &mut StartTicket::default(),
            test_requests([FULL].into(), None, &[]),
            Policy {
                remember: true,
                stop_on_idle: false,
            },
            false,
            |samples, _| {
                let samples = samples.lock().unwrap();
                assert_eq!(samples.areas.len(), 1);
                assert_eq!(samples.areas[&FULL].preview_users(), 0);
                launched = true;
                Ok(())
            },
        )?;
        assert!(launched, "the player starts a share with its own policy");
        assert!(worker.stopped(), "the preview-only share closed");
        assert!(preview.take_preview().is_err());
        drop(player);
        Ok(())
    }

    #[test]
    fn a_preview_joins_a_player_share_without_changing_its_policy() -> Result<()> {
        let current = Mutex::new(Weak::new());
        let mut worker = None;
        let player = Subscription::open(
            &current,
            &mut StartTicket::default(),
            test_requests([FULL].into(), None, &[]),
            Policy {
                remember: true,
                stop_on_idle: false,
            },
            false,
            |samples, stopped| {
                worker = Some(Simulated { samples, stopped });
                Ok(())
            },
        )?;
        let mut worker = worker.unwrap();
        let mut preview = Subscription::open(
            &current,
            &mut StartTicket::default(),
            preview_request(FULL),
            PRIVATE,
            true,
            |_, _| panic!("a preview must reuse the player's share"),
        )?;
        assert_eq!(worker.preview_users(FULL), 1);
        worker.frame([1, 2, 3]);
        assert_eq!(preview.take_preview().unwrap().unwrap().rgb, vec![1, 2, 3]);
        drop(preview);
        assert!(!worker.stopped(), "the player's share stays open");
        drop(player);
        assert!(worker.stopped());
        Ok(())
    }
}
