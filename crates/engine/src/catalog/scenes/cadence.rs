//! Completed matrix transfers. A wake-up is not evidence of a submitted
//! image. Keep counts for one short window, scoped to the playing token.
//! No pixel values, device names, paths or persistent identifiers.
use super::*;

const WINDOW: Duration = Duration::from_secs(2);
const PERIOD: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Check {
    Profile,
    Layout,
}

impl Player {
    // These are hints to read early. No hint can defer a required check.
    // In particular, forced checks on replacement, dimming and wake still
    // validate profile, layout and every effect together before more rows.
    pub(super) fn early_check(&self, now: Instant, mixed: bool) -> Option<(Instant, Check)> {
        let age = now.duration_since(self.verified);
        let stream = self.stream.as_ref()?;
        let layout = stream.last_refresh()?;
        let layout_age = now.duration_since(layout);
        let interval = self.program.frame_interval();
        if age >= PERIOD
            || layout_age >= PERIOD
            || interval >= crate::live_effects::FRAME
            || self.scale != 100
            || self.key.0.is_none()
            || !self.direct_quick()
            || self.program.audio()
            || stream.reactive.is_some()
            || self.zones.is_empty()
            || !self.zones.values().all(|z| z.last.color == matrix::CUSTOM)
        {
            return None;
        }

        // When both clocks line up, move the profile check to the other
        // half of the period. Leave extra time for a second direct device.
        // The layout check and its ownership reads always stay together.
        let aligned = age.abs_diff(layout_age) < Duration::from_millis(180);
        let headroom = if mixed {
            (interval * 3).min(Duration::from_millis(140))
        } else {
            interval * 2
        };
        if mixed && layout_age > age && layout_age + headroom >= PERIOD {
            Some((layout, Check::Layout))
        } else if aligned && age >= PERIOD / 2 || age + headroom >= PERIOD {
            Some((self.verified, Check::Profile))
        } else {
            None
        }
    }
}

impl Bank {
    // One early check per tick, oldest first. Ordinary guards, full checks
    // after an overrun and failures follow the normal paths on every player.
    pub(super) fn next_check(&self, now: Instant) -> Option<(Output, Check)> {
        if !self.fast_matrix() {
            return None;
        }
        self.players
            .iter()
            .filter_map(|(&target, p)| {
                let (last, check) = p.early_check(now, self.players.len() > 1)?;
                Some((last, target, check))
            })
            .min_by_key(|&(last, _, _)| last)
            .map(|(_, target, check)| (target, check))
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameCounts {
    pub interval: Duration,
    pub elapsed: Duration,
    pub submitted: u32,
    pub skipped: u32,
    pub rows: u32,
    pub longest_gap: Duration,
    pub slow_ticks: u32,
    pub guards: Duration,
    pub profiles: u32,
    pub profile_time: Duration,
    pub layouts: u32,
    pub layout_time: Duration,
    pub ownership: u32,
    pub ownership_time: Duration,
}

impl FrameCounts {
    pub fn fps(self) -> f64 {
        if self.elapsed.is_zero() {
            return 0.;
        }
        f64::from(self.submitted) / self.elapsed.as_secs_f64()
    }

    pub fn diagnostic(self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        format!(
            "Matrix frames = {:.1} fps over {:.2} s, target interval {:.2} ms, submitted {}, skipped {}, rows {}, gaps of at least two intervals {}, longest {:.2} ms. Check times in ms = guards {:.2}, full profiles {} / {:.2}, layouts {} / {:.2}, ownership {} / {:.2}",
            self.fps(),
            self.elapsed.as_secs_f64(),
            ms(self.interval),
            self.submitted,
            self.skipped,
            self.rows,
            self.slow_ticks,
            ms(self.longest_gap),
            ms(self.guards),
            self.profiles,
            ms(self.profile_time),
            self.layouts,
            ms(self.layout_time),
            self.ownership,
            ms(self.ownership_time)
        )
    }
}

/// In-memory delivery only. Export only the anonymous counters.
#[derive(Clone, Copy)]
pub struct FrameTiming {
    pub pid: u16,
    pub arrival: Unit,
    pub token: u64,
    pub sampled: Instant,
    pub counts: FrameCounts,
}

#[derive(Default, Debug)]
pub(super) struct Rows {
    pub count: u32,
    pub layout: Option<Duration>,
    pub ownership: Option<Duration>,
}

pub(super) struct Cycle {
    pub at: Instant,
    pub interval: Duration,
    pub profile: Duration,
    pub full: bool,
    pub rows: Rows,
}

struct Window {
    token: u64,
    opened: Instant,
    last: Instant,
    counts: FrameCounts,
}

#[derive(Default)]
pub(super) struct Meter {
    current: Option<Window>,
    ready: Option<(Instant, FrameCounts)>,
}

impl Meter {
    pub fn clear(&mut self) {
        self.current = None;
        self.ready = None;
    }

    pub fn record(&mut self, pid: u16, token: u64, cycle: Cycle) {
        let Cycle {
            at,
            interval,
            profile,
            full,
            rows,
        } = cycle;
        if interval.is_zero() || token == 0 {
            self.clear();
            return;
        }
        let next = || Window {
            token,
            opened: at,
            last: at,
            counts: FrameCounts {
                interval,
                ..Default::default()
            },
        };
        if self.current.as_ref().is_some_and(|w| {
            w.token != token
                || w.counts.interval != interval
                || at.saturating_duration_since(w.last) > WINDOW * 2
        }) {
            self.clear();
        }
        let w = self.current.get_or_insert_with(next);
        let gap = at.saturating_duration_since(w.last);
        w.last = at;
        w.counts.longest_gap = w.counts.longest_gap.max(gap);
        w.counts.slow_ticks += u32::from(gap >= interval * 2);

        // Close on the next start. The last measured image and the gap
        // following it both belong to the completed interval.
        let elapsed = at.saturating_duration_since(w.opened);
        if elapsed >= WINDOW {
            w.counts.elapsed = elapsed;
            if frame_debug(pid) {
                eprintln!("[FRAME {pid:04X}] {}", w.counts.diagnostic());
            }
            self.ready = Some((at, w.counts));
            *w = next();
        }

        let counts = &mut w.counts;
        counts.submitted += u32::from(rows.count > 0);
        counts.skipped += u32::from(rows.count == 0);
        counts.rows += rows.count;
        if full {
            counts.profiles += 1;
            counts.profile_time += profile;
        } else {
            counts.guards += profile;
        }
        if let Some(cost) = rows.layout {
            counts.layouts += 1;
            counts.layout_time += cost;
        }
        if let Some(cost) = rows.ownership {
            counts.ownership += 1;
            counts.ownership_time += cost;
        }
    }

    fn take(&mut self, token: u64) -> Option<(Instant, FrameCounts)> {
        self.ready
            .take()
            .filter(|_| self.current.as_ref().is_some_and(|w| w.token == token))
    }

    #[cfg(test)]
    pub fn counts(&self) -> Option<FrameCounts> {
        self.current.as_ref().map(|w| w.counts)
    }
}

impl Bank {
    /// Pull new measurements only. A stopped or replaced player cannot
    /// contribute a cached reading to the next device.
    pub fn frame_timings(&mut self) -> impl Iterator<Item = FrameTiming> + '_ {
        self.players.values_mut().filter_map(|p| {
            let (sampled, counts) = p.stream.as_mut()?.timing.take(p.token)?;
            let arrival = p.arrival?;
            (p.game.is_none() && p.scale != 0 && same_arrival(p.link.pid, Some(arrival))).then_some(
                FrameTiming {
                    pid: p.link.pid,
                    arrival,
                    token: p.token,
                    sampled,
                    counts,
                },
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submitted_images_idle_ticks_and_periodic_checks_have_separate_totals() {
        let mut meter = Meter::default();
        let start = Instant::now();
        let cycle = |ms, rows, full| Cycle {
            at: start + Duration::from_millis(ms),
            interval: Duration::from_millis(100),
            profile: Duration::from_millis(if full { 6 } else { 2 }),
            full,
            rows: Rows {
                count: rows,
                layout: full.then_some(Duration::from_millis(11)),
                ownership: full.then_some(Duration::from_millis(4)),
            },
        };
        for n in 0..20 {
            if n != 8 {
                meter.record(
                    0x028d,
                    2,
                    cycle(n * 100, if n % 5 == 0 { 0 } else { 8 }, n == 11),
                );
            }
        }
        assert!(meter.take(2).is_none());
        meter.record(0x028d, 2, cycle(2000, 6, false));
        let (end, complete) = meter.take(2).unwrap();
        assert_eq!(end, start + WINDOW);
        assert_eq!(complete.fps(), 7.5);
        assert_eq!(complete.submitted, 15);
        assert_eq!(complete.skipped, 4);
        assert_eq!(complete.rows, 120);
        assert_eq!(complete.slow_ticks, 1);
        assert_eq!(complete.longest_gap, Duration::from_millis(200));
        assert_eq!(complete.guards, Duration::from_millis(36));
        assert_eq!(complete.profile_time, Duration::from_millis(6));
        assert_eq!(complete.layout_time, Duration::from_millis(11));
        assert_eq!(complete.ownership_time, Duration::from_millis(4));
        assert!(
            complete
                .diagnostic()
                .contains("submitted 15, skipped 4, rows 120")
        );
        assert_eq!(meter.counts().unwrap().rows, 6);
        assert!(meter.take(2).is_none());
    }

    #[test]
    fn mixed_layouts_count_real_rows_and_drop_stale_samples() -> Result<()> {
        let mut bank = Bank::default();
        let mut routes = BTreeMap::new();
        let mut expected = BTreeMap::new();
        for (pid, rows, cols, key) in [
            (0x0298, 6, 17, 0x61),
            (0x022b, 4, 6, 0x41),
            (0x02d7, 6, 22, 0x62),
        ] {
            let (mut player, state) = mode_tests::keyboard_player(pid, rows, cols, key)?;
            let unit = Unit::new(pid, b"keyboard", 1);
            player.arrival = Some(unit);
            routes.insert(pid, unit);
            expected.insert(pid, state);
            bank.players
                .insert(Output::Product(PRODUCTS[&pid].model), player);
        }
        assert_eq!(bank.players.len(), 3);
        with_device_lighting(Default::default(), || -> Result<()> {
            device_lighting_routes(routes.clone());
            bank.tick()?;
            bank.tick()?;
            for player in bank.players.values_mut() {
                let meter = &mut player.stream.as_mut().unwrap().timing;
                let c = meter.counts().unwrap();
                assert_eq!((c.submitted, c.skipped), (1, 1));
                let actual = expected[&player.link.pid]
                    .borrow()
                    .writes
                    .iter()
                    .filter(|w| w[1] == 3)
                    .count();
                assert_eq!(c.rows as usize, actual);
                assert!(c.rows >= 4);
                meter.current.as_mut().unwrap().opened -= WINDOW;
            }
            bank.tick()?;
            routes.insert(0x0298, Unit::new(0x0298, b"keyboard", 2));
            device_lighting_routes(routes);
            let ready = bank.frame_timings().collect::<Vec<_>>();
            assert_eq!(ready.len(), 2);
            assert!(
                ready
                    .iter()
                    .all(|sample| sample.pid != 0x0298 && sample.counts.skipped == 1)
            );
            assert_eq!(bank.frame_timings().count(), 0);
            Ok(())
        })
    }

    #[test]
    fn paused_replaced_and_retuned_players_discard_old_measurements() {
        let mut meter = Meter::default();
        let start = Instant::now();
        for (n, token, ms) in [(0, 1, 33), (2, 1, 33), (3, 2, 33), (4, 2, 50), (20, 2, 50)] {
            meter.record(
                0x028d,
                token,
                Cycle {
                    at: start + Duration::from_secs(n),
                    interval: Duration::from_millis(ms),
                    profile: Duration::ZERO,
                    full: false,
                    rows: Rows::default(),
                },
            );
            assert_eq!(meter.counts().unwrap().skipped, 1);
        }
        assert!(meter.take(2).is_none());
        meter.clear();
        assert!(meter.counts().is_none());
    }
}
