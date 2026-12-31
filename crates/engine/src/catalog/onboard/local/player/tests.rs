use super::*;
use crate::{
    bindings::Binding,
    catalog::onboard::{
        inputs::Route,
        local::{Caption, Trigger, compile},
    },
};
use Key::{Keyboard, Media, Mouse};
use std::cell::RefCell;

#[derive(Default)]
struct Trace(RefCell<Vec<(Key, bool)>>);
impl Sink for &Trace {
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        self.0.borrow_mut().push((key, down));
        Ok(())
    }
}

fn assignment(kind: ActionKind, value: u16) -> Assignment {
    Assignment {
        binding: Binding {
            value,
            ..Binding::new(kind)
        },
        name: kind.is_macro().then(|| "test".to_owned()),
    }
}

fn sequence(steps: Vec<Step>) -> Sequence {
    Sequence {
        name: "test".into(),
        steps,
    }
}

#[test]
fn desktop_button6_holds_until_release_and_cleans_up_on_cancellation() -> Result<()> {
    let program = Program::Direct(Mouse(6));
    assert!(program.pointer());
    assert!(assignment(ActionKind::Mouse, 6).binding.encode().is_err());
    for cancel in [true, false] {
        let sink = Trace::default();
        let mut p = Player::new(&sink, 1);
        p.event(0, &program, true)?;
        p.event(0, &program, true)?;
        p.tick(0, &program, Instant::now())?;
        assert_eq!(*sink.0.borrow(), [(Mouse(6), true)]);
        if !cancel {
            p.event(0, &program, false)?;
        }
        drop(p);
        assert_eq!(*sink.0.borrow(), [(Mouse(6), true), (Mouse(6), false)]);
    }
    Ok(())
}

#[test]
fn cancellation_releases_both_layer_chords_before_their_shared_modifier() -> Result<()> {
    for modifier in [224, 225] {
        let sink = Trace::default();
        let mut p = Player::new(&sink, 2);
        let layered = Program::Layers(Box::new([
            Program::Chord(vec![modifier, 4]),
            Program::Chord(vec![modifier, 5]),
        ]));
        p.event(0, &layered, true)?;
        p.external_shift(true)?;
        p.event(1, &layered, true)?;
        p.external_shift(false)?;
        p.release_all()?;
        drop(p);
        assert_eq!(
            *sink.0.borrow(),
            [
                (Keyboard(modifier), true),
                (Keyboard(4), true),
                (Keyboard(5), true),
                (Keyboard(4), false),
                (Keyboard(5), false),
                (Keyboard(modifier), false),
            ]
        );
    }
    Ok(())
}

#[test]
fn cancellation_retries_only_declined_releases_and_continues() -> Result<()> {
    #[derive(Default)]
    struct Interrupted {
        trace: Vec<(Key, bool)>,
        retry: bool,
    }
    impl Sink for &mut Interrupted {
        fn send(&mut self, key: Key, down: bool) -> Result<()> {
            self.trace.push((key, down));
            if !down && key == Mouse(1) && !std::mem::replace(&mut self.retry, true) {
                anyhow::bail!("transient failure");
            }
            ensure!(down || key != Keyboard(4), "persistent failure");
            Ok(())
        }
    }

    let mut sink = Interrupted::default();
    let mut p = Player::new(&mut sink, 2);
    for voice in 0..2 {
        p.change(voice, Keyboard(225), true)?;
        p.change(voice, Keyboard(4), true)?;
        p.change(voice, Mouse(1), true)?;
    }
    assert_eq!(
        p.release_all().unwrap_err().to_string(),
        "persistent failure"
    );
    drop(p);
    assert_eq!(
        sink.trace,
        [
            (Keyboard(225), true),
            (Keyboard(4), true),
            (Mouse(1), true),
            (Mouse(1), false),
            (Mouse(1), false),
            (Keyboard(4), false),
            (Keyboard(4), false),
            (Keyboard(225), false),
        ]
    );
    Ok(())
}

#[test]
fn diagonal_holds_both_cardinals_and_releases_only_the_axis_that_changed() -> Result<()> {
    let direction = |ch| {
        let usage = crate::bindings::key_id(ch).unwrap();
        compile(
            Route::Stick(false),
            &assignment(ActionKind::Shortcut, u16::from(usage)),
            &[],
        )
    };
    let (up, right) = (direction("W")?, direction("D")?);
    let trace = Trace::default();
    let mut player = Player::new(&trace, 2);
    player.event(0, &up, true)?;
    player.event(1, &right, true)?;
    player.event(1, &right, false)?;
    assert_eq!(player.voices[0].held, [Keyboard(0x1a)]);
    player.event(0, &up, false)?;
    assert_eq!(
        *trace.0.borrow(),
        [
            (Keyboard(0x1a), true),
            (Keyboard(7), true),
            (Keyboard(7), false),
            (Keyboard(0x1a), false)
        ]
    );
    Ok(())
}

#[test]
fn desktop_button6_and_a_playing_macro_release_independently() -> Result<()> {
    let button = Program::Direct(Mouse(6));
    let macro_program = Program::Macro(
        ActionKind::MacroRepeat,
        1,
        vec![Step::Down(4), Step::Delay(500), Step::Up(4)],
    );
    for button_first in [false, true] {
        let sink = Trace::default();
        let mut click = Player::new(&sink, 1);
        let mut playback = Player::new(&sink, 1);
        click.event(0, &button, true)?;
        playback.event(0, &macro_program, true)?;
        playback.tick(0, &macro_program, Instant::now())?;
        let (first, last) = if button_first {
            drop(click);
            assert_eq!(playback.voices[0].held, [Keyboard(4)]);
            drop(playback);
            (Mouse(6), Keyboard(4))
        } else {
            drop(playback);
            assert_eq!(click.voices[0].held, [Mouse(6)]);
            drop(click);
            (Keyboard(4), Mouse(6))
        };
        assert_eq!(
            *sink.0.borrow(),
            [
                (Mouse(6), true),
                (Keyboard(4), true),
                (first, false),
                (last, false)
            ]
        );
    }
    Ok(())
}

#[test]
fn disabling_is_silent_and_needs_no_virtual_output() -> Result<()> {
    let program = compile(
        Route::Special(0x20),
        &assignment(ActionKind::Disabled, 0),
        &[],
    )?;
    let rules = [Rule {
        input: "",
        caption: Caption::Default(None),
        trigger: Trigger::Special(0x20),
        program,
    }];
    let sink = prepare(&rules, 1)?;
    assert!(sink.keyboard.is_none());
    let mut p = Player::new(sink, 1);
    p.event(0, &rules[0].program, true)?;
    p.tick(0, &rules[0].program, Instant::now())?;
    p.event(0, &rules[0].program, false)
}

#[test]
fn buttons_media_and_modifiers_are_owned_by_their_last_voice() -> Result<()> {
    let trace = Trace::default();
    {
        let mut p = Player::new(&trace, 2);
        let a = assignment(ActionKind::MacroHeld, 0);
        let seq = sequence(vec![
            Step::Down(225),
            Step::Buttons(5),
            Step::Media(0xe9),
            Step::Delay(100),
            Step::Media(0),
            Step::Buttons(0),
            Step::Up(225),
        ]);
        let program = Program::compile(&a, &[seq])?;
        assert!(program.pointer());
        let now = Instant::now();
        for i in 0..2 {
            p.event(i, &program, true)?;
            p.tick(i, &program, now)?;
        }
        p.event(0, &program, false)?;
        p.tick(1, &program, now + Duration::from_millis(99))?;
        assert_eq!(trace.0.borrow().len(), 4);
        // Stopping a session during a delay must also unwind all active keys.
    }
    assert_eq!(
        *trace.0.borrow(),
        vec![
            (Keyboard(225), true),
            (Mouse(1), true),
            (Mouse(3), true),
            (Media(0xe9), true),
            (Media(0xe9), false),
            (Mouse(3), false),
            (Mouse(1), false),
            (Keyboard(225), false)
        ]
    );
    Ok(())
}

#[test]
fn local_loops_can_call_another_macro_and_preserve_a_held_button() -> Result<()> {
    let child = Sequence {
        name: "child".into(),
        steps: vec![
            Step::Buttons(2),
            Step::Buttons(0),
            Step::HorizontalWheel(false),
            Step::RandomDelay(5, 5),
            Step::Wheel(true),
            Step::Media(0xcd),
            Step::Media(0),
        ],
    };
    let root = sequence(vec![
        Step::Buttons(1),
        Step::LoopStart(2),
        Step::Macro(child.name.clone()),
        Step::LoopEnd,
        Step::Buttons(0),
    ]);
    let macros = [root, child];
    assert!(macros[0].playable(&macros).is_err());
    let a = assignment(ActionKind::MacroRepeat, 0);
    let seq = compile(Route::Stick(true), &a, &macros)?;
    let trace = Trace::default();
    let t = Instant::now();
    let mut p = Player::new(&trace, 1);
    p.event(0, &seq, true)?;
    p.tick(0, &seq, t)?;
    p.event(0, &seq, false)?;
    p.tick(0, &seq, t + Duration::from_millis(4))?;
    assert_eq!(trace.0.borrow().len(), 4);
    for millis in [5, 10, 100] {
        p.tick(0, &seq, t + Duration::from_millis(millis))?;
    }
    let mut expected = vec![(Mouse(1), true)];
    for _ in 0..2 {
        expected.extend([
            (Mouse(2), true),
            (Mouse(2), false),
            (Mouse(104), true),
            (Mouse(9), true),
            (Media(0xcd), true),
            (Media(0xcd), false),
        ]);
    }
    expected.push((Mouse(1), false));
    assert_eq!(*trace.0.borrow(), expected);
    Ok(())
}

#[test]
fn local_turbo_uses_deadlines_without_catching_up_after_a_stall() -> Result<()> {
    let start = Instant::now();
    for rate in [7, 20, 30] {
        let program = Program::Turbo(vec![Mouse(9)], rate);
        let sink = Trace::default();
        let mut p = Player::new(&sink, 1);
        p.event(0, &program, true)?;
        for ms in (0..1000).step_by(3) {
            p.tick(0, &program, start + Duration::from_millis(ms))?;
        }
        assert_eq!(
            sink.0.borrow().as_slice(),
            vec![(Mouse(9), true); usize::from(rate)]
        );
        let later = start + Duration::from_secs(10);
        for ms in 0..10 {
            p.tick(0, &program, later + Duration::from_millis(ms))?;
        }
        assert_eq!(sink.0.borrow().len(), usize::from(rate) + 1);
        p.event(0, &program, false)?;
        p.tick(0, &program, later + Duration::from_secs(1))?;
        assert_eq!(sink.0.borrow().len(), usize::from(rate) + 1);
    }
    Ok(())
}

#[test]
fn turbo_cancellation_balances_the_chord_and_restarts_immediately() -> Result<()> {
    let keys = Program::Turbo(vec![Keyboard(224), Keyboard(4)], 7);
    let sink = Trace::default();
    let mut p = Player::new(&sink, 1);
    let now = Instant::now();
    for t in [0, 10] {
        p.event(0, &keys, true)?;
        p.tick(0, &keys, now + Duration::from_millis(t))?;
        p.event(0, &keys, false)?;
    }
    p.tick(0, &keys, now + Duration::from_secs(1))?;
    let chord = [
        (Keyboard(224), true),
        (Keyboard(4), true),
        (Keyboard(4), false),
        (Keyboard(224), false),
    ];
    assert_eq!(*sink.0.borrow(), chord.repeat(2));
    Ok(())
}

#[test]
fn only_holdable_controls_can_run_turbo_or_held_macros() -> Result<()> {
    let seq = sequence(vec![Step::Down(4), Step::Up(4)]);
    for kind in [
        ActionKind::MacroHeld,
        ActionKind::TurboKey,
        ActionKind::TurboMouse,
    ] {
        let mut a = assignment(kind, if kind == ActionKind::TurboKey { 4 } else { 1 });
        a.binding.count = 10;
        assert!(compile(Route::Volume(false), &a, std::slice::from_ref(&seq)).is_err());
        let program = compile(Route::Special(0x20), &a, std::slice::from_ref(&seq))?;
        if kind == ActionKind::MacroHeld {
            continue;
        }
        let trace = Trace::default();
        let mut p = Player::new(&trace, 1);
        p.event(0, &program, true)?;
        let t = Instant::now();
        for ms in [0, 25, 50, 75, 100] {
            p.tick(0, &program, t + Duration::from_millis(ms))?;
        }
        p.event(0, &program, false)?;
        p.tick(0, &program, t + Duration::from_secs(2))?;
        let key = if kind == ActionKind::TurboKey {
            Keyboard(4)
        } else {
            Mouse(1)
        };
        assert_eq!(
            *trace.0.borrow(),
            vec![(key, true), (key, false), (key, true), (key, false)]
        );
    }
    Ok(())
}

#[test]
fn direct_mouse_scroll_media_and_double_click_use_the_same_output_codes_as_macros() -> Result<()> {
    for &(id, _) in crate::bindings::MICE {
        let a = assignment(ActionKind::Mouse, id);
        let seq = compile(Route::Volume(true), &a, &[])?;
        let trace = Trace::default();
        let mut p = Player::new(&trace, 1);
        p.event(0, &seq, true)?;
        p.event(0, &seq, false)?;
        let mut expected = vec![(Mouse(id as u8), true)];
        if id <= 5 {
            expected.push((Mouse(id as u8), false));
        }
        assert_eq!(*trace.0.borrow(), expected);
    }
    for &(code, _) in crate::bindings::MEDIA {
        let a = assignment(ActionKind::Media, code);
        let program = compile(Route::Special(0x20), &a, &[]);
        if output::supports_media(code) {
            assert_eq!(program?, Program::Direct(Media(code)));
        } else {
            assert!(program.is_err());
        }
    }
    let program = compile(
        Route::Volume(false),
        &assignment(ActionKind::DoubleClick, 0),
        &[],
    )?;
    let trace = Trace::default();
    let mut p = Player::new(&trace, 1);
    p.event(0, &program, true)?;
    p.event(0, &program, false)?;
    let now = Instant::now();
    p.tick(0, &program, now)?;
    assert_eq!(trace.0.borrow().len(), 2);
    p.tick(0, &program, now + Duration::from_secs(1))?;
    assert_eq!(
        *trace.0.borrow(),
        [(Mouse(1), true), (Mouse(1), false)].repeat(2)
    );
    Ok(())
}

#[test]
fn malformed_or_passive_rows_never_prepare_output_even_when_nested() {
    for bad in [
        Step::Launch {
            website: false,
            target: "example".into(),
        },
        Step::RunCommand("example".into()),
        Step::Media(0xe2),
        Step::Media(0xffff),
        Step::Buttons(32),
        Step::Delay(60_001),
        Step::RandomDelay(10, 1),
        Step::LegacyMacro("test".into()),
        Step::Macro("test".into()),
    ] {
        let child = Sequence {
            name: "child".into(),
            steps: vec![Step::Wheel(true), bad],
        };
        let group = [sequence(vec![Step::Macro(child.name.clone())]), child];
        assert!(Program::compile(&assignment(ActionKind::MacroRepeat, 0), &group).is_err());
    }
}

#[test]
fn cursor_moves_keep_their_range_and_order_inside_a_drag() -> Result<()> {
    let trace = Trace::default();
    let a = assignment(ActionKind::MacroRepeat, 0);
    let seq = sequence(vec![
        Step::Cursor(0, 65535),
        Step::Buttons(1),
        Step::Cursor(32768, 32768),
        Step::Cursor(65535, 0),
        Step::Buttons(0),
        Step::Cursor(65535, 0),
    ]);
    let program = compile(Route::Stick(true), &a, &[seq])?;
    assert!(program.pointer() && program.absolute());
    let mut p = Player::new(&trace, 1);
    p.event(0, &program, true)?;
    p.tick(0, &program, Instant::now())?;
    drop(p);
    assert_eq!(
        *trace.0.borrow(),
        [
            (Key::Cursor(0, 65535), true),
            (Mouse(1), true),
            (Key::Cursor(32768, 32768), true),
            (Key::Cursor(65535, 0), true),
            (Mouse(1), false),
            (Key::Cursor(65535, 0), true)
        ]
    );
    Ok(())
}

#[test]
fn sequence_advances_on_distinct_presses_and_wraps() -> Result<()> {
    use Step::*;
    let s = Part(MacroPart::Sequence);
    let macro_ = sequence(vec![s.clone(), Down(4), Up(4), s, Down(5), Up(5)]);
    assert!(macro_.encode().is_err());
    let a = assignment(ActionKind::MacroRepeat, 0);
    let program = Program::compile(&a, &[macro_])?;
    let trace = Trace::default();
    let mut p = Player::new(&trace, 1);
    for _ in 0..3 {
        for _ in 0..2 {
            p.event(0, &program, true)?;
            p.tick(0, &program, Instant::now())?;
        }
        p.event(0, &program, false)?;
    }
    assert_eq!(
        *trace.0.borrow(),
        [4, 5, 4]
            .into_iter()
            .flat_map(|k| [(Keyboard(k), true), (Keyboard(k), false)])
            .collect::<Vec<_>>()
    );
    assert!(
        validate_steps(
            &[
                Part(MacroPart::Sequence),
                Down(4),
                Part(MacroPart::Sequence),
                Up(4)
            ],
            &[]
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn held_chord_repairs_only_explicit_single_chords_and_keeps_release_order() -> Result<()> {
    use MacroPart::{Hold, Press, Release};
    use Step::*;
    let draft = sequence(vec![MouseEdge(1, true), Delay(22), MouseEdge(2, true)]);
    assert!(desktop::revision("test", std::slice::from_ref(&draft)).is_err());
    let held = desktop::held_chord(&draft).unwrap();
    assert_eq!(
        held.steps,
        [
            Part(Press),
            Buttons(1),
            Delay(22),
            Buttons(3),
            Part(Hold),
            Part(Release),
            Buttons(1),
            Buttons(0)
        ]
    );
    assert!(held.encode().is_err());
    desktop::revision("test", std::slice::from_ref(&held))?;
    let once = assignment(ActionKind::MacroRepeat, 0);
    assert!(compile(Route::Volume(true), &once, std::slice::from_ref(&held)).is_err());
    compile(Route::Special(0x20), &once, std::slice::from_ref(&held))?;
    assert!(desktop::held_chord(&held).is_none());
    let recorded = sequence(vec![Down(225), Buttons(3), Up(225), Buttons(0)]);
    assert_eq!(
        desktop::held_chord(&recorded).unwrap().steps,
        [
            Part(Press),
            Down(225),
            Buttons(3),
            Part(Hold),
            Part(Release),
            Up(225),
            Buttons(0)
        ]
    );
    for events in [
        vec![Buttons(1), Buttons(0), Buttons(2), Buttons(0)],
        vec![Buttons(1), Buttons(2)],
        vec![Buttons(3), Buttons(2)],
        vec![MouseEdge(1, false)],
        vec![MouseEdge(3, true)],
        vec![MouseEdge(1, true), MouseEdge(1, true)],
        vec![Buttons(32)],
        vec![Down(0)],
        vec![Down(4), Up(5)],
        vec![Down(4), Down(4)],
        vec![Down(4), Down(5), Up(4)],
        vec![Down(4), Text("typing".into())],
        vec![Down(4), LoopStart(2), Down(5), LoopEnd],
        vec![Down(4), Delay(60_001), Down(5)],
        vec![Down(4), Delay(60_000), Delay(60_000), Down(5)],
    ] {
        let draft = sequence(events);
        assert!(desktop::held_chord(&draft).is_none(), "{:?}", draft.steps);
    }
    assert!(desktop::held_chord(&sequence(vec![Down(4), Delay(60_000), Down(5)])).is_some());
    Ok(())
}

#[test]
fn held_chord_releases_successful_presses_on_early_release_or_cancel() -> Result<()> {
    use Step::*;
    let draft = sequence(vec![
        Down(225),
        MouseEdge(1, true),
        Delay(100),
        MouseEdge(2, true),
    ]);
    let held = desktop::held_chord(&draft).unwrap();
    let program = Program::compile(&assignment(ActionKind::MacroRepeat, 0), &[held])?;
    for early in [true, false] {
        for cancel in [true, false] {
            let trace = Trace::default();
            let mut player = Player::new(&trace, 1);
            let now = Instant::now();
            player.event(0, &program, true)?;
            player.tick(0, &program, now)?;
            let mut expected = vec![(Keyboard(225), true), (Mouse(1), true)];
            assert_eq!(*trace.0.borrow(), expected);
            if !early {
                player.tick(0, &program, now + Duration::from_secs(1))?;
                expected.push((Mouse(2), true));
                assert_eq!(*trace.0.borrow(), expected);
                expected.push((Mouse(2), false));
            }
            expected.extend([(Mouse(1), false), (Keyboard(225), false)]);
            if !cancel {
                player.event(0, &program, false)?;
                player.tick(0, &program, now)?;
                assert_eq!(*trace.0.borrow(), expected);
                player.tick(0, &program, now + Duration::from_secs(2))?;
                assert!(player.voices[0].held.is_empty());
            }
            drop(player);
            assert_eq!(*trace.0.borrow(), expected);
        }
    }
    Ok(())
}

#[test]
fn quick_chord_tap_skips_the_trailing_wait_and_keeps_release_order() -> Result<()> {
    use Step::*;
    let now = Instant::now();
    for tick_before_release in [true, false] {
        for wait in [Delay(2_000), RandomDelay(1_000, 3_000)] {
            let mut held = desktop::held_chord(&sequence(vec![
                Down(4),
                Buttons(1),
                Delay(1),
                Up(4),
                Buttons(0),
            ]))
            .unwrap();
            held.steps[3] = wait;
            let program = Program::compile(&assignment(ActionKind::MacroRepeat, 0), &[held])?;
            let trace = Trace::default();
            let mut player = Player::new(&trace, 1);
            player.event(0, &program, true)?;
            if tick_before_release {
                player.tick(0, &program, now)?;
            }
            player.event(0, &program, false)?;
            player.tick(0, &program, now)?;
            assert_eq!(
                *trace.0.borrow(),
                [
                    (Keyboard(4), true),
                    (Mouse(1), true),
                    (Keyboard(4), false),
                    (Mouse(1), false)
                ]
            );
            assert!(!player.voices[0].running && player.voices[0].held.is_empty());
        }
    }
    Ok(())
}

#[test]
fn held_chord_does_not_start_delayed_keys_after_a_short_tap() -> Result<()> {
    use Step::*;
    let now = Instant::now();
    for delay in [Delay(0), Delay(50), RandomDelay(50, 80)] {
        let mut held = desktop::held_chord(&sequence(vec![Down(4), Delay(50), Down(5)])).unwrap();
        held.steps[2] = delay.clone();
        let program = Program::compile(&assignment(ActionKind::MacroRepeat, 0), &[held])?;
        let trace = Trace::default();
        let mut player = Player::new(&trace, 1);
        player.event(0, &program, true)?;
        player.event(0, &program, false)?;
        player.tick(0, &program, now)?;
        player.tick(0, &program, now + Duration::from_secs(1))?;
        if delay == Delay(0) {
            assert_eq!(
                *trace.0.borrow(),
                [
                    (Keyboard(4), true),
                    (Keyboard(5), true),
                    (Keyboard(5), false),
                    (Keyboard(4), false)
                ]
            );
        } else {
            assert!(trace.0.borrow().is_empty());
        }
        assert!(player.voices[0].held.is_empty());
    }
    Ok(())
}

#[test]
fn phase_release_interrupts_a_wait_and_releases_only_hold_inputs() -> Result<()> {
    use MacroPart::{Hold, Press, Release};
    use Step::*;
    let macro_ = sequence(vec![
        Part(Press),
        Down(225),
        Part(Hold),
        Down(5),
        Delay(4000),
        Up(5),
        Part(Release),
        Up(225),
        Wheel(true),
    ]);
    let program = Program::compile(&assignment(ActionKind::MacroRepeat, 0), &[macro_])?;
    let trace = Trace::default();
    let mut p = Player::new(&trace, 1);
    let now = Instant::now();
    p.event(0, &program, true)?;
    p.tick(0, &program, now)?;
    p.event(0, &program, false)?;
    p.tick(0, &program, now)?;
    assert_eq!(
        *trace.0.borrow(),
        [
            (Keyboard(225), true),
            (Keyboard(5), true),
            (Keyboard(5), false),
            (Keyboard(225), false),
            (Mouse(9), true)
        ]
    );
    assert!(!p.voices[0].running && p.voices[0].held.is_empty());
    Ok(())
}
#[test]
fn empty_hold_waits_for_release_and_short_taps_skip_hold() -> Result<()> {
    use MacroPart::{Hold, Press, Release};
    use Step::*;
    for (hold, tap) in [(vec![], false), (vec![Wheel(true)], true)] {
        let mut steps = vec![Part(Press), Down(225), Part(Hold)];
        steps.extend(hold);
        steps.extend([Part(Release), Up(225)]);
        let program =
            Program::compile(&assignment(ActionKind::MacroRepeat, 0), &[sequence(steps)])?;
        let trace = Trace::default();
        let mut p = Player::new(&trace, 1);
        p.event(0, &program, true)?;
        if !tap {
            p.tick(0, &program, Instant::now())?;
        }
        p.event(0, &program, false)?;
        p.tick(0, &program, Instant::now())?;
        assert_eq!(
            *trace.0.borrow(),
            [(Keyboard(225), true), (Keyboard(225), false)]
        );
    }
    Ok(())
}

#[test]
fn only_an_explicit_desktop_shortcut_uses_literal_text_including_nested_ascii() -> Result<()> {
    use Step::*;
    let assignment = assignment(ActionKind::MacroRepeat, 0);
    for text in ["zy@", "^'~", "zy@é", "e\u{301}", "👍"] {
        let child = Sequence {
            name: "child".into(),
            steps: vec![Text(text.into())],
        };
        let root = sequence(vec![LoopStart(2), Macro("child".into()), LoopEnd]);
        let library = [root, child];
        let events = macro_steps("test", &library)?;
        assert_eq!(events, [Text(text.into()), Text(text.into())]);
        let mapped = Program::compile(&assignment, &library);
        if text.is_ascii() {
            let mut keys = crate::bindings::type_text(text)?;
            keys.extend_from_within(..);
            let previous = [sequence(keys.clone())];
            assert_eq!(library[0].encode_in(&library)?, previous[0].encode()?);
            assert_eq!(mapped?, Program::compile(&assignment, &previous)?);
            // In particular, approval for physical keys on Linux cannot
            // grant a new clipboard action after an app upgrade.
            let old = desktop::revision("test", &previous)?;
            assert!(desktop::check("test", &library, old, &[]).is_err());
        } else {
            assert!(mapped.is_err() && library[0].encode_in(&library).is_err());
        }
    }
    Ok(())
}
#[test]
fn mapping_review_matches_the_real_assignment_compiler_for_each_destination() -> Result<()> {
    use Step::*;
    for (step, onboard, mapping, shortcut) in [
        (Text("z".repeat(251)), true, true, false),
        (Text("Grüße".into()), false, false, true),
        (Text("ok".into()), true, true, true),
        (
            Audio(crate::catalog::levels::MicAction::Up),
            false,
            false,
            true,
        ),
        (MouseDelta(1, 2), true, false, false),
        (HorizontalWheel(true), false, true, true),
        (RunCommand("inactive".into()), false, false, false),
    ] {
        let example = sequence(vec![step]);
        let library = std::slice::from_ref(&example);
        assert_eq!(example.encode_in(library).is_ok(), onboard, "{example:?}");
        assert_eq!(
            desktop::check_mapping_draft(&example, library).is_ok(),
            mapping,
            "{example:?}"
        );
        assert_eq!(
            desktop::check_draft(&example, library).is_ok(),
            shortcut,
            "{example:?}"
        );
        assert_eq!(desktop::revision("test", library).is_ok(), shortcut);
        assert_eq!(
            Program::compile(&assignment(ActionKind::MacroRepeat, 0), library).is_ok(),
            mapping
        );
    }
    Ok(())
}

#[test]
fn local_issues_retain_editor_rows_after_expansion_and_section_changes() {
    use MacroPart::{Hold, Press, Release};
    use Step::*;
    for (steps, row) in [
        (
            vec![
                LoopStart(3),
                DoubleClick(true),
                DoubleClick(false),
                LoopEnd,
                Up(5),
            ],
            5,
        ),
        (
            vec![
                Part(MacroPart::Sequence),
                Wheel(true),
                Part(MacroPart::Sequence),
                Down(4),
            ],
            4,
        ),
        (
            vec![
                Part(Press),
                Down(4),
                Part(Hold),
                Wheel(true),
                Part(Release),
                Up(7),
            ],
            6,
        ),
        (
            vec![
                Part(Press),
                Down(4),
                Part(Hold),
                Down(4),
                Up(4),
                Part(Release),
                Up(4),
            ],
            4,
        ),
        (vec![Buttons(3), Buttons(2)], 1),
        (vec![LoopStart(10_000), Wheel(false), LoopEnd], 3),
    ] {
        let draft = sequence(steps);
        for check in [desktop::check_mapping_draft, desktop::check_draft] {
            let err = check(&draft, &[]).unwrap_err().to_string();
            assert!(err.to_lowercase().contains(&format!("row {row}")), "{err}");
        }
    }
    let root = sequence(vec![Macro("Save".into())]);
    let child = Sequence {
        name: "Save".into(),
        steps: vec![Wheel(true), Text("文字".into())],
    };
    let err = desktop::check_mapping_draft(&root, &[child])
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("Macro Save · Row 2 · "), "{err}");
}

#[test]
fn unicode_text_is_an_explicit_desktop_action_and_preserves_the_row() -> Result<()> {
    use Step::*;
    let seq = sequence(vec![LoopStart(2), Text("a👍β".into()), LoopEnd]);
    assert!(seq.encode().is_err());
    let items = [seq];
    let approval = desktop::revision("test", &items)?;
    let mut edited = items.clone();
    edited[0].steps[1] = Text("A👍β".into());
    assert_ne!(approval, desktop::revision("test", &edited)?);
    assert!(Program::compile(&assignment(ActionKind::MacroRepeat, 0), &items).is_err());
    let events = macro_steps("test", &items)?;
    let p = Program::Macro(ActionKind::MacroRepeat, 1, events);
    let trace = Trace::default();
    let mut bank = Player::new(&trace, 1);
    bank.event(0, &p, true)?;
    let mut text = Vec::new();
    for i in 0..3 {
        bank.tick_with(0, &p, Instant::now() + Duration::from_secs(i), |t| {
            let Step::Text(value) = t else {
                panic!("unexpected desktop action")
            };
            text.push(value.clone());
            Ok(())
        })?;
    }
    assert_eq!(text, vec!["a👍β", "a👍β"]);
    assert!(trace.0.borrow().is_empty());
    Ok(())
}
#[test]
fn unicode_playback_rejects_held_keys_and_oversize_expansion() {
    use Step::*;
    for steps in [
        vec![Text(String::new())],
        vec![Text("a".repeat(251))],
        vec![Down(225), Text("zy@".into()), Up(225)],
        vec![Text("abc\u{1b}".into())],
        vec![Down(224), Text("β".into()), Up(224)],
        vec![Buttons(1), Text("β".into()), Buttons(0)],
        vec![
            Part(MacroPart::Press),
            Down(4),
            Part(MacroPart::Hold),
            Text("β".into()),
            Part(MacroPart::Release),
            Up(4),
        ],
        vec![Text("👍".repeat(126))],
        vec![LoopStart(30), Text("β".repeat(210)), LoopEnd],
    ] {
        assert!(desktop::revision("test", &[sequence(steps)]).is_err());
    }
}

#[test]
fn combined_action_releases_every_input_even_when_tapped_inside_the_gap() -> Result<()> {
    use crate::bindings::combined::Combined;
    let mut c = Combined {
        keyboard: Binding {
            mods: 1,
            ..Binding::default()
        },
        mouse: Binding {
            value: 2,
            ..Binding::new(ActionKind::Mouse)
        },
    };
    let play = |c: &Combined| -> Result<Vec<(Key, bool)>> {
        let seq = c.sequence()?;
        let steps = macro_steps(&seq.name, std::slice::from_ref(&seq))?;
        let program = Program::Macro(ActionKind::MacroRepeat, 1, steps);
        let sink = Trace::default();
        let mut p = Player::new(&sink, 1);
        p.event(0, &program, true)?;
        let now = Instant::now();
        p.tick(0, &program, now)?;
        p.event(0, &program, false)?;
        for i in 1..=12 {
            p.tick(0, &program, now + Duration::from_millis(30 * i))?;
        }
        assert!(!p.voices[0].running && p.voices[0].held.is_empty());
        drop(p);
        Ok(sink.0.into_inner())
    };
    assert_eq!(
        play(&c)?,
        [
            (Keyboard(224), true),
            (Keyboard(4), true),
            (Mouse(2), true),
            (Mouse(2), false),
            (Keyboard(4), false),
            (Keyboard(224), false)
        ]
    );
    c.mouse = Binding::new(ActionKind::DoubleClick);
    assert_eq!(play(&c)?.len(), 8);
    for code in [9, 10, 104, 105] {
        for kind in [ActionKind::Mouse, ActionKind::TurboMouse] {
            c.mouse = Binding {
                value: code,
                kind,
                count: 7,
                mods: 0,
            };
            assert_eq!(
                play(&c)?
                    .iter()
                    .filter(|(k, _)| *k == Mouse(code as u8))
                    .count(),
                1
            );
        }
    }
    Ok(())
}

#[test]
fn queue_waits_for_trailing_delays_and_replays_repeated_taps_in_order() -> Result<()> {
    let trace = Trace::default();
    let mut p = Player::new(&trace, 2);
    let cmd = |k| {
        Program::compile(
            &assignment(ActionKind::MacroQueue, 0),
            &[sequence(vec![Step::Down(k), Step::Up(k), Step::Delay(12)])],
        )
    };
    let a = cmd(4)?;
    let b = cmd(5)?;
    let now = Instant::now();
    for (i, event) in [(1, &b), (0, &a), (1, &b), (1, &b)] {
        p.event(i, event, true)?;
        p.event(i, event, false)?;
    }
    for ms in [0, 11, 12, 13, 25, 26, 38, 50, 70] {
        let t = now + Duration::from_millis(ms);
        p.tick(0, &a, t)?;
        p.tick(1, &b, t)?;
        if ms == 11 {
            assert_eq!(trace.0.borrow().len(), 2);
        }
    }
    assert!(p.queue.is_empty());
    let expected = [5, 4, 5, 5]
        .into_iter()
        .flat_map(|k| [(Key::Keyboard(k), true), (Key::Keyboard(k), false)])
        .collect::<Vec<_>>();
    assert_eq!(*trace.0.borrow(), expected);
    assert!(Binding::new(ActionKind::MacroQueue).encode().is_err());
    Ok(())
}

#[test]
fn queue_and_latched_actions_do_not_leak_into_the_next_keymap() -> Result<()> {
    use crate::{bindings::keymaps::Action, catalog::onboard::local::maps::Bank};
    let bank = |first| {
        Program::Bank(Bank {
            start: 1,
            order: vec![1, 2],
            commands: vec![first, Program::Disabled],
            travel: vec![],
        })
    };
    let toggle = bank(Program::Macro(
        ActionKind::MacroToggle,
        1,
        vec![Step::Down(4), Step::Delay(50), Step::Up(4)],
    ));
    let queue = bank(Program::Macro(
        ActionKind::MacroQueue,
        1,
        vec![Step::Down(5), Step::Delay(50), Step::Up(5)],
    ));
    let next = bank(Program::Navigate(Action::Select(2)));
    let trace = Trace::default();
    let mut p = Player::new(&trace, 3);
    let now = Instant::now();
    for (i, cmd) in [(0, &toggle), (1, &queue), (1, &queue)] {
        p.event(i, cmd, true)?;
        p.event(i, cmd, false)?;
        p.tick(i, cmd, now)?;
    }
    assert_eq!(p.queue.len(), 2);
    p.event(2, &next, true)?;
    assert!(p.queue.is_empty());
    p.tick(0, &toggle, now + Duration::from_millis(100))?;
    p.tick(1, &queue, now + Duration::from_millis(100))?;
    assert_eq!(
        *trace.0.borrow(),
        [
            (Key::Keyboard(4), true),
            (Key::Keyboard(5), true),
            (Key::Keyboard(4), false),
            (Key::Keyboard(5), false)
        ]
    );
    Ok(())
}

#[test]
fn nested_sequences_step_once_per_command_and_do_not_escape_a_loop() -> Result<()> {
    use Step::*;
    let m = Part(MacroPart::Sequence);
    let child = Sequence {
        name: "Second".into(),
        steps: vec![m.clone(), Down(5), Up(5), m.clone(), Down(6), Up(6)],
    };
    let outer = sequence(vec![
        m.clone(),
        Down(4),
        Up(4),
        m.clone(),
        Macro(child.name.clone()),
        m,
        LoopStart(2),
        Macro(child.name.clone()),
        LoopEnd,
    ]);
    let a = assignment(ActionKind::MacroRepeat, 0);
    assert!(outer.encode_in(std::slice::from_ref(&child)).is_err());
    let program = Program::compile(&a, &[outer, child.clone()])?;
    let trace = Trace::default();
    let mut p = Player::new(&trace, 1);
    for expected in [&[4][..], &[5], &[6], &[5, 6, 5, 6], &[4]] {
        p.event(0, &program, true)?;
        p.tick(0, &program, Instant::now())?;
        p.event(0, &program, false)?;
        assert_eq!(
            trace.0.take(),
            expected
                .iter()
                .flat_map(|&k| [(Keyboard(k), true), (Keyboard(k), false)])
                .collect::<Vec<_>>()
        );
    }
    let standard = sequence(vec![Macro(child.name.clone())]);
    assert!(Program::compile(&a, &[standard, child]).is_err());
    Ok(())
}

#[test]
fn multimedia_adjustments_only_play_after_desktop_review() -> Result<()> {
    use crate::catalog::levels::MicAction;
    let steps: Vec<_> = MicAction::ALL.into_iter().map(Step::Audio).collect();
    let library = [sequence(steps.clone())];
    assert!(library[0].encode().is_err());
    assert!(Program::compile(&assignment(ActionKind::MacroRepeat, 0), &library).is_err());
    let allowed = desktop::revision("test", &library)?;
    desktop::check("test", &library, allowed, &[])?;
    let mut edited = library.clone();
    edited[0].steps[0] = Step::Audio(MicAction::Toggle);
    assert!(desktop::check("test", &edited, allowed, &[]).is_err());
    let program = Program::Macro(ActionKind::MacroRepeat, 1, macro_steps("test", &library)?);
    let trace = Trace::default();
    let mut player = Player::new(&trace, 1);
    player.event(0, &program, true)?;
    let mut got = vec![];
    for i in 0..6 {
        player.tick_with(0, &program, Instant::now() + Duration::from_secs(i), |s| {
            got.push(s.clone());
            Ok(())
        })?;
    }
    assert_eq!(got, steps);
    assert!(trace.0.borrow().is_empty());
    Ok(())
}
