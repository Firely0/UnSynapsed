use super::*;
use crate::{chroma::testing::with_server, worker::script::Script};
use std::sync::Arc;
use std::time::Instant;

mod approval;

fn setup(feed: &Feed) -> (App, Context, Script) {
    let ctx = Context::default();
    crate::ui::style::configure(&ctx);
    let mut app = App::workspace(&ctx);
    let (worker, script) = Worker::scripted();
    app.worker = worker;
    let _ = app.worker.chroma.set(feed.clone());
    app.page = Screen::LightingSettings;
    app.devices.game_lighting = true;
    (app, ctx, script)
}

#[test]
fn opening_settings_does_not_start_pairing() {
    with_server(|feed, _| {
        let (mut app, ctx, script) = setup(feed);
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.bridge_options(ui, |_| panic!("unexpected pairing"));
        });
        assert!(!app.bridge_busy() && !app.bridge_streaming());
        assert!(script.next_request().is_none());
    });
}

#[test]
fn oversized_code_remains_invalid_and_undo_keeps_no_pairing_data() {
    let ctx = Context::default();
    let mut draft = Draft::default();
    let mut id = Id::NULL;
    for events in [vec![], vec![Event::Paste("1".repeat(400))]] {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                id = draft.entry(ui);
                ui.memory_mut(|m| m.request_focus(id));
            },
        );
    }
    assert_eq!(draft.code.len(), 9);
    let undo = TextEdit::load_state(&ctx, id).unwrap().undoer();
    assert!(!undo.has_undo(&Default::default()) && !undo.is_in_flux());
}

fn raw(events: Vec<Event>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(284., 1600.))),
        events,
        ..Default::default()
    }
}

fn position(frame: &FullOutput, text: &str) -> Option<Pos2> {
    frame.shapes.iter().find_map(|s| {
        let Shape::Text(t) = &s.shape else {
            return None;
        };
        (t.galley.text() == text
            && !t.galley.elided
            && s.clip_rect
                .expand(1.)
                .contains_rect(t.visual_bounding_rect()))
        .then(|| t.visual_bounding_rect().center())
    })
}

#[test]
fn every_language_can_review_the_reported_capabilities_and_stop_on_a_narrow_card() {
    let old = Language::current();
    let offer = Arc::new(Offer {
        bridge: "Save".into(),
        zones: vec![
            "Primary".into(),
            "Front".into(),
            "Rear".into(),
            "Side".into(),
            "Desk".into(),
        ],
        rate: 30,
    });
    let mut missing = vec![];
    for &language in Language::ALL {
        language.activate();
        let ctx = Context::default();
        crate::ui::style::configure(&ctx);
        ctx.set_pixels_per_point(if language == Language::English {
            1.
        } else {
            1.5
        });
        for key in [
            TITLE,
            TRUST,
            OWNER,
            CODE,
            CONTROL,
            MAP,
            SHARE,
            APPROVAL,
            WAIT,
            STOP,
            OK,
            REJECT,
            WRONG,
            EXPIRED,
            CONFLICT,
            UNKNOWN,
            "Enter port {0} in your lighting app.",
        ] {
            if language != Language::English {
                assert_ne!(tr(key), key, "{language:?}");
            }
        }
        assert_eq!(notice(UNKNOWN), tr(UNKNOWN));
        assert_eq!(notice(CONFLICT), tr(CONFLICT));
        let mut draft = Draft {
            channels: [2, 0, 4, 3, 5],
            ..Default::default()
        };
        for (stage, labels) in [
            (Stage::Connecting(54321), vec![tr(TRUST), tr(STOP)]),
            (Stage::Code, vec![tr(CODE), tr(CONTROL), "Save"]),
            (
                Stage::Review,
                vec![tr(OWNER), tr(MAP), "Desk", tr(SHARE), "Save"],
            ),
            (Stage::Approval, vec![tr(APPROVAL), "Primary", "Save"]),
            (Stage::Ready, vec![tr(WAIT), tr("Pause"), tr(STOP)]),
            (Stage::Paused, vec![tr(OK), tr("Continue"), tr(STOP)]),
            (Stage::Ended(End::Unconfirmed), vec![tr(UNKNOWN)]),
            (Stage::Ended(End::Conflict), vec![tr(CONFLICT)]),
        ] {
            let status = Status {
                stage,
                offer: (!matches!(stage, Stage::Connecting(_) | Stage::Ended(_)))
                    .then(|| offer.clone()),
                remaining: Duration::from_secs(7120),
                restored: stage == Stage::Paused,
            };
            let frame = crate::ui::offscreen_frame(&ctx, raw(vec![]), |ui| {
                compact_card(ui, |ui| {
                    heading(ui, tr(TITLE));
                    assert!(draft.show(ui, &status, true).is_none());
                });
            });
            for label in labels {
                if position(&frame, label).is_none() {
                    missing.push((language, stage, label));
                }
            }
        }
    }
    old.activate();
    assert!(missing.is_empty(), "{missing:?}");
}
