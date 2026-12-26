//! Per-area demand. The legacy port mean and the spatial grid have separate
//! audiences and clocks, even when both cover exactly the same rectangle.
use super::{
    Area, Grid, Rate, Result, Rgb, Tile,
    detail::Footprints,
    frame::{self, Damage, FrameView, GridPlan},
};
use std::{sync::Arc, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Feed {
    Mean(Rate),
    Grid(Rate),
}

#[derive(Default)]
struct Interest {
    users: usize,
    requested: Option<Instant>,
}

/// One measurement satisfies all waiting readers for the same region,
/// including a slow port that shares its rectangle with a faster one.
#[derive(Default)]
struct Audience {
    slots: [Interest; Rate::ALL.len()],
    measured: Option<Instant>,
}

impl Audience {
    fn users(&self) -> usize {
        self.slots.iter().map(|i| i.users).sum()
    }

    fn request(&mut self, rate: Rate, now: Instant) -> Instant {
        let at = self.measured.map_or(now, |t| t + rate.interval());
        *self.slots[rate as usize].requested.get_or_insert(at)
    }

    fn release(&mut self, rate: Rate) {
        let i = &mut self.slots[rate as usize];
        i.users -= 1;
        if i.users == 0 {
            i.requested = None;
        }
        if self.users() == 0 {
            self.measured = None;
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.slots.iter().filter_map(|i| i.requested).min()
    }

    fn received(&mut self, now: Instant) {
        self.measured = Some(now);
        for i in &mut self.slots {
            i.requested = None;
        }
    }
}

#[derive(Default)]
pub(super) struct Region {
    mean: Audience,
    grids: Audience,
    pub(super) color: Option<Rgb>,
    pub(super) grid: Option<Arc<Grid>>,
    color_dirty: bool,
    grid_dirty: Damage,
    plan: Option<Box<GridPlan>>,
    quota: usize,
    pub(super) detail: Footprints,
}

impl Region {
    // Different rates share a single grid. A legacy area mean remains an
    // independent measurement, even when it covers that same rectangle.
    pub(super) fn measurements(&self) -> usize {
        usize::from(self.mean.users() > 0) + usize::from(self.grids.users() > 0)
    }

    fn mean_limit(&self) -> u32 {
        self.quota.isqrt().min(32) as u32
    }

    pub(super) fn resize(&mut self, quota: usize) {
        let old_limit = self.mean_limit();
        self.quota = quota;
        self.color_dirty |= self.mean.users() != 0 && old_limit != self.mean_limit();
        let changed = self.detail.configure(quota);
        let grid_budget = quota - self.detail.cost();
        if changed
            || self
                .plan
                .as_ref()
                .is_some_and(|plan| !plan.fits(grid_budget))
        {
            self.plan = None;
            self.grid_dirty = Damage::Full;
        }
    }

    pub(super) fn register(&mut self, feed: Feed, tiles: &[Tile], now: Instant) {
        match feed {
            Feed::Mean(rate) => {
                self.mean.slots[rate as usize].users += 1;
                self.color_dirty |= self.color.is_none();
            }
            Feed::Grid(rate) => {
                self.grids.slots[rate as usize].users += 1;
                self.detail.add(tiles);
                if self.grid.is_none() {
                    self.grid_dirty = Damage::Full;
                }
            }
        }
        self.request(feed, now);
    }

    /// Schedule from the actual last delivery, even if a permission
    /// prompt delayed the first frame until just before this poll.
    pub(super) fn request(&mut self, feed: Feed, now: Instant) -> Instant {
        match feed {
            Feed::Mean(rate) => self.mean.request(rate, now),
            Feed::Grid(rate) => self.grids.request(rate, now),
        }
    }

    /// Returns true when the last reader of this area has left.
    pub(super) fn release(&mut self, feed: Feed, tiles: &[Tile]) -> bool {
        match feed {
            Feed::Mean(rate) => self.mean.release(rate),
            Feed::Grid(rate) => {
                self.detail.remove(tiles);
                self.grids.release(rate);
            }
        }
        if self.mean.users() == 0 {
            self.color = None;
            self.color_dirty = false;
        }
        if self.grids.users() == 0 {
            self.grid = None;
            self.grid_dirty = Damage::Still;
            self.plan = None;
        }
        self.measurements() == 0
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.mean
            .deadline()
            .into_iter()
            .chain(self.grids.deadline())
            .min()
    }

    pub(super) fn pending(&self) -> bool {
        self.color_dirty || self.grid_dirty != Damage::Still
    }

    pub(super) fn sample(
        &mut self,
        area: Area,
        view: &FrameView<'_>,
        damage: Damage,
        now: Instant,
    ) -> Result<()> {
        let [w, h] = view.logical_size();
        let rect = frame::area_rect(area, w, h)?;
        if damage.affects(rect) {
            // A faster consumer can take a frame while a slower one still
            // needs its old cache invalidated at the next eligible delivery.
            self.color_dirty |= self.mean.users() != 0;
            if self.grids.users() != 0 {
                self.grid_dirty = self.grid_dirty.merge(damage);
            }
        }
        if self.mean.deadline().is_some_and(|at| now >= at) {
            if self.color_dirty {
                self.color = Some(view.sample(rect, self.mean_limit())?);
                self.color_dirty = false;
            }
            self.mean.received(now);
        }
        if self.grids.deadline().is_some_and(|at| now >= at) {
            let grid_budget = self.quota - self.detail.cost();
            let plan = self
                .plan
                .get_or_insert_with(|| Box::new(GridPlan::new(rect, grid_budget)));
            if plan.area != rect {
                **plan = GridPlan::new(rect, grid_budget);
                self.grid_dirty = Damage::Full;
            }
            if self.grid_dirty != Damage::Still {
                plan.update(&mut self.grid, self.grid_dirty, |x, y| view.rgb_at(x, y))?;
                self.detail.update(rect, view, self.grid_dirty)?;
                self.grid_dirty = Damage::Still;
            }
            self.grids.received(now);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn users(&self) -> usize {
        self.mean.users() + self.grids.users()
    }

    #[cfg(test)]
    pub(super) fn last_deadline(&self) -> Option<Instant> {
        self.grids
            .slots
            .iter()
            .chain(&self.mean.slots)
            .filter_map(|i| i.requested)
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screencast::{
        PRIVATE, Refresh, Simulated, Subscription,
        frame::{PixelFormat, Rect, Transform},
    };
    use std::{sync::Mutex, time::Duration};

    const FULL: Area = Area([0, 0, 100, 100]);
    const LEFT: Area = Area([0, 0, 50, 100]);
    const RIGHT: Area = Area([50, 0, 100, 100]);

    fn deliver(worker: &Simulated, at: Instant, damage: Damage, left: u8, right: u8) -> Result<()> {
        let data = [left, left, left, 255, right, right, right, 255];
        assert!(worker.samples.lock().unwrap().read_if_due(at, damage, || {
            FrameView::new(&data, 2, 1, 8, PixelFormat::Rgbx, Transform::Normal)
        })?);
        Ok(())
    }

    fn skip(worker: &Simulated, at: Instant, damage: Damage) -> Result<()> {
        assert!(!worker.samples.lock().unwrap().read_if_due(at, damage, || {
            panic!("a skipped delivery must not access mapped pixels")
        })?);
        Ok(())
    }

    #[test]
    fn combined_and_separate_port_areas_honor_their_requested_rate() -> Result<()> {
        let (mut user, worker) = Simulated::start(LEFT);
        let means = |pairs: &[(Area, Rate)]| {
            pairs
                .iter()
                .map(|&(area, rate)| super::super::Request {
                    area,
                    feed: Feed::Mean(rate),
                    cells: None,
                })
                .collect()
        };
        user.set_plan(means(&[(LEFT, Rate::Two), (RIGHT, Rate::Ten)]));
        let start = Instant::now() + Duration::from_secs(1);
        let mut at = start;
        for n in 0..=5u8 {
            if n > 0 {
                skip(&worker, at + Duration::from_millis(99), Damage::Full)?;
                at += Duration::from_millis(100);
            }
            deliver(&worker, at, Damage::Full, 10 + n, 20 + n)?;
            let [left, right] = user.means::<2>().unwrap().unwrap();
            assert_eq!(right, [20 + n; 3]);
            assert_eq!(left, [if n == 5 { 15 } else { 10 }; 3]);
        }
        user.set_plan(means(&[(LEFT, Rate::Ten), (LEFT, Rate::Two)]));
        assert_eq!(worker.samples.lock().unwrap().measurements(), 1);
        at += Duration::from_millis(100);
        deliver(&worker, at, Damage::Full, 55, 99)?;
        assert_eq!(user.means::<2>().unwrap().unwrap(), [[55; 3]; 2]);
        user.set_plan(means(&[(LEFT, Rate::Two)]));
        skip(&worker, at + Duration::from_millis(499), Damage::Full)?;
        deliver(
            &worker,
            at + Duration::from_millis(500),
            Damage::Still,
            77,
            99,
        )?;
        assert_eq!(user.means::<1>().unwrap().unwrap(), [[77; 3]]);
        Ok(())
    }

    #[test]
    fn only_delivery_before_first_poll_already_has_the_requested_mode() -> Result<()> {
        let (spatial, worker) = Simulated::start_with(FULL, Some(Rate::Five));
        let first = Instant::now();
        deliver(&worker, first, Damage::Still, 8, 72)?;
        let grid = spatial.grid().unwrap().unwrap();
        assert_eq!(grid.0[0], [8; 3]);
        assert_eq!(grid.0.last(), Some(&[72; 3]));
        assert!(worker.samples.lock().unwrap().areas[&FULL].color.is_none());
        let current = Mutex::new(Arc::downgrade(&spatial.session));
        let plain = Subscription::subscribe(&current, [FULL].into(), None, PRIVATE, |_, _| {
            panic!("second portal")
        })?;
        assert!(plain.read().unwrap().is_none());
        let due = Instant::now() + Rate::Two.interval();
        assert!(worker.samples.lock().unwrap().hint_due(due));
        assert!(
            !worker
                .samples
                .lock()
                .unwrap()
                .hint_due(due + Rate::Two.interval())
        );
        deliver(&worker, due, Damage::Still, 8, 72)?;
        assert_eq!(plain.read().unwrap().unwrap()[&FULL], [40; 3]);
        assert_eq!(grid.0, spatial.grid().unwrap().unwrap().0);
        Ok(())
    }

    #[test]
    fn the_last_fast_reader_releases_its_deadline_and_preserves_the_slow_one() -> Result<()> {
        let (slow, worker) = Simulated::start_with(FULL, Some(Rate::Two));
        let current = Mutex::new(Arc::downgrade(&slow.session));
        let first = Instant::now() + Duration::from_secs(20);
        deliver(&worker, first, Damage::Full, 3, 3)?;
        assert!(slow.grid().unwrap().is_some());
        let fast =
            Subscription::subscribe(&current, [FULL].into(), Some(Rate::Ten), PRIVATE, |_, _| {
                panic!("second portal")
            })?;
        assert_eq!(
            worker.samples.lock().unwrap().requested,
            Some(first + Rate::Ten.interval())
        );
        drop(fast);
        let due = first + Rate::Two.interval();
        assert_eq!(worker.samples.lock().unwrap().requested, Some(due));
        skip(&worker, due - Duration::from_millis(1), Damage::Full)?;
        deliver(&worker, due, Damage::Still, 42, 55)?;
        let updated = slow.grid().unwrap().unwrap();
        assert_eq!(updated.0[0], [42; 3]);
        assert_eq!(updated.0.last(), Some(&[55; 3]));
        Ok(())
    }

    #[test]
    fn stable_budget_counts_unique_modes_across_readers_damage_and_rate_changes() -> Result<()> {
        use std::cell::Cell;
        let (slow, worker) = Simulated::start_with(FULL, Some(Rate::Two));
        let current = Mutex::new(Arc::downgrade(&slow.session));
        let fast =
            Subscription::subscribe(&current, [FULL].into(), Some(Rate::Ten), PRIVATE, |_, _| {
                panic!("second portal")
            })?;
        let pixels: Vec<u8> = (0..160 * 120)
            .flat_map(|i| if i % 160 < 80 { [13; 4] } else { [89; 4] })
            .collect();
        let mut time = Instant::now();
        let mut frame = |damage, expected| -> Result<()> {
            time += Duration::from_secs(1);
            let reads = Cell::new(0usize);
            let view =
                FrameView::new(&pixels, 160, 120, 640, PixelFormat::Rgbx, Transform::Normal)?
                    .counted(&reads);
            assert!(
                worker
                    .samples
                    .lock()
                    .unwrap()
                    .read_if_due(time, damage, || Ok(view))?
            );
            assert_eq!(reads.get(), expected);
            assert!(reads.get() <= frame::MAX_POINTS);
            let grid = slow.grid().unwrap().unwrap();
            assert_eq!(grid.0[0], [13; 3]);
            assert_eq!(grid.0.last(), Some(&[89; 3]));
            Ok(())
        };
        frame(Damage::Full, 1920)?;
        drop(fast);
        frame(Damage::Still, 0)?;
        let mut means = Subscription::subscribe(&current, [FULL].into(), None, PRIVATE, |_, _| {
            panic!("second portal")
        })?;
        frame(Damage::Still, 960 + 1024)?;
        assert_eq!(means.read().unwrap().unwrap()[&FULL], [51; 3]);
        means.set_areas([LEFT, RIGHT].into(), None);
        frame(Damage::Still, 660 + 2 * 676)?;
        assert_eq!(means.read().unwrap().unwrap()[&LEFT], [13; 3]);
        let other = Subscription::subscribe(
            &current,
            [RIGHT].into(),
            Some(Rate::Five),
            PRIVATE,
            |_, _| panic!("second portal"),
        )?;
        frame(Damage::Full, 2 * 493 + 2 * 484)?;
        assert_eq!(means.read().unwrap().unwrap()[&RIGHT], [89; 3]);
        let unchanged = other.grid().unwrap().unwrap();
        assert!(unchanged.0.iter().all(|&v| v == [89; 3]));
        frame(
            Damage::Changed(Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 120,
            }),
            14 * 17 + 484,
        )?;
        assert!(Arc::ptr_eq(&unchanged, &other.grid().unwrap().unwrap()));
        means.set_areas([FULL, LEFT, RIGHT].into(), None);
        frame(Damage::Full, 2 * 390 + 3 * 400)?;
        drop(other);
        drop(means);
        // Going back to one area restores every original tap, even on a
        // repeated frame. Future unchanged frames touch no pixels at all.
        frame(Damage::Still, 1920)?;
        frame(Damage::Still, 0)?;
        Ok(())
    }

    #[test]
    fn over_capacity_registration_never_samples_another_area_or_removes_a_reader() -> Result<()> {
        let (first, worker) = Simulated::start_with(FULL, Some(Rate::Five));
        worker.frame([7; 3]);
        let initial = first.grid().unwrap().unwrap();
        let current = Mutex::new(Arc::downgrade(&first.session));
        let areas = (0..frame::MAX_POINTS)
            .map(|i| Area([(i % 100) as u8, (i / 100) as u8, 100, 100]))
            .collect();
        let excess = Subscription::subscribe(&current, areas, None, PRIVATE, |_, _| {
            panic!("second portal")
        });
        assert_eq!(excess.err().unwrap().to_string(), crate::screencast::REGION);
        let state = worker.samples.lock().unwrap();
        assert_eq!(state.areas.len(), 1);
        assert_eq!(state.areas[&FULL].quota, frame::MAX_POINTS);
        drop(state);
        assert!(Arc::ptr_eq(&initial, &first.grid().unwrap().unwrap()));
        Ok(())
    }

    #[test]
    fn delayed_first_frame_never_bursts_even_at_165_hz() -> Result<()> {
        for rate in [None, Some(Rate::Two), Some(Rate::Five), Some(Rate::Ten)] {
            let (user, worker) = Simulated::start_with(FULL, rate);
            let start = Instant::now() + Duration::from_secs(19);
            let interval = rate.unwrap_or_default().interval();
            let mut last = None;
            let mut reads = 0;
            for tick in 0..1650u64 {
                let at = start + Duration::from_nanos(tick * 1_000_000_000 / 165);
                if last.is_none_or(|prev| at.duration_since(prev) >= interval) {
                    deliver(&worker, at, Damage::Full, 12, 17)?;
                    last = Some(at);
                    reads += 1u64;
                } else {
                    skip(&worker, at, Damage::Still)?;
                }
                // More frequent polls must not move a deadline earlier.
                if rate.is_some() {
                    assert!(user.grid().unwrap().is_some());
                } else {
                    assert!(user.read().unwrap().is_some());
                }
            }
            assert!(reads > 15 && reads <= 10_000u64.div_ceil(interval.as_millis() as u64));
        }
        Ok(())
    }

    #[test]
    fn skipped_damage_reaches_the_slower_area_without_replacing_a_clean_grid() -> Result<()> {
        let (slow, worker) = Simulated::start_with(LEFT, Some(Rate::Two));
        let current = Mutex::new(Arc::downgrade(&slow.session));
        let fast = Subscription::subscribe(
            &current,
            [RIGHT].into(),
            Some(Rate::Ten),
            PRIVATE,
            |_, _| panic!("second portal"),
        )?;
        let first = Instant::now();
        deliver(&worker, first, Damage::Full, 11, 22)?;
        let left = slow.grid().unwrap().unwrap();
        let right = fast.grid().unwrap().unwrap();
        let changed = Damage::Changed(Rect {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        });
        skip(&worker, first + Duration::from_millis(5), changed)?;
        deliver(&worker, first + Rate::Ten.interval(), Damage::Still, 33, 44)?;
        assert!(Arc::ptr_eq(&right, &fast.grid().unwrap().unwrap()));
        assert!(Arc::ptr_eq(&left, &slow.grid().unwrap().unwrap()));
        deliver(&worker, first + Rate::Two.interval(), Damage::Still, 55, 66)?;
        assert_eq!(slow.grid().unwrap().unwrap().0[0], [55; 3]);
        assert!(Arc::ptr_eq(&right, &fast.grid().unwrap().unwrap()));
        Ok(())
    }

    #[test]
    fn static_colors_survive_an_ignored_hint_without_retries_or_retained_buffers() -> Result<()> {
        let (mut user, mut worker) = Simulated::start_with(FULL, Some(Rate::Ten));
        let first = Instant::now();
        deliver(&worker, first, Damage::Full, 15, 30)?;
        let snapshot = user.grid().unwrap().unwrap();
        skip(&worker, first + Duration::from_millis(1), Damage::Full)?;
        assert!(
            worker
                .samples
                .lock()
                .unwrap()
                .hint_due(first + Duration::from_secs(1))
        );
        // Only cached RGB survives silence, for as long as the player polls
        // and the share is authorized. Never retry a refused graph cycle.
        user.changed -= crate::screencast::FRAME_TIMEOUT * 2;
        for minutes in [1, 5, 60] {
            let now = first + Duration::from_secs(minutes * 60);
            assert!(!worker.samples.lock().unwrap().hint_due(now));
            assert!(Arc::ptr_eq(&snapshot, &user.grid().unwrap().unwrap()));
        }
        // The first returning frame can report no new damage. The skipped
        // update must still refresh this sample and preserve the old snapshot.
        deliver(
            &worker,
            first + Duration::from_secs(3601),
            Damage::Still,
            33,
            88,
        )?;
        assert_eq!(user.grid().unwrap().unwrap().0[0], [33; 3]);
        assert_eq!(snapshot.0[0], [15; 3]);
        drop(user);
        assert!(worker.stopped());
        assert!(worker.samples.lock().unwrap().areas.is_empty());
        Ok(())
    }

    #[test]
    fn a_final_skipped_update_waits_for_demand_and_only_suggests_one_cycle() -> Result<()> {
        let (user, worker) = Simulated::start(FULL);
        let first = Instant::now();
        let quiet = Rate::Two.interval();
        deliver(&worker, first, Damage::Full, 1, 1)?;
        skip(&worker, first + Duration::from_millis(1), Damage::Full)?;
        skip(&worker, first + Duration::from_millis(12), Damage::Still)?;
        let mut samples = worker.samples.lock().unwrap();
        assert!(!samples.hint_due(first + quiet));
        assert!(!samples.hint_due(first + 2 * quiet));
        assert!(matches!(samples.refresh, Refresh::AwaitingDemand));
        drop(samples);
        assert_eq!(user.read().unwrap().unwrap()[&FULL], [1; 3]);
        let at = Instant::now() + 3 * quiet;
        assert!(worker.samples.lock().unwrap().hint_due(at));
        assert!(!worker.samples.lock().unwrap().hint_due(at + quiet));
        deliver(&worker, at + 2 * quiet, Damage::Still, 21, 27)?;
        assert_eq!(user.read().unwrap().unwrap()[&FULL], [24; 3]);
        assert!(!worker.samples.lock().unwrap().hint_due(at + 3 * quiet));
        skip(
            &worker,
            at + 2 * quiet + Duration::from_millis(5),
            Damage::Full,
        )?;
        drop(user);
        assert!(!worker.samples.lock().unwrap().hint_due(at + 4 * quiet));
        Ok(())
    }
}
