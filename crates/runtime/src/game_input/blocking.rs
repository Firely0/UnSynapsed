//! Optional shared shortcut suppression. Unlike a linked key assignment,
//! this never injects, routes or retains keystrokes. Only fixed shortcuts
//! selected explicitly on the visible card can be suppressed. Authorization
//! is in memory, never read from a profile or an imported assignment.
use crate::catalog::{Control, PRODUCTS, gaming, onboard, units::Unit};
use crate::worker::Worker;
use anyhow::{Result, ensure};
use std::time::Instant;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Guard;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Guard;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Guard;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Keys {
    pub meta: bool,
    pub menu: bool,
    pub tab: bool,
    pub close: bool,
    pub space: bool,
    pub copilot: bool,
    pub sleep: bool,
}
impl Keys {
    pub fn hybrid(tab: bool, close: bool) -> Self {
        Self {
            tab,
            close,
            ..Self::default()
        }
    }
    pub fn set(&mut self, name: &str, on: bool) -> bool {
        let key = match name {
            "Disable Windows Key" => &mut self.meta,
            "Disable Menu Key" if !cfg!(target_os = "macos") => &mut self.menu,
            "Disable Alt + Tab" => &mut self.tab,
            "Disable Alt + F4" => &mut self.close,
            "Disable Alt + Space" => &mut self.space,
            "Disable FN + Z" | "Disable FN + U" if !cfg!(target_os = "macos") => &mut self.sleep,
            "Disable Copilot Key" if cfg!(windows) => &mut self.copilot,
            _ => return false,
        };
        *key = on;
        true
    }
    pub fn description(self) -> String {
        let meta = if cfg!(target_os = "macos") {
            "Command"
        } else {
            "Windows"
        };
        [
            (self.meta, meta),
            (self.menu, "Menu"),
            (self.tab, "Alt + Tab"),
            (self.close, "Alt + F4"),
            (self.space, "Alt + Space"),
            (self.copilot, "Copilot"),
            (self.sleep, "Sleep (including dedicated Sleep keys)"),
        ]
        .into_iter()
        .filter_map(|(on, k)| on.then_some(k))
        .collect::<Vec<_>>()
        .join(", ")
    }
}
pub struct Session {
    pub pid: u16,
    pub profile: String,
    pub keys: Keys,
    trigger: Trigger,
    armed_at: Instant,
    guard: Option<Guard>,
}

/// Hybrid follows firmware's indicator. The preference chooses a policy,
/// while only the Start gesture supplies a particular arrival and slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Always,
    Linked,
    Fullscreen,
    Hybrid { unit: Unit, slot: u8 },
}

pub fn hybrid_preference(pid: u16) -> Option<&'static str> {
    let product = PRODUCTS.get(&pid)?;
    if !cfg!(windows)
        || product.family != "Keyboard"
        || product.model != 0x02b3
        || product.bluetooth
        || gaming::control(product) != Some(Control::GameMode { live: true })
    {
        return None;
    }
    match (pid, product.variant) {
        (0x02b3, "Main") => Some("Hybrid Enabled"),
        (0x02b4, "Receiver") => Some("Hybrid Wireless Enabled"),
        _ => None,
    }
}

impl Trigger {
    pub fn hybrid(pid: u16, unit: Unit, slot: u8) -> Option<Self> {
        (unit.pid == pid
            && !unit.bluetooth
            && hybrid_preference(pid).is_some()
            && (1..=onboard::spec(pid)?.slots).contains(&slot))
        .then_some(Self::Hybrid { unit, slot })
    }
}

impl Session {
    pub fn arm(pid: u16, profile: String, keys: Keys, trigger: Trigger) -> Result<Self> {
        ensure!(keys != Keys::default(), "Select shortcuts to disable.");
        if let Trigger::Hybrid { unit, slot } = trigger {
            ensure!(
                !profile.is_empty() && Trigger::hybrid(pid, unit, slot) == Some(trigger),
                "Connect the device and read the active profile to start shortcut blocking."
            );
            ensure!(
                keys == Keys::hybrid(keys.tab, keys.close),
                "Read or save the current Gaming Mode choices first."
            );
        }
        Ok(Self {
            pid,
            profile,
            keys,
            trigger,
            armed_at: Instant::now(),
            guard: None,
        })
    }
    pub fn trigger(&self) -> Trigger {
        self.trigger
    }
    pub fn hybrid(&self) -> bool {
        matches!(self.trigger, Trigger::Hybrid { .. })
    }
    pub fn active(&self) -> bool {
        self.guard.is_some()
    }
    pub fn indicator_on(&self, worker: &Worker) -> bool {
        let Trigger::Hybrid { unit, slot } = self.trigger else {
            return false;
        };
        // The keyboard map and Snap Tap can already be watching this LED.
        // Their cached ON must not authorize a new shortcut session.
        worker
            .gaming_sample(self.pid, unit, Some(slot))
            .is_some_and(|(at, on)| on && at > self.armed_at)
    }
    pub fn stop(&mut self) -> Result<()> {
        self.armed_at = Instant::now();
        if let Some(guard) = self.guard.take() {
            #[cfg(windows)]
            {
                let mut guard = guard;
                guard.stop()?;
            }
            #[cfg(not(windows))]
            drop(guard);
        }
        Ok(())
    }
    pub fn poll(&mut self, enabled: bool, worker: &Worker) -> Result<()> {
        let ready = match self.trigger {
            Trigger::Always => true,
            Trigger::Linked | Trigger::Fullscreen => enabled,
            Trigger::Hybrid { .. } => enabled && self.indicator_on(worker),
        };
        if !ready {
            if self.active() {
                self.stop()?;
            }
        } else if let Some(g) = self.guard.as_mut() {
            g.check()?;
        } else {
            self.guard = Some(Guard::start(
                self.keys,
                #[cfg(windows)]
                self.hybrid(),
            )?);
        }
        Ok(())
    }
}
// The first press owns the matching release. Alt can change during
// autorepeat, but swallowing a repeat must not strand a forwarded press.
#[cfg(any(windows, target_os = "macos", test))]
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Held {
    pressed: u8,
    blocked: u8,
}
#[cfg(any(windows, target_os = "macos", test))]
impl Held {
    pub(super) fn stop(&mut self, mask: u8, down: bool, block: bool) -> bool {
        let blocked = self.blocked & mask != 0;
        if !down {
            self.pressed &= !mask;
            self.blocked &= !mask;
            return blocked;
        }
        if self.pressed & mask == 0 && block {
            self.blocked |= mask;
        }
        self.pressed |= mask;
        blocked || block
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hybrid_requires_a_live_supported_route_and_known_slot() {
        for &pid in PRODUCTS.keys() {
            let expected = match pid {
                0x02b3 if cfg!(windows) => Some("Hybrid Enabled"),
                0x02b4 if cfg!(windows) => Some("Hybrid Wireless Enabled"),
                _ => None,
            };
            assert_eq!(hybrid_preference(pid), expected, "{pid:04X}");
        }
        let pid = 0x02b3;
        let unit = Unit::new(pid, b"wired", 1);
        for (other, slot) in [
            (unit, 0),
            (unit, 6),
            (Unit::paired(pid, b"bluetooth"), 1),
            (Unit::new(0x02b4, b"receiver", 1), 1),
        ] {
            assert!(Trigger::hybrid(pid, other, slot).is_none());
            // Constructing a trigger directly cannot bypass the same checks.
            assert!(
                Session::arm(
                    pid,
                    "Default".into(),
                    Keys::hybrid(true, false),
                    Trigger::Hybrid { unit: other, slot },
                )
                .is_err()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn hybrid_never_arms_the_windows_key_or_starts_without_the_indicator() -> Result<()> {
        for pid in [0x02b3, 0x02b4] {
            let unit = Unit::new(pid, b"keyboard", 1);
            let trigger = Trigger::hybrid(pid, unit, 2).unwrap();
            let arm = |keys| Session::arm(pid, "Default".into(), keys, trigger);
            assert!(arm(Keys::default()).is_err());
            for key in [
                "Disable Windows Key",
                "Disable Menu Key",
                "Disable Alt + Space",
                "Disable Copilot Key",
                "Disable FN + U",
            ] {
                let mut keys = Keys::hybrid(true, true);
                assert!(keys.set(key, true));
                assert!(arm(keys).is_err());
            }
            for keys in [
                Keys::hybrid(true, false),
                Keys::hybrid(false, true),
                Keys::hybrid(true, true),
            ] {
                let mut session = arm(keys)?;
                assert!(session.hybrid());
                assert!(!session.active());
                session.poll(true, &Worker::detached())?;
                assert!(!session.active());
                session.stop()?;
            }
        }
        Ok(())
    }

    #[test]
    fn modifier_release_order_is_balanced() {
        let mut held = Held::default();
        assert!(held.stop(8, true, true));
        assert!(held.stop(8, true, false));
        assert!(held.stop(8, false, false));
        assert!(!held.stop(8, false, false));
        assert!(!held.stop(4, true, false));
        assert!(!held.stop(4, false, true));
    }
    #[test]
    fn blocked_repeats_leave_a_forwarded_press_its_release() {
        let mut held = Held::default();
        for bit in [8, 16, 32, 64] {
            assert!(!held.stop(bit, true, false));
            assert!(held.stop(bit, true, true));
            assert!(!held.stop(bit, false, true));
            assert!(held.stop(bit, true, true));
            assert!(held.stop(bit, true, false));
            assert!(held.stop(bit, false, false));
            assert_eq!(held, Held::default());
        }
    }
    #[test]
    fn idle_game_does_not_arm_an_input_filter() {
        assert!(Session::arm(721, "Test".into(), Keys::default(), Trigger::Always).is_err());
        let mut k = Keys::default();
        assert!(!k.set("K", true));
        assert!(k.set("Disable Alt + Tab", true));
        let mut s = Session::arm(721, "Test".into(), k, Trigger::Linked).unwrap();
        assert!(s.poll(false, &Worker::detached()).is_ok());
        assert!(!s.active());
        assert_eq!(k.description(), "Alt + Tab");
    }
}
