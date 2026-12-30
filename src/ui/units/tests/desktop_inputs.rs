//! Two simulated devices can expose identical key events. Never start a
//! listener, query a window or send an input to test workspace ownership.
use super::*;
use crate::{
    game_input::{Config, Session},
    games::{Game, LocalKeys},
    hotkeys::Chord,
    product::Assignment,
};
use anyhow::Result;

const BOARD: u16 = 0x021b;
const APP: &str = "player.exe";

fn review(app: &mut App, root: &tempfile::TempDir, pid: u16, remember: bool) -> Result<()> {
    app.test_desktop(root);
    app.hardware.connected = vec![pid];
    let path = root.path().join(APP);
    std::fs::write(&path, [])?;
    let set = app.library.products.entry(pid).or_default();
    let profile = set.selected.clone();
    set.entries.get_mut(&profile).unwrap()[0].insert(
        "KEY_A".into(),
        Assignment {
            binding: Binding::new(ActionKind::Disabled),
            name: None,
        },
    );
    let game = Game {
        program: Some(path.clone()),
        keyboard: Some(LocalKeys {
            model: pid,
            profile: profile.clone(),
        }),
        ..Game::new_link()
    };
    let mut config = Config::linked(&PRODUCTS[&pid], set, &[], Default::default())?;
    let unit = *app
        .hardware
        .arrivals
        .entry(pid)
        .or_insert_with(|| Unit::new(pid, b"main", 1));
    config.bind_input(pid, unit, None)?;
    assert!(config.needs_filter() && config.conflicts_with(4));
    let approval = config.approval(&game)?;
    assert!(app.save_game_links(BTreeMap::from([(APP.into(), game)])));
    if remember {
        assert!(app.save_input_approvals(&[(APP.into(), Some(approval))]));
    }
    app.games.focus = Some(path.clone());
    app.game_keys.stage_reviewed_link(Session::new(
        pid,
        profile,
        APP.into(),
        path,
        config,
        &app.worker,
    )?);
    Ok(())
}

fn add_peer(
    window: &mut Window,
    ctx: &Context,
    unit: Unit,
    root: &tempfile::TempDir,
    remember: bool,
) -> Result<()> {
    let mut app = Box::new(App::with_art(ctx, window.main.artwork.clone()));
    app.game_keys = game_keys::State::hidden();
    app.devices.current = Some((unit, window.peers.len() + 1));
    app.hardware.arrivals.insert(unit.pid, unit);
    review(&mut app, root, unit.pid, remember)?;
    window.peers.insert(unit, app);
    window.main.hardware.units.push(unit);
    Ok(())
}

fn owns(app: &App, pid: u16) -> bool {
    let linked = app.linked_claims(APP, &app.game_links()[APP], pid);
    assert_eq!(linked, app.foreground_inputs(pid));
    linked
}

#[test]
fn numbered_editors_never_compete_with_the_main_editor_or_each_other() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let main = tempfile::tempdir()?;
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let a = Unit::new(BOARD, b"left", 1);
    let b = Unit::new(BOARD, b"right", 1);
    let primary = 0x0113;
    review(&mut window.main, &main, primary, true)?;
    add_peer(&mut window, &ctx, a, &first, true)?;
    add_peer(&mut window, &ctx, b, &second, false)?;
    let settings =
        [&main, &first, &second].map(|d| std::fs::read(d.path().join("desktop.json")).unwrap());
    for selected in [None, Some(a), Some(b), Some(b), None, Some(b), Some(a)] {
        assert!(window.focus_workspace(selected));
        assert!(window.sync_desktop_access());
        assert_eq!(owns(&window.main, primary), selected.is_none());
        assert_eq!(owns(&window.peers[&a], BOARD), selected == Some(a));
        assert_eq!(owns(&window.peers[&b], BOARD), selected == Some(b));
        assert!(window.peers[&a].game_links()[APP].local_approval.is_some());
        assert!(window.peers[&b].game_links()[APP].local_approval.is_none());
    }
    assert_eq!(
        settings,
        [&main, &first, &second].map(|d| std::fs::read(d.path().join("desktop.json")).unwrap())
    );
    Ok(())
}

#[test]
fn only_a_single_verified_retained_connection_can_use_saved_desktop_approval() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let a = Unit::new(BOARD, b"left", 1);
    let b = Unit::new(BOARD, b"right", 1);
    add_peer(&mut window, &ctx, a, &first, true)?;
    add_peer(&mut window, &ctx, b, &second, true)?;
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&a], BOARD) && !owns(&window.peers[&b], BOARD));
    window.main.hardware.units = vec![b];
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&a], BOARD) && owns(&window.peers[&b], BOARD));
    let replacement = Unit::new(BOARD, b"right", 2);
    window.main.hardware.units = vec![replacement];
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&b], BOARD));
    let mut peer = window.peers.remove(&b).unwrap();
    peer.devices.current = Some((replacement, 2));
    window.peers.insert(replacement, peer);
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&replacement], BOARD));
    window
        .peers
        .get_mut(&replacement)
        .unwrap()
        .hardware
        .arrivals
        .insert(BOARD, replacement);
    assert!(window.sync_desktop_access());
    assert!(owns(&window.peers[&replacement], BOARD));
    window
        .main
        .hardware
        .refresh(Err("Scan failed".into()), false);
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&replacement], BOARD));
    window.main.hardware.refresh(
        Ok(crate::worker::Inventory {
            units: vec![replacement],
            ..Default::default()
        }),
        false,
    );
    assert!(window.sync_desktop_access());
    assert!(owns(&window.peers[&replacement], BOARD));
    window
        .peers
        .get_mut(&replacement)
        .unwrap()
        .hardware
        .refresh(Err("Peer disappeared".into()), false);
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&replacement], BOARD));
    window
        .peers
        .get_mut(&replacement)
        .unwrap()
        .hardware
        .refresh(
            Ok(crate::worker::Inventory {
                usb: vec![BOARD],
                arrivals: [(BOARD, replacement)].into(),
                ..Default::default()
            }),
            false,
        );
    assert!(window.sync_desktop_access());
    assert!(owns(&window.peers[&replacement], BOARD));
    // An explicit return to the primary library is not automatic startup.
    assert!(window.focus_workspace(Some(replacement)));
    assert!(window.focus_workspace(None));
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&replacement], BOARD));
    Ok(())
}

#[test]
fn retained_mappings_respect_the_visible_recorder_pause_and_shortcuts() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let main = tempfile::tempdir()?;
    window.main.test_desktop(&main);
    let first = tempfile::tempdir()?;
    let unit = Unit::new(BOARD, b"left", 1);
    add_peer(&mut window, &ctx, unit, &first, true)?;
    let running = |window: &mut Window| {
        assert!(window.sync_desktop_access());
        owns(&window.peers[&unit], BOARD)
    };
    let unreadable = tempfile::tempdir()?;
    std::fs::write(unreadable.path().join("desktop.json"), b"{")?;
    window.main.test_desktop(&unreadable);
    assert!(!running(&mut window));
    window.main.test_desktop(&main);
    assert!(running(&mut window));
    assert!(window.main.pause_linked_inputs(true));
    assert!(!running(&mut window));
    assert!(window.main.pause_linked_inputs(false));
    assert!(running(&mut window));
    window.main.recorder = Some(Recorder::new(0));
    assert!(!running(&mut window));
    window.main.change_device(Destination::Device(unit, BOARD));
    assert!(window.main.devices.next.is_none());
    window.main.recorder = None;
    window.main.editor.game_take = Some(crate::recorder::game::Take::arm(
        APP.into(),
        vec![4],
        Chord { usage: 61, mods: 0 },
        0,
    )?);
    assert!(!running(&mut window));
    window.main.editor.game_take = None;
    assert!(running(&mut window));
    // The same key on a different modifier combination still conflicts.
    for (usage, enabled, expected) in [(5, true, true), (4, true, false), (4, false, true)] {
        let link = serde_json::from_value(serde_json::json!({
            "chord": {"usage": usage, "mods": 1},
            "enabled": enabled,
            "action": {"Cycle": {"model": BOARD, "backward": false}}
        }))?;
        assert!(window.main.save_global_links(vec![link]));
        assert_eq!(running(&mut window), expected);
    }
    window.main.hardware.connected = vec![0x0113];
    assert!(!running(&mut window));
    window.main.hardware.connected.clear();
    assert!(running(&mut window));
    assert!(
        window.peers[&unit].game_links()[APP]
            .local_approval
            .is_some()
    );
    Ok(())
}

#[test]
fn failed_automatic_release_requires_an_explicit_selection() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let a = Unit::new(BOARD, b"left", 1);
    let b = Unit::new(BOARD, b"right", 1);
    add_peer(&mut window, &ctx, a, &first, true)?;
    assert!(window.sync_desktop_access());
    assert!(owns(&window.peers[&a], BOARD));
    add_peer(&mut window, &ctx, b, &second, true)?;
    window.main.hardware.units = vec![b];
    // Model an outgoing worker that has stopped but reported a failed
    // key release. No real input listener is necessary for this path.
    assert!(!window.sync_desktop_access_with(|app, access| {
        app.set_desktop_access(access)?;
        if app.devices.current.is_some_and(|(unit, _)| unit == a) {
            anyhow::bail!("Failed release")
        }
        Ok(())
    }));
    assert!(
        window
            .main
            .desk
            .message
            .as_deref()
            .is_some_and(|s| s.contains("Failed release"))
    );
    assert!(!owns(&window.peers[&a], BOARD));
    assert!(!owns(&window.peers[&b], BOARD));
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&b], BOARD));
    window.main.desk.message = None;
    assert!(window.focus_workspace(Some(b)));
    assert!(owns(&window.peers[&b], BOARD));
    Ok(())
}

#[test]
fn an_unconfirmed_key_release_prevents_selecting_a_second_keyboard_owner() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let first = tempfile::tempdir()?;
    let unit = Unit::new(BOARD, b"left", 1);
    add_peer(&mut window, &ctx, unit, &first, true)?;
    window.main.simulate_failed_key_release();
    for _ in 0..2 {
        assert!(window.sync_desktop_access());
        assert!(!window.focus_workspace(Some(unit)));
        assert_eq!(window.active, None);
        assert!(!owns(&window.peers[&unit], BOARD));
        assert_eq!(window.main.desk.message.as_deref(), Some("Failed release"));
        window.main.game_keys.acknowledge_release("Other message");
        window.main.desk.message = None;
    }
    window.main.game_keys.acknowledge_release("Failed release");
    assert!(window.focus_workspace(Some(unit)));
    assert!(owns(&window.peers[&unit], BOARD));
    assert!(window.focus_workspace(None));
    assert!(!window.main.can_delegate_keys());
    assert!(!window.main.stop_foreground_inputs_for_exit());
    Ok(())
}

#[test]
fn a_hidden_editors_release_warning_does_not_stall_the_main_window() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let first = tempfile::tempdir()?;
    let unit = Unit::new(BOARD, b"left", 1);
    add_peer(&mut window, &ctx, unit, &first, true)?;
    assert!(window.sync_desktop_access());
    assert!(owns(&window.peers[&unit], BOARD));
    window
        .peers
        .get_mut(&unit)
        .unwrap()
        .simulate_failed_key_release();
    assert!(!window.sync_desktop_access());
    assert!(!owns(&window.peers[&unit], BOARD));
    for _ in 0..3 {
        assert!(window.sync_desktop_access());
        assert!(!owns(&window.peers[&unit], BOARD));
    }
    assert!(window.focus_workspace(Some(unit)));
    assert!(!window.focus_workspace(None));
    window.foreground(|app| app.game_keys.acknowledge_release("Failed release"));
    assert!(window.focus_workspace(None));
    Ok(())
}

#[test]
fn an_unremembered_link_needs_selection_and_a_failed_handoff_stays_put() -> Result<()> {
    let ctx = Context::default();
    let mut window = Window::create(|| App::workspace(&ctx));
    let first = tempfile::tempdir()?;
    let unit = Unit::new(BOARD, b"left", 1);
    add_peer(&mut window, &ctx, unit, &first, false)?;
    assert!(window.sync_desktop_access());
    assert!(!owns(&window.peers[&unit], BOARD));
    window.main.shortcuts.playback_failed("Failed release");
    assert!(!window.focus_workspace(Some(unit)));
    assert_eq!(window.main.desk.message.as_deref(), Some("Failed release"));
    assert_eq!(window.active, None);
    assert!(!owns(&window.peers[&unit], BOARD));
    window.main.desk.message = None;
    assert!(window.focus_workspace(Some(unit)));
    assert_eq!(window.active, Some(unit));
    assert!(owns(&window.peers[&unit], BOARD));
    Ok(())
}
