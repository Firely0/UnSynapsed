//! Stored settings may replace an external effect only on an explicit
//! lighting apply. Restoring live colors requires a fully decoded effect.
use super::*;
mod dock_game;
pub use dock_game::DockGame;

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

/// A reviewed stored dock scene. The editor groups several raw wave speeds
/// and brightness levels together, so its displayed values alone cannot
/// identify a stale edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockLight {
    pub light: Light,
    inventory: crate::pairing::Inventory,
    brightness: u8,
    effect: [u8; 10],
}

impl DockLight {
    pub fn matches_inventory(self, slots: Option<crate::pairing::Inventory>) -> bool {
        slots == Some(self.inventory)
    }

    const CHANGED: &str =
        "Dock lighting changed during selection. Refresh the dock before continuing.";
    const PAIRING: &str = "Receiver pairings changed. Check the receiver again.";

    fn read(link: &mut Link) -> Result<Self> {
        ensure!(
            link.pid == DOCK,
            "Lighting target changed. Refresh the device"
        );
        let inventory = crate::pairing::Inventory::read(link)?;
        ensure!(inventory.known(), Self::PAIRING);
        ensure!(
            inventory.standalone_dock(),
            "Wake the paired Naga V3 Pro and select its dock connection to edit lighting."
        );
        let registers = Self::stored(link, inventory)?;
        ensure!(
            crate::pairing::Inventory::read(link)? == inventory,
            Self::PAIRING
        );
        Ok(registers)
    }

    fn stored(link: &mut Link, inventory: crate::pairing::Inventory) -> Result<Self> {
        let (level, brightness) = link.brightness_sample(DOCK_ZONE, 1)?;
        let bytes = link.effect_report(DOCK_ZONE, 1)?;
        let light = Link::decode_effect(&bytes, 1, level)?.known()?;
        // decode_effect has validated the count and complete payload. Ignore
        // selector 0/1 echoes and unused fixed-width padding only.
        let mut effect = [0; 10];
        let used = 4 + usize::from(bytes[5]) * 3;
        effect[..used].copy_from_slice(&bytes[2..2 + used]);
        Ok(Self {
            light,
            inventory,
            brightness,
            effect,
        })
    }

    fn write(
        self,
        link: &mut Link,
        command: cmd::Command,
        data: &[u8],
        matches: impl Fn(Self) -> bool,
    ) -> Result<Self> {
        let ack = command.write_on(link, BASE, data.len() as u8, data);
        // A lost ACK can follow an applied change. Only the original state
        // may justify waiting for the read-back. Never repeat a SET, retry an
        // external conflict, or continue a second field on uncertain state.
        for ms in [15, 100, 320, 700, 1100] {
            thread::sleep(Duration::from_millis(ms));
            let seen = Self::read(link)
                .context("Could not verify the lighting controller. Refresh the device.")?;
            ensure!(seen.inventory == self.inventory, Self::PAIRING);
            if matches(seen) {
                return Ok(seen);
            }
            ensure!(seen == self, Self::CHANGED);
        }
        ack?;
        bail!("Could not verify the lighting controller. Refresh the device.")
    }
}

impl Link {
    /// Independent stored dock scene; never borrow a Naga profile or slot.
    /// Synapse product 241 registers dock region 15. Its quick-effect
    /// encoder maps breathing to 0/1/2 colors and wave speeds 1/3/5 to
    /// 75/40/15. The stored profile and zone also match the #42 trace.
    pub fn standalone_dock_light(
        &mut self,
        edit: Option<(DockLight, Light)>,
        permitted: impl Fn() -> bool,
    ) -> Result<DockLight> {
        let mut current = DockLight::read(self)?;
        let Some((expected, next)) = edit else {
            return Ok(current);
        };
        ensure!(current.inventory == expected.inventory, DockLight::PAIRING);
        ensure!(current == expected, DockLight::CHANGED);
        ensure!(
            matches!(next.effect, 1..=4 | 6) && next.level <= 100 && (1..=3).contains(&next.speed),
            "Invalid lighting setting"
        );
        let allowed = || -> Result<()> {
            ensure!(
                permitted(),
                "Manage device lighting is off in Settings → Lighting."
            );
            Ok(())
        };
        if !next.matches_effect(&current.light) {
            let data = effect_data(1, DOCK_ZONE, next);
            allowed()?;
            current = current.write(self, cmd::EFFECT, &data, |seen| {
                seen.brightness == current.brightness
                    && next.matches_effect(&seen.light)
                    && seen.effect[..3] == data[2..5]
            })?;
        }
        if next.brightness() != current.light.brightness() {
            let level = ((u16::from(next.brightness()) * 255 + 50) / 100) as u8;
            allowed()?;
            current = current.write(self, cmd::BRIGHTNESS, &[1, DOCK_ZONE, level], |seen| {
                seen.brightness == level && seen.effect == current.effect
            })?;
        }
        Ok(current)
    }

    fn effect_report(&mut self, id: u8, slot: u8) -> Result<Vec<u8>> {
        let (tx, key) = zone(id, slot);
        let b = cmd::EFFECT.read_on(self, tx, 12, &key)?;
        // Firmware can echo the live selector for the active stored effect.
        // The dock has one stored scene, independent of the mouse slot.
        ensure!(
            b.get(..2) == Some(&key)
                || (b.get(..2) == Some(&[0, id]) && (id == DOCK_ZONE || self.slot()? == slot)),
            "Wrong effect profile or zone"
        );
        Ok(b)
    }

    fn read_effect(&mut self, id: u8, slot: u8, level: u8) -> Result<Effect> {
        Self::decode_effect(&self.effect_report(id, slot)?, slot, level)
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

    fn brightness_sample(&mut self, id: u8, slot: u8) -> Result<(u8, u8)> {
        let (tx, key) = zone(id, slot);
        let a = cmd::BRIGHTNESS.read_on(self, tx, 3, &key)?;
        ensure!(
            a.len() == 3 && a[..2] == key,
            "Wrong brightness profile or zone"
        );
        let level = ((u16::from(a[2]) * 100 + 127) / 255) as u8;
        Ok((level, a[2]))
    }

    fn inspect_light(&mut self, id: u8, slot: u8) -> Result<(Effect, u8)> {
        let (level, raw) = self.brightness_sample(id, slot)?;
        Ok((self.read_effect(id, slot, level)?, raw))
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

    pub(super) fn apply_lights(&mut self, p: &Profile, check: &ApplyCheck) -> Result<bool> {
        if check.local_lighting {
            // The worker starts the reversible live scene after this check.
            check.verify(self)?;
            return Ok(false);
        }
        let slot = check.slot.context("Missing profile")?;
        let pending = self.stored_changes(p, check)?;
        let native = self.dim_before(p, check)?;
        if let Some(before) = native {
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
            self.confirm_setting("Lighting", |link| {
                Ok(Difference::light(l, link.read_light(id, slot)?))
            })?;
        }
        Ok(native.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    #[derive(Clone, Copy)]
    enum Fault {
        LostAck,
        Brightness,
        Speed,
        WrongSelector,
        ShortBrightness,
        LongEffect,
        Unpaired,
        MouseAsleep,
        UnknownSlot,
        PairKeyboard,
        PairNaga,
        SleepingNaga,
    }
    #[derive(Default)]
    struct DockRig {
        writes: RefCell<Vec<u8>>,
        payloads: RefCell<Vec<Vec<u8>>>,
        fault: Cell<Option<(usize, Fault)>>,
    }
    struct Standalone(Box<dyn Transport>, Rc<DockRig>);
    impl Transport for Standalone {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            assert_eq!(packet[1], BASE);
            if packet[6..8] != [0, 0xbf] {
                assert_eq!(packet[6], 15);
                assert!(matches!(packet[7], 2 | 4 | 0x82 | 0x84));
                assert_eq!(packet[8..10], [1, DOCK_ZONE]);
            }
            self.0.send(packet)?;
            if packet[7] < 128 {
                self.1.writes.borrow_mut().push(packet[7]);
                self.1
                    .payloads
                    .borrow_mut()
                    .push(packet[8..8 + usize::from(packet[5])].to_vec());
                if matches!(self.1.fault.get(), Some((_, Fault::LostAck))) {
                    bail!("Simulated lost acknowledgement");
                }
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut reply = self.0.recv()?;
            let fault = self
                .1
                .fault
                .get()
                .filter(|(n, _)| *n == self.1.writes.borrow().len())
                .map(|(_, fault)| fault);
            match reply[7] {
                0xbf => {
                    reply[5] = 7;
                    let mouse = match fault {
                        Some(Fault::MouseAsleep) => [0, 0, 0xe3],
                        Some(Fault::Unpaired) => [0, 255, 255],
                        Some(Fault::PairNaga) => [1, 0, 232],
                        Some(Fault::SleepingNaga) => [0, 0, 232],
                        _ => [1, 0, 0xe3],
                    };
                    let other = match fault {
                        Some(Fault::PairKeyboard) => [1, 2, 0x90],
                        Some(Fault::UnknownSlot) => [1, 2, 0xff],
                        _ => [0, 255, 255],
                    };
                    reply[8] = 2;
                    reply[9..12].copy_from_slice(&mouse);
                    reply[12..15].copy_from_slice(&other);
                }
                0x84 if matches!(fault, Some(Fault::Brightness)) => reply[10] = 99,
                0x82 if matches!(fault, Some(Fault::Speed)) => reply[12] = 40,
                0x82 if matches!(fault, Some(Fault::WrongSelector)) => reply[8] = 2,
                0x82 if matches!(fault, Some(Fault::LongEffect)) => reply[5] = 13,
                0x84 if matches!(fault, Some(Fault::ShortBrightness)) => reply[5] = 2,
                _ => return Ok(reply),
            }
            reply[88] = reply[2..88].iter().fold(0, |sum, byte| sum ^ byte);
            Ok(reply)
        }
    }
    fn standalone() -> Result<(Link, Rc<DockRig>)> {
        let mut link = crate::simulation::mock(false);
        cmd::EFFECT.write_on(&mut link, BASE, 6, &[1, DOCK_ZONE, 4, 1, 45, 0])?;
        let rig = Rc::new(DockRig::default());
        link.io = Box::new(Standalone(link.io, rig.clone()));
        Ok((link, rig))
    }

    #[test]
    fn standalone_dock_rejects_stale_edits_even_when_display_values_match() -> Result<()> {
        let (mut link, rig) = standalone()?;
        let before = link.standalone_dock_light(None, || true)?;
        let next = Light {
            level: 80,
            ..before.light
        };
        for change in [
            Fault::Brightness,
            Fault::Speed,
            Fault::PairKeyboard,
            Fault::MouseAsleep,
            Fault::Unpaired,
        ] {
            rig.fault.set(Some((0, change)));
            assert_eq!(
                link.standalone_dock_light(None, || true)?.light,
                before.light
            );
            assert!(
                link.standalone_dock_light(Some((before, next)), || true)
                    .is_err()
            );
        }
        for change in [
            Fault::PairNaga,
            Fault::SleepingNaga,
            Fault::WrongSelector,
            Fault::ShortBrightness,
            Fault::LongEffect,
            Fault::UnknownSlot,
        ] {
            rig.fault.set(Some((0, change)));
            assert!(link.standalone_dock_light(None, || true).is_err());
            assert!(
                link.standalone_dock_light(Some((before, next)), || true)
                    .is_err()
            );
        }
        link.pid = DONGLE;
        rig.fault.set(None);
        assert!(
            link.standalone_dock_light(Some((before, next)), || true)
                .is_err()
        );
        assert!(rig.writes.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn standalone_dock_preserves_wave_timing_on_a_brightness_edit() -> Result<()> {
        let (mut link, rig) = standalone()?;
        let before = link.standalone_dock_light(None, || true)?;
        let next = Light {
            level: 80,
            ..before.light
        };
        for invalid in [
            Light { effect: 9, ..next },
            Light { speed: 0, ..next },
            Light { level: 101, ..next },
        ] {
            assert!(
                link.standalone_dock_light(Some((before, invalid)), || true)
                    .is_err()
            );
        }
        assert_eq!(
            link.standalone_dock_light(Some((before, before.light)), || true)?,
            before
        );
        assert!(rig.writes.borrow().is_empty());
        let after = link.standalone_dock_light(Some((before, next)), || true)?;
        assert_eq!(after.light, next);
        assert_eq!(after.effect[2], 45);
        assert_eq!(after.brightness, 204);
        assert_eq!(*rig.writes.borrow(), [4]);
        assert_eq!(*rig.payloads.borrow(), [vec![1, 15, 204]]);
        Ok(())
    }

    #[test]
    fn standalone_dock_stored_effects_use_the_base_and_one_zone() -> Result<()> {
        for (effect, random, speed, data) in [
            (1, false, 2, vec![1, 15, 1, 0, 0, 1, 10, 20, 30]),
            (2, true, 2, vec![1, 15, 2, 0, 0, 0]),
            (2, false, 2, vec![1, 15, 2, 1, 0, 1, 10, 20, 30]),
            (3, false, 2, vec![1, 15, 3, 0, 0, 0]),
            (4, false, 1, vec![1, 15, 4, 2, 75, 0]),
            (4, false, 2, vec![1, 15, 4, 2, 40, 0]),
            (4, false, 3, vec![1, 15, 4, 2, 15, 0]),
            (6, false, 2, vec![1, 15, 2, 2, 0, 2, 10, 20, 30, 40, 50, 60]),
        ] {
            let (mut link, rig) = standalone()?;
            let before = link.standalone_dock_light(None, || false)?;
            let next = Light {
                effect,
                random,
                speed,
                reverse: true,
                rgb: [10, 20, 30],
                alt: [40, 50, 60],
                ..before.light
            };
            let after = link.standalone_dock_light(Some((before, next)), || true)?;
            assert!(next.matches_device(&after.light));
            assert_eq!(*rig.writes.borrow(), [2]);
            assert_eq!(*rig.payloads.borrow(), [data]);
            assert_eq!(link.standalone_dock_light(None, || false)?, after);
        }
        Ok(())
    }

    #[test]
    fn standalone_dock_stops_on_lighting_opt_out_or_a_radio_change() -> Result<()> {
        let (mut link, rig) = standalone()?;
        let before = link.standalone_dock_light(None, || false)?;
        let next = Light {
            effect: 1,
            level: 80,
            ..before.light
        };
        assert!(
            link.standalone_dock_light(Some((before, next)), || false)
                .is_err()
        );
        assert!(rig.writes.borrow().is_empty());
        let result =
            link.standalone_dock_light(Some((before, next)), || rig.writes.borrow().is_empty());
        assert!(result.is_err());
        assert_eq!(*rig.writes.borrow(), [2]);
        let after = link.standalone_dock_light(None, || false)?;
        assert!(next.matches_effect(&after.light));
        assert_eq!(after.brightness, before.brightness);
        rig.fault.set(Some((1, Fault::Unpaired)));
        assert!(
            link.standalone_dock_light(Some((after, next)), || true)
                .is_err()
        );
        let refreshed = link.standalone_dock_light(None, || false)?;
        assert_eq!(refreshed.light, after.light);
        assert_eq!(*rig.writes.borrow(), [2]);
        Ok(())
    }

    #[test]
    fn standalone_dock_checks_each_write_and_never_repeats_a_lost_ack() -> Result<()> {
        for change in [
            Fault::Brightness,
            Fault::WrongSelector,
            Fault::PairKeyboard,
            Fault::PairNaga,
            Fault::MouseAsleep,
            Fault::Unpaired,
            Fault::LostAck,
        ] {
            let (mut link, rig) = standalone()?;
            let before = link.standalone_dock_light(None, || true)?;
            let next = Light {
                effect: 1,
                level: 80,
                ..before.light
            };
            rig.fault.set(Some((1, change)));
            let result = link.standalone_dock_light(Some((before, next)), || true);
            if matches!(change, Fault::LostAck) {
                assert!(next.matches_device(&result?.light));
                assert_eq!(*rig.writes.borrow(), [2, 4]);
            } else {
                assert!(result.is_err());
                assert_eq!(*rig.writes.borrow(), [2]);
            }
        }
        let (mut link, rig) = standalone()?;
        let before = link.standalone_dock_light(None, || true)?;
        rig.fault.set(Some((1, Fault::PairKeyboard)));
        let next = Light {
            level: 80,
            ..before.light
        };
        assert!(
            link.standalone_dock_light(Some((before, next)), || true)
                .is_err()
        );
        assert_eq!(*rig.writes.borrow(), [4]);
        Ok(())
    }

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
