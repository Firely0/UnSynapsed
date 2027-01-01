//! A session belongs to one verified USB arrival. The worker serializes
//! laptop status reads and indicator writes with ordinary HID operations.
use super::*;
use crate::catalog::units::Unit;
use indicators::{Command, STOPPED};
use std::time::SystemTime;

const SIGNAL_POLL: Duration = Duration::from_millis(180);
pub(super) struct Monitor {
    session: indicators::Session,
    generation: u64,
    last: SystemTime,
    pub(super) next: Instant,
}

fn uninterrupted(generation: u64, power: (bool, u64), last: SystemTime, now: SystemTime) -> bool {
    // Linux clocks may omit the time spent asleep. A stale observer must
    // also stop when a host has no suspend listener or its clock regresses.
    power == (false, generation)
        && now
            .duration_since(last)
            .is_ok_and(|d| d < Duration::from_secs(15))
}
impl Session {
    pub(super) fn pad_attached(&self, pair: pad::Pair) -> bool {
        pair.matches(&self.usb, &self.units, |pid| {
            self.arrivals
                .get(&pid)
                .copied()
                .filter(|_| !self.radios.contains_key(&pid))
        })
    }

    pub(super) fn pad_shortcut(
        &mut self,
        action: pad::Request,
        generation: u64,
        at: unsynapsed_engine::hotkeys::PressTime,
        power: impl Fn() -> (bool, u64),
    ) -> Result<pad::Ready> {
        anyhow::ensure!(self.pad_attached(action.pair()), "The cooling pad changed.");
        self.extra.pad_available()?;
        // Start the operation guard before releasing the shorter queue guard.
        let started = SystemTime::now();
        anyhow::ensure!(
            !matches!(action, pad::Request::Next(_))
                || at.elapsed() < unsynapsed_engine::hotkeys::TRIGGER_LIFETIME,
            "The cooling pad shortcut expired. Check the pad again."
        );
        let ready =
            action.execute(|| uninterrupted(generation, power(), started, SystemTime::now()))?;
        ready.update(self.extra.get(PAD));
        Ok(ready)
    }

    pub(super) fn blade_attached(&self, device: Unit) -> bool {
        let pid = device.pid;
        indicators::supported(pid)
            && !device.bluetooth
            && self.arrivals.get(&pid) == Some(&device)
            && !self.radios.contains_key(&pid)
            && self
                .usb
                .iter()
                .copied()
                .filter(|&id| indicators::supported(id))
                .eq([pid])
            && !self
                .units
                .iter()
                .any(|u| indicators::supported(u.pid) && *u != device)
    }
    fn with_indicators<T>(
        &mut self,
        device: Unit,
        lights: bool,
        task: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        anyhow::ensure!(self.blade_attached(device), STOPPED);
        if !lights {
            return task();
        }
        anyhow::ensure!(
            self.device_lighting_allowed(device.pid),
            scenes::MANAGEMENT_DISABLED
        );
        #[cfg(windows)]
        self.require_app_lighting(device.pid)?;
        self.managed_lighting(|_| task())
            .context(scenes::MANAGEMENT_DISABLED)?
    }
    pub(super) fn indicators(
        &mut self,
        command: Command,
        power: &impl Fn() -> (bool, u64),
    ) -> Reply {
        let Command::Start {
            device,
            audio,
            generation,
        } = command
        else {
            self.blade = None;
            return Reply::Indicators(Ok(None));
        };
        if self.blade.is_some() {
            return Reply::Error(STOPPED.into());
        }
        let last = SystemTime::now();
        let result = self.with_indicators(device, command.lights(), || {
            indicators::Session::start(device, audio, || {
                uninterrupted(generation, power(), last, SystemTime::now())
            })
        });
        match result {
            Ok(session) => {
                let status = session.status();
                self.blade = Some(Monitor {
                    session,
                    generation,
                    last,
                    next: Instant::now() + SIGNAL_POLL,
                });
                Reply::Indicators(Ok(Some(status)))
            }
            Err(error) => Reply::Indicators(Err(error.to_string())),
        }
    }
    pub(super) fn stop_indicators(&mut self, send: &impl Fn(Reply)) {
        if self.blade.take().is_some() {
            send(Reply::Indicators(Err(STOPPED.into())));
        }
    }
    pub(super) fn poll_indicators(
        &mut self,
        power: &impl Fn() -> (bool, u64),
        send: &impl Fn(Reply),
    ) {
        let Some(mut watch) = self.blade.take() else {
            return;
        };
        if Instant::now() < watch.next {
            self.blade = Some(watch);
            return;
        }
        let previous = watch.session.status();
        let device = previous.device;
        let lights = previous.audio || indicators::pad_light(device.pid);
        let refreshed = on_unit(Some(device), || {
            self.with_indicators(device, lights, || {
                watch.session.tick(|| {
                    uninterrupted(watch.generation, power(), watch.last, SystemTime::now())
                })
            })
        });
        if let Err(e) = refreshed {
            send(Reply::Indicators(Err(e.to_string())));
            return;
        }
        let now = watch.session.status();
        if now != previous {
            send(Reply::Indicators(Ok(Some(now))));
        }
        watch.next = Instant::now() + SIGNAL_POLL;
        watch.last = SystemTime::now();
        self.blade = Some(watch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_power_change_or_clock_gap_invalidates_the_session() {
        let now = SystemTime::now();
        assert!(uninterrupted(9, (false, 9), now, now));
        assert!(!uninterrupted(9, (false, 10), now, now));
        assert!(!uninterrupted(9, (true, 9), now, now));
        for gap in [15, 40] {
            assert!(!uninterrupted(
                9,
                (false, 9),
                now,
                now + Duration::from_secs(gap)
            ));
        }
        assert!(!uninterrupted(
            9,
            (false, 9),
            now,
            now - Duration::from_secs(5)
        ));
    }

    #[test]
    fn pad_shortcut_preflight_pins_both_devices_and_never_replays_stale_keys() {
        let pair = pad::Pair {
            blade: Unit::new(0x02b7, b"blade", 1),
            pad: Unit::new(PAD, b"pad", 1),
            levels: [1600, 2200, 2700],
        };
        let action = pad::Request::Next(pad::Ready::simulated(pair));
        let mut host = Session::default();
        for unit in [pair.blade, pair.pad] {
            host.usb.push(unit.pid);
            host.arrivals.insert(unit.pid, unit);
        }
        let mut request = Request {
            id: RequestId(2),
            arrival: Some(pair.pad),
            job: Job::PadShortcut {
                action,
                generation: 3,
                at: unsynapsed_engine::hotkeys::PressTime::now(),
            },
        };
        assert!(host.current_request(&request));
        assert!(request.job.current_power((false, 3)));
        assert!(!request.job.current_power((true, 3)));
        assert!(!request.job.current_power((false, 4)));
        assert!(!request.job.writes_lighting());
        assert_eq!(request.job.arrival_pid(), Some(PAD));
        let stale = Instant::now() - unsynapsed_engine::hotkeys::TRIGGER_LIFETIME;
        assert!(
            host.pad_shortcut(action, 3, stale.into(), || panic!("expired"))
                .unwrap_err()
                .to_string()
                .contains("expired")
        );
        for unit in [pair.blade, pair.pad] {
            host.arrivals
                .insert(unit.pid, Unit::new(unit.pid, b"new", 2));
            assert!(!host.current_request(&request));
            host.arrivals.insert(unit.pid, unit);
            host.radios.insert(unit.pid, unit.pid);
            assert!(!host.current_request(&request));
            host.radios.clear();
            host.units.push(Unit::new(unit.pid, b"second", 2));
            assert!(!host.current_request(&request));
            host.units.clear();
        }
        request.arrival = None;
        assert!(!host.current_request(&request));
        assert!(
            matches!(aborted(request.job,"offline".into()),Reply::PadShortcut(3,Err(message)) if message=="offline")
        );
    }

    #[test]
    fn a_new_usb_arrival_external_keyboard_or_power_transition_cannot_take_the_session() {
        if cfg!(target_os = "macos") {
            return;
        }
        let pid = 0x02c7;
        let device = Unit::new(pid, b"built-in", 4);
        let other = Unit::new(pid, b"built-in", 5);
        let mut host = Session::default();
        host.usb.extend([pid, 0x0257]);
        host.arrivals.insert(pid, device);
        let request = |arrival| Request {
            id: RequestId(1),
            arrival,
            job: Job::Indicators(Command::Start {
                device,
                audio: true,
                generation: 9,
            }),
        };
        assert!(host.current_request(&request(Some(device))));
        assert!(!host.current_request(&request(None)));
        assert!(!host.current_request(&request(Some(other))));
        let job = request(Some(device)).job;
        assert_eq!(job.arrival_pid(), Some(pid));
        assert!(job.writes_lighting());
        assert!(job.current_power((false, 9)));
        assert!(!job.current_power((true, 9)));
        assert!(!job.current_power((false, 10)));
        host.lighting_disabled = true;
        assert!(
            host.with_indicators(device, true, || -> Result<()> {
                panic!("blocked by lighting policy")
            })
            .is_err()
        );
        host.usb.push(0x02c6);
        assert!(!host.blade_attached(device));
        host.usb.pop();
        host.arrivals.insert(pid, other);
        assert!(!host.current_request(&request(Some(device))));
        host.usb.clear();
        let stop = Request {
            id: RequestId(2),
            arrival: None,
            job: Job::Indicators(Command::Stop),
        };
        assert!(host.current_request(&stop));
        assert!(!stop.job.writes_lighting());
        assert!(matches!(
            host.indicators(Command::Stop, &|| (true, 10)),
            Reply::Indicators(Ok(None))
        ));
    }
}
