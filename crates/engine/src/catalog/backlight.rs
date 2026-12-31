//! Desktop backlight commands are distinct from HID display-brightness keys.
//! Reuse only registered controls and re-check the active slot for each press.
use super::system::banks::Source;
use super::{Control, PRODUCTS, Product, Value, onboard, regions, system, units};
use crate::{link::Link, pairing::radio};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Up,
    Down,
    Toggle,
}
impl Action {
    pub const ALL: [Self; 3] = [Self::Up, Self::Down, Self::Toggle];
    pub fn name(self) -> &'static str {
        match self {
            Self::Up => "Brightness up",
            Self::Down => "Brightness down",
            Self::Toggle => "Toggle brightness",
        }
    }

    fn target(self, steps: u16, before: u8, previous: Option<u8>) -> u8 {
        if self == Self::Toggle {
            return if before > 0 {
                0
            } else {
                previous.filter(|v| *v != 0).unwrap_or(255)
            };
        }
        if matches!(steps, 16 | 17) {
            // Blade SET uses ceil(percent * 255 / 100). Keep exact stops
            // reversible and preserve offsets from a custom slider value.
            let raw = |tick: u16| (tick * 255).div_ceil(steps) as u8;
            let tick = (u16::from(before) * steps + 127) / 255;
            return match (self, raw(tick) == before) {
                (Self::Up, true) => raw((tick + 1).min(steps)),
                (Self::Up, false) => before.saturating_add(raw(1)),
                (_, true) => raw(tick.saturating_sub(1)),
                (_, false) => before.saturating_sub(raw(1)),
            };
        }
        // Preserve arbitrary whole percent settings on five-point models.
        let scale = 100;
        let current = (u16::from(before) * scale + 127) / 255;
        let inc = scale / steps;
        let next = if self == Self::Up {
            (current + inc).min(scale)
        } else {
            current.saturating_sub(inc)
        };
        ((next * 255 + scale / 2) / scale) as u8
    }
}

fn stops(pid: u16) -> u16 {
    // Synapse system middleware passes DeviceInfo.backlightStep to
    // taskMakerSetBrightnessByKeyboard. The separate slider uses 1%.
    // Products 569 and 671 specify 5.88%, the other dual-power Blades
    // (including product 695) specify 6.25%.
    if !system::dual_power(pid) {
        20
    } else if matches!(pid, 0x0239 | 0x029f) {
        17
    } else {
        16
    }
}

#[derive(Debug, Clone, Copy)]
enum Route {
    Level(Control),
    Reported(u8),
}
fn route(p: &Product) -> Option<Route> {
    if p.bluetooth || p.interface.is_none() || !matches!(p.family, "Keyboard" | "Laptop") {
        return None;
    }
    // A global shortcut can target a keyboard even if none of its own
    // keys can be assigned Device Brightness (notably Blade laptops).
    for c in &p.controls {
        if matches!(
            c,
            Control::Brightness { zone: 0 | 5, .. } | Control::BladeBrightness
        ) {
            return Some(Route::Level(*c));
        }
    }
    // Only probe dynamically reported zones on known backlight models.
    if !crate::product::defaults::has_category(p.model, "DEVICE_BRIGHTNESS") {
        return None;
    }
    p.controls.iter().find_map(|c| match c {
        Control::Chroma(tx) => Some(Route::Reported(*tx)),
        _ => None,
    })
}
pub fn supported(pid: u16) -> bool {
    PRODUCTS.get(&pid).and_then(route).is_some()
}
pub fn models() -> &'static std::collections::BTreeSet<u16> {
    static IDS: std::sync::LazyLock<std::collections::BTreeSet<u16>> =
        std::sync::LazyLock::new(|| {
            PRODUCTS
                .values()
                .filter(|p| route(p).is_some())
                .map(|p| p.model)
                .collect()
        });
    &IDS
}
fn zone(controls: &[Control]) -> Result<Control> {
    let mut matches = controls
        .iter()
        .copied()
        .filter(|c| matches!(c, Control::Zone { zone: 5, .. }));
    if let Some(main) = matches.next()
        && matches.next().is_none()
    {
        return Ok(main);
    }
    if let [single @ Control::Zone { .. }] = controls {
        return Ok(*single);
    }
    bail!("The device did not identify a single keyboard lighting zone.")
}

#[derive(Clone, Copy)]
pub struct Request {
    pub pid: u16,
    pub action: Action,
    pub expected: Option<u8>,
    pub identity: Option<[u8; 16]>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Bank {
    id: u8,
    identity: [u8; 16],
}
impl Bank {
    pub(super) fn check(self, l: &mut Link) -> Result<()> {
        ensure!(
            onboard::polling_key(l, self.id)?.stable_identity() == Some(self.identity),
            "Profile changed. Refresh the keyboard."
        );
        Ok(())
    }
}
#[derive(Default)]
pub struct Memory(BTreeMap<(u16, Option<u8>), Remembered>);

struct Remembered {
    unit: units::Unit,
    bank: Option<Bank>,
    control: Control,
    source: Option<Source>,
    level: u8,
}

pub(super) fn percent(raw: u8) -> u8 {
    ((u16::from(raw) * 100 + 127) / 255) as u8
}

impl Memory {
    pub fn retain(&mut self, ids: &[u16]) {
        self.0.retain(|(pid, _), _| ids.contains(pid));
    }
    pub fn apply(&mut self, r: Request, routes: &radio::Routes) -> Result<u8> {
        let p = PRODUCTS.get(&r.pid).context("Unknown keyboard")?;
        let route = route(p).context("No backlight on this connection")?;
        let master = routes.get(&r.pid).copied().unwrap_or(r.pid);
        let unit = units::selected()
            .filter(|u| !u.bluetooth && u.pid == master)
            .context("Keyboard connection changed")?;
        let mut l = radio::controls(p.pid, routes)?;
        self.adjust(&mut l, r, route, unit, |_| Ok(None))
            .map(percent)
    }

    pub(super) fn on_blade(
        &mut self,
        l: &mut Link,
        r: Request,
        unit: units::Unit,
        check: impl FnOnce(Value) -> Result<Source>,
    ) -> Result<u8> {
        ensure!(
            system::dual_power(r.pid)
                && unit.pid == r.pid
                && !unit.bluetooth
                && units::selected() == Some(unit)
                && l.io.paired_receiver().is_none(),
            "Keyboard connection changed"
        );
        self.adjust(
            l,
            r,
            Route::Level(Control::BladeBrightness),
            unit,
            |before| check(before).map(Some),
        )
    }

    fn adjust(
        &mut self,
        l: &mut Link,
        r: Request,
        route: Route,
        unit: units::Unit,
        check: impl FnOnce(Value) -> Result<Option<Source>>,
    ) -> Result<u8> {
        ensure!(l.pid == r.pid, "Keyboard connection changed");
        let slot = onboard::baseline(l)?;
        if let (Some(active), Some(expected)) = (slot, r.expected) {
            ensure!(expected == active, "Profile changed. Refresh the keyboard.");
        }
        // Only multi-bank devices with a previously observed stable ID
        // need a header. Preserve the slot-only and single-level routes.
        let bank = slot
            .zip(r.identity)
            .map(|(id, identity)| Bank { id, identity });
        let c = match route {
            Route::Level(c) => c,
            Route::Reported(tx) => zone(&regions(l, tx)?)?,
        };
        let Value::Brightness(before) = c.read_checked(l, slot)? else {
            bail!("No readable keyboard brightness")
        };
        let source = check(Value::Brightness(before))?;
        let key = (r.pid, slot);
        let old = self
            .0
            .get(&key)
            .filter(|old| {
                old.unit == unit && old.bank == bank && old.control == c && old.source == source
            })
            .map(|old| old.level);
        let next = r.action.target(stops(r.pid), before, old);
        onboard::guard(l, slot)?;
        if let Some(bank) = bank {
            bank.check(l)?;
        }
        if before != next {
            c.change_from(
                l,
                Value::Brightness(before),
                Value::Brightness(next),
                slot,
                bank.map(super::EditReview::Backlight),
                &mut None,
            )?;
            onboard::guard(l, slot)?;
            if let Some(bank) = bank {
                bank.check(l)?;
            }
            if next == 0 {
                self.0.insert(
                    key,
                    Remembered {
                        unit,
                        bank,
                        control: c,
                        source,
                        level: before,
                    },
                );
            }
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{link::Transport, simulation::with_control_links};
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn brightness_limits_and_rounding_are_reversible_on_each_scale() {
        for steps in [16, 17, 20] {
            let mut raw = 0;
            for tick in 1..=steps {
                let up = Action::Up.target(steps, raw, None);
                let expected = if steps == 20 {
                    (tick * 255 + steps / 2) / steps
                } else {
                    (tick * 255).div_ceil(steps)
                };
                assert_eq!(u16::from(up), expected);
                assert_eq!(Action::Down.target(steps, up, None), raw);
                raw = up;
            }
            assert_eq!(Action::Up.target(steps, 255, None), 255);
            assert_eq!(Action::Down.target(steps, 0, None), 0);
        }
        assert_eq!(Action::Up.target(20, 31, None), 43);
        assert_eq!(Action::Up.target(16, 77, None), 93);
        assert_eq!(Action::Down.target(16, 93, None), 77);
        assert_eq!(Action::Toggle.target(20, 90, None), 0);
        assert_eq!(Action::Toggle.target(20, 0, Some(90)), 90);
    }
    #[test]
    fn desktop_shortcuts_can_target_laptops_without_remappable_brightness_keys() {
        let mut external_only = 0;
        for p in PRODUCTS.values().filter(|p| {
            p.family == "Laptop"
                && !p.bluetooth
                && p.interface.is_some()
                && p.controls.contains(&Control::BladeBrightness)
        }) {
            assert!(matches!(route(p), Some(Route::Level(_))), "{:04X}", p.pid);
            assert!(models().contains(&p.model));
            if !crate::product::defaults::has_category(p.model, "DEVICE_BRIGHTNESS") {
                external_only += 1;
            }
        }
        assert!(external_only > 0);
    }

    #[test]
    fn blade_shortcuts_use_the_model_step_without_changing_other_keyboards() {
        let mut count = 0;
        for p in PRODUCTS.values().filter(|p| system::dual_power(p.pid)) {
            assert!(matches!(
                route(p),
                Some(Route::Level(Control::BladeBrightness))
            ));
            let steps = stops(p.pid);
            assert_eq!(steps, if matches!(p.pid, 569 | 671) { 17 } else { 16 });
            if crate::product::function_row::software_media(p) {
                count += 1;
            }
        }
        assert_eq!(count, 36);
        assert_eq!(stops(0x0205), 20); // Legacy Blade
        assert_eq!(stops(0x0228), 20); // BlackWidow Elite
    }

    struct Blade {
        levels: std::collections::VecDeque<u8>,
        reply: [u8; 90],
        ack: u8,
        sent: Rc<Cell<Option<u8>>>,
    }
    impl Transport for Blade {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.reply = *d;
            assert_eq!(d[1], 0x1f);
            match d[5..11] {
                [3, 3, 0x83, 1, 5, 0] => {
                    self.reply[0] = 2;
                    self.reply[10] = self.levels.pop_front().expect("unexpected brightness read");
                }
                [3, 3, 3, 1, 5, level] => {
                    assert_eq!(self.sent.replace(Some(level)), None, "duplicate SET");
                    self.reply[0] = self.ack;
                }
                _ => panic!("unexpected backlight report"),
            }
            self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }

    fn press(
        memory: &mut Memory,
        unit: units::Unit,
        action: Action,
        levels: &[u8],
        ack: u8,
        expected: Option<u8>,
    ) -> Result<u8> {
        let sent = Rc::new(Cell::new(None));
        let link = Link {
            pid: unit.pid,
            io: Box::new(Blade {
                levels: levels.iter().copied().collect(),
                reply: [0; 90],
                ack,
                sent: sent.clone(),
            }),
        };
        let request = Request {
            pid: unit.pid,
            action,
            expected: None,
            identity: None,
        };
        let result = units::Scope::Device(unit).run(|| {
            with_control_links(vec![link], || memory.apply(request, &radio::Routes::new()))
        });
        assert_eq!(sent.get(), expected);
        result
    }

    #[test]
    fn media_keys_use_only_the_stored_keyboard_level_and_verify_a_lost_ack() -> Result<()> {
        let mut memory = Memory::default();
        let unit = units::Unit::new(0x02b7, b"blade", 1);
        let mut up = |levels: &[u8], ack, expected| {
            press(&mut memory, unit, Action::Up, levels, ack, expected)
        };
        assert_eq!(up(&[128, 128, 128, 144], 2, Some(144))?, 56);
        assert_eq!(up(&[128, 128, 144], 0, Some(144))?, 56);
        assert!(up(&[128, 128, 128, 128, 128], 0, Some(144)).is_err());
        assert!(up(&[128, 128, 172], 2, Some(144)).is_err());
        assert!(up(&[128, 128], 5, Some(144)).is_err());
        assert!(up(&[128, 129], 2, None).is_err());
        assert_eq!(up(&[255], 2, None)?, 100);

        let older = units::Unit::new(0x029f, b"earlier", 2);
        assert_eq!(
            press(
                &mut memory,
                older,
                Action::Down,
                &[255, 255, 240],
                2,
                Some(240)
            )?,
            94
        );
        Ok(())
    }

    #[test]
    fn toggling_on_cannot_adopt_another_keyboards_previous_level() -> Result<()> {
        let mut memory = Memory::default();
        let mut toggle = |arrival, levels: &[u8], target| {
            let unit = units::Unit::new(0x02b7, b"blade", arrival);
            press(&mut memory, unit, Action::Toggle, levels, 2, Some(target))
        };
        assert_eq!(toggle(1, &[77, 77, 0], 0)?, 0);
        assert_eq!(toggle(1, &[0, 0, 77], 77)?, 30);
        assert_eq!(toggle(2, &[0, 0, 255], 255)?, 100);
        Ok(())
    }

    #[test]
    fn ambiguous_zones_block_a_device_brightness_command() {
        let z = |zone| Control::Zone { tx: 31, zone };
        assert_eq!(zone(&[z(1), z(5)]).unwrap(), z(5));
        assert!(zone(&[z(1), z(10)]).is_err());
        assert!(zone(&[]).is_err());
        assert!(models().len() >= 70);
        assert!(!supported(0x0248));
    }
}
