//! A resumed player and its backup must belong to the current arrival,
//! bank and receiver layout even when the live values happen to match.
use super::*;
use crate::{
    lighting::{Lighting, PowerEvent},
    live_effects::LiveEffects,
    studio::{Program, Request},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

// The simulator applies the requested value even when returning a refusal,
// reproducing a matching edit by a second controller. Only a timeout allows
// that readback to serve as evidence for our own recovery.
type Writes = Rc<RefCell<Vec<(u8, u8, u8)>>>;
fn matching_light(op: u8, zone: u8, status: u8) -> (Link, Writes) {
    let writes = Writes::default();
    let seen = writes.clone();
    let mut first = true;
    let link = intercept(move |dev, d| {
        dev.send(d)?;
        match (d[6], d[7]) {
            (0, 0xbb) => dev.reply = response(d, &[0]),
            (7, 0x84) => dev.reply = response(d, &[0, 0]),
            (15, 2 | 4) => {
                assert_eq!(d[8], 0);
                seen.borrow_mut().push((d[7], d[9], d[10]));
                if (d[7], d[9]) == (op, zone) && std::mem::take(&mut first) {
                    dev.reply[0] = status;
                }
            }
            _ => assert!(d[7] >= 128),
        }
        Ok(())
    });
    (link, writes)
}

#[test]
fn refused_classic_game_color_leaves_a_matching_external_edit_alone() -> Result<()> {
    use crate::{
        catalog::{
            scenes::Bank,
            units::{Scope, Unit},
        },
        chroma::{Kind, fixture},
    };
    let pid = 0x0208;
    let paint = fixture(
        Kind::Keypad,
        serde_json::json!({"effect":"CHROMA_STATIC","param":0x332211}),
    );
    for status in [3, 4, 5] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let seen = writes.clone();
        let mut rgb = [1, 2, 3];
        let mut link = intercept(move |dev, d| {
            assert_eq!(d[6], 3);
            assert_eq!(d[8..10], [0, 5]);
            dev.reply = match d[7] {
                0x80 => response(d, &[0, 5, 1]),
                0x82 => response(d, &[0, 5, 0]),
                0x83 => response(d, &[0, 5, 96]),
                0x81 => response(d, &[0, 5, rgb[0], rgb[1], rgb[2]]),
                1 => {
                    rgb.copy_from_slice(&d[10..13]);
                    seen.borrow_mut().push(rgb);
                    let mut reply = response(d, &[]);
                    if seen.borrow().len() == 1 {
                        reply[0] = status;
                    }
                    reply
                }
                _ => panic!("Unexpected classic lighting transfer"),
            };
            Ok(())
        });
        link.pid = pid;
        let mut bank = Bank::default();
        Scope::Device(Unit::new(pid, b"keypad", 1)).run(|| {
            with_control_links(vec![link], || {
                bank.game(pid, &paint, true, &Default::default())
            })?;
            assert!(bank.tick().is_err());
            bank.end_games(&Default::default())
        })?;
        let mut expected = vec![[17, 34, 51]];
        if status == 4 {
            expected.push([1, 2, 3]);
        }
        assert_eq!(*writes.borrow(), expected);
    }
    Ok(())
}

#[test]
fn a_refused_mouse_blackout_leaves_that_zone_alone_and_returns_its_peer() -> Result<()> {
    for status in [3, 4, 5] {
        let (mut link, writes) = matching_light(4, 4, status);
        let mut lighting = Lighting::default();
        let profile = Profile {
            target: Target::Mouse,
            options: LightOptions {
                sleep_off: true,
                ..Default::default()
            },
            lights: [(1, Light::default()), (4, Light::default())].into(),
            ..Default::default()
        };
        lighting.enable(&mut link, &profile)?;
        let result = lighting.power_event(&mut link, PowerEvent::Sleep, |_, _| Ok(()));
        assert_eq!(result.is_ok(), status == 4);
        lighting.power_event(&mut link, PowerEvent::Wake, |_, _| Ok(()))?;
        let mut expected = vec![(4, 1, 0), (4, 4, 0), (4, 1, 100)];
        if status == 4 {
            expected.push((4, 4, 100));
        }
        assert_eq!(*writes.borrow(), expected);
    }
    Ok(())
}

#[test]
fn a_refused_dock_dial_cannot_undo_an_external_level() -> Result<()> {
    for status in [3, 4, 5] {
        let (mut link, writes) = matching_light(4, DOCK_ZONE, status);
        let mut turns = crate::brightness::Turns::default();
        turns.push(crate::catalog::backlight::Action::Toggle);
        let scope = crate::brightness::Scope {
            pid: DOCK,
            slot: Some(1),
            turns: &turns,
            origin: Default::default(),
        };
        let result =
            Lighting::default().brightness(&mut link, Target::Dock, scope, &mut Default::default());
        assert_eq!(result.is_ok(), status == 4);
        assert_eq!(*writes.borrow(), [(4, DOCK_ZONE, 0)]);

        // The same dial also drives the logo, wheel and grid in order.
        // A refusal on the wheel must undo only the confirmed logo.
        let (mut link, writes) = matching_light(4, 1, status);
        let started = writes.clone();
        let result = crate::link::with_shortcut_write(
            DOCK,
            move || {
                assert!(started.borrow().is_empty(), "interrupted an active dial");
                Ok(())
            },
            || {
                Lighting::default().brightness(
                    &mut link,
                    Target::Mouse,
                    scope,
                    &mut Default::default(),
                )
            },
        );
        assert_eq!(result.is_ok(), status == 4);
        let last = if status == 4 { (4, 5, 0) } else { (4, 4, 100) };
        assert_eq!(*writes.borrow(), [(4, 4, 0), (4, 1, 0), last]);
    }
    Ok(())
}

#[test]
fn interrupted_local_playback_only_restores_a_possibly_accepted_set() -> Result<()> {
    for op in [2, 4] {
        for status in [3, 4, 5] {
            let (mut link, writes) = matching_light(op, 4, status);
            let light = Light {
                effect: 1,
                rgb: [11, 22, 33],
                level: 60,
                ..Default::default()
            };
            let profile = Profile {
                target: Target::Mouse,
                lights: [(4, light)].into(),
                ..Default::default()
            };
            let mut live = LiveEffects::default();
            let result = live.start_with_local_zones(&mut link, &profile, None, 1 << 4);
            assert!(result.unwrap_err().is::<crate::link::DeviceStatus>());
            assert!(!live.has_sessions());
            let mut expected = vec![(2, 4, 1)];
            if op == 4 {
                expected.push((4, 4, 153));
            }
            if status == 4 {
                expected.push((2, 4, 0));
                if op == 4 {
                    expected.push((4, 4, 100));
                }
            }
            assert_eq!(*writes.borrow(), expected, "op={op}, status={status}");
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    None,
    NamedBank,
    RadioSlot,
    DuringRestore,
    ColorOnReturn,
    LevelOnReturn,
}

#[derive(PartialEq)]
enum Next {
    Stop,
    Frame,
    Brightness,
}

fn after_wake(studio: bool, change: Change, next: Next) -> Result<(bool, usize)> {
    let wake = Rc::new(Cell::new(false));
    let resumed = wake.clone();
    let restoring = Rc::new(Cell::new(false));
    let stopping = restoring.clone();
    let writes = Rc::new(Cell::new(0));
    let seen = writes.clone();
    let mut changed = false;
    let mut initial = true;
    let mut previous = None;
    let mut link = intercept(move |dev, d| {
        if initial {
            for &(id, _) in route(DOCK).model.zones {
                let color = Light {
                    effect: 1,
                    rgb: [4, 5, 6],
                    ..Light::for_zone(id)
                };
                dev.values.insert(
                    (MOUSE, 15, 2, vec![0, id]),
                    crate::device::effect_data(0, id, color),
                );
            }
            initial = false;
        }
        if resumed.get() && matches!(change, Change::NamedBank | Change::RadioSlot) {
            changed = true;
            // The new profile happens to share the same brightness and color.
            if let Some(level) = previous.take() {
                dev.values
                    .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, level]);
            }
        }
        dev.slots = Some(if changed && change == Change::RadioSlot {
            [2, 0, 255, 255, 1, 0, DONGLE as u8]
        } else {
            [2, 1, 0, DONGLE as u8, 0, 255, 255]
        });
        if d[6..8] == [15, 4] && d[9] == 4 && d[10] == 0 {
            previous = Some(dev.values[&(MOUSE, 15, 4, vec![0, 4])][2]);
        }
        if d[7] < 128 {
            assert!(matches!((d[6], d[7]), (15, 2 | 4)));
            assert_eq!((d[1], d[8]), (MOUSE, 0));
            if stopping.get() && d[9] == 4 {
                seen.set(seen.get() + 1);
            }
        }
        dev.send(d)?;
        match (d[6], d[7]) {
            (0, 0xbb) => dev.reply = response(d, &[0]),
            (7, 0x84) => dev.reply = response(d, &[0, 0]),
            (5, 0x84) => dev.reply = response(d, &[2]),
            (5, 0x88) => {
                let slot = Slot {
                    id: 2,
                    label: "Work".into(),
                    identity: Some(
                        [if changed && change != Change::RadioSlot {
                            6
                        } else {
                            3
                        }; 16],
                    ),
                };
                dev.reply = response(d, &header_page(d, &slot));
            }
            (15, 0x82) if stopping.get() && change == Change::DuringRestore => changed = true,
            (15, 2) if stopping.get() && d[9] == 4 => match change {
                Change::ColorOnReturn => {
                    let other = Light {
                        effect: 1,
                        rgb: [5, 9, 23],
                        ..Light::for_zone(4)
                    };
                    dev.values.insert(
                        (MOUSE, 15, 2, vec![0, 4]),
                        crate::device::effect_data(0, 4, other),
                    );
                }
                Change::LevelOnReturn => {
                    dev.values
                        .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, 86]);
                }
                _ => {}
            },
            _ => {}
        }
        Ok(())
    });
    let mut live = LiveEffects::default();
    let mut lighting = Lighting::default();
    let light = Light {
        effect: 1,
        rgb: [38, 42, 205],
        level: 57,
        ..Light::default()
    };
    let profile = Profile {
        target: Target::Mouse,
        options: LightOptions {
            sleep_off: true,
            ..Default::default()
        },
        lights: [(4, light)].into(),
        ..Default::default()
    };
    if studio {
        // A stale preview must retire the paused local player beneath it.
        let mut local = profile.clone();
        local.lights.insert(
            4,
            Light {
                level: 39,
                rgb: [70, 80, 90],
                ..light
            },
        );
        live.start_with_local_zones(&mut link, &local, None, 1 << 4)?;
        live.preview(
            &mut link,
            Request {
                pid: DOCK,
                slot: 2,
                token: 13,
                start: Instant::now(),
                replacing: BTreeMap::new(),
                targets: [(Target::Mouse, Program::Preset(light))].into(),
            },
            None,
        )?;
    } else {
        live.start_with_local_zones(&mut link, &profile, None, 1 << 4)?;
    }
    assert!(live.has_sessions());
    assert_eq!(link.read_light_raw(4, 0)?.0.rgb, light.rgb);
    lighting.enable(&mut link, &profile)?;
    lighting.power_event(&mut link, PowerEvent::Sleep, |_, _| Ok(()))?;
    assert_eq!(link.read_light_raw(4, 0)?.1, 0);
    wake.set(true);
    let result = lighting.power_event(&mut link, PowerEvent::Wake, |_, _| Ok(()));
    assert_eq!(
        result.is_err(),
        matches!(change, Change::NamedBank | Change::RadioSlot)
    );
    restoring.set(true);
    if next == Next::Brightness {
        // A dial request can arrive ahead of the first post-wake frame.
        live.invalidate();
        let mut turns = crate::brightness::Turns::default();
        turns.push(crate::catalog::backlight::Action::Toggle);
        let mut scope = crate::brightness::Scope {
            pid: DOCK,
            slot: Some(2),
            turns: &turns,
            origin: Default::default(),
        };
        let result = live.brightness_slot(&mut link, &mut scope).and_then(|_| {
            live.brightness(
                &mut link,
                Target::Mouse,
                None,
                scope,
                &mut Default::default(),
            )
        });
        return Ok((matches!(result, Ok(Some(0))), writes.get()));
    }
    let result = if next == Next::Frame {
        live.invalidate();
        live.tick(&mut link, None, &lighting).map(|_| ())
    } else {
        live.stop(&mut link, Target::Mouse)
    };
    assert!(!live.has_sessions());
    Ok((result.is_ok(), writes.get()))
}

#[test]
fn a_post_wake_restore_checks_the_original_occupant_on_both_player_paths() -> Result<()> {
    for studio in [true, false] {
        let (ok, writes) = after_wake(studio, Change::None, Next::Stop)?;
        assert!(ok && writes > 0);
        for change in [Change::NamedBank, Change::RadioSlot, Change::DuringRestore] {
            assert_eq!(
                after_wake(studio, change, Next::Stop)?,
                (false, 0),
                "studio={studio} change={change:?}"
            );
            if change != Change::DuringRestore {
                assert_eq!(after_wake(studio, change, Next::Frame)?, (false, 0));
            }
        }
        for change in [Change::ColorOnReturn, Change::LevelOnReturn] {
            // Only the effect SET was authorized. The later change belongs
            // to another controller, including its raw level.
            assert_eq!(after_wake(studio, change, Next::Stop)?, (false, 1));
        }
    }
    Ok(())
}

#[test]
fn brightness_before_the_next_frame_still_requires_the_same_receiver_and_bank() -> Result<()> {
    for studio in [true, false] {
        assert_eq!(
            after_wake(studio, Change::None, Next::Brightness)?,
            (true, 1)
        );
    }
    let mut changes = vec![];
    for studio in [true, false] {
        for change in [Change::NamedBank, Change::RadioSlot, Change::DuringRestore] {
            let observed = after_wake(studio, change, Next::Brightness)?;
            if observed != (false, 0) {
                changes.push((studio, change, observed));
            }
        }
    }
    assert!(changes.is_empty(), "{changes:?}");
    Ok(())
}

// The dock's independent lighting rules do not own a mouse profile.
// The dial gesture, however, was accepted for a specific mouse and bank.
fn dial_on_dock(studio: bool, swap: Option<bool>) -> Result<(bool, usize)> {
    let armed = Rc::new(Cell::new(false));
    let active = armed.clone();
    let writes = Rc::new(Cell::new(0));
    let output = writes.clone();
    let mut replaced = false;
    let mut link = game_dock(move |d| {
        if active.get() {
            if d[7] < 128 {
                assert_eq!((d[1], d[6], d[7], d[8], d[9]), (BASE, 15, 4, 0, DOCK_ZONE));
                output.set(output.get() + 1);
            }
            if d[6] == 15
                && d[9] == DOCK_ZONE
                && matches!((swap, d[7]), (Some(false), 0x84) | (Some(true), 4))
            {
                replaced = true;
            }
        }
        (
            [2, 1, 0, DONGLE as u8, 0, 255, 255],
            Slot {
                id: 2,
                label: "Work".into(),
                identity: Some([if replaced { 9 } else { 7 }; 16]),
            },
        )
    })?;
    let mut live = LiveEffects::default();
    let light = Light {
        effect: 1,
        level: 61,
        rgb: [11, 22, 33],
        ..Default::default()
    };
    if studio {
        live.preview(
            &mut link,
            Request {
                pid: DOCK,
                slot: 2,
                token: 15,
                start: Instant::now(),
                replacing: BTreeMap::new(),
                targets: [(Target::Dock, Program::Preset(light))].into(),
            },
            None,
        )?;
    } else {
        let local = Profile {
            target: Target::Dock,
            lights: [(DOCK_ZONE, light)].into(),
            ..Default::default()
        };
        live.start_with_local_zones(&mut link, &local, None, 1 << DOCK_ZONE)?;
    }
    let mut turns = crate::brightness::Turns::default();
    turns.push(crate::catalog::backlight::Action::Toggle);
    let mut scope = crate::brightness::Scope {
        pid: DOCK,
        slot: Some(2),
        turns: &turns,
        origin: Default::default(),
    };
    let rules = Lighting::default();
    live.tick(&mut link, None, &rules)?;
    live.brightness_slot(&mut link, &mut scope)?;
    armed.set(true);
    let result = live.brightness(
        &mut link,
        Target::Dock,
        None,
        scope,
        &mut Default::default(),
    );
    // A cached frame must not carry the old dial level to the next bank.
    assert_eq!(live.tick(&mut link, None, &rules).is_err(), swap.is_some());
    assert_eq!(live.has_sessions(), swap.is_none());
    Ok((matches!(result, Ok(Some(0))), writes.get()))
}

#[test]
fn brightness_burst_pins_the_dock_player_when_it_takes_a_level_from_the_mouse_profile() -> Result<()>
{
    let mut wrong = vec![];
    for studio in [true, false] {
        assert_eq!(dial_on_dock(studio, None)?, (true, 1));
        for after_set in [false, true] {
            let result = dial_on_dock(studio, Some(after_set))?;
            if result != (false, usize::from(after_set)) {
                wrong.push((studio, after_set, result));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
    Ok(())
}
