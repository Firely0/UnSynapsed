//! Stored settings may replace an external effect only on an explicit
//! lighting apply. Restoring live colors requires a fully decoded effect.
use super::*;
pub fn effect_data(store: u8, zone: u8, l: Light) -> Vec<u8> {
    let (effect, option, rate, count) = match l.effect {
        1 => (1, 0, 0, 1),
        2 if l.random => (2, 0, 0, 0),
        2 => (2, 1, 0, 1),
        3 => (3, 0, 0, 0),
        4 => (
            4,
            1 + l.reverse as u8,
            match l.speed {
                1 => 75,
                3 => 15,
                _ => 40,
            },
            0,
        ),
        5 => (5, 0, l.speed, 1),
        6 => (2, 2, 0, 2),
        _ => (0, 0, 0, 0),
    };
    let mut out = vec![store, zone, effect, option, rate, count];
    if count > 0 {
        out.extend(l.rgb)
    }
    if count == 2 {
        out.extend(l.alt)
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    Known(Light),
    External(u8),
}

struct Change {
    id: u8,
    next: Light,
    before: (Effect, u8),
}

impl Effect {
    fn known(self) -> Result<Light> {
        match self {
            Self::Known(value) => Ok(value),
            Self::External(id) => bail!("External lighting effect {id}"),
        }
    }
}

fn zone(id: u8, slot: u8) -> (u8, [u8; 2]) {
    if id == DOCK_ZONE {
        (BASE, [u8::from(slot != 0), id])
    } else {
        (MOUSE, [slot, id])
    }
}

impl Link {
    /// Independent stored dock scene; never borrow a Naga profile or slot.
    pub fn standalone_dock_light(&mut self, edit: Option<(Light, Light)>) -> Result<Light> {
        ensure!(self.pid == DOCK, "Expected Mouse Dock V2 Pro");
        let inventory = crate::pairing::Inventory::read(self)?;
        ensure!(
            inventory.known() && !inventory.devices().any(|d| d.pid == DONGLE),
            "Use the Naga dock lighting page while Naga is paired"
        );
        let (before, raw) = self.read_light_raw(DOCK_ZONE, 1)?;
        if let Some((expected, next)) = edit {
            ensure!(
                matches!(next.effect, 1..=4 | 6)
                    && next.level <= 100
                    && (1..=3).contains(&next.speed),
                "Unsupported dock effect"
            );
            ensure!(
                before == expected,
                "Dock lighting changed. Refresh lighting"
            );
            ensure!(
                crate::pairing::Inventory::read(self)? == inventory,
                "Dock pairing changed"
            );
            if !next.matches_effect(&before) {
                let data = effect_data(1, DOCK_ZONE, next);
                cmd::EFFECT.write_on(self, BASE, data.len() as u8, &data)?;
            }
            if next.brightness() != before.brightness() {
                ensure!(
                    crate::pairing::Inventory::read(self)? == inventory,
                    "Dock pairing changed"
                );
                let level = ((u16::from(next.brightness()) * 255 + 50) / 100) as u8;
                if level != raw {
                    cmd::BRIGHTNESS.write_on(self, BASE, 3, &[1, DOCK_ZONE, level])?;
                }
            }
            self.confirm(
                |link| Ok(next.matches_device(&link.read_light(DOCK_ZONE, 1)?)),
                "Dock lighting",
            )?;
        }
        self.read_light(DOCK_ZONE, 1)
    }

    fn read_effect(&mut self, id: u8, slot: u8, level: u8) -> Result<Effect> {
        let (tx, key) = zone(id, slot);
        let b = cmd::EFFECT.read_on(self, tx, 12, &key)?;
        // Firmware can echo the live selector for the active stored effect.
        // The dock has one stored scene, independent of the mouse slot.
        ensure!(
            b.get(..2) == Some(&key)
                || (b.get(..2) == Some(&[0, id]) && (id == DOCK_ZONE || self.slot()? == slot)),
            "Wrong effect profile or zone"
        );
        Self::decode_effect(&b, slot, level)
    }

    // On the V3 an inactive profile can answer 0F/82 with selector 0
    // even when returning its own stored colors. Require the expected
    // profile and zone in the accompanying brightness reply.
    pub(super) fn onboard_effect(&mut self, id: u8, slot: u8) -> Result<Light> {
        ensure!(
            (1..=5).contains(&slot) && id != DOCK_ZONE,
            "Invalid mouse lighting target"
        );
        let key = [slot, id];
        let brightness = cmd::BRIGHTNESS.read(self, 3, &key)?;
        ensure!(
            brightness.len() == 3 && brightness[..2] == key,
            "Wrong brightness profile or zone"
        );
        let b = cmd::EFFECT.read(self, 12, &key)?;
        ensure!(
            b.get(..2) == Some(&key) || b.get(..2) == Some(&[0, id]),
            "Wrong effect profile or zone"
        );
        let level = ((u16::from(brightness[2]) * 100 + 127) / 255) as u8;
        Self::decode_effect(&b, slot, level)?.known()
    }

    fn decode_effect(b: &[u8], slot: u8, level: u8) -> Result<Effect> {
        let [_, _, effect, dir, speed, n] = number(b, 0)?;
        // Accept compact replies and fixed-width reports. An unrecognized
        // code does not excuse a truncated or malformed color payload.
        ensure!(
            n <= 2 && (b.len() == 6 + 3 * usize::from(n) || b.len() == 12),
            "Invalid effect payload"
        );
        match effect {
            // These stored modes have no configurable RGB inputs. Some
            // controllers leave an unused palette. Require all its bytes
            // above, but do not mistake them for an active static color.
            // Live restoration cannot reproduce an extra palette losslessly.
            0 | 3 | 4 => ensure!(
                slot != 0 || n == 0,
                "Cannot restore extra live effect colors"
            ),
            1 | 5 => ensure!(n == 1, "Missing effect color"),
            2 => (),
            other => return Ok(Effect::External(other)),
        }
        let mut l = Light {
            level,
            effect,
            reverse: effect == 4 && dir == 2,
            random: effect == 2 && n == 0,
            ..Light::default()
        };
        if effect == 5 {
            l.speed = speed.clamp(1, 3)
        }
        if effect == 4 {
            l.speed = match speed {
                0..=29 => 3,
                30..=55 => 2,
                _ => 1,
            }
        }
        if matches!(effect, 1 | 2 | 5) && n > 0 {
            l.rgb = number(b, 6)?;
        }
        if effect == 2 && n == 2 {
            l.alt = number(b, 9)?;
            l.effect = 6
        }
        if slot == 0 {
            // The editor groups several wave speeds and clamps reactive
            // timings. A live effect must be restorable without rounding.
            // Ignore only the unused padding of a fixed-size response.
            ensure!(
                b.starts_with(&effect_data(0, b[1], l)),
                "Cannot preserve the exact live effect on zone {}",
                b[1]
            );
        }
        Ok(Effect::Known(l))
    }

    fn inspect_light(&mut self, id: u8, slot: u8) -> Result<(Effect, u8)> {
        let (tx, key) = zone(id, slot);
        let a = cmd::BRIGHTNESS.read_on(self, tx, 3, &key)?;
        ensure!(
            a.len() == 3 && a[..2] == key,
            "Wrong brightness profile or zone"
        );
        let level = ((u16::from(a[2]) * 100 + 127) / 255) as u8;
        Ok((self.read_effect(id, slot, level)?, a[2]))
    }

    pub fn read_light_raw(&mut self, id: u8, slot: u8) -> Result<(Light, u8)> {
        let (effect, raw) = self.inspect_light(id, slot)?;
        Ok((effect.known()?, raw))
    }

    pub(crate) fn read_light(&mut self, id: u8, slot: u8) -> Result<Light> {
        Ok(self.read_light_raw(id, slot)?.0)
    }

    pub(crate) fn confirm_live_color(&mut self, id: u8, expected: Light) -> Result<()> {
        let actual = self.read_effect(id, 0, expected.level)?.known()?;
        ensure!(
            expected.matches_effect(&actual),
            "Zone {id} did not confirm live lighting"
        );
        Ok(())
    }

    pub(super) fn check_lights(&mut self, p: &Profile, check: &ApplyCheck) -> Result<()> {
        for (&id, &light) in &p.lights {
            if check.local_lighting && check.fields.zones & (1 << id) != 0 {
                let (live, _) = self
                    .read_light_raw(id, 0)
                    .with_context(|| format!("Cannot verify local lighting for zone {id}"))?;
                let (_, before) = check
                    .fields
                    .baseline
                    .as_ref()
                    .and_then(|zones| zones.iter().find(|(zone, _)| *zone == id))
                    .context("No verified live lighting baseline")?;
                // Animated frames are checked against the last color sent by
                // LiveEffects, not the user's animation parameters.
                ensure!(
                    before.live() || before.matches_device(&live),
                    "Zone {id} changed. Refresh lighting"
                );
            }
            if !light.live() {
                continue;
            }
            ensure!(
                (id == DOCK_ZONE) == (p.target == Target::Dock)
                    && (id != DOCK_ZONE || route(self.pid).paired().is_some()),
                "Wrong live lighting target"
            );
            ensure!(
                Light::available(light.effect, id == DOCK_ZONE),
                "This system cannot run the selected live lighting effect"
            );
            self.read_light_raw(id, 0).with_context(|| format!(
                "Cannot back up live zone {id}. Stop other lighting controllers before using a live effect"
            ))?;
        }
        // Check again at commit time. Resolving local macros can take seconds.
        if !check.local_lighting {
            self.stored_changes(p, check)?;
        }
        if check.automatic {
            self.dim_before(p, check)?;
        }
        Ok(())
    }

    fn stored_changes(&mut self, p: &Profile, check: &ApplyCheck) -> Result<Vec<Change>> {
        let slot = check.slot.context("Missing profile")?;
        let mut pending = Vec::new();
        for (&id, &l) in &p.lights {
            if (check.automatic && check.fields.zones & (1 << id) == 0)
                || (!check.automatic && l.live())
                || (id == DOCK_ZONE && route(self.pid).paired().is_none())
            {
                continue;
            }
            let before = self
                .inspect_light(id, slot)
                .with_context(|| format!("Cannot read zone {id}"))?;
            match before.0 {
                Effect::Known(old) if l.matches_device(&old) => continue,
                Effect::External(code) if check.automatic || check.area != Area::Lights => bail!(
                    "Zone {id} uses external effect {code}. Apply Lighting separately to replace it."
                ),
                Effect::Known(old) if check.automatic => {
                    // Changing one part of a zone can rewrite its entire
                    // effect. Never build that write from a stale reading.
                    let baseline = check
                        .fields
                        .baseline
                        .as_ref()
                        .and_then(|zones| zones.iter().find(|(zone, _)| *zone == id))
                        .with_context(|| {
                            format!("Zone {id} has no verified settings. Refresh lighting")
                        })?;
                    ensure!(
                        baseline.1.matches_device(&old),
                        "Zone {id} changed. Refresh lighting"
                    );
                    if l.live() {
                        continue;
                    }
                }
                _ => (),
            }
            pending.push(Change {
                id,
                next: l,
                before,
            });
        }
        Ok(pending)
    }

    fn dim_before(&mut self, p: &Profile, check: &ApplyCheck) -> Result<Option<(bool, usize)>> {
        if p.target != Target::Mouse || !check.fields.dim {
            return Ok(None);
        }
        let before = self.smart_dim(check.slot.context("Missing profile")?).ok();
        if check.automatic {
            // None means host dimming was in use. Do not silently change
            // between host and native dimming during an edit.
            ensure!(
                before == check.fields.native_dim,
                "Smart Dimming changed. Refresh lighting"
            );
        }
        Ok(before)
    }

    pub(super) fn apply_lights(&mut self, p: &Profile, check: &ApplyCheck) -> Result<()> {
        if check.local_lighting {
            // The worker starts the reversible live scene after this check.
            return check.verify(self);
        }
        let slot = check.slot.context("Missing profile")?;
        let pending = self.stored_changes(p, check)?;
        if let Some(before) = self.dim_before(p, check)? {
            self.set_smart_dim(slot, before, &p.options, check)?;
        }
        for Change {
            id,
            next: l,
            before,
        } in pending
        {
            let (tx, [store, _]) = zone(id, slot);
            self.verify()?;
            ensure!(self.slot()? == slot, "Lighting slot changed");
            ensure!(
                self.inspect_light(id, slot)? == before,
                "Zone {id} changed. Refresh lighting"
            );
            check.verify_profile(self)?;
            let data = effect_data(store, id, l);
            cmd::EFFECT.write_on(self, tx, data.len() as u8, &data)?;
            let level = ((u16::from(l.brightness()) * 255 + 50) / 100) as u8;
            check.verify_profile(self)?;
            cmd::BRIGHTNESS.write_on(self, tx, 3, &[store, id, level])?;
            self.confirm(
                |link| Ok(l.matches_device(&link.read_light(id, slot)?)),
                "Lighting",
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The mock echoes a live selector for a stored effect, as the dock does.
    #[test]
    fn stored_colorless_modes_accept_complete_unused_palettes_only() {
        let mut l = crate::simulation::mock(false);
        for mode in [0, 3, 4] {
            for n in 0..=2 {
                let mut raw = vec![1, 4, mode, 0, 0, n];
                raw.resize(6 + 3 * usize::from(n), 77);
                for size in [raw.len(), 12] {
                    raw.resize(size, 0);
                    cmd::EFFECT.write(&mut l, size as u8, &raw).unwrap();
                    assert_eq!(l.read_light(4, 1).unwrap().effect, mode);
                }
            }
            for bad in [
                vec![1, 4, mode, 0, 0, 1],
                vec![1, 4, mode, 0, 0, 2, 1, 2, 3],
                vec![1, 4, mode, 0, 0, 3, 0, 0, 0, 0, 0, 0],
            ] {
                cmd::EFFECT.write(&mut l, bad.len() as u8, &bad).unwrap();
                assert!(l.read_light(4, 1).is_err());
            }
            cmd::EFFECT
                .write(&mut l, 9, &[0, 4, mode, 0, 0, 1, 50, 60, 70])
                .unwrap();
            assert!(l.read_light_raw(4, 0).is_err());
        }
    }
    #[test]
    fn observed_dock_live_mode_is_never_assumed_restorable() {
        let mut l = crate::simulation::mock(false);
        cmd::EFFECT
            .write_on(&mut l, BASE, 12, &[0, 15, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            .unwrap();
        let mut p = Profile {
            target: Target::Dock,
            ..Default::default()
        };
        p.lights.insert(
            15,
            Light {
                effect: 8,
                ..Default::default()
            },
        );
        let error = l.prepare_apply(Area::Lights, &p).err().unwrap();
        assert!(format!("{error:#}").contains("External lighting effect 8"));
    }
}
