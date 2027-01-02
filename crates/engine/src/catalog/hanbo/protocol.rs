use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Sim {
    level: [u8; 2],
    handoff: Option<(usize, Arc<AtomicBool>)>,
    fail: bool,
    modes: [u8; 2],
    delayed: Option<[u8; 2]>,
    points: [[u8; 9]; 2],
    writes: Vec<Vec<u8>>,
}
impl Wire for Sim {
    fn exchange(&mut self, cmd: u8, args: &[u8]) -> Result<[u8; 64]> {
        let mut out = [0; 64];
        out[0] = cmd + 1;
        out[1] = 2;
        if !args.is_empty() && cmd != 0xc6 {
            let mut packet = vec![cmd];
            packet.extend_from_slice(args);
            self.writes.push(packet);
        }
        match (cmd, args) {
            (0x72, []) => {
                out[2..4].copy_from_slice(&self.level);
                if let Some((after, flag)) = &self.handoff
                    && self.writes.len() == *after
                {
                    flag.store(true, Ordering::Release);
                }
            }
            (0x70, [i, n]) => {
                if !(self.fail && *i == 1) {
                    self.level[usize::from(*i)] = *n;
                }
                out[2..4].copy_from_slice(&self.level)
            }
            (0x12, []) => out[2..11].copy_from_slice(&[1, self.modes[0], 2, 38, 3, 7, 44, 50, 50]),
            (0x20, []) => out[2..10].copy_from_slice(&[1, 1, self.modes[1], 2, 6, 0, 50, 50]),
            (0x14 | 0x22, [n, _]) => {
                self.modes[usize::from(cmd == 0x22)] = *n;
                out[2] = 1;
            }
            (0x16, []) => out[2..11].copy_from_slice(&self.points[0]),
            (0xc0, [_, 0, _, 0]) => out[2] = 1,
            (0xc6, [0, 0]) => out[3..12].copy_from_slice(&self.points[1]),
            (0x18, [1, 0, ..]) | (0xc8, [0, 0, ..]) => {
                let i = usize::from(cmd == 0xc8);
                self.points[i].copy_from_slice(&args[2..]);
                self.modes[i] = 0;
                out[2] = 1;
            }
            _ => panic!("unexpected operation {cmd} {args:?}"),
        }
        if matches!(cmd, 0x12 | 0x20)
            && let Some(modes) = self.delayed.take()
        {
            out[if cmd == 0x12 { 3 } else { 4 }] = modes[usize::from(cmd == 0x20)];
        }
        Ok(out)
    }
}
fn new() -> Controller<Sim> {
    Controller::new(Sim {
        fail: false,
        level: [25, 75],
        handoff: None,
        writes: vec![],
        modes: [2; 2],
        delayed: None,
        points: [[0; 9]; 2],
    })
}
#[test]
fn brightness_restores_a_prior_change_without_altering_the_other_channel() {
    let mut s = new();
    let _ = s.readings();
    s.device.fail = true;
    assert!(
        s.apply(Change {
            pid: PID,
            control: Control::CoolingLights,
            previous: Value::CoolingLights(25, 75),
            next: Value::CoolingLights(50, 50)
        })
        .is_err()
    );
    assert_eq!(s.device.level, [25, 75]);
    assert_eq!(
        s.device.writes,
        [vec![0x70, 0, 50], vec![0x70, 1, 50], vec![0x70, 0, 25]]
    );
}
#[test]
fn setpoints_and_temperature_slots_require_their_own_response() {
    let mut s = new();
    let info = s.readings();
    assert!(info.iter().all(|(_, r)| r.is_ok()));
    assert_eq!(info[0].1, Ok(Value::Pump(383, 1836)));
    assert_eq!(info[2].1, Ok(Value::FanSpeed(1536)));
    for part in [Part::Pump, Part::Fan] {
        for m in Mode::ALL {
            let n = Setting::new(part, m);
            let old = s.preset(part).unwrap();
            s.device.delayed = Some(s.device.modes);
            s.send_preset(part, old, n).unwrap();
            assert_eq!(s.preset(part).unwrap(), n);
        }
    }
    assert_eq!(s.device.writes[0], [20, 1, 20]);
    assert_eq!(
        s.device.writes[3],
        [24, 1, 0, 20, 40, 60, 80, 100, 100, 100, 100, 100]
    );
    assert_eq!(s.device.writes[6], [34, 3, 80]);
    assert_eq!(
        s.device.writes[7],
        [200, 0, 0, 20, 30, 40, 50, 60, 80, 100, 100, 100]
    );
    s.device.points[0][8] = 30;
    assert!(s.preset(Part::Pump).is_err());
    let mut bad = Setting::new(Part::Fan, Mode::Advanced);
    bad.curve[4] = 12;
    let old = s.preset(Part::Fan).unwrap();
    assert!(s.send_preset(Part::Fan, old, bad).is_err());
    assert_eq!(s.device.writes.len(), 8);
}
#[test]
fn radiator_temperatures_require_the_same_curve_after_sampling() -> Result<()> {
    let mut s = new();
    let saved = s.preset(Part::Fan)?;
    let current = Setting::new(Part::Fan, Mode::Advanced);
    s.send_preset(Part::Fan, saved, current)?;
    s.device.writes.clear();
    let t = Temperatures {
        cpu: Some(645),
        gpu: Some(750),
    };
    s.temperature(current, t)?;
    s.device.points[1][0] = 25;
    assert!(s.temperature(current, t).is_err());
    assert_eq!(s.device.writes, [vec![0xc0, 64, 0, 75, 0]]);
    Ok(())
}

#[test]
fn a_stale_feed_cannot_replace_an_external_radiator_curve() -> Result<()> {
    let mut s = new();
    let saved = s.preset(Part::Fan)?;
    let current = Setting::new(Part::Fan, Mode::Advanced);
    let mut external = current;
    external.curve[0] = 25;
    s.send_preset(Part::Fan, saved, external)?;
    s.device.writes.clear();
    s.feed = Some(Tracking {
        sensor: Reader::new(Sensor::Both)?,
        updated: Instant::now(),
        saved,
        current,
    });
    s.readings();
    let err = s
        .apply(Change {
            pid: PID,
            control: Control::Cooler(Part::Fan),
            previous: Value::Cooler(external),
            next: Value::Cooler(current),
        })
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "Select a built-in fan mode before starting a local curve."
    );
    s.stop()?;
    assert_eq!(s.preset(Part::Fan)?, external);
    assert!(s.device.writes.is_empty());
    Ok(())
}

#[test]
fn a_recent_change_or_different_device_cannot_reuse_read_authority() {
    let mut s = new();
    let _ = s.readings();
    let change = |pid| Change {
        pid,
        control: Control::Cooler(Part::Fan),
        previous: Value::Cooler(Setting::new(Part::Fan, Mode::Normal)),
        next: Value::Cooler(Setting::new(Part::Fan, Mode::Quiet)),
    };
    assert!(s.apply(change(0xf3c)).is_err());
    s.device.modes[1] = 3;
    assert!(s.apply(change(PID)).is_err());
    assert!(s.device.writes.is_empty());
}

#[test]
fn idle_and_global_brightness_respect_the_two_distinct_levels() -> Result<()> {
    use crate::{
        brightness::{Memory, Scope, Turns},
        catalog::backlight::Action,
    };
    let mut levels = Levels::new(new())?;
    levels.apply(0)?;
    let mut turns = Turns::default();
    turns.push(Action::Up);
    let scope = Scope {
        pid: PID,
        slot: None,
        turns: &turns,
        origin: Default::default(),
    };
    let mut memory = Memory::default();
    assert_eq!(levels.adjust(&mut memory, scope)?, 26);
    assert_eq!(levels.session.device.level, [0, 0]);
    levels.release()?;
    assert_eq!(levels.session.device.level, [26, 76]);
    let mut toggle = Turns::default();
    toggle.push(Action::Toggle);
    let scope = Scope {
        turns: &toggle,
        ..scope
    };
    assert_eq!(levels.adjust(&mut memory, scope)?, 0);
    assert_eq!(levels.adjust(&mut memory, scope)?, 26);
    assert_eq!(levels.session.device.level, [26, 76]);
    levels.apply(0)?;
    levels.session.device.level[1] = 65;
    assert!(levels.release().is_err());
    assert_eq!(levels.session.device.level, [26, 65]);
    Ok(())
}

#[test]
fn wake_only_restores_the_cooler_channel_still_at_zero() -> Result<()> {
    let mut levels = Levels::new(new())?;
    for _ in 0..2 {
        levels.apply(0)?;
        levels.session.device.level[0] = 25;
        levels.session.device.writes.clear();
        levels.apply(100)?;
        assert_eq!(levels.session.device.level, [25, 75]);
        assert_eq!(levels.session.device.writes, [vec![0x70, 1, 75]]);
    }
    Ok(())
}

#[test]
fn a_dial_interrupted_during_a_cooler_read_cannot_change_either_level() -> Result<()> {
    use crate::{
        brightness::{Memory, Scope, Turns},
        catalog::backlight::Action,
        link::with_shortcut_write,
    };
    for dimmed in [false, true] {
        let mut levels = Levels::new(new())?;
        if dimmed {
            levels.apply(0)?;
        }
        let mut turns = Turns::default();
        turns.push(Action::Up);
        let scope = Scope {
            pid: PID,
            slot: None,
            turns: &turns,
            origin: Default::default(),
        };
        let mut memory = Memory::default();
        let sim = &mut levels.session.device;
        let before = sim.writes.len();
        let resumed = Arc::<AtomicBool>::default();
        sim.handoff = Some((before, resumed.clone()));
        let current = resumed.clone();
        let result = with_shortcut_write(
            PID,
            move || {
                ensure!(!current.load(Ordering::Acquire), "resumed");
                Ok(())
            },
            || levels.adjust(&mut memory, scope),
        );
        assert!(resumed.load(Ordering::Acquire));
        assert_eq!(levels.session.device.writes.len(), before);
        assert_eq!(result.unwrap_err().to_string(), "resumed");
        levels.release()?;
        assert_eq!(levels.session.device.level, [25, 75]);
        assert_eq!(levels.adjust(&mut memory, scope)?, 26);
        assert_eq!(levels.session.device.level, [26, 76]);
    }
    Ok(())
}

#[test]
fn lighting_handoff_cancels_the_next_cooler_channel_or_rollback() -> Result<()> {
    for done in [0, 1, 2] {
        let blocked = Arc::<AtomicBool>::default();
        let mut controller = new();
        controller.readings();
        controller.device.handoff = Some((done, blocked.clone()));
        controller.device.fail = true;
        let change = Change {
            pid: PID,
            control: Control::CoolingLights,
            previous: Value::CoolingLights(25, 75),
            next: Value::CoolingLights(50, 50),
        };
        crate::catalog::scenes::with_management(&blocked, || -> Result<()> {
            let result = controller.apply(change);
            assert!(blocked.load(Ordering::Acquire));
            assert_eq!(controller.device.writes.len(), done);
            assert_eq!(
                result.unwrap_err().to_string(),
                crate::catalog::scenes::MANAGEMENT_DISABLED
            );
            let old = controller.preset(Part::Fan)?;
            controller.send_preset(Part::Fan, old, Setting::new(Part::Fan, Mode::Quiet))
        })?;
        assert_eq!(controller.device.writes.len(), done + 1);
    }
    Ok(())
}
