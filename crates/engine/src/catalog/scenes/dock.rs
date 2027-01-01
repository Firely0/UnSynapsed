//! Battery Level is a live color on the dock, never a stored USB effect.
//! Reuse the normal inventory samples so rendering never polls a mouse.
use super::{BTreeMap, Bank, PRODUCTS, Program, Unit, radio};
use crate::pairing::{self, DOCK_PRO};

pub const CHROMA: u16 = 0x007e;
pub fn supported(pid: u16) -> bool {
    matches!(pid, CHROMA | DOCK_PRO)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Reading {
    port: Unit,
    mouse: u16,
    level: u8,
}

fn chroma_mouse(pid: u16) -> bool {
    // Synapse dockData.isCompatibleWith uses the wired model IDs. A
    // separate receiver, for example 007B, supplies the same mouse's level.
    PRODUCTS
        .get(&pid)
        .is_some_and(|p| matches!(p.model, 0x7a | 0x7c | 0x86 | 0x8f))
}

/// The original dock has no radio of its own. A single compatible
/// connection identifies the source of the percentage, not pin contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromaSource {
    None,
    Ambiguous,
    Mouse(u16, Unit),
}

pub fn chroma_source(arrivals: &BTreeMap<u16, Unit>, separate: &[Unit]) -> ChromaSource {
    if !arrivals.contains_key(&CHROMA) {
        return ChromaSource::None;
    }
    if separate.iter().any(|unit| chroma_mouse(unit.pid)) {
        return ChromaSource::Ambiguous;
    }
    let mut mice = arrivals.iter().filter(|(pid, _)| chroma_mouse(**pid));
    match (mice.next(), mice.next()) {
        (None, _) => ChromaSource::None,
        (Some((&pid, &mouse)), None) => ChromaSource::Mouse(pid, mouse),
        _ => ChromaSource::Ambiguous,
    }
}

fn source(
    dock: u16,
    arrivals: &BTreeMap<u16, Unit>,
    separate: &[Unit],
    routes: &radio::Routes,
    battery: &BTreeMap<u16, crate::catalog::Battery>,
) -> Option<Reading> {
    let port = *arrivals.get(&dock)?;
    let (mouse, port) = match dock {
        CHROMA => match chroma_source(arrivals, separate) {
            ChromaSource::Mouse(pid, mouse) => (pid, mouse),
            _ => return None,
        },
        DOCK_PRO => {
            // A paired route is stronger evidence than the last connected
            // mouse. Never borrow a nearby receiver's battery.
            let mut mice = routes.iter().filter(|&(&pid, &via)| {
                via == dock && !pairing::keyboard(pid) && pairing::supports(dock, pid)
            });
            let (&pid, _) = mice.next()?;
            if mice.next().is_some() {
                return None;
            }
            (pid, port)
        }
        _ => return None,
    };
    let &(level, _) = battery.get(&mouse).filter(|(n, _)| *n <= 100)?;
    Some(Reading { port, mouse, level })
}

pub fn available(
    dock: u16,
    arrivals: &BTreeMap<u16, Unit>,
    separate: &[Unit],
    routes: &radio::Routes,
    battery: &BTreeMap<u16, crate::catalog::Battery>,
) -> bool {
    source(dock, arrivals, separate, routes, battery).is_some()
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Watch {
    #[default]
    Starting,
    Active(Reading),
    Lost,
}
impl Watch {
    fn update(&mut self, sample: Option<Reading>) {
        *self = match (*self, sample) {
            (Self::Starting, Some(next)) => Self::Active(next),
            (Self::Active(old), Some(next)) if (old.port, old.mouse) == (next.port, next.mouse) => {
                Self::Active(next)
            }
            _ => Self::Lost,
        };
    }

    pub(super) fn color(self) -> anyhow::Result<super::Value> {
        let Self::Active(sample) = self else {
            anyhow::bail!("Connect one compatible mouse with a battery reading.");
        };
        Ok(super::Value::Effect(
            1,
            crate::live_effects::battery_color(sample.level),
        ))
    }
}

impl Bank {
    pub fn dock_levels(
        &mut self,
        arrivals: &BTreeMap<u16, Unit>,
        separate: &[Unit],
        routes: &radio::Routes,
        battery: &BTreeMap<u16, crate::catalog::Battery>,
    ) {
        self.dock_readings.clear();
        for dock in [CHROMA, DOCK_PRO] {
            if let Some(reading) = source(dock, arrivals, separate, routes, battery) {
                self.dock_readings.insert(dock, reading);
            }
        }
        for player in self.players.values_mut() {
            if let Program::Catalog(profile) = &mut player.program
                && let Some(watch) = &mut profile.battery
            {
                // The next checked frame restores the previous effect if
                // this arrival disappeared or the source became ambiguous.
                watch.update(self.dock_readings.get(&player.link.pid).copied());
            }
        }
    }

    pub(super) fn prepare_dock(&self, pid: u16, program: &mut Program) -> anyhow::Result<()> {
        if let Program::Catalog(profile) = program
            && let Some(watch) = &mut profile.battery
        {
            watch.update(self.dock_readings.get(&pid).copied());
            watch.color()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chroma_requires_one_compatible_mouse_and_pro_uses_its_own_receiver() {
        let unit = |pid| Unit::new(pid, b"usb", 1);
        let mut ports = BTreeMap::from([(CHROMA, unit(CHROMA)), (DOCK_PRO, unit(DOCK_PRO))]);
        let routes = radio::Routes::from([(0xab, DOCK_PRO)]);
        let mut levels = BTreeMap::from([
            (0x7b, (4, crate::catalog::Charge::Known(false))),
            (0xab, (81, crate::catalog::Charge::Known(true))),
        ]);
        assert!(!available(CHROMA, &ports, &[], &routes, &levels));
        assert_eq!(chroma_source(&ports, &[]), ChromaSource::None);
        ports.insert(0x7b, unit(0x7b));
        assert_eq!(
            chroma_source(&ports, &[]),
            ChromaSource::Mouse(0x7b, unit(0x7b))
        );
        assert_eq!(
            chroma_source(&ports, &[unit(0x7b)]),
            ChromaSource::Ambiguous
        );
        assert_eq!(
            source(CHROMA, &ports, &[], &routes, &levels).unwrap().level,
            4
        );
        assert_eq!(
            source(DOCK_PRO, &ports, &[], &routes, &levels)
                .unwrap()
                .level,
            81
        );
        assert!(!available(
            DOCK_PRO,
            &ports,
            &[],
            &Default::default(),
            &levels
        ));
        assert!(!available(CHROMA, &ports, &[unit(0x90)], &routes, &levels));
        levels.insert(0x7b, (101, crate::catalog::Charge::Known(true)));
        assert!(!available(CHROMA, &ports, &[], &routes, &levels));
        levels.insert(0x7b, (0, crate::catalog::Charge::Known(true)));
        assert!(available(CHROMA, &ports, &[], &routes, &levels));
        ports.insert(0x90, unit(0x90));
        assert_eq!(chroma_source(&ports, &[]), ChromaSource::Ambiguous);
        assert!(!available(CHROMA, &ports, &[], &routes, &levels));
    }
}
