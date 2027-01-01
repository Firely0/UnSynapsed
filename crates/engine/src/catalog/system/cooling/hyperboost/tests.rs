use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

#[test]
fn exact_generations_gpu_firmware_and_rechecked_skus() {
    for (&pid, modes) in MODES.iter() {
        assert_eq!(supported(pid), modes.iter().any(|mode| mode.pad));
    }
    for (pid, fw, gpu) in [
        (0x29f, [1, 5, 0, 0], 0x2717),
        (0x2b7, [1, 3, 0, 0], 0x28a0),
        (0x2c6, [1, 8, 0, 0], 0x2c19),
        (0x2e0, [0, 2, 0, 0], 0x2f18),
    ] {
        let new = |version: &[u8], adapter, sku| Policy::new(pid, version, adapter, sku);
        assert!(new(&fw, Some(gpu), None).is_ok());
        assert!(new(&fw, None, None).is_err());
        assert!(new(&fw, Some(0x2d18), None).is_err());
        assert!(new(&fw[..2], Some(gpu), None).is_err());
        assert!(new(&[255; 4], Some(gpu), None).is_err());
        assert!(new(&fw, Some(gpu), Some("RZ09-XXXXS")).is_ok() == (pid == 0x2e0));
        let mut old = fw;
        old[1] -= 1;
        assert!(new(&old, Some(gpu), None).is_err());
    }
    assert!(Policy::new(0x2b8, &[1, 5, 0, 0], Some(0x2717), None).is_err());
    assert!(Policy::new(0x2c6, &[1, 8, 0, 0], Some(0x2f18), None).is_err());
}

#[test]
fn swapped_keyboard_controllers_cannot_choose_another_blades_thermal_limits() -> Result<()> {
    let generations = [
        (0x029f, "RZ09-0483"),
        (0x02b7, "RZ09-0510"),
        (0x02c6, "RZ09-0528"),
        (0x02e0, "RZ09-0581"),
    ];
    for (pid, _) in generations {
        for (expected, model) in generations {
            let label = format!("Blade 16 ({model}T)\n").to_ascii_lowercase();
            assert_eq!(policy::check_model(pid, &label).is_ok(), pid == expected);
        }
        for label in ["SO690", "4", "", "RZ09-", "Blade 16"] {
            policy::check_model(pid, label)?;
        }
    }
    let (mut blade, pad, state) = fixture(State::default());
    let previous = read_with(&mut blade, ac)?;
    assert_eq!(blocker(blade.pid, previous), None);
    let mismatched = Setting {
        hyperboost_mismatch: true,
        ..previous
    };
    assert_eq!(blocker(blade.pid, mismatched), Some(policy::MODEL_MISMATCH));
    let error = Boost::prepare(
        &mut blade,
        previous,
        pad,
        Some(0x2717),
        Some("RZ09-0483U"),
        ac,
    )
    .err()
    .unwrap();
    assert!(format!("{error:#}").contains("matching Blade model"));
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn hottest_sensor_wins_with_hysteresis_and_bounded_fallback() {
    let mut policy = Policy::new(0x2b7, &[1, 3, 0, 0], Some(0x2717), None).unwrap();
    let temps = |cpu, gpu| Temperatures {
        cpu: Some(cpu),
        gpu: Some(gpu),
    };
    for (cpu, gpu, expected) in [
        (570, 490, 1000),
        (571, 490, 1200),
        (520, 460, 1200),
        (519, 469, 1000),
        (320, 521, 1400),
        (1200, 750, 2400),
        (300, 670, 2400),
        (320, 660, 2100),
        (200, 300, 1000),
    ] {
        assert_eq!(policy.rpm(temps(cpu, gpu)), expected, "{cpu} {gpu}");
    }
    assert_eq!(
        policy.rpm(Temperatures {
            cpu: Some(420),
            gpu: None
        }),
        2400
    );
    assert_eq!(policy.rpm(temps(430, 410)), 1000);
    assert_eq!(policy.rpm(temps(0, 400)), 2400);
}

#[test]
fn sample_history_stays_within_app_policy_on_all_four_controllers() -> Result<()> {
    use std::time::Duration;
    assert!(!due(Duration::from_millis(999))?);
    assert!(due(Duration::from_millis(1000))?);
    assert!(due(Duration::from_millis(4999))?);
    assert!(due(Duration::from_millis(5000)).is_err());
    // The eighth vendor row starts above 85 C CPU or the model-specific
    // GPU boundary below. It is not an additional UnSynapsed speed.
    for (pid, gpu, boundary, cpu_return, gpu_return) in [
        (0x029f, 0x2717, 800, 730, 710),
        (0x02b7, 0x2717, 730, 750, 670),
        (0x02c6, 0x2c19, 710, 730, 640),
        (0x02e0, 0x2c18, 710, 730, 640),
    ] {
        let mut policy = Policy::new(pid, &[2, 0, 0, 0], Some(gpu), None)?;
        for (cpu, gpu, expected) in [
            (Some(300), Some(300), 1000),
            (Some(850), Some(300), 2400),
            (Some(851), Some(300), 2400),
            (None, Some(300), 2400),
            (Some(cpu_return), Some(300), 2400),
            (Some(cpu_return - 1), Some(300), 2100),
            (Some(300), Some(boundary), 2400),
            (Some(300), Some(boundary + 1), 2400),
            (Some(300), None, 2400),
            (Some(300), Some(gpu_return), 2400),
            (Some(300), Some(gpu_return - 1), 2100),
            (None, None, 2400),
            (Some(300), Some(300), 1000),
        ] {
            assert_eq!(policy.rpm(Temperatures { cpu, gpu }), expected, "{pid:04X}");
        }
    }
    Ok(())
}

struct State {
    speed: u8,
    mode: [u8; 2],
    shared_mode: bool,
    adapter: [u8; 2],
    connected: bool,
    on: bool,
    foreign: bool,
    writes: Vec<Vec<u8>>,
    lost: usize,
    rejected: usize,
}
impl Default for State {
    fn default() -> Self {
        Self {
            speed: 32,
            mode: [0; 2],
            shared_mode: false,
            adapter: [18, 18],
            connected: false,
            on: true,
            foreign: false,
            writes: vec![],
            lost: 0,
            rejected: 0,
        }
    }
}
struct Device {
    pad: bool,
    state: Rc<RefCell<State>>,
    reply: [u8; 90],
}
impl Transport for Device {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut state = self.state.borrow_mut();
        assert_eq!(b[1], if self.pad { 2 } else { 31 });
        let mut r = *b;
        match (self.pad, b[6], b[7], b[5]) {
            (false, 0, 0x87, 4) => r[8..12].copy_from_slice(&[1, 3, 0, 0]),
            (false, 0, 0xd8, 80) => {
                if state.foreign {
                    r[8..13].copy_from_slice(&[1, 1, 1, 2, 3]);
                } else if state.connected {
                    r[8..13].copy_from_slice(&[1, 1, 15, 67, 0]);
                }
            }
            (false, 0, 0x58, 80) => {
                assert_eq!(&b[8..13], &[1, b[9], 15, 67, 0]);
                assert!(b[13..88].iter().all(|v| *v == 0));
                assert!(b[9] <= 1);
                state.connected = b[9] == 1;
            }
            (false, 7, 0x8c, 2) => r[8..10].copy_from_slice(&state.adapter),
            (false, 7, 0x8f, 1) => r[8] = 0,
            (false, 13, 128, 80) => r[8..11].copy_from_slice(&[2, 1, 2]),
            (false, 13, 130, 4) => r[10] = state.mode[usize::from(b[9] - 1)],
            (false, 13, 131, 12) => [r[14], r[16], r[18]] = [30, 38, 48],
            (false, 13, 2, 4) => {
                assert_eq!((b[8], b[11]), (1, 0));
                if b[10] == 7 {
                    assert!(state.connected && state.on && state.speed >= 48);
                }
                // A matching external entry is simulated below. A rejected
                // exit leaves the current selector in HyperBoost.
                if b[10] == MODE || state.rejected != state.writes.len() + 1 {
                    if state.shared_mode {
                        state.mode.fill(b[10]);
                    } else {
                        state.mode[usize::from(b[9] - 1)] = b[10];
                    }
                }
            }
            (true, 0, 0xb7, 1) => r[8] = 1,
            (true, 0, 0xd7, 1) => r[8] = u8::from(state.on),
            (true, 0, 0x86, 3) => r[8..11].copy_from_slice(&[1, 0, 0]),
            (true, 13, 129, 3) => {
                assert_eq!(&b[8..10], &[1, 5]);
                r[10] = state.speed;
            }
            (true, 13, 1, 3) => {
                assert_eq!(&b[8..10], &[1, 5]);
                state.speed = b[10];
            }
            _ => panic!("unexpected endpoint or command {:?}", &b[1..14]),
        }
        if b[7] < 128 {
            let n = if b[7] == 0x58 { 5 } else { usize::from(b[5]) };
            state.writes.push([&b[6..8], &b[8..8 + n]].concat());
            if state.lost == state.writes.len() {
                bail!("Lost acknowledgement")
            }
            if state.rejected == state.writes.len() {
                // Reject the command. During entry a competing controller
                // happens to supply the same value.
                r[0] = 5;
                self.reply = r;
                return Ok(());
            }
        }
        r[0] = 2;
        r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
        self.reply = r;
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply)
    }
}
fn ac() -> Result<bool> {
    Ok(false)
}
fn fixture(state: State) -> (Link, Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(state));
    let device = |pid| Link {
        pid,
        io: Box::new(Device {
            pad: pid == PAD,
            state: state.clone(),
            reply: [0; 90],
        }),
    };
    (device(0x2b7), device(PAD), state)
}
fn prepared(blade: &mut Link, pad: Link) -> Result<Boost> {
    let computer = Unit::new(blade.pid, b"laptop", 1);
    let cooler = Unit::new(PAD, b"pad", 2);
    units::Scope::Device(computer).run(|| {
        let previous = read_with(blade, ac)?;
        let device = Boost::open_pad(
            blade.pid,
            computer,
            cooler,
            |a, b| {
                assert_eq!(units::selected(), Some(computer));
                Ok(a == computer && b == cooler)
            },
            || {
                assert_eq!(units::selected(), Some(cooler));
                assert!(!units::accepts(computer.pid, || Some(computer)));
                Ok(pad)
            },
        )?;
        assert_eq!(units::selected(), Some(computer));
        Boost::prepare(blade, previous, device, Some(0x2717), None, ac)
    })
}
#[test]
fn reviewed_pair_has_no_cross_device_access_on_a_replug_or_ambiguous_open() {
    let (blade, pad, state) = fixture(State::default());
    let computer = Unit::new(blade.pid, b"laptop", 1);
    let next = Unit::new(blade.pid, b"laptop", 2);
    let cooler = Unit::new(PAD, b"pad", 2);
    for scope in [
        units::Scope::Device(next),
        units::Scope::Device(cooler),
        units::Scope::primary(),
    ] {
        scope.run(|| {
            assert!(
                Boost::open_pad(
                    blade.pid,
                    computer,
                    cooler,
                    |_, _| unreachable!(),
                    || unreachable!()
                )
                .is_err()
            )
        });
    }
    units::Scope::Device(computer).run(|| {
        assert!(
            Boost::open_pad(
                blade.pid,
                computer,
                cooler,
                |_, _| Ok(false),
                || unreachable!()
            )
            .is_err()
        );
        let calls = std::cell::Cell::new(0);
        assert!(
            Boost::open_pad(
                blade.pid,
                computer,
                cooler,
                |_, _| {
                    let before = calls.get();
                    calls.set(before + 1);
                    Ok(before == 0)
                },
                || Ok(pad)
            )
            .is_err()
        );
        assert_eq!(calls.get(), 2);
        assert_eq!(units::selected(), Some(computer));
    });
    assert!(state.borrow().writes.is_empty());
}
#[test]
fn rejected_or_ambiguous_pair_never_writes() {
    for state in [
        State {
            on: false,
            ..Default::default()
        },
        State {
            speed: 0,
            ..Default::default()
        },
        State {
            adapter: [8, 18],
            ..Default::default()
        },
        State {
            connected: true,
            ..Default::default()
        },
        State {
            foreign: true,
            ..Default::default()
        },
    ] {
        let (mut blade, pad, state) = fixture(state);
        assert!(prepared(&mut blade, pad).is_err());
        assert!(state.borrow().writes.is_empty());
    }
}
#[test]
fn checklist_separates_arrival_from_worker_checks_and_reports_the_last_verified_step() -> Result<()>
{
    for state in [
        State {
            foreign: true,
            ..Default::default()
        },
        State {
            connected: true,
            ..Default::default()
        },
        State {
            on: false,
            ..Default::default()
        },
    ] {
        let (mut blade, pad, state) = fixture(state);
        let before = read_with(&mut blade, ac)?;
        let rows = checks(blade.pid, Some(before), true, true, false);
        assert!(rows[..4].iter().all(|(_, ok)| *ok == Some(true)));
        assert!(rows[4..].iter().all(|(_, ok)| ok.is_none()));
        let blocked = Setting {
            adapter: None,
            hyperboost_mismatch: true,
            ..before
        };
        let rejected = checks(blade.pid, Some(blocked), true, false, false);
        for i in [0, 1, 3] {
            assert_eq!(rejected[i].1, Some(false));
        }
        let reason = prepared(&mut blade, pad).err().unwrap();
        let expected = if state.borrow().on { POWER } else { FIRMWARE };
        assert_eq!(
            reason.to_string(),
            format!("Last verified HyperBoost step · {expected}")
        );
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn verified_pad_before_boost_and_return_to_auto_before_detach() -> Result<()> {
    let (mut blade, pad, state) = fixture(State::default());
    let mut rule = prepared(&mut blade, pad)?;
    let active = rule.begin(&mut blade, ac)?;
    assert_eq!(active.code, 7);
    assert!(
        checks(blade.pid, Some(active), true, true, true)
            .into_iter()
            .all(|(_, ok)| ok == Some(true))
    );
    rule.release(&mut blade, ac)?;
    assert_eq!(
        state.borrow().writes,
        [
            vec![13, 1, 1, 5, 48],
            vec![0, 88, 1, 1, 15, 67, 0],
            vec![13, 2, 1, 1, 7, 0],
            vec![13, 2, 1, 2, 7, 0],
            vec![13, 2, 1, 1, 0, 0],
            vec![13, 2, 1, 2, 0, 0],
            vec![0, 88, 1, 0, 15, 67, 0],
            vec![13, 1, 1, 5, 32],
        ]
    );
    Ok(())
}
#[test]
fn lost_ack_never_replays_and_only_owned_settings_are_restored() -> Result<()> {
    for lost in 1..=4 {
        let (mut blade, pad, state) = fixture(State {
            lost,
            ..Default::default()
        });
        let mut rule = prepared(&mut blade, pad)?;
        let error = rule.begin(&mut blade, ac).unwrap_err();
        let step = match lost {
            1 => LIST,
            2 => TARGET,
            _ => REGISTER,
        };
        assert!(error.to_string().ends_with(step), "{error:#}");
        rule.release(&mut blade, ac)?;
        let state = state.borrow();
        assert_eq!(state.mode, [0; 2]);
        assert!(!state.connected);
        assert_eq!(state.speed, 32);
        assert_eq!(state.writes.len(), lost * 2);
    }
    Ok(())
}
#[test]
fn rejected_hyperboost_writes_never_claim_a_matching_external_change() -> Result<()> {
    for rejected in 1..=4 {
        let (mut blade, pad, state) = fixture(State {
            rejected,
            ..Default::default()
        });
        let mut rule = prepared(&mut blade, pad)?;
        assert!(rule.begin(&mut blade, ac).is_err());
        let release = rule.release(&mut blade, ac);
        let state = state.borrow();
        assert_eq!(state.speed, 48, "rejected SET {rejected}");
        assert_eq!(state.connected, rejected == 2);
        assert_eq!(state.mode[0] == MODE, rejected >= 3);
        assert_eq!(state.mode[1] == MODE, rejected == 4);
        assert_eq!(state.writes.len(), rejected + usize::from(rejected >= 3));
        assert_eq!(release.is_err(), rejected >= 2);
    }
    Ok(())
}

#[test]
fn unplug_and_external_changes_do_not_leave_an_owned_boost_or_overwrite_new_values() -> Result<()> {
    for case in ["battery", "foreign", "changed", "off"] {
        let (mut blade, pad, state) = fixture(State::default());
        let mut rule = prepared(&mut blade, pad)?;
        rule.begin(&mut blade, ac)?;
        let power: Power = match case {
            "battery" => || Ok(true),
            "foreign" => {
                state.borrow_mut().foreign = true;
                ac
            }
            "changed" => {
                state.borrow_mut().mode = [5; 2];
                state.borrow_mut().speed = 45;
                ac
            }
            _ => {
                state.borrow_mut().on = false;
                ac
            }
        };
        let result = rule.release(&mut blade, power);
        let state = state.borrow();
        assert_eq!(result.is_ok(), case == "battery", "{case}");
        assert_eq!(
            state.mode,
            match case {
                "battery" => [6; 2],
                "changed" => [5; 2],
                _ => [0; 2],
            }
        );
        if case == "changed" {
            assert_eq!(state.speed, 45);
        }
        if case == "foreign" {
            assert_eq!(state.writes.iter().filter(|b| b[1] == 88).count(), 1);
        }
    }
    Ok(())
}

#[test]
fn exiting_boost_preserves_another_fans_preset() -> Result<()> {
    for shared_mode in [false, true] {
        for changed in [0, 1] {
            let (mut blade, pad, state) = fixture(State {
                shared_mode,
                ..Default::default()
            });
            let mut rule = prepared(&mut blade, pad)?;
            rule.begin(&mut blade, ac)?;
            rule.pad.set(1200)?;
            state.borrow_mut().mode[changed] = 5;
            let result = rule.release(&mut blade, ac);
            let state = state.borrow();
            assert_eq!(state.mode[changed], 5);
            assert_eq!(state.mode[1 - changed], if shared_mode { MODE } else { 0 });
            if shared_mode {
                assert!(result.is_err());
                assert_eq!(state.speed, 48);
            }
        }
    }
    Ok(())
}

#[test]
fn uncertain_return_to_auto_still_checks_both_fans_and_never_replays() -> Result<()> {
    for lost in [5, 6] {
        let (mut blade, pad, state) = fixture(State {
            lost,
            ..Default::default()
        });
        let mut rule = prepared(&mut blade, pad)?;
        rule.begin(&mut blade, ac)?;
        rule.release(&mut blade, ac)?;
        let state = state.borrow();
        assert_eq!(state.mode, [0; 2]);
        assert!(!state.connected);
        assert_eq!(state.speed, 32);
        assert_eq!(state.writes.len(), 8);
    }
    Ok(())
}

#[test]
fn uncertain_exit_keeps_the_pad_at_a_safe_target_unless_control_changed() -> Result<()> {
    for external in [false, true] {
        let (mut blade, pad, state) = fixture(State::default());
        let mut rule = prepared(&mut blade, pad)?;
        rule.begin(&mut blade, ac)?;
        rule.pad.set(1200)?;
        if external {
            state.borrow_mut().speed = 47;
        }
        assert!(rule.release(&mut blade, || bail!("unavailable")).is_err());
        assert_eq!(state.borrow().speed, if external { 47 } else { 48 });
    }
    Ok(())
}

#[test]
fn interrupted_entry_never_reduces_cooling_for_an_unowned_mode() -> Result<()> {
    for mode in [[MODE, MODE], [0, MODE], [MODE, 0]] {
        let (mut blade, pad, state) = fixture(State::default());
        let mut rule = prepared(&mut blade, pad)?;
        // Initial pad target verified. Before our first Blade mode SET a
        // second controller changed one or both laptop fan selectors.
        rule.pad.set(policy::MAX_RPM)?;
        state.borrow_mut().mode = mode;
        assert!(rule.release(&mut blade, ac).is_err());
        let state = state.borrow();
        assert_eq!(state.mode, mode);
        assert_eq!(state.speed, 48);
        assert_eq!(state.writes.len(), 1);
    }
    Ok(())
}

#[test]
fn higher_pad_target_survives_either_sensor_loss_until_both_cool() -> Result<()> {
    for cut_power in [false, true] {
        let (mut blade, pad, state) = fixture(State {
            speed: 54,
            ..Default::default()
        });
        let mut boost = prepared(&mut blade, pad)?;
        boost.begin(&mut blade, ac)?;
        for (cpu, gpu) in [
            (Some(900), Some(550)),
            (None, Some(350)),
            (Some(350), None),
            (Some(750), Some(670)),
        ] {
            boost.follow(Temperatures { cpu, gpu })?;
            assert_eq!(boost.target(), 2700);
        }
        assert!(
            !state
                .borrow()
                .writes
                .iter()
                .any(|w| w.starts_with(&[13, 1]))
        );
        state.borrow_mut().on = !cut_power;
        let cooled = boost.follow(Temperatures {
            cpu: Some(350),
            gpu: Some(350),
        });
        assert_eq!(cooled.is_err(), cut_power);
        assert_eq!(boost.target(), if cut_power { 2700 } else { 1000 });
        boost.release(&mut blade, ac)?;
        assert_eq!(state.borrow().speed, 54);
        assert_eq!(state.borrow().mode, [0; 2]);
    }
    Ok(())
}

#[test]
fn a_higher_existing_target_is_not_reduced_during_entry_or_exit() -> Result<()> {
    let (mut blade, pad, state) = fixture(State {
        speed: 54,
        ..Default::default()
    });
    let mut rule = prepared(&mut blade, pad)?;
    rule.begin(&mut blade, ac)?;
    assert_eq!(rule.target(), 2700);
    rule.follow(Temperatures::default())?;
    assert_eq!(rule.target(), 2700);
    rule.release(&mut blade, ac)?;
    let state = state.borrow();
    assert_eq!(state.speed, 54);
    assert_eq!(state.writes.len(), 6);
    Ok(())
}

#[test]
fn a_rejected_boost_exit_cannot_retry_through_a_mirror() -> Result<()> {
    for shared_mode in [false, true] {
        let (mut blade, pad, state) = fixture(State {
            shared_mode,
            rejected: 5,
            ..Default::default()
        });
        let mut rule = prepared(&mut blade, pad)?;
        rule.begin(&mut blade, ac)?;
        assert!(rule.release(&mut blade, ac).is_err());
        let state = state.borrow();
        assert_eq!(state.mode, [MODE, if shared_mode { MODE } else { 0 }]);
        assert_eq!(state.speed, 48);
        assert!(!state.connected);
        assert_eq!(state.writes.len(), if shared_mode { 6 } else { 7 });
    }
    Ok(())
}
