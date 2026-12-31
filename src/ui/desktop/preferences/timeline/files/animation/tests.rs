use super::*;
use crate::chroma::Kind as Class;
use std::time::Duration;

fn single() -> Animation {
    Animation::from_frames(
        Class::Keyboard,
        6,
        22,
        [(Duration::from_millis(250), vec![[40, 90, 130]; 132])],
    )
    .unwrap()
}

#[test]
fn choose_only_matching_models_then_honor_the_timelines_saved_layout() {
    let mut prefs = Preferences::default();
    let mut picker = Picker::new(None);
    picker.clip = Some(single());
    let models = picker.candidates(None);
    assert!(models.contains(&0x0227));
    assert!(
        models
            .iter()
            .all(|&m| device_type(m) == Some(Class::Keyboard))
    );
    assert!(!picker.ready(&prefs, false));
    picker.model = Some(0x0227);
    picker.edition = 3;
    assert!(picker.ready(&prefs, false));
    let timeline = picker
        .device()
        .unwrap()
        .review("Save", picker.clip.as_ref().unwrap())
        .unwrap()
        .entries
        .remove(0)
        .data
        .unwrap();
    prefs.timelines.insert("Save".into(), timeline);
    picker.reset();
    assert!(picker.clip.is_none() && picker.device().is_none());
    crate::ui::offscreen_frame(&Context::default(), RawInput::default(), |ui| {
        picker.show(ui, &prefs, Path::new(""), true);
    });
    assert_eq!(picker.model, Some(0x0227));
    assert_eq!(picker.edition, 3);
    assert!(picker.ready(&prefs, true));
}

fn wait(transfer: &mut Transfer, ctx: &Context) {
    let start = Instant::now();
    while matches!(
        transfer.phase,
        Phase::Opening(_) | Phase::Reading(_) | Phase::Rendering(_) | Phase::Writing(_)
    ) {
        assert!(start.elapsed() < Duration::from_secs(5));
        transfer.poll(ctx);
        std::thread::yield_now();
    }
    assert!(transfer.error.is_none(), "{:?}", transfer.error);
}

#[test]
fn import_and_export_workers_share_a_local_file_without_mutating_the_library() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let source = files::export(dir.path(), &single()).unwrap();
    let prefs = Preferences::default();
    let mut transfer = Transfer::picker(None);
    transfer.animation.enabled = true;
    transfer.phase = transfer
        .animation
        .start(&prefs, source.clone(), false)
        .unwrap();
    wait(&mut transfer, &ctx);
    assert!(matches!(transfer.phase, Phase::Choose));
    assert!(transfer.animation.clip.is_some());
    transfer.animation.model = Some(0x0227);
    transfer.animation.edition = 1;
    transfer.phase = transfer
        .animation
        .start(&prefs, source.clone(), false)
        .unwrap();
    wait(&mut transfer, &ctx);
    let Phase::Review(review) = &transfer.phase else {
        panic!()
    };
    let (merged, names) = merge(&prefs, &review.entries);
    assert!(prefs.timelines.is_empty());
    assert_eq!(names.len(), 1);
    assert!(merge(&merged, &review.entries).1.is_empty());
    transfer.animation.name = Some(names[0].clone());
    transfer.animation.clip = None;
    transfer.phase = transfer
        .animation
        .start(&merged, dir.path().into(), true)
        .unwrap();
    wait(&mut transfer, &ctx);
    let Phase::Saved(path) = transfer.phase else {
        panic!()
    };
    assert_ne!(path, source);
    assert_eq!(files::import(&source).unwrap().encode(), single().encode());
    let copy = files::import(&path).unwrap();
    assert_eq!(copy.duration(), Duration::from_millis(250));
    assert_eq!(copy.colors(0).unwrap()[2 * 22 + 3], [40, 90, 130]);
}

#[test]
fn native_budget_warning_precedes_the_export_and_keeps_every_frame() -> anyhow::Result<()> {
    use crate::i18n::Language;
    let dir = tempfile::tempdir()?;
    let clip = Animation::from_frames(
        Class::Link,
        1,
        5,
        (0..1025).map(|n| {
            (
                Duration::from_millis(if n == 0 { 10 } else { 125 }),
                vec![[n as u8; 3]; 5],
            )
        }),
    )?;
    let phase = Rendered {
        folder: dir.path().to_owned(),
        clip: clip.clone(),
    }
    .checked()?;
    let Phase::LargeClip(rendered) = phase else {
        panic!()
    };
    assert_eq!(dir.path().read_dir()?.count(), 0);
    let before = Language::current();
    for &language in Language::ALL {
        language.activate();
        let label = crate::ui::game_lighting::native_limit(&rendered.clip);
        assert!(label.contains("1024") && label.contains("1025"));
    }
    before.activate();
    let mut transfer = Transfer::picker(None);
    transfer.animation.enabled = true;
    transfer.phase = rendered.write()?;
    wait(&mut transfer, &Context::default());
    let Phase::Saved(path) = transfer.phase else {
        panic!()
    };
    assert_eq!(files::import(&path)?.encode(), clip.encode());
    Ok(())
}

#[test]
fn narrow_import_keeps_review_back_and_cancel_visible() {
    use crate::i18n::Language;
    let mut transfer = Transfer::picker(None);
    transfer.path = "W".repeat(110) + ".chroma";
    transfer.animation.enabled = true;
    transfer.animation.clip = Some(single());
    transfer.animation.model = Some(0x0227);
    transfer.animation.edition = 3;
    let prefs = Preferences::default();
    let ctx = Context::default();
    crate::ui::configure_fonts(&ctx);
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(310., 420.));
    for &lang in Language::ALL {
        lang.activate();
        let input = RawInput {
            screen_rect: Some(rect),
            ..Default::default()
        };
        let out = crate::ui::offscreen_frame(&ctx, input, |ui| {
            ui.set_width(256.);
            heading(ui, tr("Import lighting"));
            ScrollArea::vertical()
                .max_height(240.)
                .show(ui, |ui| transfer.choose(ui, &prefs));
            ui.horizontal_wrapped(|ui| assert!(!transfer.actions(ui, &prefs)));
        });
        for label in [tr("Review"), tr("Back"), tr("Cancel")] {
            assert!(
                out.shapes.iter().any(|s| matches!(&s.shape,Shape::Text(t)
                if t.galley.text()==label && rect.contains_rect(t.visual_bounding_rect()))),
                "{lang:?} {label}"
            );
        }
    }
    Language::English.activate();
}
