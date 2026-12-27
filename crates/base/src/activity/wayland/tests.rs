use super::*;

#[test]
fn every_display_must_be_known_to_be_off() {
    for (states, expected) in [
        (vec![], None),
        (vec![None], None),
        (vec![Some(true), None], None),
        (vec![Some(true), Some(true)], Some(true)),
        (vec![Some(true), Some(false)], Some(false)),
        (vec![None, Some(false)], Some(false)),
    ] {
        assert_eq!(all_off(states.into_iter()), expected);
    }
}

#[test]
fn idle_timeout_starts_after_notification_and_resumes_on_any_active_seat() {
    let now = Instant::now();
    let since = now - Duration::from_secs(59);
    assert_eq!(idle_time(Some(since), now), Duration::from_secs(60));
    assert_eq!(idle_time(None, now), Duration::ZERO);
    let seats = [Some(since), None];
    assert_eq!(
        seats.into_iter().map(|s| idle_time(s, now)).min(),
        Some(Duration::ZERO)
    );
}

#[test]
fn umbriel_reads_only_power_for_enabled_outputs_and_requires_a_complete_reply() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
    };
    for (reply, expected) in [
        (
            r#"{"ok":[{"enabled":true,"powered":false},{"enabled":false,"powered":false}]}"#,
            Some(true),
        ),
        (
            r#"{"ok":[{"enabled":true,"powered":false},{"enabled":true,"powered":true}]}"#,
            Some(false),
        ),
        (r#"{"ok":[{"enabled":false,"powered":false}]}"#, None),
        (r#"{"ok":[{"enabled":true}]}"#, None),
        (r#"{"err":"unavailable"}"#, None),
        (r#"{"ok":[]}"#, None),
    ] {
        let (mut app, mut compositor) = UnixStream::pair().unwrap();
        writeln!(compositor, "{reply}").unwrap();
        assert_eq!(
            local::umbriel(&mut app, Instant::now() + Duration::from_secs(1)),
            expected
        );
        drop(app);
        let mut request = String::new();
        compositor.read_to_string(&mut request).unwrap();
        assert_eq!(request, "{\"cmd\":\"outputs\"}\n");
    }
    let (mut app, mut compositor) = UnixStream::pair().unwrap();
    compositor
        .write_all(br#"{"ok":[{"enabled":true,"powered":false}]}"#)
        .unwrap();
    assert_eq!(
        local::umbriel(&mut app, Instant::now() + Duration::from_millis(10)),
        None
    );
}

#[test]
fn drm_requires_unambiguous_connected_outputs_named_by_the_desktop() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let connector = |name: &str, status: &str, dpms: &str| {
        let path = dir.path().join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("status"), status).unwrap();
        fs::write(path.join("dpms"), dpms).unwrap();
    };
    let one = || local::drm(dir.path(), [Some("DP-1")].into_iter());
    let both = || local::drm(dir.path(), [Some("DP-1"), Some("eDP-1")].into_iter());
    connector("card1-DP-1", "connected\n", "Off\n");
    connector("card2-DP-1", "disconnected", "On");
    connector("card2-eDP-1", "connected", "On");
    assert_eq!(one(), Some(true));
    assert_eq!(both(), Some(false));
    connector("card2-eDP-1", "connected", "Standby");
    assert_eq!(both(), Some(true));
    connector("card2-eDP-1", "unknown", "Off");
    assert_eq!(both(), None);
    connector("card2-DP-1", "connected", "Off");
    assert_eq!(one(), None);
    assert_eq!(local::drm(dir.path(), [None].into_iter()), None);
}
