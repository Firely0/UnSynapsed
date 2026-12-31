//! Local keypad maps drive only the temporary indicators. The input loop
//! signals a change, and the existing device worker owns every HID request.
use super::{Control as Playback, Session};
use crate::{
    catalog::{self, Control, PRODUCTS, presets, scenes, units::Unit},
    link::Link,
    wake::Wake,
};
use anyhow::{Context, Result, ensure};
use std::sync::{Weak, atomic::Ordering};

#[cfg(test)]
mod tests;

pub struct Watch {
    unit: Unit,
    first: u8,
    state: Weak<Playback>,
}

impl Session {
    pub fn watch_map(&self, wake: Wake) -> Option<Watch> {
        let steps = self.state.steps.as_ref()?;
        if steps.unit.pid != self.model
            || !matches!(self.model, 0x022b | 0x0244)
            || steps.unit.bluetooth
        {
            return None;
        }
        let first = crate::product::keymaps::member(self.bank.as_ref()?, &self.name)?.id;
        steps.wake.set(wake).ok()?;
        Some(Watch {
            unit: steps.unit,
            first,
            state: std::sync::Arc::downgrade(&self.state),
        })
    }
}

impl Watch {
    pub fn unit(&self) -> Unit {
        self.unit
    }

    /// None ends this subscription. Zero means playback hasn't started.
    pub fn map(&self) -> Option<u8> {
        let s = self.state.upgrade()?;
        if s.cancel.load(Ordering::Acquire) {
            return None;
        }
        if !s.playing.load(Ordering::Acquire) || s.armed.load(Ordering::Acquire) == 0 {
            return Some(0);
        }
        let id = s.active_map.load(Ordering::Acquire) as u8;
        Some(if id == 0 { self.first } else { id })
    }
}

const TX: u8 = 0x1f;
const STRIPE: u8 = 11;
const CHANGED: &str = "Lighting changed during recovery";

fn color(id: u8) -> Result<[u8; 3]> {
    let mask: u8 = match id {
        1 => 1,
        2 => 2,
        3 => 4,
        4 => 3,
        5 => 5,
        6 => 6,
        7 => 7,
        8 => 0,
        _ => anyhow::bail!("Keymap numbers must be between 1 and 8."),
    };
    Ok([1, 2, 4].map(|bit| if mask & bit == 0 { 0 } else { 255 }))
}

#[derive(Clone, Copy)]
enum Lamp {
    Led(u8),
    Stripe(u16),
}

impl Lamp {
    fn read(self, l: &mut Link) -> Result<Vec<u8>> {
        match self {
            Self::Led(led) => {
                let state = l.request(TX, 3, 0x80, 3, &[0, led])?;
                ensure!(matches!(state[..], [0, id, 0..=1] if id == led), CHANGED);
                Ok(state)
            }
            Self::Stripe(mask) => {
                let mut data = l.request(TX, 15, 0x82, 80, &[0, STRIPE])?;
                // The Pro map command sets speed 1 even for a solid color.
                // Validate as static, preserving the exact speed for restore.
                let solid = matches!(&data[..], [0, STRIPE, 1, 0, 1, 1, ..]);
                if solid {
                    data[4] = 0;
                }
                let value = presets::decode(&data, mask, 0, STRIPE)?;
                let known = presets::data(0, STRIPE, value)?;
                ensure!(
                    data.starts_with(&known) && data[known.len()..].iter().all(|&v| v == 0),
                    CHANGED
                );
                data.truncate(known.len());
                if solid {
                    data[4] = 1;
                }
                Ok(data)
            }
        }
    }

    fn target(self, [r, g, b]: [u8; 3]) -> Vec<u8> {
        match self {
            Self::Led(led) => vec![0, led, u8::from([r, g, b][usize::from(led - 12)] != 0)],
            Self::Stripe(_) => vec![0, STRIPE, 1, 0, 1, 1, r, g, b],
        }
    }

    fn same(self, a: &[u8], b: &[u8]) -> bool {
        let solid = |d: &[u8]| matches!(d, [0, STRIPE, 1, 0, 0..=1, 1, _, _, _]);
        a == b || matches!(self, Self::Stripe(_)) && solid(a) && solid(b) && a[6..] == b[6..]
    }

    fn set(self, l: &mut Link, data: &[u8]) -> Result<()> {
        let (class, op) = match self {
            Self::Led(_) => (3, 0),
            Self::Stripe(_) => (15, 2),
        };
        scenes::require_device_management(l.pid)?;
        let sent = l.request(TX, class, op, data.len() as u8, data);
        if !self.same(&self.read(l)?, data) {
            sent?;
            anyhow::bail!(CHANGED);
        }
        Ok(())
    }
}

struct Saved {
    lamp: Lamp,
    original: Vec<u8>,
    last: Vec<u8>,
    // On failure, readback can be missing. Keep both the last verified
    // color and the attempted transition until a fresh recovery read.
    pending: Option<Vec<u8>>,
}

impl Saved {
    fn changed(&self) -> bool {
        self.pending.is_some() || self.original != self.last
    }

    fn restore(&self, link: &mut Link) -> Result<()> {
        let now = self.lamp.read(link)?;
        if now == self.original {
            return Ok(());
        }
        let attempted = |value: &[u8]| {
            self.pending
                .as_ref()
                .is_some_and(|target| self.lamp.same(value, target))
        };
        if self.lamp.same(&now, &self.last) || attempted(&now) {
            // A failed transition back to the baseline is already a
            // failed restoration. Report it without repeating the write.
            ensure!(self.pending.as_ref() != Some(&self.original), CHANGED);
            self.lamp.set(link, &self.original)?;
        }
        Ok(())
    }
}

pub struct Indicator {
    link: Link,
    driver: bool,
    saved: Vec<Saved>,
}

impl Indicator {
    pub fn open(unit: Unit) -> Result<Self> {
        ensure!(
            !unit.bluetooth && matches!(unit.pid, 0x022b | 0x0244),
            "Unsupported connection"
        );
        scenes::require_device_management(unit.pid)?;
        crate::catalog::units::Scope::Device(unit)
            .run(|| Self::capture(PRODUCTS[&unit.pid].open_controls()?))
    }

    fn capture(mut link: Link) -> Result<Self> {
        ensure!(
            link.io.paired_receiver().is_none(),
            "Unsupported connection"
        );
        let driver = crate::catalog::onboard::driver_mode(&mut link, TX)?;
        let lamps = match link.pid {
            0x022b => vec![Lamp::Led(12), Lamp::Led(13), Lamp::Led(14)],
            0x0244 => {
                // Some builds use a saved profile here. Never touch that
                // selector for a transient keymap. Require a readable live
                // region with its own static effect and reversible baseline.
                ensure!(
                    catalog::regions(&mut link, TX)?.contains(&Control::Zone {
                        tx: TX,
                        zone: STRIPE
                    }),
                    "Unknown lighting zone"
                );
                let Control::Effect { mask, .. } = catalog::effect_control(&mut link, TX, STRIPE)?
                else {
                    anyhow::bail!("Unknown lighting zone")
                };
                ensure!(mask & (1 << 1) != 0, "Unknown lighting zone");
                vec![Lamp::Stripe(mask)]
            }
            _ => anyhow::bail!("Unsupported connection"),
        };
        let mut saved = Vec::new();
        for lamp in lamps {
            let original = lamp.read(&mut link)?;
            saved.push(Saved {
                lamp,
                last: original.clone(),
                original,
                pending: None,
            });
        }
        Ok(Self {
            link,
            driver,
            saved,
        })
    }

    fn check(&mut self) -> Result<()> {
        scenes::require_device_management(self.link.pid)?;
        ensure!(
            self.driver == crate::catalog::onboard::driver_mode(&mut self.link, TX)?,
            CHANGED
        );
        Ok(())
    }

    pub fn display(&mut self, id: u8) -> Result<()> {
        let rgb = color(id)?;
        self.check()?;
        // Detect a manual edit even to an LED we wouldn't change this time.
        for s in &self.saved {
            ensure!(s.pending.is_none(), CHANGED);
            ensure!(s.lamp.same(&s.lamp.read(&mut self.link)?, &s.last), CHANGED);
        }
        for s in &mut self.saved {
            let next = s.lamp.target(rgb);
            if !s.lamp.same(&next, &s.last) {
                if let Err(e) = s.lamp.set(&mut self.link, &next) {
                    s.pending = Some(next);
                    return Err(e);
                }
                s.last = next;
            }
        }
        Ok(())
    }

    pub fn restore(mut self) -> Result<()> {
        if !self.saved.iter().any(Saved::changed) {
            return Ok(());
        }
        self.check()?;
        let mut status = Ok(());
        for s in self.saved.iter().rev().filter(|s| s.changed()) {
            status = status.and(s.restore(&mut self.link));
        }
        status.context("Lighting changed during recovery")
    }
}
