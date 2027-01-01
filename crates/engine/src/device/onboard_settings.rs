//! Persistent controls on the V3. The first byte of each report is an
//! allocated profile, never the live selector or an implicit default slot.
use super::*;

struct Destination<'a> {
    key: &'a Slot,
    active: u8,
}

impl Destination<'_> {
    fn check(&self, link: &mut Link) -> Result<()> {
        link.verify()?;
        let ids = link.onboard_ids()?;
        ensure!(
            ids.contains(&self.key.id) && ids.contains(&self.active),
            "Mouse profiles changed while saving slot {}",
            self.key.id
        );
        link.verify_mouse_key(self.key)?;
        ensure!(
            link.slot()? == self.active,
            "Mouse profiles changed while saving slot {}",
            self.key.id
        );
        Ok(())
    }

    fn write(&self, link: &mut Link, command: cmd::Command, bytes: &[u8]) -> Result<()> {
        ensure!(
            bytes.first() == Some(&self.key.id),
            "Wrong profile selector"
        );
        self.check(link)?;
        command.write(link, bytes.len() as u8, bytes)
    }
}

struct Settings {
    dpi: [u16; 2],
    stages: (usize, Vec<[u16; 2]>),
    wheel: [u8; 6],
    rate: u16,
    dim: (bool, usize),
    lights: BTreeMap<u8, Light>,
}

const WHEEL: [(cmd::Command, &str); 6] = [
    (cmd::WHEEL_MODE, "wheel mode"),
    (cmd::WHEEL_STAGES, "enabled wheel modes"),
    (cmd::WHEEL_SENSITIVITY, "Smart-Reel sensitivity"),
    (cmd::SMART_REEL, "Smart-Reel"),
    (cmd::WHEEL_SPEED, "scroll acceleration level"),
    (cmd::WHEEL_ACCELERATION, "scroll acceleration"),
];

pub(super) fn scalar(link: &mut Link, slot: u8, command: cmd::Command) -> Result<u8> {
    let [echo, value] = command.read(link, 2, &[slot])?[..] else {
        bail!("Malformed onboard setting");
    };
    ensure!(echo == slot, "Wrong onboard setting profile");
    Ok(value)
}

pub(super) fn dpi(link: &mut Link, slot: u8) -> Result<[u16; 2]> {
    let data = cmd::DPI.read(link, 7, &[slot])?;
    ensure!(
        data.len() == 7 && data[0] == slot,
        "Invalid onboard DPI response"
    );
    let xy = [word(&data, 1)?, word(&data, 3)?];
    ensure!(
        xy.iter()
            .all(|v| (100..=route(link.pid).model.max_dpi).contains(v)),
        "Invalid onboard DPI"
    );
    Ok(xy)
}

impl Settings {
    fn desired(r: Route, p: &Profile) -> Result<Self> {
        ensure!(
            p.target == Target::Mouse,
            "Only mouse profiles can be stored on the mouse"
        );
        p.validate(&r)?;
        let free = p.enabled & 2 != 0;
        // Store the desktop value only. Automatic overrides belong to the host.
        let rate = p.rates(r.id)[0];
        let lights = p
            .lights
            .iter()
            .filter(|(id, light)| **id != DOCK_ZONE && !light.live())
            .map(|(&id, &light)| (id, light))
            .collect();
        Ok(Self {
            dpi: p.stages[p.active],
            stages: (p.active, p.stages.clone()),
            wheel: [
                p.mode,
                p.enabled,
                p.sensitivity,
                u8::from(free && p.reel),
                p.speed,
                u8::from(free && p.accel),
            ],
            rate,
            dim: (p.options.dim, p.options.percent),
            lights,
        })
    }

    fn read_wheel(link: &mut Link, slot: u8) -> Result<[u8; 6]> {
        let mut wheel = [0; 6];
        for ((cmd, name), v) in WHEEL.into_iter().zip(&mut wheel) {
            *v = scalar(link, slot, cmd).with_context(|| format!("Could not read {name}"))?;
        }
        ensure!((1..=7).contains(&wheel[1]), "Invalid enabled wheel modes");
        Ok(wheel)
    }

    // Read every requested setting before changing any of them. Other
    // profiles may contain unknown lighting effects or uninitialized modes.
    fn read(&self, link: &mut Link, slot: u8) -> Result<Self> {
        let wheel = Self::read_wheel(link, slot)?;
        let mut lights = BTreeMap::new();
        for &id in self.lights.keys() {
            lights.insert(
                id,
                link.onboard_effect(id, slot)
                    .with_context(|| format!("Cannot read lighting zone {id}"))?,
            );
        }
        Ok(Self {
            dpi: dpi(link, slot)?,
            stages: link.read_stages(slot)?,
            wheel,
            rate: link.rate_at(slot)?,
            dim: link.smart_dim(slot)?,
            lights,
        })
    }
}

impl Link {
    // Read persistent selectors only. Live state, the dock and the editor
    // can all describe a different profile from the one being exported.
    pub(super) fn stored_profile(
        &mut self,
        key: &Slot,
        warnings: &mut Vec<String>,
    ) -> Result<Profile> {
        let slot = key.id;
        let r = self.polling_route();
        let (active, stages) = self.read_stages(slot)?;
        // Portable profiles keep the stage table and active stage. A
        // separate out-of-stage DPI value cannot be restored from that file.
        match dpi(self, slot) {
            Ok(value) if value == stages[active] => {}
            Ok([x, y]) => warnings.push(format!(
                "The slot also reports {x} × {y} DPI. The export keeps the selected DPI stage."
            )),
            Err(e) => warnings.push(format!("Exporting the DPI stages only · {e:#}")),
        }
        let [mode, enabled, sensitivity, reel, speed, accel] = Settings::read_wheel(self, slot)?;
        let mut p = Profile {
            name: key.label.clone(),
            active,
            stages,
            enabled,
            sensitivity,
            reel: reel != 0,
            speed,
            accel: accel != 0,
            ..Profile::default()
        };
        if mode < 3 && enabled & (1 << mode) != 0 {
            p.mode = mode;
        } else {
            p.mode = enabled.trailing_zeros() as u8;
            warnings
                .push("The wheel mode is unset. The first enabled mode will be selected.".into());
        }
        (p.options.dim, p.options.percent) = self.smart_dim(slot)?;
        p.hz = self
            .rate_at(slot)
            .context("Cannot export the saved polling rate")?;
        for &(id, name) in r.model.zones {
            match self.onboard_effect(id, slot) {
                Ok(light) => {
                    p.lights.insert(id, light);
                }
                Err(e) => warnings.push(format!("Skipped {name} lighting · {e:#}")),
            }
        }
        p.validate(&r)?;
        Ok(p)
    }

    pub(crate) fn store_profile_settings(
        &mut self,
        key: &Slot,
        active: u8,
        p: &Profile,
    ) -> Result<()> {
        let slot = key.id;
        ensure!((1..=5).contains(&slot), "Invalid onboard slot");
        let dest = Destination { key, active };
        let new = Settings::desired(self.polling_route(), p)?;
        dest.check(self)?;
        let mut old = new.read(self, slot)?;
        if old.rate != new.rate {
            self.check_polling_link(new.rate)?;
        }
        if old.stages != new.stages {
            let table = stage_data(slot, p);
            dest.write(self, cmd::DPI_STAGES, &table)?;
            self.confirm(
                |l| Ok(l.read_stages(slot)? == new.stages),
                "Onboard DPI stages",
            )?;
            old.dpi = dpi(self, slot)?;
        }
        if old.dpi != new.dpi {
            let [a, b] = new.dpi[0].to_be_bytes();
            let [c, d] = new.dpi[1].to_be_bytes();
            dest.write(self, cmd::DPI, &[slot, a, b, c, d, 0, 0])?;
            self.confirm(|l| Ok(dpi(l, slot)? == new.dpi), "Onboard DPI")?;
        }
        if old.rate != new.rate {
            self.save_rate(slot, old.rate, new.rate, |link| dest.check(link))?;
        }
        let mut set = |cmd, value, name: &str| -> Result<()> {
            dest.write(self, cmd, &[slot, value])?;
            self.confirm(|l| Ok(scalar(l, slot, cmd)? == value), name)
        };
        // Allow the intended mode before switching. Narrow the mask only
        // after the wheel has confirmed the intended selection.
        let bit = 1 << p.mode;
        if old.wheel[1] & bit == 0 {
            old.wheel[1] |= bit;
            set(cmd::WHEEL_STAGES, old.wheel[1], "Enabled wheel modes")?;
        }
        for ((cmd, name), (prior, value)) in
            WHEEL.into_iter().zip(old.wheel.into_iter().zip(new.wheel))
        {
            if prior != value {
                set(cmd, value, name)?;
            }
        }
        if old.dim != new.dim {
            dest.write(
                self,
                cmd::SMART_DIMMING,
                &[slot, u8::from(new.dim.0), 2 - new.dim.1 as u8],
            )?;
            self.confirm(
                |l| Ok(l.smart_dim(slot)? == new.dim),
                "Onboard Smart Dimming",
            )?;
        }
        for (&id, &light) in &new.lights {
            let mut before = old.lights[&id];
            if !light.matches_effect(&before) {
                dest.write(self, cmd::EFFECT, &effect_data(slot, id, light))?;
                self.confirm(
                    |l| Ok(light.matches_effect(&l.onboard_effect(id, slot)?)),
                    "Onboard effect",
                )?;
                before = self.onboard_effect(id, slot)?;
            }
            if before.brightness() != light.brightness() {
                let level = ((u16::from(light.brightness()) * 255 + 50) / 100) as u8;
                dest.write(self, cmd::BRIGHTNESS, &[slot, id, level])?;
                self.confirm(
                    |l| Ok(light.matches_device(&l.onboard_effect(id, slot)?)),
                    "Onboard brightness",
                )?;
            }
        }
        dest.check(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Transport;
    use crate::simulation::{header_page, named_bank};

    struct Mouse {
        reply: [u8; 90],
        store: BTreeMap<(u8, u8), Vec<u8>>,
        active: u8,
        changed_slot: bool,
    }

    impl Transport for Mouse {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            let address = (packet[6], packet[7]);
            let data = &packet[8..8 + usize::from(packet[5])];
            let mut result = match address {
                (0, 0xbf) => vec![1, 1, 0, DONGLE as u8],
                (5, 0x8a) => vec![5],
                (5, 0x80) => vec![2],
                (5, 0x81) => vec![5, 1, 3],
                (5, 0x88) => header_page(packet, &named_bank(3)),
                (5, 0x84) => vec![if self.changed_slot && !self.store.is_empty() {
                    3
                } else {
                    self.active
                }],
                (4, 0x85) if data[0] == 0 => {
                    let mut live = vec![0, 6, 64, 6, 64, 0, 0];
                    if self.active == 3 {
                        if let Some(saved) = self.store.get(&address) {
                            live[1..].copy_from_slice(&saved[1..]);
                        } else if let Some(table) = self.store.get(&(4, 0x86)) {
                            // A stage update can change live DPI before the
                            // separate profile register has been saved.
                            let offset = 4 + 7 * usize::from(table[1] - 1);
                            live[1..5].copy_from_slice(&table[offset..offset + 4]);
                        }
                    }
                    live
                }
                (class, op) if op < 128 => {
                    assert_eq!(packet[1], MOUSE);
                    assert_eq!(data[0], 3, "Changed a different profile");
                    assert!(matches!(
                        address,
                        (4, 5 | 6) | (2, 0x30) | (15, 2 | 4) | (7, 0x13) | (0, 0x40)
                    ));
                    if class == 15 {
                        assert_eq!(data[1], 4);
                    }
                    assert!(
                        self.store
                            .insert((class, op | 128), data.to_vec())
                            .is_none(),
                        "Repeated write"
                    );
                    data.to_vec()
                }
                _ if self.store.contains_key(&address) => self.store[&address].clone(),
                (0, 0xc0) => vec![3, 8],
                (4, 0x85) => vec![3, 6, 64, 6, 64, 0, 0],
                (4, 0x86) => vec![3, 1, 1, 1, 6, 64, 6, 64, 0, 0],
                (2, 0xb0) => vec![3, 255],
                (21, 0x8b) => vec![3, 7],
                (2, 0x96 | 0x97) => vec![3, 0],
                (2, 0xa2 | 0xa3) => vec![3, 2],
                (7, 0x93) => vec![3, 1, 1],
                (15, 0x82) => vec![0, 4, 3, 1, 40, 1, 0, 255, 0, 0, 255, 0],
                (15, 0x84) => vec![3, 4, 85],
                _ => panic!("Unexpected request {address:?}"),
            };
            if address == (15, 0x82) {
                result[0] = 0;
            }
            self.reply = *packet;
            self.reply[0] = 2;
            self.reply[5] = result.len() as u8;
            self.reply[8..8 + result.len()].copy_from_slice(&result);
            self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }

        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    fn mouse(active: u8, changed_slot: bool) -> Link {
        Link {
            pid: DOCK,
            io: Box::new(Mouse {
                reply: [0; 90],
                store: BTreeMap::new(),
                active,
                changed_slot,
            }),
        }
    }

    #[test]
    fn inactive_slot_keeps_receiver_live_and_unchanged_values_untouched() {
        let mut link = mouse(1, false);
        let mut p = Profile {
            stages: vec![[2600, 2200]],
            active: 0,
            hz: 8000,
            ..Profile::default()
        };
        p.options.dim = false;
        p.lights.insert(
            4,
            Light {
                level: 10,
                effect: 1,
                rgb: [0, 255, 0],
                ..Light::default()
            },
        );
        p.lights.insert(DOCK_ZONE, Light::default());
        p.lights.insert(
            1,
            Light {
                effect: 10,
                ..Light::default()
            },
        );
        link.store_profile_settings(&named_bank(3), 1, &p).unwrap();
        let saved = Settings::desired(link.polling_route(), &p)
            .unwrap()
            .read(&mut link, 3)
            .unwrap();
        assert_eq!(saved.dpi, [2600, 2200]);
        assert_eq!(saved.rate, 8000);
        assert_eq!(saved.stages, (0, p.stages.clone()));
        assert_eq!(saved.wheel[0], 0);
        assert_eq!(saved.dim, (false, 1));
        assert!(p.lights[&4].matches_device(&saved.lights[&4]));
        link.store_profile_settings(&named_bank(3), 1, &p).unwrap();
    }

    #[test]
    fn replacing_an_inactive_bank_with_the_same_name_blocks_settings() {
        let mut link = mouse(1, false);
        let mut old = named_bank(3);
        old.identity = Some([9; 16]);
        let error = link
            .store_profile_settings(&old, 1, &Profile::default())
            .unwrap_err();
        assert!(error.to_string().contains("replaced"));
        // The mock rejects repeated writes, including a partial earlier save.
        link.store_profile_settings(&named_bank(3), 1, &Profile::default())
            .unwrap();
    }

    #[test]
    fn missing_profile_or_switch_during_review_stops_storage() {
        let mut link = mouse(1, true);
        let p = Profile::default();
        assert!(link.store_profile_settings(&named_bank(0), 1, &p).is_err());
        assert!(link.store_profile_settings(&named_bank(2), 1, &p).is_err());
        let error = link
            .store_profile_settings(&named_bank(3), 1, &p)
            .unwrap_err();
        assert!(error.to_string().contains("profiles changed"));
    }

    #[test]
    fn sensor_edit_after_cycling_uses_the_active_profile() {
        let mut link = mouse(3, false);
        let p = Profile {
            stages: vec![[1600, 1600], [2600, 2200]],
            active: 1,
            ..Profile::default()
        };
        let fields = Fields {
            dpi: true,
            ..Fields::default()
        };
        let check = link
            .prepare_edit(
                Area::Sensor,
                &p,
                fields,
                DOCK,
                &EditTarget::Live(named_bank(3)),
            )
            .unwrap();
        link.apply_prepared(check, &p).unwrap();
        assert_eq!(link.read_stages(3).unwrap(), (1, p.stages));
        assert_eq!(link.read_dpi().unwrap(), [2600, 2200]);
        assert_eq!(dpi(&mut link, 3).unwrap(), [2600, 2200]);
    }
}
