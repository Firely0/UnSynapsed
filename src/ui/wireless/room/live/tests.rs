use super::*;
use crate::ui::preset::direction_name;
use eframe::egui::Event;

fn lamp(pid: u16) -> Light {
    serde_json::from_value(serde_json::json!({
        "pid":pid,"ip":"192.168.8.21","mac":[3,4,5,6,7,8]
    }))
    .unwrap()
}

#[test]
fn every_model_lists_only_its_supported_directions_in_each_language() {
    let ctx = Context::default();
    let previous = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        for (pid, expected) in [
            (0x30d, &[8, 7, 3, 4][..]),
            (0x310, &[1, 2, 5, 6]),
            (0x316, &[1, 2, 5, 6]),
            (0x317, &[3, 4]),
        ] {
            let mut job = None;
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(255.);
                Room::default().live_panel(ui, lamp(pid), None, false, &mut job);
            });
            assert!(job.is_none());
            for code in 1..=8 {
                let label = tr(direction_name(code));
                let listed = output
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==label));
                assert_eq!(
                    listed,
                    expected.contains(&code),
                    "{lang:?} {pid:04X} {label}"
                );
            }
        }
    }
    previous.activate();
}

#[test]
fn previewing_wave_directions_is_local_until_an_owned_light_starts_streaming() {
    let ctx = Context::default();
    let mut room = Room::default();
    let mut click = |pid, owns, label: &str| {
        let mut job = None;
        let mut draw = |events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(385., 740.))),
                    ..Default::default()
                },
                |ui| room.live_panel(ui, lamp(pid), None, owns, &mut job),
            )
        };
        draw(vec![]);
        let output = draw(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"));
        for pressed in [true, false] {
            draw(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        job
    };
    for (pid, dir) in [(0x30d, 7), (0x30d, 3), (0x310, 5), (0x316, 6), (0x317, 4)] {
        assert!(click(pid, false, tr(direction_name(dir))).is_none());
        assert!(click(pid, false, tr("Start streaming")).is_none());
        let Some(Action::Play(show)) = click(pid, true, tr("Start streaming")) else {
            panic!()
        };
        let track = show.track().unwrap();
        assert_eq!(
            track.effect(),
            Some(Effect::Wave {
                direction: dir,
                rate: 33
            })
        );
        assert!(!track.matches("Wave"));
        assert_eq!(track.level(), 35);
    }
}
