//! Review changes follow the live selection and never display command bodies.
use super::*;
use crate::bindings::{ActionKind, Binding, Step};

fn example() -> File {
    let mut first = Profile {
        games: "private-game.exe".into(),
        ..Default::default()
    };
    first.maps.insert(3, Binding::new(ActionKind::MacroRepeat));
    first.macro_names.insert(3, "Root".into());
    let lib = Library {
        profiles: vec![
            first,
            Profile {
                name: "Second".into(),
                ..Default::default()
            },
        ],
        macros: vec![
            Sequence {
                name: "Root".into(),
                steps: vec![Step::Macro("Nested".into())],
            },
            Sequence {
                name: "Nested".into(),
                steps: vec![
                    Step::Text("private text".into()),
                    Step::Delay(35),
                    Step::RunCommand("private command".into()),
                ],
            },
        ],
        ..Default::default()
    };
    File::library(&lib, WIRED).unwrap()
}

#[test]
fn changing_profiles_resets_private_inclusions_and_binding_changes_update_dependencies() {
    let mut file = example();
    let mut review = Review::default();
    review.refresh(&mut file);
    assert_eq!(
        review.data.as_ref().unwrap().as_ref().unwrap().macros.len(),
        2
    );
    file.options.sharing.app_lists = true;
    file.options.sharing.audio_devices = true;
    file.options.include_turn_paths = true;
    file.options.rows[0].assignments[0].enabled = false;
    review.refresh(&mut file);
    let report = review.data.as_ref().unwrap().as_ref().unwrap();
    assert!(report.macros.is_empty());
    assert_eq!(report.omitted, 1);
    assert!(file.options.sharing.app_lists);
    file.options.rows[0].select(false);
    review.refresh(&mut file);
    assert!(
        review
            .data
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .polling
            .is_empty()
    );
    assert!(!file.options.sharing.app_lists);
    assert!(!file.options.sharing.audio_devices);
    assert!(!file.options.include_turn_paths);
}

#[test]
fn private_inclusions_and_nested_macro_warnings_fit_at_narrow_width_in_every_language() {
    let ctx = Context::default();
    let mut file = example();
    let mut review = Review::default();
    for &language in Language::ALL {
        language.activate();
        configure(&ctx);
        for checked in [false, true] {
            file.options.sharing.app_lists = checked;
            let view = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 900.))),
                    ..Default::default()
                },
                |ui| assert!(review.show(ui, &mut file)),
            );
            let mut texts = Vec::new();
            for s in view.shapes {
                if let Shape::Text(t) = s.shape {
                    let r = t.galley.rect.translate(t.pos.to_vec2());
                    assert!(
                        r.left() >= 0. && r.right() <= 381.,
                        "{} {:?} {}",
                        language.code(),
                        r,
                        t.galley.text()
                    );
                    texts.push(t.galley.text().to_owned());
                }
            }
            let output = texts.join("\n");
            assert_eq!(output.contains("private-game.exe"), checked);
            assert!(!output.contains("private text") && !output.contains("private command"));
            assert!(output.contains(tr(
                "Selected macros include launch or command steps. Permissions stay local."
            )));
            assert!(output.contains(&trf!("Macros · {0} assigned · {1} nested", 1, 1)));
        }
    }
    Language::English.activate();
}
