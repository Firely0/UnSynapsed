//! Optional shared shortcut suppression. Unlike a linked key assignment,
//! this never injects, routes or retains keystrokes. Only fixed shortcuts
//! selected explicitly on the visible card can be suppressed. Authorization
//! is in memory, never read from a profile or an imported assignment.
use anyhow::{Result, ensure};
pub mod hybrid;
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
    pub in_game: bool,
    pub fullscreen: bool,
    guard: Option<Guard>,
    #[cfg(windows)]
    hybrid_backend: bool,
}
impl Session {
    pub fn arm(pid: u16, profile: String, keys: Keys, in_game: bool) -> Result<Self> {
        ensure!(keys != Keys::default(), "Select shortcuts to disable.");
        Ok(Self {
            pid,
            profile,
            keys,
            in_game,
            fullscreen: false,
            guard: None,
            #[cfg(windows)]
            hybrid_backend: false,
        })
    }
    pub fn active(&self) -> bool {
        self.guard.is_some()
    }
    // Only the scoped Hybrid owner enables live option updates and a
    // fixed-shortcut debug sample. General sessions retain neither.
    #[cfg(windows)]
    pub(super) fn enable_hybrid_backend(&mut self) {
        self.hybrid_backend = true;
    }
    #[cfg(windows)]
    pub(super) fn update_hybrid_keys(&mut self, next: Keys) -> Result<()> {
        ensure!(
            self.hybrid_backend
                && next != Keys::default()
                && next == hybrid::keys(next.tab, next.close),
            "Advanced Shortcut Control shortcut update not authorized"
        );
        if let Some(guard) = self.guard.as_mut() {
            guard.update_hybrid_keys(next)?;
        }
        self.keys = next;
        Ok(())
    }
    #[cfg(windows)]
    pub(super) fn debug_shortcut(&self) -> Option<Option<(&'static str, bool)>> {
        self.guard.as_ref().and_then(Guard::debug_shortcut)
    }
    fn stop_hook(&mut self) -> Result<()> {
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

    pub fn poll(&mut self, game: bool) -> Result<()> {
        if self.in_game && !game {
            self.stop_hook()?;
        } else if let Some(g) = self.guard.as_mut() {
            g.check()?;
        } else {
            #[cfg(windows)]
            let guard = Guard::start(self.keys, self.hybrid_backend)?;
            #[cfg(not(windows))]
            let guard = Guard::start(self.keys)?;
            self.guard = Some(guard);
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
        assert!(Session::arm(721, "Test".into(), Keys::default(), false).is_err());
        let mut k = Keys::default();
        assert!(!k.set("K", true));
        assert!(k.set("Disable Alt + Tab", true));
        let mut s = Session::arm(721, "Test".into(), k, true).unwrap();
        assert!(s.poll(false).is_ok());
        assert!(!s.active());
        assert_eq!(k.description(), "Alt + Tab");
    }
}
