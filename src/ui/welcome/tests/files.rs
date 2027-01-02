//! Exercise setup and the normal file review together with temporary sources.
use super::super::source::{BACKUP_HINT, LEGACY_HINT, MACRO_HINT, NATIVE_HINT, SHARE_HINT};
use super::*;
use serde_json::json;
use synapse::profiles::fixtures::envelope;

fn setup(ctx: &Context, path: &Path) -> App {
    let mut app = App::workspace(ctx);
    let mut welcome = Welcome::new();
    welcome.step = Step::Import;
    welcome.drop_file(path);
    app.welcome = Some(welcome);
    app
}

fn wait_for(ctx: &Context, app: &mut App, text: &str) -> Result<()> {
    let start = std::time::Instant::now();
    loop {
        let output = frame(ctx, app, Vec::new());
        if output.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text().eq_ignore_ascii_case(text)),
        ) {
            return Ok(());
        }
        let welcome = app.welcome.as_ref().unwrap();
        ensure!(welcome.error.is_none(), "{:?}", welcome.error);
        if start.elapsed() >= Duration::from_secs(8) {
            let labels = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            anyhow::bail!("Missing {text} in {labels:?}");
        }
        std::thread::yield_now();
    }
}

fn share(path: &Path, profiles: bool) -> Result<()> {
    let mut data = json!({
        "macros": [
            envelope("Tap", json!({"guid":"a","macroEvents":[
                {"Type":4,"Text":"A"}, {"Type":2,"MouseEvent":{"MouseButton":6}}
            ]}))?,
            envelope("Standalone", json!({"guid":"b","macroEvents":[{"Type":0,"Number":0.02}]}))?
        ]
    });
    if profiles {
        data["productId"] = json!(719);
        data["profiles"] = json!([envelope(
            "Office",
            json!({"guid":"p","mappings":[
                {"inputID":"KEY_D","outputType":"macroGroup","macroGroup":{"guid":"a","macroPlaybackOption":"Once"}}
            ]})
        )?]);
    }
    std::fs::write(path, serde_json::to_vec(&data)?)?;
    Ok(())
}

#[test]
fn setup_reviews_share_profiles_and_only_their_assigned_macros() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mixed.SYNAPSE4");
    share(&path, true)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &path);
    click(&ctx, &mut app, "Device profiles");
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Import profiles")?;
    wait_for(&ctx, &mut app, "Include Synapse playback delays")?;
    std::fs::write(&path, "changed after review")?;
    click(&ctx, &mut app, "Review");
    wait_for(&ctx, &mut app, "Review your import")?;
    wait_for(&ctx, &mut app, "Synapse import details · 1")?;
    let preview = app.welcome.as_ref().unwrap().review.as_ref().unwrap();
    assert!(!preview.macros_only);
    assert_eq!(preview.after.macros.len(), 1);
    assert_eq!(preview.after.macros[0].name, "Tap");
    assert_eq!(preview.after.products.len(), 1);
    assert_eq!(
        preview.after.products[&719].entries["Office"][0]["KEY_D"]
            .name
            .as_deref(),
        Some("Tap")
    );
    assert_eq!(preview.before, app.library);
    click(&ctx, &mut app, "Back");
    let welcome = app.welcome.as_ref().unwrap();
    assert_eq!(welcome.source(), Some(path.clone()));
    assert!(welcome.review.is_none() && welcome.profiles && !welcome.macros);
    assert_eq!(std::fs::read_to_string(path)?, "changed after review");
    Ok(())
}

#[test]
fn setup_macro_only_share_reviews_timing_and_wheel_before_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("macros.synapse4");
    share(&path, false)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &path);
    click(&ctx, &mut app, "Macros");
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Include Synapse playback delays")?;
    click(&ctx, &mut app, "Cancel");
    let welcome = app.welcome.as_ref().unwrap();
    assert_eq!(welcome.source(), Some(path.clone()));
    assert!(welcome.review.is_none() && !welcome.profiles && welcome.macros);
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Include Synapse playback delays")?;
    click(&ctx, &mut app, "Include Synapse playback delays");
    click(&ctx, &mut app, "Use older wheel codes (6 up, 7 down)");
    std::fs::write(&path, "changed after review")?;
    click(&ctx, &mut app, "Review");
    wait_for(&ctx, &mut app, "Review your import")?;
    let preview = app.welcome.as_ref().unwrap().review.as_ref().unwrap();
    assert!(preview.macros_only && preview.after.products.is_empty());
    assert_eq!(preview.after.macros.len(), 2);
    use crate::bindings::Step as Row;
    let tap = preview
        .after
        .macros
        .iter()
        .find(|m| m.name == "Tap")
        .unwrap();
    assert_eq!(
        tap.steps,
        [
            Row::Text("A".into()),
            Row::Delay(500),
            Row::Wheel(true),
            Row::Delay(20)
        ]
    );
    assert!(app.library.macros.is_empty());
    assert_eq!(std::fs::read_to_string(path)?, "changed after review");
    Ok(())
}

#[test]
fn setup_opens_native_profile_file_and_keeps_source_on_cancel() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut library = Library::default();
    let mut profile = Profile {
        name: "Office".into(),
        games: "private-example.exe".into(),
        ..Default::default()
    };
    profile
        .maps
        .insert(3, Binding::new(ActionKind::MacroRepeat));
    profile.macro_names.insert(3, "Root".into());
    library.profiles.push(profile);
    library.macros = vec![
        Sequence {
            name: "Root".into(),
            steps: vec![crate::bindings::Step::Macro("Nested".into())],
        },
        Sequence {
            name: "Nested".into(),
            steps: vec![crate::bindings::Step::Delay(35)],
        },
        Sequence {
            name: "Unrelated".into(),
            steps: vec![crate::bindings::Step::Delay(56)],
        },
    ];
    let path = crate::profile_file::File::library(&library, WIRED)?.export(dir.path())?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &path);
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Import profiles")?;
    click(&ctx, &mut app, "Cancel");
    let welcome = app.welcome.as_ref().unwrap();
    assert!(welcome.review.is_none() && welcome.profiles && !welcome.macros);
    assert_eq!(welcome.source(), Some(path.clone()));
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Import profiles")?;
    click(&ctx, &mut app, "Review");
    wait_for(&ctx, &mut app, "Review your import")?;
    let preview = app.welcome.as_ref().unwrap().review.as_ref().unwrap();
    assert_eq!(preview.after.profiles[0].name, "Office");
    assert!(preview.after.profiles[0].games.is_empty());
    assert_eq!(preview.after.profiles[0].macro_names[&3], "Root");
    assert_eq!(preview.after.macros.len(), 2);
    assert!(preview.after.macros.contains(&library.macros[0]));
    assert!(preview.after.macros.contains(&library.macros[1]));
    assert_eq!(preview.before, app.library);
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn setup_respects_scope_for_browsed_pasted_and_replaced_sources() -> Result<()> {
    use file_browser::{Browser, Kind};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mixed.synapse4");
    share(&path, true)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &path);
    let welcome = app.welcome.as_mut().unwrap();
    assert!(!welcome.profiles && !welcome.macros);
    welcome.path = format!("  \"{}\" ", path.display());
    welcome.suggest_scope(None);
    assert_eq!(welcome.source().as_ref(), Some(&path));
    assert!(!welcome.profiles && !welcome.macros);
    for kind in [Kind::Profiles, Kind::Macros] {
        let (tx, rx) = std::sync::mpsc::channel();
        app.welcome.as_mut().unwrap().browser = Browser::Native(kind, rx);
        tx.send(Ok(Some(path.clone()))).unwrap();
        frame(&ctx, &mut app, vec![]);
        let welcome = app.welcome.as_ref().unwrap();
        assert_eq!(welcome.profiles, kind == Kind::Profiles);
        assert_eq!(welcome.macros, kind == Kind::Macros);
    }
    click(&ctx, &mut app, "Device profiles");
    let welcome = app.welcome.as_mut().unwrap();
    welcome.drop_file(&dir.path().join("unrelated.xml"));
    assert!(welcome.profiles && !welcome.macros);
    welcome.drop_file(&path);
    assert!(welcome.profiles && !welcome.macros);
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Import profiles")?;
    let before = app.library.clone();
    app.library.macros.push(Sequence {
        name: "Unrelated edit".into(),
        steps: vec![crate::bindings::Step::Delay(10)],
    });
    click(&ctx, &mut app, "Review");
    wait_for(&ctx, &mut app, "Review your import")?;
    // The normal commit guard compares the library against this exact snapshot.
    let preview = app.welcome.as_ref().unwrap().review.as_ref().unwrap();
    assert_eq!(preview.before, before);
    assert_ne!(preview.before, app.library);
    Ok(())
}

#[test]
fn setup_rejects_wrong_scope_and_nonlocal_paths_before_decoding() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let read = |path: &Path, profiles, macros| {
        stage(
            path,
            Library::default().into(),
            route(WIRED).model,
            profiles,
            macros,
            &AtomicBool::new(false),
        )
        .err()
        .expect("invalid source must be rejected")
        .to_string()
    };
    assert_eq!(
        read(&dir.path().join("mixed.synapse4"), true, true),
        SHARE_HINT
    );
    for profiles in [false, true] {
        assert_eq!(
            read(&dir.path().join("local.unsynapsed"), profiles, true),
            NATIVE_HINT
        );
    }
    assert_eq!(read(&dir.path().join("macro.xml"), true, false), MACRO_HINT);
    assert_eq!(
        read(&dir.path().join("other.synapse3"), true, false),
        LEGACY_HINT
    );
    assert_eq!(
        read(&dir.path().join("other.unsynapsed-backup"), true, true),
        BACKUP_HINT
    );
    for name in ["macro.xml", "profile.unsynapsed", "mixed.synapse4"] {
        assert_eq!(
            read(Path::new(name), true, false),
            "Choose a file on a local drive"
        );
    }
    #[cfg(windows)]
    assert_eq!(
        read(Path::new(r"\\server\share\package.synapse4"), false, true),
        "Choose a file on a local drive"
    );
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn setup_folder_uses_conversion_options_and_keeps_the_missing_profiles_warning() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("macros.synapse4");
    share(&path, false)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, dir.path());
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Include Synapse playback delays")?;
    click(&ctx, &mut app, "Review");
    wait_for(&ctx, &mut app, "Review your import")?;
    let preview = app.welcome.as_ref().unwrap().review.as_ref().unwrap();
    assert!(preview.macros_only && preview.report.contains("Only macros were found"));
    assert_eq!(preview.after.macros.len(), 2);
    let imported = preview.after.clone();
    click(&ctx, &mut app, "Back");
    app.library = imported.clone();
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Include Synapse playback delays")?;
    click(&ctx, &mut app, "Review");
    wait_for(&ctx, &mut app, "No new changes")?;
    let preview = app.welcome.as_ref().unwrap().review.as_ref().unwrap();
    assert_eq!(preview.before, imported);
    assert_eq!(preview.after, imported);
    Ok(())
}

#[test]
fn setup_offers_display_review_for_screen_movement_without_importing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("movement.synapse4");
    let bytes = serde_json::to_vec(&json!({"macros":[
        envelope("Pointer",json!({"guid":"a","macroEvents":[
            {"Type":3,"MouseEvent":{"Buffer":[{"x":10,"y":10,"time":2}]}}
        ]}))?
    ]}))?;
    std::fs::write(&path, &bytes)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &path);
    click(&ctx, &mut app, "Macros");
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Original screen size and scale")?;
    wait_for(&ctx, &mut app, "Source screen origin")?;
    click(&ctx, &mut app, "Cancel");
    assert!(app.welcome.as_ref().unwrap().review.is_none());
    assert!(app.library.macros.is_empty());
    assert_eq!(std::fs::read(&path)?, bytes);
    Ok(())
}

#[test]
fn setup_cancel_wins_over_a_file_picker_ready_on_the_same_frame() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mixed.synapse4");
    share(&path, true)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &path);
    click(&ctx, &mut app, "Device profiles");
    let prepared = stage(
        &path,
        app.library.clone().into(),
        route(app.pid).model,
        true,
        false,
        &AtomicBool::new(false),
    )?;
    let (pending, tx) = Pending::channel();
    app.welcome.as_mut().unwrap().pending = Some(pending);
    click_before_release(&ctx, &mut app, "Cancel", || {
        tx.send(Ok((prepared, None))).unwrap();
    });
    let output = frame(&ctx, &mut app, vec![]);
    assert!(
        output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "Review import"))
    );
    let welcome = app.welcome.as_ref().unwrap();
    assert!(welcome.pending.is_none() && welcome.review.is_none());
    assert_eq!(welcome.source(), Some(path));
    assert!(welcome.profiles && !welcome.macros);
    assert!(app.library == Library::default());
    Ok(())
}

#[test]
fn setup_back_discards_late_pickers_and_resumes_the_same_folder() -> Result<()> {
    use file_browser::{Browser, Kind};
    let dir = tempfile::tempdir()?;
    // A directory is still a directory when its name resembles a package.
    let folder = dir.path().join("archive.synapse4");
    std::fs::create_dir(&folder)?;
    share(&folder.join("mixed.synapse4"), true)?;
    let ctx = Context::default();
    let mut app = setup(&ctx, &folder);
    let welcome = app.welcome.as_mut().unwrap();
    welcome.scan_started = true;
    let (tx, rx) = std::sync::mpsc::channel();
    welcome.browser = Browser::Native(Kind::Folder, rx);
    tx.send(Ok(Some(folder.clone()))).unwrap();
    frame(&ctx, &mut app, vec![]);
    let welcome = app.welcome.as_mut().unwrap();
    assert!(welcome.profiles && welcome.macros);
    let (tx, rx) = std::sync::mpsc::channel();
    welcome.browser = Browser::Native(Kind::Profiles, rx);
    click(&ctx, &mut app, "Back");
    assert!(tx.send(Ok(Some(folder.join("mixed.synapse4")))).is_err());
    click(&ctx, &mut app, "Import profiles and macros…");
    let welcome = app.welcome.as_ref().unwrap();
    assert!(welcome.step == Step::Import && welcome.profiles && welcome.macros);
    assert_eq!(welcome.source(), Some(folder));
    click(&ctx, &mut app, "Review import");
    wait_for(&ctx, &mut app, "Include Synapse playback delays")?;
    click(&ctx, &mut app, "Cancel");
    assert!(app.library.macros.is_empty());
    Ok(())
}

#[test]
fn setup_localizes_file_reviews_and_routes_in_every_language() {
    let ctx = Context::default();
    configure(&ctx);
    let original = Language::current();
    for &language in Language::ALL {
        language.activate();
        configure_fonts(&ctx);
        if language == Language::German {
            assert_eq!(tr("Device profiles"), "Geräteprofile");
        }
        for (suffix, hint, allowed) in [
            ("synapse4", SHARE_HINT, false),
            ("unsynapsed", NATIVE_HINT, true),
            ("synapse3", LEGACY_HINT, true),
            ("RazerSynapse", LEGACY_HINT, true),
            ("unsynapsed-backup", BACKUP_HINT, false),
        ] {
            let mut welcome = Welcome::new();
            welcome.drop_file(&PathBuf::from("Save").with_extension(suffix));
            if language != Language::English {
                assert_ne!(tr(hint), hint, "{language:?}");
            }
            assert_eq!(notice(hint), tr(hint));
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(280.);
                assert_eq!(welcome.scope(ui), allowed);
            });
            assert!(
                frame.shapes.iter().any(|s| matches!(
                    &s.shape, Shape::Text(t) if t.galley.text() == tr(hint)
                        && t.galley.size().x <= 281.
                )),
                "{language:?} · {suffix}"
            );
        }
    }
    original.activate();
}
