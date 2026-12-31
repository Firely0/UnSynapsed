use super::*;
use crate::chroma::{Inventory, Policy, api::Session, control::FOCUS_FRESH, testing};
use serde_json::json;
use std::sync::Arc;

fn setup() -> (Feed, Session, Session, Library) {
    let feed = Feed::default();
    feed.state().listening = true;
    let client = |title| {
        let client = Session::open(&feed, &testing::registration(title, "game")).unwrap();
        feed.state()
            .clients
            .get_mut(&client.id)
            .unwrap()
            .haptic_source = true;
        client
    };
    let a = client("Racer");
    let b = client("Quest");
    let cue = |title: &str, event: &str, priority, zones| Cue {
        title: title.into(),
        event: event.into(),
        priority,
        zones,
        gap_ms: 500,
        ..Default::default()
    };
    let temp = tempfile::tempdir().unwrap();
    let shelf = crate::simulation::with_library_root(temp.path(), || {
        let mut shelf = Library::open(Unit::new(0xf45, b"seat", 1)).unwrap();
        shelf
            .save(vec![
                cue("Racer", "Brake", 1, vec![Zone::UpperBack, Zone::LeftLeg]),
                cue("Racer", "@LeftWheel_Asphalt", 1, vec![Zone::LeftLeg]),
                cue("Racer", "Release", 0, vec![]),
                cue("Quest", "Heal_Haptic", 1, vec![Zone::RightLeg]),
                cue("Quest", "Hit", 3, vec![Zone::LowerBack]),
            ])
            .unwrap();
        shelf
    });
    (feed, a, b, shelf)
}

fn due(connection: &Connection, now: Instant) -> Pulse {
    let Work::Pulse(step) = connection.next(|| now) else {
        panic!("expected a pending zone");
    };
    step
}

fn event(session: &mut Session, name: &str) -> i32 {
    session.command("POST", "/chromasdk/event", &json!({"name":name}))["result"]
        .as_i64()
        .unwrap() as i32
}

#[test]
fn opt_in_is_specific_to_a_live_native_game_session_and_a_single_seat() {
    let (feed, mut a, mut b, library) = setup();
    let other = Session::open(&feed, &testing::registration("Racer", "game")).unwrap();
    let app = Session::open(&feed, &testing::registration("Racer", "application")).unwrap();
    let permit = Arc::new(());
    let request = |id| {
        feed.enroll(
            &library,
            BTreeSet::from([id]),
            true,
            Arc::downgrade(&permit),
        )
    };
    assert!(request(app.id).is_err());
    assert!(request(other.id).is_err());
    assert!(request(999).is_err());
    assert_eq!(event(&mut a, "Brake"), 1168);
    let route = request(a.id).unwrap();
    assert!(request(b.id).is_err());
    assert_eq!(event(&mut b, "Hit"), 1168);
    assert_eq!(event(&mut a, "Brake_Chroma"), 1168);
    assert_eq!(event(&mut a, "Other;fallback=Brake"), 1168);
    assert_eq!(event(&mut a, "Brake;hotkeys=Q"), 1168);
    assert!(matches!(route.next(Instant::now), Work::Waiting));
    assert_eq!(event(&mut a, "Brake"), 0);
    assert_eq!(event(&mut a, "Release"), 0);
    assert!(matches!(route.next(Instant::now), Work::Waiting));
    assert_eq!(event(&mut a, "Brake"), 0);
    a.close();
    assert!(matches!(route.next(Instant::now), Work::Closed));
    assert!(request(a.id).is_err());
    let current = request(b.id).unwrap();
    drop(route);
    assert_eq!(event(&mut b, "Heal_Haptic"), 0);
    assert_eq!(due(&current, Instant::now()).zone, Zone::RightLeg);
    drop(permit);
    assert!(matches!(current.next(Instant::now), Work::Closed));
}

#[test]
fn a_wheel_rgb_loop_cannot_extend_or_repeat_a_separate_user_cue() {
    let (feed, mut game, _other, library) = setup();
    let permit = Arc::new(());
    let connection = feed
        .enroll(
            &library,
            BTreeSet::from([game.id]),
            true,
            Arc::downgrade(&permit),
        )
        .unwrap();
    assert_eq!(event(&mut game, "@LeftWheel_Asphalt_Chroma"), 0);
    assert!(matches!(connection.next(Instant::now), Work::Waiting));
    assert_eq!(event(&mut game, "@LeftWheel_Asphalt"), 0);
    let now = Instant::now();
    let step = due(&connection, now);
    assert_eq!(step.zone, Zone::LeftLeg);
    assert!(connection.commit(step, Activity::Sent, || now));
    for seconds in [1, 6, 12] {
        let later = now + Duration::from_secs(seconds);
        assert!(matches!(connection.next(|| later), Work::Waiting));
        assert_eq!(feed.state().clients[&game.id].events.wheel_mask(), 63);
    }
}

#[test]
fn competing_registrations_and_repeated_events_never_queue_behind_a_takeover() {
    let (feed, a, b, library) = setup();
    let permit = Arc::new(());
    let route = feed
        .enroll(
            &library,
            BTreeSet::from([a.id, b.id]),
            true,
            Arc::downgrade(&permit),
        )
        .unwrap();
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let send = |id, name, ms| assert!(feed.state().haptic_event(id, name, at(ms)));
    let activity = || feed.haptic_status(library.unit()).unwrap().activity;
    send(a.id, "Brake", 0);
    let first = due(&route, at(0));
    send(a.id, "Brake", 15);
    assert_eq!(activity(), Activity::Duplicate);
    assert!(route.commit(first, Activity::Sent, || at(45)));
    assert!(!route.commit(first, Activity::Sent, || at(45)));
    send(b.id, "Heal_Haptic", 90);
    assert_eq!(activity(), Activity::Priority);
    send(b.id, "", 120);
    assert!(matches!(route.next(|| at(544)), Work::Waiting));
    let second = due(&route, at(545));
    assert_eq!(second.zone, Zone::LeftLeg);
    send(b.id, "Hit", 550);
    assert!(!route.commit(second, Activity::Sent, || at(555)));
    let third = due(&route, at(565));
    assert_eq!(third.zone, Zone::LowerBack);
    send(a.id, "Brake", 570);
    assert_eq!(activity(), Activity::Priority);
    assert!(route.commit(third, Activity::Sent, || at(580)));
    assert!(matches!(route.next(|| at(1700)), Work::Waiting));
}

#[test]
fn loss_of_focus_timeout_pause_and_shutdown_cancel_outstanding_steps() {
    let (feed, mut a, _b, library) = setup();
    let permit = Arc::new(());
    let request = |id| {
        feed.enroll(
            &library,
            BTreeSet::from([id]),
            false,
            Arc::downgrade(&permit),
        )
    };
    let route = request(a.id).unwrap();
    let focus = |s: &mut Session, v| {
        s.command("PUT", "/chromasdk/heartbeat", &json!({"foreground":v}));
    };
    assert_eq!(event(&mut a, "Brake"), 0);
    assert!(matches!(route.next(Instant::now), Work::Waiting));
    focus(&mut a, true);
    assert_eq!(event(&mut a, "Brake"), 0);
    let step = due(&route, Instant::now());
    focus(&mut a, false);
    focus(&mut a, true);
    assert!(!route.commit(step, Activity::Sent, Instant::now));
    assert!(matches!(route.next(Instant::now), Work::Waiting));
    let at = Instant::now();
    assert!(feed.state().haptic_event(a.id, "Brake", at));
    let step = due(&route, at);
    assert!(!route.commit(step, Activity::Sent, || {
        // The age includes waiting for another caller to finish.
        assert!(feed.0.try_lock().is_err());
        at + Duration::from_millis(251)
    }));
    assert_eq!(
        feed.haptic_status(library.unit()).unwrap().activity,
        Activity::Late
    );
    assert!(
        feed.state()
            .haptic_event(a.id, "Brake", at + Duration::from_secs(4))
    );
    assert_eq!(
        feed.haptic_status(library.unit()).unwrap().activity,
        Activity::Focus
    );
    feed.configure(
        Inventory::default(),
        &[(
            "Racer".into(),
            Policy {
                paused: true,
                ..Default::default()
            },
        )]
        .into(),
    );
    assert!(matches!(route.next(Instant::now), Work::Closed));
    assert!(request(a.id).is_err());
    feed.configure(Inventory::default(), &Default::default());
    let next = request(a.id).unwrap();
    assert!(matches!(
        next.next(|| Instant::now() + SESSION_LIMIT),
        Work::Closed
    ));
    feed.state().listening = false;
    assert!(matches!(next.next(Instant::now), Work::Closed));
}

#[test]
fn a_late_heartbeat_requires_a_new_event_even_when_unknown_focus_is_allowed() {
    for allow in [false, true] {
        let (feed, mut game, _b, library) = setup();
        let permit = Arc::new(());
        let route = feed
            .enroll(
                &library,
                BTreeSet::from([game.id]),
                allow,
                Arc::downgrade(&permit),
            )
            .unwrap();
        let focus = |s: &mut Session| {
            s.command("PUT", "/chromasdk/heartbeat", &json!({"foreground":true}));
        };
        let stale = || {
            feed.applications()
                .iter()
                .find(|app| app.title == "Racer")
                .unwrap()
                .haptic_focus_expired
        };
        focus(&mut game);
        assert_eq!(event(&mut game, "Brake"), 0);
        let step = due(&route, Instant::now());
        // The focus report expires while a pulse is being checked. A
        // renewal arrives before the worker can observe that interruption.
        {
            let mut state = feed.state();
            let client = state.clients.get_mut(&game.id).unwrap();
            let now = Instant::now();
            client.last_focus = Some(now - FOCUS_FRESH);
            assert!(!client.focus_expired(now - Duration::from_millis(1)));
            assert!(client.focus_expired(now));
        }
        assert!(stale());
        focus(&mut game);
        assert!(!stale());
        assert!(!route.commit(step, Activity::Sent, Instant::now));
        assert_eq!(
            feed.haptic_status(library.unit()).unwrap().activity,
            Activity::Stopped
        );
        assert!(matches!(route.next(Instant::now), Work::Waiting));
        assert_eq!(event(&mut game, "Brake"), 0);
        let next = due(&route, Instant::now());
        focus(&mut game);
        assert!(route.commit(next, Activity::Sent, Instant::now));
    }
}

#[test]
fn session_expiry_and_the_empty_native_event_stop_only_the_senders_haptics() {
    let (feed, mut a, _b, library) = setup();
    let permit = Arc::new(());
    let route = feed
        .enroll(
            &library,
            BTreeSet::from([a.id]),
            true,
            Arc::downgrade(&permit),
        )
        .unwrap();
    assert_eq!(event(&mut a, "@Idle_Blue"), 0);
    assert_eq!(event(&mut a, "Brake"), 0);
    let step = due(&route, Instant::now());
    assert_eq!(event(&mut a, ""), 0);
    assert!(!route.commit(step, Activity::Sent, Instant::now));
    assert!(feed.snapshot().active());
    assert_eq!(event(&mut a, "Brake"), 0);
    a.last -= Duration::from_secs(16);
    assert_eq!(event(&mut a, "Brake"), 1168);
    assert!(matches!(route.next(Instant::now), Work::Closed));
    assert!(!feed.snapshot().active());
}
