use std::time::{Duration, Instant};

/// A headset stand can invoke a saved shortcut after earlier actions for
/// the same sensor edge. Keep its original queue deadline and event time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePress {
    Key(PressTime),
    Stand(PressTime),
    /// A Control Pod burst starts at the first accepted turn.
    Brightness(PressTime),
}

impl DevicePress {
    pub fn at(self) -> PressTime {
        match self {
            Self::Key(at) | Self::Stand(at) | Self::Brightness(at) => at,
        }
    }

    fn lifetime(self) -> Duration {
        match self {
            Self::Key(_) => super::TRIGGER_LIFETIME,
            Self::Stand(_) => Duration::from_secs(2),
            Self::Brightness(_) => Duration::from_millis(300),
        }
    }

    fn within_limit(self, age: Duration) -> bool {
        if matches!(self, Self::Key(_)) {
            age < self.lifetime()
        } else {
            age <= self.lifetime()
        }
    }

    /// A delayed dial turn cannot restart the burst clock. A stand can wait
    /// behind other actions for its sensor edge, but must keep both its
    /// original deadline and the burst limit once it starts turning.
    pub fn brightness_deadline(self, previous: Option<Self>) -> Self {
        let now = PressTime::now();
        let burst = match self {
            Self::Stand(_) => Self::Brightness(now),
            _ => Self::Brightness(self.at()),
        };
        let stand = matches!(self, Self::Stand(_)).then_some(self);
        [stand, previous]
            .into_iter()
            .flatten()
            .fold(burst, |first, next| {
                let left = |p: Self| p.lifetime().saturating_sub(p.at().age_at(now));
                if left(next) < left(first) {
                    next
                } else {
                    first
                }
            })
    }
    pub fn fresh(self) -> bool {
        self.within_limit(self.at().elapsed())
    }

    /// Once dispatched, device reads can take longer than the queue
    /// deadline. Only time spent asleep can revoke the in-flight operation.
    #[cfg(target_os = "linux")]
    pub fn interrupted(self, now: PressTime) -> bool {
        let at = self.at();
        let awake = now.instant.saturating_duration_since(at.instant);
        !self.within_limit(at.age_at(now).saturating_sub(awake))
    }

    /// A delayed stand can supply the earlier queue deadline. Once its dial
    /// turn starts, it must also honor the shorter burst limit on suspend.
    #[cfg(target_os = "linux")]
    pub fn burst_interrupted(self, dispatched: PressTime, now: PressTime) -> bool {
        self.interrupted(now) || Self::Brightness(dispatched).interrupted(now)
    }
}

/// Keep the original monotonic instant for activation identity, ordering and
/// registration cutoffs. Deadlines must also include suspended time on Linux,
/// where we may receive no desktop sleep notification at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PressTime {
    instant: Instant,
    #[cfg(target_os = "linux")]
    boot: Option<Duration>,
}

impl PressTime {
    pub fn now() -> Self {
        // Sample boot first. A suspend between reads must count toward the deadline.
        Self {
            #[cfg(target_os = "linux")]
            boot: unsynapsed_base::power_events::boot_time(),
            instant: Instant::now(),
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn before_suspend(mut self, duration: Duration) -> Self {
        self.boot = self.boot.unwrap().checked_sub(duration);
        self
    }

    pub fn instant(self) -> Instant {
        self.instant
    }

    pub fn elapsed(self) -> Duration {
        self.age_at(Self::now())
    }

    pub fn age_at(self, now: Self) -> Duration {
        let elapsed = now.instant.saturating_duration_since(self.instant);
        // A missing or reversed boot clock cannot authorize a new action.
        // The native instant can also include time spent awaiting delivery.
        #[cfg(target_os = "linux")]
        let elapsed = match self.boot.zip(now.boot).and_then(|(a, b)| b.checked_sub(a)) {
            Some(boot) => elapsed.max(boot),
            None => Duration::MAX,
        };
        elapsed
    }
}

// Windows and macOS can recover when a shortcut was posted in native
// queues. On Linux only the listener can timestamp a press reliably.
#[cfg(any(not(target_os = "linux"), test, feature = "test-support"))]
impl From<Instant> for PressTime {
    fn from(instant: Instant) -> Self {
        Self {
            instant,
            #[cfg(target_os = "linux")]
            boot: unsynapsed_base::power_events::boot_time(),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::{Chord, Dispatch, Press, Registry, TRIGGER_LIFETIME};
    use super::*;

    #[test]
    fn deadlines_count_suspend_and_native_queue_time_without_adding_them_twice() {
        let start = PressTime {
            instant: Instant::now(),
            boot: Some(Duration::from_secs(5)),
        };
        let later = |awake, total| PressTime {
            instant: start.instant + Duration::from_millis(awake),
            boot: Some(start.boot.unwrap() + Duration::from_millis(total)),
        };
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let press = Press {
            key,
            at: start,
            window: Some(42),
        };
        assert!(press.fresh(later(200, 249)));
        assert!(!press.fresh(later(1, 250)));
        assert!(!press.fresh(later(250, 1)));
        assert_eq!(start.age_at(later(250, 250)), TRIGGER_LIFETIME);
        assert_eq!(start.age_at(later(4, 120_000)), Duration::from_secs(120));
        let key = DevicePress::Key(start);
        let stand = DevicePress::Stand(start);
        let brightness = DevicePress::Brightness(start);
        assert!(brightness.within_limit(Duration::from_millis(300)));
        assert!(!brightness.within_limit(Duration::from_millis(301)));
        assert!(!key.within_limit(TRIGGER_LIFETIME));
        assert!(stand.within_limit(Duration::from_secs(2)));
        assert!(!stand.within_limit(Duration::from_millis(2_001)));
        assert!(!key.interrupted(later(2_000, 2_000)));
        assert!(key.interrupted(later(2_000, 2_250)));
        assert!(!stand.interrupted(later(2_000, 2_250)));
        assert!(stand.interrupted(later(2_000, 4_001)));
        let dispatched = later(1_850, 1_850);
        assert!(!stand.burst_interrupted(dispatched, later(5_000, 5_300)));
        assert!(!stand.interrupted(later(5_000, 5_700)));
        assert!(stand.burst_interrupted(dispatched, later(5_000, 5_700)));
        // A regular burst also counts a suspension in the worker queue.
        assert!(brightness.burst_interrupted(later(10, 210), later(500, 801)));
        let missing = PressTime {
            boot: None,
            ..start
        };
        assert!(!press.fresh(missing));
        assert!(key.interrupted(missing));
        assert_eq!(missing.age_at(start), Duration::MAX);
        assert!(!press.fresh(PressTime {
            boot: Some(Duration::ZERO),
            ..start
        }));
    }

    #[test]
    fn a_press_queued_across_suspend_can_only_stop_the_matching_active_action() {
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let mut registry = Registry {
            input: Some(rx),
            ..Default::default()
        };
        let key = Chord {
            usage: 104,
            mods: 0,
        };
        let other = Chord { mods: 1, ..key };
        let fresh = PressTime::now();
        let old = fresh.before_suspend(Duration::from_secs(3));
        let pending = Press {
            key,
            at: old,
            window: Some(42),
        };
        assert!(!pending.fresh(fresh));
        tx.send(pending).unwrap();
        assert!(registry.poll_or_stop(None).is_none());
        tx.send(pending).unwrap();
        assert!(
            registry
                .poll_or_stop(Some((other, fresh.instant())))
                .is_none()
        );
        tx.send(pending).unwrap();
        tx.send(Press {
            key: other,
            at: PressTime::now(),
            ..pending
        })
        .unwrap();
        assert!(matches!(
            registry.poll_or_stop(Some((key, fresh.instant()))),
            Some(Dispatch::Stop)
        ));
        assert_eq!(registry.poll(), Some(other));
    }
}
