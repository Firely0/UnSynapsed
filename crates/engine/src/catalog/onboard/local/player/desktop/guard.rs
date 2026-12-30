//! One player tick can contain 32 rows, and one row can press several
//! controls. Recheck before each new output, even within the same tick.
//! Existing holds always need their release, including after cancellation.
use super::*;
use std::sync::mpsc::{Receiver, TryRecvError};

#[derive(Debug)]
struct Interrupted;
impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Playback stopped before the next action.")
    }
}
impl std::error::Error for Interrupted {}

pub(super) fn active(cancel: &Receiver<()>, focused: impl FnOnce() -> bool) -> bool {
    // A window query can block while the playback handle is dropped.
    let running = || matches!(cancel.try_recv(), Err(TryRecvError::Empty));
    running() && focused() && running()
}

pub(super) fn check(active: impl FnOnce() -> bool) -> Result<()> {
    ensure!(active(), Interrupted);
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn text(
    text: &str,
    active: &dyn Fn() -> bool,
    mut send: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    for ch in text.chars() {
        check(active)?;
        send(ch.encode_utf8(&mut [0; 4]))?;
    }
    Ok(())
}

/// An interrupted shortcut is unfinished (false), and a linked assignment
/// simply stops (()). Never hide a real output or device error.
pub(super) fn finish<T: Default>(result: Result<T>) -> Result<T> {
    match result {
        Err(e) if e.is::<Interrupted>() => Ok(T::default()),
        other => other,
    }
}

struct Guarded<S, F> {
    output: S,
    active: F,
}

pub(super) fn output<S: Sink>(output: S, active: impl Fn() -> bool) -> impl Sink {
    Guarded { output, active }
}

impl<S: Sink, F: Fn() -> bool> Sink for Guarded<S, F> {
    fn send(&mut self, key: Key, down: bool) -> Result<()> {
        if down {
            check(&self.active)?;
        }
        self.output.send(key, down)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Key::{Keyboard, Mouse};
    use Step::*;
    use std::{cell::RefCell, sync::mpsc};

    #[derive(Default)]
    struct Trace(RefCell<Vec<(Key, bool)>>);
    impl Sink for &Trace {
        fn send(&mut self, key: Key, down: bool) -> Result<()> {
            self.0.borrow_mut().push((key, down));
            Ok(())
        }
    }

    fn release_trigger<S: Sink>(player: &mut Player<S>, program: &Program) -> Result<bool> {
        let mut down = tracks_release(program);
        playback_tick(player, program, &mut down, || Ok(false), |_| unreachable!())?
            .context("Expected the release to finish this program")
    }

    #[test]
    fn a_held_shortcut_can_stop_before_its_first_action() -> Result<()> {
        let now = Instant::now();
        for delay in [Delay(500), RandomDelay(500, 700)] {
            let program = Program::Macro(
                ActionKind::MacroHeld,
                0,
                vec![Buttons(0), Media(0), delay, Down(4), Up(4)],
            );
            for tick in [false, true] {
                let trace = Trace::default();
                let mut player = Player::new(&trace, 1);
                player.event(0, &program, true)?;
                if tick {
                    player.tick(0, &program, now)?;
                    assert!(player.voices[0].due.is_some());
                }
                assert!(!release_trigger(&mut player, &program)?);
                player.tick(0, &program, now + Duration::from_secs(1))?;
                assert!(trace.0.borrow().is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn completed_held_input_counts_across_the_next_iterations_delay() -> Result<()> {
        let now = Instant::now();
        let trace = Trace::default();
        let mut player = Player::new(&trace, 1);
        for rows in [vec![Down(4), Up(4)], vec![Wheel(true)]] {
            let steps = std::iter::once(Delay(100)).chain(rows).collect();
            let program = Program::Macro(ActionKind::MacroHeld, 0, steps);
            player.event(0, &program, true)?;
            for elapsed in [0, 101, 120] {
                player.tick(0, &program, now + Duration::from_millis(elapsed))?;
            }
            assert_eq!(player.voices[0].index, 1);
            assert!(release_trigger(&mut player, &program)?);
        }
        assert_eq!(
            *trace.0.borrow(),
            [(Keyboard(4), true), (Keyboard(4), false), (Mouse(9), true)]
        );
        let program = Program::Macro(ActionKind::MacroHeld, 0, vec![Text("sample".into())]);
        player.event(0, &program, true)?;
        player.tick_with(0, &program, now, |_| Ok(()))?;
        assert!(release_trigger(&mut player, &program)?);
        Ok(())
    }

    #[test]
    fn an_interrupted_staggered_chord_cannot_finish_or_advance_a_queue() -> Result<()> {
        let now = Instant::now();
        for tick in [false, true] {
            for delay in [0, 100] {
                let chord = held_chord(&Sequence {
                    name: "test".into(),
                    steps: vec![Down(224), Delay(delay), Down(4)],
                })
                .unwrap();
                let program = Program::Macro(ActionKind::MacroRepeat, 1, chord.steps);
                let trace = Trace::default();
                let finished = Player::new(&trace, 1).run_checked(|player| {
                    player.event(0, &program, true)?;
                    if tick {
                        player.tick(0, &program, now)?;
                    }
                    release_trigger(player, &program)
                })?;
                assert_eq!(finished, delay == 0);
                let expected = if delay == 0 {
                    vec![
                        (Keyboard(224), true),
                        (Keyboard(4), true),
                        (Keyboard(4), false),
                        (Keyboard(224), false),
                    ]
                } else if tick {
                    vec![(Keyboard(224), true), (Keyboard(224), false)]
                } else {
                    vec![]
                };
                assert_eq!(*trace.0.borrow(), expected);
            }
        }
        Ok(())
    }

    #[test]
    fn a_skipped_hold_phase_is_interrupted_but_release_actions_still_run() -> Result<()> {
        use MacroPart::{Hold, Press, Release};
        for release_action in [false, true] {
            let mut steps = vec![
                Part(Press),
                Part(Hold),
                Delay(500),
                Wheel(true),
                Part(Release),
            ];
            if release_action {
                steps.push(Wheel(false));
            }
            validate_steps(&steps, &[])?;
            let program = Program::Macro(ActionKind::MacroRepeat, 1, steps);
            for tick in [false, true] {
                let trace = Trace::default();
                let mut player = Player::new(&trace, 1);
                player.event(0, &program, true)?;
                if tick {
                    player.tick(0, &program, Instant::now())?;
                }
                assert_eq!(release_trigger(&mut player, &program)?, release_action);
                let expected = if release_action {
                    vec![(Mouse(10), true)]
                } else {
                    vec![]
                };
                assert_eq!(*trace.0.borrow(), expected);
            }
        }
        Ok(())
    }

    #[test]
    fn one_shots_do_not_probe_the_trigger_and_direct_holds_wait_for_release() -> Result<()> {
        let trace = Trace::default();
        let mut player = Player::new(&trace, 1);
        let once = Program::Macro(ActionKind::MacroRepeat, 1, vec![Down(4), Up(4)]);
        let mut down = tracks_release(&once);
        player.event(0, &once, true)?;
        assert_eq!(
            playback_tick(
                &mut player,
                &once,
                &mut down,
                || unreachable!(),
                |_| unreachable!()
            )?,
            Some(true)
        );
        let direct = Program::Direct(Mouse(6));
        let mut player = Player::new(&trace, 1);
        player.event(0, &direct, true)?;
        let mut down = tracks_release(&direct);
        for pressed in [true, false] {
            assert_eq!(
                playback_tick(
                    &mut player,
                    &direct,
                    &mut down,
                    || Ok(pressed),
                    |_| unreachable!()
                )?,
                (!pressed).then_some(true)
            );
        }
        assert_eq!(
            *trace.0.borrow(),
            [
                (Keyboard(4), true),
                (Keyboard(4), false),
                (Mouse(6), true),
                (Mouse(6), false)
            ]
        );
        Ok(())
    }

    #[test]
    fn failed_alt_release_is_not_hidden_by_focus_loss() -> Result<()> {
        struct Keys {
            releases: Vec<Key>,
            persistent: bool,
        }
        impl Sink for &mut Keys {
            fn send(&mut self, key: Key, down: bool) -> Result<()> {
                if !down {
                    self.releases.push(key);
                    ensure!(self.releases.len() != 1, "transient keypad release");
                    ensure!(
                        !self.persistent || key != Keyboard(226),
                        "declined Alt release"
                    );
                }
                Ok(())
            }
        }
        for persistent in [true, false] {
            let mut keys = Keys {
                releases: vec![],
                persistent,
            };
            let focused = std::cell::Cell::new(true);
            let run = Player::new(output(&mut keys, || focused.get()), 1).run_checked(|p| {
                p.change(0, Keyboard(226), true)?;
                p.change(0, Keyboard(91), true)?;
                focused.set(false);
                check(|| focused.get())?;
                Ok(true)
            });
            let result = finish(run);
            if persistent {
                let err = result.unwrap_err();
                assert_eq!(err.root_cause().to_string(), "declined Alt release");
            } else {
                assert!(!result?);
            }
            let mut expected = vec![Keyboard(91), Keyboard(91), Keyboard(226)];
            if persistent {
                expected.push(Keyboard(226));
            }
            assert_eq!(keys.releases, expected);
        }
        Ok(())
    }

    #[test]
    fn focus_loss_in_one_tick_stops_nested_queues_before_any_new_press_or_motion() -> Result<()> {
        for action in [
            Down(4),
            Buttons(3),
            Media(0xcd),
            Cursor(7, 9),
            Wheel(true),
            HorizontalWheel(false),
        ] {
            let release = match action {
                Down(k) => Up(k),
                Buttons(_) => Buttons(0),
                Media(_) => Media(0),
                _ => Delay(0),
            };
            let library = [
                Sequence {
                    name: "root".into(),
                    steps: vec![LoopStart(2), Macro("child".into()), LoopEnd],
                },
                Sequence {
                    name: "child".into(),
                    steps: vec![Down(225), action, release, Up(225)],
                },
            ];
            let events = macro_steps("root", &library)?;
            let program = Program::Macro(ActionKind::MacroQueue, 1, events);
            let trace = Trace::default();
            let mut player = Player::new(output(&trace, || trace.0.borrow().is_empty()), 1);
            for _ in 0..2 {
                player.event(0, &program, true)?;
            }
            let result = player.tick(0, &program, Instant::now());
            assert!(result.as_ref().is_err_and(|e| e.is::<Interrupted>()));
            finish(result)?;
            drop(player);
            assert_eq!(
                *trace.0.borrow(),
                [(Keyboard(225), true), (Keyboard(225), false)]
            );
        }
        Ok(())
    }

    #[test]
    fn interrupted_chords_and_button_masks_release_only_the_successful_edges() -> Result<()> {
        for (program, first) in [
            (Program::Chord(vec![224, 25]), Keyboard(224)),
            (
                Program::Macro(ActionKind::MacroRepeat, 1, vec![Buttons(3), Buttons(0)]),
                Mouse(1),
            ),
        ] {
            let trace = Trace::default();
            let mut player = Player::new(output(&trace, || trace.0.borrow().is_empty()), 1);
            let result = player
                .event(0, &program, true)
                .and_then(|_| player.tick(0, &program, Instant::now()));
            assert!(!finish(result.map(|_| true))?);
            drop(player);
            assert_eq!(*trace.0.borrow(), [(first, true), (first, false)]);
        }
        Ok(())
    }

    #[test]
    fn lost_access_during_phased_hold_cleans_up_without_running_release_actions() -> Result<()> {
        let program = Program::Macro(
            ActionKind::MacroRepeat,
            1,
            vec![
                Part(MacroPart::Press),
                Down(225),
                Part(MacroPart::Hold),
                Down(4),
                Delay(200),
                Up(4),
                Part(MacroPart::Release),
                Up(225),
                Wheel(true),
            ],
        );
        let trace = Trace::default();
        let (stop, cancel) = mpsc::channel();
        let mut player = Player::new(output(&trace, || active(&cancel, || true)), 1);
        player.event(0, &program, true)?;
        player.tick(0, &program, Instant::now())?;
        drop(stop);
        player.event(0, &program, false)?;
        let result = player.tick(0, &program, Instant::now());
        assert!(!finish(result.map(|_| true))?);
        drop(player);
        assert_eq!(
            *trace.0.borrow(),
            [
                (Keyboard(225), true),
                (Keyboard(4), true),
                (Keyboard(4), false),
                (Keyboard(225), false),
            ]
        );
        Ok(())
    }

    #[test]
    fn cancellation_during_focus_query_is_immediate_and_device_errors_still_surface() {
        let (stop, cancel) = mpsc::channel();
        assert!(!active(&cancel, || {
            stop.send(()).unwrap();
            true
        }));
        assert!(finish::<bool>(Err(anyhow::anyhow!("Output failed"))).is_err());
    }

    #[test]
    fn quartz_text_stops_between_characters_and_never_splits_a_surrogate_pair() -> Result<()> {
        let typed = RefCell::new(String::new());
        let result = text("𝄞tail", &|| typed.borrow().is_empty(), |s| {
            typed.borrow_mut().push_str(s);
            Ok(())
        });
        assert!(!finish(result.map(|_| true))?);
        assert_eq!(typed.into_inner(), "𝄞");
        Ok(())
    }
}
