//! One-way return from the original Wolverine V3 PC interface to Xbox.
//! The V3 Sage handlers register only SET USB Device Enumerate, mode 1.
//! Never issue a V4 mode query, retry this write or store it in a profile.
use super::{Control, Field, Setting, Value};
use crate::catalog::{
    Session, scenes,
    units::{self, Unit},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};
mod port;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub pc: u16,
    pub xbox: u16,
}
pub fn route(pid: u16) -> Option<Route> {
    match pid {
        0xa45 | 0xa43 => Some(Route {
            pc: 0xa45,
            xbox: 0xa43,
        }),
        0xa4c | 0xa3f => Some(Route {
            pc: 0xa4c,
            xbox: 0xa3f,
        }),
        _ => None,
    }
}

// The transport supplies Sage report ID 4 and the transaction byte.
pub(super) const RETURN: [u8; 90] = {
    let mut b = [0; 90];
    b[5] = 1;
    b[7] = 0x53;
    b[8] = 1;
    b[88] = 0x53;
    b
};
const STALE: &str = "Controller or active profile changed. Read controls again";
const ONE: &str = "Connect only the wired controller and unplug its receiver.";
const WINDOW: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Plug {
    unit: Unit,
    port: [u8; 16],
}

pub struct Request {
    unit: Unit,
    pair: Route,
    rate: u16,
    control: Setting,
    reviewed: Instant,
    approved: Option<Instant>,
}

impl Request {
    /// The V3 Pro uses the same PID through its 250 Hz receiver. The
    /// polling reading and its fresh check both require a positive cable
    /// probe on this link, in addition to a valid active slot and peer.
    pub fn review(unit: Unit, control: Control, value: Value) -> Option<Self> {
        let pair = route(unit.pid)?;
        let (Control::Gamepad(control), Value::Polling(rate)) = (control, value) else {
            return None;
        };
        if unit.pid != pair.pc
            || unit.bluetooth
            || unit == unit.persistent()
            || control.field != Field::Polling
            || control.slot.is_none()
            || control.peer.is_some() != (pair.pc == 0xa4c)
            || !control.rates_for(pair.pc).contains(&rate)
        {
            return None;
        }
        Some(Self {
            unit,
            pair,
            rate,
            control,
            reviewed: Instant::now(),
            approved: None,
        })
    }
    pub fn same_review(&self, current: &Self) -> bool {
        self.unit == current.unit && self.control == current.control && self.rate == current.rate
    }
    pub fn approve(&mut self) {
        if self.approved.is_none() && self.reviewed.elapsed() < Duration::from_secs(90) {
            self.approved = Some(Instant::now());
        }
    }
    pub fn unit(&self) -> Unit {
        self.unit
    }
    fn authorized(&self, now: Instant) -> bool {
        self.approved
            .is_some_and(|time| time <= now && now.duration_since(time) < Duration::from_secs(5))
    }
    pub fn run(self, session: &mut Session) -> Result<Watch> {
        ensure!(
            !crate::TEST_SUPPORT && units::accepts(self.unit.pid, || Some(self.unit)),
            STALE
        );
        self.start(session, port::find, Instant::now)
    }
    fn start(
        self,
        session: &mut Session,
        find: impl Fn(Route) -> Result<Vec<Plug>>,
        now: impl Fn() -> Instant,
    ) -> Result<Watch> {
        ensure!(self.authorized(now()) && session.1.is_none(), STALE);
        let (link, allowed) = session.0.as_mut().context(STALE)?;
        let expected = Value::Polling(self.rate);
        ensure!(
            link.pid == self.unit.pid
                && allowed.contains(&(Control::Gamepad(self.control), expected)),
            STALE
        );
        let devices = find(self.pair)?;
        let [source] = devices.as_slice() else {
            anyhow::bail!(ONE)
        };
        ensure!(source.unit == self.unit, STALE);
        ensure!(self.control.read(link)? == expected, STALE);
        ensure!(find(self.pair)? == devices && self.authorized(now()), STALE);
        scenes::require_management()?;

        // The device may disappear during SET. Neither a successful transfer
        // nor an I/O error establishes its new mode. Discard the old editor
        // and rely exclusively on subsequent USB discovery.
        let _ = link.io.send(&RETURN);
        *session = Session::default();
        Ok(Watch::new(self.pair, *source, now()))
    }
    #[cfg(test)]
    pub(super) fn simulate(
        self,
        session: &mut Session,
        arrivals: impl Fn() -> Vec<Unit>,
        now: Instant,
    ) -> Result<Watch> {
        self.start(
            session,
            |_| {
                Ok(arrivals()
                    .into_iter()
                    .map(|unit| Plug {
                        unit,
                        port: [2; 16],
                    })
                    .collect())
            },
            || now,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Checking,
    Confirmed,
    Unverified,
}

/// Background discovery is read-only and bounded. Require two consecutive
/// observations of the same new arrival at the original physical port.
pub struct Watch {
    pair: Route,
    old: Plug,
    seen: Option<Plug>,
    next: Instant,
    until: Instant,
}
impl Watch {
    fn new(pair: Route, old: Plug, started: Instant) -> Self {
        Self {
            pair,
            old,
            seen: None,
            next: started + POLL,
            until: started + WINDOW,
        }
    }
    pub fn unit(&self) -> Unit {
        self.old.unit
    }
    pub fn tick(&mut self) -> Option<Status> {
        let now = Instant::now();
        if now < self.next {
            return None;
        }
        if crate::TEST_SUPPORT || now >= self.until {
            return Some(Status::Unverified);
        }
        self.next = now + POLL;
        let found = port::find(self.pair).ok();
        self.observe(Instant::now(), found.as_deref())
    }
    fn observe(&mut self, now: Instant, found: Option<&[Plug]>) -> Option<Status> {
        if now >= self.until {
            return Some(Status::Unverified);
        }
        match found {
            None | Some([]) => {
                self.seen = None;
                None
            }
            Some([plug]) if *plug == self.old && self.seen.is_none() => None,
            Some([plug])
                if plug.unit.pid == self.pair.xbox
                    && !plug.unit.bluetooth
                    && plug.unit != plug.unit.persistent()
                    && plug.port == self.old.port =>
            {
                self.seen.replace(*plug).map(|first| {
                    if first == *plug {
                        Status::Confirmed
                    } else {
                        Status::Unverified
                    }
                })
            }
            _ => Some(Status::Unverified),
        }
    }
}

#[cfg(feature = "test-support")]
pub fn sample_polling(pid: u16) -> (Control, Value) {
    (
        Control::Gamepad(Setting {
            field: Field::Polling,
            slot: Some(1),
            peer: (pid == 0xa4c).then_some([1; 16]),
            alternate: None,
        }),
        Value::Polling(1000),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plug(pid: u16, idx: u64, port: u8) -> Plug {
        Plug {
            unit: Unit::new(pid, &[idx as u8], idx),
            port: [port; 16],
        }
    }

    #[test]
    fn confirm_only_a_new_stable_xbox_arrival_on_the_same_usb_port() {
        let now = Instant::now();
        for pc in [0xa45, 0xa4c] {
            let route = route(pc).unwrap();
            let old = plug(pc, 1, 1);
            let target = plug(route.xbox, 2, 1);
            let mut watch = Watch::new(route, old, now);
            assert_eq!(watch.observe(now, Some(&[old])), None);
            assert_eq!(watch.observe(now, None), None);
            assert_eq!(watch.observe(now, Some(&[])), None);
            assert_eq!(watch.observe(now, Some(&[target])), None);
            assert_eq!(watch.observe(now, Some(&[target])), Some(Status::Confirmed));
            for wrong in [
                vec![old, target],
                vec![plug(pc, 2, 1)],
                vec![plug(route.xbox, 2, 3)],
                vec![plug(route.xbox, 0, 1)],
                vec![plug(0xa72, 2, 1)],
                vec![Plug {
                    unit: Unit::paired(route.xbox, b"radio"),
                    ..target
                }],
            ] {
                let mut watch = Watch::new(route, old, now);
                assert_eq!(watch.observe(now, Some(&wrong)), Some(Status::Unverified));
            }
            let mut watch = Watch::new(route, old, now);
            assert_eq!(watch.observe(now, Some(&[target])), None);
            assert_eq!(
                watch.observe(now, Some(&[plug(route.xbox, 3, 1)])),
                Some(Status::Unverified)
            );
            let mut watch = Watch::new(route, old, now);
            assert_eq!(watch.observe(now, Some(&[target])), None);
            assert_eq!(
                watch.observe(now + WINDOW, Some(&[target])),
                Some(Status::Unverified)
            );
        }
    }
}
