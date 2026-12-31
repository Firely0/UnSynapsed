//! DeathAdder Elite (005C) logo and wheel on the direct USB connection.
//! The two fixed 0F/84 brightness selectors already in the catalog remain
//! independent. Only accept live (slot zero) effects that round-trip on both
//! LEDs. Studio and games share the same checked one-zone edits. There
//! is no matrix command or saved-profile effect.
use super::{Change, Control, Link, Readings, Value, effect_control, presets, region_records};
use anyhow::{Context, Result, ensure};
mod game;
pub(super) use game::Playback;

pub(super) const PID: u16 = 0x005c;
const TX: u8 = 0x3f;
const EFFECTS: u16 = 0x2e; // Static, Breathing, Spectrum, Reactive

fn brightness(zone: u8) -> Control {
    Control::Brightness {
        tx: TX,
        extended: true,
        zone,
    }
}

fn effects(l: &mut Link) -> Result<[(Control, Value); 2]> {
    ensure!(
        l.pid == PID && l.io.paired_receiver().is_none(),
        "Wrong lighting connection"
    );
    let reply = l.request(TX, 15, 0x80, 80, &[])?;
    // The lighting manifest lists two single RGB cells, in either order.
    ensure!(
        matches!(
            region_records(&reply)?,
            [1, _, 3, 1, 1, 4, _, 3, 1, 1] | [4, _, 3, 1, 1, 1, _, 3, 1, 1]
        ),
        "No compatible lighting zones"
    );
    let mut read = |zone| -> Result<(Control, Value)> {
        let Control::Effect { mask, .. } = effect_control(l, TX, zone)? else {
            anyhow::bail!("Unknown lighting zone")
        };
        let mask = mask & EFFECTS;
        ensure!(mask != 0, "No supported quick effects");
        let raw = l.request(TX, 15, 0x82, 80, &[0, zone])?;
        let value = presets::decode(&raw, mask, 0, zone)?;
        // A live read must reproduce every setting, including flags and
        // timing. Only zero report padding may follow the canonical bytes.
        let bytes = presets::data(0, zone, value)?;
        ensure!(
            presets::supported_on(PID, mask, value, None)
                && raw
                    .strip_prefix(bytes.as_slice())
                    .is_some_and(|tail| tail.iter().all(|&b| b == 0)),
            "Unsupported effect options for this device"
        );
        Ok((Control::Effect { tx: TX, zone, mask }, value))
    };
    Ok([read(1)?, read(4)?])
}

pub(super) fn discover(l: &mut Link, rows: &mut Readings) {
    // A firmware that only understands the legacy brightness commands keeps
    // those two controls. Never let a partial probe authorize a change.
    if [1, 4].iter().all(|&zone| {
        rows.iter()
            .any(|(c, v)| *c == brightness(zone) && matches!(v, Ok(Value::Brightness(_))))
    }) && let Ok(pair) = effects(l)
    {
        rows.extend(pair.map(|(c, v)| (c, Ok(v))));
    }
}

fn check_levels(l: &mut Link, allowed: &[(Control, Value)]) -> Result<()> {
    for c in [brightness(1), brightness(4)] {
        ensure!(
            allowed.contains(&(c, c.read(l)?)),
            "Lighting changed since the last read"
        );
    }
    Ok(())
}

pub(super) fn apply(l: &mut Link, allowed: &[(Control, Value)], change: Change) -> Result<()> {
    apply_checked(l, allowed, change, |_| Ok(()))
}

// Keep the player's two-effect and two-level receipt separate
// from the rest of the mouse editor. Never infer an effect from a level.
fn snapshot(l: &mut Link) -> Result<[(Control, Value); 4]> {
    let [wheel, logo] = effects(l)?;
    let level = |l: &mut Link, zone| {
        let control = brightness(zone);
        control.read(l).map(|value| (control, value))
    };
    Ok([wheel, logo, level(l, 1)?, level(l, 4)?])
}

fn apply_checked(
    l: &mut Link,
    allowed: &[(Control, Value)],
    change: Change,
    authorize: impl FnOnce(&mut Link) -> Result<()>,
) -> Result<()> {
    let Control::Effect { zone, .. } = change.control else {
        anyhow::bail!("Unknown lighting zone")
    };
    ensure!(
        l.pid == PID && l.io.paired_receiver().is_none(),
        "Wrong lighting connection"
    );
    check_levels(l, allowed)?;
    let mut expected = effects(l)?;
    ensure!(
        expected.iter().all(|row| allowed.contains(row)),
        "Lighting changed since the last read"
    );
    let target = expected
        .iter_mut()
        .find(|row| **row == (change.control, change.previous))
        .context("Lighting capabilities changed")?;
    target.1 = change.next;
    let data = presets::data(0, zone, change.next)?;
    authorize(l)?;
    let ack = l.request(TX, 15, 2, data.len() as u8, &data);
    // A missing reply can still mean success. Re-read both zones before
    // deciding. Never retry the write or roll over someone else's change.
    let actual = effects(l);
    if actual.as_ref().ok() != Some(&expected) {
        ack?;
        actual?;
        anyhow::bail!("Device did not confirm the new value");
    }
    check_levels(l, allowed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{PRODUCTS, Session, presets::Preset, read_controls_with, restore, scenes};
    use crate::link::Transport;
    use std::{cell::RefCell, rc::Rc};
    mod games;
    mod studio;

    type Handoff = Box<dyn FnOnce(&mut Mouse)>;

    #[derive(Default)]
    struct Mouse {
        reports: usize,
        after_first: Option<Handoff>,
        paired: bool,
        regions: Vec<u8>,
        masks: [Vec<u8>; 2],
        effects: [Vec<u8>; 2],
        levels: [u8; 2],
        live: [u8; 2],
        level_writes: Vec<(u8, u8)>,
        writes: Vec<Vec<u8>>,
        ignore: bool,
        lost_ack: bool,
        change_other: bool,
    }

    fn mouse() -> Rc<RefCell<Mouse>> {
        Rc::new(RefCell::new(Mouse {
            regions: vec![4, 0, 3, 1, 1, 1, 0, 3, 1, 1],
            masks: [vec![1, 1, 2, 3, 5, 8, 0], vec![4, 1, 2, 3, 4, 5, 8]],
            effects: [vec![0, 1, 3, 0, 0, 0], vec![0, 4, 1, 0, 0, 1, 1, 2, 3]],
            levels: [85, 73],
            live: [192, 128],
            ..Default::default()
        }))
    }
    struct Usb(Rc<RefCell<Mouse>>, [u8; 90]);
    impl Transport for Usb {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.0.borrow().paired.then_some((0x1234, false))
        }
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            assert_eq!((packet[1], packet[6]), (0x3f, 15));
            let mut m = self.0.borrow_mut();
            m.reports += 1;
            let index = |zone| match zone {
                1 => 0,
                4 => 1,
                _ => panic!("Unknown LED {zone}"),
            };
            let result = match &packet[5..] {
                [3, 15, 0x84, 1, z, ..] => vec![1, *z, m.levels[index(*z)]],
                [3, 15, 0x84, 0, z, ..] => vec![0, *z, m.live[index(*z)]],
                [3, 15, 4, 0, z, n, ..] => {
                    m.live[index(*z)] = *n;
                    m.level_writes.push((*z, *n));
                    vec![0, *z, *n]
                }
                [80, 15, 0x80, ..] if !m.paired => m.regions.clone(),
                [80, 15, 0x81, z, ..] if !m.paired => m.masks[index(*z)].clone(),
                [80, 15, 0x82, 0, z, ..] if !m.paired => m.effects[index(*z)].clone(),
                [len, 15, 2, 0, z, ..] if !m.paired => {
                    let data = packet[8..8 + usize::from(*len)].to_vec();
                    m.writes.push(data.clone());
                    if !m.ignore {
                        m.effects[index(*z)] = data.clone();
                    }
                    if m.change_other {
                        m.effects[1 - index(*z)][2] = 8;
                    }
                    ensure!(!m.lost_ack, "No reply");
                    data
                }
                _ => panic!("Unexpected lighting command {:?}", &packet[5..12]),
            };
            // Intervention after the final level read of the first edit.
            // Its verified reply is already frozen, the next edit must
            // independently check both lights before doing anything.
            if m.writes.len() == 1
                && matches!(&packet[5..], [3, 15, 0x84, 1, 4, ..])
                && let Some(change) = m.after_first.take()
            {
                change(&mut m);
            }
            self.1 = *packet;
            self.1[0] = 2;
            self.1[5] = result.len() as u8;
            self.1[8..8 + result.len()].copy_from_slice(&result);
            self.1[88] = self.1[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.1)
        }
    }

    fn link(m: &Rc<RefCell<Mouse>>) -> Link {
        Link {
            pid: PID,
            io: Box::new(Usb(m.clone(), [0; 90])),
        }
    }

    fn inspect(m: &Rc<RefCell<Mouse>>) -> Session {
        let mut l = link(m);
        let rows = read_controls_with(&PRODUCTS[&PID], &mut l, |c, l| match c {
            Control::Brightness { .. } | Control::Effect { .. } => c.read(l),
            _ => Ok(Value::Brightness(0)), // Keep the simulation on the lighting path.
        });
        let allowed = rows
            .into_iter()
            .filter_map(|(c, v)| v.ok().map(|v| (c, v)))
            .collect();
        Session::from_controls(l, allowed, None)
    }

    fn edits(session: &Session) -> Vec<Change> {
        session
            .0
            .as_ref()
            .unwrap()
            .1
            .iter()
            .filter_map(|&(control, previous)| {
                let Control::Effect { zone, mask, .. } = control else {
                    return None;
                };
                assert_eq!(mask, 0x2e);
                assert!(control.live_only_for(PID));
                assert!(!restore::eligible(PID, control));
                Some(Change {
                    pid: PID,
                    control,
                    previous,
                    next: Value::Effect(1, [zone, 6, 8]),
                })
            })
            .collect()
    }

    #[test]
    fn verified_effects_change_only_one_zone_and_can_be_restored() {
        assert!(scenes::candidate(PID));
        let m = mouse();
        let before = m.borrow().effects.clone();
        for idx in 0..2 {
            let mut session = inspect(&m);
            let choices = edits(&session);
            assert_eq!(choices.len(), 2);
            let edit = choices[idx];
            session.apply(edit).unwrap();
            let Control::Effect { zone, .. } = edit.control else {
                unreachable!()
            };
            assert_eq!(
                m.borrow().writes.last().unwrap(),
                &[0, zone, 1, 0, 0, 1, zone, 6, 8]
            );
            assert_eq!(m.borrow().levels, [85, 73]);
            let mut session = inspect(&m);
            session
                .apply(Change {
                    previous: edit.next,
                    next: edit.previous,
                    ..edit
                })
                .unwrap();
            assert_eq!(m.borrow().effects, before);
        }
        assert_eq!(m.borrow().writes.len(), 4);
    }

    #[test]
    fn supported_presets_use_only_the_live_selector_and_preserve_brightness() {
        use crate::catalog::presets::Palette;
        let m = mouse();
        m.borrow_mut().regions.rotate_left(5);
        for (next, wire) in [
            (Value::Effect(2, [5, 6, 7]), vec![0, 4, 2, 1, 0, 1, 5, 6, 7]),
            (
                Value::Preset(Preset::Breathing(Palette::Pair([1, 2, 3], [4, 5, 6]))),
                vec![0, 4, 2, 2, 0, 2, 1, 2, 3, 4, 5, 6],
            ),
            (
                Value::Preset(Preset::Breathing(Palette::Random)),
                vec![0, 4, 2, 0, 0, 0],
            ),
            (
                Value::Preset(Preset::Reactive {
                    duration: 3,
                    color: [1, 2, 3],
                }),
                vec![0, 4, 5, 0, 3, 1, 1, 2, 3],
            ),
            (Value::Effect(3, [0; 3]), vec![0, 4, 3, 0, 0, 0]),
        ] {
            let mut s = inspect(&m);
            let mut change = edits(&s)[1];
            change.next = next;
            let (l, _) = s.0.as_mut().unwrap();
            assert!(
                change
                    .control
                    .write_at(l, 1, change.previous, next)
                    .is_err()
            );
            s.apply(change).unwrap();
            assert_eq!(m.borrow().writes.last(), Some(&wire));
            assert_eq!(m.borrow().levels, [85, 73]);
            assert_eq!(m.borrow().effects[0], [0, 1, 3, 0, 0, 0]);
        }
        assert_eq!(m.borrow().writes.len(), 5);
    }

    #[test]
    fn partial_or_ambiguous_reports_leave_only_the_existing_brightness_controls() {
        let invalid: &[fn(&mut Mouse)] = &[
            |m| m.paired = true,
            |m| m.regions.truncate(5),
            |m| m.regions[0] = 1,
            |m| m.regions[2] = 1,
            |m| m.regions[4] = 3,
            |m| m.regions.extend([5, 0, 3, 1, 1]),
            |m| m.masks[1] = vec![4, 8],
            |m| m.masks[0][0] = 4,
            |m| m.effects[0][0] = 1,
            |m| m.effects[1][1] = 1,
            |m| m.effects[0][2] = 8,
            |m| m.effects[1].truncate(6),
            |m| m.effects[1].push(55),
        ];
        for corrupt in invalid {
            let m = mouse();
            corrupt(&mut m.borrow_mut());
            let s = inspect(&m);
            assert!(edits(&s).is_empty());
            let rows = &s.0.unwrap().1;
            assert!(rows.contains(&(brightness(4), Value::Brightness(73))));
            assert!(rows.contains(&(brightness(1), Value::Brightness(85))));
            assert!(m.borrow().writes.is_empty());
        }
    }

    #[test]
    fn changed_peer_level_or_capability_cancels_before_sending() {
        let stale: &[fn(&mut Mouse)] = &[
            |m| m.paired = true,
            |m| m.regions[0] = 5,
            |m| m.levels[0] += 1,
            |m| m.levels[1] += 1,
            |m| m.masks[1] = vec![4, 1, 2, 3],
            |m| m.effects[1][7] = 99,
            |m| m.effects[0] = vec![0, 1, 1, 0, 0, 1, 4, 8, 12],
        ];
        for corrupt in stale {
            let m = mouse();
            let mut s = inspect(&m);
            let change = edits(&s)[0];
            corrupt(&mut m.borrow_mut());
            assert!(s.apply(change).is_err());
            assert!(m.borrow().writes.is_empty());
        }
        let m = mouse();
        let mut s = inspect(&m);
        let mut change = edits(&s)[0];
        change.next = Value::Preset(Preset::Wave {
            direction: 1,
            rate: 33,
        });
        assert!(s.apply(change).is_err());
        assert!(m.borrow().writes.is_empty());
    }

    #[test]
    fn readback_resolves_lost_ack_and_never_retries_or_overwrites_a_new_effect() {
        for (ignore, lost_ack, change_other) in [
            (true, false, false),
            (true, true, false),
            (false, true, false),
            (false, false, true),
        ] {
            let m = mouse();
            let mut s = inspect(&m);
            let change = edits(&s)[0];
            {
                let mut m = m.borrow_mut();
                m.ignore = ignore;
                m.lost_ack = lost_ack;
                m.change_other = change_other;
            }
            assert_eq!(s.apply(change).is_ok(), !ignore && !change_other);
            assert_eq!(m.borrow().writes.len(), 1);
        }
    }
}
