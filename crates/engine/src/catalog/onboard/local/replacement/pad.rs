//! Linux and macOS acquire dedicated interfaces for gaming keypads and
//! number pads. Merge duplicate reports from the same physical control, relay
//! untouched controls immediately and send only selected positions to the
//! dry run / player. No source outside the fixed keypad layout is accepted.
use super::{Result, Sample, Signal, ensure, keypad};
#[cfg(any(test, target_os = "macos"))]
pub(super) mod hid;
#[cfg(not(windows))]
use crate::catalog::onboard::output;
use crate::catalog::onboard::{
    local::player::{Key, Player, Program, Sink},
    stick,
};
use anyhow::Context;

pub(super) const FIRST_DIRECTION: u8 = 24;
const DIRECTIONS: [u8; 4] = [0x50, 0x4f, 0x52, 0x51];
const DIR_MASK: u32 = 15 << FIRST_DIRECTION;
const BUTTONS: u32 = (1 << keypad::CLICK) - 1;
const MIDDLE: u32 = 1 << keypad::CLICK;

// The boot and extended interfaces can both describe a held switch.
// Neither is allowed to release the other interface's active position.
#[derive(Clone, Copy, Default)]
pub(super) struct Snapshot {
    pub held: u32,
    pub steps: i16,
}

#[cfg(not(windows))]
pub(super) type Native = Board<Option<output::Output>>;
pub(super) struct Board<S: Sink> {
    plan: keypad::Plan,
    held: [u32; 3],
    passthrough: Player<S>,
}

#[cfg(not(windows))]
impl Native {
    pub(super) fn open(plan: keypad::Plan) -> Result<Self> {
        let pointer = plan.wheel() && !(keypad::CLICK..=keypad::DOWN).all(|id| plan.takes(id));
        let needed = (1 << keypad::switches(plan.pid).len()) - 1;
        let keys = plan.keys()
            && ((!keypad::side(plan.pid) && plan.stick.is_none())
                || plan.buttons & needed != needed);
        let sink = (pointer || keys)
            .then(|| output::Output::open(pointer, false))
            .transpose()?;
        Ok(Self::new(plan, sink))
    }
}

impl<S: Sink> Board<S> {
    pub(super) fn new(plan: keypad::Plan, sink: S) -> Self {
        Self {
            plan,
            held: [0; 3],
            passthrough: Player::new(sink, 28),
        }
    }
    pub(super) fn update(
        &mut self,
        source: usize,
        state: Snapshot,
        mut send: impl FnMut(Signal, Sample<'static>) -> Result<()>,
    ) -> Result<()> {
        let allowed = if keypad::side(self.plan.pid) {
            (1 << keypad::switches(self.plan.pid).len()) - 1
        } else {
            BUTTONS | DIR_MASK
        };
        ensure!(
            match source {
                0 | 1 => self.plan.keys() && state.held & !allowed == 0 && state.steps == 0,
                2 =>
                    self.plan.wheel()
                        && state.held & !MIDDLE == 0
                        && state.steps.unsigned_abs() <= 32,
                _ => false,
            },
            "Unexpected keypad report"
        );
        let before = self.held.iter().fold(0, |a, &n| a | n);
        self.held[source] = state.held;
        let after = self.held.iter().fold(0, |a, &n| a | n);
        let changed = before ^ after;
        let switches = self.plan.stick.is_some();
        let separate = if switches {
            changed & !DIR_MASK
        } else {
            changed
        };
        let dirs = self
            .plan
            .stick
            .filter(|_| changed & DIR_MASK != 0)
            .map(|eight| {
                let held = |offset: u8| i16::from(after & (1 << (FIRST_DIRECTION + offset)) != 0);
                stick::directions(held(1) - held(0), held(2) - held(3), eight)
            });
        // Eight-way input passes through the diagonal filter. Never fold
        // even a single cardinal edge into a key report behind its back.
        let paired_dirs = dirs.filter(|_| self.plan.stick == Some(false));
        let selected = separate & self.plan.buttons;
        let together = selected != 0
            && (!selected.is_power_of_two() || paired_dirs.is_some())
            && !keypad::side(self.plan.pid);
        for down in [false, true] {
            // Finish any native key releases (e.g. Left Shift) before
            // dispatching replacement presses from the same report.
            let mut bits = separate & if down { after } else { before };
            if down {
                // Send native Shift/Alt before the keypad chord even when
                // the modifier's position follows the key in the report.
                let mut native = bits & BUTTONS & !self.plan.buttons;
                while native != 0 {
                    let pos = native.trailing_zeros() as usize;
                    native &= native - 1;
                    if let Some(&(_, key @ 224..=231, _)) = keypad::switches(self.plan.pid).get(pos)
                    {
                        self.passthrough
                            .event(pos, &Program::Direct(Key::Keyboard(key)), true)?;
                        bits &= !(1 << pos);
                    }
                }
            }
            if down && together {
                send(
                    Signal::Keypad,
                    Sample::KeypadFrame {
                        changed: selected,
                        held: after & selected,
                        dirs: paired_dirs,
                    },
                )?;
            }
            while bits != 0 {
                let pos = bits.trailing_zeros() as u8;
                bits &= bits - 1;
                if self.plan.takes(pos) {
                    if !together {
                        send(Signal::Keypad, Sample::Button(pos, down))?;
                    }
                } else {
                    let key = match pos {
                        keypad::CLICK => Key::Mouse(3),
                        FIRST_DIRECTION..=27 => {
                            Key::Keyboard(DIRECTIONS[usize::from(pos - FIRST_DIRECTION)])
                        }
                        _ => Key::Keyboard(
                            keypad::switches(self.plan.pid)
                                .get(pos as usize)
                                .context("Unknown keypad position")?
                                .1,
                        ),
                    };
                    self.passthrough
                        .event(pos as usize, &Program::Direct(key), down)?;
                }
            }
        }
        if (!together || paired_dirs.is_none())
            && let Some(dirs) = dirs
        {
            send(Signal::Stick, Sample::Dirs(dirs))?;
        }
        let up = state.steps > 0;
        let pos = if up { keypad::UP } else { keypad::DOWN };
        for _ in 0..state.steps.unsigned_abs() {
            if self.plan.takes(pos) {
                send(Signal::Keypad, Sample::Button(pos, true))?;
                send(Signal::Keypad, Sample::Button(pos, false))?;
            } else {
                self.passthrough.event(
                    pos as usize,
                    &Program::Direct(Key::Mouse(if up { 9 } else { 10 })),
                    true,
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    #[derive(Default)]
    struct Log(RefCell<Vec<(Key, bool)>>);
    impl Sink for &Log {
        fn send(&mut self, key: Key, down: bool) -> Result<()> {
            self.0.borrow_mut().push((key, down));
            Ok(())
        }
    }

    #[test]
    fn backlogged_iohid_interfaces_emit_one_edge_per_tap() -> Result<()> {
        for (pid, ext) in [(0x22b, 16), (0x244, 24)] {
            let log = Log::default();
            let mut board = Board::new(
                keypad::Plan {
                    pid,
                    buttons: 1,
                    stick: None,
                },
                &log,
            );
            let inputs = [(0, 8, 0), (1, ext, 1)];
            let mut remaining = [4, 4];
            let mut edges = Vec::new();
            hid::drain(
                pid,
                &inputs,
                |&source, buf| {
                    if remaining[source] == 0 {
                        return Ok(0);
                    }
                    buf.fill(0);
                    buf[0] = source as u8;
                    if remaining[source] % 2 == 0 {
                        buf[2] = 30;
                    }
                    remaining[source] -= 1;
                    Ok(inputs[source].1)
                },
                |source, state| {
                    board.update(source, state, |_, sample| {
                        let Sample::Button(0, down) = sample else {
                            panic!("Unexpected key")
                        };
                        edges.push(down);
                        Ok(())
                    })
                },
            )?;
            assert_eq!(edges, [true, false, true, false]);
            assert!(log.0.borrow().is_empty());
        }
        Ok(())
    }

    #[test]
    fn saved_tartarus_assignment_replaces_one_key_across_both_reports() -> Result<()> {
        use crate::{
            bindings::{ActionKind, Binding},
            catalog::onboard::local::{
                Automatic, Control, Gate, PRODUCTS, Selection, dispatch, selected_rules,
            },
            model::Library,
            product::Assignment,
        };
        use std::sync::atomic::Ordering;

        for (pid, size) in [(0x244, 24), (0x22b, 16)] {
            let p = &PRODUCTS[&pid];
            let mut lib = Library::default();
            let set = lib.products.entry(pid).or_default();
            set.entries.get_mut(&set.selected).unwrap()[0].insert(
                "KEY_1".into(),
                Assignment {
                    binding: Binding {
                        value: 9,
                        ..Binding::new(ActionKind::Shortcut)
                    },
                    name: None,
                },
            );
            let mut auto = Automatic::default();
            auto.record(p, &lib, false, &["KEY_1"])?;
            let (rules, warnings, _) = selected_rules(p, &lib, false, Some(&auto));
            assert!(warnings.is_empty() && rules.len() == 1);
            let ctl = Control::automatic(1);
            ctl.select_auto(0, None);
            let selection = Selection::new(&rules, 1, &ctl, false)?;
            let plan = keypad::Plan {
                pid,
                buttons: selection.keypad_buttons,
                stick: None,
            };
            assert!(plan.valid_for(pid) && plan.takes(0));
            let (original, mapped) = (Log::default(), Log::default());
            let mut board = Board::new(plan, &original);
            let mut player = Player::new(&mapped, 1);
            let mut gates = [Gate::default()];
            ctl.isolated.store(true, Ordering::Release);
            ctl.activate_auto();
            // Key 01 (USB usage 30) on both interfaces, Key 02 on boot only.
            for (source, a, b) in [(0, 30, 31), (1, 30, 0), (0, 0, 0), (1, 0, 0)] {
                let mut data = vec![0; if source == 0 { 8 } else { size }];
                data[0] = source as u8;
                data[2..4].copy_from_slice(&[a, b]);
                board.update(source, hid::decode(pid, source, &data)?, |kind, sample| {
                    dispatch(&rules, &mut gates, &ctl, Some(&mut player), kind, sample)
                })?;
            }
            assert_eq!(
                *mapped.0.borrow(),
                [(Key::Keyboard(9), true), (Key::Keyboard(9), false)]
            );
            assert_eq!(
                *original.0.borrow(),
                [(Key::Keyboard(31), true), (Key::Keyboard(31), false)]
            );
        }
        Ok(())
    }

    #[test]
    fn simultaneous_keypad_reports_resolve_hypershift_before_the_key_or_direction() -> Result<()> {
        use crate::{
            bindings::{ActionKind, Binding},
            catalog::onboard::local::{Control, Gate, PRODUCTS, dispatch, playback_rules},
            model::Library,
            product::Assignment,
        };
        use std::sync::atomic::Ordering;

        for pid in [0x22b, 0x244] {
            for (modifier, target, held) in [
                ("KEY_SPACEBAR", "KEY_1", (1 << 19) | 1),
                ("KEY_UP_ARROW", "KEY_1", (4 << FIRST_DIRECTION) | 1),
                (
                    "KEY_SPACEBAR",
                    "KEY_UP_ARROW",
                    (1 << 19) | (4 << FIRST_DIRECTION),
                ),
                ("KEY_UP_ARROW", "KEY_RIGHT_ARROW", 6 << FIRST_DIRECTION),
            ] {
                let mut lib = Library::default();
                let set = lib.products.entry(pid).or_default();
                let entries = set.entries.get_mut(&set.selected).unwrap();
                entries[0].insert(
                    modifier.into(),
                    Assignment {
                        binding: Binding::new(ActionKind::HyperShift),
                        name: None,
                    },
                );
                for (layer, value) in entries.iter_mut().zip([4, 5]) {
                    layer.insert(
                        target.into(),
                        Assignment {
                            binding: Binding {
                                value,
                                ..Binding::new(ActionKind::Shortcut)
                            },
                            name: None,
                        },
                    );
                }
                let (mut rules, warnings, _) = playback_rules(&PRODUCTS[&pid], &lib, false);
                assert!(warnings.is_empty(), "{warnings:?}");
                // The input's physical order must not change which action wins.
                rules.sort_by_key(|r| matches!(r.program, Program::Modifier));
                let ctl = Control::automatic((1 << rules.len()) - 1);
                ctl.select_auto(0, None);
                ctl.isolated.store(true, Ordering::Release);
                ctl.activate_auto();
                let (original, mapped) = (Log::default(), Log::default());
                let mut board = Board::new(
                    keypad::Plan {
                        pid,
                        buttons: held & BUTTONS,
                        stick: Some(false),
                    },
                    &original,
                );
                let mut player = Player::new(&mapped, rules.len());
                let mut gates: Vec<_> = (0..rules.len()).map(|_| Gate::default()).collect();
                for (source, held) in [(0, held), (1, held), (0, 0), (1, 0)] {
                    board.update(source, Snapshot { held, steps: 0 }, |kind, sample| {
                        dispatch(&rules, &mut gates, &ctl, Some(&mut player), kind, sample)
                    })?;
                }
                assert!(original.0.borrow().is_empty());
                assert_eq!(
                    *mapped.0.borrow(),
                    [(Key::Keyboard(5), true), (Key::Keyboard(5), false)],
                    "{pid:04X} {modifier} {target}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn native_modifiers_arrive_before_mapped_keys_in_the_same_report() -> Result<()> {
        for (pos, usage) in [(15, 225), (20, 226)] {
            for chord in [1, 1 | 1 << 19] {
                let log = Log::default();
                let mut board = Board::new(
                    keypad::Plan {
                        pid: 0x244,
                        buttons: chord,
                        stick: None,
                    },
                    &log,
                );
                let mut seen = false;
                board.update(
                    0,
                    Snapshot {
                        held: chord | 1 << pos,
                        steps: 0,
                    },
                    |_, _| {
                        assert_eq!(*log.0.borrow(), [(Key::Keyboard(usage), true)]);
                        seen = true;
                        Ok(())
                    },
                )?;
                assert!(seen);
                board.update(0, Snapshot::default(), |_, _| Ok(()))?;
                assert_eq!(log.0.borrow().last(), Some(&(Key::Keyboard(usage), false)));
            }
        }
        Ok(())
    }

    #[test]
    fn native_modifiers_release_before_a_new_hypershift_chord() -> Result<()> {
        let log = Log::default();
        let chord = 1 | 1 << 19;
        let mut board = Board::new(
            keypad::Plan {
                pid: 0x22b,
                buttons: chord,
                stick: None,
            },
            &log,
        );
        board.update(
            0,
            Snapshot {
                held: 1 << 15,
                steps: 0,
            },
            |_, _| unreachable!(),
        )?;
        let mut seen = false;
        board.update(
            0,
            Snapshot {
                held: chord,
                steps: 0,
            },
            |_, sample| {
                assert!(matches!(sample, Sample::KeypadFrame { .. }));
                assert_eq!(
                    *log.0.borrow(),
                    [(Key::Keyboard(225), true), (Key::Keyboard(225), false)]
                );
                seen = true;
                Ok(())
            },
        )?;
        assert!(seen);
        Ok(())
    }

    #[test]
    fn simultaneous_buttons_cannot_bypass_the_eight_way_filter() -> Result<()> {
        use super::super::diagonal::Filter;
        use std::time::{Duration, Instant};
        let log = Log::default();
        let mut board = Board::new(
            keypad::Plan {
                pid: 0x022b,
                buttons: 3,
                stick: Some(true),
            },
            &log,
        );
        for pressed in [1, 3] {
            let mut filter = Filter::default();
            let mut seen = Vec::new();
            let mut send = |kind, sample| {
                let (Signal::Stick, Sample::Dirs([direction, None])) = (kind, sample) else {
                    panic!("Expected a filtered direction");
                };
                seen.push(direction);
                Ok(())
            };
            let start = Instant::now();
            for (ms, held) in [
                (0, pressed | (4 << FIRST_DIRECTION)),
                (10, pressed),
                (20, 0),
            ] {
                let now = start + Duration::from_millis(ms);
                board.update(0, Snapshot { held, steps: 0 }, |kind, sample| {
                    match (kind, sample) {
                        (Signal::Stick, Sample::Dirs([dir, None])) => {
                            filter.dispatch(now, kind, Sample::Dirs([dir, None]), &mut send)
                        }
                        (
                            Signal::Keypad,
                            Sample::Button(..) | Sample::KeypadFrame { dirs: None, .. },
                        ) => Ok(()),
                        _ => panic!("Direction bypassed its filter"),
                    }
                })?;
                filter.flush(now, &mut send)?;
            }
            assert_eq!(seen, [Some("KEY_UP_DPAD"), None]);
        }
        Ok(())
    }

    #[test]
    fn duplicate_interfaces_do_not_double_fire_and_only_unselected_controls_pass() -> Result<()> {
        let log = Log::default();
        let mut routed = Vec::new();
        let mut dirs = Vec::new();
        {
            let plan = keypad::Plan {
                pid: 0x244,
                buttons: 1 | (1 << keypad::DOWN),
                stick: Some(true),
            };
            let mut board = Board::new(plan, &log);
            for (source, held, steps) in [
                (0, 3 | (6 << FIRST_DIRECTION), 0),
                (1, 1, 0),
                (0, 0, 0),
                (1, 0, 0),
                (2, MIDDLE, -1),
                (2, MIDDLE, 1),
            ] {
                board.update(source, Snapshot { held, steps }, |kind, sample| {
                    match (kind, sample) {
                        (Signal::Keypad, Sample::Button(i, press)) => routed.push((i, press)),
                        (Signal::Stick, Sample::Dirs(d)) => dirs.push(d),
                        _ => panic!("unexpected control"),
                    }
                    Ok(())
                })?;
            }
            assert!(
                board
                    .update(2, Snapshot { held: 1, steps: 0 }, |_, _| Ok(()))
                    .is_err()
            );
            assert!(
                board
                    .update(
                        1,
                        Snapshot {
                            held: MIDDLE,
                            steps: 0
                        },
                        |_, _| Ok(())
                    )
                    .is_err()
            );
        }
        assert_eq!(
            routed,
            [
                (0, true),
                (0, false),
                (keypad::DOWN, true),
                (keypad::DOWN, false)
            ]
        );
        assert_eq!(dirs, [[Some("KEY_UP_RIGHT_ARROW"), None], [None, None]]);
        assert_eq!(
            *log.0.borrow(),
            [
                (Key::Keyboard(31), true),
                (Key::Keyboard(31), false),
                (Key::Mouse(3), true),
                (Key::Mouse(9), true),
                (Key::Mouse(3), false)
            ]
        );
        Ok(())
    }

    #[test]
    fn only_switches_and_controls_on_a_claimed_interface_are_forwarded() -> Result<()> {
        let log = Log::default();
        let plan = keypad::Plan {
            pid: 0x22b,
            buttons: 1,
            stick: None,
        };
        let mut board = Board::new(plan, &log);
        let state = Snapshot {
            held: 1 << FIRST_DIRECTION,
            steps: 0,
        };
        board.update(1, state, |_, _| panic!("not selected"))?;
        board.update(1, Snapshot::default(), |_, _| panic!("not selected"))?;
        assert_eq!(
            *log.0.borrow(),
            [(Key::Keyboard(80), true), (Key::Keyboard(80), false)]
        );
        assert!(board.update(2, Snapshot::default(), |_, _| Ok(())).is_err());
        assert!(
            board
                .update(
                    0,
                    Snapshot {
                        held: 1 << 28,
                        steps: 0
                    },
                    |_, _| Ok(())
                )
                .is_err()
        );
        Ok(())
    }
}
