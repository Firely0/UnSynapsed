//! Route wheel detents and mouse buttons through the same key rules.
use super::{Change, State};
use crate::game_keys::pointer::Button;
impl State {
    /// One wheel detent is always a complete action, even if a device omits
    /// release events. A pulse cannot start a held macro or latch a layer.
    fn pulse(&mut self, u: u8) -> Change {
        let change = self.change(u, true);
        self.change(u, false);
        change
    }
    pub(super) fn scroll(&mut self, horizontal: bool, delta: i32, tick: i32) -> Change {
        if delta == 0 || tick <= 0 {
            return Change::Pass;
        }
        let b = match (horizontal, delta > 0) {
            (false, true) => Button::Up,
            (false, false) => Button::Down,
            (true, true) => Button::RightTilt,
            (true, false) => Button::LeftTilt,
        } as u8;
        let offset = &mut self.residual[usize::from(horizontal)];
        if !self.routing.applies(b) {
            *offset = 0;
            return Change::Pass;
        }
        if offset.signum() != delta.signum() {
            *offset = 0;
        }
        *offset = offset.saturating_add(delta);
        let steps = (*offset / tick).unsigned_abs().min(32);
        *offset %= tick;
        for _ in 0..steps {
            if self.pulse(b) == Change::Pass {
                return Change::Pass;
            }
        }
        Change::Consume
    }
    #[cfg(target_os = "linux")]
    pub(super) fn button(&mut self, source: u8, down: bool) -> Change {
        if !Button::pulse(source) {
            return self.change(source, down);
        }
        if down {
            self.pulse(source)
        } else {
            Change::Pass
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bindings::{ActionKind, Binding},
        catalog::PRODUCTS,
        game_input::Config,
        game_keys::assignments,
        product::{Assignment, Profiles},
    };
    #[test]
    fn local_mouse_sources_match_only_unstored_usb_switches() {
        let (mut models, mut count) = (0, 0);
        let (mut legacy, mut local) = (0, 0);
        for p in PRODUCTS
            .values()
            .filter(|p| p.pid == p.model && assignments::mouse(p))
        {
            let mut set = Profiles::default();
            let layer = &mut set.entries.get_mut(&set.selected).unwrap()[0];
            for b in &p.layout().buttons {
                if !assignments::available(p, b) {
                    continue;
                }
                assert!(b.enabled && b.input != "LeftClick");
                assert!(!b.input.starts_with("DKM"));
                assert_eq!(
                    b.accepts_macro(p, false),
                    crate::product::defaults::menu(p.model, &b.id).is_some_and(|m| m.has("MACRO")),
                    "{} {}",
                    p.name,
                    b.id
                );
                layer.insert(
                    b.id.clone(),
                    Assignment {
                        binding: Binding::new(ActionKind::Disabled),
                        name: None,
                    },
                );
            }
            let n = layer.len();
            if p.variant == "Other" {
                legacy += 1;
                local += n;
            } else {
                models += 1;
                count += n;
            }
            let config = Config::reviewed(p, Some(&set), &[]).unwrap();
            assert_eq!(
                config.assigned().len(),
                n,
                "{} {:?}",
                p.name,
                config.skipped()
            );
            assert!(config.uses(Button::Right as u8));
            assert!(config.uses(Button::Up as u8));
            assert_eq!(
                config.uses(30),
                matches!(p.model, 0x50 | 0x53),
                "{}",
                p.name
            );
        }
        assert_eq!(models, 10);
        assert_eq!(count, 75);
        assert_eq!((legacy, local), (49, 258));
    }
    #[test]
    fn linked_wheels_can_scroll_sideways_without_any_device_write() {
        for id in [0x008f, 0x0090] {
            let product = &PRODUCTS[&id];
            let mut profiles = Profiles::default();
            let standard = &mut profiles.entries.get_mut(&profiles.selected).unwrap()[0];
            for (input, value) in [("ScrollUp", 104), ("ScrollDown", 105)] {
                standard.insert(
                    input.into(),
                    Assignment {
                        binding: Binding {
                            value,
                            ..Binding::new(ActionKind::Mouse)
                        },
                        name: None,
                    },
                );
            }
            let config = Config::linked(product, &profiles, &[], Default::default()).unwrap();
            assert!(config.live_buttons.is_none());
            assert!(config.uses(Button::Up as u8));
            assert!(config.uses(Button::Down as u8));
            assert_eq!(config.assigned().len(), 2);
            assert!(config.skipped().is_empty());
        }
    }
    #[test]
    fn ordinary_scroll_passes_without_an_assignment() {
        let mut s = State::default();
        assert_eq!(s.scroll(false, 120, 120), Change::Pass);
        assert_eq!(s.scroll(true, -120, 120), Change::Pass);
        assert_eq!(s.scroll(true, 0, 120), Change::Pass);
        assert!(!Button::source(0xe0));
    }
}
