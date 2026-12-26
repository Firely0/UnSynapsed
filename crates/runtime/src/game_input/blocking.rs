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
#[cfg(windows)]
pub(super) use windows::pressed_shortcuts;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Guard;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::Guard;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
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
    /// Physical keyboard usages, shared by the desktop and foreground
    /// policies. A dedicated Sleep key is outside the keyboard page.
    pub fn sources(self) -> impl Iterator<Item = u8> {
        [
            (self.meta, 0xe3),
            (self.meta, 0xe7),
            (self.menu, 0x65),
            (self.tab, 0x2b),
            (self.close, 0x3d),
            (self.space, 0x2c),
            (self.copilot, 0x72),
        ]
        .into_iter()
        .filter_map(|(enabled, key)| enabled.then_some(key))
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
/// One arrival and, on a multi-slot board, its observed profile identity.
/// Never serialized or inferred from the saved shortcut toggles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub unit: crate::catalog::units::Unit,
    pub slot: Option<crate::model::Slot>,
}

pub struct Session {
    pub pid: u16,
    pub profile: String,
    pub keys: Keys,
    pub in_game: bool,
    pub fullscreen: bool,
    origin: Option<Origin>,
    guard: Option<Guard>,
    claim: Option<super::claims::Claim>,
    hybrid_backend: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl Session {
    fn arm(pid: u16, profile: String, keys: Keys, in_game: bool) -> Result<Self> {
        ensure!(keys != Keys::default(), "Select shortcuts to disable.");
        ensure!(!profile.is_empty(), "Choose another profile");
        Ok(Self {
            pid,
            profile,
            keys,
            in_game,
            fullscreen: false,
            origin: None,
            guard: None,
            claim: None,
            hybrid_backend: None,
        })
    }
    pub fn arm_on(
        pid: u16,
        profile: String,
        keys: Keys,
        in_game: bool,
        origin: Origin,
    ) -> Result<Self> {
        let unit = origin.unit;
        ensure!(
            (unit.bluetooth || unit != unit.persistent())
                && origin
                    .slot
                    .as_ref()
                    .is_none_or(crate::model::Slot::identifies_bank),
            "Connect the device and read the active profile to start shortcut blocking."
        );
        let mut session = Self::arm(pid, profile, keys, in_game)?;
        session.origin = Some(origin);
        Ok(session)
    }
    pub fn matches_origin(&self, origin: Option<&Origin>) -> bool {
        self.origin.is_some() && self.origin.as_ref() == origin
    }
    pub fn active(&self) -> bool {
        self.guard.is_some()
    }
    // Only the scoped Hybrid owner enables live option updates and a
    // fixed-shortcut debug sample. General sessions retain neither.
    #[cfg(windows)]
    fn enable_hybrid_backend(&mut self, live: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.hybrid_backend = Some(live);
    }
    #[cfg(windows)]
    pub(super) fn update_hybrid_keys(&mut self, next: Keys) -> Result<()> {
        ensure!(
            self.hybrid_backend.is_some()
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
    #[cfg(all(windows, debug_assertions))]
    pub(super) fn debug_shortcut(&self) -> Option<Option<(&'static str, bool)>> {
        self.guard.as_ref().and_then(Guard::debug_shortcut)
    }
    pub fn stop(&mut self) -> Result<()> {
        let _claim = self.claim.take();
        if let Some(guard) = self.guard.take() {
            #[cfg(any(windows, target_os = "linux"))]
            {
                let mut guard = guard;
                guard.stop()?;
            }
            #[cfg(target_os = "macos")]
            drop(guard);
        }
        Ok(())
    }

    pub fn poll(&mut self, game: bool) -> Result<()> {
        if self.in_game && !game {
            self.stop()?;
        } else if let Some(g) = self.guard.as_mut() {
            g.check()?;
        } else {
            ensure!(
                !unsynapsed_engine::TEST_SUPPORT,
                "Local input is unavailable in test builds"
            );
            ensure!(
                self.origin.is_some() || self.hybrid_backend.is_some(),
                "Choose another profile"
            );
            // A Hybrid owner already reserves its keys before acquiring
            // the device. Ordinary blocking gets its own lifetime claim.
            let claim = self
                .hybrid_backend
                .is_none()
                .then(|| super::claims::Claim::shortcuts(self.keys))
                .transpose()?;
            #[cfg(windows)]
            let guard = Guard::start(self.keys, self.hybrid_backend.clone())?;
            #[cfg(not(windows))]
            let guard = Guard::start(self.keys)?;
            self.guard = Some(guard);
            self.claim = claim;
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
#[cfg(any(target_os = "macos", test))]
impl Held {
    fn mac_pressed(keys: Keys, down: impl Fn(u16) -> bool) -> Self {
        let mut held = Self::default();
        for (selected, key, bit) in [
            (keys.meta, 0x37, 1),
            (keys.meta, 0x36, 2),
            (keys.tab, 0x30, 8),
            (keys.close, 0x76, 16),
            (keys.space, 0x31, 32),
        ] {
            if selected && down(key) {
                held.pressed |= bit;
            }
        }
        held
    }
    fn command(&mut self, bit: u8, down: Option<bool>, flag: bool) -> bool {
        // FlagsChanged reports the combined Command flag. When both
        // sides are down, releasing one leaves that flag set.
        let down = down.unwrap_or(flag && self.pressed & bit == 0);
        self.stop(bit, down, true)
    }
    fn forwarded_command(&self) -> bool {
        self.pressed & !self.blocked & 3 != 0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preheld_command_keeps_its_flags_and_release_when_the_other_side_is_blocked() {
        for (key, first, second) in [(0x37, 1, 2), (0x36, 2, 1)] {
            let keys = Keys {
                meta: true,
                ..Default::default()
            };
            let mut held = Held::mac_pressed(keys, |code| code == key);
            assert!(held.forwarded_command());
            assert!(held.command(second, None, true));
            assert!(held.forwarded_command());
            assert!(!held.command(first, None, true));
            assert!(!held.forwarded_command());
            assert!(held.command(second, None, false));
            assert_eq!(held, Held::default());
            assert!(held.command(first, Some(true), true));
            assert!(held.command(first, Some(false), false));
            assert_eq!(held, Held::default());
        }
    }
    #[test]
    fn mac_shortcut_seeding_reads_only_the_selected_key() {
        for (label, key, bit) in [
            ("Disable Alt + Tab", 0x30, 8),
            ("Disable Alt + F4", 0x76, 16),
            ("Disable Alt + Space", 0x31, 32),
        ] {
            let mut keys = Keys::default();
            assert!(keys.set(label, true));
            let mut held = Held::mac_pressed(keys, |code| {
                assert_eq!(key, code);
                true
            });
            assert!(held.stop(bit, true, true));
            assert!(!held.stop(bit, false, false));
            assert_eq!(held, Held::default());
        }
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
        assert!(Session::arm(721, "Test".into(), Keys::default(), false).is_err());
        let mut k = Keys::default();
        assert!(!k.set("K", true));
        assert!(k.set("Disable Alt + Tab", true));
        let mut s = Session::arm(721, "Test".into(), k, true).unwrap();
        assert!(s.poll(false).is_ok());
        assert!(!s.active());
        assert!(s.poll(true).is_err());
        assert!(!s.active());
        assert!(s.claim.is_none());
        assert_eq!(k.description(), "Alt + Tab");
    }
}
