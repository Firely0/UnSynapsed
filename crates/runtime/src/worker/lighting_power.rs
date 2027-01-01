//! The worker drains power events between receiving and dispatching a request.
//! Reject a conflicting change before releasing any players, rates or profiles.
use super::*;

pub const PAUSED: &str =
    "Lighting is paused for sleep or shutdown. Try again when the computer is awake.";

// A worker can miss a whole cycle, for example while pairing. Only a
// single resume after an observed prepare belongs to the previous receipt.
#[cfg(any(windows, target_os = "macos"))]
pub(super) fn keeps_reading((was_blocked, old): (bool, u64), (blocked, new): (bool, u64)) -> bool {
    was_blocked && !blocked && old.checked_add(1) == Some(new)
}

impl Session {
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn apply_desktop_lighting(
        &mut self,
        power: power_events::Pending,
        transition: bool,
        send: &impl Fn(Reply),
    ) {
        let caps = power.capabilities;
        let blocked = power.sleeping || power.shutting_down;
        let resumed = !blocked && transition;
        #[cfg(windows)]
        if resumed {
            self.revalidate_lighting_owners_on_wake();
        }
        // Losing a listener may restore a sleep-only rule.
        // Keep that work out of pairing and behind the same
        // ownership check as an ordinary resume.
        if let Err(e) = self
            .adaptive
            .set_desktop_capabilities(caps, &mut self.panels)
        {
            send(Reply::Error(format!("{e:#}")));
        }
        if self.lighting.needs_sleep() && (transition || !(caps.sleep || caps.shutdown)) {
            let event = if !(caps.sleep || caps.shutdown) {
                PowerEvent::Unavailable
            } else if blocked {
                PowerEvent::Sleep
            } else {
                PowerEvent::Wake
            };
            self.managed_lighting(|s| {
                let dock = s.arrival(DOCK);
                dedicated_lighting(
                    &mut s.lighting,
                    s.link.as_mut(),
                    &mut s.live,
                    &mut s.games,
                    Some((event, dock)),
                    send,
                );
            });
        }
        if let Err(e) = self.adaptive.desktop_power_event(
            &mut self.panels,
            power.sleeping,
            power.shutting_down,
            resumed,
        ) {
            send(Reply::Error(format!("{e:#}")));
        }
    }

    /// Only called during a system transition. Explicit stops and permission
    /// changes still take priority. A group edit must pass for every output.
    pub(super) fn interrupts_sleep(&self, job: &Job) -> bool {
        use crate::catalog::onboard::Request as Memory;
        let catalog = |pid| self.adaptive.sleep_rule(pid).is_some();
        let dedicated = |t| self.lighting.sleeping(t);
        let any_dedicated = || dedicated(Target::Mouse) || dedicated(Target::Dock);
        match job {
            Job::Edit(_, _, Area::Lights, p, fields)
                if fields.sleep_off
                    && !p.options.sleep_off
                    && !fields.restoring
                    && fields.zones == 0
                    && !fields.display
                    && !fields.idle
                    && !fields.dim =>
            {
                false
            }
            Job::Edit(_, _, Area::Lights | Area::All, p, _)
            | Job::Apply(Area::Lights | Area::All, p, _) => {
                p.options.sleep_off || dedicated(p.target)
            }
            Job::DockLight(_, Some(_)) => dedicated(Target::Dock),
            Job::Scene(group, _) | Job::StartupScene(group, ..) => {
                group.panels.values().any(|p| catalog(p.pid))
                    || group
                        .targets
                        .keys()
                        .filter_map(|t| t.dedicated())
                        .any(dedicated)
            }
            // Replacing the link or bank invalidates the dimmer, even
            // without an RGB transfer. Keep its verified handle for wake.
            Job::Open(_) | Job::StoreOnboard(_) => any_dedicated(),
            Job::Switch(s) if !s.resume_only => {
                if s.mouse {
                    any_dedicated()
                } else {
                    catalog(s.pid)
                }
            }
            Job::Activate(request, _) => {
                dedicated(Target::Mouse)
                    && self
                        .local_profile
                        .as_ref()
                        .is_some_and(|p| p.on_slot(&request.from) && p.lighting.is_some())
            }
            Job::Memory(r @ (Memory::Store(_) | Memory::Activate(..))) => catalog(r.pid()),
            Job::Pair(receiver, _) | Job::Unpair(receiver, _) => {
                catalog(*receiver)
                    || self
                        .radios
                        .iter()
                        .any(|(&pid, rx)| rx == receiver && catalog(pid))
                    || (any_dedicated()
                        && self
                            .link
                            .as_ref()
                            .and_then(|link| self.lighting_unit(link.pid))
                            .is_some_and(|u| u.pid == *receiver))
            }
            Job::LightingRule(r) => r.target.as_ref().is_some_and(|next| {
                next.options.sleep()
                    || self.adaptive.sleep_rule(r.pid).is_some_and(|old| {
                        // Turning off only Sleep keeps unrelated display and idle rules.
                        old.profile != next.profile
                            || old.slot != next.slot
                            || old.options.display != next.options.display
                            || old.options.minutes != next.options.minutes
                            || old.options.moving != next.options.moving
                    })
            }),
            // A brightness shortcut or reconnect can cover independent
            // settings. Check each output at its own dispatch point.
            Job::GlobalBrightness(..) | Job::RestoreSettings(_) | Job::ReviewOnboard(_) => false,
            // Smart Dimming changes a stored motion preference only.
            Job::Change(c) if c.control == crate::catalog::Control::SmartDimming => false,
            #[cfg(windows)]
            Job::LightingOwner(..) => false,
            _ => job.writes_lighting() && job.lighting_pid(None).is_some_and(catalog),
        }
    }

    pub(super) fn pause_reconnect_lighting(
        &self,
        request: &mut crate::catalog::restore::Request,
    ) -> bool {
        self.adaptive.power_preparing()
            && (self.adaptive.sleep_rule(request.unit.pid).is_some()
                || request
                    .rules
                    .lighting
                    .as_ref()
                    .is_some_and(|s| s.options.sleep()))
            && request.skip_lighting()
    }
}
