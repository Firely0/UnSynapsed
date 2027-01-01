//! Optional desktop notices. Show only confirmed changes, never a selected
//! draft. Coalesce rapid wheel/DPI steps before handing them to the shell.
use super::*;
use crate::catalog::PRODUCTS;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Instant};
mod queue;
pub(super) use queue::Queue;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(default)]
pub(super) struct Options {
    enabled: bool,
    profiles: bool,
    dpi: bool,
    battery: bool,
    scenes: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: false,
            profiles: true,
            dpi: true,
            battery: true,
            scenes: true,
        }
    }
}
impl Options {
    pub(super) fn edit(&mut self, ui: &mut Ui, tray: bool) -> bool {
        let before = *self;
        ui.checkbox(&mut self.enabled, tr("Show desktop notifications"));
        if self.enabled {
            ui.indent("desktop-notices", |ui| {
                ui.checkbox(&mut self.profiles, tr("Profile changes"));
                ui.checkbox(&mut self.scenes, tr("Lighting scene changes"));
                ui.checkbox(&mut self.dpi, tr("DPI changes"));
                ui.checkbox(&mut self.battery, tr("Low battery (10%) and fully charged"));
                if !tray {
                    caption(
                        ui,
                        tr("A system tray is required for desktop notifications."),
                    );
                } else if cfg!(target_os = "macos") {
                    caption(ui, tr("Changes appear briefly in the menu bar."));
                } else {
                    caption(
                        ui,
                        tr("Notifications appear when UnSynapsed is in the background."),
                    );
                }
            });
        }
        *self != before
    }
}
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug, Clone, Copy)]
enum Kind {
    Profile,
    Laptop,
    Battery,
    Scene,
    Dpi,
}
#[derive(Default)]
pub(super) struct State {
    power: BTreeMap<u16, (u8, bool)>,
    slots: BTreeMap<u16, u8>,
    sensitivity: BTreeMap<u16, (u8, [u16; 2])>,
    pending: BTreeMap<(Option<u16>, Kind), (Instant, String)>,
    sources: BTreeMap<u16, games::Source>,
}
const DELAY: Duration = Duration::from_millis(180);
impl State {
    fn queue(&mut self, pid: u16, kind: Kind, text: String) {
        self.pending
            .insert((Some(pid), kind), (Instant::now(), text));
    }
    fn slot(&mut self, pid: u16, id: u8, name: &str) {
        if self.slots.insert(pid, id).is_some_and(|old| old != id) {
            self.queue(pid, Kind::Profile, trf!("Profile · {0}", name));
        }
    }
    // The active slot can change before the next sensor sample, even when
    // profile notices are disabled or the new slot name is not yet known.
    fn dpi_slot(&mut self, pid: u16, slot: u8) {
        if self
            .sensitivity
            .get(&pid)
            .is_some_and(|&(old, _)| old != slot)
        {
            self.pending.remove(&(Some(pid), Kind::Dpi));
            self.sensitivity.remove(&pid);
        }
    }
    fn dpi(&mut self, pid: u16, slot: u8, dpi: [u16; 2]) {
        self.dpi_slot(pid, slot);
        if let Some((_, old)) = self.sensitivity.insert(pid, (slot, dpi))
            && old != dpi
        {
            let [x, y] = dpi;
            let text = if x == y {
                format!("{x} DPI")
            } else {
                format!("{x} × {y} DPI")
            };
            self.queue(pid, Kind::Dpi, text);
        }
    }
    fn battery(&mut self, pid: u16, level: u8, charge: crate::catalog::Charge) {
        // A missing optional report must not invent an unplug or erase
        // the previous crossing. Level-only mice can still warn on level.
        let charging = match charge {
            crate::catalog::Charge::Unavailable => return,
            _ => charge.active() == Some(true),
        };
        let Some((old, was_charging)) = self.power.insert(pid, (level, charging)) else {
            return;
        };
        if (old <= 10 && (charging || level > 10)) || (old == 100 && level < 100) {
            self.pending.remove(&(Some(pid), Kind::Battery));
        }
        if charging && level == 100 && old < 100 {
            self.queue(pid, Kind::Battery, tr("Fully charged").into());
        } else if !charging && level <= 10 && (old > 10 || was_charging) {
            self.queue(pid, Kind::Battery, trf!("Low battery · {0}%", level));
        }
    }
    pub(super) fn disconnected(&mut self, pid: u16) {
        self.sources.remove(&pid);
        self.power.remove(&pid);
        self.slots.remove(&pid);
        self.sensitivity.remove(&pid);
        self.pending.retain(|(p, _), _| *p != Some(pid));
    }
    fn scene(&mut self, title: &str) {
        self.pending.insert(
            (None, Kind::Scene),
            (Instant::now(), trf!("Lighting · {0}", title)),
        );
    }
    fn next(&mut self, now: Instant) -> Option<(Instant, Option<u16>, Kind)> {
        self.pending
            .retain(|_, (since, _)| now.saturating_duration_since(*since) < Duration::from_secs(3));
        self.pending
            .iter()
            .filter(|(_, (start, _))| now.saturating_duration_since(*start) >= DELAY)
            .map(|(&(pid, kind), (since, _))| (*since, pid, kind))
            .min()
    }
    fn ready(&mut self, now: Instant) -> Option<(Option<u16>, String)> {
        let (_, pid, kind) = self.next(now)?;
        let (_, text) = self.pending.remove(&(pid, kind))?;
        Some((pid, text))
    }
}

impl App {
    pub(super) fn notify_laptop(&mut self, pid: u16, text: Option<String>) {
        if let Some(text) = text
            && self.notice_preferences().enabled
        {
            self.notices.queue(pid, Kind::Laptop, text);
        } else {
            self.notices.pending.remove(&(Some(pid), Kind::Laptop));
        }
    }
    pub(super) fn notify_typing(&mut self, pid: u16, label: &str) {
        let config = self.notice_preferences();
        if config.enabled && config.profiles {
            self.notices.queue(pid, Kind::Profile, label.into());
        }
    }
    pub(super) fn notify_map(&mut self, pid: u16, id: u8) {
        let config = self.notice_preferences();
        if config.enabled && config.profiles {
            self.notices
                .queue(pid, Kind::Profile, trf!("Keymap {0}", id));
        }
    }
    pub(super) fn notify_scene(&mut self, title: &str) {
        let config = self.notice_preferences();
        if config.enabled && config.scenes {
            self.notices.scene(title);
        }
    }
    pub(super) fn notify_dpi(&mut self, pid: u16, slot: u8, dpi: [u16; 2]) {
        let config = self.notice_preferences();
        if config.enabled && config.dpi {
            self.notices.dpi(pid, slot, dpi);
        }
    }
    fn collect_notices(&mut self, tray: bool, background: bool) -> Option<&'static str> {
        let options = self.notice_preferences();
        let enabled = options.enabled && tray && !self.stopped && !self.closing;
        let background = enabled && background;
        // Discard a suppressed event now so enabling desktop notices later
        // cannot announce an old failure. The recovery dialog stays pending.
        let audio_recovery = self.audio_route.take_recovery_notice(background);
        let available = enabled && self.inventory_available();
        self.worker.monitor_dpi(available && options.dpi);
        if !available {
            self.notices = State::default();
            return audio_recovery;
        }
        self.update_notice_sources();
        self.notices.pending.retain(|(_, kind), _| match kind {
            Kind::Laptop => self.hardware.indicators.is_some(),
            Kind::Dpi => options.dpi,
            Kind::Profile => options.profiles,
            Kind::Battery => options.battery,
            Kind::Scene => options.scenes,
        });
        if !options.dpi {
            self.notices.sensitivity.clear();
        }
        if !options.profiles {
            self.notices.slots.clear();
        }
        if !options.battery {
            self.notices.power.clear();
        }
        if self.online && self.notices.sources.contains_key(&self.pid) {
            if self.snap.slot != 0 {
                self.notices.dpi_slot(self.pid, self.snap.slot);
            }
            if options.profiles
                && let Some(key) = self.snap.active_key()
            {
                let name = self
                    .library
                    .mouse_slot(key.id)
                    .filter(|s| s.matches(&key))
                    .and_then(|_| self.library.onboard.get(&key.id))
                    .unwrap_or(&key.label);
                self.notices.slot(self.pid, key.id, name);
            }
            if options.battery
                && let Some(value) = self.snap.battery
            {
                self.notices.battery(self.pid, value, self.snap.charging);
            }
        }
        for &pid in &self.hardware.connected {
            let Some(p) = PRODUCTS.get(&pid).filter(|p| !p.dedicated()) else {
                continue;
            };
            if !self.notices.sources.contains_key(&pid) {
                continue;
            }
            let slot = self.switching.observed.get(&pid).copied();
            if let Some(slot) = slot {
                self.notices.dpi_slot(pid, slot);
            }
            if options.profiles
                && let Some(slot) = slot
            {
                let fallback = trf!("Slot {0}", slot);
                let name = self
                    .linked_catalog_slot(pid)
                    .and_then(|id| self.library.products.get(&p.model)?.onboard.get(&id))
                    .or_else(|| self.switching.identities.get(&pid).map(|k| &k.label))
                    .unwrap_or(&fallback);
                self.notices.slot(pid, slot, name);
            }
            if options.battery
                && let Some((level, c)) = self.hardware.catalog_charge(pid)
            {
                self.notices.battery(pid, level, c);
            }
        }
        if !background {
            self.notices.pending.clear();
        }
        audio_recovery
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_laptop_notice_per_burst_and_none_after_reconnect() {
        let mut n = State::default();
        for _ in 0..3 {
            n.queue(0x02e1, Kind::Laptop, "Trackpad".into());
        }
        let now = Instant::now();
        assert_eq!(
            n.ready(now + DELAY),
            Some((Some(0x02e1), "Trackpad".into()))
        );
        assert_eq!(n.ready(now + Duration::from_secs(1)), None);
        n.queue(0x02e1, Kind::Laptop, "Speaker".into());
        n.disconnected(0x02e1);
        assert!(n.pending.is_empty());
    }

    #[test]
    fn no_startup_or_reconnect_notices_and_rapid_dpi_steps_are_combined() {
        let mut n = State::default();
        n.slot(9, 1, "First");
        n.battery(9, 90, crate::catalog::Charge::Known(true));
        n.dpi(9, 1, [800; 2]);
        assert!(n.pending.is_empty());
        n.dpi(9, 1, [1000; 2]);
        n.dpi(9, 1, [1600, 2400]);
        assert_eq!(n.pending.len(), 1);
        let now = Instant::now();
        assert_eq!(n.ready(now + DELAY).unwrap().1, "1600 × 2400 DPI");
        n.dpi(9, 1, [2200; 2]);
        n.slot(9, 2, "Game");
        n.dpi(9, 2, [3200; 2]);
        assert_eq!(n.pending.len(), 1);
        assert_eq!(
            n.ready(now + Duration::from_secs(1)).unwrap().1,
            "Profile · Game"
        );
        n.disconnected(9);
        n.slot(9, 4, "New");
        n.battery(9, 8, crate::catalog::Charge::Known(false));
        assert!(n.pending.is_empty());
    }
    #[test]
    fn dpi_changes_from_the_previous_slot_expire_even_without_profile_notices() {
        let mut n = State::default();
        n.dpi(9, 1, [800; 2]);
        n.dpi(9, 1, [1600; 2]);
        n.dpi(9, 2, [3200; 2]);
        assert!(n.ready(Instant::now() + DELAY).is_none());
        n.dpi(9, 2, [1200; 2]);
        assert_eq!(n.ready(Instant::now() + DELAY).unwrap().1, "1200 DPI");
    }

    #[test]
    fn cancelled_battery_crossings_expire_before_delivery() {
        use crate::catalog::Charge;
        let mut n = State::default();
        n.battery(1, 11, Charge::Known(false));
        n.battery(1, 10, Charge::Known(false));
        n.battery(1, 10, Charge::Known(true));
        n.battery(2, 99, Charge::Known(true));
        n.battery(2, 100, Charge::Known(true));
        n.battery(2, 99, Charge::Known(true));
        assert!(n.ready(Instant::now() + DELAY).is_none());
    }

    #[test]
    fn scene_switches_share_a_single_app_notice_and_survive_one_device_leaving() {
        let mut n = State::default();
        n.scene("First");
        n.scene("Second");
        n.disconnected(7);
        assert_eq!(n.pending.len(), 1);
        assert_eq!(
            n.ready(Instant::now() + DELAY),
            Some((None, "Lighting · Second".to_owned()))
        );
    }
    #[test]
    fn battery_notices_wait_for_a_confirmed_state_where_available() {
        use crate::catalog::Charge;
        let mut n = State::default();
        n.battery(1, 11, Charge::Known(false));
        n.battery(1, 10, Charge::Unavailable);
        n.battery(1, 9, Charge::Fast);
        n.battery(1, 8, Charge::Unavailable);
        n.battery(2, 11, Charge::LevelOnly);
        assert!(n.pending.is_empty());
        n.battery(1, 7, Charge::Known(false));
        n.battery(2, 10, Charge::LevelOnly);
        assert_eq!(n.pending.len(), 2);
        n.pending.clear();
        n.battery(1, 5, Charge::Unavailable);
        n.battery(1, 5, Charge::Known(false));
        n.battery(2, 5, Charge::LevelOnly);
        n.battery(1, 99, Charge::FullCurrent);
        n.battery(1, 100, Charge::Unavailable);
        assert!(n.pending.is_empty());
        n.battery(1, 100, Charge::FullCurrent);
        assert_eq!(n.pending[&(Some(1), Kind::Battery)].1, "Fully charged");
    }
    #[test]
    fn battery_notices_arrive_only_at_threshold_crossings() {
        let mut n = State::default();
        n.battery(9, 11, crate::catalog::Charge::Known(false));
        n.battery(9, 10, crate::catalog::Charge::Known(false));
        n.battery(9, 9, crate::catalog::Charge::Known(false));
        assert_eq!(n.pending[&(Some(9), Kind::Battery)].1, "Low battery · 10%");
        n.pending.clear();
        n.battery(9, 99, crate::catalog::Charge::Known(true));
        n.battery(9, 100, crate::catalog::Charge::Known(true));
        n.battery(9, 100, crate::catalog::Charge::Known(false));
        n.battery(9, 100, crate::catalog::Charge::Known(true));
        assert_eq!(n.pending[&(Some(9), Kind::Battery)].1, "Fully charged");
    }
}
