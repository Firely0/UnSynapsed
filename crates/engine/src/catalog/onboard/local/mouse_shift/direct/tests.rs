use super::super::{Check, Inventory, KEY, Link, MouseInput, Unit, Watch};
use super::*;
use crate::pairing::{DOCK_PRO, HYPERPOLLING};
use std::sync::{Arc, mpsc};

const HYPERFLUX: u16 = 0xcf;

fn source(pid: u16) -> Source {
    let receiver = [DOCK_PRO, HYPERFLUX, HYPERPOLLING, 0xf1].contains(&pid);
    let slots = receiver.then(|| {
        Inventory::read(&mut crate::simulation::receiver(
            pid,
            [2, 1, 0, 0xe8, 0, 255, 255],
        ))
        .unwrap()
    });
    Source::identify(Unit::new(pid, b"test", 1), slots.as_ref())
        .unwrap()
        .with_direct_read(true)
}

fn keys(key: u8) -> [u8; 15] {
    MouseInput::request(|r| {
        assert_eq!(r[0], 4);
        assert_eq!(r[1..], [0; 15]);
        r[15] = key;
        Ok(16)
    })
    .unwrap()
}

#[test]
fn a_direct_read_requires_one_complete_private_input_report() {
    for id in [0, 1, 4, 5, 8, 9] {
        for len in [0, 1, 15, 16, 17, usize::MAX] {
            let result = MouseInput::request(|r| {
                assert_eq!(r[0], 4);
                r[0] = id;
                r[1] = KEY;
                Ok(len)
            });
            assert_eq!(result.is_ok(), id == 4 && len == 16);
        }
    }
    assert!(MouseInput::request(|_| anyhow::bail!("unsupported")).is_err());
    let mut s = SignalState::default();
    let now = Instant::now();
    assert_eq!(s.sample(&[KEY; 15], now, now, false), Err(Problem::Direct));
}

#[test]
fn direct_check_requires_idle_then_new_edges_on_the_selected_connection() -> anyhow::Result<()> {
    for pid in [0xe7, 0xe8, HYPERPOLLING, DOCK_PRO, HYPERFLUX, 0xf1] {
        let mouse = source(pid);
        let request = Instant::now();
        let mut s = SignalState::default();
        assert!(s.needs_read(false, request));
        s.sample(&keys(KEY), request, request, false).unwrap();
        assert!(!s.needs_read(false, request));
        assert_eq!(s.check(mouse, request, request), Check::ReleaseFirst);
        let mut t = request;
        for (key, expected) in [
            (KEY, Check::ReleaseFirst),
            (0, Check::Ready),
            (0x39, Check::Ready),
            (0x51, Check::Ready),
            (KEY, Check::Held),
            (KEY, Check::Held),
            (0, Check::Verified(mouse.link())),
        ] {
            t += INTERVAL;
            assert!(s.needs_read(false, t));
            s.sample(&keys(key), t, t, false).unwrap();
            assert_eq!(s.check(mouse, request, t), expected);
        }
        // The physical endpoint alone cannot opt an old link into polling.
        assert!(!s.needs_read(false, t));
        let passive = mouse.with_direct_read(false);
        assert!(!passive.matches(mouse.link()));
        assert_eq!(passive.for_link(mouse.link()), Some(mouse));
        let mut old = serde_json::to_value(mouse.link())?;
        old.as_object_mut().unwrap().remove("direct");
        assert_eq!(serde_json::from_value::<Link>(old)?, passive.link());
        assert!(
            source(if pid == 0xe7 { HYPERPOLLING } else { 0xe7 })
                .for_link(mouse.link())
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn a_stale_sample_or_a_late_release_never_authorizes_playback() {
    let mouse = source(0xe7);
    let t = Instant::now();
    let mut s = SignalState::default();
    s.sample(&keys(0), t, t, false).unwrap();
    assert_eq!(s.check(mouse, t, t), Check::Ready);
    s.sample(&keys(KEY), t, t, false).unwrap();
    s.sample(&keys(0), t, t, false).unwrap();
    // No released baseline after the prompt before the first down.
    assert_eq!(s.check(mouse, t, t), Check::Ready);
    let end = t + super::super::CHECK_TIME;
    assert!(!s.needs_read(false, end));
    assert_eq!(s.check(mouse, t, end), Check::Failed(Problem::Unchanged));
    let mut s = SignalState::default();
    s.sample(&keys(0), t, t, false).unwrap();
    s.check(mouse, t, t);
    s.sample(&keys(0), end - INTERVAL * 2, end - INTERVAL * 2, false)
        .unwrap();
    s.sample(&keys(KEY), end - INTERVAL, end - INTERVAL, false)
        .unwrap();
    s.sample(&keys(0), end - INTERVAL / 2, end, false).unwrap();
    assert_eq!(s.check(mouse, t, end), Check::Failed(Problem::NoRelease));

    let mut s = SignalState::default();
    s.sample(&keys(0), t, t, true).unwrap();
    s.sample(&keys(KEY), t, t, true).unwrap();
    assert_eq!(s.status(t), Status::Held);
    assert_eq!(s.status(t + FRESH), Status::Unavailable);
    assert_eq!(
        s.sample(&keys(KEY), t, t + FRESH, true),
        Err(Problem::Direct)
    );
}

#[test]
fn a_stalled_first_read_cannot_defer_keypad_startup_or_enable_a_late_hold() {
    let mouse = source(0xe7);
    let start = Instant::now();
    let end = start + super::super::CHECK_TIME;
    let mut state = SignalState::opening(mouse, start);
    assert_eq!(state.status(end - INTERVAL), Status::Opening);
    assert_eq!(state.status(end), Status::Unavailable);
    assert_eq!(state.check(mouse, end, end), Check::Failed(Problem::Direct));
    assert_eq!(
        state.sample(&keys(KEY), end, end, true),
        Err(Problem::Direct)
    );
    let expired = SignalState {
        valid_until: Some(start),
        ..Default::default()
    };
    assert_eq!(
        observe(
            true,
            || panic!("a late open must not trigger a request"),
            &Mutex::new(expired),
            &AtomicBool::new(false),
        ),
        Err(Problem::Direct)
    );
}

#[test]
fn link_becomes_available_only_after_the_test_reader_closes() {
    let mouse = source(0xe8);
    let signal = Arc::new(Mutex::new(SignalState::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let (closing, released) = mpsc::channel();
    let (finish, wait) = mpsc::channel();
    let (state, cancel) = (signal.clone(), stop.clone());
    let request = Instant::now();
    let timeout = Duration::from_secs(3);
    let worker = thread::spawn(move || {
        let _reader = Reader::begin(mouse).unwrap();
        let now = Instant::now();
        {
            let mut s = state.lock().unwrap();
            s.sample(&keys(0), now, now, false).unwrap();
            assert_eq!(s.check(mouse, request, now), Check::Ready);
            s.sample(&keys(0), now, now, false).unwrap();
            s.sample(&keys(KEY), now, now, false).unwrap();
        }
        observe(false, || Ok(keys(0)), &state, &cancel).unwrap();
        // Model a delayed close after the fresh release was observed.
        closing.send(()).unwrap();
        wait.recv_timeout(timeout).unwrap();
    });
    let watch = Watch {
        source: mouse,
        approved: false,
        signal,
        stop,
        worker: Some(worker),
    };
    released.recv_timeout(timeout).unwrap();
    assert_eq!(watch.check(request), Check::Held);
    assert!(Reader::begin(mouse).is_err());
    finish.send(()).unwrap();
    let deadline = Instant::now() + timeout;
    while !watch.worker.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert_eq!(watch.check(request), Check::Verified(mouse.link()));
    assert!(Reader::begin(mouse).is_ok());
}

#[test]
fn cancel_revokes_a_hold_without_waiting_for_a_stalled_input_request() {
    let mouse = source(0xeb);
    let signal = Arc::new(Mutex::new(SignalState::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let (start, started) = mpsc::channel();
    let (finish, wait) = mpsc::channel();
    let (done, ended) = mpsc::channel();
    let (state, cancel) = (signal.clone(), stop.clone());
    let worker = thread::spawn(move || {
        let reader = Reader::begin(mouse).unwrap();
        let result = observe(
            true,
            || {
                start.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                Ok(keys(KEY))
            },
            &state,
            &cancel,
        );
        drop(reader);
        done.send(result).unwrap();
    });
    started.recv_timeout(Duration::from_secs(3)).unwrap();
    let watch = Watch {
        source: mouse,
        approved: true,
        signal: signal.clone(),
        stop,
        worker: Some(worker),
    };
    let t = Instant::now();
    signal.lock().unwrap().snapshot(&keys(KEY), t).unwrap();
    let hold = watch.hold(mouse.link()).unwrap();
    assert!(hold.pressed(t));
    drop(watch);
    assert!(!hold.pressed(t));
    let retry = Watch::start(mouse, None);
    assert!(retry.worker.is_none());
    assert_eq!(retry.check(t), Check::Failed(Problem::Direct));
    finish.send(()).unwrap();
    assert_eq!(ended.recv_timeout(Duration::from_secs(3)).unwrap(), Ok(()));
    assert!(!hold.pressed(t));
    assert!(Reader::begin(mouse).is_ok());
}
