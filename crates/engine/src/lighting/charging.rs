//! The Mouse Dock V2 Pro's lighting manifest (241) defines a charging
//! effect for the attached mouse (232) separately from dock brightness.
//! While the opted-in sleep rule owns a zone, use the same reversible
//! live effect as the editor. Firmware can still take over after USB sleep.
use super::{BTreeMap, Link, Owner, Result, SleepCheck, Zone, cmd, ensure};
use crate::{
    device::effect_data,
    link::{EditWrite, track_edit},
    model::*,
};

struct Channel {
    original: Light,
    mask: Mask,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mask {
    Clear,
    Attempted,
    Rejected,
    Confirmed,
    Replaced,
}

impl Channel {
    fn pending_restore(&self) -> bool {
        matches!(
            self.mask,
            Mask::Attempted | Mask::Rejected | Mask::Confirmed
        )
    }
}

pub(super) struct Effects {
    channels: BTreeMap<u8, Channel>,
}

impl Effects {
    pub(super) fn prepare(l: &Link, p: &Profile) -> Option<Self> {
        if l.pid != DOCK || p.target != Target::Mouse || !p.options.sleep_off {
            return None;
        }
        let channels: BTreeMap<_, _> = p
            .lights
            .iter()
            .filter_map(|(&id, &light)| {
                (light.effect != 0
                    && !light.live()
                    && Light::available(light.effect, false)
                    && route(l.pid).model.zones.iter().any(|z| z.0 == id))
                .then_some((
                    id,
                    Channel {
                        original: light,
                        mask: Mask::Clear,
                    },
                ))
            })
            .collect();
        if channels.is_empty() {
            return None;
        }
        Some(Self { channels })
    }

    pub(super) fn active(&self) -> bool {
        self.channels.values().any(Channel::pending_restore)
    }
    pub(super) fn owns(&self, id: u8) -> bool {
        self.channels.get(&id).is_some_and(Channel::pending_restore)
    }

    // The monitor can stay off longer than the receiver takes to wake.
    // Only a verified Off can explain a later return to the exact base
    // level. restore() checks the effect and its owner again before SET.
    pub(super) fn reloaded(&self, l: &mut Link, id: u8, level: u8) -> Result<bool> {
        let Some(c) = self.channels.get(&id).filter(|c| c.mask == Mask::Confirmed) else {
            return Ok(false);
        };
        let (current, raw) = l.read_light_raw(id, 0)?;
        Ok(raw == level && (current.effect == 0 || current.matches_effect(&c.original)))
    }

    pub(super) fn blank(
        &mut self,
        l: &mut Link,
        owner: &mut Owner,
        zones: &BTreeMap<u8, Zone>,
        check: &mut SleepCheck,
    ) {
        if self.active() || l.pid != DOCK {
            return;
        }
        for (&id, c) in &mut self.channels {
            if c.mask != Mask::Clear || !zones.get(&id).is_some_and(|z| z.base != 0 && z.last == 0)
            {
                continue;
            }
            check.checked += 1;
            // A studio frame, unknown payload or another controller's
            // effect cannot be reproduced safely. Keep brightness only.
            let Ok((current, 0)) = l.read_light_raw(id, 0) else {
                continue;
            };
            if !current.matches_effect(&c.original) {
                continue;
            }
            // The contact bit can lag current. Check both again for each
            // mask, including when charging ends between two zones.
            check.charging = owner.on_charger(l);
            if !check.charging {
                return;
            }
            let Ok((again, raw)) = l.read_light_raw(id, 0) else {
                return;
            };
            if raw != 0 || !again.matches_effect(&current) {
                // The color was replaced after the brightness change.
                // Do not raise the competing effect on wake or shutdown.
                c.mask = Mask::Replaced;
                return;
            }
            if owner.verify(l).is_err() {
                return;
            }
            c.original = current;
            // Even a timeout may have changed the live effect. Keep the
            // conditional restore until wake, but never repeat the SET or
            // undo the already-verified brightness blackout on a refusal.
            let off = Light {
                effect: 0,
                ..current
            };
            // A refusal leaves only the brightness change to undo.
            // Record it before the GET, which can itself time out. Status
            // 4 is a timeout and the original SET may still take effect.
            let (_, progress, possible) = track_edit(l.pid, || send(l, id, off));
            check.attempted += usize::from(progress != EditWrite::NotSent);
            c.mask = if possible {
                Mask::Attempted
            } else {
                Mask::Rejected
            };
            let Ok((after, raw)) = l.read_light_raw(id, 0) else {
                return;
            };
            // An Off reading after a rejected SET belongs to someone else.
            let ours = c.mask != Mask::Rejected && after.matches_effect(&off);
            if raw != 0 || !(ours || after.matches_effect(&current)) {
                c.mask = Mask::Replaced;
                return;
            }
            if !ours {
                return;
            }
            c.mask = Mask::Confirmed;
            check.confirmed += 1;
        }
    }

    pub(super) fn restore(
        &mut self,
        l: &mut Link,
        owner: &mut Owner,
        id: u8,
        level: u8,
    ) -> Result<()> {
        let Some(c) = self.channels.get_mut(&id) else {
            return Ok(());
        };
        ensure!(
            c.mask != Mask::Replaced,
            "Zone {id} was changed by another controller"
        );
        if !c.pending_restore() {
            return Ok(());
        }
        let (current, raw) = l.read_light_raw(id, 0)?;
        // Retire before any SET. An uncertain reply never authorizes a
        // second restore, even if stop() follows immediately.
        let mask = std::mem::replace(&mut c.mask, Mask::Clear);
        ensure!(raw == level, "Zone {id} was changed by another controller");
        if !current.matches_effect(&c.original) {
            ensure!(
                mask != Mask::Rejected && current.effect == 0 && unchanged(l, id, current, level),
                "Zone {id} was changed by another controller"
            );
            if level != 0 {
                ensure!(owner.on_charger(l), "Mouse unavailable • wake or reconnect");
            }
            owner.verify(l)?;
            let (ack, _, possible) = track_edit(l.pid, || send(l, id, c.original));
            if !possible {
                return ack;
            }
            let (after, raw) = l.read_light_raw(id, 0)?;
            if raw != level || !after.matches_effect(&c.original) {
                ack?;
                anyhow::bail!("Zone {id} did not confirm live lighting");
            }
        }
        // A charge transition can replace even an acknowledged effect.
        // Yield the whole zone before raising the brightness in that case.
        let (after, raw) = l.read_light_raw(id, 0)?;
        ensure!(
            raw == level && after.matches_effect(&c.original),
            "Zone {id} was changed by another controller"
        );
        Ok(())
    }
}

fn unchanged(l: &mut Link, id: u8, expected: Light, level: u8) -> bool {
    matches!(l.read_light_raw(id, 0), Ok((actual, raw))
        if raw == level && actual.matches_effect(&expected))
}

fn send(l: &mut Link, id: u8, effect: Light) -> Result<()> {
    let data = effect_data(0, id, effect);
    cmd::EFFECT.write_on(l, MOUSE, data.len() as u8, &data)
}
