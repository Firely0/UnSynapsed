//! A resumed player and its backup must belong to the current arrival,
//! bank and receiver layout even when the live values happen to match.
use super::*;
use crate::{
    lighting::{Lighting, PowerEvent},
    live_effects::LiveEffects,
    studio::{Program, Request},
};
use std::{cell::Cell, rc::Rc, time::Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    None,
    NamedBank,
    RadioSlot,
    DuringRestore,
    ColorOnReturn,
    LevelOnReturn,
}

fn after_wake(studio: bool, change: Change, render: bool) -> Result<(bool, usize)> {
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
    let result = if render {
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
        let (ok, writes) = after_wake(studio, Change::None, false)?;
        assert!(ok && writes > 0);
        for change in [Change::NamedBank, Change::RadioSlot, Change::DuringRestore] {
            assert_eq!(
                after_wake(studio, change, false)?,
                (false, 0),
                "studio={studio} change={change:?}"
            );
            if change != Change::DuringRestore {
                assert_eq!(after_wake(studio, change, true)?, (false, 0));
            }
        }
        for change in [Change::ColorOnReturn, Change::LevelOnReturn] {
            // Only the effect SET was authorized. The later change belongs
            // to another controller, including its raw level.
            assert_eq!(after_wake(studio, change, false)?, (false, 1));
        }
    }
    Ok(())
}
