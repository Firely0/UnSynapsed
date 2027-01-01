//! A change to either V2 dock slot invalidates both polling sessions. Release
//! temporary settings on the old connection before binding or removing a radio.
use super::*;
use crate::{catalog::units::Unit, pairing};

pub(super) type Reviewed = (pairing::Review, Unit);

pub(super) fn inspect(
    reviewed: &mut Option<Reviewed>,
    arrival: Unit,
    receiver: u16,
) -> Result<pairing::Inventory> {
    // Even a failed refresh supersedes the previous inspection.
    *reviewed = None;
    let review = on_unit(Some(arrival), || pairing::Review::open(receiver))?;
    let inventory = review.inventory;
    *reviewed = Some((review, arrival));
    Ok(inventory)
}

// Reject stale reviews before releasing held input. Both operations
// repeat the inventory check when they actually claim the receiver.
pub(super) fn reject_stale(
    reviewed: &mut Option<Reviewed>,
    req: &Request,
    input_modes: &input_mode::Modes,
) -> Option<Reply> {
    let (receiver, removing) = match req.job {
        Job::Unpair(receiver, pid) => (receiver, Some(pid)),
        Job::Pair(receiver, _) => (receiver, None),
        _ => return None,
    };
    let checked = reviewed
        .as_mut()
        .filter(|(_, unit)| Some(*unit) == req.arrival)
        .context("Check the receiver again.")
        .and_then(|(review, unit)| {
            anyhow::ensure!(
                !input_modes.hybrid_protected(*unit),
                "Stop Advanced Shortcut Control before changing the receiver."
            );
            review.validate(receiver, removing)
        });
    let error = checked.err()?;
    *reviewed = None;
    let reason = format!("{error:#}");
    Some(if removing.is_some() {
        Reply::Unpaired(Err(reason))
    } else {
        Reply::Paired(Err(reason))
    })
}

pub(super) fn take_review(
    reviewed: &mut Option<Reviewed>,
    arrival: Unit,
) -> Result<pairing::Review> {
    reviewed
        .take()
        .filter(|(_, old)| *old == arrival)
        .map(|(review, _)| review)
        .context("Check the receiver again.")
}

impl Session {
    pub(super) fn release_receiver(
        &mut self,
        unit: Unit,
        slots: pairing::Inventory,
        removing: Option<u16>,
        modes: &input_mode::Modes,
        blocked: &AtomicBool,
        send: &impl Fn(Reply),
    ) -> Result<()> {
        let receiver = slots.receiver;
        anyhow::ensure!(
            slots.known()
                && Some(unit) == self.arrival(receiver)
                && !unit.bluetooth
                && unit.pid == receiver
                && removing
                    .is_none_or(|pid| pid != receiver && slots.devices().any(|d| d.pid == pid)),
            "Check the receiver again."
        );
        anyhow::ensure!(
            !modes.hybrid_protected(unit),
            "Stop Advanced Shortcut Control before changing the receiver."
        );
        self.last_scan = None;
        for device in slots.devices() {
            let pid = device.pid;
            let remove = removing == Some(pid);
            if !remove && receiver != DOCK {
                continue;
            }
            if blocked.load(Ordering::Acquire) {
                self.manage_lighting(false);
            }
            let routed = self.radios.get(&pid) == Some(&receiver) && !self.usb.contains(&pid);
            let dedicated = self.link.as_ref().is_some_and(|l| {
                crate::routes::paired_route(receiver, pid).is_some_and(|r| r.id == l.pid)
                    || (l.pid == pid && routed)
            });
            if dedicated || routed {
                // Release pending automatic work in the editor even if the
                // receiver later rejects the change or loses its reply.
                let id = crate::routes::paired_route(receiver, pid).map_or(pid, |r| r.id);
                send(Reply::ReleasedRadio(unit, id));
            }
            if dedicated {
                let result = if device.awake {
                    self.release_receiver_mouse(slots, blocked)
                } else {
                    Ok(())
                };
                // Consume every attempted restoration, including a missed
                // acknowledgement. A failed bind will trigger a fresh read.
                self.last_power = None;
                if remove {
                    self.forget_slot();
                    self.link = None;
                    self.power = (None, crate::catalog::Charge::Unavailable);
                } else {
                    // The next scan invalidates changed connections. If the
                    // bind fails, an unchanged slot must not look like a new
                    // physical selection and replay profile settings.
                    self.forget_effects();
                }
                result?;
            }
            if !routed {
                continue;
            }
            // A directly attached device of the same model, or a child of
            // another receiver, is not part of this pairing operation.
            if device.awake {
                if self.browser.as_ref().is_some_and(|m| m.pid() == pid)
                    && let Some(reply) = self.stop_browser()
                {
                    send(reply);
                }
                self.release_receiver_lighting(pid)?;
                self.extra.stop_all(
                    Some(pid),
                    &self.lighting_revoked,
                    &protected_hybrid(&self.arrivals, &self.radios, modes),
                    send,
                )?;
            }
            if remove {
                self.radios.remove(&pid);
                let keep = self
                    .usb
                    .iter()
                    .chain(self.radios.keys())
                    .copied()
                    .collect::<Vec<_>>();
                self.extra.forget_removed(&keep);
                self.retain_lighting(&keep);
                self.reconcile_device_lighting();
            }
        }
        if removing.is_some() {
            self.release_receiver_lighting(receiver)?;
        }
        Ok(())
    }

    fn release_receiver_lighting(&mut self, pid: u16) -> Result<()> {
        self.managed_lighting(|s| {
            s.yield_game_pid(pid)?;
            s.adaptive.stop(Some(pid), &mut s.panels)?;
            s.panels.stop(None, None, Some(pid))
        })
        .unwrap_or(Ok(()))
    }

    fn release_receiver_mouse(
        &mut self,
        slots: pairing::Inventory,
        blocked: &AtomicBool,
    ) -> Result<()> {
        let link = self.link.as_mut().context("Check the receiver again.")?;
        if link.pid == DOCK {
            // Check the editor's handle independently of the pairing handle.
            anyhow::ensure!(
                pairing::Inventory::read(link)? == slots,
                "Check the receiver again."
            );
        } else {
            anyhow::ensure!(
                link.io
                    .paired_receiver()
                    .is_some_and(|(rx, _)| rx == slots.receiver),
                "Check the receiver again."
            );
        }
        lighting_groups::temporary_device_lighting(link.pid, &self.lighting_revoked, || {
            for target in [Target::Mouse, Target::Dock] {
                if !blocked.load(Ordering::Acquire) {
                    self.lighting.stop(link, target)?;
                }
                if !blocked.load(Ordering::Acquire) {
                    self.live.stop(link, target)?;
                }
            }
            Ok(())
        })?;
        self.restore_rate()
    }
}
