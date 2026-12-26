//! The older Tartarus keypads have four extended direction switches.
//! Fixed physical positions only. Unselected controls do not enter the table.
//! The filter matches both make and break with the same entry.
use super::{Backend, Entry, FilterPort, Packet, Result, Table, accessory, ensure};
use crate::catalog::onboard::{
    keypad::{self, Plan},
    local::{Sample, Signal},
    stick,
};
use anyhow::Context;

const SWITCH: u32 = 1;
const EXTENDED: u16 = 2;
const BREAK: u16 = 1;
const SCANS: [u16; 4] = [0x4b, 0x4d, 0x48, 0x50]; // Left, right, up, down

fn directions() -> Vec<Entry> {
    SCANS
        .into_iter()
        .map(|scan| {
            let mut entry = [0; size_of::<Entry>()];
            entry[4..8].copy_from_slice(&SWITCH.to_le_bytes());
            entry[10..12].copy_from_slice(&scan.to_le_bytes());
            entry[12..14].copy_from_slice(&EXTENDED.to_le_bytes());
            entry
        })
        .collect()
}

const PRESS: u16 = 0x10;
const RELEASE: u16 = 0x20;

fn entries(plan: Plan) -> Vec<Entry> {
    let mut rows = if plan.stick.is_some() {
        directions()
    } else {
        Vec::new()
    };
    for (i, &(_, _, make)) in keypad::switches(plan.pid).iter().enumerate() {
        if plan.takes(i as u8) {
            let mut e = [0; size_of::<Entry>()];
            e[4..8].copy_from_slice(&SWITCH.to_le_bytes());
            e[10..12].copy_from_slice(&make.to_le_bytes());
            rows.push(e);
        }
    }
    if plan.takes(keypad::CLICK) {
        for flags in [PRESS, RELEASE] {
            let mut e = [0; size_of::<Entry>()];
            e[4..8].copy_from_slice(&super::MOUSE.to_le_bytes());
            e[12..14].copy_from_slice(&flags.to_le_bytes());
            rows.push(e);
        }
    }
    let directions = u8::from(plan.takes(keypad::UP)) | (u8::from(plan.takes(keypad::DOWN)) << 1);
    rows.extend(super::registrations(super::Plan {
        directions,
        reversed: false,
        media: false,
    }));
    rows
}

#[derive(Default)]
struct DirectionState {
    held: [bool; 4],
}

impl DirectionState {
    fn process(
        &mut self,
        plan: Plan,
        packet: &Packet,
        mut send: impl FnMut(Signal, Sample<'static>) -> Result<()>,
    ) -> Result<()> {
        let kind = u32::from_le_bytes(packet[8..12].try_into()?);
        let source = u32::from_le_bytes(packet[16..20].try_into()?);
        let unit = u16::from_le_bytes(packet[20..22].try_into()?);
        let flags = u16::from_le_bytes(packet[24..26].try_into()?);
        ensure!(
            kind == 2 && unit != 0xabcd,
            "Unexpected keypad notification"
        );
        let (button, down) = match (source, flags) {
            (SWITCH, 0 | BREAK) => {
                let scan = u16::from_le_bytes(packet[22..24].try_into()?);
                let index = keypad::switches(plan.pid)
                    .iter()
                    .position(|&(_, _, make)| make == scan)
                    .context("Unexpected keypad button")?;
                (index as u8, flags == 0)
            }
            (SWITCH, _) => {
                if let Some(dirs) =
                    self.update(packet, plan.stick.context("Unexpected stick event")?)?
                {
                    send(Signal::Stick, Sample::Dirs(dirs))?;
                }
                return Ok(());
            }
            (super::MOUSE, PRESS | RELEASE) => (keypad::CLICK, flags == PRESS),
            (super::MOUSE, super::VERTICAL) => {
                let id = if super::turn(packet)? > 0 {
                    keypad::UP
                } else {
                    keypad::DOWN
                };
                ensure!(plan.takes(id), "Unexpected keypad scroll direction");
                send(Signal::Keypad, Sample::Button(id, true))?;
                (id, false)
            }
            _ => anyhow::bail!("Unexpected keypad signal"),
        };
        ensure!(plan.takes(button), "Unselected keypad button");
        send(Signal::Keypad, Sample::Button(button, down))
    }

    fn update(
        &mut self,
        packet: &Packet,
        eight: bool,
    ) -> Result<Option<[Option<&'static str>; 2]>> {
        let kind = u32::from_le_bytes(packet[8..12].try_into()?);
        let source = u32::from_le_bytes(packet[16..20].try_into()?);
        let unit = u16::from_le_bytes(packet[20..22].try_into()?);
        let scan = u16::from_le_bytes(packet[22..24].try_into()?);
        let flags = u16::from_le_bytes(packet[24..26].try_into()?);
        ensure!(
            kind == 2 && source == SWITCH && unit != 0xabcd && flags & !BREAK == EXTENDED,
            "Unexpected keypad signal. Stopped replacement."
        );
        let i = SCANS
            .iter()
            .position(|&s| s == scan)
            .context("Unexpected direction from the keypad filter")?;
        let down = flags & BREAK == 0;
        if self.held[i] == down {
            return Ok(None);
        }
        self.held[i] = down;
        let [left, right, up, down] = self.held.map(i16::from);
        Ok(Some(stick::directions(right - left, up - down, eight)))
    }
}

pub(in crate::catalog::onboard::local::replacement) struct Pad {
    backend: Backend,
    state: DirectionState,
    plan: Plan,
}

impl Pad {
    pub(in crate::catalog::onboard::local::replacement) fn open(
        pid: u16,
        plan: Plan,
    ) -> Result<Self> {
        ensure!(plan.valid_for(pid), "Unsupported keypad");
        let backend = Backend::open(pid, accessory::keypad_selection(plan), |port| {
            Table::acquire(port, entries(plan))
        })
        .context("Could not isolate the selected keypad inputs")?;
        Ok(Self {
            backend,
            state: DirectionState::default(),
            plan,
        })
    }
    pub(in crate::catalog::onboard::local::replacement) fn route_keys(
        &self,
        host: &crate::input_mode::Host,
        mode: &mut Option<crate::input_mode::Guard>,
    ) -> Result<()> {
        if let Backend::Existing(table, Some(unit)) = &self.backend {
            super::check_desktop()?;
            *mode = Some(host.enter(self.plan.pid, crate::input_mode::Mode::Keypad(*unit))?);
            // A mode switch must not invalidate or replace the registration
            // table. Keep the guard in the capture even if verification fails.
            table.verify()?;
        }
        Ok(())
    }
    pub(in crate::catalog::onboard::local::replacement) fn finish(self) -> Result<()> {
        self.backend.finish()
    }
    pub(in crate::catalog::onboard::local::replacement) fn drain(
        &mut self,
        mut send: impl FnMut(Signal, Sample<'static>) -> Result<()>,
    ) -> Result<()> {
        match &mut self.backend {
            Backend::Direct(session) => session.drain(|input| match input {
                accessory::Input::Button(id, down) => {
                    send(Signal::Keypad, Sample::Button(id, down))
                }
                accessory::Input::Rotation(step) => {
                    let id = if step > 0 { keypad::UP } else { keypad::DOWN };
                    send(Signal::Keypad, Sample::Button(id, true))?;
                    send(Signal::Keypad, Sample::Button(id, false))
                }
                accessory::Input::Directions(dirs) => {
                    let eight = self.plan.stick.context("Unexpected stick input")?;
                    let axis = |bit: u8| i16::from(dirs & bit != 0);
                    let value = stick::directions(axis(2) - axis(1), axis(4) - axis(8), eight);
                    send(Signal::Stick, Sample::Dirs(value))
                }
            }),
            Backend::Existing(table, _) => {
                for _ in 0..32 {
                    let Some(packet) = table.port.next().context("Lost the keypad filter")? else {
                        break;
                    };
                    self.state.process(self.plan, &packet, &mut send)?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(i: usize, down: bool) -> Packet {
        let mut raw = [0; size_of::<Packet>()];
        raw[8] = 2;
        raw[16..28].copy_from_slice(&directions()[i][4..16]);
        raw[24] |= u8::from(!down);
        raw
    }

    #[test]
    fn filters_only_the_four_extended_keypad_directions() -> Result<()> {
        assert!(
            Pad::open(
                0x2eb,
                Plan {
                    pid: 0x2eb,
                    stick: Some(false),
                    buttons: 0
                }
            )
            .is_err()
        );
        assert!(
            Pad::open(
                0x2c4,
                Plan {
                    pid: 0x2c4,
                    stick: Some(true),
                    buttons: 0
                }
            )
            .is_err()
        );
        for (i, e) in directions().iter().enumerate() {
            let mut expected = [0; size_of::<Entry>()];
            expected[4] = 1;
            expected[10] = [75, 77, 72, 80][i];
            expected[12] = 2;
            assert_eq!(e, &expected);
        }
        let mut state = DirectionState::default();
        for (offset, replacement) in [
            (8, 0),
            (16, 2),
            (22, 0),
            (22, 0x1e),
            (24, 0),
            (24, 4),
            (25, 1),
        ] {
            let mut wrong = press(0, true);
            wrong[offset] = replacement;
            assert!(state.update(&wrong, false).is_err());
        }
        let mut paired = press(0, true);
        paired[20..22].copy_from_slice(&0xabcdu16.to_le_bytes());
        assert!(state.update(&paired, false).is_err());
        assert_eq!(state.held, [false; 4]);
        Ok(())
    }

    #[test]
    fn every_keypad_control_registers_only_its_exact_edges() -> Result<()> {
        let mut state = DirectionState::default();
        for pos in 0..=keypad::DOWN {
            let plan = Plan {
                pid: 0x22b,
                buttons: 1 << pos,
                stick: None,
            };
            let rows = entries(plan);
            let turns = pos >= keypad::UP;
            let expected = if turns {
                super::super::BATCHES as usize
            } else if pos == keypad::CLICK {
                2
            } else {
                1
            };
            assert_eq!(rows.len(), expected);
            let mut taps = Vec::new();
            for row in rows {
                let mut p = [0; size_of::<Packet>()];
                p[8] = 2;
                p[16..28].copy_from_slice(&row[4..16]);
                let mut send = |kind, msg| {
                    assert_eq!(kind, Signal::Keypad);
                    let Sample::Button(button, down) = msg else {
                        panic!("wrong signal")
                    };
                    assert_eq!(button, pos);
                    taps.push(down);
                    Ok(())
                };
                state.process(plan, &p, &mut send)?;
                assert!(state.process(Plan::default(), &p, &mut send).is_err());
                if pos < keypad::CLICK {
                    p[24] = 1;
                    state.process(plan, &p, &mut send)?;
                }
            }
            assert_eq!(taps, [true, false].repeat(if turns { expected } else { 1 }));
        }
        Ok(())
    }

    #[test]
    fn legacy_mouse_numbers_use_only_their_own_scan_pairs() -> Result<()> {
        for (pid, count) in [(0x50, 7u8), (0x53, 12)] {
            for pos in 0..count {
                let plan = Plan {
                    pid,
                    buttons: 1 << pos,
                    stick: None,
                };
                let rows = entries(plan);
                assert_eq!(rows.len(), 1);
                assert_eq!(&rows[0][4..16], &[1, 0, 0, 0, 0, 0, pos + 2, 0, 0, 0, 0, 0]);
                let mut raw = [0; size_of::<Packet>()];
                raw[8] = 2;
                raw[16..28].copy_from_slice(&rows[0][4..16]);
                let mut state = DirectionState::default();
                for edge in [0, 1] {
                    raw[24] = edge;
                    let mut got = None;
                    state.process(plan, &raw, |_, e| {
                        let Sample::Button(k, down) = e else {
                            panic!("wrong side button signal")
                        };
                        got = Some((k, down));
                        Ok(())
                    })?;
                    assert_eq!(got, Some((pos, edge == 0)));
                }
                raw[22] = 0x10;
                assert!(state.process(plan, &raw, |_, _| Ok(())).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn switch_edges_make_all_four_diagonals_and_never_repeat_a_held_direction() -> Result<()> {
        for (x, y, diag) in [
            (0, 2, "KEY_UP_LEFT_ARROW"),
            (1, 2, "KEY_UP_RIGHT_ARROW"),
            (0, 3, "KEY_DOWN_LEFT_ARROW"),
            (1, 3, "KEY_DOWN_RIGHT_ARROW"),
        ] {
            for eight in [false, true] {
                let mut s = DirectionState::default();
                let horizontal = s.update(&press(x, true), eight)?.unwrap();
                assert!(s.update(&press(x, true), eight)?.is_none());
                let both = s.update(&press(y, true), eight)?.unwrap();
                if eight {
                    assert_eq!(both, [Some(diag), None]);
                } else {
                    assert_eq!(both[0], horizontal[0]);
                    assert_eq!(
                        both[1],
                        Some(if y == 2 {
                            "KEY_UP_ARROW"
                        } else {
                            "KEY_DOWN_ARROW"
                        })
                    );
                }
                assert_eq!(s.update(&press(y, false), eight)?, Some(horizontal));
                assert_eq!(s.update(&press(x, false), eight)?, Some([None, None]));
                assert!(s.update(&press(x, false), eight)?.is_none());
            }
        }
        Ok(())
    }
}
