//! One nonpersistent Wayland ScreenCast session shared by live Ambient players.
//! Only the players own the session. A worker holds its own sample table and
//! cancellation receiver, so an old worker can never update a new session.
mod desktop;
mod frame;
mod pipewire;
mod portal;

use crate::studio::{Rgb, quick::Area};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const CLOSED: &str = "The desktop closed the session.";
const REGION: &str = "Could not read the selected screen region.";
const PORTAL: &str = "This desktop needs the ScreenCast portal";
const PIPEWIRE: &str = "Wayland Ambient requires PipeWire 0.3.50 or later.";
const DESKTOP: &str = "Wayland Ambient needs an unlocked, active desktop session with logind.";
const FRAME_TIMEOUT: Duration = Duration::from_secs(10);

type Outcome<T> = Result<T, &'static str>;
type Colors = BTreeMap<Area, Rgb>;

#[derive(Default)]
struct Region {
    users: usize,
    color: Option<Rgb>,
}

struct Samples {
    areas: BTreeMap<Area, Region>,
    requested: bool,
    received: bool,
    last_poll: Instant,
    failure: Option<&'static str>,
}

type Shared = Arc<Mutex<Samples>>;

impl Samples {
    fn new() -> Self {
        Self {
            areas: BTreeMap::new(),
            requested: true,
            received: false,
            last_poll: Instant::now(),
            failure: None,
        }
    }

    fn fail(&mut self, reason: &'static str) {
        self.failure.get_or_insert(reason);
        self.areas.clear();
        self.requested = false;
    }

    fn unregister(&mut self, area: &Area) {
        if let Some(region) = self.areas.get_mut(area) {
            region.users -= 1;
            if region.users == 0 {
                self.areas.remove(area);
            }
        }
    }

    fn sample(&mut self, view: &frame::FrameView<'_>) -> Result<()> {
        if !self.requested || self.failure.is_some() {
            return Ok(());
        }
        let [w, h] = view.logical_size();
        for (&area, region) in &mut self.areas {
            region.color = Some(view.mean_rect(frame::area_rect(area, w, h)?)?);
        }
        self.received = true;
        self.requested = false;
        Ok(())
    }
}

struct Session {
    samples: Shared,
    // Dropping the last player wakes the worker, even during a portal prompt.
    cancel: oneshot::Sender<()>,
}

static CURRENT: Mutex<Weak<Session>> = Mutex::new(Weak::new());

pub(crate) struct Subscription {
    session: Arc<Session>,
    areas: BTreeSet<Area>,
    changed: Instant,
}

impl Subscription {
    pub(crate) fn start(areas: BTreeSet<Area>) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT && crate::foreground::LINUX_SESSION.wayland,
            "{PORTAL}"
        );
        Self::subscribe(&CURRENT, areas, start_worker)
    }

    fn subscribe(
        current: &Mutex<Weak<Session>>,
        areas: BTreeSet<Area>,
        start: impl FnOnce(Shared, oneshot::Receiver<()>) -> Result<()>,
    ) -> Result<Self> {
        ensure!(!areas.is_empty(), "{REGION}");
        let mut current = current.lock().unwrap();
        let existing = current.upgrade().filter(|s| {
            let samples = s.samples.lock().unwrap();
            !s.cancel.is_closed() && samples.failure.is_none() && !samples.areas.is_empty()
        });
        let mut launch = None;
        let session = existing.unwrap_or_else(|| {
            let (cancel, stopped) = oneshot::channel();
            launch = Some(stopped);
            Arc::new(Session {
                samples: Arc::new(Mutex::new(Samples::new())),
                cancel,
            })
        });
        let mut user = Self {
            session,
            areas: BTreeSet::new(),
            changed: Instant::now(),
        };
        user.set_areas(areas);
        if let Some(stopped) = launch {
            start(Arc::clone(&user.session.samples), stopped)?;
            *current = Arc::downgrade(&user.session);
        }
        Ok(user)
    }

    pub(crate) fn set_areas(&mut self, areas: BTreeSet<Area>) {
        if self.areas == areas {
            return;
        }
        let mut samples = self.session.samples.lock().unwrap();
        if samples.failure.is_none() {
            for area in self.areas.difference(&areas) {
                samples.unregister(area);
            }
            for &area in areas.difference(&self.areas) {
                samples.areas.entry(area).or_default().users += 1;
            }
            samples.requested = true;
        }
        self.areas = areas;
        self.changed = Instant::now();
    }

    /// A frame is usable only when every selected area has a measured color.
    pub(crate) fn read(&self) -> Outcome<Option<Colors>> {
        let mut samples = self.session.samples.lock().unwrap();
        if self.session.cancel.is_closed() {
            samples.fail(CLOSED);
        }
        if let Some(reason) = samples.failure {
            return Err(reason);
        }
        samples.last_poll = Instant::now();
        samples.requested = true;
        let colors: Option<Colors> = self
            .areas
            .iter()
            .map(|a| Some((*a, samples.areas.get(a)?.color?)))
            .collect();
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
        self.set_areas(BTreeSet::new());
    }
}

fn start_worker(samples: Shared, mut stopped: oneshot::Receiver<()>) -> Result<()> {
    std::thread::Builder::new()
        .name("Wayland Ambient".into())
        .spawn(move || {
            let outcome = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| REGION)
                .and_then(|rt| rt.block_on(capture(&samples, &mut stopped)));
            if let Err(reason) = outcome {
                samples.lock().unwrap().fail(reason);
            }
        })
        .map_err(|_| anyhow::anyhow!("{REGION}"))?;
    Ok(())
}

async fn capture(samples: &Shared, stopped: &mut oneshot::Receiver<()>) -> Outcome<()> {
    kodecs_pipewire::load().map_err(|_| PIPEWIRE)?;
    let mut portal = None;
    let result = tokio::select! {
        biased;
        _ = stopped => Ok(()),
        _ = abandoned(samples) => Err(CLOSED),
        result = desktop::while_unlocked(async {
            let opened = tokio::time::timeout(Duration::from_secs(5), portal::Portal::open())
                .await.ok().and_then(Result::ok).ok_or(PORTAL)?;
            let active = portal.insert(opened);
            let (target, fd) = active.start_session().await?;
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
        let deadline = samples.lock().unwrap().last_poll + Duration::from_secs(3);
        if Instant::now() >= deadline {
            return;
        }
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
        let mut worker = None;
        let user = Subscription::subscribe(
            &Mutex::new(Weak::new()),
            [area].into(),
            |samples, stopped| {
                worker = Some(Self { samples, stopped });
                Ok(())
            },
        )
        .unwrap();
        (user, worker.unwrap())
    }

    pub(crate) fn frame(&self, rgb: Rgb) {
        let data = [rgb[0], rgb[1], rgb[2], 255];
        let frame = frame::FrameView::new(
            &data,
            1,
            1,
            4,
            frame::PixelFormat::Rgbx,
            frame::Transform::Normal,
        )
        .unwrap();
        self.samples.lock().unwrap().sample(&frame).unwrap();
    }

    pub(crate) fn fail(&self, reason: &'static str) {
        self.samples.lock().unwrap().fail(reason);
    }

    pub(crate) fn stopped(&mut self) -> bool {
        self.stopped.try_recv() == Err(oneshot::error::TryRecvError::Closed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FULL: Area = Area([0, 0, 100, 100]);
    const LEFT: Area = Area([0, 0, 50, 100]);
    const RIGHT: Area = Area([50, 0, 100, 100]);

    #[test]
    fn overlapping_consumers_share_a_single_session_and_only_keep_live_areas() -> Result<()> {
        let (mut first, mut worker) = Simulated::start(FULL);
        let current = Mutex::new(Arc::downgrade(&first.session));
        first.set_areas([FULL, LEFT].into());
        let second = Subscription::subscribe(&current, [FULL, RIGHT].into(), |_, _| {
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
        worker.samples.lock().unwrap().sample(&frame)?;
        let colors = first.read().unwrap().unwrap();
        assert_eq!(colors, [(FULL, [42, 45, 48]), (LEFT, [4, 5, 6])].into());
        assert_eq!(second.read().unwrap().unwrap()[&RIGHT], [80, 85, 90]);
        first.set_areas([LEFT].into());
        drop(first);
        assert!(!worker.stopped());
        {
            let samples = worker.samples.lock().unwrap();
            assert_eq!(samples.areas.len(), 2);
            assert!(!samples.areas.contains_key(&LEFT));
            assert_eq!(samples.areas[&FULL].users, 1);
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
            user.set_areas([area].into());
            assert_eq!(user.read(), Ok(None));
            worker.frame([x, 2, 3]);
            assert_eq!(user.read(), Ok(Some([(area, [x, 2, 3])].into())));
            assert_eq!(worker.samples.lock().unwrap().areas.len(), 1);
        }
        user.set_areas((0..100).map(|x| Area([x, 0, x + 1, 100])).collect());
        worker.frame([1, 2, 3]);
        assert_eq!(user.read().unwrap().unwrap().len(), 100);
    }

    #[test]
    fn stalled_new_region_does_not_end_another_players_static_frame() -> Result<()> {
        let (mut first, old) = Simulated::start(FULL);
        first.changed -= FRAME_TIMEOUT;
        assert_eq!(first.read(), Ok(None)); // Still choosing a monitor.
        old.frame([5, 6, 7]);
        let current = Mutex::new(Arc::downgrade(&first.session));
        let mut second =
            Subscription::subscribe(&current, [LEFT].into(), |_, _| panic!("second portal"))?;
        assert_eq!(second.read(), Ok(None));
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
        let retry = Subscription::subscribe(&current, [FULL].into(), |samples, stopped| {
            new = Some(Simulated { samples, stopped });
            Ok(())
        })?;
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
    fn simulations_never_open_a_portal_or_use_a_real_screen() {
        assert!(Subscription::start([FULL].into()).is_err());
        let current = Mutex::new(Weak::new());
        assert!(
            Subscription::subscribe(&current, BTreeSet::new(), |_, _| panic!("empty capture"))
                .is_err()
        );
        assert!(
            Subscription::subscribe(&current, [LEFT].into(), |_, _| anyhow::bail!(
                "spawn failed"
            ))
            .is_err()
        );
        assert!(current.lock().unwrap().upgrade().is_none());
    }
}
