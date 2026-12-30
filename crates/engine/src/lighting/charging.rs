//! The Mouse Dock V2 Pro's lighting manifest (241) defines a charging
//! effect for the attached mouse (232) separately from dock brightness.
//! While the opted-in sleep rule owns a zone, use the same reversible
//! live effect as the editor. Firmware can still take over after USB sleep.
use super::{BTreeMap, Link, Result, SleepCheck, Zone, cmd, ensure};
use crate::{device::effect_data, model::*};

struct Channel {
    original: Light,
    masked: bool,
}

pub(super) struct Effects {
    key: Slot,
    channels: BTreeMap<u8, Channel>,
}

impl Effects {
    pub(super) fn prepare(l: &mut Link, p: &Profile, slot: u8) -> Option<Self> {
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
                        masked: false,
                    },
                ))
            })
            .collect();
        if channels.is_empty() {
            return None;
        }
        let key = l.mouse_key(slot).ok().filter(Slot::identifies_bank)?;
        Some(Self { key, channels })
    }

    pub(super) fn active(&self) -> bool {
        self.channels.values().any(|c| c.masked)
    }
    pub(super) fn owns(&self, id: u8) -> bool {
        self.channels.get(&id).is_some_and(|c| c.masked)
    }

    pub(super) fn same_bank(&self, l: &mut Link) -> Result<bool> {
        Ok(l.pid == DOCK && l.mouse_key(self.key.id)? == self.key)
    }

    pub(super) fn blank(
        &mut self,
        l: &mut Link,
        zones: &BTreeMap<u8, Zone>,
        check: &mut SleepCheck,
    ) {
        // The contact bit can lag the charging state while the sensor is
        // asleep. Repeat the same presence check as the brightness pass.
        if self.active()
            || l.pid != DOCK
            || !(l.on_dock() == Some(true) || matches!(l.charging(), Ok(true)))
        {
            return;
        }
        for (&id, c) in &mut self.channels {
            if !zones.get(&id).is_some_and(|z| z.base != 0 && z.last == 0) {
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
            if check_bank(l, &self.key).is_err() {
                return;
            }
            c.original = current;
            // Even a timeout may have changed the live effect. Keep the
            // conditional restore until wake, but never repeat the SET or
            // undo the already-verified brightness blackout on a refusal.
            c.masked = true;
            check.attempted += 1;
            if put(
                l,
                id,
                Light {
                    effect: 0,
                    ..current
                },
                0,
            )
            .is_err()
            {
                return;
            }
            check.confirmed += 1;
        }
    }

    pub(super) fn restore(&mut self, l: &mut Link, id: u8, level: u8) -> Result<()> {
        let Some(c) = self.channels.get_mut(&id).filter(|c| c.masked) else {
            return Ok(());
        };
        let (current, raw) = l.read_light_raw(id, 0)?;
        check_bank(l, &self.key)?;
        // Retire before any SET. An uncertain reply never authorizes a
        // second restore, even if stop() follows immediately.
        c.masked = false;
        ensure!(raw == level, "Zone {id} was changed by another controller");
        if current.matches_effect(&c.original) {
            return Ok(());
        }
        ensure!(
            current.effect == 0,
            "Zone {id} was changed by another controller"
        );
        put(l, id, c.original, level)
    }
}

fn check_bank(l: &mut Link, key: &Slot) -> Result<()> {
    ensure!(
        l.pid == DOCK && l.mouse_key(key.id)? == *key && l.slot()? == key.id,
        "Lighting slot changed"
    );
    Ok(())
}

fn put(l: &mut Link, id: u8, effect: Light, level: u8) -> Result<()> {
    let data = effect_data(0, id, effect);
    let ack = cmd::EFFECT.write_on(l, MOUSE, data.len() as u8, &data);
    let (after, raw) = l.read_light_raw(id, 0)?;
    if raw != level || !after.matches_effect(&effect) {
        ack?;
        anyhow::bail!("Zone {id} did not confirm live lighting");
    }
    Ok(())
}
