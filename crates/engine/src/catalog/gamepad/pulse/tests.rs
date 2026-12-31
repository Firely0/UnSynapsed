use super::super::{
    read_controls,
    tests::{State, device},
};
use super::*;
use crate::catalog::PRODUCTS;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Default)]
struct FakeOutput(Rc<RefCell<Vec<&'static str>>>);
impl Driver for FakeOutput {
    fn pulse(&mut self, allowed: &dyn Fn() -> bool) -> Result<()> {
        assert!(allowed());
        self.0.borrow_mut().push("timed pulse");
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        self.0.borrow_mut().push("stop");
        Ok(())
    }
}

struct Desk {
    lease: Lease,
    state: Rc<RefCell<State>>,
    output: FakeOutput,
    player: Player,
    session: Session,
    sample: Rc<Cell<Option<(Instant, u8)>>>,
}
impl Desk {
    fn new() -> Self {
        let (mut link, state) = device(PID);
        state.borrow_mut().motor_pct = 50;
        let unit = Unit::new(PID, b"wire", 1);
        let allowed = read_controls(&PRODUCTS[&PID], &mut link)
            .into_iter()
            .filter_map(|(c, v)| Some((c, v.ok()?)))
            .collect::<Vec<_>>();
        let source = Source::from_readings(unit, allowed.iter().copied()).unwrap();
        let session = Session::from_controls(link, allowed, Some(2));
        let (lease, request) = Lease::begin(source, Strength::Low);
        let output = FakeOutput::default();
        let sample = Rc::new(Cell::new(None));
        let input = sample.clone();
        let start = lease.gate.start;
        let monitor = Monitor {
            request,
            output: Box::new(output.clone()),
            sample: Box::new(move || Ok(input.get())),
            next: start,
            checked: start,
            last_sample: None,
            peak: None,
        };
        let player = Player {
            monitor: Some(monitor),
            last: None,
        };
        Self {
            lease,
            state,
            output,
            player,
            session,
            sample,
        }
    }
    fn at(&self, ms: u64) -> Instant {
        self.lease.gate.start + Duration::from_millis(ms)
    }
    fn tick(&mut self, ms: u64, level: u8) -> Result<Option<Status>> {
        let now = self.at(ms);
        self.lease.gate.active(now, true);
        self.sample.set(Some((now, level)));
        self.player.step(&mut self.session, true, &|| true, &|| now)
    }
}

#[test]
fn wired_source_requires_the_same_peer_active_preset_and_all_four_enabled_gains() {
    let mut desk = Desk::new();
    let source = desk.lease.source();
    let unit = source.unit;
    let rows = desk.session.0.as_ref().unwrap().1.clone();
    assert!(Source::from_readings(unit, rows.clone()).is_some());
    let mut ble = unit;
    ble.bluetooth = true;
    for wrong in [
        ble,
        unit.persistent(),
        Unit::new(0xa45, b"test", 2),
        Unit::new(0xa3f, b"test", 2),
    ] {
        assert!(Source::from_readings(wrong, rows.clone()).is_none());
    }
    for bad in ["duplicate", "slot", "peer", "gain", "rate", "missing"] {
        let mut rows = rows.clone();
        let i = rows
            .iter()
            .position(|(_, v)| matches!(v, Value::Polling(_)))
            .unwrap();
        let Control::Gamepad(mut poll) = rows[i].0 else {
            panic!()
        };
        match bad {
            "duplicate" => rows.push(rows[i]),
            "slot" => {
                poll.slot = Some(1);
                rows[i].0 = Control::Gamepad(poll);
            }
            "peer" => {
                poll.peer = Some([5; 16]);
                rows[i].0 = Control::Gamepad(poll);
            }
            "gain" => {
                rows.iter_mut()
                    .find(|(_, v)| matches!(v, Value::Motors(_)))
                    .unwrap()
                    .1 = Value::Motors([5, 5, 0, 5])
            }
            "rate" => rows[i].1 = Value::Polling(8000),
            "missing" => {
                rows.remove(i);
            }
            _ => unreachable!(),
        }
        assert!(Source::from_readings(unit, rows).is_none(), "{bad}");
    }
    // Test builds have no path to the OS motor, USB inventory or meter.
    let (lease, request) = Lease::begin(source, Strength::Medium);
    assert!(request.valid());
    assert!(Player::default().start(request, &mut desk.session).is_err());
    drop(lease);
    assert!(Meter::bounded(|| true).is_err());
}

#[test]
fn rising_bass_triggers_once_after_a_baseline_and_observes_a_cooldown() -> Result<()> {
    let mut d = Desk::new();
    for (ms, n) in [
        (0, 48),
        (45, 48),
        (90, 48),
        (140, 0),
        (190, 0),
        (240, 0),
        (290, 57),
    ] {
        assert_eq!(d.tick(ms, n)?, None);
    }
    assert_eq!(*d.output.0.borrow(), ["timed pulse"]);
    for n in 1..=19 {
        let level = if n == 5 { 55 } else { 0 };
        d.tick(290 + n * 45, level)?;
    }
    assert_eq!(*d.output.0.borrow(), ["timed pulse"]);
    d.tick(1200, 49)?;
    for n in 1..=30 {
        d.tick(1200 + n * 45, 49)?;
    }
    assert_eq!(*d.output.0.borrow(), ["timed pulse", "timed pulse"]);
    assert!(d.state.borrow().writes.is_empty());
    drop(d.lease);
    assert_eq!(
        d.player
            .step(&mut d.session, true, &|| true, &Instant::now)?,
        Some(Status::Stopped)
    );
    assert_eq!(*d.output.0.borrow(), ["timed pulse", "timed pulse", "stop"]);
    Ok(())
}

#[test]
fn focus_loss_stop_timeout_and_replacement_cannot_leave_an_armed_driver() -> Result<()> {
    for failure in [
        "focus",
        "timeout",
        "pairing",
        "replacement",
        "slot",
        "gain",
        "receiver",
        "stale",
        "cancel",
    ] {
        let mut d = Desk::new();
        d.tick(0, 0)?;
        let mut now = d.at(60);
        match failure {
            "focus" => now = d.at(450),
            "timeout" => {
                for n in 1..=149 {
                    assert!(d.lease.gate.active(d.at(n * 200), true));
                }
                now = d.at(30000);
            }
            "slot" => d.state.borrow_mut().active = 1,
            "replacement" => d.state.borrow_mut().serial = b'Y',
            "gain" => d.state.borrow_mut().motor_pct = 0,
            "receiver" => d.state.borrow_mut().dock_status = Some(2),
            _ => {}
        }
        d.sample.set(Some((
            if failure == "stale" {
                now - Duration::from_millis(220)
            } else {
                now
            },
            60,
        )));
        let attached = || {
            if failure == "cancel" {
                d.lease.gate.stop();
            }
            true
        };
        let result = d
            .player
            .step(&mut d.session, failure != "pairing", &attached, &|| now);
        assert!(!matches!(result, Ok(None)), "{failure}");
        assert_eq!(*d.output.0.borrow(), ["stop"], "{failure}");
        assert!(d.state.borrow().writes.is_empty());
        assert!(d.player.tag().is_none() && d.player.deadline().is_none());
        assert!(!d.lease.keep_focused());
    }
    Ok(())
}

#[test]
fn cancelled_request_cannot_adopt_a_new_heartbeat() {
    let d = Desk::new();
    let source = d.lease.source();
    let (lease, pending) = Lease::begin(source, Strength::Low);
    let old = lease.tag();
    drop(lease);
    let (other, fresh) = Lease::begin(source, Strength::Low);
    assert_ne!(old, other.tag());
    assert!(fresh.valid() && !pending.valid());
}

#[test]
fn fresh_silence_cannot_extend_the_beat_while_verifying_the_controller() -> Result<()> {
    for (age, expected) in [(199, true), (200, false), (250, false)] {
        let mut desk = Desk::new();
        desk.tick(0, 0)?;
        let attack = desk.at(50);
        let now = Cell::new(attack + Duration::from_millis(70));
        desk.sample.set(Some((attack, 60)));
        let verify = || {
            now.set(attack + Duration::from_millis(age));
            desk.sample.set(Some((now.get(), 0)));
            true
        };
        desk.player
            .step(&mut desk.session, true, &verify, &|| now.get())?;
        assert_eq!(
            desk.output.0.borrow().contains(&"timed pulse"),
            expected,
            "{age} ms"
        );
    }
    Ok(())
}

#[test]
fn a_delayed_read_or_output_failure_cannot_replay_an_old_attack() -> Result<()> {
    for fail in [false, true] {
        let mut desk = Desk::new();
        desk.tick(0, 0)?;
        let start = desk.lease.gate.start;
        let at = |ms| start + Duration::from_millis(ms);
        let now = Cell::new(at(50));
        desk.sample.set(Some((now.get(), 60)));
        let checked = Cell::new(false);
        let verify = || {
            if !checked.replace(true) {
                if fail {
                    desk.sample.set(None);
                } else {
                    // Frames kept the preview focused, but the connection
                    // recheck took longer than a whole pulse interval.
                    desk.lease.gate.active(at(350), true);
                    desk.lease.gate.active(at(650), true);
                    now.set(at(750));
                    desk.sample.set(Some((now.get(), 60)));
                }
            }
            true
        };
        let result = desk
            .player
            .step(&mut desk.session, true, &verify, &|| now.get());
        assert_eq!(result.is_err(), fail);
        assert!(!desk.output.0.borrow().contains(&"timed pulse"));
    }
    Ok(())
}
