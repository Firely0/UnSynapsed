//! Status previews use synthetic snapshots and never contact a device.
use super::*;
use crate::catalog::{
    Control, Value, restore,
    saved::{setting_key, starting_value},
    units::Unit,
};
use crate::ui::reconnect::workflows::editor;

fn owner(app: &App, pid: u16) -> Owner {
    app.menu_owner(Group::Catalog(PRODUCTS[&pid].model), pid)
        .unwrap()
}

fn read(app: &mut App, pid: u16, rows: Readings) {
    app.hardware.started(pid);
    app.profile_controls_received(pid, Ok(rows), true);
}

fn count(report: &Report, filter: Filter) -> usize {
    report.rows.iter().filter(|r| r.matches(filter)).count()
}

#[test]
fn active_slot_and_reconnect_review_need_the_same_unit_and_profile() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let pid = 0x0228;
    let unit = Unit::new(pid, b"first", 1);
    let (mut app, script) = editor(&ctx, &dir, unit);
    app.open_product(pid);
    let slot = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([1; 16]),
    };
    app.catalog_slot(pid, slot.id, Some(slot.clone()));
    let c = Control::Brightness {
        tx: 31,
        extended: true,
        zone: 5,
    };
    let value = Value::Brightness(80);
    let key = setting_key(c);
    let set = app.library.products.entry(pid).or_default();
    set.settings
        .entry("Default".into())
        .or_default()
        .entry(pid)
        .or_default()
        .insert(key.clone(), value);
    read(&mut app, pid, vec![(c, Ok(Value::Brightness(128)))]);
    app.hardware.readings[0].2 = Some(Value::Brightness(32));
    let report = Report::new(&app, &owner(&app, pid));
    assert!(report.current);
    assert_eq!(count(&report, Filter::Reconnect), 0);
    let row = report.rows.iter().find(|r| r.saved.is_some()).unwrap();
    assert!(row.draft.is_some() && row.different && row.matches(Filter::Pending));
    assert_eq!(row.onboard.is_some(), c.reads_stored_profile(pid));
    app.save_restore_settings(|book| {
        let s = restore::entry(book, unit, "Default".into(), Some(slot.clone())).unwrap();
        s.values
            .insert(key.clone(), restore::Target::Setting(value));
    });
    let check = |app: &App| Report::new(app, &owner(app, pid));
    assert_eq!(count(&check(&app), Filter::Reconnect), 1);
    app.hardware.lighting_disabled = true;
    assert_eq!(count(&check(&app), Filter::Reconnect), 0);
    app.hardware.lighting_disabled = false;
    app.save_restore_settings(|b| {
        b.get_mut(&unit.folder())
            .unwrap()
            .profiles
            .get_mut("Default")
            .unwrap()
            .paused = true
    });
    assert_eq!(count(&check(&app), Filter::Reconnect), 0);
    app.save_restore_settings(|b| {
        b.get_mut(&unit.folder())
            .unwrap()
            .profiles
            .get_mut("Default")
            .unwrap()
            .paused = false
    });
    let original = owner(&app, pid);
    app.profile_action(Request {
        owner: original.clone(),
        item: Item::Status,
    });
    assert!(app.profile_menu.busy());
    let replacement = Slot {
        identity: Some([2; 16]),
        ..slot.clone()
    };
    app.switching.observe(pid, 2, Some(replacement));
    app.profile_status(&ctx);
    assert!(!app.profile_menu.busy());
    assert!(!check(&app).current);
    assert_eq!(count(&check(&app), Filter::Onboard), 0);
    assert_eq!(count(&check(&app), Filter::Reconnect), 0);
    app.switching.observe(pid, 2, Some(slot));
    read(&mut app, pid, vec![(c, Ok(value))]);
    assert!(check(&app).current);
    assert_eq!(count(&check(&app), Filter::Changed), 0);
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"first", 2));
    assert!(!check(&app).current);
    assert_eq!(count(&check(&app), Filter::Reconnect), 0);
    assert!(script.next_request().is_none());
}

#[test]
fn device_approval_is_independent_of_the_profile_and_can_be_paused() {
    let (p, c) = PRODUCTS
        .values()
        .find_map(|p| {
            p.controls
                .iter()
                .copied()
                .find(|&c| {
                    !p.bluetooth
                        && matches!(c, Control::Sleep(_))
                        && restore::eligible(p.pid, c)
                        && restore::device_setting(p.pid, c)
                })
                .map(|c| (p, c))
        })
        .unwrap();
    let pid = p.pid;
    let dir = tempfile::tempdir().unwrap();
    let unit = Unit::new(pid, b"timer", 1);
    let (mut app, script) = editor(&Context::default(), &dir, unit);
    app.open_product(pid);
    let set = app.library.products.entry(p.model).or_default();
    set.entries.insert("Imported".into(), Default::default());
    set.selected = "Imported".into();
    app.save_restore_settings(|book| {
        let mut shared = restore::Saved::default();
        shared
            .values
            .insert(setting_key(c), restore::Target::Setting(Value::Sleep(300)));
        book.insert(
            unit.folder(),
            restore::Device {
                pid,
                profiles: Default::default(),
                shared: Some(shared),
            },
        );
    });
    let report = Report::new(&app, &owner(&app, pid));
    assert_eq!(count(&report, Filter::Reconnect), 1);
    let row = report.rows.iter().find(|r| r.reconnect.is_some()).unwrap();
    assert!(row.reconnect.as_ref().unwrap().starts_with(tr("Shared")));
    assert!(row.saved.is_none() && row.device.is_none());
    app.save_restore_settings(|book| {
        book.get_mut(&unit.folder())
            .unwrap()
            .shared
            .as_mut()
            .unwrap()
            .paused = true
    });
    assert_eq!(
        count(&Report::new(&app, &owner(&app, pid)), Filter::Reconnect),
        0
    );
    assert!(script.next_request().is_none());
}

#[test]
fn dual_polling_host_rules_and_acknowledgements_remain_distinct() {
    use crate::catalog::polling::Query;
    let pid = 0x00b9;
    let mut app = App::workspace(&Context::default());
    app.hardware.inventory_current = true;
    app.hardware.connected.push(pid);
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"mouse", 1));
    app.open_product(pid);
    app.catalog_slot(pid, 1, Some(Slot::named(1, "Default")));
    let c = Control::FastPolling {
        tx: 31,
        max: 8000,
        store_tx: Some(31),
        query: Query::Both {
            slot: 1,
            saved: 1000,
            receiver: None,
            live_size: 2,
        },
    };
    let rows = vec![
        (c, Ok(Value::Polling(4000))),
        (Control::GameMode { live: false }, Ok(Value::GameOnly)),
        (Control::StreamBrightness, Ok(Value::StreamLevel(Some(6)))),
    ];
    read(&mut app, pid, rows.clone());
    let report = Report::new(&app, &owner(&app, pid));
    assert!(report.current);
    assert_eq!(count(&report, Filter::Device), 1);
    assert_eq!(count(&report, Filter::Onboard), 1);
    assert_eq!(report.rows.iter().filter(|r| r.app.is_some()).count(), 1);
    let polling = report.rows.iter().find(|r| r.device.is_some()).unwrap();
    assert!(polling.device.as_ref().unwrap().contains("4000"));
    assert!(polling.onboard.as_ref().unwrap().contains("1000"));
    app.profile_controls_received(pid, Ok(rows), false);
    let report = Report::new(&app, &owner(&app, pid));
    assert!(!report.current);
    assert_eq!(count(&report, Filter::Device), 0);
    assert_eq!(count(&report, Filter::Onboard), 0);
}

#[test]
fn static_defaults_and_disconnected_catalog_routes_never_create_observations() {
    let mut app = App::workspace(&Context::default());
    for p in PRODUCTS.values().filter(|p| !p.dedicated()) {
        let pid = p.pid;
        let o = Owner {
            group: Group::Catalog(p.model),
            pid,
            source: Source::capture(&app, p.model, pid),
            name: "Default".into(),
            slot_id: None,
            slot: None,
        };
        let set = app.library.products.entry(p.model).or_default();
        let controls = set
            .settings
            .entry("Default".into())
            .or_default()
            .entry(pid)
            .or_default();
        for &c in &p.controls {
            if c.read_only()
                || c.live_only_for(pid)
                || matches!(
                    c,
                    Control::Dpi { .. } | Control::Zone { .. } | Control::Effect { .. }
                )
            {
                assert!(!c.reads_stored_profile(pid), "{pid:04X} {c:?}");
            }
            if let Some(v) = starting_value(pid, c) {
                controls.insert(setting_key(c), v);
            }
        }
        let report = Report::new(&app, &o);
        assert!(!report.current);
        for f in [
            Filter::Device,
            Filter::Onboard,
            Filter::Changed,
            Filter::Reconnect,
        ] {
            assert_eq!(count(&report, f), 0, "{pid:04X} {f:?}");
        }
        if p.controls.iter().any(|&c| {
            restore::firmware_setting(p.model, c) && !c.read_only() && !c.live_only_for(pid)
        }) {
            assert!(count(&report, Filter::Firmware) > 0, "{pid:04X}");
        }
    }
}

fn mouse(ctx: &Context) -> App {
    let mut app = App::workspace(ctx);
    let mut link = unsynapsed_engine::simulation::mock_with_inventory();
    app.pid = WIRED;
    app.page = Screen::Performance;
    app.online = true;
    app.hardware.inventory_current = true;
    app.hardware.connected = vec![WIRED];
    app.hardware
        .arrivals
        .insert(WIRED, Unit::new(WIRED, b"test", 1));
    app.snap = link.snapshot(false).unwrap();
    app.remember_mouse_read();
    app.show_device_settings();
    let name = "Work".to_owned();
    app.p.name = name.clone();
    app.library.profiles.push(app.p.clone());
    app.library.selected.insert(Target::Mouse, name);
    app
}

#[test]
fn dedicated_summary_previews_only_the_actual_property_and_never_saves() {
    let ctx = Context::default();
    let mut app = mouse(&ctx);
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    let before = app.p.clone();
    app.p.sleep = if before.sleep == 60 { 120 } else { 60 };
    app.queue_edit(Section::Power, before);
    app.snap
        .unavailable
        .push(crate::device::Unavailable::Threshold);
    let lib = app.library.clone();
    let owner = app
        .menu_owner(Group::Dedicated(Target::Mouse), WIRED)
        .unwrap();
    app.profile_action(Request {
        owner: owner.clone(),
        item: Item::Status,
    });
    let report = Report::new(&app, &owner);
    assert!(report.current);
    assert_eq!(count(&report, Filter::Pending), 1);
    let sleep = report.rows.iter().find(|r| r.firmware).unwrap();
    assert!(sleep.saved.is_some() && sleep.device.is_some() && sleep.draft.is_some());
    assert!(sleep.reconnect.is_none());
    let threshold = report
        .rows
        .iter()
        .find(|r| r.title == tr("Low battery threshold"))
        .unwrap();
    assert!(threshold.saved.is_some() && threshold.device.is_none());
    assert_eq!(lib, app.library);
    assert!(script.next_request().is_none());
    app.hardware
        .arrivals
        .insert(WIRED, Unit::new(WIRED, b"twin", 1));
    let next = app
        .menu_owner(Group::Dedicated(Target::Mouse), WIRED)
        .unwrap();
    assert!(!Report::new(&app, &next).current);
}

#[test]
fn narrow_translated_status_keeps_filter_and_close_labels_inside_the_window() {
    let ctx = Context::default();
    let mut app = mouse(&ctx);
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(410., 600.));
    let owner = app
        .menu_owner(Group::Dedicated(Target::Mouse), WIRED)
        .unwrap();
    app.profile_action(Request {
        owner,
        item: Item::Status,
    });
    let frame = |app: &mut App| {
        offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ui| app.profile_status(ui.ctx()),
        )
    };
    for &language in Language::ALL {
        language.activate();
        configure(&ctx);
        frame(&mut app);
        frame(&mut app);
        let mut closed = false;
        let mut filters = BTreeSet::new();
        for shape in frame(&mut app).shapes {
            if let Shape::Text(text) = shape.shape {
                let s = text.galley.text();
                closed |= s == tr("Close");
                for f in Filter::ALL {
                    if s.starts_with(&format!("{} (", f.title())) {
                        filters.insert(f.title());
                    }
                }
                let r = text.visual_bounding_rect();
                assert!(
                    !text.galley.elided && r.left() >= 0. && r.right() <= bounds.right(),
                    "{language:?} {s} {r:?} {:?} {:?}",
                    ctx.content_rect(),
                    shape.clip_rect
                );
            }
        }
        assert!(
            closed && filters.len() == Filter::ALL.len(),
            "{language:?} {closed} {filters:?}"
        );
    }
    Language::English.activate();
}
