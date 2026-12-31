//! Synthetic data and offscreen frames only.
use super::*;
use crate::{
    studio::{Output, Timeline},
    ui::{offscreen_frame, studio::StartupScope},
};
use std::time::Instant;

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>, width: f32, scale: f32) -> FullOutput {
    let mut input = RawInput {
        events,
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1800.))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    offscreen_frame(ctx, input, |ui| app.backup_settings(ui))
}

fn click(ctx: &Context, app: &mut App, text: &str) {
    let pos = frame(ctx, app, vec![], 450., 1.)
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("No button {text}"));
    for pressed in [true, false] {
        frame(
            ctx,
            app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
            450.,
            1.,
        );
    }
}

fn finish(ctx: &Context, app: &mut App) {
    let prefs = &mut app.desk.prefs;
    let panel = &mut prefs.backup;
    let deadline = Instant::now() + Duration::from_secs(5);
    while matches!(
        panel.phase,
        Phase::Preparing(_)
            | Phase::Reading(_)
            | Phase::Merging(_)
            | Phase::Writing(_)
            | Phase::Creating(_)
    ) {
        assert!(
            Instant::now() < deadline,
            "Timed out waiting for backup task"
        );
        panel.poll(ctx, &prefs.data);
        std::thread::yield_now();
    }
}

fn fixture(ctx: &Context) -> App {
    let mut app = App::workspace(ctx);
    app.library.profiles.push(Profile {
        name: "Save".into(),
        ..Default::default()
    });
    app.library.macros.push(Sequence {
        name: "Play".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    });
    app.seq = Sequence {
        name: "unsaved draft".into(),
        steps: vec![Step::Down(7)],
    };
    let prefs = &mut app.desk.prefs.data;
    prefs.scenes.insert("Sun".into(), Light::default());
    prefs
        .timelines
        .insert("Settings".into(), Timeline::default());
    prefs.startup_lighting.insert(
        Output::Mouse,
        Startup {
            name: "Settings".into(),
            scope: StartupScope {
                endpoint: "private-endpoint".into(),
                profile: Some("Save".into()),
                local: true,
                slot: None,
            },
            content: [42; 32],
        },
    );
    prefs.local_api = Some(crate::local_api::Config {
        enabled: true,
        port: 8765,
        token: "private-api-token".into(),
    });
    prefs.local_playback.entry(0x258).or_default().paused = false;
    prefs
        .media_rows
        .entry(0x29f)
        .or_default()
        .insert("private-media".into());
    prefs.extensions.insert(
        "future_key".into(),
        serde_json::json!({"launch":"private-program.exe","wifi":"private-network"}),
    );
    prefs.start_in_tray = true;
    app
}

#[test]
fn review_export_then_preview_is_read_only_and_ignores_changes_after_the_snapshot() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let ctx = Context::default();
    configure(&ctx);
    let mut app = fixture(&ctx);
    let prefs = app.desk.prefs.data.clone();
    app.desk.prefs.test_file = Some(temp.path().join("desktop.json"));
    let settings = temp.path().join("desktop.json");
    let library = temp.path().join("library.json");
    fs::write(&settings, b"existing desktop")?;
    fs::write(&library, b"existing library")?;
    let draft = app.seq.clone();
    click(&ctx, &mut app, "Review export");
    // Simulate another save landing while this independent job is active.
    app.library.profiles[0].name = "New name".into();
    let current = app.library.clone();
    finish(&ctx, &mut app);
    let Phase::Export(export) = &app.desk.prefs.backup.phase else {
        panic!("expected export review")
    };
    assert_eq!(
        export.report.included,
        backup::Counts {
            profiles: 1,
            macros: 1,
            scenes: 2
        }
    );
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    app.desk.prefs.backup.path = temp.path().display().to_string();
    click(&ctx, &mut app, "Export");
    finish(&ctx, &mut app);
    let Phase::Written(path) = &app.desk.prefs.backup.phase else {
        panic!("expected saved file")
    };
    let path = path.clone();
    assert!(
        Picker::Backup.accepts(&path)
            && !Picker::Profiles.accepts(&path)
            && !Picker::Lighting.accepts(&path)
    );
    let bytes = fs::read_to_string(&path)?;
    assert!(bytes.contains("Save") && !bytes.contains("New name"));
    for private in [
        "private-",
        "local_api",
        "startup_lighting",
        "local_playback",
        "media_rows",
        "future_key",
        "start_in_tray",
        "unsaved draft",
    ] {
        assert!(!bytes.contains(private), "{private}");
    }
    click(&ctx, &mut app, "Preview restore");
    assert!(matches!(app.desk.prefs.backup.phase, Phase::Choose));
    click(&ctx, &mut app, "Preview");
    finish(&ctx, &mut app);
    let Phase::Preview(review) = &app.desk.prefs.backup.phase else {
        panic!("expected restore preview")
    };
    let report = &review.report;
    assert_eq!(
        report
            .rows
            .iter()
            .filter(|r| r.status == Status::NameTaken)
            .count(),
        3
    );
    assert!(
        report
            .rows
            .iter()
            .any(|r| r.name == "Save" && r.status == Status::Included)
    );
    assert!(frame(&ctx, &mut app, vec![], 450., 1.).shapes.iter().all(|s| !matches!(&s.shape, Shape::Text(t) if matches!(t.galley.text(), "Import" | "Apply" | "Restore"))));
    click(&ctx, &mut app, "Close");
    assert!(app.desk.prefs.backup.path.is_empty());
    assert_eq!(fs::read_to_string(&path)?, bytes);
    fs::write(&path, "invalid")?;
    click(&ctx, &mut app, "Preview restore");
    app.desk.prefs.backup.path = path.display().to_string();
    click(&ctx, &mut app, "Preview");
    finish(&ctx, &mut app);
    assert!(matches!(
        app.desk.prefs.backup.phase,
        Phase::Error(READ_ERROR)
    ));
    assert_eq!(fs::read_to_string(path)?, "invalid");
    assert_eq!(fs::read_to_string(settings)?, "existing desktop");
    assert_eq!(fs::read_to_string(library)?, "existing library");
    assert_eq!(fs::read_dir(temp.path())?.count(), 3);
    assert_eq!(app.library, current);
    assert!(app.desk.prefs.data == prefs);
    assert_eq!(draft, app.seq);
    assert!(!app.import_modal() && app.pending.is_none());
    Ok(())
}

fn labels_at_scale(ctx: &Context, app: &mut App, language: Language, scale: f32) -> Vec<String> {
    let output = frame(ctx, app, vec![], 345., scale);
    let mut labels = vec![];
    for s in &output.shapes {
        if let Shape::Text(t) = &s.shape {
            let label = t.galley.text();
            if label.is_empty() {
                continue;
            }
            assert!(!label.contains("private-"));
            assert!(
                s.clip_rect
                    .expand(1.)
                    .contains_rect(t.visual_bounding_rect()),
                "{language:?} at {scale}: {label:?}"
            );
            labels.push(label.to_owned());
        }
    }
    labels
}

#[test]
fn restore_uses_only_the_reviewed_data_in_a_new_local_folder() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let ctx = Context::default();
    configure(&ctx);
    let mut app = fixture(&ctx);
    app.desk.prefs.test_file = Some(temp.path().join("desktop.json"));
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    let prefs = app.desk.prefs.data.clone();
    let library = app.library.clone();
    let export = backup::prepare(
        library.clone(),
        prefs.scenes.clone(),
        prefs.timelines.clone(),
    )?;
    let original = export.write(temp.path())?;
    fs::write(temp.path().join("library.json"), "existing library")?;
    fs::write(temp.path().join("desktop.json"), "existing settings")?;
    for _ in 0..2 {
        click(&ctx, &mut app, "Preview restore");
        app.desk.prefs.backup.path = original.display().to_string();
        click(&ctx, &mut app, "Preview");
        finish(&ctx, &mut app);
        click(&ctx, &mut app, "Restore to a new folder");
        assert!(matches!(app.desk.prefs.backup.phase, Phase::Folder(_)));
        let bytes = fs::read(&original)?;
        fs::write(&original, "changed")?;
        app.desk.prefs.backup.path = temp.path().display().to_string();
        click(&ctx, &mut app, "Restore");
        finish(&ctx, &mut app);
        let Phase::Created(dir) = &app.desk.prefs.backup.phase else {
            panic!("expected a new folder")
        };
        assert_eq!(dir.parent(), Some(temp.path()));
        assert!(!dir.join("workspace.pending.json").exists());
        let desktop = Preferences::read(&dir.join("desktop.json"))?;
        let saved: Library = serde_json::from_slice(&fs::read(dir.join("library.json"))?)?;
        let expected = Preferences {
            scenes: prefs.scenes.clone(),
            timelines: prefs.timelines.clone(),
            ..Default::default()
        };
        assert!(desktop == expected);
        assert_eq!(saved.macros, library.macros);
        assert_eq!(saved.profiles[0].name, "Save");
        assert!(!fs::read_to_string(dir.join("desktop.json"))?.contains("private-"));
        assert_eq!(
            fs::read_to_string(temp.path().join("library.json"))?,
            "existing library"
        );
        assert_eq!(
            fs::read_to_string(temp.path().join("desktop.json"))?,
            "existing settings"
        );
        assert_eq!(fs::read_to_string(&original)?, "changed");
        assert_eq!(app.library, library);
        assert!(app.desk.prefs.data == prefs);
        assert!(script.next_request().is_none());
        fs::write(&original, bytes)?;
        click(&ctx, &mut app, "Close");
    }
    assert_eq!(fs::read_dir(temp.path())?.count(), 5);
    Ok(())
}

#[test]
fn reviewed_merge_is_additive_copies_the_originals_and_preserves_dormant_links() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let ctx = Context::default();
    configure(&ctx);
    let mut source = fixture(&ctx);
    source.library.products.entry(0x258).or_default();
    let source = backup::prepare(
        source.library,
        source.desk.prefs.data.scenes,
        source.desk.prefs.data.timelines,
    )?
    .write(temp.path())?;
    let mut app = App::workspace(&ctx);
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    let prefs = temp.path().join("desktop.json");
    let lib = temp.path().join("library.json");
    app.desk.prefs.test_file = Some(prefs.clone());
    let mut game = crate::games::Game::new_link();
    game.scenes.insert(Output::Mouse, "Settings".into());
    app.desk.prefs.data.games.insert("demo.exe".into(), game);
    let scene = Timeline::default();
    let content = Startup::fingerprint(
        Output::Mouse,
        &crate::studio::Program::Layers(scene.clone()),
    )
    .unwrap();
    app.desk
        .prefs
        .data
        .timelines
        .insert("Earlier".into(), scene);
    app.desk.prefs.data.startup_lighting.insert(
        Output::Mouse,
        Startup {
            name: "Earlier".into(),
            scope: StartupScope {
                endpoint: "private-workstation".into(),
                profile: Some("Save".into()),
                local: true,
                slot: None,
            },
            content,
        },
    );
    app.desk.prefs.data.local_playback.insert(
        0x258,
        serde_json::from_value(serde_json::json!({
            "buttons":{"Default":{"KEY_1":vec![7u8;32]}},"paused":true
        }))?,
    );
    app.library.macros.push(Sequence {
        name: "Older macro".into(),
        steps: vec![Step::Macro("Play".into())],
    });
    let previous = app.desk.prefs.data.clone();
    let original = app.library.clone();
    let prefs_bytes = serde_json::to_vec(&previous)?;
    assert!(Preferences::decode(Some(&prefs_bytes))? == previous);
    let library_bytes = serde_json::to_vec(&original)?;
    fs::write(&prefs, &prefs_bytes)?;
    fs::write(&lib, &library_bytes)?;
    let preview = |app: &mut App| {
        click(&ctx, app, "Preview restore");
        app.desk.prefs.backup.path = source.display().to_string();
        click(&ctx, app, "Preview");
        finish(&ctx, app);
        click(&ctx, app, "Review merge");
        finish(&ctx, app);
        assert!(matches!(app.desk.prefs.backup.phase, Phase::Merge(_)));
    };
    preview(&mut app);
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        for scale in [1., 1.5] {
            let labels = labels_at_scale(&ctx, &mut app, language, scale);
            assert!(
                labels
                    .iter()
                    .any(|label| label == tr("Add to this workspace"))
            );
            assert!(labels.iter().any(|label| label.contains("Play (2)")));
        }
    }
    Language::English.activate();
    click(&ctx, &mut app, "Close");
    assert_eq!(fs::read_dir(temp.path())?.count(), 3);
    preview(&mut app);
    app.desk.prefs.data.start_in_tray = !previous.start_in_tray;
    click(&ctx, &mut app, "Add to this workspace");
    assert!(matches!(
        app.desk.prefs.backup.phase,
        Phase::Error(MERGE_ERROR)
    ));
    assert_eq!(fs::read(&prefs)?, prefs_bytes);
    assert_eq!(fs::read(&lib)?, library_bytes);
    app.desk.prefs.data = previous.clone();
    click(&ctx, &mut app, "Close");
    preview(&mut app);
    click(&ctx, &mut app, "Add to this workspace");
    assert!(app.writing_import());
    assert!(app.complete_workspace_save()?.is_some());
    let snapshot = fs::read_dir(temp.path())?
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("workspace-before-restore-")
        })
        .unwrap()
        .path();
    assert_eq!(fs::read(snapshot.join("library.json"))?, library_bytes);
    assert_eq!(fs::read(snapshot.join("desktop.json"))?, prefs_bytes);
    assert!(app.library.macros.starts_with(&original.macros));
    assert_eq!(app.library.macros.last().unwrap().name, "Play (2)");
    assert_eq!(app.library.profiles.last().unwrap().name, "Save (2)");
    assert_eq!(app.library.products[&0x258].selected, "Default (2)");
    assert_eq!(app.desk.prefs.data.local_playback, previous.local_playback);
    assert!(app.desk.prefs.data.startup_lighting == previous.startup_lighting);
    assert!(app.desk.prefs.data.timelines.contains_key("Settings (2)"));
    assert!(!app.desk.prefs.data.timelines.contains_key("Settings"));
    assert!(Preferences::read(&prefs)? == app.desk.prefs.data);
    let saved = fs::read(&lib)?;
    assert_eq!(serde_json::from_slice::<Library>(&saved)?, app.library);
    preview(&mut app);
    assert!(matches!(&app.desk.prefs.backup.phase, Phase::Merge(plan) if plan.save.is_none()));
    click(&ctx, &mut app, "Close");
    assert_eq!(fs::read(&lib)?, saved);
    assert!(script.next_request().is_none());
    Ok(())
}

#[test]
fn narrow_backup_panel_localizes_the_review_and_preserves_names_at_both_scales() -> Result<()> {
    let ctx = Context::default();
    configure(&ctx);
    let mut app = fixture(&ctx);
    let profile = &mut app.library.profiles[0];
    profile.games = "private-game.exe".into();
    profile
        .maps
        .insert(2, Binding::new(ActionKind::MacroRepeat));
    app.library.macros.push(Sequence {
        name: "Excluded".into(),
        steps: vec![Step::RunCommand("private-command".into())],
    });
    click(&ctx, &mut app, "Review export");
    finish(&ctx, &mut app);
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        for scale in [1., 1.5] {
            let labels = labels_at_scale(&ctx, &mut app, language, scale);
            for key in ["Skipped", "Export", "Cancel", "Browse…"] {
                assert!(labels.iter().any(|s| s == tr(key)), "{language:?} {key}");
            }
            for key in ["Button assignments", "Profile options"] {
                assert!(
                    labels.contains(&format!("{} (1)", tr(key))),
                    "{language:?} {key}"
                );
            }
            for name in ["Save", "Settings", "Play", "Excluded"] {
                assert!(
                    labels.iter().any(|s| s.ends_with(&format!(" · {name}"))),
                    "{language:?} {name}"
                );
            }
            if language == Language::Japanese {
                assert_eq!(tr("Portable backup"), "ポータブルバックアップ");
                assert!(labels.iter().any(|s| s == "除外"));
            }
        }
    }
    Language::English.activate();
    click(&ctx, &mut app, "Cancel");
    assert!(matches!(app.desk.prefs.backup.phase, Phase::Idle));
    app.devices.desktop_unavailable = true;
    click(&ctx, &mut app, "Review export");
    assert!(matches!(app.desk.prefs.backup.phase, Phase::Idle));
    click(&ctx, &mut app, "Preview restore");
    assert!(matches!(app.desk.prefs.backup.phase, Phase::Choose));
    Ok(())
}

#[test]
fn long_restore_warnings_fit_on_narrow_pages_without_translating_names() {
    let ctx = Context::default();
    configure(&ctx);
    let mut app = fixture(&ctx);
    let mut report = Report::default();
    for (name, status) in [
        ("Settings", Status::Unsupported(0xffff)),
        ("Rain", Status::NameTaken),
        ("Delayed", Status::Missing("Save".into())),
        ("Jump", Status::Duplicate),
        ("Jump", Status::Cycle("Chain".into())),
        ("Play", Status::Included),
        ("Last", Status::Included),
    ] {
        report.rows.push(backup::Row {
            kind: match name {
                "Play" => Kind::Profile(0x00e9),
                "Jump" | "Delayed" => Kind::Macro,
                _ => Kind::Profile(0x0258),
            },
            name: name.into(),
            status,
        });
    }
    report.included.profiles = 3;
    report.omitted.entries.profiles = 1;
    report.omitted.entries.macros = 3;
    report.omitted.settings = 3;
    report.unknown_routes.insert(0xfffa);
    report.conflicting_keymaps.insert(2);
    app.desk.prefs.backup.phase = Phase::Preview(Box::new(Restore {
        report,
        ..Default::default()
    }));
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        for scale in [1., 1.5] {
            let labels = labels_at_scale(&ctx, &mut app, language, scale);
            for key in [
                "Name already used in this workspace",
                "Skipped duplicate name",
                "Next",
                "Previous",
                "Close",
            ] {
                assert!(labels.iter().any(|s| s == tr(key)), "{language:?} {key}");
            }
            assert!(labels.iter().any(|s| s.ends_with(" · Settings")));
            assert!(labels.iter().any(|s| s.contains("Save")));
            assert!(labels.iter().any(|s| s.contains("Chain")));
            assert!(
                labels
                    .iter()
                    .any(|s| s.contains(tr("Bluetooth Low Energy")))
            );
            assert!(labels.iter().any(|s| s.contains("FFFA")));
            let warning = trf!("Two profiles use keymap {0}. Choose another number.", 2);
            assert!(labels.contains(&warning), "{language:?} {warning}");
            assert!(labels.iter().any(|s| s.contains("FFFF")));
            assert!(labels.iter().all(|s| !s.ends_with(" · Last")));
        }
    }
    Language::English.activate();
    click(&ctx, &mut app, "Next");
    let labels = labels_at_scale(&ctx, &mut app, Language::English, 1.);
    assert!(labels.iter().any(|s| s.ends_with(" · Last")));
    click(&ctx, &mut app, "Previous");
    assert_eq!(app.desk.prefs.backup.page, 0);
}

#[test]
fn a_stale_startup_link_reserves_only_the_scene_name() {
    let ctx = Context::default();
    let mut app = fixture(&ctx);
    app.desk.prefs.data.scenes.clear();
    app.desk.prefs.data.timelines.clear();
    let report = Report {
        rows: [Kind::Scene, Kind::Macro]
            .map(|kind| backup::Row {
                kind,
                name: "Settings".into(),
                status: Status::Included,
            })
            .into(),
        ..Default::default()
    };
    app.desk.prefs.backup.phase = Phase::Reading(
        Pending::spawn(move || {
            Ok(Box::new(Restore {
                report,
                ..Default::default()
            }))
        })
        .unwrap(),
    );
    finish(&ctx, &mut app);
    let Phase::Preview(review) = &app.desk.prefs.backup.phase else {
        panic!("preview")
    };
    let report = &review.report;
    assert_eq!(report.rows[0].status, Status::NameTaken);
    assert_eq!(report.rows[1].status, Status::Included);
}

#[cfg(unix)]
#[test]
fn exporting_to_an_exact_unix_directory_never_uses_its_shorter_sibling() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = fixture(&ctx);
    fs::create_dir(root.path().join("Archive"))?;
    for suffix in [" ", "\""] {
        let folder = root.path().join(format!("Archive{suffix}"));
        fs::create_dir(&folder)?;
        click(&ctx, &mut app, "Review export");
        finish(&ctx, &mut app);
        app.desk.prefs.backup.path = folder.display().to_string();
        click(&ctx, &mut app, "Export");
        finish(&ctx, &mut app);
        let Phase::Written(path) = &app.desk.prefs.backup.phase else {
            panic!("export")
        };
        assert_eq!(path.parent(), Some(folder.as_path()));
        assert_eq!(fs::read_dir(root.path().join("Archive"))?.count(), 0);
        click(&ctx, &mut app, "Close");
    }
    Ok(())
}

#[test]
fn typed_preview_errors_never_display_text_from_a_file() {
    use backup::Problem::*;
    let cases = [
        (
            Inventory,
            "This backup exceeds the limit for profiles, macros or lighting scenes.",
        ),
        (
            Version,
            "This version of UnSynapsed cannot read that backup format.",
        ),
        (TooLarge, "This backup exceeds the 16 MiB limit."),
        (Malformed, READ_ERROR),
    ];
    for (problem, expected) in cases {
        let untrusted = anyhow::Error::new(problem).context("private paths and content");
        let Phase::Error(message) = failure(untrusted, READ_ERROR) else {
            panic!("missing feedback")
        };
        assert_eq!(message, expected);
    }
}

#[test]
fn closing_off_the_settings_page_waits_for_the_accepted_backup() -> Result<()> {
    use crate::ui::units::Destination;
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let folder = tempfile::tempdir()?;
    let path = folder.path().to_owned();
    let export = backup::prepare(
        Library {
            profiles: vec![Profile::default()],
            ..Default::default()
        },
        Default::default(),
        Default::default(),
    )?;
    let (tx, rx) = std::sync::mpsc::channel();
    app.desk.prefs.backup.phase = Phase::Writing(Pending::spawn(move || {
        rx.recv_timeout(Duration::from_secs(10))?;
        export.write(&path)
    })?);
    assert!(app.restart_blocker().is_some());
    app.change_device(Destination::Primary(None));
    assert!(!app.devices.returning_home());
    app.desk.message = None;

    let mut close = RawInput::default();
    close
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .events
        .push(ViewportEvent::Close);
    let output = ctx.run_logic(&close, |ctx| app.poll_tray(ctx));
    assert!(output.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::CancelClose));
    assert!(app.exit_after_io && !app.closing);
    assert_eq!(fs::read_dir(folder.path())?.count(), 0);
    tx.send(())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.closing {
        assert!(Instant::now() < deadline, "Waiting for export after close");
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        std::thread::yield_now();
    }
    let Phase::Written(path) = &app.desk.prefs.backup.phase else {
        panic!("Backup did not finish before closing")
    };
    assert_eq!(
        backup::preview(path, &Names::default())?.included.profiles,
        1
    );
    assert_eq!(fs::read_dir(folder.path())?.count(), 1);
    Ok(())
}

#[test]
fn a_backup_failure_on_the_quit_tick_cannot_keep_the_app_mic_open() {
    use crate::catalog::levels::{
        Flow::{Capture, Playback},
        surround::Session,
    };
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
    app.app_audio
        .insert(Capture, Session::simulated_app_mic(0x555).into());
    app.app_audio.get_mut(&Capture).unwrap().keep_mic = true;
    app.app_audio.insert(
        Playback,
        Session::simulated_monitor(0x555, Default::default()).into(),
    );
    app.desk.prefs.backup.phase =
        Phase::Writing(Pending::completed(Err(anyhow::anyhow!("private path"))));
    let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
    assert!(!app.app_audio[&Capture].opened());
    assert!(app.app_audio[&Playback].opened());
    assert!(!app.exit_after_io && !app.closing);
    assert_eq!(app.desk.message.as_deref(), Some(WRITE_ERROR));
}

#[test]
fn a_failed_backup_cannot_keep_stream_mixer_capturing_after_quit() {
    use crate::catalog::levels::surround::broadcast::{MIC, Session};
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
    app.mixer.session = Some(Session::simulated_stream_mic());
    assert!(app.mixer.session.as_ref().unwrap().feed(MIC).is_some());
    app.desk.prefs.backup.phase =
        Phase::Writing(Pending::completed(Err(anyhow::anyhow!("private path"))));
    let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
    assert!(!app.mixer.session.as_ref().unwrap().started());
    assert!(!app.exit_after_io && !app.closing);
    assert_eq!(app.desk.message.as_deref(), Some(WRITE_ERROR));
}

#[test]
fn a_failed_backup_stops_a_pending_tray_exit_without_exposing_the_path() -> Result<()> {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
    let (tx, rx) = std::sync::mpsc::channel();
    app.desk.prefs.backup.phase = Phase::Writing(Pending::spawn(move || {
        rx.recv_timeout(Duration::from_secs(10))?;
        anyhow::bail!("private path")
    })?);
    let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
    assert!(app.exit_after_io && !app.closing);
    tx.send(())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.exit_after_io {
        assert!(Instant::now() < deadline, "Waiting for failed export");
        let _ = ctx.run_logic(&RawInput::default(), |ctx| app.poll_tray(ctx));
        std::thread::yield_now();
    }
    assert!(!app.closing);
    assert!(matches!(
        app.desk.prefs.backup.phase,
        Phase::Error(WRITE_ERROR)
    ));
    assert_eq!(app.desk.message.as_deref(), Some(WRITE_ERROR));
    Ok(())
}
