//! Private generated files and offscreen clicks. No application is launched.
use super::*;
use crate::ui::{
    offscreen_frame,
    profiles::{Group, names::Action},
};
use std::{path::PathBuf, time::Instant};

const MODEL: u16 = 600;

fn fixture(root: &Path) -> Result<PathBuf> {
    let path = root.join("Emily3");
    let write = |file: &str, body: &str| -> Result<()> {
        let f = path.join(file);
        fs::create_dir_all(f.parent().unwrap())?;
        fs::write(f, body)?;
        Ok(())
    };
    write(
        "Devices/600/Profiles/item.xml",
        "<Profile><Name>Desk</Name><ProfileId>one</ProfileId></Profile>",
    )?;
    write("Devices/600/Features/one/item.xml",
        "<GamingMode><State>GameLaunched</State><DisableAltTabState>1</DisableAltTabState>
        <DisableAltF4State>0</DisableAltF4State><DisableWindowsKeyState>1</DisableWindowsKeyState></GamingMode>")?;
    write("LinkedGames/item.xml",
        "<LinkedGames><GameEntryGUID>title</GameEntryGUID>
        <LinkedDeviceProfile><Item><Key><unsignedInt>600</unsignedInt></Key>
        <Value><Profile><ProfileId>one</ProfileId></Profile></Value></Item></LinkedDeviceProfile></LinkedGames>")?;
    write(
        "GameSignatureList.xml",
        r#"<GameSignatureList><GameSignatureList><GameSignature>
        <EntryGUID>title</EntryGUID><DefaultExe>C:\private-details\Editor.exe</DefaultExe>
        </GameSignature></GameSignatureList></GameSignatureList>"#,
    )?;
    Ok(path)
}

fn fake_binary(root: &Path, name: &str) -> Result<PathBuf> {
    let path = root.join(name);
    #[cfg(windows)]
    fs::write(&path, b"MZstub")?;
    #[cfg(target_os = "linux")]
    fs::write(&path, b"\x7fELFok")?;
    #[cfg(target_os = "macos")]
    fs::write(&path, b"\xfe\xed\xfa\xcfok")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(path)
}

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>, scale: f32) -> FullOutput {
    let mut input = RawInput {
        events,
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(345., 2200.))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    offscreen_frame(ctx, input, |ui| app.migration_settings(ui))
}

fn click(ctx: &Context, app: &mut App, text: &str) {
    let pos = frame(ctx, app, vec![], 1.)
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
            1.,
        );
    }
    let panel = &mut app.desk.prefs.migration;
    let deadline = Instant::now() + Duration::from_secs(10);
    while matches!(panel.phase, Phase::Reading(_) | Phase::Staging(_)) {
        assert!(Instant::now() < deadline);
        panel.poll(ctx);
        std::thread::yield_now();
    }
}

fn fit(ctx: &Context, app: &mut App, action: &str) {
    for &language in Language::ALL {
        language.activate();
        configure_fonts(ctx);
        for scale in [1., 1.5] {
            let mut found = false;
            for s in frame(ctx, app, vec![], scale).shapes {
                if let Shape::Text(t) = s.shape {
                    let text = t.galley.text();
                    if !text.is_empty() {
                        assert!(!text.contains("private-details"));
                        assert!(
                            s.clip_rect
                                .expand(1.)
                                .contains_rect(t.visual_bounding_rect()),
                            "{language:?} at {scale}: {text:?}"
                        );
                        found |= text == tr(action);
                    }
                }
            }
            assert!(found, "{language:?} at {scale}: {action:?}");
        }
    }
    Language::English.activate();
    configure_fonts(ctx);
}

#[test]
fn inert_migration_uses_reviewed_aliases_and_requires_a_separate_game_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    configure(&ctx);
    let (mut app, script) = App::scripted(&ctx);
    let prefs = dir.path().join("desktop.json");
    let lib = dir.path().join("library.json");
    app.desk.prefs.test_file = Some(prefs.clone());
    app.library
        .products
        .entry(MODEL)
        .or_default()
        .entries
        .insert("Desk".into(), Default::default());
    let previous = app.desk.prefs.data.clone();
    fs::write(&prefs, serde_json::to_vec(&previous)?)?;
    let original = serde_json::to_vec(&app.library)?;
    fs::write(&lib, &original)?;
    let path = fixture(dir.path())?;
    let editor = fake_binary(
        dir.path(),
        if cfg!(windows) {
            "Editor.exe"
        } else {
            "Editor"
        },
    )?;
    let other = fake_binary(dir.path(), "Another.exe")?;
    let start = |app: &mut App| {
        app.desk.prefs.migration.path = path.display().to_string();
        click(&ctx, app, "Preview");
        assert!(matches!(&app.desk.prefs.migration.phase,Phase::Select(s) if !select::chosen(s)));
        click(&ctx, app, "Select all");
        assert!(matches!(&app.desk.prefs.migration.phase,Phase::Select(s) if select::chosen(s)));
    };
    start(&mut app);
    fit(&ctx, &mut app, "Review import");
    click(&ctx, &mut app, "Review import");
    fit(&ctx, &mut app, "Choose an application");
    click(&ctx, &mut app, "Change selection");
    assert!(matches!(&app.desk.prefs.migration.phase,Phase::Select(s) if select::chosen(s)));
    click(&ctx, &mut app, "Review import");
    app.desk.prefs.data.start_in_tray = !previous.start_in_tray;
    click(&ctx, &mut app, "Add to this workspace");
    assert!(matches!(app.desk.prefs.migration.phase, Phase::Failed(_)));
    assert_eq!(fs::read(&lib)?, original);
    assert!(Preferences::read(&prefs)? == previous);
    app.desk.prefs.data = previous.clone();
    click(&ctx, &mut app, "Cancel");
    start(&mut app);
    click(&ctx, &mut app, "Review import");
    let Phase::Review(plan) = &mut app.desk.prefs.migration.phase else {
        panic!()
    };
    assert_eq!(plan.games[0].profiles[0].name, "Desk (2)");
    assert!(plan.choose(0, &other).is_err());
    assert!(plan.picks.is_empty());
    plan.choose(0, &editor)?;
    assert!(app.game_links().is_empty() && app.imported_game_links().is_empty());
    click(&ctx, &mut app, "Add to this workspace");
    assert!(app.writing_import());
    assert!(app.complete_workspace_save()?.is_some());
    assert!(app.game_links().is_empty() && app.local_approvals().is_empty());
    assert_eq!(app.library.products[&MODEL].selected, "Default");
    let mut expected = previous;
    let link = app.imported_game_links()[0].clone();
    assert_eq!(link.profiles[0].profile, "Desk (2)");
    expected.imported_games.push(link.clone());
    assert!(Preferences::read(&prefs)? == expected);
    assert!(!fs::read_to_string(&prefs)?.contains("private-details"));
    expected.imported_games.push(link);
    assert!(Preferences::decode(Some(&serde_json::to_vec(&expected)?)).is_err());
    start(&mut app);
    click(&ctx, &mut app, "Review import");
    let Phase::Review(plan) = &mut app.desk.prefs.migration.phase else {
        panic!()
    };
    assert!(!plan.changed());
    assert!(plan.choose(0, &editor).is_err());
    click(&ctx, &mut app, "Cancel");
    let group = Group::Catalog(MODEL);
    app.save_profile_name(group, Action::Rename, "Desk (2)", "Work", None)?;
    app.complete_workspace_save()?;
    assert_eq!(app.imported_game_links()[0].profiles[0].profile, "Work");
    let mut next = app.library.clone();
    assert!(next.remove_product_profile(MODEL, "Work"));
    app.save_profile_links(next, group, "Work", None, true)?;
    app.complete_workspace_save()?;
    assert!(Preferences::read(&prefs)?.imported_games.is_empty());
    assert!(app.game_links().is_empty() && app.local_approvals().is_empty());
    assert!(script.next_request().is_none());
    Ok(())
}

#[test]
fn legacy_profile_can_be_reviewed_and_added_without_touching_hardware() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    configure(&ctx);
    let (mut app, script) = App::scripted(&ctx);
    let prefs = dir.path().join("desktop.json");
    app.desk.prefs.test_file = Some(prefs.clone());
    fs::write(&prefs, serde_json::to_vec(&app.desk.prefs.data)?)?;
    let original = serde_json::to_vec(&app.library)?;
    fs::write(dir.path().join("library.json"), &original)?;
    let file = dir.path().join("profile.xml");
    let xml = r#"<Profile><ProfileName>Desk</ProfileName>
        <UUID>46EF7F3E-3C8F-4BF1-8595-608F6FF8BE01</UUID>
        <Device><VID>5426</VID><PID>282</PID></Device>
        <Keymap><ActiveKeymap>1</ActiveKeymap>
        <KeymapItem><KeymapIndex>1</KeymapIndex><KeyList>
        <Key id="070004"><Assignment id="SINGLEKEY"><HID>070005</HID></Assignment></Key>
        </KeyList></KeymapItem><KeymapItem><KeymapIndex>2</KeymapIndex></KeymapItem>
        </Keymap></Profile>"#;
    fs::write(&file, xml)?;
    fit(&ctx, &mut app, "Open a profile");
    app.desk.prefs.migration.path = file.display().to_string();
    click(&ctx, &mut app, "Preview");
    assert!(matches!(&app.desk.prefs.migration.phase, Phase::Select(s)
        if s.synapse2 && !select::chosen(s) && s.profiles[0].supported));
    click(&ctx, &mut app, "Select all");
    fit(&ctx, &mut app, "Review import");
    click(&ctx, &mut app, "Review import");
    assert_eq!(serde_json::to_vec(&app.library)?, original);
    fit(&ctx, &mut app, "Add to this workspace");
    click(&ctx, &mut app, "Add to this workspace");
    assert!(app.writing_import());
    assert!(app.complete_workspace_save()?.is_some());
    let set = &app.library.products[&0x011a];
    assert_eq!(set.entries["Desk"][0].len(), 1);
    // This is the first profile for this device. Selecting it locally
    // must not arm playback or send it to hardware.
    assert_eq!(set.selected, "Desk");
    assert!(set.onboard.is_empty());
    assert!(app.game_links().is_empty() && app.local_approvals().is_empty());
    assert!(script.next_request().is_none());
    assert_eq!(fs::read_to_string(file)?, xml);
    Ok(())
}
