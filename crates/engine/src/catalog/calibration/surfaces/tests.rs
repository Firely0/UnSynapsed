use super::*;
use crate::link::{Link, Transport};
use std::{cell::RefCell, rc::Rc};

fn measured() -> Sample {
    Sample::Laser {
        base: [40000; 12],
        mean: 6800,
        thresholds: [574; 10],
    }
}
fn choice(model: u16, key: &str, level: u8) -> Setting {
    let sensor = spec(model).unwrap();
    sensor
        .setting(&Mat {
            landing: None,
            key: key.into(),
            level,
            sample: sensor.laser().then(measured),
        })
        .unwrap()
}
#[test]
fn each_mat_and_level_is_specific_to_the_sensor() {
    assert_eq!(DB.art.len(), 26);
    let mut n = 0;
    for (&model, s) in &DB.models {
        assert!(PRODUCTS[&model].controls.contains(&control(model)));
        for key in &s.mats {
            n += 1;
            assert!(art(key).is_some());
            assert_ne!(name(key), key);
            for step in 1..=10 {
                assert!(s.valid(choice(model, key, step)), "{model} {key} {step}");
            }
        }
    }
    assert_eq!(n, 867);
    assert!(
        spec(92)
            .unwrap()
            .setting(&Mat {
                landing: None,
                key: "invictaspeed".into(),
                level: 0,
                sample: None
            })
            .is_err()
    );
    assert_eq!(
        choice(92, "invictaspeed", 3),
        Setting::Optical([10, 16, 131, 0, 0, 0, 0, 56])
    );
    assert_eq!(
        choice(98, "invictaspeed", 3),
        Setting::Optical([0, 0, 0, 0, 0, 0, 0, 38])
    );
    assert!(
        spec(163)
            .unwrap()
            .valid(Setting::Optical([3, 0, 0, 0, 0, 0, 0, 0]))
    );
}

#[test]
fn manual_lift_is_exclusive_to_the_height_engine_and_preserves_mat_profiles() -> Result<()> {
    let mut bank: Bank =
        serde_json::from_str(r#"{"mats":[{"key":"gigantus","level":9}],"selected":null}"#)?;
    let cobra = spec(0xa3).unwrap();
    assert_eq!(bank.setting(cobra)?, Setting::Automatic);
    for level in [0, 1, 3, 10, 11, u8::MAX] {
        bank.manual = Some(level);
        for &model in DB.models.keys() {
            assert_eq!(
                bank.validate(model).is_ok(),
                model == 0xa3 && (1..=10).contains(&level),
                "model {model} level {level}"
            );
        }
    }
    bank.manual = Some(2);
    // The Basilisk shares the height engine, but lacks the original Gigantus.
    assert!(bank.validate(0xb9).is_err());
    let mut basilisk = bank.clone();
    basilisk.mats[0].key = "gigantusv2".into();
    assert_eq!(
        basilisk.validate(0xb9)?.profile_value(0xb9),
        Some(Value::SurfaceTracking(Some(2)))
    );
    basilisk.select(Some(0));
    assert_eq!(
        basilisk.validate(0xb9)?.profile_value(0xb9),
        Some(Value::SurfaceTracking(Some(9)))
    );
    let mut restored: Bank = serde_json::from_slice(&serde_json::to_vec(&bank)?)?;
    assert_eq!(cobra.lift_level(restored.setting(cobra)?), Some(2));
    restored.selected = Some(0);
    assert!(restored.validate(0xa3).is_err());
    restored.select(Some(0));
    assert_eq!(cobra.lift_level(restored.setting(cobra)?), Some(9));
    restored.select(None);
    assert_eq!(restored.setting(cobra)?, Setting::Automatic);
    assert_eq!(restored.mats, bank.mats);
    Ok(())
}

#[test]
fn lift_off_search_follows_supported_connections() {
    use crate::catalog::Control;
    for p in PRODUCTS.values() {
        if p.controls.iter().any(|c| {
            matches!(
                c,
                Control::Surface | Control::SurfaceTracking | Control::Tracking
            )
        }) {
            for term in ["lod", "lift-off", "lift off distance", "liftoff"] {
                assert!(p.matches_setting(term), "{:04X}: {term}", p.pid);
            }
            assert!(p.tabs().contains(&"Calibration"));
        }
    }
    for id in [0xe7, 0xe8] {
        assert!(PRODUCTS[&id].matches_setting("lod"));
    }
    for id in [0xb1, 0xba, 0xd3, 0xd4, 0xd5, 0xdc, 0xe9, 0xf1] {
        assert!(!PRODUCTS[&id].matches_setting("lod"));
    }
}

#[test]
fn cobra_and_viper_mini_use_distinct_lift_off_reports_and_restore_default() -> Result<()> {
    let cobra = spec(0xa3).unwrap();
    let mini = spec(0x8a).unwrap();
    let (mut a, a_log) = sensor(0xa3, [1, 4], None);
    let (mut b, b_log) = sensor(0x8a, [0, 4], None);
    // Goliathus Speed preset, indexed from level 1 on the original Viper Mini.
    for (level, threshold) in (1..=10).zip([28, 25, 22, 18, 17, 15, 14, 13, 12, 10]) {
        let direct = Bank {
            manual: Some(level),
            ..Bank::default()
        }
        .setting(cobra)?;
        let preset = choice(0x8a, "goliathusspeed", level);
        assert_eq!(direct, choice(0xa3, "gigantus", level));
        assert!(!direct.accepts(0x8a) && !preset.accepts(0xa3));
        assert_eq!(mini.lift_level(preset), None);
        for (link, log, next, expected) in [
            (&mut a, &a_log, direct, [level, 0, 0, 0, 0, 0, 0, 0]),
            (&mut b, &b_log, preset, [0, 0, 0, 0, 0, 0, 0, threshold]),
        ] {
            let was = read(link)?;
            change(link, was, next)?;
            assert_eq!(read(link)?, next);
            let mut writes = log.borrow_mut();
            if level == 1 {
                assert_eq!(writes.remove(0), (3, vec![1]));
            }
            assert_eq!(writes.as_slice(), &[(5, expected.to_vec())]);
            writes.clear();
        }
    }
    for (link, log) in [(&mut a, &a_log), (&mut b, &b_log)] {
        let previous = read(link)?;
        assert!(change(link, Setting::Automatic, previous).is_err());
        assert!(log.borrow().is_empty());
        change(link, previous, Setting::Automatic)?;
        assert_eq!(read(link)?, Setting::Automatic);
        assert_eq!(log.borrow().as_slice(), &[(3, vec![0])]);
    }
    Ok(())
}

#[test]
fn unrecognized_inactive_lift_off_data_is_never_overwritten() {
    for (pid, target, data) in [
        (0xa3, [1, 4], [11, 0, 0, 0, 0, 0, 0, 0]),
        (0xa3, [1, 4], [3, 0, 0, 0, 0, 0, 0, 25]),
        (0x8a, [0, 4], [0, 0, 0, 0, 0, 0, 0, 255]),
        (0x8a, [0, 4], [2, 0, 0, 0, 0, 0, 0, 0]),
    ] {
        let (mut link, writes) = mock_sensor(pid, target, None, Some(data.to_vec()), false);
        let next = choice(pid, "gigantus", 5);
        assert!(change(&mut link, Setting::Automatic, next).is_err());
        assert!(writes.borrow().is_empty());
    }
}

type Log = Rc<RefCell<Vec<(u8, Vec<u8>)>>>;
struct Sim {
    target: [u8; 2],
    active: bool,
    delay_active: bool,
    pending_active: Option<bool>,
    measuring: bool,
    values: BTreeMap<u8, Vec<u8>>,
    ack: [u8; 90],
    fail: Option<u8>,
    writes: Log,
}
pub(super) fn sensor(pid: u16, target: [u8; 2], fail: Option<u8>) -> (Link, Log) {
    mock_sensor(pid, target, fail, None, false)
}
pub(super) fn intercept(mut link: Link, edit: impl FnMut(&mut [u8; 90]) + 'static) -> Link {
    struct Intercept<F>(Box<dyn Transport>, F);
    impl<F: FnMut(&mut [u8; 90])> Transport for Intercept<F> {
        fn send(&mut self, frame: &[u8; 90]) -> Result<()> {
            self.0.send(frame)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut frame = self.0.recv()?;
            (self.1)(&mut frame);
            frame[88] = frame[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(frame)
        }
    }
    link.io = Box::new(Intercept(link.io, edit));
    link
}
pub(super) fn measuring_sensor(config: Vec<u8>) -> (Link, Log) {
    mock_sensor(0x78, [0, 4], None, Some(config), false)
}
fn mock_sensor(
    pid: u16,
    target: [u8; 2],
    fail: Option<u8>,
    config: Option<Vec<u8>>,
    delay_active: bool,
) -> (Link, Log) {
    let writes = Log::default();
    let s = Sim {
        target,
        active: false,
        delay_active,
        pending_active: None,
        measuring: config.is_some(),
        ack: [0; 90],
        fail,
        writes: writes.clone(),
        values: BTreeMap::from([
            (5, config.unwrap_or_else(|| vec![0; 8])),
            (6, vec![134, 0, 21, 36, 72]),
            (11, vec![1, 1]),
            (12, vec![0; 16]),
            (13, vec![0; 16]),
            (8, 40000u32.to_be_bytes().repeat(12)),
            (2, vec![0; 6]),
        ]),
    };
    (
        Link {
            pid,
            io: Box::new(s),
        },
        writes,
    )
}
impl Transport for Sim {
    fn send(&mut self, b: &[u8; 90]) -> anyhow::Result<()> {
        assert_eq!(b[6], 11);
        let op = b[7];
        self.ack = *b;
        self.ack[0] = 2;
        if op == 0x80 {
            self.ack[8..10].copy_from_slice(&[1, self.target[1]]);
        } else {
            assert_eq!(b[8..10], self.target);
            let bytes = 10..8 + usize::from(b[5]);
            if op < 128 {
                let v = b[bytes].to_vec();
                self.writes.borrow_mut().push((op, v.clone()));
                if op == 3 {
                    if self.delay_active {
                        self.pending_active = Some(v == [1]);
                    } else {
                        self.active = v == [1];
                    }
                } else {
                    if op == 9 && v == [0, 1] && self.values[&11] == [5, 0] {
                        self.values.insert(5, vec![47, 3, 0, 0, 0, 0, 0, 0]);
                    }
                    self.values.insert(op, v);
                }
                if self.fail == Some(op) {
                    self.fail = None;
                    anyhow::bail!("Lost acknowledgement");
                }
            } else if op == 131 {
                self.ack[10] = u8::from(self.active && !self.measuring);
                if let Some(next) = self.pending_active.take() {
                    self.active = next;
                }
            } else {
                if self.fail == Some(op) {
                    anyhow::bail!("Missing calibration report");
                }
                let value = &self.values[&(op & 127)];
                if self.measuring && op == 0x85 {
                    assert_eq!(b[5], 10);
                    self.ack[5] = (2 + value.len()) as u8;
                }
                let end = 8 + usize::from(self.ack[5]);
                self.ack[10..end].copy_from_slice(value);
            }
        }
        self.ack[88] = self.ack[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> anyhow::Result<[u8; 90]> {
        Ok(self.ack)
    }
}
#[test]
fn tracking_presets_and_manual_samples_round_trip_by_route() -> Result<()> {
    use crate::catalog::calibration::{change, read};
    let mut counts = [0; 3];
    for p in PRODUCTS.values() {
        let Some(s) = spec(p.model).filter(|s| s.focus()) else {
            continue;
        };
        if !p.controls.contains(&Control::Tracking) {
            continue;
        }
        assert!(!p.controls.contains(&Control::Surface));
        let (mut link, log) = sensor(p.pid, [0, 4], None);
        let old = read(&mut link)?;
        let mut before = old;
        counts[0] += 1;
        counts[1] += usize::from(s.separate_landing());
        counts[2] += usize::from(s.custom);
        for (level, landing, sample) in [
            (1, None, None),
            (8, Some(3), None),
            (4, None, Some([47, 3])),
            (7, Some(4), Some([47, 3])),
        ] {
            let v = Distances::Surface(focus::Profile::new(level, landing, sample)?);
            let valid =
                (sample.is_none() || s.custom) && (landing.is_none() || s.separate_landing());
            assert_eq!(v.accepts(p.pid), valid);
            log.borrow_mut().clear();
            if !valid {
                assert!(change(&mut link, before, v).is_err());
                assert!(log.borrow().is_empty());
                continue;
            }
            change(&mut link, before, v)?;
            assert_eq!(read(&mut link)?, v);
            for (op, b) in log.borrow().iter().filter(|v| matches!(v.0, 12 | 13)) {
                assert_eq!(b.len(), 16);
                let used = if *op == 12 { 8 } else { 5 };
                assert!(b[used..].iter().all(|&n| n == 0));
            }
            before = v;
        }
        change(&mut link, before, old)?;
        assert_eq!(read(&mut link)?, old);
    }
    assert_eq!(counts, [15, 14, 13]);
    Ok(())
}

#[test]
fn focus_rejection_leaves_matching_external_activation_and_curve_in_place() -> Result<()> {
    use crate::catalog::calibration::{change, read};
    let new = Distances::Surface(focus::Profile::new(5, None, None)?);
    for refused in [3, 11, 5] {
        let (mut link, writes) = sensor(0x7a, [0, 4], None);
        let old = read(&mut link)?;
        let mut link = intercept(link, move |frame| {
            if frame[7] == refused {
                frame[0] = 3;
            }
        });
        let err = change(&mut link, old, new).unwrap_err();
        assert_eq!(
            err.downcast_ref::<crate::link::DeviceStatus>()
                .and_then(|s| s.code_for(link.pid)),
            Some(3),
            "{err:#}"
        );
        assert_eq!(writes.borrow().iter().filter(|w| w.0 == refused).count(), 1);
    }
    Ok(())
}

#[test]
fn preset_rollback_leaves_activation_alone_when_the_mode_changed_elsewhere() -> Result<()> {
    use crate::catalog::calibration::{change, read};
    let (mut link, writes) = sensor(0x7a, [0, 4], None);
    let old = read(&mut link)?;
    let mut enabled = false;
    let mut link = intercept(link, move |frame| match frame[7] {
        3 => enabled = true,
        0x8b if enabled => frame[11] = 2,
        _ => {}
    });
    let new = Distances::Surface(focus::Profile::new(5, None, None)?);
    assert!(change(&mut link, old, new).is_err());
    assert_eq!(&*writes.borrow(), &[(3, vec![1])]);
    Ok(())
}

#[test]
fn incomplete_or_partially_written_tracking_pairs_preserve_the_active_surface() -> Result<()> {
    use crate::catalog::calibration::{change, read};
    let a = Distances::Surface(focus::Profile::new(5, None, None)?);
    let b = Distances::Surface(focus::Profile::new(7, Some(3), Some([47, 3]))?);
    for fail in [3, 11, 5, 12, 13, 140, 141] {
        let (mut link, writes) = sensor(0x7a, [0, 4], Some(fail));
        let old = read(&mut link)?;
        if matches!(fail, 3 | 11 | 5) {
            assert!(change(&mut link, old, a).is_err());
            assert_eq!(read(&mut link)?, old);
            continue;
        }
        change(&mut link, old, a)?;
        writes.borrow_mut().clear();
        assert!(change(&mut link, a, b).is_err());
        assert_eq!(read(&mut link)?, a);
        if fail >= 128 {
            assert!(writes.borrow().is_empty());
        } else {
            let ops = writes.borrow().iter().map(|x| x.0).collect::<Vec<_>>();
            if fail == 13 {
                assert_eq!(ops, [11, 12, 13, 13, 12, 11]);
            } else {
                assert_eq!(ops, [11, 12, 12, 11]);
            }
        }
    }
    Ok(())
}

#[test]
fn a_replaced_lift_curve_blocks_even_the_first_landing_write() -> Result<()> {
    use crate::catalog::calibration::{change, read};
    let (mut link, writes) = sensor(0x7a, [0, 4], None);
    let old = read(&mut link)?;
    let mut switched = false;
    let mut link = intercept(link, move |frame| match frame[7] {
        11 => switched = true,
        0x8d if switched => frame[10] = 7,
        _ => {}
    });
    let new = Distances::Surface(focus::Profile::new(7, Some(3), None)?);
    assert!(change(&mut link, old, new).is_err());
    assert_eq!(&*writes.borrow(), &[(3, vec![1]), (11, vec![4, 0])]);
    Ok(())
}

#[test]
fn changing_lift_data_cannot_disable_a_different_surface_during_cleanup() -> Result<()> {
    for pid in [0xb9, 0xa3] {
        let (link, writes) = sensor(pid, [1, 4], None);
        let mut enabled = false;
        let mut link = intercept(link, move |frame| match frame[7] {
            3 => enabled = true,
            0x85 if enabled => frame[10] = 7,
            _ => {}
        });
        assert!(change(&mut link, Setting::Automatic, Setting::height(3)).is_err());
        assert_eq!(&*writes.borrow(), &[(3, vec![1])]);
        assert_eq!(read(&mut link)?, Setting::height(7));
    }
    Ok(())
}

#[test]
fn a_changed_mode_stops_a_smart_curve_edit_before_the_first_write() {
    let (link, writes) = sensor(114, [0, 4], None);
    let mut inspected = false;
    let mut link = intercept(link, move |frame| match frame[7] {
        0x8b if inspected => frame[11] = 2,
        0x8b => inspected = true,
        _ => {}
    });
    let next = choice(115, &spec(115).unwrap().mats[0], 3);
    assert!(change(&mut link, Setting::Automatic, next).is_err());
    assert!(writes.borrow().is_empty());
}

#[test]
fn rollback_waits_for_both_delayed_activation_and_deactivation() {
    let (mut l, log) = mock_sensor(92, [0, 4], Some(5), None, true);
    let next = choice(92, "invictaspeed", 3);
    let err = change(&mut l, Setting::Automatic, next).unwrap_err();
    assert_eq!(err.to_string(), "Lost acknowledgement");
    let writes = log.borrow();
    assert_eq!(writes.last(), Some(&(3, vec![0])));
    assert_eq!(writes.iter().filter(|p| p.0 == 3).count(), 2);
    assert_eq!(read(&mut l).unwrap(), Setting::Automatic);
}
#[test]
fn a_rejected_surface_activation_cannot_undo_an_external_enable() {
    let (link, log) = sensor(92, [0, 4], None);
    let mut l = intercept(link, |reply| {
        if reply[7] == 3 {
            reply[0] = 5;
        }
    });
    let next = choice(92, "invictaspeed", 3);
    let err = change(&mut l, Setting::Automatic, next).unwrap_err();
    assert_eq!(
        err.downcast_ref::<crate::link::DeviceStatus>()
            .and_then(|s| s.code_for(l.pid)),
        Some(5),
        "{err:#}"
    );
    assert_eq!(*log.borrow(), vec![(3, vec![1])]);
}

#[test]
fn restores_registers_after_a_lost_acknowledgement() {
    let (mut l, log) = sensor(92, [0, 4], Some(5));
    let next = choice(92, "invictaspeed", 3);
    assert!(change(&mut l, Setting::Automatic, next).is_err());
    assert_eq!(
        *log.borrow(),
        vec![
            (3, vec![1]),
            (5, vec![10, 16, 131, 0, 0, 0, 0, 56]),
            (5, vec![0; 8]),
            (3, vec![0])
        ]
    );
    assert_eq!(read(&mut l).unwrap(), Setting::Automatic);
    change(&mut l, Setting::Automatic, next).unwrap();
    assert_eq!(read(&mut l).unwrap(), next);
}
#[test]
fn smart_and_height_apply_only_their_own_modes() {
    for (pid, model, class, commands) in [(114, 115, 0, vec![3, 11, 5]), (163, 163, 1, vec![3, 5])]
    {
        let key = &spec(model).unwrap().mats[0];
        let v = choice(model, key, 3);
        let (mut l, log) = sensor(pid, [class, 4], None);
        change(&mut l, Setting::Automatic, v).unwrap();
        let cmds = log.borrow().iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(cmds, commands);
        assert_eq!(read(&mut l).unwrap(), v);
        assert!(change(&mut l, Setting::Automatic, choice(model, key, 9)).is_err());
        assert_eq!(log.borrow().len(), commands.len());
    }
}
#[test]
fn laser_never_copies_another_units_factory_coefficients() {
    let (mut l, log) = sensor(70, [0, 5], None);
    let v = choice(70, "goliathusspeed", 3);
    let Setting::Laser {
        mut coefficients,
        threshold,
    } = v
    else {
        unreachable!()
    };
    assert_eq!(threshold, 357);
    assert_eq!(coefficients[11], 35250);
    coefficients[2] += 1;
    assert!(
        change(
            &mut l,
            Setting::Automatic,
            Setting::Laser {
                coefficients,
                threshold
            }
        )
        .is_err()
    );
    assert!(log.borrow().is_empty());
    change(&mut l, Setting::Automatic, v).unwrap();
    assert_eq!(log.borrow().last(), Some(&(2, vec![1, 101, 0, 0, 0, 0])));
    assert_eq!(read(&mut l).unwrap(), v);
    change(&mut l, v, Setting::Automatic).unwrap();
    assert_eq!(read(&mut l).unwrap(), Setting::Automatic);
}
