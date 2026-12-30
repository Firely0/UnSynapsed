//! Forward keymap changes to the device worker, never to a thread that
//! processes keystrokes. Queued wakes all read the latest map.
use super::*;
use crate::catalog::{
    onboard::local::{
        self,
        map_light::{Indicator, Watch},
    },
    units::Unit,
};

impl Worker {
    pub fn follow_keymap(&self, playback: &local::Session) {
        let tx = self.tx.clone();
        if let Some(watch) = playback.watch_map(Wake::new(move || {
            let _ = tx.send(Message::Wake);
        })) {
            let _ = self.tx.send(Message::Keypad(watch));
        }
    }
}

#[cfg(test)]
#[test]
fn map_lights_follow_only_the_single_armed_usb_arrival() {
    for pid in [0x022b, 0x0244] {
        let u = Unit::new(pid, b"keypad", 1);
        let mut session = Session::default();
        assert!(!session.map_allowed(u));
        session.usb.push(pid);
        session.arrivals.insert(pid, u);
        assert!(session.map_allowed(u));
        assert!(!session.map_allowed(Unit::new(pid, b"keypad", 2)));
        session.usb.push(pid);
        assert!(!session.map_allowed(u));
        session.usb.pop();
        session.reset_lighting.insert((pid, u));
        assert!(!session.map_allowed(u));
        session.reset_lighting.clear();
        #[cfg(windows)]
        {
            session
                .owners
                .insert(pid, crate::catalog::dynamic_lighting::Owner::Windows);
            assert!(!session.map_allowed(u));
            session.owners.clear();
        }
        assert!(session.map_allowed(u));
        session.manage_lighting(false);
        assert!(!session.map_allowed(u));
    }
}

pub(super) struct Light {
    watch: Watch,
    last: u8,
    output: Option<Indicator>,
}

impl Session {
    pub(super) fn track_map(&mut self, watch: Watch) {
        let unit = watch.unit();
        let previous = self
            .map_lights
            .remove(&unit.pid)
            .filter(|old| old.watch.unit() == unit);
        self.map_lights.insert(
            unit.pid,
            Light {
                watch,
                last: 0,
                output: previous.and_then(|old| old.output),
            },
        );
    }

    pub(super) fn map_owns(&self, pid: u16) -> bool {
        self.map_lights
            .get(&pid)
            .is_some_and(|light| light.output.is_some())
    }

    fn map_allowed(&self, unit: Unit) -> bool {
        let pid = unit.pid;
        #[cfg(windows)]
        if self.require_lighting_route(pid, None).is_err() {
            return false;
        }
        !self.lighting_disabled
            && self.device_lighting_allowed(pid)
            && !self.reset_lighting.contains(&(pid, unit))
            && self.arrival(pid) == Some(unit)
            && !self.radios.contains_key(&pid)
            && self.usb.iter().filter(|&&p| p == pid).count() == 1
    }

    pub(super) fn release_map(&mut self, pid: u16) -> Result<()> {
        if let Some(light) = self.map_lights.remove(&pid)
            && self.map_allowed(light.watch.unit())
            && let Some(output) = light.output
        {
            scenes::with_device_target(pid, || output.restore())?;
        }
        Ok(())
    }

    // Let a new effect capture the original stripe, never a temporary map
    // color. The map can resume after the effect has released this keypad.
    pub(super) fn pause_stripe(&mut self, pid: u16) -> Result<()> {
        if pid == 0x0244
            && self.map_owns(pid)
            && let Some(mut light) = self.map_lights.remove(&pid)
            && self.map_allowed(light.watch.unit())
        {
            if let Some(output) = light.output.take() {
                scenes::with_device_target(pid, || output.restore())?;
            }
            light.last = 0;
            self.map_lights.insert(pid, light);
        }
        Ok(())
    }

    pub(super) fn update_maps(&mut self, stopping: bool, send: &impl Fn(Reply)) {
        for (pid, mut light) in std::mem::take(&mut self.map_lights) {
            let unit = light.watch.unit();
            if !self.map_allowed(unit) {
                continue;
            }
            let id = if stopping { None } else { light.watch.map() };
            if id == Some(light.last) && (light.last != 0 || light.output.is_none()) {
                self.map_lights.insert(pid, light);
                continue;
            }
            // Chroma or a manual operation can take over the Pro stripe.
            // A stale snapshot cannot authorize us to replace its new effect.
            if pid == 0x0244
                && (self.games.owns_pid(pid)
                    || self.panels.active_pids().any(|p| p == pid)
                    || self.adaptive.has_session(pid)
                    || self.extra.has_power_rule(pid))
            {
                if id.is_some() && light.output.is_none() {
                    self.map_lights.insert(pid, light);
                }
                continue;
            }
            let result = self.managed_lighting(|_| {
                scenes::with_device_target(pid, || {
                    if let Some(next @ 1..=8) = id {
                        if light.output.is_none() {
                            // A model can lack readable temporary state. This
                            // must never prevent it from playing the local map.
                            light.output = Indicator::open(unit).ok();
                        }
                        if let Some(output) = light.output.as_mut()
                            && output.display(next).is_ok()
                        {
                            light.last = next;
                            return Ok(true);
                        }
                    }
                    if let Some(output) = light.output.take() {
                        output.restore()?;
                    }
                    light.last = 0;
                    Ok::<_, anyhow::Error>(id == Some(0))
                })
            });
            match result {
                Some(Ok(true)) => {
                    self.map_lights.insert(pid, light);
                }
                Some(Err(e)) => send(Reply::Error(format!(
                    "{} · {e:#}",
                    crate::catalog::PRODUCTS[&pid].name
                ))),
                _ => {}
            }
        }
    }
}
