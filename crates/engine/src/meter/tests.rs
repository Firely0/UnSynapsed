//! A synthetic source and clock. Never enumerate or capture OS endpoints.
use super::*;

thread_local! {
    static SIMULATED: std::cell::RefCell<Weak<State>> = const { std::cell::RefCell::new(Weak::new()) };
}

pub(super) fn simulated() -> Option<Arc<State>> {
    SIMULATED.with_borrow(Weak::upgrade)
}

impl Session {
    /// A fake source for a single synchronous player test. Never enters
    /// the application-wide slot or opens an endpoint.
    pub(crate) fn during<R>(&self, callback: impl FnOnce() -> R) -> R {
        struct Reset(Weak<State>);
        impl Drop for Reset {
            fn drop(&mut self) {
                SIMULATED.set(std::mem::take(&mut self.0));
            }
        }
        let _reset = Reset(SIMULATED.replace(Arc::downgrade(&self.0)));
        callback()
    }
}

fn sample(at: Instant, sounding: bool) -> Reading {
    Reading {
        at,
        peak: if sounding { 0.75 } else { 0.0 },
        rms: if sounding { 0.5 } else { 0.0 },
        bands: if sounding { [36; 32] } else { [0; 32] },
    }
}

fn ready() -> Status {
    Status::Live {
        signal: Signal::synthetic(Mode::Spectrum, 0.75, [30; 32]),
        sounding: true,
    }
}

fn open_network() -> Result<Meter> {
    Selection::current().open_network()
}

#[test]
fn queued_lan_colors_can_never_follow_a_new_source_or_a_later_grant() -> Result<()> {
    let absent = Selection::current();
    let first = Session::simulated(ready());
    let private = first.during(Selection::current);
    assert_eq!(private.check_network().unwrap_err().to_string(), PRIVATE);
    drop(first);
    let second = Session::simulated(ready());
    second.0.lock().unwrap().network = true;
    let queued = second.during(Selection::current);
    queued.check_network()?;
    assert_eq!(queued.open_network()?.peak()?, 0.75);
    second.update(false);
    let fresh = Session::simulated(ready());
    fresh.0.lock().unwrap().network = true;
    fresh.during(|| {
        for old in [absent, private, queued] {
            assert!(old.check_network().is_err() && old.open_network().is_err());
        }
        assert!(open_network().is_ok());
    });
    Ok(())
}

#[test]
fn users_must_start_a_fresh_run_before_any_effect_can_join() -> Result<()> {
    assert!(Session::start([1; 32], Mode::Peak, false).is_err());
    assert!(open().is_err());
    assert!(open_network().is_err());
    let granted = Session::simulated(Status::Opening);
    assert!(Meter::join(&granted.0, false).is_err());
    granted.0.lock().unwrap().status = ready();
    let mut first = granted.during(open)?;
    assert_eq!(
        first.check_network_frame().unwrap_err().to_string(),
        PRIVATE
    );
    assert!(granted.during(open_network).is_err());
    granted.0.lock().unwrap().network = true;
    let mut second = granted.during(open_network)?;
    assert!(open().is_err() && open_network().is_err());
    assert_eq!(first.frame()?, second.frame()?);
    assert_eq!(first.peak()?, 0.75);
    granted.0.lock().unwrap().status = Status::Live {
        signal: Signal::default(),
        sounding: false,
    };
    assert!(Meter::join(&granted.0, false).is_err());
    assert_eq!(first.peak()?, 0.);
    second.check_network_frame()?;
    assert!(granted.update(false).ended());
    assert!(second.check_network_frame().is_err());
    assert!(granted.update(true).ended());
    assert!(first.frame().is_err() && second.frame().is_err());

    let fresh = Session::simulated(ready());
    assert!(Meter::join(&fresh.0, true).is_err());
    let mut next = Meter::join(&fresh.0, false)?;
    assert!(first.frame().is_err());
    assert_eq!(next.peak()?, 0.75);
    drop(fresh);
    assert!(next.frame().is_err());
    Ok(())
}

#[test]
fn late_frames_cannot_resume_after_close_stale_output_or_stale_approval() {
    let now = Instant::now();
    for delayed in [false, true] {
        let mut current = Current {
            heartbeat: now,
            impacts_from: now,
            published: now,
            network: false,
            status: ready(),
        };
        let late = now + HEARTBEAT;
        if delayed {
            current.heartbeat = late;
        } else {
            current.published = late;
        }
        assert!(current.check(late).ended());
        assert!(!current.publish(late, ready()));
        assert!(current.status.ended());
    }
    let run = Session::simulated(ready());
    let owner = run.0.clone();
    drop(run);
    assert!(!owner.lock().unwrap().publish(Instant::now(), ready()));
}

#[test]
fn delayed_approval_lock_and_suspend_never_open_or_rearm_a_monitor() {
    use std::cell::Cell;
    for visible in [true, false] {
        let session = Session::simulated(Status::Opening);
        session.update(visible);
        let monitor = Monitor::new(Mode::Peak, Instant::now());
        monitor.follow(
            &Arc::downgrade(&session.0),
            || !visible,
            || {
                panic!("opened without permission");
                #[allow(unreachable_code)]
                Ok(|| Ok(None))
            },
        );
        assert_eq!(
            session.update(true),
            Status::Ended(if visible { LOCKED } else { STOPPED })
        );
    }
    let session = Session::simulated(Status::Opening);
    let allowed = Cell::new(true);
    let reads = Cell::new(0);
    let monitor = Monitor::new(Mode::Peak, Instant::now());
    monitor.follow(
        &Arc::downgrade(&session.0),
        || allowed.get(),
        || {
            Ok(|| {
                reads.set(reads.get() + 1);
                allowed.set(false);
                Ok(Some(sample(Instant::now(), true)))
            })
        },
    );
    allowed.set(true);
    assert_eq!(reads.get(), 1);
    assert_eq!(session.update(true), Status::Ended(LOCKED));
    assert!(session.during(open).is_err());
}

#[test]
fn silence_ends_the_subscription_and_never_replays_a_previous_peak() {
    let now = Instant::now();
    let mut monitor = Monitor::new(Mode::Desk, now);
    let listen = |monitor: &mut Monitor, dt: u64, loud: bool| {
        let time = now + Duration::from_millis(dt);
        monitor.update(time, Ok(Some(sample(time, loud))))
    };
    assert_eq!(monitor.update(now, Ok(None)), Status::Opening);
    assert!(listen(&mut monitor, 100, false).frame(true).is_err());
    let signal = listen(&mut monitor, 500, true).frame(true).unwrap();
    assert_eq!(signal.mode(), Mode::Desk);
    assert_eq!(signal.bars(), [36; 32]);
    assert_eq!(
        listen(&mut monitor, 680, false)
            .frame(false)
            .unwrap()
            .bars(),
        [0; 32]
    );
    assert!(!listen(&mut monitor, 5_499, false).ended());
    assert_eq!(listen(&mut monitor, 5_500, false), Status::Ended(QUIET));

    let mut silent = Monitor::new(Mode::Peak, now);
    assert_eq!(listen(&mut silent, 30_000, false), Status::Ended(QUIET));
}

#[test]
fn a_missing_output_invalid_timestamp_or_stalled_reader_ends_playback() {
    let now = Instant::now();
    let mut monitor = Monitor::new(Mode::Peak, now);
    assert!(monitor.update(now + STARTUP, Ok(None)).ended());
    for input in [
        Err(anyhow::anyhow!("gone")),
        Ok(None),
        Ok(Some(sample(now, true))),
        Ok(Some(sample(now + STALE + SAMPLE, true))),
    ] {
        let mut monitor = Monitor::new(Mode::Peak, now);
        assert!(!monitor.update(now, Ok(Some(sample(now, true)))).ended());
        assert_eq!(monitor.update(now + STALE, input), Status::Ended(MISSING));
    }
}
