use super::*;

fn head(name: &str, x: i32) -> Head {
    Head {
        name: name.to_owned(),
        position: Some((x, 0)),
        enabled: Some(true),
        ..Default::default()
    }
}

#[test]
fn matches_one_active_panel_and_checks_raptor_identity() {
    let laptop = head("eDP-1", 0);
    let mut monitor = head("HDMI-A-1", 1920);
    monitor.make = "Razer".into();
    let id = ("HDMI-A-1".into(), [42; 128]);
    let selected = validate([&laptop, &monitor].into_iter(), None).unwrap();
    assert_eq!(selected.name, "eDP-1");
    assert!(monitor.matches(Some(&id)));
    assert!(!monitor.matches(Some(&("HDMI-A-2".into(), id.1))));
    assert!(!laptop.matches(Some(&id)));
    monitor.edid = Some([12; 128]);
    assert!(!monitor.matches(Some(&id)));
    monitor.edid = Some(id.1);
    assert!(validate([&monitor, &laptop].into_iter(), Some(&id)).is_ok());
    monitor.enabled = Some(false);
    assert!(validate([&monitor, &laptop].into_iter(), Some(&id)).is_err());
}
#[test]
fn rejects_clones_mirrors_disconnected_and_unknown_outputs() {
    let panel = head("eDP-1", 0);
    for other in [
        head("eDP-2", 1600),
        head("DP-2", 0),
        head("", 1600),
        head("eDP-1", 1200),
    ] {
        assert!(validate([&panel, &other].into_iter(), None).is_err());
    }
    let mut disabled = head("DP-1", 0);
    disabled.enabled = Some(false);
    assert!(validate([&panel, &disabled].into_iter(), None).is_ok());
    assert!(validate([&disabled].into_iter(), None).is_err());
    assert!(validate([&head("XWAYLAND0", 0)].into_iter(), None).is_err());
}
#[test]
fn fixed_rates_stay_at_current_resolution_and_require_unique_timings() {
    let active = Mode {
        size: (1920, 1080),
        refresh: 59940,
    };
    let fast = Mode {
        refresh: 240000,
        ..active
    };
    let mut modes = HashMap::from([
        (1, active),
        (2, fast),
        (
            3,
            Mode {
                size: (1366, 768),
                refresh: 120000,
            },
        ),
        (
            4,
            Mode {
                refresh: 0,
                ..active
            },
        ),
    ]);
    assert_eq!(
        timings(&modes, active).unwrap(),
        BTreeMap::from([(59940, 1), (240000, 2)])
    );
    modes.insert(5, fast);
    assert_eq!(timings(&modes, active).unwrap().len(), 1);
    assert!(timings(&modes, fast).is_err());
}
