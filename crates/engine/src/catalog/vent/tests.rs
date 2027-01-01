use super::*;

mod shortcut;

#[test]
fn curves_retain_their_own_selectors_and_use_the_correct_units() {
    for pid in [CORE, PAD, PWM] {
        let mut p = Program::default_for(pid);
        p.mode = Mode::Curve;
        for &source in sources(pid) {
            p.source = source;
            for i in 0..3 {
                p.index = i;
                let defaults = p.points(pid).to_vec();
                assert!(defaults.len() >= 3);
                p.validate(pid).unwrap();
                let (min, max) = limits(pid);
                let mut last = min;
                for t in 10..=1100 {
                    let y = p.at(pid, t);
                    assert!((last..=max).contains(&y));
                    last = y;
                }
            }
        }
    }
    let mut p = Program::default_for(PAD);
    p.mode = Mode::Curve;
    assert_eq!(p.at(PAD, 650), 1600);
    p.replace(PAD, vec![(40, 1000), (85, 2250)]);
    p.source = Source::Gpu;
    assert_eq!(p.points(PAD), factory(PAD, Source::Gpu, 1));
    p.source = Source::Cpu;
    assert_eq!(p.points(PAD), [(40, 1000), (85, 2250)]);
    assert_eq!(Program::default_for(PWM).at(PWM, 300), 50);
}

use crate::link::Transport;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    blade_modes: [u8; 2],
    listing: Option<[u8; 5]>,
    edition: u8,
    mode: [u8; 8],
    level: [u8; 8],
    out: Vec<(u8, Vec<u8>)>,
    missing: Option<u8>,
    fail: Option<u8>,
    lose_mode_ack: bool,
    denied: Option<(u8, u8)>,
    wrong: bool,
    pad: [u8; 3],
    short_pad: bool,
    unsupported_pad_selector: bool,
    software_pad: Option<[u8; 3]>,
    power: [u8; 2],
    pad_reports: Vec<(u8, u8, u8)>,
    legacy_pad: bool,
    drop_power: Option<[u8; 2]>,
    fail_after_pad_set: bool,
    stale: Option<(u8, Vec<u8>)>,
    delay: bool,
    ignored: bool,
    chassis: u8,
    rpm: u16,
    manual: u8,
}
struct Sim {
    state: Arc<Mutex<State>>,
    last: [u8; 90],
}
impl Transport for Sim {
    fn send_observed(&mut self, p: &[u8; 90], sent: &std::cell::Cell<bool>) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        if let Some((op, status)) = s.denied
            && p[7] == op
        {
            s.denied = None;
            // Another writer chooses the same value as the refused SET.
            match (op, p[8]) {
                (16, _) => s.pad.copy_from_slice(&p[8..11]),
                (2, 0) => s.manual = p[10],
                (1, 0) => s.rpm = u16::from_be_bytes([p[10], p[11]]),
                (2, 1) => s.mode[0] = p[10],
                (13, 1) => s.level[0] = p[10],
                _ => panic!("Unexpected refusal"),
            }
            if status == 0 {
                bail!("Refused before submission");
            }
            sent.set(true);
            s.out.push((op, p[8..8 + usize::from(p[5])].to_vec()));
            self.last = *p;
            self.last[0] = status;
            return Ok(());
        }
        drop(s);
        sent.set(true);
        self.send(p)
    }

    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        self.last = *p;
        let b = &p[8..8 + usize::from(p[5])];
        let mut s = self.state.lock().unwrap();
        if matches!((p[6], p[7]), (0, 0xb7 | 0xd7) | (13, 0x90 | 0x10)) {
            s.pad_reports.push((p[1], p[7], p[88]));
            if p[1] == 2 && s.legacy_pad {
                assert_eq!(p[7], 0xb7);
                bail!("Unsupported transaction");
            }
            assert_eq!(p[1], if s.legacy_pad { 0x1f } else { 2 });
            if !s.out.is_empty() && s.fail_after_pad_set {
                bail!("Power read failed after a pad change");
            }
        }
        if p[7] < 128 {
            s.out.push((p[7], b.to_vec()));
        }
        if (p[6], p[7]) == (13, 0x90)
            && s.pad_reports.iter().filter(|r| r.1 == 0x90).count() == 2
            && let Some(power) = s.drop_power.take()
        {
            s.power = power;
        }
        let data = match (p[6], p[7], b) {
            (0, 0x86, [0, 0, 0]) => vec![0, s.edition, 0],
            (0, 0xd8, _) => s.listing.unwrap_or_default().to_vec(),
            (13, 0x80, _) => vec![2, 1, 2],
            (13, 0x82, [1, n @ 1..=2, 0, 0]) => vec![1, *n, s.blade_modes[usize::from(*n - 1)], 0],
            (0, 0xb7, [0]) => vec![s.power[0]],
            (0, 0xd7, [0]) => vec![s.power[1]],
            (0, 0xb5, _) => {
                let mut v = vec![0, 8, 1, 1, 1, 1, 1, 1, 1, 1];
                if let Some(i) = s.missing {
                    v[1 + usize::from(i)] = 0
                }
                v
            }
            (13, 0x90, [1, 0, 0]) if s.unsupported_pad_selector => bail!("Unsupported selector"),
            (13, 0x90, [1, 0, 0]) => s.software_pad.unwrap_or(s.pad).to_vec(),
            (13, 0x90, [0, 0, 0]) => {
                if s.short_pad && s.pad[1] >= 3 {
                    s.pad[..2].to_vec()
                } else {
                    s.pad.to_vec()
                }
            }
            (13, 0x10, [f, m, n]) => {
                if s.delay {
                    s.stale = Some((0x90, s.pad.to_vec()));
                }
                if !s.ignored {
                    if *f == 1 && s.software_pad.is_some() {
                        s.software_pad = Some([*f, *m, *n]);
                    } else {
                        s.pad = [*f, *m, *n];
                    }
                }
                if std::mem::take(&mut s.lose_mode_ack) {
                    bail!("Lost cooling pad reply")
                }
                vec![]
            }
            (13, 0x83, [6, ..]) => vec![6, 0, 0, 0, 0, 0, 11, 0, 0, 0, 24, 0],
            (13, 0x85, _) => vec![1, s.chassis],
            (13, 0x82, [0, 6, 0, 0]) => vec![0, 6, s.manual, 0],
            (13, 0x81, [0, 6, 0, 0, 0, 0]) => {
                let [a, b] = s.rpm.to_be_bytes();
                vec![0, 6, a, b, 0, 0]
            }
            (13, 2, [0, 6, m, 0, 0, 0]) => {
                if s.delay {
                    s.stale = Some((0x82, vec![0, 6, s.manual, 0]));
                }
                s.manual = *m;
                if std::mem::take(&mut s.lose_mode_ack) {
                    bail!("Lost mode reply")
                }
                vec![]
            }
            (13, 1, [0, 6, a, b, 0, 0]) => {
                s.rpm = u16::from_be_bytes([*a, *b]);
                vec![]
            }
            (13, op, [1, n @ 5..=12, ..]) => {
                assert_eq!(p[1], n - 4);
                let i = (n - 5) as usize;
                let id = if s.wrong { *n + 1 } else { *n };
                match op {
                    0x82 => vec![1, id, s.mode[i], 0],
                    0x8d => vec![1, id, s.level[i]],
                    2 => {
                        if s.delay {
                            s.stale = Some((0x82, vec![1, id, s.mode[i], 0]));
                        }
                        s.mode[i] = b[2];
                        if std::mem::take(&mut s.lose_mode_ack) {
                            bail!("Lost mode reply")
                        }
                        vec![]
                    }
                    13 => {
                        s.level[i] = b[2];
                        if s.fail == Some(n - 4) {
                            s.fail = None;
                            bail!("Missing reply after a fan update")
                        }
                        vec![]
                    }
                    _ => panic!("unexpected operation"),
                }
            }
            _ => panic!("Unexpected command {b:?}"),
        };
        let data = if s.stale.as_ref().is_some_and(|(op, _)| *op == p[7]) {
            s.stale.take().unwrap().1
        } else {
            data
        };
        self.last[0] = 2;
        self.last[5] = data.len() as u8;
        self.last[8..8 + data.len()].copy_from_slice(&data);
        self.last[88] = self.last[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.last)
    }
}
fn board(pid: u16, ports: &[u8], p: Program) -> (Session, session::Request, Arc<Mutex<State>>) {
    board_with_pad(pid, ports, p, [0, 0, 32])
}
fn board_with_pad(
    pid: u16,
    ports: &[u8],
    p: Program,
    pad: [u8; 3],
) -> (Session, session::Request, Arc<Mutex<State>>) {
    let shared = Arc::new(Mutex::new(State {
        mode: [6; 8],
        level: [45; 8],
        chassis: 42,
        manual: 0,
        rpm: 1290,
        power: [1, 1],
        pad,
        ..Default::default()
    }));
    let mut l = Link {
        pid,
        io: Box::new(Sim {
            last: [0; 90],
            state: shared.clone(),
        }),
    };
    let mut allowed = vec![];
    let mut seen = BTreeMap::new();
    let mut plans = Plans::default();
    for &n in ports {
        let v = read(&mut l, n).unwrap();
        allowed.push((Control::Vent(n), Value::Vent(v)));
        seen.insert(n, v);
        plans.channels.insert(n, p.clone());
    }
    (
        Session::from_controls(l, allowed, None),
        session::Request {
            pid,
            profile: "Morning".into(),
            start: Some((plans, seen)),
        },
        shared,
    )
}

#[test]
fn an_unavailable_changed_or_misdirected_channel_blocks_the_entire_request() {
    for i in 0..3 {
        let (mut s, r, v) = board(PWM, &[2, 7], Program::default_for(PWM));
        match i {
            0 => v.lock().unwrap().wrong = true,
            1 => v.lock().unwrap().missing = Some(7),
            _ => v.lock().unwrap().mode[6] = 7,
        }
        assert!(session::Rule::begin(&mut s, r).is_err());
        assert!(v.lock().unwrap().out.is_empty());
    }
}
#[test]
fn failed_pwm_updates_restore_touched_channels_and_leave_other_ports_alone() {
    let mut p = Program::default_for(PWM);
    p.mode = Mode::Fixed;
    let (mut s, r, v) = board(PWM, &[2, 7], p);
    v.lock().unwrap().fail = Some(7);
    assert!(session::Rule::begin(&mut s, r).is_err());
    let state = v.lock().unwrap();
    assert_eq!(state.mode, [6; 8]);
    assert_eq!(
        state.out,
        vec![
            (2, vec![1, 6, 4, 0]),
            (13, vec![1, 6, 66]),
            (2, vec![1, 11, 4, 0]),
            (13, vec![1, 11, 66]),
            (2, vec![1, 11, 6, 0]),
            (2, vec![1, 6, 6, 0])
        ]
    );
}
#[test]
fn an_external_change_protects_only_its_channel_on_exit() {
    let mut p = Program::default_for(PWM);
    p.mode = Mode::Fixed;
    let (mut s, r, v) = board(PWM, &[1, 8], p);
    let rule = session::Rule::begin(&mut s, r).unwrap().unwrap();
    v.lock().unwrap().level[7] = 88;
    assert!(rule.stop().is_err());
    let state = v.lock().unwrap();
    assert_eq!(state.mode, [6, 6, 6, 6, 6, 6, 6, 4]);
    assert_eq!(state.level[7], 88);
}
#[test]
fn enclosure_session_checks_sensor_before_claiming_manual_and_limits_actual_rpm() {
    let mut p = Program::default_for(CORE);
    p.mode = Mode::Curve;
    p.source = Source::Chassis;
    p.index = 2;
    for temp in [0, 59] {
        let (mut s, r, v) = board(CORE, &[1], p.clone());
        v.lock().unwrap().chassis = temp;
        let started = session::Rule::begin(&mut s, r);
        if temp == 0 {
            assert!(started.is_err());
            assert!(v.lock().unwrap().out.is_empty());
        } else {
            let rule = started.unwrap().unwrap();
            assert_eq!(rule.status().temperature, Some(590));
            assert_eq!(v.lock().unwrap().rpm, 2400);
            rule.stop().unwrap();
            assert_eq!(v.lock().unwrap().manual, 0);
        }
    }
}
#[test]
fn label_only_drafts_and_missing_pad_speeds_cannot_start_a_fan_request() -> Result<()> {
    let mut labels = Plans::default();
    labels.names.insert(3, "Front intake".into());
    labels.validate_saved(PWM)?;
    assert!(labels.validate(PWM).is_err());
    assert!(labels.validate_saved(CORE).is_err());
    let (mut s, mut request, shared) = board(PWM, &[], Program::default_for(PWM));
    request.start.as_mut().unwrap().0 = labels.clone();
    assert!(session::Rule::begin(&mut s, request).is_err());
    assert!(shared.lock().unwrap().out.is_empty());
    labels.linked = true;
    assert!(labels.validate_saved(PWM).is_err());

    let mut p = Program::default_for(PAD);
    let json = serde_json::to_value(&p)?;
    assert!(json.get("unset").is_none());
    assert_eq!(serde_json::from_value::<Program>(json)?, p);
    p.levels[1] = 0;
    assert!(p.validate_saved(PAD).is_err());
    p.unset[1] = true;
    p.validate_saved(PAD)?;
    assert!(p.validate(PAD).is_err());
    assert_eq!(p.fixed_speed(), None);
    let (mut s, r, shared) = board(PAD, &[1], p.clone());
    let (plans, expected) = r.start.as_ref().unwrap();
    plans.validate_saved(PAD)?;
    assert_eq!(
        serde_json::from_slice::<Plans>(&serde_json::to_vec(plans)?)?,
        *plans
    );
    assert!(expected[&1].target(&p, None).is_err());
    assert!(session::Rule::begin(&mut s, r).is_err());
    assert!(shared.lock().unwrap().out.is_empty());
    p.fixed = 2;
    p.validate(PAD)?;
    // A complete three-speed selector has no missing-level markers.
    assert!(
        Program {
            levels: p.levels,
            ..Program::default_for(PAD)
        }
        .validate(PAD)
        .is_err()
    );
    p.mode = Mode::Curve;
    p.validate(PAD)?;
    p.levels[1] = 1900;
    assert!(p.validate_saved(PAD).is_err());
    Ok(())
}

#[test]
fn pad_uses_steps_and_native_mode_without_installing_a_background_job() {
    let (mut s, r, v) = board(PAD, &[1], Program::default_for(PAD));
    assert_eq!(
        r.start.as_ref().unwrap().1[&1].title(),
        "Low · Target 1600 RPM"
    );
    assert!(session::Rule::begin(&mut s, r).unwrap().is_none());
    assert_eq!(v.lock().unwrap().out, [(16, vec![1, 1, 44])]);
}

#[test]
fn pad_checks_manual_targets_separately_from_the_off_preset() -> Result<()> {
    let (mut s, mut request, state) =
        board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 6, 0]);
    {
        let mut pad = state.lock().unwrap();
        pad.software_pad = Some([1, 0, 25]);
        pad.short_pad = true;
    }
    let (l, allowed) = s.0.as_mut().unwrap();
    let status = read(l, 1)?;
    assert!(status.title().contains("1250 RPM"));
    assert!(!status.title().contains("Fan off"));
    assert!(!status.allows(Mode::Curve));
    allowed[0].1 = Value::Vent(status);
    request.start.as_mut().unwrap().1.insert(1, status);
    assert!(session::Rule::begin(&mut s, request)?.is_none());
    let pad = state.lock().unwrap();
    assert_eq!(pad.out, [(0x10, vec![1, 1, 44])]);
    assert_eq!(pad.pad, [0, 6, 0]);
    assert_eq!(pad.software_pad, Some([1, 1, 44]));
    Ok(())
}

#[test]
fn selecting_off_explicitly_stops_a_manual_target_even_with_a_stale_off_preset() -> Result<()> {
    let mut off = Program::default_for(PAD);
    off.mode = Mode::Off;
    let (mut s, request, state) = board_with_pad(PAD, &[1], off, [0, 6, 0]);
    assert!(session::Rule::begin(&mut s, request)?.is_none());
    let pad = state.lock().unwrap();
    assert_eq!(pad.out, [(0x10, vec![0, 6, 0])]);
    Ok(())
}

#[test]
fn a_stale_firmware_preset_cannot_authorize_a_pad_edit() {
    let plan = Program::default_for(PAD);
    for unsupported in [false, true] {
        let (mut session, request, state) = board_with_pad(PAD, &[1], plan.clone(), [0, 4, 0]);
        let mut driver = hardware::Driver::new(1, request.start.unwrap().1[&1]);
        {
            let mut pad = state.lock().unwrap();
            pad.unsupported_pad_selector = unsupported;
            pad.stale = Some((0x90, vec![0, 4]));
            pad.pad = [0, 5, 0];
        }
        let link = &mut session.0.as_mut().unwrap().0;
        assert!(driver.apply(link, &plan, None).is_err());
        let pad = state.lock().unwrap();
        assert!(pad.out.is_empty());
        assert_eq!(pad.pad, [0, 5, 0]);
    }
}

#[test]
fn a_changed_preset_cannot_hide_a_different_software_target() {
    let plan = Program::default_for(PAD);
    let (mut session, request, state) = board_with_pad(PAD, &[1], plan.clone(), [0, 4, 0]);
    let mut driver = hardware::Driver::new(1, request.start.unwrap().1[&1]);
    {
        let mut pad = state.lock().unwrap();
        pad.stale = Some((0x90, vec![0, 3]));
        pad.software_pad = Some([1, 2, 54]);
    }
    let link = &mut session.0.as_mut().unwrap().0;
    assert!(driver.apply(link, &plan, None).is_err());
    let pad = state.lock().unwrap();
    assert!(pad.out.is_empty());
    assert_eq!(pad.software_pad, Some([1, 2, 54]));
}

#[test]
fn a_delayed_preset_reply_must_keep_both_pad_targets() -> Result<()> {
    let mut plan = Program::default_for(PAD);
    plan.mode = Mode::Auto;
    plan.index = 1;
    let (mut session, _, state) = board_with_pad(PAD, &[1], plan.clone(), [0, 3, 0]);
    {
        let mut pad = state.lock().unwrap();
        pad.software_pad = Some([1, 2, 54]);
        pad.delay = true;
    }
    let link = &mut session.0.as_mut().unwrap().0;
    let mut driver = hardware::Driver::new(1, read(link, 1)?);
    assert_eq!(
        driver.apply(link, &plan, None)?,
        Reading::PadTargets {
            firmware: [4, 0],
            software: [2, 54],
        }
    );
    assert_eq!(state.lock().unwrap().out, [(0x10, vec![0, 4, 0])]);
    Ok(())
}

#[test]
fn a_stale_manual_report_cannot_authorize_the_next_curve_step() -> Result<()> {
    let mut plan = Program::default_for(PAD);
    plan.mode = Mode::Curve;
    let (mut session, request, state) = board_with_pad(PAD, &[1], plan.clone(), [0, 3, 0]);
    let mut driver = hardware::Driver::new(1, request.start.unwrap().1[&1]);
    let link = &mut session.0.as_mut().unwrap().0;
    driver.apply(link, &plan, Some(1600))?;
    {
        let mut pad = state.lock().unwrap();
        assert_eq!(pad.pad, [1, plan.fixed, 32]);
        pad.stale = Some((0x90, pad.pad.to_vec()));
        pad.pad = [0, 5, 0];
    }
    assert!(driver.apply(link, &plan, Some(1800)).is_err());
    assert!(driver.restore(link).is_err());
    let pad = state.lock().unwrap();
    assert_eq!(pad.out, [(0x10, vec![1, plan.fixed, 32])]);
    assert_eq!(pad.pad, [0, 5, 0]);
    Ok(())
}

#[test]
fn one_stale_original_speed_cannot_end_a_pad_lease() -> Result<()> {
    let mut curve = Program::default_for(PAD);
    curve.mode = Mode::Curve;
    for (original, unsupported) in [([1, 0, 32], false), ([0, 0, 32], true)] {
        let (mut session, request, state) = board_with_pad(PAD, &[1], curve.clone(), original);
        state.lock().unwrap().unsupported_pad_selector = unsupported;
        let mut driver = hardware::Driver::new(1, request.start.unwrap().1[&1]);
        let link = &mut session.0.as_mut().unwrap().0;
        driver.apply(link, &curve, Some(1800))?;
        state.lock().unwrap().stale = Some((0x90, original.to_vec()));
        driver.restore(link)?;
        let pad = state.lock().unwrap();
        assert_eq!(pad.pad, original);
        assert_eq!(
            pad.out,
            [(0x10, vec![1, curve.fixed, 36]), (0x10, original.to_vec())]
        );
    }
    Ok(())
}

#[test]
fn lost_pad_reply_cannot_restore_over_a_new_preset_or_another_owner() {
    for (mode, target, external, software) in [
        (Mode::Auto, [0, 4, 0], [0, 5, 0], None),
        (Mode::Auto, [0, 4, 0], [0, 4, 0], Some([1, 2, 54])),
        (Mode::Fixed, [1, 1, 44], [0, 5, 0], None),
    ] {
        let mut plan = Program::default_for(PAD);
        plan.mode = mode;
        plan.index = 1;
        let (mut session, request, state) = board_with_pad(PAD, &[1], plan.clone(), [0, 3, 0]);
        let mut driver = hardware::Driver::new(1, request.start.unwrap().1[&1]);
        let link = &mut session.0.as_mut().unwrap().0;
        state.lock().unwrap().lose_mode_ack = true;
        assert!(driver.apply(link, &plan, None).is_err());
        {
            let mut pad = state.lock().unwrap();
            assert_eq!(pad.pad, target);
            pad.stale = Some((0x90, target.to_vec()));
            pad.pad = external;
            pad.software_pad = software;
        }
        assert!(driver.restore(link).is_err());
        let pad = state.lock().unwrap();
        assert_eq!(pad.out, [(0x10, target.to_vec())]);
        assert_eq!((pad.pad, pad.software_pad), (external, software));
    }
}

#[test]
fn a_stale_off_report_is_not_confirmation_or_permission_to_resend() {
    let (mut s, request, state) = board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 6, 0]);
    state.lock().unwrap().ignored = true;
    let Err(error) = session::Rule::begin(&mut s, request) else {
        panic!("The manual target was ignored")
    };
    assert!(error.to_string().contains("did not confirm"));
    assert_eq!(state.lock().unwrap().out, [(0x10, vec![1, 1, 44])]);
}

#[test]
fn pad_binds_the_first_verified_power_query_for_the_whole_edit() -> Result<()> {
    for legacy in [false, true] {
        for (mode, payload, checksum) in [
            (Mode::Off, [0, 6, 0], 0x18),
            (Mode::Fixed, [1, 2, 54], 0x2b),
            (Mode::Auto, [0, 4, 0], 0x1a),
        ] {
            let mut p = Program::default_for(PAD);
            p.mode = mode;
            p.fixed = 2;
            p.index = 1;
            let (mut session, request, state) = board(PAD, &[1], p);
            {
                let mut s = state.lock().unwrap();
                s.legacy_pad = legacy;
                s.pad_reports.clear();
            }
            assert!(session::Rule::begin(&mut session, request)?.is_none());
            let s = state.lock().unwrap();
            let tx = if legacy { 0x1f } else { 2 };
            let reports = &s.pad_reports[usize::from(legacy)..];
            assert!(reports.iter().all(|r| r.0 == tx));
            let index = reports.iter().position(|r| r.1 == 0x10).unwrap();
            assert_eq!(reports[index], (tx, 0x10, checksum));
            assert_eq!(reports[index - 1].1, 0xd7);
            assert_eq!(reports.last().unwrap().1, 0x90);
            assert_eq!(s.out, [(0x10, payload.to_vec())]);
            assert_eq!(s.pad, payload);
        }
    }
    Ok(())
}

#[test]
fn pad_does_not_switch_address_on_power_loss_or_after_a_set() {
    for power in [[0, 1], [1, 0], [255, 1]] {
        let (mut session, request, state) = board(PAD, &[1], Program::default_for(PAD));
        {
            let mut s = state.lock().unwrap();
            s.pad_reports.clear();
            s.drop_power = Some(power);
        }
        assert!(session::Rule::begin(&mut session, request).is_err());
        let s = state.lock().unwrap();
        assert!(s.out.is_empty());
        assert!(s.pad_reports.iter().all(|r| r.0 == 2));
    }
    let (mut session, request, state) =
        board_with_pad(PAD, &[1], Program::default_for(PAD), [0; 3]);
    state.lock().unwrap().fail_after_pad_set = true;
    assert!(session::Rule::begin(&mut session, request).is_err());
    let s = state.lock().unwrap();
    assert_eq!(s.out, [(0x10, vec![1, 1, 44])]);
    assert!(s.pad_reports.iter().all(|r| r.0 == 2));
}

#[test]
fn unknown_pad_lost_ack_reads_the_bound_pad_without_retry_or_rollback() {
    for legacy in [false, true] {
        for failed_read in [false, true] {
            let (mut session, request, state) =
                board_with_pad(PAD, &[1], Program::default_for(PAD), [0; 3]);
            {
                let mut s = state.lock().unwrap();
                s.legacy_pad = legacy;
                s.lose_mode_ack = true;
                s.fail_after_pad_set = failed_read;
            }
            let Err(error) = session::Rule::begin(&mut session, request) else {
                panic!("The missing acknowledgment must be reported")
            };
            let message = format!("{error:#}");
            assert!(message.contains("Lost cooling pad reply"));
            assert!(message.contains("cannot be restored"));
            let s = state.lock().unwrap();
            assert_eq!(s.out, [(0x10, vec![1, 1, 44])]);
            let set = s.pad_reports.iter().position(|r| r.1 == 0x10).unwrap();
            let tail = &s.pad_reports[set..];
            let tx = if legacy { 0x1f } else { 2 };
            assert!(tail.iter().all(|r| r.0 == tx));
            let commands: Vec<_> = tail.iter().map(|r| r.1).collect();
            if failed_read {
                assert_eq!(commands, [0x10, 0xb7]);
                assert!(message.contains("Power read failed after a pad change"));
            } else {
                assert_eq!(commands, [0x10, 0xb7, 0xd7, 0x90]);
                assert!(message.contains("Medium · Target 2200 RPM"));
            }
        }
    }
}

#[test]
fn short_off_and_preset_reports_work_before_and_after_a_fan_change() -> Result<()> {
    for (start, mode, expected) in [
        ([0, 6, 0], Mode::Fixed, [1, 1, 44]),
        ([0, 6, 0], Mode::Auto, [0, 4, 0]),
        ([1, 1, 44], Mode::Off, [0, 6, 0]),
        ([0, 5, 0], Mode::Off, [0, 6, 0]),
    ] {
        let mut plan = Program::default_for(PAD);
        plan.mode = mode;
        plan.index = 1;
        let (mut s, r, state) = board_with_pad(PAD, &[1], plan, start);
        state.lock().unwrap().short_pad = true;
        assert!(session::Rule::begin(&mut s, r)?.is_none());
        assert_eq!(state.lock().unwrap().out, [(0x10, expected.to_vec())]);
    }
    Ok(())
}

#[test]
fn lost_ack_after_short_off_restores_off_once_and_verifies_the_short_reply() {
    for legacy in [false, true] {
        let (mut session, request, state) =
            board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 6, 0]);
        {
            let mut s = state.lock().unwrap();
            s.short_pad = true;
            s.legacy_pad = legacy;
            s.lose_mode_ack = true;
        }
        let Err(error) = session::Rule::begin(&mut session, request) else {
            panic!("A lost acknowledgment must still be reported");
        };
        let message = format!("{error:#}");
        assert!(message.contains("Lost cooling pad reply"));
        assert!(!message.contains("cannot be restored"));
        let s = state.lock().unwrap();
        assert_eq!(s.out, [(0x10, vec![1, 1, 44]), (0x10, vec![0, 6, 0])]);
        assert_eq!(s.pad, [0, 6, 0]);
        let last = s.pad_reports.last().unwrap();
        assert_eq!((last.0, last.1), (if legacy { 0x1f } else { 2 }, 0x90));
    }
}

#[test]
fn two_bytes_cannot_confirm_a_fixed_target_or_an_unknown_owner_or_mode() {
    for reply in [
        vec![],
        vec![0],
        vec![1, 1],
        vec![0, 2],
        vec![2, 6],
        vec![0, 7],
        vec![0, 6, 0, 0],
    ] {
        let (mut s, r, state) = board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 6, 0]);
        state.lock().unwrap().stale = Some((0x90, reply));
        assert!(session::Rule::begin(&mut s, r).is_err());
        assert!(state.lock().unwrap().out.is_empty());
    }
}

#[test]
fn pad_presets_ignore_speed_and_off_can_be_reenabled() -> Result<()> {
    for mode in 3..=6 {
        let (mut s, r, v) = board_with_pad(PAD, &[1], Program::default_for(PAD), [0, mode, 255]);
        let prior = r.start.as_ref().unwrap().1[&1];
        assert_eq!(
            prior,
            Reading::Pad {
                software: false,
                mode,
                step: 0
            }
        );
        v.lock().unwrap().pad[2] = 64;
        assert!(session::Rule::begin(&mut s, r)?.is_none());
        assert_eq!(v.lock().unwrap().out, [(16, vec![1, 1, 44])]);
    }
    Ok(())
}

#[test]
fn unknown_pad_setting_requires_stable_power_and_a_direct_reviewed_target() -> Result<()> {
    for raw in [[0, 0, 0], [1, 1, 255], [0xff, 0xff, 0xff]] {
        for (mode, expected) in [
            (Mode::Off, [0, 6, 0]),
            (Mode::Auto, [0, 4, 0]),
            (Mode::Fixed, [1, 1, 44]),
            (Mode::Curve, [0; 3]),
        ] {
            let mut p = Program::default_for(PAD);
            p.mode = mode;
            p.index = 1;
            let (mut s, r, state) = board_with_pad(PAD, &[1], p, raw);
            assert!(r.confirmation().contains("cannot be restored"));
            let result = session::Rule::begin(&mut s, r);
            if mode == Mode::Curve {
                assert!(result.is_err());
                assert!(state.lock().unwrap().out.is_empty());
            } else {
                assert!(result?.is_none());
                assert_eq!(state.lock().unwrap().out, [(16, expected.to_vec())]);
            }
        }
    }
    Ok(())
}

#[test]
fn pad_never_writes_through_power_loss_or_an_external_change() {
    for power in [[0, 1], [1, 0], [1, 2], [1, 1]] {
        let (mut s, r, state) = board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 0, 0]);
        state.lock().unwrap().power = power;
        if power == [1, 1] {
            state.lock().unwrap().pad = [1, 1, 33];
        }
        assert!(session::Rule::begin(&mut s, r).is_err());
        let observed = state.lock().unwrap();
        assert!(observed.out.is_empty());
        assert!(observed.pad_reports.iter().all(|r| r.0 == 2));
    }
    let (mut s, r, state) = board_with_pad(PAD, &[1], Program::default_for(PAD), [0, 0, 0]);
    state.lock().unwrap().ignored = true;
    assert!(session::Rule::begin(&mut s, r).is_err());
    assert_eq!(state.lock().unwrap().out, [(16, vec![1, 1, 44])]);
}

#[test]
fn delayed_fan_readback_never_replays_a_write() -> Result<()> {
    for pid in [PAD, PWM, CORE] {
        let mut p = Program::default_for(pid);
        if pid == CORE {
            p.mode = Mode::Curve;
            p.source = Source::Chassis;
        } else {
            p.mode = Mode::Fixed;
        }
        let (mut s, r, state) = board(pid, &[1], p);
        state.lock().unwrap().delay = true;
        let active = session::Rule::begin(&mut s, r)?;
        assert_eq!(
            state.lock().unwrap().out.len(),
            if pid == PAD { 1 } else { 2 }
        );
        if let Some(rule) = active {
            rule.stop()?;
        }
    }
    Ok(())
}

#[test]
fn a_timed_out_fan_change_can_still_commit_after_a_stale_read() {
    for pid in [PAD, PWM, CORE] {
        let mut plan = Program::default_for(pid);
        let expected = match pid {
            PAD => {
                plan.mode = Mode::Off;
                [(16, vec![0, 6, 0]), (16, vec![1, 1, 44])]
            }
            PWM => {
                plan.mode = Mode::Fixed;
                [(2, vec![1, 5, 4, 0]), (2, vec![1, 5, 6, 0])]
            }
            _ => {
                plan.mode = Mode::Curve;
                plan.source = Source::Chassis;
                [(2, vec![0, 6, 1, 0, 0, 0]), (2, vec![0, 6, 0, 0, 0, 0])]
            }
        };
        let (mut session, request, shared) = board_with_pad(pid, &[1], plan, [1, 1, 44]);
        {
            let mut state = shared.lock().unwrap();
            state.delay = true;
            state.lose_mode_ack = true;
        }
        assert!(session::Rule::begin(&mut session, request).is_err());
        let state = shared.lock().unwrap();
        assert_eq!(state.out, expected, "{pid:04X}");
        assert_eq!(state.mode, [6; 8]);
        assert_eq!(state.manual, 0);
        assert_eq!(state.pad, [1, 1, 44]);
        assert!(state.stale.is_none());
    }
}

#[test]
fn a_refused_fan_write_cannot_claim_a_matching_external_change() {
    for (pid, op) in [(PAD, 16), (PWM, 2), (PWM, 13), (CORE, 2), (CORE, 1)] {
        for status in [0, 3, 5] {
            let mut plan = Program::default_for(pid);
            if pid == CORE {
                plan.mode = Mode::Curve;
                plan.source = Source::Chassis;
            } else {
                plan.mode = Mode::Fixed;
            }
            let (mut session, request, shared) = board(pid, &[1], plan);
            shared.lock().unwrap().denied = Some((op, status));
            let (start, _) =
                crate::link::observe_edit(|| session::Rule::begin(&mut session, request));
            assert!(start.is_err());
            let state = shared.lock().unwrap();
            assert!(state.denied.is_none());
            let before = usize::from(matches!(op, 1 | 13));
            assert_eq!(
                state.out.len(),
                before + usize::from(status != 0),
                "{pid:04X}, op {op}, status {status}: {:?}",
                state.out
            );
        }
    }
}

#[test]
fn mode_only_timeout_restores_without_sending_any_requested_speed() {
    for pid in [PWM, CORE] {
        let mut p = Program::default_for(pid);
        if pid == CORE {
            p.mode = Mode::Curve;
            p.source = Source::Chassis;
        } else {
            p.mode = Mode::Fixed;
        }
        let (mut s, r, v) = board(pid, &[1], p);
        v.lock().unwrap().lose_mode_ack = true;
        assert!(session::Rule::begin(&mut s, r).is_err());
        let state = v.lock().unwrap();
        assert_eq!(state.mode, [6; 8]);
        assert_eq!(state.manual, 0);
        assert_eq!(state.rpm, 1290);
        assert_eq!(state.level, [45; 8]);
        assert_eq!(state.out.iter().map(|v| v.0).collect::<Vec<_>>(), [2, 2]);
    }
}
