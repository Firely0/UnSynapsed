use super::panel::{direction, entry_status, sync_gaming_choices};
use super::*;
use crate::{catalog::PRODUCTS, i18n::uppercase};

#[test]
fn only_saved_endpoint_keys_in_the_enabled_direction_and_mode_are_requested() {
    let entry = |id, hs80| Entry {
        key: [id; 32],
        label: "Headset".into(),
        pid: None,
        hs80,
    };
    let mut normal = Rules {
        enabled: false,
        order: vec![entry(1, true), entry(2, true), entry(3, false)],
    };
    let mut gaming = Rules {
        enabled: false,
        order: vec![entry(2, true)],
    };
    let requested = |normal: &Rules, gaming: &Rules, active| {
        selected_receivers(&ModeRules {
            normal,
            gaming,
            active,
            keep: false,
        })
    };
    assert!(requested(&normal, &gaming, None).is_empty());
    gaming.enabled = true;
    assert!(requested(&normal, &gaming, None).is_empty());
    assert!(requested(&normal, &gaming, Some(false)).is_empty());
    assert_eq!(
        requested(&normal, &gaming, Some(true)),
        BTreeSet::from([[2; 32]])
    );
    normal.enabled = true;
    assert_eq!(
        requested(&normal, &gaming, Some(false)),
        BTreeSet::from([[1; 32], [2; 32], [3; 32]])
    );
    assert!(requested(&normal, &gaming, None).is_empty());
}

#[test]
fn closing_or_changing_settings_revokes_work_and_discards_late_replies() {
    let ctx = Context::default();
    for exit in [false, true] {
        let mut app = App::workspace(&ctx);
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        app.automatic_audio.playback.pending = Some(Pending {
            write: true,
            manual: false,
            guarded: true,
            links: Vec::new(),
            mode: None,
            cancelled: Arc::clone(&cancelled),
            mode_cancelled: std::cell::Cell::new(false),
            reply: rx,
        });
        if exit {
            app.request_exit(&ctx);
        } else {
            let mut settings = Settings::default();
            settings.playback.enabled = true;
            app.automatic_audio
                .reset_policy(&Settings::default(), &settings);
        }
        assert!(cancelled.load(Ordering::Acquire));
        tx.send(Err("late response".into())).unwrap();
        let playback = &mut app.automatic_audio.playback;
        assert!(!playback.poll(&ctx));
        assert!(playback.pending.is_none() && playback.error.is_none());
    }
}

fn link_sample(pid: u16, at: Instant, online: bool) -> LinkSample {
    LinkSample {
        unit: Unit::new(pid, b"receiver", 1),
        at,
        online,
        refreshing: false,
    }
}

#[test]
fn reusing_one_link_read_does_not_count_as_two_observations() {
    use crate::catalog::levels::outputs::Output;
    let list = List {
        active: [1; 32],
        available: vec![
            Output {
                key: [1; 32],
                label: "Speakers".into(),
                pid: None,
                blade: None,
            },
            Output {
                key: [2; 32],
                label: "Headset".into(),
                pid: Some(0x568),
                blade: None,
            },
        ],
    };
    let normal = Rules {
        enabled: true,
        order: vec![Entry::from(&list.available[1])],
    };
    let mode = ModeRules {
        normal: &normal,
        gaming: &Rules::default(),
        keep: false,
        active: None,
    };
    let mut state = Direction {
        list: Some(list),
        ..Direction::default()
    };
    let first = Instant::now();
    for i in 0..3 {
        assert!(
            state
                .decision(&mode, first + INTERVAL * i, |pid| Some(link_sample(
                    pid, first, true
                )))
                .is_none()
        );
    }
    let fresh = first + INTERVAL * 3;
    assert!(
        state
            .decision(&mode, fresh, |pid| Some(LinkSample {
                refreshing: true,
                ..link_sample(pid, fresh, true)
            }))
            .is_none()
    );
    assert!(
        state
            .decision(&mode, fresh, |pid| Some(link_sample(pid, fresh, true)))
            .is_some()
    );
}

#[test]
fn two_receivers_can_refresh_on_different_scans_without_reusing_a_sample() {
    use crate::catalog::levels::outputs::Output;
    let output = |id, pid| Output {
        key: [id; 32],
        label: format!("Device {id}"),
        pid,
        blade: None,
    };
    let list = List {
        active: [1; 32],
        available: vec![
            output(1, None),
            output(2, Some(0x568)),
            output(3, Some(0x574)),
        ],
    };
    let normal = Rules {
        enabled: true,
        order: list.available[1..].iter().map(Entry::from).collect(),
    };
    let mode = ModeRules {
        normal: &normal,
        gaming: &Rules::default(),
        keep: false,
        active: None,
    };
    let mut state = Direction {
        list: Some(list),
        ..Direction::default()
    };
    let scan = |state: &mut Direction, now, a, b| {
        state.decision(&mode, now, |pid| match pid {
            0x568 => Some(link_sample(pid, a, false)),
            0x574 => Some(link_sample(pid, b, true)),
            _ => unreachable!(),
        })
    };
    // Reproduce the worker completing one presence request per scan.
    let first = Instant::now();
    let second = first + INTERVAL;
    let third = second + INTERVAL;
    assert!(scan(&mut state, first, first, first).is_none());
    assert!(scan(&mut state, second, second, first).is_none());
    assert!(scan(&mut state, third, second, first).is_none());
    let fourth = third + INTERVAL;
    let Some(Request::Select(_, links)) = scan(&mut state, fourth, second, fourth) else {
        panic!("expected the second receiver");
    };
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].unit.pid, 0x568);
    assert!(!links[0].online);
    assert_eq!(links[1].unit.pid, 0x574);
    assert!(links[1].online);
}

#[test]
fn pending_audio_switch_tracks_presence_even_when_os_endpoints_are_unchanged() {
    let ctx = Context::default();
    let at = Instant::now();
    let first = link_sample(0x568, at, false);
    let second = link_sample(0x574, at, true);
    let normal = Rules {
        enabled: true,
        order: vec![Entry {
            key: [1; 32],
            label: "Headset".into(),
            pid: Some(second.unit.pid),
            hs80: false,
        }],
    };
    let replacement = LinkSample {
        unit: Unit::new(0x574, b"other", 2),
        ..second
    };
    for (a, b, revoke) in [
        (Some(first), Some(second), false),
        (
            Some(LinkSample {
                online: true,
                ..first
            }),
            Some(second),
            true,
        ),
        (
            Some(first),
            Some(LinkSample {
                online: false,
                ..second
            }),
            true,
        ),
        (Some(first), None, true),
        (Some(first), Some(replacement), true),
    ] {
        let (_tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut state = Direction {
            pending: Some(Pending {
                write: true,
                manual: false,
                guarded: true,
                links: vec![first, second],
                mode: None,
                cancelled: Arc::clone(&cancelled),
                mode_cancelled: std::cell::Cell::new(false),
                reply: rx,
            }),
            ..Direction::default()
        };
        state.tick(
            &ctx,
            Flow::Playback,
            ModeRules {
                normal: &normal,
                gaming: &Rules::default(),
                keep: false,
                active: None,
            },
            false,
            true,
            |pid| match pid {
                0x568 => a,
                0x574 => b,
                _ => unreachable!(),
            },
        );
        assert_eq!(cancelled.load(Ordering::Acquire), revoke);
    }
}

#[test]
fn audio_edits_from_numbered_windows_survive_reopening_on_the_primary_only() {
    let ctx = Context::default();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&first);
    let mut peer = App::workspace(&ctx);
    peer.test_desktop(&second);
    peer.devices.current = Some((Unit::new(0x568, b"second", 1), 2));
    app.lend_audio_editor(&mut peer);
    let settings = peer.automatic_audio.editor.as_mut().unwrap();
    settings.playback.enabled = true;
    settings.playback.order.push(Entry {
        key: [2; 32],
        label: "Desk".into(),
        pid: None,
        hs80: false,
    });
    let expected = settings.clone();
    app.reclaim_audio_editor(&mut peer);
    assert!(!second.path().join("desktop.json").exists());
    assert!(peer.automatic_audio.editor.is_none());
    app.test_desktop(&first);
    assert_eq!(&expected, app.automatic_audio_settings());
}

#[test]
fn automatic_audio_card_is_on_audio_preferences() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    assert!(app.automatic_audio.visible.is_none());
    crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
        app.hardware_page(ui);
    });
    assert!(app.automatic_audio.visible.is_none());
    crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
        app.device_preferences(ui);
    });
    assert!(app.automatic_audio.visible.is_none());
    crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
        app.audio_preferences(ui);
    });
    assert!(app.automatic_audio.visible.is_some());
}

#[test]
fn automatic_audio_normal_and_gaming_sections_are_separate_cards() {
    let ctx = Context::default();
    crate::ui::style::configure(&ctx);
    let mut app = App::workspace(&ctx);
    let saved = app.automatic_audio_settings().clone();
    let frame = crate::ui::offscreen_frame(
        &ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 800.))),
            ..Default::default()
        },
        |ui| app.automatic_audio_card(ui),
    );
    let label = |expected: &str| {
        frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == expected => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {expected}"))
    };
    let normal = label(&uppercase(tr("Audio devices")));
    let gaming = label(&uppercase(tr("Gaming Mode")));
    let surfaces: Vec<_> = frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Rect(r) if r.fill == PANEL => Some(r.rect),
            _ => None,
        })
        .collect();
    assert!(
        surfaces
            .iter()
            .any(|r| r.contains_rect(normal) && !r.contains_rect(gaming))
    );
    assert!(
        surfaces
            .iter()
            .any(|r| r.contains_rect(gaming) && !r.contains_rect(normal))
    );
    assert!(normal.bottom() < gaming.top());
    assert_eq!(&saved, app.automatic_audio_settings());
}

#[test]
fn an_absent_saved_device_is_distinct_from_a_live_one_with_the_same_label() {
    let active = crate::catalog::levels::outputs::Output {
        key: [1; 32],
        label: "Desk".to_string(),
        pid: None,
        blade: None,
    };
    let live = Entry::from(&active);
    let absent = Entry {
        key: [2; 32],
        ..live.clone()
    };
    let state = Direction {
        list: Some(List {
            active: live.key,
            available: vec![active],
        }),
        ..Default::default()
    };
    assert_eq!(
        entry_status(&absent, &state, |_| None),
        Some(tr("Unavailable"))
    );
    assert_eq!(entry_status(&live, &state, |_| None), None);
    assert_eq!(entry_status(&absent, &Direction::default(), |_| None), None);
}

#[test]
fn automatic_audio_compact_rows_leave_saved_priorities_unchanged() {
    use crate::catalog::levels::outputs::Output;

    let headset = Entry {
        key: [1; 32],
        label: "CORSAIR HS80 MAX WIRELESS".into(),
        pid: None,
        hs80: true,
    };
    let speakers = Entry {
        key: [2; 32],
        label: "Speakers (Sound Blaster X4) — long Windows playback endpoint name".into(),
        pid: None,
        hs80: false,
    };
    let normal = Rules {
        enabled: true,
        order: vec![headset.clone(), speakers.clone()],
    };
    let gaming = Rules {
        enabled: true,
        order: vec![headset.clone()],
    };
    for width in [320., 560.] {
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        let next = Instant::now() + INTERVAL;
        let mut state = Direction {
            list: Some(List {
                available: vec![Output {
                    blade: None,
                    key: speakers.key,
                    pid: None,
                    label: speakers.label.clone(),
                }],
                active: speakers.key,
            }),
            headsets: BTreeMap::from([(headset.key, Availability::Offline)]),
            next: Some(next),
            ..Default::default()
        };
        let mut normal_edit = normal.clone();
        let mut gaming_edit = gaming.clone();
        let frame = crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 720.))),
                ..Default::default()
            },
            |ui| {
                ui.push_id("normal", |ui| {
                    direction(
                        ui,
                        Flow::Playback,
                        &mut normal_edit,
                        &mut state,
                        |_| None,
                        false,
                        None,
                    );
                });
                ui.separator();
                ui.push_id("gaming", |ui| {
                    direction(
                        ui,
                        Flow::Playback,
                        &mut gaming_edit,
                        &mut state,
                        |_| None,
                        true,
                        Some(&normal.order),
                    );
                });
            },
        );
        let positions = |expected: &str| {
            frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == expected => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for icon in ["↑", "↓", "×"] {
            let rows = positions(icon);
            assert_eq!(rows.len(), 2, "{width}: {icon}");
            assert!((rows[0].center().x - rows[1].center().x).abs() <= 1.);
        }
        let speakers_rows = positions(&speakers.label);
        assert_eq!(speakers_rows.len(), 2);
        let arrows = positions("↑");
        assert!(speakers_rows[0].right() < arrows[1].left());
        // Only the recognized headset has a connection-status label,
        // in both the normal and Gaming Mode lists.
        assert_eq!(positions(tr("Disconnected")).len(), 2);
        assert!(positions(tr("Connected")).is_empty());
        assert_eq!(normal_edit, normal);
        assert_eq!(gaming_edit, gaming);
        assert_eq!(state.next, Some(next));
        assert_eq!(
            state.headsets.get(&headset.key),
            Some(&Availability::Offline)
        );
    }
}

#[test]
fn gaming_audio_master_preserves_disabled_rules_and_normal_priority_links() {
    let first = Entry {
        key: [1; 32],
        label: "Example headset".into(),
        pid: None,
        hs80: true,
    };
    let second = Entry {
        key: [2; 32],
        label: "Speakers".into(),
        pid: None,
        hs80: false,
    };
    let mut settings = Settings::default();
    settings.playback.enabled = true;
    settings.playback.order = vec![first.clone(), second.clone()];
    settings.gaming_playback = settings.playback.clone();
    let saved = settings.gaming_playback.clone();

    assert!(settings.gaming_enabled()); // legacy preference
    settings.gaming_enabled = Some(false);
    assert!(settings.gaming_rules().iter().all(|rules| !rules.active()));
    assert_eq!(settings.gaming_playback, saved);
    assert!(settings.playback.active());

    settings.playback.order.reverse();
    sync_gaming_choices(&mut settings.gaming_playback, &settings.playback.order);
    assert_eq!(settings.gaming_playback.order, vec![second, first.clone()]);
    settings.playback.order.remove(0);
    sync_gaming_choices(&mut settings.gaming_playback, &settings.playback.order);
    settings.gaming_enabled = Some(true);
    assert_eq!(settings.gaming_rules()[0].order, vec![first]);
    assert!(settings.gaming_rules()[0].active());
}

#[test]
fn gaming_audio_follows_filtered_fullscreen_without_a_keyboard() {
    let ctx = Context::default();
    let now = Instant::now();
    let (request, requests) = mpsc::channel();
    let (results, reply) = mpsc::channel();
    let mut watch = FullscreenWatch {
        reader: Some(FullscreenReader { request, reply }),
        ..FullscreenWatch::default()
    };
    // Opt-out performs no OS query.
    assert_eq!(watch.poll(&ctx, false, now), None);
    assert!(requests.try_recv().is_err());
    // No confirmed fullscreen state before the first reply.
    assert_eq!(watch.poll(&ctx, true, now), None);
    requests.try_recv().unwrap();
    for (index, mode) in [Some(true), Some(false), None].into_iter().enumerate() {
        // The shared detector produces these decisions for fullscreen,
        // desktop/excluded apps, and an unavailable foreground respectively.
        results.send(mode).unwrap();
        let at = now + FULLSCREEN_INTERVAL * index as u32;
        assert_eq!(watch.poll(&ctx, true, at), mode);
        if index != 2 {
            assert_eq!(watch.poll(&ctx, true, at + FULLSCREEN_INTERVAL), mode);
            requests.try_recv().unwrap();
        }
    }
}

#[test]
fn gaming_audio_drops_revoked_and_stale_fullscreen_reads() {
    let ctx = Context::default();
    let now = Instant::now();
    let (request, requests) = mpsc::channel();
    let (results, reply) = mpsc::channel();
    let mut watch = FullscreenWatch {
        reader: Some(FullscreenReader { request, reply }),
        ..FullscreenWatch::default()
    };
    assert_eq!(watch.poll(&ctx, true, now), None);
    requests.try_recv().unwrap();
    assert_eq!(watch.poll(&ctx, false, now), None);
    results.send(Some(true)).unwrap();
    assert_eq!(watch.poll(&ctx, true, now), None);
    requests.try_recv().unwrap();
    results.send(Some(true)).unwrap();
    assert_eq!(watch.poll(&ctx, true, now), Some(true));
    let later = now + FULLSCREEN_FRESH;
    // Old true cannot survive a slow replacement query.
    assert_eq!(watch.poll(&ctx, true, later), None);
    requests.try_recv().unwrap();
    results.send(Some(true)).unwrap();
    assert_eq!(watch.poll(&ctx, true, later + FULLSCREEN_FRESH), None);
}

#[test]
fn paired_gaming_keyboard_uses_the_receiver_arrival_and_keyboard_slot() {
    let mut app = App::workspace(&Context::default());
    let pid = 0x025c;
    assert!(crate::catalog::gaming::control(&PRODUCTS[&pid]).is_some());
    let dock = Unit::new(DOCK, b"shared receiver", 1);
    app.hardware.inventory_current = true;
    app.hardware.connected = vec![DOCK, pid];
    app.hardware.radios.insert(pid, DOCK);
    app.hardware.arrivals.insert(DOCK, dock);
    assert_eq!(app.gaming_indicator_target(pid), None);
    app.switching.observed.insert(pid, 3);
    assert_eq!(app.gaming_indicator_target(pid), Some((dock, Some(3))));
    // Looking up an OS audio endpoint still requires the exact USB device.
    assert_eq!(app.audio_unit(pid), None);
    for duplicate in [pid, DOCK] {
        app.hardware.connected.push(duplicate);
        assert_eq!(app.gaming_indicator_target(pid), None);
        app.hardware.connected.pop();
    }
    app.hardware.arrivals.clear();
    assert_eq!(app.gaming_indicator_target(pid), None);
}

#[test]
fn automatic_audio_presence_requires_a_single_primary_arrival() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let pid = 0x568;
    let unit = Unit::new(pid, b"example", 1);
    app.hardware.inventory_current = true;
    app.hardware.connected = vec![pid];
    app.hardware.arrivals.insert(pid, unit);
    assert_eq!(app.audio_unit(pid), Some(unit));
    app.hardware.units.push(unit);
    assert_eq!(app.audio_unit(pid), None);
    app.hardware.units.clear();
    app.hardware.inventory_current = false;
    assert_eq!(app.audio_unit(pid), None);
}

#[test]
fn explicit_refresh_cancels_old_scan_and_checks_saved_disabled_priorities() {
    let ctx = Context::default();
    let now = Instant::now();
    let (tx, rx) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let entry = Entry {
        key: [2; 32],
        label: "Headset".into(),
        pid: None,
        hs80: true,
    };
    let normal = Rules {
        enabled: false,
        order: vec![entry],
    };
    let mut state = Direction {
        next: Some(now + COOLDOWN),
        pending: Some(Pending {
            write: false,
            manual: false,
            guarded: false,
            links: Vec::new(),
            mode: None,
            cancelled: Arc::clone(&cancelled),
            mode_cancelled: std::cell::Cell::new(false),
            reply: rx,
        }),
        ..Direction::default()
    };
    state.refresh(now);
    assert!(cancelled.load(Ordering::Acquire));
    assert!(state.refresh_requested && state.next.is_none());
    assert_eq!(state.manual_since(now), Some(now));
    assert_eq!(state.manual_since(now + FRESH), None);
    assert_eq!(receiver_keys(&normal.order), BTreeSet::from([[2; 32]]));
    assert!(
        selected_receivers(&ModeRules {
            normal: &normal,
            gaming: &Rules::default(),
            keep: false,
            active: None,
        })
        .is_empty()
    );
    tx.send(Err("late response".into())).unwrap();
    assert!(!state.poll(&ctx));
    assert!(state.refresh_requested && state.error.is_none());
}

#[test]
fn manual_receiver_read_updates_display_but_never_returns_a_routing_scan() {
    use crate::catalog::levels::outputs::Output;
    let ctx = Context::default();
    let output = Output {
        key: [2; 32],
        label: "Headset".into(),
        pid: None,
        blade: None,
    };
    let mut entry = Entry::from(&output);
    entry.hs80 = true;
    let mut state = Direction::default();
    for (manual, requested, status, expected) in [
        (true, true, Availability::Offline, "Disconnected"),
        (false, false, Availability::Unknown, "Disconnected"),
        (true, true, Availability::Ready, "Connected"),
        (false, true, Availability::Unknown, "Unknown"),
    ] {
        let keys = if requested {
            BTreeSet::from([entry.key])
        } else {
            BTreeSet::new()
        };
        let (tx, rx) = mpsc::channel();
        state.pending = Some(Pending {
            write: false,
            manual,
            guarded: requested,
            links: Vec::new(),
            mode: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            mode_cancelled: std::cell::Cell::new(false),
            reply: rx,
        });
        tx.send(Ok((
            List {
                active: output.key,
                available: vec![output.clone()],
            },
            Observation::Scan(Headsets::from([(entry.key, status)]), keys),
        )))
        .unwrap();
        assert_eq!(state.poll(&ctx), !manual);
        assert_eq!(state.headsets.get(&entry.key), Some(&status));
        assert_eq!(entry_status(&entry, &state, |_| None), Some(tr(expected)));
    }
}

#[test]
fn gaming_mode_transition_invalidates_scan_delay_and_observation_cutoff() {
    let now = Instant::now();
    let mut state = Direction {
        mode: Some(false),
        next: Some(now + COOLDOWN),
        last_observation: Some(now),
        ..Direction::default()
    };
    state.refresh_mode(Some(false));
    assert!(state.next.is_some());
    for mode in [Some(true), None, Some(false)] {
        state.refresh_mode(mode);
        assert!(state.next.is_none() && state.last_observation.is_none());
        state.next = Some(now + COOLDOWN);
        state.last_observation = Some(now);
    }
}

#[test]
fn verified_gaming_write_can_be_restored_when_reply_races_mode_exit() {
    use crate::catalog::levels::outputs::Output;
    let ctx = Context::default();
    let before = List {
        active: [1; 32],
        available: vec![
            Output {
                key: [1; 32],
                label: "Speakers".into(),
                pid: None,
                blade: None,
            },
            Output {
                key: [2; 32],
                label: "Headset".into(),
                pid: None,
                blade: None,
            },
        ],
    };
    let after = List {
        active: [2; 32],
        available: before.available.clone(),
    };
    let normal = Rules {
        enabled: true,
        order: before.available.iter().map(Entry::from).collect(),
    };
    let gaming = Rules {
        enabled: true,
        order: vec![Entry::from(&before.available[1])],
    };
    let rules = |active| ModeRules {
        normal: &normal,
        gaming: &gaming,
        keep: false,
        active,
    };
    let h = Headsets::new();
    for explicitly_revoked in [false, true] {
        let mut state = Direction {
            mode: Some(true),
            list: Some(List {
                active: before.active,
                available: before.available.clone(),
            }),
            ..Direction::default()
        };
        assert!(
            state
                .policy
                .observe(&rules(Some(true)), &before, |_| None, &h)
                .is_none()
        );
        assert!(
            state
                .policy
                .observe(&rules(Some(true)), &before, |_| None, &h)
                .is_some()
        );
        let (tx, rx) = mpsc::channel();
        state.pending = Some(Pending {
            write: true,
            manual: false,
            guarded: true,
            // The old mode's wireless reading is no longer fresh.
            links: vec![link_sample(0x568, Instant::now(), true)],
            mode: Some(true),
            cancelled: Arc::new(AtomicBool::new(false)),
            mode_cancelled: std::cell::Cell::new(false),
            reply: rx,
        });
        state.tick(
            &ctx,
            Flow::Playback,
            rules(Some(false)),
            false,
            true,
            |_| None,
        );
        assert!(state.pending.as_ref().unwrap().mode_cancelled.get());
        if explicitly_revoked {
            state.cancel();
        }
        // The worker verified the SET before cancellation, but the channel
        // delivered its acknowledgement afterwards.
        tx.send(Ok((
            List {
                active: after.active,
                available: after.available.clone(),
            },
            Observation::Switched(routing::Change::confirmed_for_test(
                before.active,
                after.active,
            )),
        )))
        .unwrap();
        // Poll the queued result without launching another OS scan.
        assert!(!state.poll(&ctx));
        assert!(state.pending.is_none());
        if explicitly_revoked {
            assert_eq!(state.list.as_ref().unwrap().active, before.active);
            assert!(
                state
                    .policy
                    .observe(&rules(Some(false)), &after, |_| None, &h)
                    .is_none()
            );
        } else {
            assert_eq!(state.list.as_ref().unwrap().active, after.active);
            assert!(
                state
                    .policy
                    .observe(&rules(Some(false)), &after, |_| None, &h)
                    .is_none()
            );
            let restore = state
                .policy
                .observe(&rules(Some(false)), &after, |_| None, &h)
                .unwrap();
            assert_eq!(restore.target, before.active);
        }
    }
}
