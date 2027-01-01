use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

mod selectors;

fn ac() -> Result<bool> {
    Ok(false)
}
fn dc() -> Result<bool> {
    Ok(true)
}
type Drift = fn(&mut Fans);
struct Fans {
    mode: [[u8; 2]; 2],
    speeds: [u8; 2],
    adapter: [u8; 2],
    negotiating: usize,
    during_negotiation: Option<Drift>,
    unsupported: Option<u8>,
    rejection_status: u8,
    refuse: Option<u8>,
    on_denial: Option<Drift>,
    lost_mode: bool,
    shared_mode: bool,
    shared_speed: bool,
    paired: bool,
    pending_mode: Option<[u8; 2]>,
    pending_target: Option<u8>,
    after_pending_selector: Option<Drift>,
    after_second_mode_read: Option<Drift>,
    delayed_mode: Option<[[u8; 2]; 2]>,
    lost_ack: usize,
    on_lost_ack: Option<Drift>,
    delayed: [Option<u8>; 2],
    slow_speed: bool,
    limits: [u8; 3],
    limits_after_mode: Option<[u8; 3]>,
    adapter_after_mode: Option<[u8; 2]>,
    adapter_after_manual_limits: Option<[u8; 2]>,
    after_target_pair: Option<Drift>,
    after_target_readback: Option<Drift>,
    override_mode: Option<[u8; 2]>,
    levels: [u8; 2],
    after_levels: Option<(u8, Drift)>,
    ids: Vec<u8>,
    writes: Vec<Vec<u8>>,
    fail: usize,
    reply: [u8; 90],
    power: u8,
    power_reads: usize,
    power_drift: Option<usize>,
    ignore_power: bool,
}
impl Default for Fans {
    fn default() -> Self {
        Self {
            mode: [[0, 0]; 2],
            speeds: [38, 39],
            adapter: [18, 14],
            negotiating: 0,
            during_negotiation: None,
            unsupported: None,
            rejection_status: 5,
            refuse: None,
            on_denial: None,
            lost_mode: false,
            shared_mode: false,
            shared_speed: false,
            paired: false,
            pending_mode: None,
            pending_target: None,
            after_pending_selector: None,
            after_second_mode_read: None,
            delayed_mode: None,
            lost_ack: 0,
            on_lost_ack: None,
            delayed: [None; 2],
            slow_speed: false,
            limits: [29, 40, 51],
            limits_after_mode: None,
            adapter_after_mode: None,
            adapter_after_manual_limits: None,
            after_target_pair: None,
            after_target_readback: None,
            override_mode: None,
            levels: [1, 1],
            after_levels: None,
            ids: vec![1, 2],
            writes: vec![],
            fail: 0,
            reply: [0; 90],
            power: 0,
            power_reads: 0,
            power_drift: None,
            ignore_power: false,
        }
    }
}
struct Ec(Rc<RefCell<Fans>>);
impl Transport for Ec {
    fn send_observed(&mut self, b: &[u8; 90], sent: &std::cell::Cell<bool>) -> Result<()> {
        if b[6] == 13 && Some(b[7]) == self.0.borrow().refuse {
            let mut ec = self.0.borrow_mut();
            if let Some(change) = ec.on_denial.take() {
                change(&mut ec);
            }
            bail!("Refused before forwarding");
        }
        sent.set(true);
        self.send(b)
    }
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut ec = self.0.borrow_mut();
        assert_eq!(b[1], 31);
        let mut idx = b[9].saturating_sub(1) as usize;
        if idx > 1 && b[6] == THERMAL && matches!(b[7], 1 | 2 | 0x81 | 0x82) {
            // The four-address fixture uses a single mirrored controller.
            assert!(ec.shared_mode && ec.shared_speed && ec.ids.contains(&b[9]));
            idx = 0;
        }
        let mut r = *b;
        if b[7] < 128 {
            ec.writes.push(b[8..8 + b[5] as usize].to_vec());
            if ec.writes.len() == ec.fail {
                bail!("Simulated failure");
            }
        }
        let unsupported = b[6] == 13 && Some(b[7]) == ec.unsupported;
        match (b[6], b[7], b[5]) {
            _ if unsupported => {
                if let Some(change) = ec.on_denial.take() {
                    change(&mut ec);
                }
                if ec.lost_mode {
                    ec.mode.fill([5, 0]);
                }
            }
            (7, 140, 2) if ec.negotiating != 0 => {
                ec.negotiating -= 1;
                if let Some(change) = ec.during_negotiation.take() {
                    change(&mut ec);
                }
                r[8..10].copy_from_slice(&[0, ec.adapter[1]]);
            }
            (7, 140, 2) => r[8..10].copy_from_slice(&ec.adapter),
            (7, 143, 1) => {
                ec.power_reads += 1;
                if ec.unsupported == Some(143) {
                    bail!("Power register unavailable");
                }
                if ec.power_drift == Some(ec.power_reads) {
                    ec.power ^= 8;
                }
                r[8] = ec.power;
            }
            (7, 15, 1) => {
                if !ec.ignore_power {
                    ec.power = b[8];
                }
            }
            (13, 128, 80) => {
                r[8] = ec.ids.len() as u8;
                r[9..9 + ec.ids.len()].copy_from_slice(&ec.ids);
            }
            (13, 129, 3) => {
                r[10] = ec.delayed[idx].take().unwrap_or(ec.speeds[idx]);
                // The final per-fan confirmation succeeds. A separate
                // controller changes one target before the full snapshot.
                if idx == 1
                    && ec.writes.last().is_some_and(|v| v.len() == 3 && v[1] == 2)
                    && let Some(change) = ec.after_target_pair.take()
                {
                    change(&mut ec);
                }
            }
            (13, 130, 4) => {
                let observed = if let Some(old) = ec.delayed_mode.take() {
                    old[idx]
                } else {
                    ec.mode[idx]
                };
                r[10..12].copy_from_slice(&observed);
                if idx == 1
                    && ec.writes.len() == 1
                    && let Some(change) = ec.after_second_mode_read.take()
                {
                    change(&mut ec);
                }
            }
            (13, 131, 12) => {
                [r[14], r[16], r[18]] = ec.limits;
                if ec.writes.last().is_some_and(|v| v.len() == 3 && v[1] == 2)
                    && let Some(change) = ec.after_target_readback.take()
                {
                    change(&mut ec);
                }
                if ec.mode[0][1] == 1
                    && let Some(rating) = ec.adapter_after_manual_limits.take()
                {
                    ec.adapter = rating;
                }
            }
            (13, 135, 3) => {
                r[10] = ec.levels[idx];
                if let Some((left, change)) = ec.after_levels.take() {
                    if left == 1 {
                        change(&mut ec);
                    } else {
                        ec.after_levels = Some((left - 1, change));
                    }
                }
            }
            (13, 136, 3) => r[10] = [32, 37][idx],
            (13, 2, 4) if ec.paired => {
                let requested = [b[10], b[11]];
                if idx == 0 {
                    ec.pending_mode = Some(requested);
                } else if ec.pending_mode.take() == Some(requested) {
                    ec.delayed_mode = Some(ec.mode);
                    ec.mode.fill(requested);
                    ec.pending_target = None;
                }
            }
            (13, 2, 4) if ec.shared_mode => ec.mode.fill([b[10], b[11]]),
            (13, 2, 4) => ec.mode[idx].copy_from_slice(&b[10..12]),
            (13, 1, 3) if ec.paired => {
                assert!(ec.mode.iter().all(|state| state[1] == 1));
                if idx == 0 {
                    ec.pending_target = Some(b[10]);
                } else if let Some(first) = ec.pending_target.take() {
                    ec.speeds = [first, b[10]];
                }
            }
            (13, 1, 3) => {
                assert_eq!(ec.mode[idx][1], 1);
                if ec.slow_speed {
                    ec.delayed[idx] = Some(ec.speeds[idx]);
                }
                if ec.shared_speed {
                    ec.speeds.fill(b[10]);
                } else {
                    ec.speeds[idx] = b[10];
                }
            }
            (13, 7, 3) => ec.levels[idx] = b[10],
            other => panic!("Unexpected transaction {other:?}"),
        }
        if ec.paired
            && matches!((b[6], b[7], idx), (13, 1 | 2, 0))
            && let Some(change) = ec.after_pending_selector.take()
        {
            change(&mut ec);
        }
        if (b[6], b[7], idx) == (13, 2, 1) {
            if let Some(limits) = ec.limits_after_mode.take() {
                ec.limits = limits;
            }
            if let Some(adapter) = ec.adapter_after_mode.take() {
                ec.adapter = adapter;
            }
            if let Some(other) = ec.override_mode.take() {
                ec.mode.fill(other);
            }
        }
        if b[7] < 128 && ec.lost_ack == ec.writes.len() {
            if let Some(change) = ec.on_lost_ack.take() {
                change(&mut ec);
            }
            bail!("Lost acknowledgement after submission");
        }
        r[0] = if unsupported { ec.rejection_status } else { 2 };
        r[88] = r[2..88].iter().fold(0, |v, x| v ^ x);
        ec.reply = r;
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.0.borrow().reply)
    }
}
fn mock() -> (Link, Rc<RefCell<Fans>>) {
    let ec = Rc::new(RefCell::new(Fans::default()));
    (
        Link {
            pid: 0x2c7,
            io: Box::new(Ec(ec.clone())),
        },
        ec,
    )
}
#[test]
fn source_and_mode_limits_are_per_device() {
    use crate::catalog::{Control, PRODUCTS};
    assert_eq!(MODES.len(), 41);
    for (&pid, list) in MODES.iter() {
        // All supported system configurations claim interface 2 on Windows.
        #[cfg(windows)]
        assert_eq!(PRODUCTS[&pid].interface, Some(2), "{pid:04X}");
        assert!(PRODUCTS[&pid].controls.contains(&Control::PerformanceMode));
        assert!(PRODUCTS[&pid].controls.contains(&Control::SystemFans));
        for battery in [false, true] {
            let mut seen = std::collections::HashSet::new();
            for m in list.iter().filter(|m| m.shown(battery)) {
                assert!(seen.insert(m.code(battery)), "{pid:04x} {}", m.name);
                assert_eq!(mode(pid, m.code(battery), battery).unwrap().name, m.name);
                assert!(!m.fixed || m.reference.valid());
                assert!(!m.levels || m.name == "Custom");
            }
            assert!(!seen.is_empty());
        }
    }
    assert_eq!(mode(569, 1, false).unwrap().name, "Creator");
    assert_eq!(mode(711, 6, true).unwrap().name, "Balanced");
    assert!(mode(711, 1, true).is_err());
}
#[test]
fn every_ac_and_battery_mode_round_trips_in_its_own_bank_only() -> Result<()> {
    use profile::Plan;
    let mut accepted = [0; 2];
    let mut alt_battery = 0;
    for (&pid, modes) in MODES.iter() {
        for m in modes {
            for battery in [false, true] {
                let mut plan = Plan::default();
                let bank = plan.at(battery);
                bank.mode = m.code;
                bank.settings.entry(m.code).or_default();
                let copy: Plan = serde_json::from_str(&serde_json::to_string(&plan)?)?;
                assert_eq!(copy, plan);
                if m.pad || !m.shown(battery) {
                    assert!(copy.validate(pid).is_err(), "{pid:04X} {}", m.name);
                    continue;
                }
                copy.validate(pid)?;
                accepted[usize::from(battery)] += 1;
                if battery && m.code(battery) != m.code {
                    alt_battery += 1;
                    assert_eq!((m.name, m.code(battery)), ("Balanced", 6));
                }
                let (mut link, ec) = mock();
                link.pid = pid;
                ec.borrow_mut().mode.fill([m.code(battery), 0]);
                let live = read_with(&mut link, if battery { dc } else { ac })?;
                assert_eq!(live.name(), m.name);
                assert_eq!(live.battery, battery);
                assert_eq!(Plan::new(pid, Some(live)).bank(battery).mode, m.code);
                assert!(copy.next_change(live)?.is_none());
                assert!(ec.borrow().writes.is_empty());
            }
        }
    }
    assert_eq!(accepted, [118, 51]);
    assert_eq!(alt_battery, 15);
    Ok(())
}

#[test]
fn fixed_speed_uses_firmware_limits_and_checks_each_fan() {
    let (mut l, ec) = mock();
    let old = read_with(&mut l, ac).unwrap();
    assert_eq!(
        current_rpm(&mut l).unwrap(),
        [3200, 3700, u16::MAX, u16::MAX]
    );
    let mut v = old;
    v.set_rpm(53);
    assert!(change_with(&mut l, ac, old, v).is_err());
    v.set_rpm(40);
    ec.borrow_mut().limits[2] = 49;
    assert!(change_with(&mut l, ac, old, v).is_err());
    assert!(ec.borrow().writes.is_empty());
    ec.borrow_mut().limits[2] = 51;
    change_with(&mut l, ac, old, v).unwrap();
    assert_eq!(
        ec.borrow().writes,
        [
            vec![1, 1, 0, 1],
            vec![1, 2, 0, 1],
            vec![1, 1, 40],
            vec![1, 2, 40]
        ]
    );
    assert_eq!(read_with(&mut l, ac).unwrap(), v);
    change_with(&mut l, ac, v, old).unwrap();
    assert_eq!(read_with(&mut l, ac).unwrap(), old);
}

#[test]
fn blade_16_uses_the_system_control_interface_and_display_card_across_generations() {
    use super::super::screen;
    for pid in [0x029f, 0x02b7, 0x02c6, 0x02e0] {
        let p = &crate::catalog::PRODUCTS[&pid];
        assert_eq!(p.interface, Some(if cfg!(windows) { 2 } else { 1 }));
        assert_eq!(screen::laptop_rate(pid), Some(screen::DISPLAY));
        assert_eq!(
            screen::handles(pid, screen::DISPLAY),
            !cfg!(target_os = "macos")
        );
        for control in [
            crate::catalog::Control::BladeBrightness,
            crate::catalog::Control::PerformanceMode,
            crate::catalog::Control::SystemFans,
            crate::catalog::Control::System(super::super::Field::Charge),
        ] {
            assert!(p.controls.contains(&control), "{pid:04X} {control:?}");
        }
    }
}

#[test]
fn blade_16_2026_performance_and_manual_speed_respect_the_reported_adapter() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    // RZ09-0581 reports 07/8C = 07 11 on 100 W USB-C and 11 11 on
    // the recommended 280 W adapter. Both appear plugged in to Windows.
    ec.borrow_mut().adapter = [7, 17];
    let limited = read_with(&mut link, ac)?;
    assert!(
        limited
            .display()
            .contains("Adapter 100 W, 280 W recommended")
    );
    let mut performance = limited;
    performance.select(2);
    assert!(change_with(&mut link, ac, limited, performance).is_err());
    let mut fixed = limited;
    fixed.set_rpm(42);
    assert!(change_with(&mut link, ac, limited, fixed).is_err());
    assert!(ec.borrow().writes.is_empty());

    ec.borrow_mut().adapter = [17, 17];
    let balanced = read_with(&mut link, ac)?;
    assert!(balanced.adapter_warning().is_none());
    assert!(
        balanced
            .display()
            .contains("AC · Adapter 280 W, 280 W recommended")
    );
    assert!(balanced.display().contains("Range 2900–5100 RPM"));
    let on_battery = read_with(&mut link, dc)?;
    assert!(on_battery.display().ends_with(" · Battery"));
    assert!(!on_battery.display().contains("Adapter"));
    assert!(!on_battery.display().contains("Range"));
    let mut next = balanced;
    next.select(2);
    change_with(&mut link, ac, balanced, next)?;
    let auto = read_with(&mut link, ac)?;
    assert_eq!(auto.name(), "Performance");
    let mut manual = auto;
    manual.set_rpm(42);
    change_with(&mut link, ac, auto, manual)?;
    assert_eq!(read_with(&mut link, ac)?, manual);
    assert_eq!(ec.borrow().mode, [[2, 1]; 2]);
    assert_eq!(ec.borrow().speeds, [42, 42]);
    assert!(manual.display().contains("Target 4200 RPM"));
    assert_eq!(current_rpm(&mut link)?[..2], [3200, 3700]);
    change_with(&mut link, ac, manual, auto)?;
    assert_eq!(read_with(&mut link, ac)?, auto);
    Ok(())
}

#[test]
fn blade_16_power_drop_during_fan_changes_cannot_confirm_a_performance_mode_or_send_speed()
-> Result<()> {
    // 07/8C changes from a 280 W adapter to 100 W USB-C. Windows still
    // reports AC throughout, including after the second 0D/02 reply.
    for (pid, code) in [(0x29f, 5), (0x2b7, 1), (0x2c6, 2), (0x2e0, 2)] {
        for manual in [false, true] {
            let (mut link, ec) = mock();
            link.pid = pid;
            ec.borrow_mut().adapter = [17, 17];
            let old = read_with(&mut link, ac)?;
            let mut new = old;
            if manual {
                new.set_rpm(42);
                ec.borrow_mut().adapter_after_manual_limits = Some([7, 17]);
            } else {
                new.select(code);
                ec.borrow_mut().adapter_after_mode = Some([7, 17]);
            }
            assert!(change_with(&mut link, ac, old, new).is_err(), "{pid:04X}");
            let state = ec.borrow();
            assert_eq!(state.adapter, [7, 17]);
            assert_eq!(state.mode, [[0, 0]; 2]);
            assert_eq!(state.speeds, [38, 39]);
            assert!(state.writes.iter().all(|v| v.len() == 4));
            assert_eq!(state.writes.len(), 4);
        }
    }
    Ok(())
}

// Synapse product 736 (6737.7e93248f27de95b7bfd0.js) dispatches a mode
// for each reported ID before the delayed speed calls. The order and
// payloads below are also recorded in OpenBlade's public RZ09-0581 BIOS
// 3.01 "performance-performance" and "fan-maximum-5400" traces. A staged
// commit and a stale first read simulate adverse timing, not a live test.
#[test]
fn blade_16_mode_and_manual_targets_wait_for_the_complete_pair() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    {
        let mut state = ec.borrow_mut();
        state.adapter = [17, 17];
        state.limits = [33, 43, 54];
        state.paired = true;
    }
    let balanced = read_with(&mut link, ac)?;
    let mut performance = balanced;
    performance.select(2);
    change_with(&mut link, ac, balanced, performance)?;
    let observed = read_with(&mut link, ac)?;
    assert_eq!(observed.name(), "Performance");
    let mut restore = observed;
    restore.select(0);
    change_with(&mut link, ac, observed, restore)?;
    let mut fixed = balanced;
    fixed.set_rpm(54);
    change_with(&mut link, ac, balanced, fixed)?;
    assert_eq!(read_with(&mut link, ac)?, fixed);
    change_with(&mut link, ac, fixed, balanced)?;
    assert_eq!(read_with(&mut link, ac)?, balanced);
    assert_eq!(
        ec.borrow().writes,
        [
            vec![1, 1, 2, 0],
            vec![1, 2, 2, 0],
            vec![1, 1, 0, 0],
            vec![1, 2, 0, 0],
            vec![1, 1, 0, 1],
            vec![1, 2, 0, 1],
            vec![1, 1, 54],
            vec![1, 2, 54],
            vec![1, 1, 0, 0],
            vec![1, 2, 0, 0],
        ]
    );
    Ok(())
}

#[test]
fn every_laptop_can_review_saved_fixed_speed_then_return_to_auto() -> Result<()> {
    for (&pid, modes) in MODES.iter() {
        let (mut l, ec) = mock();
        l.pid = pid;
        let mut tested = 0;
        for m in modes.iter().filter(|m| m.shown(false) && m.fixed && !m.pad) {
            let r = m.reference;
            ec.borrow_mut().limits = [r.min, r.default, r.max];
            ec.borrow_mut().mode = [[m.code(false), 0]; 2];
            let auto = read_with(&mut l, ac)?;
            let mut plan = profile::Plan::new(pid, Some(auto));
            let t = plan.plugged.settings.entry(m.code(false)).or_default();
            t.control = profile::Control::Fixed;
            t.fixed = Some(u16::from(r.default) * 100);
            plan.validate(pid)?;
            let requested = plan.next_change(auto)?.unwrap();
            assert_eq!(requested.target(), Some(r.default));
            change_with(&mut l, ac, auto, requested)?;
            let fixed = read_with(&mut l, ac)?;
            assert_eq!(fixed, requested, "{pid:04X} {}", m.name);
            assert!(plan.next_change(fixed)?.is_none());
            plan.plugged
                .settings
                .get_mut(&m.code(false))
                .unwrap()
                .control = profile::Control::Auto;
            change_with(&mut l, ac, fixed, plan.next_change(fixed)?.unwrap())?;
            assert_eq!(read_with(&mut l, ac)?, auto);
            tested += 1;
        }
        assert_ne!(tested, 0, "{pid:04X}");
    }
    Ok(())
}

#[test]
fn missing_mode_properties_only_disable_the_related_edits() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x029e;
    ec.borrow_mut().mode.fill([4, 0]); // Custom
    ec.borrow_mut().unsupported = Some(0x87);
    let custom = read_with(&mut link, ac)?;
    assert!(custom.levels.is_none());
    assert!(custom.display().contains("presets unavailable"));
    let mut cpu = custom;
    cpu.levels = Some([1, 1]);
    assert!(change_with(&mut link, ac, custom, cpu).is_err());
    assert!(ec.borrow().writes.is_empty());

    let mut balanced = custom;
    balanced.select(0);
    change_with(&mut link, ac, custom, balanced)?;
    let auto = read_with(&mut link, ac)?;
    assert_eq!(auto.limits.unwrap().default, 40);
    let mut manual = auto;
    manual.set_rpm(40);
    change_with(&mut link, ac, auto, manual)?;
    assert_eq!(ec.borrow().speeds, [40, 40]);

    ec.borrow_mut().unsupported = Some(0x83);
    let fixed = read_with(&mut link, ac)?;
    assert!(fixed.limits.is_none());
    assert!(fixed.display().contains("limits unavailable"));
    let mut next = fixed;
    next.set_rpm(42);
    let writes = ec.borrow().writes.len();
    assert!(change_with(&mut link, ac, fixed, next).is_err());
    assert_eq!(ec.borrow().writes.len(), writes);
    next.set_rpm(0);
    change_with(&mut link, ac, fixed, next)?;
    assert_eq!(ec.borrow().mode, [[0, 0]; 2]);

    ec.borrow_mut().lost_mode = true;
    assert!(read_with(&mut link, ac).is_err());
    Ok(())
}

#[test]
fn shared_mode_and_delayed_speed_are_verified_without_replaying_writes() -> Result<()> {
    let (mut l, ec) = mock();
    ec.borrow_mut().shared_mode = true;
    ec.borrow_mut().slow_speed = true;
    ec.borrow_mut().negotiating = 2;
    let old = read_with(&mut l, ac)?;
    assert!(old.adequate());
    let mut new = old;
    new.set_rpm(44);
    change_with(&mut l, ac, old, new)?;
    assert_eq!(
        ec.borrow().writes,
        [
            vec![1, 1, 0, 1],
            vec![1, 2, 0, 1],
            vec![1, 1, 44],
            vec![1, 2, 44]
        ]
    );
    change_with(&mut l, ac, new, old)?;
    let mut rule = session::Rule::new(l, ac, profile::Plan::default(), "Work".into(), old);
    rule.simulate_curve([35, 42])?;
    assert_eq!(ec.borrow().speeds, [35, 42]);
    rule.stop()?;
    assert_eq!(ec.borrow().mode, [[0, 0]; 2]);
    Ok(())
}

#[test]
fn a_saved_speed_waits_for_the_new_mode_and_live_bounds() -> Result<()> {
    let (mut l, ec) = mock();
    l.pid = 0x02c6;
    let old = read_with(&mut l, ac)?;
    let mut plan = profile::Plan::new(l.pid, Some(old));
    plan.plugged.mode = 5;
    plan.plugged.settings.insert(
        5,
        profile::Tuning {
            control: profile::Control::Fixed,
            fixed: Some(2800),
            ..Default::default()
        },
    );
    plan.validate(l.pid)?;
    let mode = plan.next_change(old)?.unwrap();
    assert_eq!(mode.code, 5);
    assert!(!mode.fixed());
    change_with(&mut l, ac, old, mode)?;
    assert!(plan.next_change(read_with(&mut l, ac)?).is_err());
    ec.borrow_mut().limits = [22, 30, 38];
    let now = read_with(&mut l, ac)?;
    assert_eq!(plan.next_change(now)?.unwrap().target(), Some(28));
    ec.borrow_mut().negotiating = 10;
    let low = read_with(&mut l, ac)?;
    assert!(!low.adequate());
    assert!(low.display().contains("Adapter rating unknown"));
    assert!(plan.next_change(low).is_err());
    assert_eq!(ec.borrow().writes.len(), 2);
    Ok(())
}
#[test]
fn rejected_speed_or_mode_restores_fans_individually() {
    for fail in [1, 2, 3, 4] {
        let (mut l, ec) = mock();
        let old = read_with(&mut l, ac).unwrap();
        let mut v = old;
        v.set_rpm(32);
        ec.borrow_mut().fail = fail;
        assert!(change_with(&mut l, ac, old, v).is_err());
        assert_eq!(read_with(&mut l, ac).unwrap(), old);
        if fail == 3 {
            assert_eq!(
                &ec.borrow().writes[3..],
                [vec![1, 1, 0, 0], vec![1, 2, 0, 0]]
            );
        }
    }
}

#[test]
fn a_lost_fan_ack_never_replays_a_write_and_restores_auto() -> Result<()> {
    let requested = [
        vec![1, 1, 0, 1],
        vec![1, 2, 0, 1],
        vec![1, 1, 42],
        vec![1, 2, 42],
    ];
    // A lost first selector on a mirrored pair is ambiguous (tested below).
    for (paired, mirrored, first) in [(false, false, 1), (true, false, 1), (false, true, 2)] {
        for lost in first..=4 {
            let (mut link, ec) = mock();
            link.pid = 0x02e0;
            ec.borrow_mut().paired = paired;
            ec.borrow_mut().shared_mode = mirrored;
            ec.borrow_mut().lost_ack = lost;
            let old = read_with(&mut link, ac)?;
            let mut manual = old;
            manual.set_rpm(42);
            assert!(change_with(&mut link, ac, old, manual).is_err());
            assert_eq!(read_with(&mut link, ac)?, old, "{paired} {mirrored} {lost}");
            let state = ec.borrow();
            assert_eq!(&state.writes[..lost], &requested[..lost]);
            let restore = &state.writes[lost..];
            assert!(restore.len() <= 2);
            for (i, command) in restore.iter().enumerate() {
                assert_eq!(command, &[1, i as u8 + 1, 0, 0]);
            }
        }
    }
    Ok(())
}

#[test]
fn a_lost_first_mode_reply_cannot_distinguish_mirroring_from_an_external_edit() -> Result<()> {
    for curve in [false, true] {
        for mirrored in [false, true] {
            let (mut link, ec) = mock();
            let old = read_with(&mut link, ac)?;
            ec.borrow_mut().shared_mode = mirrored;
            ec.borrow_mut().lost_ack = 1;
            if !mirrored {
                // Another editor selected manual control on the second fan.
                // Its reports are indistinguishable from the mirrored case.
                ec.borrow_mut().on_lost_ack = Some(|ec| ec.mode[1] = [0, 1]);
            }
            let error = if curve {
                let mut rule =
                    session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
                let error = rule.simulate_curve([42, 45]).unwrap_err();
                rule.stop()?;
                error
            } else {
                let mut manual = old;
                manual.set_rpm(42);
                change_with(&mut link, ac, old, manual).unwrap_err()
            };
            let message = format!("{error:#}");
            assert!(message.contains("Lost acknowledgement"), "{message}");
            assert!(
                message.contains(
                    "Check fan control immediately. Auto could not be confirmed for CPU, GPU"
                ),
                "{message}"
            );
            let state = ec.borrow();
            assert_eq!(state.writes, [vec![1, 1, 0, 1]]);
            assert_eq!(state.mode, [[0, 1]; 2]);
            assert_eq!(state.speeds, [38, 39]);
        }
    }
    Ok(())
}

#[test]
fn a_lost_second_mode_reply_releases_only_an_independent_fan() -> Result<()> {
    interrupted_manual_pair(false)
}

#[test]
fn a_lost_second_mode_reply_on_curve_start_releases_only_an_independent_fan() -> Result<()> {
    interrupted_manual_pair(true)
}

fn interrupted_manual_pair(curve: bool) -> Result<()> {
    for code in [0, 2] {
        for (paired, mirrored) in [(true, false), (false, true), (false, false)] {
            let (mut link, ec) = mock();
            {
                let mut state = ec.borrow_mut();
                state.mode.fill([code, 0]);
                state.paired = paired;
                state.shared_mode = mirrored;
                state.lost_ack = 2;
                // Another controller selects Silent on the GPU while the
                // second reply is lost. Never change its mode on rollback.
                state.on_lost_ack = Some(|ec| ec.mode[1] = [5, 0]);
            }
            let old = read_with(&mut link, ac)?;
            if curve {
                let mut rule =
                    session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
                assert!(rule.simulate_curve([42, 45]).is_err());
                rule.stop()?;
            } else {
                let mut manual = old;
                manual.set_rpm(42);
                assert!(change_with(&mut link, ac, old, manual).is_err());
            }
            let state = ec.borrow();
            let mut expected = vec![vec![1, 1, code, 1], vec![1, 2, code, 1]];
            if !paired && !mirrored {
                expected.push(vec![1, 1, code, 0]);
            }
            assert_eq!(state.writes, expected, "{code} {paired} {mirrored}");
            assert_eq!(state.mode, [[code, u8::from(paired || mirrored)], [5, 0]]);
            assert_eq!(state.speeds, [38, 39]);
        }
    }
    Ok(())
}

#[test]
fn a_lost_mode_ack_restores_both_fixed_speeds_after_checking_the_range() -> Result<()> {
    for mode in [0, 2] {
        let (mut link, ec) = mock();
        link.pid = 0x02e0;
        ec.borrow_mut().mode = [[0, 1]; 2];
        ec.borrow_mut().paired = true;
        ec.borrow_mut().lost_ack = 2;
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.select(mode);
        next.set_rpm(0);
        assert!(change_with(&mut link, ac, old, next).is_err());
        assert_eq!(read_with(&mut link, ac)?, old);
        let state = ec.borrow();
        assert_eq!(
            &state.writes[..2],
            [vec![1, 1, mode, 0], vec![1, 2, mode, 0]]
        );
        assert_eq!(
            &state.writes[state.writes.len() - 4..],
            [
                vec![1, 1, 0, 1],
                vec![1, 2, 0, 1],
                vec![1, 1, 38],
                vec![1, 2, 39]
            ]
        );
    }
    Ok(())
}

#[test]
fn automatic_cooling_stays_in_place_if_rollback_would_exceed_the_new_bounds() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    ec.borrow_mut().mode = [[0, 1]; 2];
    ec.borrow_mut().paired = true;
    ec.borrow_mut().lost_ack = 2;
    ec.borrow_mut().limits_after_mode = Some([20, 30, 35]);
    let old = read_with(&mut link, ac)?;
    let mut automatic = old;
    automatic.set_rpm(0);
    let error = change_with(&mut link, ac, old, automatic).unwrap_err();
    assert!(error.to_string().contains("restoration"));
    assert!(!read_with(&mut link, ac)?.fixed());
    assert_eq!(ec.borrow().writes, [vec![1, 1, 0, 0], vec![1, 2, 0, 0]]);
    Ok(())
}

#[test]
fn a_lost_first_speed_ack_can_be_followed_by_one_stale_target() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().mode = [[0, 1]; 2];
    ec.borrow_mut().slow_speed = true;
    ec.borrow_mut().lost_ack = 1;
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert!(change_with(&mut link, ac, old, next).is_err());
    assert_eq!(read_with(&mut link, ac)?, old);
    assert_eq!(ec.borrow().writes, [vec![1, 1, 42], vec![1, 1, 38]]);
    Ok(())
}

#[test]
fn a_failed_speed_restore_cannot_reset_another_manual_fan_through_a_mirrored_mode() -> Result<()> {
    for mirrored in [true, false] {
        let (mut link, ec) = mock();
        ec.borrow_mut().shared_mode = mirrored;
        ec.borrow_mut().mode = [[0, 1]; 2];
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(42);
        ec.borrow_mut().lost_ack = 1;
        ec.borrow_mut().on_lost_ack = Some(if mirrored {
            |ec| ec.speeds[1] = 33
        } else {
            // An independent second fan has already returned to Auto.
            |ec| ec.mode[1] = [0, 0]
        });
        ec.borrow_mut().fail = 2;
        let error = change_with(&mut link, ac, old, next).unwrap_err();
        assert!(error.to_string().contains("Could not confirm restoration"));
        let state = ec.borrow();
        assert_eq!(&state.writes[..2], [vec![1, 1, 42], vec![1, 1, 38]]);
        if mirrored {
            assert_eq!(state.writes.len(), 2);
            assert_eq!(state.mode, [[0, 1]; 2]);
            assert_eq!(state.speeds, [42, 33]);
        } else {
            assert_eq!(&state.writes[2..], [vec![1, 1, 0, 0]]);
            assert_eq!(state.mode, [[0, 0]; 2]);
        }
    }
    Ok(())
}

#[test]
fn a_lost_speed_recovery_ack_never_resets_a_restored_or_external_target() -> Result<()> {
    for external in [false, true] {
        let (mut link, ec) = mock();
        ec.borrow_mut().mode = [[0, 1]; 2];
        ec.borrow_mut().fail = 2;
        ec.borrow_mut().lost_ack = 3;
        if external {
            ec.borrow_mut().on_lost_ack = Some(|ec| ec.speeds[0] = 45);
        }
        let old = read_with(&mut link, ac)?;
        let mut next = old;
        next.set_rpm(42);
        let err = change_with(&mut link, ac, old, next).unwrap_err();
        let state = ec.borrow();
        assert_eq!(state.mode, [[0, 1]; 2]);
        assert_eq!(state.speeds, [if external { 45 } else { 38 }, 39]);
        assert_eq!(err.to_string().contains("restoration"), external);
        assert_eq!(
            state.writes,
            [vec![1, 1, 42], vec![1, 2, 42], vec![1, 1, 38]]
        );
    }
    Ok(())
}

#[test]
fn a_lost_first_speed_ack_does_not_claim_an_external_target() -> Result<()> {
    for curve in [false, true] {
        for external in [0, 1] {
            let (mut link, ec) = mock();
            let old = read_with(&mut link, ac)?;
            ec.borrow_mut().lost_ack = 3;
            ec.borrow_mut().on_lost_ack = Some(if external == 0 {
                |ec| ec.speeds[0] = 33
            } else {
                // This happens to match the second, still unsent target.
                |ec| ec.speeds[1] = 42
            });
            if curve {
                let mut rule =
                    session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
                assert!(rule.simulate_curve([42, 42]).is_err());
                rule.stop()?;
            } else {
                let mut next = old;
                next.set_rpm(42);
                assert!(change_with(&mut link, ac, old, next).is_err());
            }
            let state = ec.borrow();
            assert_eq!(state.mode[external], [0, 1]);
            assert_eq!(state.mode[1 - external], [0, 0]);
            assert_eq!(&state.writes[3..], [vec![1, 2 - external as u8, 0, 0]]);
        }
    }
    Ok(())
}

#[test]
fn refused_fan_writes_do_not_claim_a_matching_mode_or_target() -> Result<()> {
    for refused_locally in [false, true] {
        for op in [1, 2] {
            let (mut link, ec) = mock();
            let old = read_with(&mut link, ac)?;
            if refused_locally {
                ec.borrow_mut().refuse = Some(op);
            } else {
                ec.borrow_mut().unsupported = Some(op);
            }
            ec.borrow_mut().on_denial = Some(|ec| {
                ec.mode[0] = [0, 1];
                ec.speeds[0] = 42;
            });
            let mut next = old;
            next.set_rpm(42);
            let error = change_with(&mut link, ac, old, next).unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<crate::link::DeviceStatus>()
                    .and_then(|s| s.code_for(link.pid)),
                (!refused_locally).then_some(5),
                "op {op}, {error:#}"
            );
            let state = ec.borrow();
            assert_eq!(state.mode, [[0, 1], [0, 0]]);
            assert_eq!(state.speeds, [42, 39]);
            assert!(!state.writes.iter().any(|v| v == &[1, 1, 0, 0]));
        }
    }
    Ok(())
}

#[test]
fn only_a_matching_readback_after_a_timeout_allows_release_of_the_new_target() -> Result<()> {
    for (status, changed, release) in [
        (3, false, false),
        (4, false, true),
        (4, true, false),
        (5, false, false),
    ] {
        let (mut link, ec) = mock();
        let old = read_with(&mut link, ac)?;
        let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
        rule.simulate_curve([35, 42])?;
        ec.borrow_mut().unsupported = Some(1);
        ec.borrow_mut().rejection_status = status;
        ec.borrow_mut().on_denial = Some(if changed {
            |ec| ec.speeds[0] = 33
        } else {
            |ec| ec.speeds[0] = 40
        });
        let err = rule.simulate_curve([40, 45]).unwrap_err();
        assert_eq!(
            err.downcast_ref::<crate::link::DeviceStatus>()
                .and_then(|s| s.code_for(old.pid)),
            Some(status),
            "{err:#}"
        );
        rule.stop()?;
        let state = ec.borrow();
        assert_eq!(state.speeds, [if changed { 33 } else { 40 }, 42]);
        assert_eq!(state.mode, [[0, u8::from(!release)], [0, 0]]);
        assert_eq!(state.writes.len(), if release { 7 } else { 6 });
    }
    Ok(())
}

#[test]
fn a_coupled_mode_preserves_both_fans_if_one_target_changed() -> Result<()> {
    for paired in [true, false] {
        for (interrupted, stale) in [(true, false), (false, false), (false, true)] {
            let (mut link, ec) = mock();
            ec.borrow_mut().paired = paired;
            ec.borrow_mut().shared_mode = !paired;
            let old = read_with(&mut link, ac)?;
            if interrupted {
                ec.borrow_mut().lost_ack = 3;
                ec.borrow_mut().on_lost_ack = Some(|ec| ec.speeds[1] = 33);
                let mut next = old;
                next.set_rpm(42);
                assert!(change_with(&mut link, ac, old, next).is_err());
                assert_eq!(ec.borrow().writes.len(), 3);
            } else {
                let mut rule =
                    session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
                rule.simulate_curve([35, 42])?;
                rule.simulate_curve([40, 45])?;
                ec.borrow_mut().speeds[1] = 33;
                if stale {
                    ec.borrow_mut().delayed[1] = Some(45);
                }
                assert!(rule.stop().is_err());
                assert_eq!(ec.borrow().writes.len(), 6);
            }
            assert_eq!(ec.borrow().mode, [[0, 1]; 2]);
            assert_eq!(ec.borrow().speeds[1], 33);
        }
    }
    Ok(())
}

#[test]
fn unplugging_a_mirrored_pair_accepts_the_submitted_battery_mode() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().shared_mode = true;
    let old = read_with(&mut link, ac)?;
    let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
    rule.simulate_curve([35, 42])?;
    rule.switch_supply(dc)?;
    rule.stop()?;
    let state = ec.borrow();
    assert_eq!(state.mode, [[6, 0]; 2]);
    assert_eq!(&state.writes[4..], [vec![1, 1, 6, 0]]);
    Ok(())
}

#[test]
fn unplugging_after_firmware_already_selected_auto_keeps_following_power() -> Result<()> {
    for paired in [false, true] {
        for automatic in [6, 3] {
            let (mut link, ec) = mock();
            link.pid = 0x02e1;
            ec.borrow_mut().shared_mode = !paired;
            ec.borrow_mut().paired = paired;
            let old = read_with(&mut link, ac)?;
            let mut plan = profile::Plan::default();
            plan.battery.mode = if automatic == 6 { 0 } else { 3 };
            let mut rule = session::Rule::new(link, ac, plan, "Work".into(), old);
            rule.simulate_curve([35, 42])?;
            ec.borrow_mut().mode.fill([automatic, 0]);
            rule.switch_supply(dc)?;
            assert!(rule.status().setting.battery);
            assert_eq!(rule.status().setting.code, automatic);
            assert_eq!(ec.borrow().writes.len(), 4);
            rule.switch_supply(ac)?;
            rule.stop()?;
            assert_eq!(ec.borrow().mode, [[0, 0]; 2]);
        }
    }
    Ok(())
}

#[test]
fn a_partial_automatic_power_transition_does_not_release_a_mirrored_manual_peer() -> Result<()> {
    for first in [0, 1] {
        let (mut link, ec) = mock();
        ec.borrow_mut().shared_mode = true;
        let old = read_with(&mut link, ac)?;
        let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
        rule.simulate_curve([35, 42])?;
        ec.borrow_mut().mode[first] = [6, 0];
        assert!(rule.switch_supply(dc).is_err());
        rule.stop()?;
        assert_eq!(ec.borrow().writes.len(), 4);
        assert_eq!(ec.borrow().mode[1 - first], [0, 1]);
    }
    Ok(())
}

#[test]
fn a_mirrored_mode_cannot_be_reset_through_the_peer_after_a_late_target_change() -> Result<()> {
    let (mut link, ec) = mock();
    ec.borrow_mut().shared_mode = true;
    let old = read_with(&mut link, ac)?;
    let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
    rule.simulate_curve([35, 42])?;
    ec.borrow_mut().after_target_pair = Some(|ec| ec.speeds[0] = 33);
    assert!(rule.stop().is_err());
    let state = ec.borrow();
    assert_eq!(state.speeds, [33, 42]);
    assert_eq!(state.mode, [[0, 1]; 2]);
    assert_eq!(state.writes.len(), 4);
    Ok(())
}

#[test]
fn an_external_target_after_both_confirmations_survives_initial_rollback() -> Result<()> {
    for curve in [false, true] {
        let (mut link, ec) = mock();
        let old = read_with(&mut link, ac)?;
        ec.borrow_mut().after_target_pair = Some(|ec| ec.speeds[0] = 33);
        if curve {
            let mut rule =
                session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
            assert!(rule.simulate_curve([42, 42]).is_err());
            rule.stop()?;
        } else {
            let mut next = old;
            next.set_rpm(42);
            assert!(change_with(&mut link, ac, old, next).is_err());
        }
        let state = ec.borrow();
        assert_eq!(state.speeds, [33, 42]);
        assert_eq!(state.mode, [[0, 1], [0, 0]]);
        assert_eq!(&state.writes[4..], [vec![1, 2, 0, 0]]);
    }
    Ok(())
}

#[test]
fn a_confirmed_curve_sample_relinquishes_the_previous_target() -> Result<()> {
    let (mut link, ec) = mock();
    let old = read_with(&mut link, ac)?;
    let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
    rule.simulate_curve([35, 42])?;
    ec.borrow_mut().writes.clear();
    ec.borrow_mut().after_target_pair = Some(|ec| ec.speeds[0] = 35);
    assert!(rule.simulate_curve([40, 45]).is_err());
    rule.stop()?;
    let state = ec.borrow();
    assert_eq!(state.speeds, [35, 45]);
    assert_eq!(state.mode, [[0, 1], [0, 0]]);
    assert_eq!(&state.writes[2..], [vec![1, 2, 0, 0]]);
    Ok(())
}

#[test]
fn a_lost_final_speed_ack_restores_the_verified_manual_pair() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    ec.borrow_mut().mode = [[0, 1]; 2];
    ec.borrow_mut().paired = true;
    ec.borrow_mut().lost_ack = 2;
    let old = read_with(&mut link, ac)?;
    let mut next = old;
    next.set_rpm(42);
    assert!(change_with(&mut link, ac, old, next).is_err());
    assert_eq!(read_with(&mut link, ac)?, old);
    assert_eq!(
        ec.borrow().writes,
        [
            vec![1, 1, 42],
            vec![1, 2, 42],
            vec![1, 1, 38],
            vec![1, 2, 39]
        ]
    );
    Ok(())
}

#[test]
fn a_changed_range_adapter_or_mode_blocks_all_manual_targets() -> Result<()> {
    for change in 0..3 {
        let (mut link, ec) = mock();
        link.pid = 0x02e0;
        match change {
            0 => ec.borrow_mut().limits_after_mode = Some([22, 30, 38]),
            1 => ec.borrow_mut().adapter_after_mode = Some([7, 17]),
            _ => ec.borrow_mut().override_mode = Some([4, 1]),
        }
        let old = read_with(&mut link, ac)?;
        let mut manual = old;
        manual.set_rpm(42);
        let result = change_with(&mut link, ac, old, manual).unwrap_err();
        let state = ec.borrow();
        assert!(state.writes.iter().all(|v| v.len() == 4));
        if change == 2 {
            // A different preset may have been selected in another program.
            assert_eq!(state.writes.len(), 2);
            assert_eq!(state.mode, [[4, 1]; 2]);
            assert!(result.to_string().contains("Could not confirm restoration"));
        } else {
            assert_eq!(state.mode, [[0, 0]; 2]);
        }
    }
    Ok(())
}

#[test]
fn a_curve_sets_distinct_targets_and_releases_the_pair_together() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02e0;
    ec.borrow_mut().paired = true;
    let old = read_with(&mut link, ac)?;
    let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
    rule.simulate_curve([42, 45])?;
    assert_eq!(ec.borrow().speeds, [42, 45]);
    rule.simulate_curve([42, 47])?;
    assert_eq!(ec.borrow().speeds, [42, 47]);
    assert_eq!(&ec.borrow().writes[4..], [vec![1, 1, 42], vec![1, 2, 47]]);
    rule.simulate_curve([42, 47])?;
    assert_eq!(ec.borrow().writes.len(), 6);
    rule.stop()?;
    let state = ec.borrow();
    assert_eq!(state.mode, [[0, 0]; 2]);
    assert_eq!(&state.writes[6..], [vec![1, 1, 0, 0], vec![1, 2, 0, 0]]);
    Ok(())
}

#[test]
fn an_interrupted_curve_hands_back_the_previous_and_new_targets() -> Result<()> {
    for (paired, mirrored, first) in [(false, false, 1), (true, false, 1), (false, true, 2)] {
        for lost in first..=6 {
            let (mut link, ec) = mock();
            link.pid = 0x02e0;
            ec.borrow_mut().paired = paired;
            ec.borrow_mut().shared_mode = mirrored;
            ec.borrow_mut().lost_ack = lost;
            let old = read_with(&mut link, ac)?;
            let mut rule =
                session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), old);
            let result = rule
                .simulate_curve([42, 45])
                .and_then(|()| rule.simulate_curve([44, 46]));
            assert!(result.is_err());
            assert_eq!(ec.borrow().mode, [[0, 0]; 2], "{paired} {mirrored} {lost}");
            let writes = ec.borrow().writes.len();
            rule.stop()?;
            assert_eq!(ec.borrow().writes.len(), writes);
        }
    }
    Ok(())
}
#[test]
fn declines_an_unknown_fan_an_undersized_adapter_or_a_different_power_source() {
    let (mut l, ec) = mock();
    ec.borrow_mut().mode[0] = [0, 2];
    assert!(
        read_with(&mut l, ac)
            .unwrap_err()
            .to_string()
            .contains("forcing automatic")
    );
    ec.borrow_mut().mode[0] = [0, 0];
    ec.borrow_mut().ids = vec![2, 2];
    assert!(read_with(&mut l, ac).is_err());
    ec.borrow_mut().ids = vec![1, 2];
    ec.borrow_mut().adapter = [17, 15]; // 280W, 310W. Enumeration order is not wattage.
    let old = read_with(&mut l, ac).unwrap();
    assert!(!old.adequate());
    assert!(old.display().contains("Adapter 280 W, 310 W recommended"));
    let mut v = old;
    v.select(1);
    assert!(change_with(&mut l, ac, old, v).is_err());
    ec.borrow_mut().mode = [[6, 0]; 2];
    l.pid = 0x02e1;
    let on_dc = read_with(&mut l, dc).unwrap();
    let mut saver = on_dc;
    saver.select(3);
    assert!(change_with(&mut l, ac, on_dc, saver).is_err());
    assert!(ec.borrow().writes.is_empty());
    change_with(&mut l, dc, on_dc, saver).unwrap();
    assert_eq!(read_with(&mut l, dc).unwrap(), saver);
}
#[test]
fn custom_validates_single_high_and_max_at_every_step_in_both_directions() -> Result<()> {
    // Some Custom selectors restrict one processor while the other is
    // High. Older ones allow High/High. Max is a fourth level on two.
    for pid in [
        0x02c5, 0x02c6, 0x02e0, 0x0234, 0x0245, 0x024c, 0x02c7, 0x02e1,
    ] {
        let single = matches!(pid, 0x02c5 | 0x02c6 | 0x02e0);
        let width = if matches!(pid, 0x02c7 | 0x02e1) { 4 } else { 3 };
        let m = mode(pid, 4, false)?;
        assert!(!m.shown(true));
        for i in 0..2 {
            assert_eq!(
                m.level_names(i),
                &["Low", "Medium", "High", "Max"][..usize::from(width)]
            );
        }
        assert!(m.level_names(2).is_empty());
        for source in 0..width * width {
            for target in 0..width * width {
                let (mut link, ec) = mock();
                link.pid = pid;
                ec.borrow_mut().mode.fill([4, 0]);
                let initial = [source / width, source % width];
                let goal = [target / width, target % width];
                ec.borrow_mut().levels = initial;
                let live = read_with(&mut link, ac)?;
                let mut plan = profile::Plan::new(pid, Some(live));
                plan.validate(pid)?;
                plan.plugged.settings.get_mut(&4).unwrap().levels = Some(goal);
                if single && goal == [2, 2] {
                    assert!(plan.validate(pid).is_err());
                    assert!(plan.next_change(live).is_err());
                    let next = Setting {
                        levels: Some(goal),
                        ..live
                    };
                    assert!(change_with(&mut link, ac, live, next).is_err());
                    let mut rule = session::Rule::new(link, ac, plan, "Test".into(), live);
                    assert!(rule.select().is_err());
                    assert!(ec.borrow().writes.is_empty());
                    continue;
                }
                let mut reviewed = live;
                let mut expected = vec![];
                for _ in 0..2 {
                    let Some(next) = plan.next_change(reviewed)? else {
                        break;
                    };
                    let pair = next.levels.unwrap();
                    if single {
                        assert_ne!(pair, [2, 2]);
                    }
                    let idx = usize::from(pair[0] == reviewed.levels.unwrap()[0]);
                    expected.push(vec![1, idx as u8 + 1, pair[idx]]);
                    reviewed = next;
                }
                assert_eq!(reviewed.levels, Some(goal));
                assert_eq!(plan.next_change(reviewed)?, None);
                let mut rule = session::Rule::new(link, ac, plan, "Test".into(), live);
                rule.select()?;
                assert_eq!(ec.borrow().writes, expected);
                assert_eq!(ec.borrow().levels, goal);
            }
        }
    }
    Ok(())
}

#[test]
fn custom_rechecks_the_other_level_last_after_slow_adapter_or_firmware_checks() -> Result<()> {
    // The first two level reads still match the reviewed pair. Simulate
    // another controller changing the board before our edit is sent.
    let faults: [(u16, usize, u8, Drift); 7] = [
        (0x02c5, 0, 3, |ec| ec.levels[1] = 2),
        (0x02c6, 1, 3, |ec| ec.levels[0] = 2),
        (0x02e0, 0, 2, |ec| ec.mode.fill([0, 0])),
        (0x02b7, 0, 2, |ec| ec.power |= MAX_FAN),
        (0x02c7, 1, 2, |ec| ec.levels[1] = 4),
        (0x02e1, 0, 2, |ec| ec.ids.swap(0, 1)),
        (0x0245, 1, 2, |ec| ec.unsupported = Some(0x87)),
    ];
    for (pid, edited, reads, change) in faults {
        let (mut link, ec) = mock();
        link.pid = pid;
        ec.borrow_mut().mode.fill([4, 0]);
        let old = read_with(&mut link, ac)?;
        let mut new = old;
        new.levels.as_mut().unwrap()[edited] = 2;
        old.validate_change(new)?;
        ec.borrow_mut().after_levels = Some((reads, change));
        assert!(change_with(&mut link, ac, old, new).is_err(), "{pid:04X}");
        assert!(ec.borrow().after_levels.is_none());
        assert!(ec.borrow().writes.is_empty(), "{pid:04X}");
    }
    Ok(())
}

#[test]
fn single_high_stops_before_a_raise_if_the_lower_level_is_uncertain() -> Result<()> {
    for fault in [0, 1, 2] {
        let (mut link, ec) = mock();
        link.pid = 0x02c6;
        ec.borrow_mut().mode.fill([4, 0]);
        ec.borrow_mut().levels = [1, 2];
        let live = read_with(&mut link, ac)?;
        let mut plan = profile::Plan::new(link.pid, Some(live));
        plan.plugged.settings.get_mut(&4).unwrap().levels = Some([2, 1]);
        match fault {
            0 => ec.borrow_mut().unsupported = Some(0x87),
            1 => ec.borrow_mut().fail = 1,
            _ => ec.borrow_mut().lost_ack = 1,
        }
        let mut rule = session::Rule::new(link, ac, plan, "Test".into(), live);
        assert!(rule.select().is_err());
        assert_eq!(
            ec.borrow().writes,
            [vec![1, 2, 1]][..usize::from(fault != 0)]
        );
    }
    Ok(())
}

#[test]
fn custom_legacy_profiles_never_guess_the_new_processors_or_unreadable_levels() -> Result<()> {
    for pid in [0x0234, 0x0245, 0x024c, 0x02c7, 0x02e1] {
        let (mut link, ec) = mock();
        link.pid = pid;
        ec.borrow_mut().mode.fill([4, 0]);
        ec.borrow_mut().levels = [0, 2];
        let current = read_with(&mut link, ac)?;
        let mut old: profile::Plan = serde_json::from_str(
            r#"{
            "plugged":{"mode":4,"settings":{"4":{"control":"Auto"}}},
            "battery":{"mode":0,"settings":{}}
        }"#,
        )?;
        assert!(old.next_change(current)?.is_none());
        let limit = if matches!(pid, 0x02c7 | 0x02e1) { 3 } else { 2 };
        old.plugged.settings.get_mut(&4).unwrap().levels = Some([limit, limit]);
        let selected = old.next_change(current)?.unwrap();
        assert_eq!(selected.levels, Some([limit, 2]));
        assert!(change_with(&mut link, dc, current, selected).is_err());
        ec.borrow_mut().unsupported = Some(0x87);
        assert!(change_with(&mut link, ac, current, selected).is_err());
        let unread = read_with(&mut link, ac)?;
        assert!(unread.levels.is_none());
        assert!(old.next_change(unread).is_err());
        assert!(ec.borrow().writes.is_empty());
        ec.borrow_mut().unsupported = None;
        ec.borrow_mut().lost_ack = 1;
        assert!(change_with(&mut link, ac, current, selected).is_err());
        assert!(change_with(&mut link, ac, current, selected).is_err());
        assert_eq!(ec.borrow().writes, [vec![1, 1, limit]]);
        let observed = read_with(&mut link, ac)?;
        assert_eq!(observed, selected);
        old.plugged.mode = 0;
        let balanced = old.next_change(observed)?.unwrap();
        assert!(balanced.levels.is_none());
        change_with(&mut link, ac, observed, balanced)?;
        let fresh = read_with(&mut link, ac)?;
        assert!(old.next_change(fresh)?.is_none());
        old.plugged.mode = 4;
        let custom = old.next_change(fresh)?.unwrap();
        assert!(custom.levels.is_none());
        change_with(&mut link, ac, fresh, custom)?;
        let restored = read_with(&mut link, ac)?;
        assert_eq!(restored, selected);
        if limit == 3 {
            assert!(restored.display().contains("CPU Max / GPU High"));
            let next = old.next_change(restored)?.unwrap();
            assert!(next.display().contains("CPU Max / GPU Max"));
            change_with(&mut link, ac, restored, next)?;
            assert_eq!(read_with(&mut link, ac)?, next);
        }
    }
    Ok(())
}

#[test]
fn custom_cpu_boost_is_a_model_specific_ac_preset() -> Result<()> {
    // Synapse's plugged-in selector: isCPUBoost with a Boost option,
    // or 026E's specificCustomModeValue slider with CPU max 3. The
    // 024B/024D toggles, 0256 default slider, unsupportedCpuBoostOption
    // and newer Max buttons do not select this preset.
    for (&pid, modes) in MODES.iter() {
        for m in modes {
            let supported = m.code == 4
                && matches!(pid, 0x0253 | 0x026d | 0x026e | 0x0270 | 0x0276 | 0x0279 |
                    0x028a..=0x028c | 0x029d..=0x02a0 | 0x02b6..=0x02b8);
            let max = m.code == 4 && matches!(pid, 0x02c7 | 0x02e1);
            assert_eq!(
                m.allows_levels([3, 2]),
                supported || max,
                "{pid:04X} {}",
                m.name
            );
            assert_eq!(m.allows_levels([2, 3]), max);
            assert_eq!(m.allows_levels([3, 3]), max);
            assert_eq!(m.level_names(0).get(3) == Some(&"Boost"), supported);
            assert_eq!(m.level_names(1).get(3) == Some(&"Max"), max);
            assert!(!m.allows_levels([4, 1]));
            if !supported {
                continue;
            }
            assert!(!m.shown(true) && m.adapter && !m.pad);
            let (mut link, ec) = mock();
            link.pid = pid;
            ec.borrow_mut().mode.fill([4, 0]);
            ec.borrow_mut().levels = [2, 2];
            let old = read_with(&mut link, ac)?;
            let mut boost = old;
            boost.levels = Some([3, 2]);
            change_with(&mut link, ac, old, boost)?;
            let now = read_with(&mut link, ac)?;
            assert_eq!(now, boost);
            assert!(now.display().contains("CPU Boost / GPU High"));
            let plan = profile::Plan::new(pid, Some(now));
            plan.validate(pid)?;
            assert_eq!(plan.plugged.tuning().levels, Some([3, 2]));
            assert!(plan.next_change(now)?.is_none());
            assert_eq!(plan.next_change(old)?, Some(boost));
            let mut lower_gpu = boost;
            lower_gpu.levels = Some([3, 1]);
            change_with(&mut link, ac, now, lower_gpu)?;
            change_with(&mut link, ac, lower_gpu, boost)?;
            change_with(&mut link, ac, boost, old)?;
            assert_eq!(read_with(&mut link, ac)?, old);
            assert_eq!(
                ec.borrow().writes,
                [vec![1, 1, 3], vec![1, 2, 1], vec![1, 2, 2], vec![1, 1, 2]]
            );
        }
    }
    Ok(())
}

#[test]
fn custom_cpu_boost_requires_fresh_supported_levels_and_power() -> Result<()> {
    for pid in [0x024b, 0x0256, 0x02b7, 0x02c6, 0x02c7, 0x02e0] {
        let (mut link, ec) = mock();
        link.pid = pid;
        ec.borrow_mut().mode.fill([4, 0]);
        let old = read_with(&mut link, ac)?;
        for levels in [[3, 1], [1, 3], [4, 1], [3, 2]] {
            if (pid == 0x02b7 && levels == [3, 1])
                || pid == 0x02c7 && matches!(levels, [3, 1] | [1, 3])
            {
                continue;
            }
            let new = Setting {
                levels: Some(levels),
                ..old
            };
            assert!(change_with(&mut link, ac, old, new).is_err());
        }
        ec.borrow_mut().levels = [4, 1];
        let external = read_with(&mut link, ac)?;
        assert!(!external.display().contains("Boost"));
        assert!(
            profile::Plan::new(pid, Some(external))
                .plugged
                .tuning()
                .levels
                .is_none()
        );
        assert!(change_with(&mut link, ac, external, old).is_err());
        assert!(ec.borrow().writes.is_empty());
    }
    let (mut link, ec) = mock();
    link.pid = 0x02b7;
    ec.borrow_mut().mode.fill([4, 0]);
    let old = read_with(&mut link, ac)?;
    let boost = Setting {
        levels: Some([3, 1]),
        ..old
    };
    assert!(change_with(&mut link, dc, old, boost).is_err());
    ec.borrow_mut().levels = [2, 1];
    assert!(change_with(&mut link, ac, old, boost).is_err());
    ec.borrow_mut().levels = [1, 1];
    for (rating, max_fan, unavailable) in [(7, 0, None), (18, MAX_FAN, None), (18, 0, Some(143))] {
        ec.borrow_mut().adapter[0] = rating;
        ec.borrow_mut().power = max_fan;
        ec.borrow_mut().unsupported = unavailable;
        let changed = read_with(&mut link, ac)?;
        let mut target = changed;
        target.levels = boost.levels;
        assert!(change_with(&mut link, ac, changed, target).is_err());
    }
    assert!(ec.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn outside_power_overrides_are_never_migrated_selected_or_replayed() -> Result<()> {
    let mut count = 0;
    for (&pid, modes) in MODES.iter() {
        let Some(m) = modes.iter().find(|m| m.levels) else {
            continue;
        };
        count += 1;
        for pair in [[4, 1], [1, 4], [255, 255]] {
            let (mut link, ec) = mock();
            link.pid = pid;
            ec.borrow_mut().mode.fill([m.code(false), 0]);
            ec.borrow_mut().levels = pair;
            let current = read_with(&mut link, ac)?;
            assert!(!m.standard_levels(pair));
            let mut plan = profile::Plan::new(pid, Some(current));
            assert_eq!(plan.plugged.tuning().levels, None);
            assert!(plan.next_change(current)?.is_none());
            plan.plugged
                .settings
                .get_mut(&m.code(false))
                .unwrap()
                .levels = Some(pair);
            assert!(plan.validate(pid).is_err());
            plan.plugged
                .settings
                .get_mut(&m.code(false))
                .unwrap()
                .levels = Some([1, 1]);
            assert!(plan.next_change(current).is_err());
            let mut rule = session::Rule::new(link, ac, plan, "Test".into(), current);
            assert!(rule.select().is_err());
            assert!(ec.borrow().writes.is_empty());
        }
    }
    assert_eq!(count, 27);
    Ok(())
}

#[test]
fn unconfirmed_cpu_boost_is_never_replayed() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x02b7;
    ec.borrow_mut().mode.fill([4, 0]);
    let old = read_with(&mut link, ac)?;
    let boost = Setting {
        levels: Some([3, 1]),
        ..old
    };
    ec.borrow_mut().lost_ack = 1;
    assert!(change_with(&mut link, ac, old, boost).is_err());
    assert_eq!(read_with(&mut link, ac)?, boost);
    assert!(change_with(&mut link, ac, old, boost).is_err());
    assert_eq!(ec.borrow().writes, [vec![1, 1, 3]]);
    Ok(())
}

#[test]
fn custom_cpu_and_gpu_presets_preserve_each_other_and_do_not_program_the_fans() {
    let (mut l, ec) = mock();
    let first = read_with(&mut l, ac).unwrap();
    let mut custom = first;
    custom.select(4);
    change_with(&mut l, ac, first, custom).unwrap();
    let old = read_with(&mut l, ac).unwrap();
    let mut new = old;
    new.levels = Some([2, 2]);
    assert!(change_with(&mut l, ac, old, new).is_err());
    new.levels = Some([4, 1]);
    assert!(change_with(&mut l, ac, old, new).is_err());
    new.levels = Some([1, 2]);
    change_with(&mut l, ac, old, new).unwrap();
    assert_eq!(
        ec.borrow().writes,
        [vec![1, 1, 4, 0], vec![1, 2, 4, 0], vec![1, 2, 2]]
    );
    assert_eq!(read_with(&mut l, ac).unwrap(), new);
}

#[test]
fn a_live_curve_stops_without_resetting_external_targets() -> Result<()> {
    let (mut l, ec) = mock();
    let current = read_with(&mut l, ac)?;
    let mut rule = session::Rule::new(l, ac, profile::Plan::default(), "Balanced".into(), current);
    rule.simulate_curve([45, 42])?;
    assert_eq!(ec.borrow().speeds, [45, 42]);
    assert_eq!(ec.borrow().writes.len(), 4);
    rule.simulate_curve([45, 42])?;
    assert_eq!(ec.borrow().writes.len(), 4);
    ec.borrow_mut().speeds[0] = 31;
    assert!(rule.simulate_curve([50, 48]).is_err());
    rule.stop()?;
    assert_eq!(ec.borrow().mode, [[0, 1], [0, 0]]);
    assert_eq!(ec.borrow().speeds, [31, 42]);
    Ok(())
}
#[test]
fn partial_curve_setup_never_leaves_one_fan_on_a_stale_target() -> Result<()> {
    for fail in 1..=4 {
        let (mut l, ec) = mock();
        let old = read_with(&mut l, ac)?;
        let mut rule = session::Rule::new(l, ac, profile::Plan::default(), "Cooling".into(), old);
        ec.borrow_mut().fail = fail;
        assert!(rule.simulate_curve([36, 33]).is_err());
        rule.stop()?;
        assert_eq!(ec.borrow().mode, [[0, 0]; 2], "{fail}");
    }
    Ok(())
}
#[test]
fn unverified_saver_is_readable_and_can_exit_but_never_activates() -> Result<()> {
    for pid in [0x02c5, 0x02c6, 0x02c7] {
        let (mut link, ec) = mock();
        link.pid = pid;
        ec.borrow_mut().mode.fill([6, 0]);
        let old = read_with(&mut link, dc)?;
        let mut saver = old;
        saver.select(3);
        let plan = profile::Plan::new(pid, Some(saver));
        plan.validate(pid)?;
        assert!(plan.next_change(old).is_err());
        assert!(change_with(&mut link, dc, old, saver).is_err());
        let mut rule = session::Rule::new(link, dc, plan.clone(), "Test".into(), old);
        assert!(rule.select().is_err());
        assert!(ec.borrow().writes.is_empty());
        let (mut link, ec) = mock();
        link.pid = pid;
        assert!(plan.validate_follow(read_with(&mut link, ac)?).is_err());
        ec.borrow_mut().mode.fill([3, 0]);
        let reading = read_with(&mut link, dc)?;
        assert_eq!(reading.name(), "Battery Saver");
        assert!(saver_warning(pid, Some(reading)).is_some());
        change_with(&mut link, dc, reading, old)?;
        assert_eq!(ec.borrow().writes, [vec![1, 1, 6, 0], vec![1, 2, 6, 0]]);
        ec.borrow_mut().writes.clear();
        saver::SIMULATED.set(Some(pid));
        let verified = read_with(&mut link, dc)?;
        let next = plan.next_change(verified)?.unwrap();
        let copy = serde_json::from_value(serde_json::to_value(verified)?)?;
        assert!(plan.next_change(copy).is_err());
        saver::SIMULATED.set(None);
        assert!(change_with(&mut link, dc, verified, next).is_err());
        assert!(ec.borrow().writes.is_empty());
        saver::SIMULATED.set(Some(pid));
        change_with(&mut link, dc, verified, next)?;
        assert_eq!(ec.borrow().writes, [vec![1, 1, 3, 0], vec![1, 2, 3, 0]]);
        saver::SIMULATED.set(None);
    }
    Ok(())
}

#[test]
fn losing_saver_eligibility_on_unplug_never_activates_the_dc_mode() -> Result<()> {
    for eligible in [false, true] {
        let (mut link, ec) = mock();
        let pid = link.pid;
        saver::SIMULATED.set(Some(pid));
        let live = read_with(&mut link, ac)?;
        let mut plan = profile::Plan::new(pid, Some(live));
        plan.battery.mode = 3;
        let mut rule = session::Rule::new(link, ac, plan, "Test".into(), live);
        rule.select()?;
        if !eligible {
            saver::SIMULATED.set(None);
        }
        assert_eq!(rule.switch_supply(dc).is_ok(), eligible);
        assert_eq!(ec.borrow().writes.is_empty(), !eligible);
        assert_eq!(ec.borrow().mode, [[if eligible { 3 } else { 0 }, 0]; 2]);
        saver::SIMULATED.set(None);
    }
    Ok(())
}

#[test]
fn following_power_never_adopts_an_external_manual_target() -> Result<()> {
    for during_readback in [true, false] {
        let (mut link, ec) = mock();
        let current = read_with(&mut link, ac)?;
        let mut plan = profile::Plan::default();
        plan.plugged.settings.insert(
            0,
            profile::Tuning {
                control: profile::Control::Fixed,
                fixed: Some(4200),
                ..Default::default()
            },
        );
        let mut rule = session::Rule::new(link, ac, plan, "Work".into(), current);
        let external: Drift = |fans| fans.speeds = [33, 34];
        if during_readback {
            ec.borrow_mut().after_target_readback = Some(external);
        }
        rule.select()?;
        assert_eq!(rule.status().setting.target(), Some(42));
        if !during_readback {
            external(&mut ec.borrow_mut());
            assert!(rule.switch_supply(dc).is_err());
        }
        rule.stop()?;
        assert_eq!(ec.borrow().writes.len(), 4);
        assert_eq!(ec.borrow().mode, [[0, 1]; 2]);
        assert_eq!(ec.borrow().speeds, [33, 34]);
    }
    Ok(())
}

#[test]
fn disconnecting_power_leaves_manual_control_and_applies_the_dc_preset() -> Result<()> {
    let (mut l, ec) = mock();
    l.pid = 0x02e1;
    let current = read_with(&mut l, ac)?;
    let mut plan = profile::Plan::default();
    plan.plugged.settings.insert(
        0,
        profile::Tuning {
            control: profile::Control::Fixed,
            fixed: Some(3800),
            ..Default::default()
        },
    );
    plan.battery.mode = 3;
    plan.validate(l.pid)?;
    let mut rule = session::Rule::new(l, ac, plan, "Work".into(), current);
    rule.select()?;
    assert_eq!(ec.borrow().mode, [[0, 1]; 2]);
    rule.switch_supply(dc)?;
    assert_eq!(ec.borrow().mode, [[3, 0]; 2]);
    rule.switch_supply(ac)?;
    assert_eq!(ec.borrow().mode, [[0, 1]; 2]);
    rule.stop()?;
    assert_eq!(ec.borrow().mode, [[0, 0]; 2]);
    Ok(())
}
#[test]
fn curve_defaults_and_units_are_stable_and_sensor_loss_blocks_a_write() -> Result<()> {
    use profile::*;
    let mut count = 0;
    for (&pid, list) in MODES.iter() {
        for m in list {
            let Some(curve) = factory(pid, m.code) else {
                continue;
            };
            curve.validate()?;
            assert!(m.fixed);
            assert!(
                curve
                    .cpu
                    .iter()
                    .chain(&curve.gpu)
                    .all(|p| p.cpu - p.gpu == offset(pid, m.code))
            );
            let mut plan = Plan::default();
            plan.plugged.mode = m.code;
            plan.plugged.settings.insert(
                m.code,
                Tuning {
                    control: profile::Control::Curve,
                    curve: Some(curve.clone()),
                    ..Default::default()
                },
            );
            let copy: Plan = serde_json::from_str(&serde_json::to_string(&plan)?)?;
            copy.validate(pid)?;
            assert_eq!(plan, copy);
            count += 1;
        }
    }
    assert_eq!(count, 22);
    let mut c = factory(709, 0).unwrap().clone();
    c.source = Sensor::Both;
    let bounds = Limits {
        min: 15,
        default: 25,
        max: 45,
    };
    assert!(c.targets(Temperatures::default(), bounds).is_err());
    assert!(
        c.targets(
            Temperatures {
                cpu: Some(820),
                gpu: None
            },
            bounds
        )
        .is_err()
    );
    assert!(
        c.targets(
            Temperatures {
                cpu: Some(1000),
                gpu: Some(700)
            },
            bounds
        )
        .is_err()
    );
    assert_eq!(
        c.targets(
            Temperatures {
                cpu: Some(510),
                gpu: Some(830)
            },
            bounds
        )?,
        [39, 37]
    );
    let points = [
        Point {
            c: 50,
            cpu: 3000,
            gpu: 2800,
        },
        Point {
            c: 75,
            cpu: 4500,
            gpu: 4300,
        },
    ];
    assert_eq!(Curve::sample(&points, false, 625, 1500), [3750, 3550]);
    assert_eq!(Curve::sample(&points, false, 400, 1500), [1500; 2]);
    let p = c.gpu[0];
    c.gpu[1] = p;
    assert!(c.validate().is_err());
    Ok(())
}

#[test]
fn blade_16_max_fan_is_read_and_blocks_mode_or_speed_edits() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x29f;
    // Live Blade 16 state: Custom, firmware Auto, CPU Boost / GPU High.
    ec.borrow_mut().mode = [[4, 0]; 2];
    ec.borrow_mut().levels = [3, 2];
    ec.borrow_mut().power = 0xeb;
    let s = read_with(&mut link, ac)?;
    assert_eq!(s.max_fan, Some(true));
    assert_eq!(
        s.display(),
        "Custom · Max fan · CPU Boost / GPU High · AC · Adapter 330 W, 250 W recommended"
    );
    let mut next = s;
    next.select(0);
    assert!(change_with(&mut link, ac, s, next).is_err());
    assert!(
        ec.borrow().writes.is_empty(),
        "Max fan must block the mode write"
    );
    // The other bits of 07:8F do not count as Max fan.
    ec.borrow_mut().power = 0xe9;
    let s = read_with(&mut link, ac)?;
    assert_eq!(s.max_fan, Some(false));
    assert_eq!(
        s.display(),
        "Custom · Auto · CPU Boost / GPU High · AC · Adapter 330 W, 250 W recommended"
    );
    // Other laptops do not read the byte at all.
    let (mut other, other_ec) = mock();
    assert_eq!(read_with(&mut other, ac)?.max_fan, None);
    assert_eq!(other_ec.borrow().power_reads, 0);
    Ok(())
}

#[test]
fn max_fan_off_preserves_other_power_controls_and_requires_ac_custom() -> Result<()> {
    for pid in (0x29d..=0x2a0).chain(0x2b6..=0x2b8) {
        let (mut link, ec) = mock();
        link.pid = pid;
        ec.borrow_mut().mode.fill([4, 0]);
        ec.borrow_mut().power = 0xeb;
        let old = read_with(&mut link, ac)?;
        let new = old.stop_max_fan().unwrap();
        assert!(
            Setting {
                battery: true,
                ..old
            }
            .stop_max_fan()
            .is_none()
        );
        assert!(
            Setting {
                adapter: Some([7, 17]),
                ..old
            }
            .stop_max_fan()
            .is_none()
        );
        assert!(Setting { code: 0, ..old }.stop_max_fan().is_none());
        let mut fixed = old;
        fixed.set_rpm(40);
        assert!(fixed.display().contains("Max fan"));
        assert!(fixed.stop_max_fan().is_none());
        assert!(old.validate_change(Setting { code: 0, ..new }).is_err());
        assert!(new.validate_change(old).is_err());
        change_with(&mut link, ac, old, new)?;
        assert_eq!(ec.borrow().writes, [vec![0xe9]]);
        assert_eq!(read_with(&mut link, ac)?, new);
    }
    Ok(())
}

#[test]
fn missing_max_fan_status_preserves_readings_and_blocks_mode_edits() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x2b7;
    ec.borrow_mut().mode.fill([4, 0]);
    ec.borrow_mut().unsupported = Some(143);
    let old = read_with(&mut link, ac)?;
    assert_eq!(old.levels, Some([1, 1]));
    assert!(old.display().contains("Max fan status unavailable"));
    assert!(old.stop_max_fan().is_none());
    let mut next = old;
    next.select(0);
    assert!(change_with(&mut link, ac, old, next).is_err());
    assert!(ec.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn fan_curves_cannot_bypass_max_fan_on_power_transitions() -> Result<()> {
    for unsupported in [None, Some(143)] {
        let (mut link, ec) = mock();
        link.pid = 0x29f;
        ec.borrow_mut().power = MAX_FAN;
        ec.borrow_mut().unsupported = unsupported;
        let live = read_with(&mut link, ac)?;
        let mut rule = session::Rule::new(link, ac, profile::Plan::default(), "Work".into(), live);
        assert!(rule.select().is_err());
        assert!(rule.simulate_curve([45, 43]).is_err());
        rule.stop()?;
        assert!(ec.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn max_fan_off_refuses_drift_and_never_replays_an_uncertain_write() -> Result<()> {
    for (drift, ignore, fail, writes) in [
        (Some(4), false, 0, 0), // unrelated bit changes between the two reads
        (Some(5), false, 0, 1), // unrelated bit changes at read-back
        (None, true, 0, 1),     // firmware acknowledges but ignores the write
        (None, false, 1, 1),    // interrupted write
    ] {
        let (mut link, ec) = mock();
        link.pid = 0x29f;
        ec.borrow_mut().mode.fill([4, 0]);
        ec.borrow_mut().power = 0xeb;
        ec.borrow_mut().power_drift = drift;
        ec.borrow_mut().ignore_power = ignore;
        ec.borrow_mut().fail = fail;
        let old = read_with(&mut link, ac)?;
        assert!(change_with(&mut link, ac, old, old.stop_max_fan().unwrap()).is_err());
        assert_eq!(ec.borrow().writes.len(), writes);
    }
    Ok(())
}

#[test]
fn battery_boost_is_read_only_and_bound_to_the_028c_balanced_battery_bank() -> Result<()> {
    let (mut link, ec) = mock();
    link.pid = 0x028c;
    ec.borrow_mut().mode.fill([0, 0]);
    assert_eq!(read_with(&mut link, ac)?.battery_boost_status(), None);
    assert_eq!(read_with(&mut link, dc)?.battery_boost_status(), None);
    assert_eq!(ec.borrow().power_reads, 0);
    ec.borrow_mut().mode.fill([6, 0]);
    for flags in 0..=255 {
        ec.borrow_mut().power = flags;
        let status = read_with(&mut link, dc)?;
        let enabled = flags & 1 != 0;
        assert_eq!(
            status.battery_boost_status(),
            Some(if enabled { "Enabled" } else { "Disabled" })
        );
        assert_eq!(status.max_fan, None);
        let forged = Setting {
            battery_boost: Some(!enabled),
            ..status
        };
        assert!(change_with(&mut link, dc, status, forged).is_err());
        assert!(status.stop_max_fan().is_none());
        assert_eq!(ec.borrow().power, flags);
        assert!(ec.borrow().writes.is_empty());
    }
    ec.borrow_mut().unsupported = Some(143);
    assert_eq!(
        read_with(&mut link, dc)?.battery_boost_status(),
        Some("Unavailable")
    );
    let old = read_with(&mut link, dc)?;
    let mut manual = old;
    manual.set_rpm(43);
    assert!(change_with(&mut link, dc, old, manual).is_err());
    assert!(ec.borrow().writes.is_empty());
    for &pid in MODES.keys().filter(|&&pid| pid != 0x028c) {
        assert!(!observes_battery_boost(pid, true, 6));
    }
    Ok(())
}

#[test]
fn paired_curves_choose_one_pair_before_rounding_and_require_both_temperatures() -> Result<()> {
    use profile::*;
    let points = |cpu, gpu| [50, 70].map(|c| Point { c, cpu, gpu }).to_vec();
    let mut curve = Curve {
        source: Sensor::Both,
        cpu: points(3500, 2900),
        gpu: points(3500, 4000),
    };
    let limits = Limits {
        min: 15,
        default: 25,
        max: 45,
    };
    let both = Temperatures {
        cpu: Some(600),
        gpu: Some(600),
    };
    assert_eq!(curve.targets(both, limits)?, [35, 29]);
    curve.gpu = points(3550, 4000);
    assert_eq!(curve.targets(both, limits)?, [35, 40]);
    curve.gpu = points(3300, 4400);
    assert_eq!(curve.targets(both, limits)?, [35, 29]);
    for unavailable in [
        Temperatures { cpu: None, ..both },
        Temperatures { gpu: None, ..both },
        Temperatures {
            cpu: Some(1000),
            ..both
        },
        Temperatures {
            gpu: Some(900),
            ..both
        },
    ] {
        assert!(curve.targets(unavailable, limits).is_err());
    }
    curve.source = Sensor::Gpu;
    assert_eq!(
        curve.targets(Temperatures { cpu: None, ..both }, limits)?,
        [33, 44]
    );
    Ok(())
}
