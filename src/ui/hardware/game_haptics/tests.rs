use super::*;
use crate::chroma::testing::{registration, send, with_server};
use serde_json::json;

fn cue() -> Cue {
    Cue {
        title: "Save".into(),
        event: "Turn_Haptic".into(),
        zones: Zone::ALL.into(),
        ..Cue::default()
    }
}

fn render(ctx: &Context, run: impl FnMut(&mut Ui)) -> Vec<String> {
    let mut run = run;
    let frame = crate::ui::offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(280., 2100.))),
            ..Default::default()
        },
        |ui| {
            ui.set_width(234.);
            run(ui);
        },
    );
    frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => {
                assert!(
                    t.galley.size().x <= 235.,
                    "{:?} {:?} {}",
                    Language::current(),
                    t.galley.size(),
                    t.galley.text()
                );
                Some(t.galley.text().to_owned())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn editor_wraps_in_all_languages_and_keeps_saved_identifiers_verbatim() {
    let before = Language::current();
    let ctx = Context::default();
    ctx.set_pixels_per_point(1.5);
    let mut draft = Draft::new(None, cue());
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        let labels = render(&ctx, |ui| {
            assert!(matches!(draft.show(ui, &[]), editor::Outcome::Keep));
            editor::summary(ui, &cue());
        });
        for label in [
            "Save",
            "Turn_Haptic",
            tr("Haptic zones"),
            tr("Maximum device level"),
            tr("Time between pulses (ms)"),
        ] {
            assert!(labels.iter().any(|s| s == label), "{lang:?} {label}");
        }
        if lang == Language::German {
            assert!(labels.iter().any(|s| s == "Maximale Gerätestufe"));
        }
        assert!(!draft.dirty());
    }
    before.activate();
}

#[test]
fn game_selection_never_grants_playback_on_open_or_transfers_to_a_new_session() {
    let ctx = Context::default();
    ctx.set_pixels_per_point(1.5);
    let before = Language::current();
    let mut selection = BTreeSet::new();
    let mut allow = false;
    with_server(|feed, port| {
        let open = || {
            let mut game = registration("Save", "game");
            game["unsynapsed_haptics"] = 1.into();
            let reply = send(port, "POST", "/razer/chromasdk", &game);
            reply["sessionid"].as_u64().unwrap() as u16
        };
        let first = open();
        let fire = |name| send(first, "POST", "/chromasdk/event", &json!({"name": name}));
        fire("Turn_Chroma");
        assert!(recent(&feed.applications(), &[]).is_empty());
        fire("Turn_Haptic");
        let names = recent(&feed.applications(), &[]);
        assert_eq!(names, [("Save".into(), "Turn_Haptic".into())].into());
        assert!(recent(&feed.applications(), &[cue()]).is_empty());
        let mut apps = feed.applications();
        let current = apps[0].session;
        // An old positive report is still visible in the lighting list,
        // but the seat editor must show that it needs a fresh report.
        apps[0].focus_reported = true;
        apps[0].foreground = true;
        apps[0].haptic_focus_expired = true;
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let labels = render(&ctx, |ui| {
                assert!(!select_sessions(
                    ui,
                    &apps,
                    &[cue()],
                    &mut selection,
                    &mut allow,
                    true
                ));
            });
            assert!(selection.is_empty() && !allow);
            assert!(labels.iter().any(|s| s.contains("Save")));
            assert!(labels.iter().any(|s| s == tr("Game focus required")));
            assert!(!labels.iter().any(|s| s == tr("In focus")));
        }
        selection.insert(current);
        allow = true;
        send(first, "DELETE", "/chromasdk", &json!(null));
        let second = open();
        let apps = feed.applications();
        assert_ne!(current, apps[0].session);
        render(&ctx, |ui| {
            assert!(!select_sessions(
                ui,
                &apps,
                &[cue()],
                &mut selection,
                &mut allow,
                true
            ));
        });
        assert!(selection.is_empty() && !allow);
        send(second, "DELETE", "/chromasdk", &json!(null));
    });
    before.activate();
}

#[test]
fn a_library_load_and_save_stay_under_the_reviewed_device_folder() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut panel = Panel::default();
    let unit = Unit::new(0xf45, b"seat", 1);
    let complete = |panel: &mut Panel| {
        let result = panel
            .pending
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(8))
            .unwrap();
        let (tx, rx) = mpsc::channel();
        tx.send(result).unwrap();
        panel.pending = Some(rx);
        panel.poll(&ctx);
        assert!(!panel.pending());
    };
    unsynapsed_engine::simulation::with_library_root(temp.path(), || panel.load(unit));
    complete(&mut panel);
    assert!(panel.library.as_ref().unwrap().cues().is_empty());
    panel.selected.insert(42);
    panel.allow_unknown_focus = true;
    panel.save(vec![cue()]);
    complete(&mut panel);
    assert!(panel.selected.is_empty() && !panel.allow_unknown_focus);
    assert_eq!(panel.library.unwrap().cues(), &[cue()]);
    assert!(
        temp.path()
            .join("devices")
            .join(unit.folder())
            .join("game-haptics.json")
            .is_file()
    );
}
