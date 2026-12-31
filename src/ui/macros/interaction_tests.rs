use super::*;
use Step::*;
struct Harness {
    ctx: Context,
    app: App,
    show_product: bool,
}
impl Harness {
    fn new(steps: Vec<Step>) -> Self {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.seq.steps = steps;
        let mut h = Self {
            ctx,
            app,
            show_product: false,
        };
        h.frame(vec![]);
        h
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        crate::ui::offscreen_frame(
            &self.ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 690.)),
                events,
                ..Default::default()
            },
            |ui| {
                if self.show_product {
                    self.app.product_page(ui);
                } else {
                    self.app.macros(ui);
                }
            },
        )
    }
    fn hover(&mut self, pos: Pos2) -> FullOutput {
        self.frame(vec![Event::PointerMoved(pos)])
    }
    fn press(&mut self, pos: Pos2, pressed: bool) -> FullOutput {
        self.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            },
        ])
    }
    fn click(&mut self, x: f32, y: f32) {
        let p = pos2(x, y);
        self.hover(p);
        self.press(p, true);
        self.press(p, false);
        self.frame(vec![]);
    }
    fn drag(&mut self, a: Pos2, b: Pos2) {
        self.hover(a);
        self.press(a, true);
        self.hover(a.lerp(b, 0.5));
        self.hover(b);
        self.press(b, false);
        self.frame(vec![]);
    }
}

#[test]
fn add_tray_keeps_default_cursor_over_icons_labels_and_grips() {
    let mut h = Harness::new(vec![]);
    for (i, (_, label, _)) in Tool::ALL.into_iter().enumerate() {
        let y = 80. + i as f32 * 40.;
        for x in [108., 155., 316.] {
            let frame = h.hover(pos2(x, y));
            assert!(frame.platform_output.cursor_image.is_none());
            assert_eq!(
                frame.platform_output.cursor_icon,
                CursorIcon::Default,
                "{label} at {x}"
            );
        }
    }
    assert!(h.app.seq.steps.is_empty());
}

#[test]
fn hover_link_and_controls_are_stable_across_frames() {
    let mut h = Harness::new(vec![Buttons(1), Delay(95), Buttons(0)]);
    for x in [401., 525., 856., 892., 928.] {
        for _ in 0..5 {
            let frame = h.hover(pos2(x, 179.));
            let dots = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Circle(dot) if dot.fill == GREEN && dot.radius == 3. => Some(dot.center),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(dots, [pos2(388., 95.), pos2(388., 179.)], "hover x={x}");
            assert!(frame.shapes.iter().any(|s|matches!(&s.shape,Shape::Rect(r) if r.stroke.color==GREEN&&r.rect.width()==600.&&r.rect.height()==42.)));
        }
    }
    for y in [95., 179.] {
        let frame = h.hover(pos2(666., y));
        assert_eq!(frame.shapes.iter().filter(|s|matches!(&s.shape,Shape::Rect(r) if r.fill==GREEN&&r.rect.width()==2.&&r.rect.height()==5.)).count(),12);
    }
    let frame = h.hover(pos2(650., 137.));
    assert!(
        !frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Circle(dot) if dot.fill==GREEN&&dot.radius==3.))
    );
}
#[test]
fn drag_with_handle_body_and_palette_and_reject_crossed_endpoints() {
    let mut h = Harness::new(vec![Delay(45), Down(4), Delay(50), Up(4)]);
    h.drag(pos2(928., 95.), pos2(720., 190.));
    assert_eq!(h.app.seq.steps, [Down(4), Delay(50), Delay(45), Up(4)]);
    h.drag(pos2(720., 95.), pos2(850., 221.));
    assert_eq!(h.app.seq.steps, [Down(4), Delay(50), Delay(45), Up(4)]);
    h.drag(pos2(720., 137.), pos2(783., 44.));
    assert_eq!(h.app.seq.steps, [Delay(50), Down(4), Delay(45), Up(4)]);
    h.drag(pos2(154., 80.), pos2(627., 137.));
    assert_eq!(
        h.app.seq.steps,
        [Delay(50), Down(4), Delay(0), Delay(45), Up(4)]
    );
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq.steps, [Delay(50), Down(4), Delay(45), Up(4)]);
}
#[test]
fn clicking_loop_inserts_markers_then_edits_both_ends_and_keeps_body() {
    let mut h = Harness::new(vec![]);
    h.click(160., 360.);
    assert_eq!(h.app.seq.steps, [LoopStart(1), LoopEnd]);
    assert!(h.app.editor.show_properties);
    h.click(150., 120.);
    assert_eq!(h.app.seq.steps, [LoopStart(1), Down(0), Up(0), LoopEnd]);
    h.click(471., 221.);
    assert_eq!(h.app.editor.row, Some(3));
    assert!(h.app.editor.show_properties);
    h.app.replace_event(3, LoopStart(4));
    h.app.replace_event(2, Up(7));
    assert_eq!(h.app.seq.steps, [LoopStart(4), Down(7), Up(7), LoopEnd]);
    assert_eq!(h.app.seq.expanded_steps().unwrap().len(), 8);
    h.click(892., 221.);
    assert_eq!(h.app.seq.steps, [Down(7), Up(7)]);
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq.steps, [LoopStart(4), Down(7), Up(7), LoopEnd]);
}
#[test]
fn disjoint_checks_move_as_one_group_and_linked_value_edits_preserve_chords() {
    let mut h = Harness::new(vec![Delay(1), Delay(2), Delay(3), Delay(4)]);
    h.click(368., 95.);
    h.click(368., 179.);
    assert_eq!(h.app.editor.indices(4), [0, 2].into());
    h.drag(pos2(928., 179.), pos2(710., 221.));
    assert_eq!(h.app.seq.steps, [Delay(2), Delay(4), Delay(1), Delay(3)]);
    h.app.seq.steps = vec![Buttons(1), Buttons(3), Delay(100), Buttons(2), Buttons(0)];
    h.app.replace_event(3, Buttons(4));
    assert_eq!(
        h.app.seq.steps,
        [Buttons(4), Buttons(6), Delay(100), Buttons(2), Buttons(0)]
    );
    h.app.replace_event(0, Wheel(false));
    assert_eq!(
        h.app.seq.steps,
        [Wheel(false), Buttons(2), Delay(100), Buttons(0)]
    );
    h.app.replace_event(0, Buttons(1));
    assert_eq!(
        h.app.seq.steps,
        [Buttons(1), Buttons(0), Buttons(2), Delay(100), Buttons(0)]
    );
}
#[test]
fn clicking_key_value_and_typing_edits_both_endpoints_across_delays() {
    let mut h = Harness::new(vec![Down(4), Down(5), Delay(17), Up(4), Up(5)]);
    h.click(461., 221.);
    assert!(h.app.editor.capture_key);
    h.frame(vec![Event::Key {
        key: Key::C,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert_eq!(h.app.seq.steps, [Down(6), Down(5), Delay(17), Up(6), Up(5)]);
    assert!(!h.app.editor.capture_key);
}

#[test]
fn a_dialog_cancels_inline_key_entry_before_the_next_chord() {
    let original = vec![Down(4), Up(4)];
    let mut h = Harness::new(original.clone());
    h.app.page = Screen::Macro;
    h.click(461., 95.);
    assert!(h.app.refresh_macro_key_entry());

    #[cfg(windows)]
    let mut native = crate::recorder::windows::Input::default();
    #[cfg(windows)]
    {
        native.finish(&h.ctx, false);
        assert!(native.message(
            windows_sys::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
            0,
            0x2e << 16,
        ));
        native.begin(&h.ctx);
    }
    crate::ui::offscreen_frame(
        &h.ctx,
        RawInput {
            screen_rect: Some(rect(Pos2::ZERO, 0., 0., 1280., 690.)),
            events: vec![Event::Key {
                key: Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            ui.disable();
            h.app.macros(ui);
        },
    );
    #[cfg(windows)]
    {
        native.finish(&h.ctx, false);
        assert!(!native.armed());
    }
    assert!(!h.app.refresh_macro_key_entry());
    assert!(h.app.editor.inline.is_none());
    assert_eq!(h.app.seq.steps, original);
}

#[test]
fn recording_field_keeps_the_prior_key_when_an_app_shortcut_is_enabled() -> Result<()> {
    use crate::hotkeys::Chord;
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    let f5 = Chord { usage: 62, mods: 0 };
    let action = serde_json::from_value(serde_json::json!({
        "chord": f5,
        "enabled": true,
        "action": {"Cycle": {"model": WIRED, "backward": false}}
    }))?;
    assert!(app.save_global_links(vec![action]));
    let set_key = |app: &mut App, key, modifiers| {
        app.editor.listening = true;
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events: [true, false]
                    .map(|pressed| Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat: false,
                        modifiers,
                    })
                    .into(),
                ..Default::default()
            },
            |ui| app.record_options(ui),
        );
        assert!(!app.editor.listening);
        app.store_record_settings();
    };
    set_key(&mut app, Key::F5, Modifiers::CTRL);
    let prior = Some(Chord { mods: 1, ..f5 });
    assert_eq!(app.editor.record.shortcut, prior);
    let file = dir.path().join("desktop.json");
    let saved = std::fs::read(&file)?;
    set_key(&mut app, Key::F5, Modifiers::NONE);
    assert_eq!(app.editor.shortcut_conflict, Some(f5));
    assert_eq!(app.editor.record.shortcut, prior);
    assert_eq!(std::fs::read(&file)?, saved);
    set_key(&mut app, Key::F6, Modifiers::NONE);
    assert_eq!(app.editor.shortcut_conflict, None);
    assert_eq!(
        app.editor.record.shortcut,
        Some(Chord { usage: 63, mods: 0 })
    );
    assert!(app.assigned_shortcut(f5));
    Ok(())
}

#[test]
fn overlapping_old_settings_allow_manual_takes_and_explicit_repair() -> Result<()> {
    use crate::hotkeys::Chord;
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let key = Chord { usage: 62, mods: 0 };
    let old = serde_json::json!({
        "record": {"shortcut": key, "start": 3},
        "global": [{
            "chord": key,
            "enabled": true,
            "action": {"Cycle": {"model": WIRED, "backward": false}}
        }]
    });
    let path = dir.path().join("desktop.json");
    let bytes = serde_json::to_vec(&old)?;
    std::fs::write(&path, &bytes)?;
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    app.page = Screen::Macro;
    assert!(app.assigned_shortcut(key));
    assert_eq!(app.recording_conflict(), Some(key));
    let press = |time| RawInput {
        time: Some(time),
        events: [true, false]
            .map(|pressed| Event::Key {
                key: Key::F5,
                physical_key: Some(Key::F5),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .into(),
        ..Default::default()
    };
    let timeline = |app: &mut App, time| {
        crate::ui::offscreen_frame(&ctx, press(time), |ui| app.timeline(ui, ui.max_rect()));
    };
    timeline(&mut app, 1.);
    assert!(app.recorder.is_none());
    crate::ui::offscreen_frame(
        &ctx,
        RawInput {
            time: Some(2.),
            ..Default::default()
        },
        |ui| app.begin_take(ui),
    );
    let mut recorder = app.recorder.take().unwrap();
    assert!(recorder.shortcut().is_none());
    crate::ui::offscreen_frame(&ctx, press(3.), |ui| {
        assert!(
            app.editor
                .record_frame(ui.ctx(), &mut recorder, &mut app.seq.steps)
                .1
        );
    });
    assert_eq!(std::fs::read(&path)?, bytes);
    // Clearing the App Shortcut explicitly restores the saved editor key.
    assert!(app.save_global_links(vec![]));
    assert!(app.recording_conflict().is_none());
    timeline(&mut app, 4.);
    assert_eq!(
        app.recorder.as_ref().and_then(Recorder::shortcut),
        Some(key)
    );
    Ok(())
}

#[test]
fn record_key_entry_requires_a_visible_interactive_field() {
    for (disabled, clipped, focused) in [
        (true, false, true),
        (false, true, true),
        (false, false, false),
    ] {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.page = Screen::Macro;
        app.editor.listening = true;
        let prior = app.editor.record.shortcut;
        assert!(app.refresh_macro_key_entry());
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                focused,
                events: vec![Event::Key {
                    key: Key::F3,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                if disabled {
                    ui.disable();
                }
                if clipped {
                    ui.set_clip_rect(Rect::NOTHING);
                }
                app.record_options(ui);
            },
        );
        assert!(!app.refresh_macro_key_entry());
        assert_eq!(app.editor.record.shortcut, prior);
    }
}

#[test]
fn leaving_the_timeline_cancels_pending_key_entry() {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    h.app.page = Screen::Macro;
    h.click(461., 95.);
    assert!(h.app.refresh_macro_key_entry());
    h.app.editor.view = 1;
    assert!(!h.app.refresh_macro_key_entry());
    h.app.editor.view = 0;
    assert!(h.app.editor.inline.is_none());
    assert!(!h.app.refresh_macro_key_entry());

    h.app.editor.listening = true;
    h.app.page = Screen::Dashboard;
    assert!(!h.app.refresh_macro_key_entry());
    h.app.page = Screen::Macro;
    assert!(!h.app.refresh_macro_key_entry());
}

#[test]
fn capturing_a_chord_keeps_both_modifiers_and_survives_onboard_roundtrip() {
    let original = vec![Down(4), Delay(31), Up(4)];
    let mut h = Harness::new(original.clone());
    h.click(461., 179.);
    assert!(h.app.editor.capture_key);
    h.frame(vec![Event::Key {
        key: Key::C,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::CTRL | Modifiers::SHIFT,
    }]);
    let seq = &h.app.seq;
    assert_eq!(
        seq.steps,
        [
            Down(224),
            Down(225),
            Down(6),
            Delay(31),
            Up(6),
            Up(225),
            Up(224)
        ]
    );
    assert_eq!(
        Sequence::decode(seq.name.clone(), &seq.encode().unwrap())
            .unwrap()
            .steps,
        seq.steps
    );
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq.steps, original);
}

#[test]
fn add_super_or_second_movement_key_without_duplicating_an_outer_hold() {
    let mut h = Harness::new(vec![Down(227), Down(4), Delay(28), Up(4), Up(227)]);
    h.app.key_combo(3, 7, &[227, 26]);
    assert_eq!(
        h.app.seq.steps,
        [
            Down(227),
            Down(26),
            Down(7),
            Delay(28),
            Up(7),
            Up(26),
            Up(227)
        ]
    );
    let saved = h.app.seq.clone();
    h.app.key_combo(1, 7, &[224]);
    assert_eq!(h.app.seq, saved);
}

#[test]
fn typed_seconds_commit_in_milliseconds_and_inline_loop_edits_use_end_marker() {
    let mut h = Harness::new(vec![LoopStart(1), Delay(100), LoopEnd]);
    for (x, y, value) in [(448., 137., "0.095"), (441., 179., "7")] {
        h.click(x, y);
        h.frame(vec![Event::Text(value.into())]);
        h.frame(vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
    }
    assert_eq!(h.app.seq.steps, [LoopStart(7), Delay(95), LoopEnd]);
    assert_eq!(h.app.seq.duration_range_ms().1, 665);
}
#[test]
fn drag_outside_cancels_and_palette_drop_in_empty_timeline_works() {
    let mut h = Harness::new(vec![]);
    h.drag(pos2(138., 360.), pos2(692., 196.));
    assert_eq!(h.app.seq.steps, [LoopStart(1), LoopEnd]);
    h.drag(pos2(928., 95.), pos2(320., 360.));
    assert!(h.app.editor.drag.is_none());
    assert_eq!(h.app.seq.steps, [LoopStart(1), LoopEnd]);
    h.drag(pos2(150., 80.), pos2(504., 95.));
    assert_eq!(h.app.seq.steps, [LoopStart(1), Delay(0), LoopEnd]);
}

impl Harness {
    fn text_center(&mut self, label: &str) -> Pos2 {
        self.frame(vec![]);
        let frame = self.frame(vec![]);
        frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("No {label} control"))
    }
    fn click_text(&mut self, label: &str) {
        let pos = self.text_center(label);
        self.click(pos.x, pos.y);
    }
    fn right_click(&mut self, x: f32, y: f32) {
        let pos = pos2(x, y);
        self.hover(pos);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Secondary,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.frame(vec![]);
    }
}

#[test]
fn row_menu_keeps_checked_rows_and_completes_pairs_for_cut_and_paste() {
    let original = vec![Down(4), Delay(50), Up(4), Delay(300)];
    let mut h = Harness::new(original.clone());
    h.click(700., 95.);
    h.click(700., 221.);
    h.right_click(700., 95.);
    h.click_text("Cut");
    assert_eq!(h.app.editor.clipboard, [Down(4), Up(4), Delay(300)]);
    assert_eq!(h.app.seq.steps, [Delay(50)]);
    h.right_click(700., 260.);
    h.click_text("Paste");
    assert_eq!(h.app.seq.steps, [Delay(50), Down(4), Up(4), Delay(300)]);
    assert_eq!(h.app.editor.undo.len(), 2);
    h.app.editor.undo_redo(&mut h.app.seq, false);
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq.steps, original);
}

#[test]
fn row_menu_retargets_outside_selection_and_keeps_loop_and_clear_rules() {
    let mut h = Harness::new(vec![LoopStart(2), Delay(80), LoopEnd, Delay(200)]);
    h.click(700., 221.);
    h.right_click(928., 179.);
    h.click_text("Delete");
    assert_eq!(h.app.seq.steps, [Delay(80), Delay(200)]);
    h.right_click(700., 95.);
    h.click_text("Select all");
    h.right_click(700., 137.);
    h.click_text("Delete");
    assert!(matches!(h.app.editor.pending, Some(Intent::Clear)));
    assert_eq!(h.app.seq.steps, [Delay(80), Delay(200)]);
    assert_eq!(h.app.editor.undo.len(), 1);
}

#[test]
fn row_menu_handles_sequence_commands_and_leaves_recording_alone() {
    let cmd = [Part(MacroPart::Sequence), Down(4), Up(4)];
    let mut h = Harness::new(cmd.to_vec());
    h.right_click(700., 95.);
    h.click_text("Duplicate");
    assert_eq!(h.app.seq.steps, [cmd.clone(), cmd].concat());
    h.app.recorder = Some(Recorder::new(0));
    h.right_click(700., 95.);
    assert!(!Popup::is_any_open(&h.ctx));
    assert!(h.app.recorder.is_some());
}

#[test]
fn row_menu_shares_the_keyboard_clipboard_and_respects_the_active_phase() {
    let mut h = Harness::new(phased_rows());
    h.right_click(700., 145.);
    h.click_text("Copy");
    assert_eq!(h.app.editor.clipboard, [Delay(123)]);
    assert!(h.app.editor.undo.is_empty());
    h.click(700., 237.);
    h.frame(vec![Event::Paste("external text".into())]);
    let mut expected = phased_rows();
    expected.insert(4, Delay(123));
    assert_eq!(h.app.seq.steps, expected);
    assert_eq!(h.app.editor.undo.len(), 1);
    h.right_click(700., 237.);
    h.click_text("Edit");
    assert_eq!(h.app.editor.inline, Some(3));
    assert_eq!(h.app.editor.phase.active, 1);
}

#[test]
fn inline_mouse_dropdown_changes_both_endpoints_and_converts_to_scroll() {
    let mut h = Harness::new(vec![
        UnassignedMouse(true),
        Delay(80),
        UnassignedMouse(false),
    ]);
    h.click(470., 179.);
    h.click_text("Right Click");
    assert_eq!(h.app.seq.steps, [Buttons(2), Delay(80), Buttons(0)]);
    h.click(470., 95.);
    h.click_text("Scroll Down");
    assert_eq!(h.app.seq.steps, [Wheel(false), Delay(80)]);
}
#[test]
fn click_plus_on_loop_end_then_undo_one_change() {
    let mut h = Harness::new(vec![LoopStart(1), Delay(90), LoopEnd]);
    h.click(440., 179.);
    h.click_text("+");
    assert_eq!(h.app.seq.steps[0], LoopStart(2));
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq.steps[0], LoopStart(1));
}
#[test]
fn key_binds_disambiguates_same_named_slots_and_marks_unverified_local_matches() {
    let mut h = Harness::new(vec![Delay(100)]);
    h.app.online = true;
    h.app.seq.name = "Same".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.editor.view = 1;
    for (key, id) in [(64, 3), (65, 7)] {
        h.app.snap.ids.push(id);
        h.app.snap.names.insert(id, "Same".into());
        let action = Binding {
            value: id,
            ..Binding::new(ActionKind::MacroRepeat)
        };
        h.app.snap.bindings.insert(key, action.encode().unwrap());
    }
    let labels = |h: &mut Harness| {
        h.frame(vec![])
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    h.app.editor.onboard = Some(3);
    let selected = labels(&mut h);
    assert!(selected.contains("Slot 3 ·"), "{selected}");
    assert!(!selected.contains("Slot 7 ·"));
    assert!(!selected.contains("Name matches only"));
    h.app.editor.onboard = None;
    let local = labels(&mut h);
    assert!(
        local.contains("Slot 3 ·") && local.contains("Slot 7 ·"),
        "{local}"
    );
    assert!(local.contains("Name matches only"));
}

#[test]
fn save_shortcut_button_and_delete_errors_are_visible_without_status_messages() {
    let mut h = Harness::new(vec![Delay(100)]);
    h.app.desk.hide_notices = true;
    h.app.load_error = Some("Test library is read-only".into());
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.seq.steps.push(Delay(50));
    let before = h.app.library.clone();
    h.click_text("SAVE");
    assert!(
        h.app
            .desk
            .message
            .take()
            .unwrap()
            .contains("Could not save")
    );
    h.frame(vec![Event::Key {
        key: Key::S,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    assert!(
        h.app
            .desk
            .message
            .take()
            .unwrap()
            .contains("Could not save")
    );
    h.app.execute(Intent::Remove);
    assert!(
        h.app
            .desk
            .message
            .take()
            .unwrap()
            .contains("Could not delete")
    );
    assert_eq!(h.app.library, before);
    assert!(h.app.dirty());
}

#[test]
fn assign_from_timeline_opens_button_review_without_writing_hardware() {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    h.app.hardware.discovered(Ok(vec![WIRED]));
    h.app.seq.name = "Example".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    let before = h.app.p.clone();
    h.click_text("Assign to device…");
    h.click_text("ASSIGN IN CUSTOMIZE");
    assert!(h.app.desk.assignment);
    assert_eq!(h.app.local_macro.as_deref(), Some("Example"));
    assert_eq!(h.app.p, before);
    assert!(h.app.confirmation.is_none());
}

#[test]
fn key_binds_opens_customize_with_saved_name_without_changing_profile() {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    h.app.hardware.discovered(Ok(vec![WIRED]));
    h.app.seq.name = "Named action".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.editor.view = 1;
    let profile = h.app.p.clone();
    h.click_text("ADD KEY BIND");
    h.click_text("ASSIGN IN CUSTOMIZE");
    assert!(h.app.desk.assignment);
    assert_eq!(h.app.local_macro.as_deref(), Some("Named action"));
    assert_eq!(h.app.action.kind, ActionKind::MacroRepeat);
    assert_eq!(h.app.p, profile);
}

#[test]
fn key_binds_keeps_bluetooth_and_dedicated_profiles_distinct_when_their_names_match() {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    let pid = switching::NAGA_BLE;
    let mouse = &crate::catalog::PRODUCTS[&pid];
    let label = profiles::editor_name(pid);
    assert_eq!(mouse.model, WIRED);
    assert!(label.contains("Bluetooth Low Energy"));
    h.app.hardware.discovered(Ok(vec![WIRED, pid]));
    h.app.seq.name = "Save".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.editor.view = 1;
    let binding = Binding {
        value: 0,
        ..Binding::new(ActionKind::MacroHeld)
    };
    let entry = h.app.library.products.entry(WIRED).or_default();
    let name = entry.selected.clone();
    let key = mouse
        .layout()
        .buttons
        .iter()
        .find(|b| b.accepts_macro(mouse, false))
        .unwrap();
    entry.entries.get_mut(&name).unwrap()[0].insert(
        key.id.clone(),
        crate::product::Assignment {
            name: Some("Save".into()),
            binding: binding.clone(),
        },
    );
    h.app.library.profiles.push(Profile {
        name: name.clone(),
        maps: [(3, binding)].into(),
        macro_names: [(3, "Save".into())].into(),
        ..Default::default()
    });
    let before = h.app.library.clone();
    assert!(h.app.macro_blocker("Save").unwrap().contains(&label));
    h.text_center("For device · While held · local name");
    h.text_center("Draft · While held · local name");
    h.text_center(&label.to_uppercase());
    h.click_text("ADD KEY BIND");
    // The same device is also visible on the saved card below the modal.
    h.frame(vec![]);
    let frame = h.frame(vec![]);
    let picker = frame
        .shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label.to_uppercase() => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
        .unwrap();
    h.click(picker.x, picker.y);
    h.text_center(&label);
    assert_eq!(h.app.library, before);
    assert!(h.app.pending.is_none() && h.app.confirmation.is_none());
}

#[test]
fn key_binds_follows_connected_and_saved_catalog_devices_without_a_mouse() {
    let keyboard = crate::catalog::PRODUCTS
        .values()
        .find(|p| {
            p.family == "Keyboard"
                && p.pid == p.model
                && p.variant != "Shared"
                && p.layout().buttons.iter().any(|b| b.accepts_macro(p, true))
        })
        .unwrap();
    check_saved_catalog_binding(keyboard, true);
    // Switchblade keys only support the standard layer.
    for pid in [0x0114, 0x0116] {
        check_saved_catalog_binding(&crate::catalog::PRODUCTS[&pid], false);
    }
}

fn check_saved_catalog_binding(keyboard: &'static crate::catalog::Product, shift: bool) {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    h.app.hardware.discovered(Ok(vec![keyboard.pid]));
    h.app.seq.name = "Named action".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.editor.view = 1;
    h.click_text("ADD KEY BIND");
    h.text_center("Choose a control");
    let frame = h.frame(vec![]);
    assert!(
        !frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t)
        if t.galley.text().contains(route(WIRED).model.name) || t.galley.text() == "ON MOUSE"))
    );
    h.click_text("Cancel");

    let input = keyboard
        .layout()
        .buttons
        .iter()
        .find(|b| {
            h.app
                .function_row(keyboard, None)
                .can_bind(keyboard, b, shift)
        })
        .unwrap();
    let set = h.app.library.products.entry(keyboard.model).or_default();
    set.entries.get_mut(&set.selected).unwrap()[usize::from(shift)].insert(
        input.id.clone(),
        crate::product::Assignment {
            name: Some(h.app.seq.name.clone()),
            binding: Binding {
                value: 0,
                ..Binding::new(ActionKind::MacroHeld)
            },
        },
    );
    h.app.hardware.discovered(Ok(Vec::new()));
    let before = h.app.library.clone();
    h.click_text("Profile · Default");
    h.click_text("ASSIGN IN CUSTOMIZE");
    assert_eq!(h.app.page, Screen::Product);
    assert!(h.app.product.opened(keyboard.pid));
    assert!(h.app.library == before);
    assert!(h.app.pending.is_none());
}

#[test]
fn older_name_only_rows_stay_inactive_until_a_unique_target_is_clicked() {
    let old: Sequence =
        serde_json::from_str(r#"{"name":"Caller","steps":[{"Macro":"Tap"}]}"#).unwrap();
    let mut h = Harness::new(old.steps.clone());
    h.app.seq.name = old.name.clone();
    h.app.library.macros = vec![
        Sequence {
            name: "Tap".into(),
            steps: vec![Delay(25)],
        },
        Sequence {
            name: "Broken".into(),
            steps: vec![Macro("Missing".into())],
        },
        Sequence {
            name: "Loop".into(),
            steps: vec![Macro("Caller".into())],
        },
    ];
    let before = h.app.library.clone();
    h.click(470., 95.);
    h.click_text("Broken");
    h.click_text("Loop");
    assert_eq!(h.app.seq, old);
    assert!(h.app.seq.encode_in(&before.macros).is_err());
    h.click_text("Tap");
    assert_eq!(h.app.seq.steps, [Macro("Tap".into())]);
    assert_eq!(
        h.app.seq.playable(&before.macros).unwrap().steps,
        [Delay(25)]
    );
    assert_eq!(h.app.library, before);
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq, old);
}

#[test]
fn nested_named_editor_rows_relink_rename_and_block_cycles_before_saving() {
    let mut h = Harness::new(vec![Macro(String::new())]);
    h.app.seq.name = "Caller".into();
    let child = Sequence {
        name: "Child".into(),
        steps: vec![Delay(123)],
    };
    h.app.library.macros.push(child.clone());
    h.app.replace_event(0, Macro("Child".into()));
    assert_eq!(h.app.seq.steps, [Macro("Child".into())]);
    h.app.library = h.app.staged_macro().unwrap();
    h.app.open_sequence(child, true);
    h.app.seq.name = "Renamed".into();
    let next = h.app.staged_macro().unwrap();
    assert_eq!(next.macros[1].steps, [Macro("Renamed".into())]);
    assert_eq!(
        next.macros[1].playable(&next.macros).unwrap().steps,
        [Delay(123)]
    );
    h.app.seq.steps = vec![Macro("Caller".into())];
    assert!(h.app.staged_macro().is_err());
    assert_eq!(h.app.library.macros[1].steps, [Macro("Child".into())]);
}

#[test]
fn transitive_references_cannot_insert_the_edited_macro() {
    let mut h = Harness::new(vec![]);
    h.app.seq.name = "Self".into();
    h.app.library.macros = vec![
        Sequence {
            name: "First".into(),
            steps: vec![Macro("Self".into())],
        },
        Sequence {
            name: "Second".into(),
            steps: vec![Macro("First".into())],
        },
        Sequence {
            name: "Unrelated".into(),
            steps: vec![Delay(9)],
        },
    ];
    assert_eq!(h.app.blocked_sources(), ["Self", "First", "Second"].into());
}

#[test]
fn wrapping_a_selection_does_not_duplicate_rows_or_steal_loop_ends() {
    let mut h = Harness::new(vec![Down(4), Delay(10), Up(4)]);
    h.app.editor.set_range(0..3);
    h.app.wrap_selection();
    assert_eq!(
        h.app.seq.steps,
        [LoopStart(1), Down(4), Delay(10), Up(4), LoopEnd]
    );
    h.app.editor.set_range(0..3);
    let before = h.app.seq.clone();
    h.app.wrap_selection();
    assert_eq!(h.app.seq, before);
    h.app.editor.set_range(1..4);
    h.app.wrap_selection();
    h.app.replace_event(1, LoopStart(3));
    assert_eq!(h.app.seq.steps.len(), 7);
    assert_eq!(h.app.seq.expanded_steps().unwrap().len(), 9);
}

#[test]
fn grip_hand_closes_on_press_and_only_the_grip_gets_it() {
    let mut h = Harness::new(vec![Delay(3), Delay(7), Delay(9)]);
    for x in [368., 410., 440., 650., 856., 892., 915., 942.] {
        assert!(h.hover(pos2(x, 95.)).platform_output.cursor_image.is_none());
    }
    let grip = pos2(928., 95.);
    let open = h.hover(grip).platform_output;
    assert_eq!(open.cursor_icon, CursorIcon::Grab);
    let open = open.cursor_image.unwrap();
    let closed = h.press(grip, true).platform_output;
    assert_eq!(closed.cursor_icon, CursorIcon::Grabbing);
    let closed = closed.cursor_image.unwrap();
    assert_ne!(open.rgba, closed.rgba);
    assert_eq!(open.hotspot, closed.hotspot);
    let target = pos2(728., 179.);
    let drag = h.hover(target).platform_output.cursor_image.unwrap();
    assert!(std::sync::Arc::ptr_eq(&closed.rgba, &drag.rgba));
    assert!(
        h.press(target, false)
            .platform_output
            .cursor_image
            .is_none()
    );
    assert!(
        h.hover(pos2(160., 120.))
            .platform_output
            .cursor_image
            .is_none()
    );
    h.press(pos2(645., 95.), true);
    assert!(h.hover(target).platform_output.cursor_image.is_none());
    h.press(target, false);
}

fn marker(frame: &FullOutput, y: f32, color: Color32) -> bool {
    frame.shapes.iter().any(|s| {
        matches!(&s.shape,Shape::LineSegment{points,stroke}
        if stroke.color==color && points==&[pos2(348.,y),pos2(948.,y)])
    })
}
#[test]
fn preview_marks_the_gap_that_accepts_the_drop() {
    let mut h = Harness::new(vec![Delay(63), Buttons(1), Delay(83), Buttons(0), Delay(5)]);
    let source = pos2(928., 263.);
    let target = pos2(890., 190.);
    h.hover(source);
    h.press(source, true);
    h.hover(target);
    let preview = h.hover(target);
    assert!(marker(&preview, 200., GREEN));
    assert!(
        preview
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()=="Move 1 action(s)"))
    );
    assert!(preview.shapes.iter().any(
        |s| matches!(&s.shape,Shape::Rect(r) if r.stroke.color==GREEN&&r.rect.center().y==263.)
    ));
    assert!(!preview.shapes.iter().any(
        |s| matches!(&s.shape,Shape::Rect(r) if r.stroke.color==GREEN&&r.rect.center().y==179.)
    ));
    let separator = pos2(target.x, 200.);
    assert!(marker(&h.hover(separator), 200., GREEN));
    let drop = h.press(separator, false);
    assert!(!marker(&drop, 200., GREEN));
    assert_eq!(
        h.app.seq.steps,
        [Delay(63), Buttons(1), Delay(83), Delay(5), Buttons(0)]
    );
    let press = pos2(928., 137.);
    h.hover(press);
    h.press(press, true);
    let invalid = h.hover(source);
    assert!(marker(&invalid, 284., Color32::from_rgb(200, 50, 60)));
    h.press(source, false);
    assert_eq!(
        h.app.seq.steps,
        [Delay(63), Buttons(1), Delay(83), Delay(5), Buttons(0)]
    );
}

#[test]
fn preview_counts_checked_rows_and_keeps_their_order() {
    let mut h = Harness::new(vec![Delay(1), Delay(2), Delay(3), Delay(4)]);
    h.click(368., 95.);
    h.click(368., 179.);
    let grip = pos2(928., 179.);
    h.hover(grip);
    h.press(grip, true);
    let target = pos2(785., 221.);
    let preview = h.hover(target);
    assert!(marker(&preview, 242., GREEN));
    assert!(
        preview
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()=="Move 2 action(s)"))
    );
    h.press(target, false);
    assert_eq!(h.app.seq.steps, [Delay(2), Delay(4), Delay(1), Delay(3)]);
}

#[test]
fn refresh_asks_first_and_keeps_the_draft_on_external_profile_conflict() {
    let mut h = Harness::new(vec![]);
    let original = Sequence {
        name: "Saved".into(),
        steps: vec![Wheel(false)],
    };
    h.app.library.macros.push(original.clone());
    h.app.open_sequence(original.clone(), true);
    h.app.seq.steps.push(Wheel(true));
    h.app.refresh_macros();
    assert!(matches!(h.app.editor.pending.take(), Some(Intent::Reload)));
    let mut other = h.app.library.clone();
    other.onboard.insert(2, "Externally changed".into());
    assert!(h.app.reload_macros(Ok(other)).is_err());
    assert!(h.app.dirty());
    assert_eq!(h.app.seq.steps.len(), 2);
    assert!(h.app.library.onboard.is_empty());
    let mut loaded = h.app.library.clone();
    let mut current = original;
    current.steps = vec![Wheel(true)];
    loaded.macros = vec![
        Sequence {
            name: "Another".into(),
            steps: vec![],
        },
        current.clone(),
    ];
    h.app.reload_macros(Ok(loaded)).unwrap();
    assert_eq!(h.app.seq, current);
    assert!(!h.app.dirty());
    assert!(h.app.pending.is_none() && h.app.scan.is_none());
}

#[test]
fn record_then_assign_requires_a_real_take_and_explicit_save() {
    let mut h = Harness::new(vec![]);
    h.app.editor.record.bind_after_record = true;
    h.app.finish_recording();
    assert!(h.app.editor.pending.is_none());
    h.app.seq.steps.extend([Down(4), Up(4)]);
    h.app.finish_recording();
    assert!(matches!(h.app.editor.pending, Some(Intent::AssignTake)));
    assert!(h.app.library.macros.is_empty());
    assert!(h.app.pending.is_none());
    assert_eq!(h.app.editor.view, 0);
}

#[test]
fn hold_until_release_in_properties_is_one_undoable_edit() {
    for rows in [
        vec![Down(225), Down(4)],
        vec![Buttons(1), Buttons(3), Buttons(2), Buttons(0)],
    ] {
        let mut h = Harness::new(rows.clone());
        h.app.editor.focus_event(0);
        h.click_text("Hold until release");
        assert_eq!(
            parts::layout(&h.app.seq.steps).unwrap(),
            MacroLayout::Phased
        );
        assert_eq!(h.app.editor.undo.len(), 1);
        h.app.editor.undo_redo(&mut h.app.seq, false);
        assert_eq!(h.app.seq.steps, rows);
        assert!(h.app.editor.undo.is_empty());
    }
}

#[test]
fn viper_key_binds_explains_unpaired_clicks_and_can_prepare_a_reviewed_hold() {
    let mut h = Harness::new(vec![
        Buttons(1),
        Buttons(0),
        Delay(20),
        Buttons(2),
        Buttons(0),
    ]);
    for i in [4, 1] {
        h.app.editor.focus_event(i);
        h.app
            .editor
            .row_action(&mut h.app.seq.steps, RowAction::Delete);
    }
    assert_eq!(
        h.app.seq.steps,
        [MouseEdge(1, true), Delay(20), MouseEdge(2, true)]
    );
    let p = &crate::catalog::PRODUCTS[&0xc0];
    h.app.hardware.discovered(Ok(vec![p.pid]));
    h.app.seq.name = "Left and right".into();
    let original = h.app.seq.clone();
    h.app.library.macros.push(original.clone());
    h.app.open_sequence(original.clone(), true);
    let button = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.input == "Button4")
        .unwrap();
    let select = |h: &mut Harness| {
        h.app.editor.view = 1;
        h.click_text("ADD KEY BIND");
        h.click_text("Choose a control");
        h.click_text(&format!("{} · {}", button.view, button.label));
    };
    select(&mut h);
    h.text_center("Restore or delete the incomplete mouse click on row 1");
    h.click_text("Hold until release");
    assert_eq!(h.app.editor.view, 0);
    assert!(h.app.dirty());
    assert_eq!(h.app.library.macros[0], original);
    assert!(h.app.global_links().is_empty());
    assert!(h.app.pending.is_none());
    let held = h.app.seq.clone();
    assert_eq!(
        held.steps,
        [
            Part(MacroPart::Press),
            Buttons(1),
            Delay(20),
            Buttons(3),
            Part(MacroPart::Hold),
            Part(MacroPart::Release),
            Buttons(1),
            Buttons(0)
        ]
    );
    h.app.editor.undo_redo(&mut h.app.seq, false);
    assert_eq!(h.app.seq, original);
    h.app.editor.undo_redo(&mut h.app.seq, true);
    assert_eq!(h.app.seq, held);

    // Simulate saving the reviewed timeline without writing a real library.
    h.app.library.macros[0] = held.clone();
    h.app.macro_library_changed();
    h.app.open_sequence(held, true);
    select(&mut h);
    h.text_center("Press, hold and release");
    h.text_center("Play in UnSynapsed");
    h.click_text("ASSIGN IN CUSTOMIZE");
    assert_eq!(
        h.app.shortcuts.panel(),
        Some(assignment::Extra::DesktopMacro)
    );
    h.app.hardware.connected.clear();
    h.show_product = true;
    h.text_center("Press, hold and release");
    h.click_text("Use macro");
    assert!(h.app.shortcuts.proposed());
    assert!(h.app.global_links().is_empty());
    assert!(h.app.pending.is_none());
}

#[test]
fn viper_key_binds_routes_even_simple_macros_to_desktop_review() {
    for pid in [0xc0, 0xc1, 0xde, 0xdf] {
        viper_review(pid);
    }
}

fn viper_review(pid: u16) -> Harness {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    let p = &crate::catalog::PRODUCTS[&pid];
    h.app.hardware.discovered(Ok(vec![pid]));
    h.app.seq.name = "Example".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.editor.view = 1;
    h.click_text("ADD KEY BIND");
    h.click_text("Choose a control");
    let b = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.input == "Button4")
        .unwrap();
    h.click_text(&format!("{} · {}", b.view, b.label));
    h.text_center("Play in UnSynapsed");
    h.click_text("ASSIGN IN CUSTOMIZE");
    assert_eq!(
        h.app.shortcuts.panel(),
        Some(assignment::Extra::DesktopMacro)
    );
    assert!(h.app.global_links().is_empty());
    assert!(h.app.pending.is_none());
    // Do not start a physical controls read. Continue through the
    // offline Customize drawer opened by the Key Binds selection.
    h.app.hardware.connected.clear();
    h.show_product = true;
    h.click_text("Use macro");
    assert!(h.app.shortcuts.panel().is_none());
    assert!(h.app.shortcuts.proposed());
    let waiting = h.app.shortcuts.unfinished();
    #[cfg(target_os = "linux")]
    assert_eq!(waiting, crate::hotkeys::wayland::session());
    #[cfg(not(target_os = "linux"))]
    assert!(!waiting);
    h.text_center(if waiting {
        "SAVE DRAFT"
    } else {
        "SAVE LOCALLY"
    });
    assert_eq!(h.app.desk.changes.can_save(), !waiting);
    assert!(h.app.global_links().is_empty());
    assert!(h.app.pending.is_none());
    h
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_save_draft_preserves_only_the_local_assignment() -> Result<()> {
    // Exercise the actual Save button and file reload. Isolate both the
    // desktop session and the library without changing other tests' env.
    const ROOT: &str = "UNSYNAPSED_TEST_DRAFT_HOME";
    let Some(root) = std::env::var_os(ROOT) else {
        let dir = tempfile::tempdir()?;
        let output = std::process::Command::new(std::env::current_exe()?)
            .args([
                "wayland_save_draft_preserves_only_the_local_assignment",
                "--nocapture",
            ])
            .env_clear()
            .env(ROOT, dir.path())
            .env("TMPDIR", dir.path())
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("XDG_SESSION_TYPE", "wayland")
            .env("WAYLAND_DISPLAY", "test-no-compositor")
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // The child's private test store is dropped when its thread exits.
        assert!(dir.path().read_dir()?.next().is_none());
        return Ok(());
    };
    let mut h = viper_review(0xc1);
    let model = route(h.app.pid).model;
    let path = Library::path(model)?;
    assert!(path.starts_with(PathBuf::from(root)));
    assert!(path.ends_with("UnSynapsed/library.json"));
    std::fs::create_dir(path.parent().unwrap())?;
    h.app.library.save(model, &Library::default())?;
    h.click_text("SAVE DRAFT");
    assert!(path.is_file());
    assert!(!h.app.product.assigning());
    assert!(h.app.pending.is_none() && h.app.global_links().is_empty());
    let library = Library::load(model)?;
    assert!(library == h.app.library);
    let p = &crate::catalog::PRODUCTS[&0xc1];
    let button = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.input == "Button4")
        .unwrap();
    let profiles = &library.products[&p.model];
    let saved = &profiles.entries[&profiles.selected][0][&button.id];
    assert_eq!(saved.name.as_deref(), Some("Example"));
    assert!(saved.binding.kind.is_macro());
    assert_eq!(saved.binding.value, 0);
    Ok(())
}

#[test]
fn key_binds_offers_desktop_only_macros_without_implicitly_uploading() {
    let mut h = Harness::new(vec![Text("👍".into())]);
    h.app.hardware.discovered(Ok(vec![WIRED]));
    h.app.seq.name = "Reply".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.selected = 65;
    h.app.editor.view = 1;
    h.click_text("ADD KEY BIND");
    h.text_center("Play in UnSynapsed");
    h.click_text("ASSIGN IN CUSTOMIZE");
    assert!(h.app.desk.assignment);
    assert_eq!(
        h.app.shortcuts.panel(),
        Some(assignment::Extra::DesktopMacro)
    );
    assert!(h.app.global_links().is_empty());
    assert!(h.app.pending.is_none());
}
#[test]
fn symbols_replace_selected_text_and_return_the_caret_to_the_editor() {
    let mut h = Harness::new(vec![Text(String::new())]);
    h.app.begin_edit(0);
    h.click_text("Enter Text");
    h.frame(vec![Event::Text("abcd".into())]);
    h.frame(vec![Event::Key {
        key: Key::ArrowLeft,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    }]);
    h.click_text("Emoji & symbols");
    h.click_text("Name or U+ code");
    h.frame(vec![Event::Text("thumbs up".into())]);
    h.click_text("👍");
    h.frame(vec![Event::Text("!".into())]);
    assert_eq!(h.app.editor.input, "abc👍!");
}

#[test]
fn reserved_keys_open_a_local_unlink_review_instead_of_an_unavailable_assign_button() {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    h.app.seq.name = "Named action".into();
    h.app.library.macros.push(h.app.seq.clone());
    h.app.open_sequence(h.app.seq.clone(), true);
    h.app.editor.view = 1;
    // Unlike the BlackWidow macro column, the second layer on this
    // keyboard's volume wheel click does not accept a local macro.
    let p = &crate::catalog::PRODUCTS[&0x228];
    let wheel = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.id == "DKM_KBMK_04")
        .unwrap();
    assert!(wheel.accepts_macro(p, false));
    assert!(!wheel.accepts_macro(p, true));
    let set = h.app.library.products.entry(p.model).or_default();
    set.entries.get_mut("Default").unwrap()[1].insert(
        wheel.id.clone(),
        crate::product::Assignment {
            name: Some(h.app.seq.name.clone()),
            binding: Binding {
                value: 0,
                ..Binding::new(ActionKind::MacroHeld)
            },
        },
    );
    h.app.hardware.discovered(Ok(Vec::new()));
    let before = h.app.library.clone();
    h.click_text("Profile · Default");
    h.text_center("Clear local assignment");
    h.click_text("Cancel");
    assert!(h.app.library == before);
    assert!(h.app.pending.is_none());
}

fn phased_rows() -> Vec<Step> {
    vec![
        Part(MacroPart::Press),
        Delay(123),
        Part(MacroPart::Hold),
        Delay(222),
        Part(MacroPart::Release),
        Delay(333),
    ]
}

#[test]
fn phased_record_clear_and_insert_follow_the_selected_section() {
    let mut h = Harness::new(phased_rows());
    h.click(926., 99.);
    assert!(h.app.editor.phase.closed[0]);
    h.click(372., 149.);
    assert_eq!(h.app.editor.phase.active, 1);
    h.click(155., 80.);
    assert_eq!(h.app.seq.steps, phased_rows());
    h.click(155., 400.);
    let mut edited = phased_rows();
    edited.insert(4, Wheel(true));
    assert_eq!(h.app.seq.steps, edited);
    h.app.editor.undo_redo(&mut h.app.seq, false);
    h.frame(vec![]);
    h.click(892., 191.);
    let mut cleared = phased_rows();
    cleared.remove(3);
    assert_eq!(h.app.seq.steps, cleared);
    h.app.editor.undo_redo(&mut h.app.seq, false);
    h.frame(vec![]);
    assert_eq!(h.app.seq.steps, phased_rows());
    h.click(858., 191.);
    assert!(h.app.recorder.is_some());
    h.app.recorder = None;
    h.app.seq.steps.push(Wheel(false));
    h.app.finish_recording();
    edited[4] = Wheel(false);
    assert_eq!(h.app.seq.steps, edited);
}

#[test]
fn phased_drag_uses_visible_gaps_and_opens_the_destination() {
    let mut h = Harness::new(phased_rows());
    h.click(926., 99.);
    h.drag(pos2(154., 400.), pos2(670., 149.));
    let mut edited = phased_rows();
    edited.insert(3, Wheel(true));
    assert_eq!(h.app.seq.steps, edited);
    assert!(h.app.editor.phase.closed[0]);
    h.drag(pos2(928., 195.), pos2(670., 99.));
    edited.remove(3);
    edited.insert(1, Wheel(true));
    assert_eq!(h.app.seq.steps, edited);
    assert!(!h.app.editor.phase.closed[0]);
    assert_eq!(h.app.editor.phase.active, 0);
}

#[test]
fn phase_headers_survive_cut_delete_and_paste() {
    let mut h = Harness::new(phased_rows());
    let ed = &mut h.app.editor;
    let seq = &mut h.app.seq;
    ed.all = true;
    assert_eq!(ed.action_counts(&seq.steps), (3, 3));
    let copy = ed.copy_rows(&seq.steps);
    assert_eq!(copy, [Delay(123), Delay(222), Delay(333)]);
    ed.row_action(&mut seq.steps, RowAction::Delete);
    assert_eq!(seq.steps, MacroLayout::Phased.initial());
    ed.insert_steps(seq, copy);
    assert_eq!(
        seq.steps[4..],
        [Part(MacroPart::Hold), Part(MacroPart::Release)]
    );
    ed.set_range(2..5);
    ed.row_action(&mut seq.steps, RowAction::Delete);
    assert_eq!(
        seq.steps,
        [
            Part(MacroPart::Press),
            Delay(123),
            Part(MacroPart::Hold),
            Part(MacroPart::Release)
        ]
    );
}

#[test]
fn sequence_commands_edit_and_drag_as_gestures() {
    let marker = || Part(MacroPart::Sequence);
    let mut h = Harness::new(vec![
        marker(),
        Down(4),
        Up(4),
        marker(),
        Wheel(false),
        marker(),
        Buttons(1),
        Buttons(0),
    ]);
    h.click(720., 95.);
    assert_eq!(h.app.editor.action_counts(&h.app.seq.steps), (1, 3));
    h.drag(pos2(928., 95.), pos2(668., 179.));
    assert_eq!(
        h.app.seq.steps,
        [
            marker(),
            Wheel(false),
            marker(),
            Buttons(1),
            Buttons(0),
            marker(),
            Down(4),
            Up(4)
        ]
    );
    h.drag(pos2(924., 179.), pos2(663., 44.));
    assert_eq!(
        h.app.seq.steps,
        [
            marker(),
            Down(4),
            Up(4),
            marker(),
            Wheel(false),
            marker(),
            Buttons(1),
            Buttons(0)
        ]
    );
    h.app.editor.focus_event(4);
    let data = h.app.editor.copy_rows(&h.app.seq.steps);
    assert_eq!(data, [marker(), Wheel(false)]);
    h.app
        .editor
        .row_action(&mut h.app.seq.steps, RowAction::Delete);
    assert_eq!(
        h.app.seq.steps,
        [marker(), Down(4), Up(4), marker(), Buttons(1), Buttons(0)]
    );
    h.app.editor.insert_steps(&mut h.app.seq, data);
    assert_eq!(
        h.app.seq.steps,
        [
            marker(),
            Down(4),
            Up(4),
            marker(),
            Buttons(1),
            Buttons(0),
            marker(),
            Wheel(false)
        ]
    );
    h.app.editor.focus_event(1);
    h.app
        .editor
        .row_action(&mut h.app.seq.steps, RowAction::Duplicate);
    assert_eq!(
        h.app.seq.steps[..6],
        [marker(), Down(4), Up(4), marker(), Down(4), Up(4)]
    );
    h.app.editor.all = true;
    h.app
        .editor
        .row_action(&mut h.app.seq.steps, RowAction::Delete);
    assert_eq!(h.app.seq.steps, [marker()]);
    h.click(155., 400.);
    assert_eq!(h.app.seq.steps, [marker(), Wheel(true)]);
    h.drag(pos2(155., 120.), pos2(670., 44.));
    assert_eq!(
        h.app.seq.steps,
        [marker(), Down(0), Up(0), marker(), Wheel(true)]
    );
}

#[test]
fn compound_sequence_commands_keep_their_full_timeline() {
    let steps = vec![
        Part(MacroPart::Sequence),
        Down(224),
        Down(4),
        Up(4),
        Up(224),
    ];
    assert!(Commands::new(&steps).is_none());
    let mut h = Harness::new(steps.clone());
    h.click(720., 95.);
    assert_eq!(h.app.seq.steps, steps);
}

#[test]
fn a_loop_in_a_sequence_stays_one_press_for_tray_paste_and_record() {
    let marker = Part(MacroPart::Sequence);
    let mut h = Harness::new(vec![marker.clone()]);
    let app = &mut h.app;
    app.add_tool(Tool::Loop, 1);
    let at = app.editor.take_gap(&app.seq.steps);
    app.add_tool(Tool::Mouse, at);
    assert_eq!(
        app.seq.steps,
        vec![
            marker.clone(),
            LoopStart(1),
            UnassignedMouse(true),
            UnassignedMouse(false),
            LoopEnd
        ]
    );
    app.editor.focus_event(3);
    app.editor.insert_steps(
        &mut app.seq,
        vec![marker.clone(), Down(4), Up(4), marker.clone(), Wheel(true)],
    );
    app.editor.focus_event(6);
    app.editor
        .insert_take(&mut app.seq, vec![Down(5), Up(5)])
        .unwrap();
    app.add_tool(Tool::Wheel, app.seq.steps.len());
    assert_eq!(
        app.seq.steps,
        vec![
            marker.clone(),
            LoopStart(1),
            UnassignedMouse(true),
            UnassignedMouse(false),
            Down(4),
            Up(4),
            Wheel(true),
            Down(5),
            Up(5),
            LoopEnd,
            marker,
            Wheel(true)
        ]
    );
}
#[test]
fn nested_random_duration_reports_both_limits() {
    let seq = Sequence {
        name: "Mixed".into(),
        steps: vec![
            Delay(45),
            LoopStart(3),
            Delay(1),
            LoopStart(2),
            RandomDelay(10, 90),
            LoopEnd,
            LoopEnd,
            Delay(1),
        ],
    };
    assert_eq!(seq.duration_range_ms(), (109, 589));
}

#[test]
fn picker_filters_types_and_inserting_a_sequence_keeps_one_marker_per_press() {
    let marker = Part(MacroPart::Sequence);
    let child = Sequence {
        name: "Next".into(),
        steps: vec![marker.clone(), Down(4), Up(4), marker.clone(), Wheel(true)],
    };
    let blocked = BTreeSet::new();
    assert!(App::link_restriction(Some(MacroLayout::Standard), &child, &blocked).is_some());
    assert!(App::link_restriction(Some(MacroLayout::Sequence), &child, &blocked).is_none());
    let mut h = Harness::new(vec![
        marker.clone(),
        Macro("Next".into()),
        marker.clone(),
        Wheel(false),
    ]);
    h.app.library.macros.push(child);
    h.app.insert_macro_copy(1, "Next");
    assert_eq!(
        h.app.seq.steps,
        [
            marker.clone(),
            Down(4),
            Up(4),
            marker.clone(),
            Wheel(true),
            marker.clone(),
            Wheel(false)
        ]
    );
    assert_eq!(Commands::new(&h.app.seq.steps).unwrap().len(), 3);
    h.app.seq.steps = vec![marker.clone(), LoopStart(2), Macro("Next".into()), LoopEnd];
    h.app.insert_macro_copy(2, "Next");
    assert_eq!(
        h.app.seq.steps,
        [marker, LoopStart(2), Down(4), Up(4), Wheel(true), LoopEnd]
    );
}

#[test]
fn recording_mode_follows_a_macro_without_changing_saved_events() {
    let mut h = Harness::new(vec![]);
    let app = &mut h.app;
    let a = Sequence {
        name: "One".into(),
        steps: vec![Delay(123)],
    };
    let b = Sequence {
        name: "Two".into(),
        steps: vec![Wheel(true)],
    };
    app.library.macros = vec![a.clone(), b.clone()];
    app.library.folders.set_delay_mode("One", 2);
    app.open_sequence(a.clone(), true);
    assert_eq!(app.editor.record.timing, 2);
    app.seq.name = "Three".into();
    app.library = app.staged_macro().unwrap();
    app.library.folders.validate(&app.library.macros).unwrap();
    assert_eq!(app.library.folders.delay_mode("One"), 0);
    assert_eq!(app.library.folders.delay_mode("Three"), 2);
    assert_eq!(app.library.macros[0].steps, a.steps);
    app.open_sequence(b, true);
    assert_eq!(app.editor.record.timing, 0);
    app.execute(Intent::Library(0, LibraryAction::Duplicate));
    assert_eq!(app.editor.record.timing, 2);
    app.execute(Intent::New);
    assert_eq!(app.editor.record.timing, 0);
}

#[test]
fn changing_media_actions_preserves_delays_and_the_next_command() {
    use crate::catalog::levels::MicAction;
    let mic = Audio(MicAction::Toggle);
    let mut h = Harness::new(vec![Media(0xcd), Delay(180), Media(0), Down(6), Up(6)]);
    h.app.replace_event(2, mic.clone());
    assert_eq!(h.app.seq.steps, [mic.clone(), Delay(180), Down(6), Up(6)]);
    h.app.replace_event(0, Media(0xe2));
    assert_eq!(
        h.app.seq.steps,
        [Media(0xe2), Media(0), Delay(180), Down(6), Up(6)]
    );
    let marker = Part(MacroPart::Sequence);
    let mut h = Harness::new(vec![marker.clone(), mic.clone(), marker, Wheel(true)]);
    h.app.replace_event(1, Media(0xb5));
    assert_eq!(commands::Commands::new(&h.app.seq.steps).unwrap().len(), 2);
    h.app.replace_event(2, mic.clone());
    assert_eq!(
        h.app.seq.steps,
        [
            Part(MacroPart::Sequence),
            mic,
            Part(MacroPart::Sequence),
            Wheel(true)
        ]
    );
}

#[test]
fn playback_summary_tracks_unsaved_rows_and_called_macros() {
    let mut h = Harness::new(vec![Down(4), Up(4)]);
    let a = &mut h.app;
    assert!(a.playback_summary().starts_with("Onboard format"));
    a.seq
        .steps
        .push(Audio(crate::catalog::levels::MicAction::Up));
    assert!(a.playback_summary().starts_with("Local playback"));
    a.seq.steps.push(Down(0));
    assert!(a.playback_summary().starts_with("Draft only"));
    a.seq.name = "Test".into();
    a.seq.steps = vec![Macro("Child".into())];
    assert!(a.playback_summary().starts_with("Draft only"));
    a.library.macros.push(Sequence {
        name: "Child".into(),
        steps: vec![HorizontalWheel(true)],
    });
    a.macro_library_changed();
    assert!(a.playback_summary().starts_with("Local playback"));
    a.library.macros[0].steps = vec![RunCommand("draft".into())];
    a.macro_library_changed();
    assert!(a.playback_summary().starts_with("Draft only"));
}
